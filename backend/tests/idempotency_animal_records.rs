//! 動物紀錄、安樂死單、請假、體重匯入、送審通知信與耳號：重送或同時送出不會重複。

use serde_json::json;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::constants::{ANIMAL_EAR_TAG_LOCK_PREFIX, ROLE_SYSTEM_ADMIN};
use erp_backend::middleware::CurrentUser;
use erp_backend::models::{
    CreateAnimalRequest, CreateBloodTestRequest, CreateEuthanasiaOrderRequest, CreateLeaveRequest,
    CreateObservationRequest, CreateSurgeryRequest, CreateVaccinationRequest, CreateWeightRequest,
};
use erp_backend::services::{
    access::{AnimalRead, AnimalWrite, Scoped},
    AnimalBloodTestService, AnimalImportExportService, AnimalMedicalService,
    AnimalObservationService, AnimalService, AnimalSurgeryService, AnimalWeightService,
    CareRecordService, CreateCareRecordRequest, EuthanasiaService, HrService,
    IacucSubmissionNotice, IdempotentRequest,
};
use erp_backend::{ActorContext, AppError};

#[path = "common/test_db.rs"]
mod test_db;

/// 讓被測的請求先跑到「等鎖」的位置；沒有鎖的話它在這段時間內就會寫入成功。
const OTHER_REQUEST_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

async fn setup_pool() -> PgPool {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    pool
}

async fn seed_user(pool: &PgPool) -> CurrentUser {
    let id = Uuid::new_v4();
    let email = format!("idem-{id}@test.local");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active) \
         VALUES ($1, $2, 'x', '識別碼測試', true)",
    )
    .bind(id)
    .bind(&email)
    .execute(pool)
    .await
    .expect("seed user");
    CurrentUser {
        id,
        email,
        roles: vec![ROLE_SYSTEM_ADMIN.into()],
        permissions: vec![],
        jti: "test".into(),
        exp: 0,
        impersonated_by: None,
    }
}

async fn seed_protocol(pool: &PgPool, pi: Uuid, status: &str) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let iacuc_no = format!("ID-{}", &id.to_string()[..8]);
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by) \
         VALUES ($1, $2, $3, '防重複測試', $4::protocol_status, $5, $5)",
    )
    .bind(id)
    .bind(format!("P-{}", &id.to_string()[..8]))
    .bind(&iacuc_no)
    .bind(status)
    .bind(pi)
    .execute(pool)
    .await
    .expect("seed protocol");
    (id, iacuc_no)
}

async fn seed_animal(pool: &PgPool, user: Uuid) -> Uuid {
    let (_, iacuc_no) = seed_protocol(pool, user, "APPROVED").await;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, breed, gender, entry_date, iacuc_no, status, created_by) \
         VALUES ($1, $2, 'miniature', 'male', '2026-01-01', $3, 'in_experiment', $4)",
    )
    .bind(id)
    .bind(format!("ID{}", &id.to_string()[..6]))
    .bind(iacuc_no)
    .bind(user)
    .execute(pool)
    .await
    .expect("seed animal");
    id
}

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).expect("valid request")
}

fn key() -> IdempotentRequest {
    IdempotentRequest::new(Uuid::new_v4(), &"content").expect("key")
}

async fn count(pool: &PgPool, sql: &'static str, id: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("count")
}

fn euthanasia_request(animal_id: Uuid) -> CreateEuthanasiaOrderRequest {
    request(json!({ "animal_id": animal_id, "reason": "測試" }))
}

