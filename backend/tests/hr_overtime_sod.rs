// 回歸測試：加班審核的職責分離（SoD）。
//
// 背景：`approve_overtime` 原本只比對 status，既沒有「不可自審」也沒有
// 「兩關不得同人」的檢查。自審防護只做在列表的 can_approve 旗標上
// （且該處註解宣稱「與 approve_overtime handler 一致」，實際不然），
// 直接呼叫服務／API 即可核准自己的加班。
//
// 規則對齊請假模組（services/hr/leave.rs）：
//   - 不可審核自己：任何關卡、任何角色皆不放寬。
//   - 送出後直接由負責人（DIRECTOR）核准；沒有合格負責人時才由管理員代批
//     （使用者 2026-12-24 決定，取代「行政 → 管理員」兩關）。
//   - 仍停在行政關的既有單據照走兩關，且兩關不得同人。

use chrono::{NaiveDate, NaiveTime};
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_ADMIN_LEGACY, ROLE_ADMIN_STAFF, ROLE_DIRECTOR, ROLE_EXPERIMENT_STAFF,
};
use erp_backend::middleware::{ActorContext, CurrentUser};
use erp_backend::models::CreateOvertimeRequest;
use erp_backend::services::{AuditService, HrService};

#[path = "common/test_db.rs"]
mod test_db;

async fn pool() -> PgPool {
    let pool = test_db::connect_disposable(5).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    AuditService::init_hmac_key(Some(
        "test-hmac-key-do-not-use-in-prod-base64-padding".to_string(),
    ));
    pool
}

async fn mk_user(pool: &PgPool, email: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active) \
         VALUES ($1, $2, 'x', $3, true)",
    )
    .bind(id)
    .bind(email)
    .bind(email)
    .execute(pool)
    .await
    .expect("insert user");
    id
}

/// 把角色寫進 user_roles —— `final_stage_has_other_approver` 是查 DB 而非 JWT，
/// 只給 `CurrentUser.roles` 不夠。
///
/// **查無該角色即 panic**：`SELECT ... WHERE code = $2` 在角色不存在時會靜默
/// 插入 0 列，測試前提（存在其他合格終審者）就無聲落空，而斷言反而「通過」。
/// 實例：`roles` 表裡沒有 `SYSTEM_ADMIN` 這一列，只有 legacy 的 `admin`。
async fn grant_role(pool: &PgPool, user_id: Uuid, role_code: &str) {
    let affected = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT $1, id FROM roles WHERE code = $2 \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(role_code)
    .execute(pool)
    .await
    .expect("grant role")
    .rows_affected();
    assert_eq!(
        affected, 1,
        "roles 表查無 code = {role_code}，測試前提不成立（角色授予會靜默失效）"
    );
}

fn cur(id: Uuid, roles: &[&str]) -> CurrentUser {
    CurrentUser {
        id,
        email: format!("{id}@t.com"),
        roles: roles.iter().map(|r| r.to_string()).collect(),
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    }
}

fn payload(day: u32) -> CreateOvertimeRequest {
    CreateOvertimeRequest {
        overtime_date: NaiveDate::from_ymd_opt(2026, 7, day).expect("valid date"),
        start_time: NaiveTime::from_hms_opt(18, 0, 0).expect("valid time"),
        end_time: NaiveTime::from_hms_opt(20, 0, 0).expect("valid time"),
        // DB 檢查約束 `chk_overtime_type` 只允許 A/B/C/D。"A" 對應
        // `services/hr/overtime.rs` 的 `OVERTIME_TYPE_WEEKDAY`（平日加班）；
        // 該常數所在的 `services::hr` 是私有模組，整合測試取不到，故寫字面值。
        overtime_type: "A".to_string(),
        work_kind: None,
        reason: "SoD 測試".to_string(),
    }
}

/// 建立並送出一張加班單，回傳其 id（狀態為 pending_admin，待負責人）。
async fn submitted_record(pool: &PgPool, applicant: Uuid, day: u32) -> Uuid {
    let actor = ActorContext::User(cur(applicant, &[ROLE_EXPERIMENT_STAFF]));
    let created = HrService::create_overtime(pool, &actor, &payload(day))
        .await
        .expect("create overtime");
    HrService::submit_overtime(pool, &actor, created.id)
        .await
        .expect("submit overtime");
    created.id
}