#[tokio::test]
#[serial]
async fn resent_animal_records_are_created_once() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    let actor = ActorContext::User(user.clone());
    let animal = seed_animal(&pool, user.id).await;

    let observation: CreateObservationRequest = request(
        json!({ "event_date": "2026-12-01", "record_type": "observation", "content": "精神正常" }),
    );
    let observation_key = key();
    let mut observations = Vec::new();
    for _ in 0..2 {
        let scope = Scoped::<AnimalRead>::authorize(&pool, &user, animal)
            .await
            .expect("scope");
        let created = AnimalObservationService::create(
            &pool,
            &actor,
            scope,
            &observation,
            Some(&observation_key),
        )
        .await
        .expect("observation");
        observations.push((created.record.id, created.replayed));
    }
    assert_eq!(observations[0].0, observations[1].0);
    assert_eq!((observations[0].1, observations[1].1), (false, true));

    let surgery: CreateSurgeryRequest =
        request(json!({ "surgery_date": "2026-12-01", "surgery_site": "腹部" }));
    let weight: CreateWeightRequest =
        request(json!({ "measure_date": "2026-12-01", "weight": 25.5 }));
    let vaccination: CreateVaccinationRequest =
        request(json!({ "administered_date": "2026-12-01", "vaccine": "SEP" }));
    let blood_test: CreateBloodTestRequest = request(json!({
        "test_date": "2026-12-01",
        "items": [{ "item_name": "WBC", "result_value": "1", "is_abnormal": false, "sort_order": 0 }]
    }));
    let care: CreateCareRecordRequest = request(json!({
        "record_type": "observation",
        "record_id": observations[0].0,
        "record_mode": "pain_assessment"
    }));
    let keys: Vec<_> = (0..6).map(|_| key()).collect();

    let mut runs = Vec::new();
    for _ in 0..2 {
        let scope = || async {
            Scoped::<AnimalWrite>::authorize(&pool, &user, animal)
                .await
                .expect("scope")
        };
        let surgery_id =
            AnimalSurgeryService::create(&pool, &actor, scope().await, &surgery, Some(&keys[0]))
                .await
                .expect("surgery")
                .id;
        let surgery_copy =
            AnimalSurgeryService::copy(&pool, scope().await, surgery_id, user.id, Some(&keys[1]))
                .await
                .expect("surgery copy")
                .id;
        let observation_copy = AnimalObservationService::copy(
            &pool,
            scope().await,
            observations[0].0,
            user.id,
            Some(&keys[1]),
        )
        .await
        .expect("observation copy")
        .id;
        let weight_id = AnimalWeightService::create(&pool, &actor, animal, &weight, Some(&keys[2]))
            .await
            .expect("weight")
            .id;
        let vaccination_id = AnimalMedicalService::create_vaccination(
            &pool,
            &actor,
            animal,
            &vaccination,
            Some(&keys[3]),
        )
        .await
        .expect("vaccination")
        .id;
        let blood_test_result = AnimalBloodTestService::create_blood_test(
            &pool,
            &actor,
            animal,
            &blood_test,
            Some(&keys[4]),
        )
        .await
        .expect("blood test");
        assert_eq!(blood_test_result.items.len(), 1);
        let care_id =
            CareRecordService::create(&pool, &actor, scope().await, &care, Some(&keys[5]))
                .await
                .expect("care record")
                .id;
        runs.push([
            surgery_id,
            surgery_copy,
            observation_copy,
            weight_id,
            vaccination_id,
            blood_test_result.blood_test.id,
            care_id,
        ]);
    }
    assert_eq!(runs[0], runs[1], "重送要取回原本的紀錄");

    for (sql, expected) in [
        // 原本一筆加上複製一筆
        (
            "SELECT COUNT(*) FROM animal_observations WHERE animal_id = $1",
            2,
        ),
        (
            "SELECT COUNT(*) FROM animal_surgeries WHERE animal_id = $1",
            2,
        ),
        (
            "SELECT COUNT(*) FROM animal_weights WHERE animal_id = $1",
            1,
        ),
        (
            "SELECT COUNT(*) FROM animal_vaccinations WHERE animal_id = $1",
            1,
        ),
        (
            "SELECT COUNT(*) FROM animal_blood_tests WHERE animal_id = $1",
            1,
        ),
    ] {
        assert_eq!(count(&pool, sql, animal).await, expected, "{sql}");
    }
}

#[tokio::test]
#[serial]
async fn animal_has_at_most_one_open_euthanasia_order() {
    let pool = setup_pool().await;
    let vet = seed_user(&pool).await;
    let animal = seed_animal(&pool, vet.id).await;
    let req = euthanasia_request(animal);

    // 另一位獸醫正在為同一隻動物開單，還沒提交
    let mut other = pool.begin().await.expect("begin");
    let order_id: Uuid = sqlx::query_scalar(
        "INSERT INTO euthanasia_orders (animal_id, vet_user_id, pi_user_id, reason, deadline_at) \
         VALUES ($1, $2, $2, '測試', NOW()) RETURNING id",
    )
    .bind(animal)
    .bind(vet.id)
    .fetch_one(&mut *other)
    .await
    .expect("pending order");

    let actor = ActorContext::User(vet);
    let create = tokio::spawn({
        let (pool, actor) = (pool.clone(), actor.clone());
        async move {
            EuthanasiaService::create_order(&pool, &actor, &euthanasia_request(animal), None).await
        }
    });
    tokio::time::sleep(OTHER_REQUEST_DELAY).await;
    other.commit().await.expect("commit");
    let result = create.await.expect("join");
    assert!(matches!(result, Err(AppError::Conflict(_))), "{result:?}");

    // 前一張結束後可以重新開單，且重送取回同一張、標示為重送
    sqlx::query("UPDATE euthanasia_orders SET status = 'cancelled' WHERE id = $1")
        .bind(order_id)
        .execute(&pool)
        .await
        .expect("cancel");
    let key = key();
    let again = EuthanasiaService::create_order(&pool, &actor, &req, Some(&key))
        .await
        .expect("reopen");
    let resent = EuthanasiaService::create_order(&pool, &actor, &req, Some(&key))
        .await
        .expect("resend");
    assert_eq!(again.record.id, resent.record.id);
    assert_eq!((again.replayed, resent.replayed), (false, true));
}

#[tokio::test]
#[serial]
async fn resent_leave_creates_one_draft() {
    let pool = setup_pool().await;
    let (user, proxy) = (seed_user(&pool).await, seed_user(&pool).await);
    let payload: CreateLeaveRequest = request(json!({
        "leave_type": "PERSONAL",
        "start_date": "2027-03-02",
        "end_date": "2027-03-02",
        "total_days": 1.0,
        "reason": "測試",
        "proxy_user_id": proxy.id
    }));
    let actor = ActorContext::User(user.clone());
    let key = key();
    let create = || HrService::create_leave_idempotent(&pool, &actor, &payload, Some(&key));

    let (a, b) = tokio::join!(create(), create());
    assert_eq!(a.expect("first").id, b.expect("resend").id);
    let sql = "SELECT COUNT(*) FROM leave_requests WHERE user_id = $1";
    assert_eq!(count(&pool, sql, user.id).await, 1);
}

#[tokio::test]
#[serial]
async fn reimported_weights_are_skipped_and_reported() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    let animal = seed_animal(&pool, user.id).await;
    let ear_tag = format!("{:03}", 100 + rand_below(800));
    sqlx::query("UPDATE animals SET deleted_at = NOW() WHERE ear_tag = $1")
        .bind(&ear_tag)
        .execute(&pool)
        .await
        .expect("free ear tag");
    sqlx::query("UPDATE animals SET ear_tag = $2 WHERE id = $1")
        .bind(animal)
        .bind(&ear_tag)
        .execute(&pool)
        .await
        .expect("set ear tag");
    let actor = ActorContext::User(user);
    let import = |csv: String| {
        let (pool, actor) = (pool.clone(), actor.clone());
        async move {
            AnimalImportExportService::import_weight_data(&pool, &actor, csv.as_bytes(), "w.csv")
                .await
                .expect("import")
        }
    };
    // 25.04 存進資料庫是 25.0，重匯時仍要認得出來
    let file = format!("耳號,測量日期,體重\n{ear_tag},2026-12-01,25.04\n");

    let first = import(file.clone()).await;
    assert_eq!((first.success_count, first.warnings.len()), (1, 0));

    let again = import(format!("{file}{ear_tag},2026-12-08,26\n")).await;
    assert_eq!(
        (again.success_count, again.error_count, again.warnings.len()),
        (1, 0, 1)
    );
    assert_eq!(again.warnings[0].row, 2);
    let sql = "SELECT COUNT(*) FROM animal_weights WHERE animal_id = $1";
    assert_eq!(count(&pool, sql, animal).await, 2);
}

fn rand_below(limit: u128) -> u128 {
    Uuid::new_v4().as_u128() % limit
}