/// 把單退回行政關，模擬規則更改前已送出的單據。
async fn move_to_staff_stage(pool: &PgPool, id: Uuid) {
    sqlx::query("UPDATE overtime_records SET status = 'pending_admin_staff' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .expect("move to staff stage");
}

async fn mk_with_role(pool: &PgPool, label: &str, role: &str) -> (Uuid, ActorContext) {
    let id = mk_user(pool, &format!("{label}-{}@t.com", Uuid::new_v4())).await;
    grant_role(pool, id, role).await;
    (id, ActorContext::User(cur(id, &[role])))
}

/// 不可審核自己的加班單——即使本人就是負責人兼管理員。
#[tokio::test]
#[serial]
async fn cannot_approve_own_overtime() {
    let pool = pool().await;
    let (applicant, _) = mk_with_role(&pool, "selfapp", ROLE_DIRECTOR).await;
    grant_role(&pool, applicant, ROLE_ADMIN_LEGACY).await;
    let id = submitted_record(&pool, applicant, 6).await;

    let actor = ActorContext::User(cur(applicant, &[ROLE_DIRECTOR, ROLE_ADMIN_LEGACY]));
    let err = HrService::approve_overtime(&pool, &actor, id, "admin")
        .await
        .expect_err("自審應被擋下");
    assert!(
        format!("{err}").contains("不可審核自己"),
        "錯誤訊息應指出自審，實際：{err}"
    );
}

/// 送出後直接到負責人；行政與管理員都不能核准或駁回，負責人核准一次即完成。
#[tokio::test]
#[serial]
async fn director_confirms_in_one_step() {
    let pool = pool().await;
    let applicant = mk_user(&pool, &format!("one-{}@t.com", Uuid::new_v4())).await;
    let (_, director) = mk_with_role(&pool, "dir", ROLE_DIRECTOR).await;
    let (_, staff) = mk_with_role(&pool, "staff", ROLE_ADMIN_STAFF).await;
    let (_, admin) = mk_with_role(&pool, "adm", ROLE_ADMIN_LEGACY).await;
    let id = submitted_record(&pool, applicant, 7).await;

    for other in [&staff, &admin] {
        let err = HrService::approve_overtime(&pool, other, id, "admin")
            .await
            .expect_err("有負責人時其他角色不得終審");
        assert!(format!("{err}").contains("負責人"), "實際：{err}");
        HrService::reject_overtime(&pool, other, id, "x")
            .await
            .expect_err("駁回與核准同一組判準");
    }

    let approved = HrService::approve_overtime(&pool, &director, id, "admin")
        .await
        .expect("負責人核准");
    assert_eq!(approved.status, "approved");
}

/// 既有單據仍走兩關；批過行政關的負責人，在還有其他負責人時不得再終審。
#[tokio::test]
#[serial]
async fn legacy_two_stage_record_needs_two_people() {
    let pool = pool().await;
    let applicant = mk_user(&pool, &format!("two-{}@t.com", Uuid::new_v4())).await;
    let (both, _) = mk_with_role(&pool, "both", ROLE_DIRECTOR).await;
    grant_role(&pool, both, ROLE_ADMIN_STAFF).await;
    let both = ActorContext::User(cur(both, &[ROLE_DIRECTOR, ROLE_ADMIN_STAFF]));
    let (_, other) = mk_with_role(&pool, "other", ROLE_DIRECTOR).await;
    let id = submitted_record(&pool, applicant, 8).await;
    move_to_staff_stage(&pool, id).await;

    HrService::approve_overtime(&pool, &both, id, "admin_staff")
        .await
        .expect("行政關");
    let err = HrService::approve_overtime(&pool, &both, id, "admin")
        .await
        .expect_err("同一人不得包辦兩關");
    assert!(format!("{err}").contains("職責分離"), "實際：{err}");

    let approved = HrService::approve_overtime(&pool, &other, id, "admin")
        .await
        .expect("其他負責人終審");
    assert_eq!(approved.status, "approved");
}

/// 負責人自己的加班單、且沒有其他負責人時，由管理員代批，否則會永久卡住。
///
/// 必須營造「全庫沒有其他在職負責人」，而名單是全域查詢，故暫時停用其他負責人：
/// 中途以 `Result` 承接、還原後才斷言，避免把共用測試庫留在髒狀態。
#[tokio::test]
#[serial]
async fn admin_covers_when_the_only_director_is_the_applicant() {
    let pool = pool().await;
    let (applicant, _) = mk_with_role(&pool, "solo", ROLE_DIRECTOR).await;
    let (admin_id, admin) = mk_with_role(&pool, "cover", ROLE_ADMIN_LEGACY).await;
    let id = submitted_record(&pool, applicant, 9).await;

    let others: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE users SET is_active = false WHERE is_active AND id <> $1 AND id IN ( \
             SELECT ur.user_id FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
             WHERE r.code = $2) \
         RETURNING id",
    )
    .bind(applicant)
    .bind(ROLE_DIRECTOR)
    .fetch_all(&pool)
    .await
    .expect("deactivate other directors");

    let notified = HrService::current_overtime_stage_approvers(&pool, id).await;
    let result = HrService::approve_overtime(&pool, &admin, id, "admin").await;

    sqlx::query("UPDATE users SET is_active = true WHERE id = ANY($1)")
        .bind(&others)
        .execute(&pool)
        .await
        .expect("restore directors");

    let notified = notified.expect("resolve approvers");
    assert!(notified.contains(&admin_id) && !notified.contains(&applicant));
    assert_eq!(result.expect("管理員代批").status, "approved");
}