async fn submit_version(pool: &PgPool, protocol: Uuid, version_no: i32, hours_ago: i32) {
    sqlx::query(
        "INSERT INTO protocol_versions \
             (id, protocol_id, version_no, content_snapshot, submitted_at, submitted_by) \
         SELECT gen_random_uuid(), id, $2, '{}', NOW() - make_interval(hours => $3), created_by \
         FROM protocols WHERE id = $1",
    )
    .bind(protocol)
    .bind(version_no)
    .bind(hours_ago)
    .execute(pool)
    .await
    .expect("submit version");
}

#[tokio::test]
#[serial]
async fn each_submission_is_announced_once() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    sqlx::query(
        "INSERT INTO system_settings (key, value) \
         VALUES ('iacuc_notify_emails', '\"iacuc@test.local\"') \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
    )
    .execute(&pool)
    .await
    .expect("recipients");
    // 清掉其他測試留下的送審案
    IacucSubmissionNotice::send_pending(&pool)
        .await
        .expect("drain");

    // 超過 150 分鐘的送審（例如前一晚）也要通知到
    let (protocol, _) = seed_protocol(&pool, user.id, "SUBMITTED").await;
    submit_version(&pool, protocol, 1, 14).await;
    let (a, b) = tokio::join!(
        IacucSubmissionNotice::send_pending(&pool),
        IacucSubmissionNotice::send_pending(&pool),
    );
    assert_eq!(a.expect("run") + b.expect("run"), 1);

    // 內容被改動不算新的送審
    sqlx::query("UPDATE protocols SET updated_at = NOW() WHERE id = $1")
        .bind(protocol)
        .execute(&pool)
        .await
        .expect("touch");
    assert_eq!(
        IacucSubmissionNotice::send_pending(&pool)
            .await
            .expect("run"),
        0
    );

    // 退回後重新送審要再通知一次
    submit_version(&pool, protocol, 2, 0).await;
    assert_eq!(
        IacucSubmissionNotice::send_pending(&pool)
            .await
            .expect("run"),
        1
    );
}

#[tokio::test]
#[serial]
async fn create_waits_for_pending_animal_with_same_ear_tag() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    let ear_tag = format!("{:03}", 100 + rand_below(800));
    sqlx::query("UPDATE animals SET deleted_at = NOW() WHERE ear_tag = $1")
        .bind(&ear_tag)
        .execute(&pool)
        .await
        .expect("free ear tag");
    let zone: Uuid = sqlx::query_scalar("SELECT id FROM zones LIMIT 1")
        .fetch_one(&pool)
        .await
        .expect("zone");
    let pen = Uuid::new_v4();
    let code = format!("T{}", &pen.simple().to_string()[..7]);
    sqlx::query("INSERT INTO pens (id, zone_id, code, capacity) VALUES ($1, $2, $3, 5)")
        .bind(pen)
        .bind(zone)
        .bind(&code)
        .execute(&pool)
        .await
        .expect("pen");
    let req: CreateAnimalRequest = request(json!({
        "ear_tag": ear_tag, "breed": "minipig", "gender": "male",
        "birth_date": "2026-06-01", "entry_date": "2026-12-01", "entry_weight": 20,
        "pen_id": pen, "pen_location": code
    }));

    // 另一個請求正在建立同耳號的動物，還沒提交
    let mut other = pool.begin().await.expect("begin");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("{ANIMAL_EAR_TAG_LOCK_PREFIX}:{ear_tag}"))
        .execute(&mut *other)
        .await
        .expect("lock");
    sqlx::query(
        "INSERT INTO animals (ear_tag, breed, gender, birth_date, entry_date, created_by) \
         VALUES ($1, 'miniature', 'male', '2026-06-01', '2026-12-01', $2)",
    )
    .bind(&ear_tag)
    .bind(user.id)
    .execute(&mut *other)
    .await
    .expect("pending animal");

    let actor = ActorContext::User(user);
    let create = tokio::spawn({
        let pool = pool.clone();
        async move { AnimalService::create(&pool, &actor, &req).await }
    });
    tokio::time::sleep(OTHER_REQUEST_DELAY).await;
    other.commit().await.expect("commit");

    let result = create.await.expect("join");
    assert!(matches!(result, Err(AppError::Conflict(_))), "{result:?}");
}
