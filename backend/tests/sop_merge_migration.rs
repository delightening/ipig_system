//! 037：品保 SOP 清單併入受控文件時，既有資料與簽閱紀錄都要留著。
//!
//! 需要「036 的資料 → 037」的過程，所以另建一顆資料庫，不用共用的測試庫。

use std::borrow::Cow;

use sqlx::{migrate::Migrator, PgPool};
use uuid::Uuid;

#[path = "common/test_db.rs"]
mod test_db;

const BEFORE: i64 = 36;
const MERGE: i64 = 37;

async fn migrate_to(pool: &PgPool, version: i64) {
    let mut migrator: Migrator = sqlx::migrate!("./migrations");
    let selected: Vec<_> = migrator
        .migrations
        .iter()
        .filter(|m| m.version <= version)
        .cloned()
        .collect();
    migrator.migrations = Cow::Owned(selected);
    migrator.run(pool).await.expect("run migrations");
}

async fn exec(pool: &PgPool, sql: &'static str, ids: &[Uuid]) {
    let mut query = sqlx::query(sql);
    for id in ids {
        query = query.bind(*id);
    }
    query.execute(pool).await.expect(sql);
}

async fn seed_before_merge(pool: &PgPool, user: Uuid, docs: &[Uuid; 4]) {
    let [active, draft, clash, controlled] = *docs;
    exec(
        pool,
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active) \
         VALUES ($1, 'qa@test.local', 'x', '品保', true, true)",
        &[user],
    )
    .await;
    exec(
        pool,
        "INSERT INTO qa_sop_documents \
             (id, document_number, title, version, status, file_path, review_date, description, created_by) \
         VALUES ($1, 'SOP-0001', '滅菌', '2.1', 'active', 'sop-documents/a.pdf', '2027-01-01', '說明', $4), \
                ($2, 'SOP-0002', '稱重', 'A', 'draft', NULL, NULL, NULL, $4), \
                ($3, 'SOP-0003', '採血', 'C', 'obsolete', NULL, NULL, NULL, $4)",
        &[active, draft, clash, user],
    )
    .await;
    exec(
        pool,
        "INSERT INTO qa_sop_acknowledgments (sop_id, user_id, acknowledged_at) \
         VALUES ($1, $2, '2026-03-01 00:00:00+00')",
        &[active, user],
    )
    .await;
    // 受控文件本來就有一份同號文件，已核准、舊流程沒有第 1 版的版次紀錄。
    exec(
        pool,
        "INSERT INTO controlled_documents \
             (id, doc_number, title, doc_type, status, approved_by, approved_at) \
         VALUES ($1, 'SOP-0003', '既有文件', 'sop', 'approved', $2, now())",
        &[controlled, user],
    )
    .await;
    exec(
        pool,
        "INSERT INTO role_permissions (role_id, permission_id) \
         SELECT r.id, p.id FROM roles r, permissions p \
         WHERE r.code = 'VET' AND p.code = 'qau.sop.manage' ON CONFLICT DO NOTHING",
        &[],
    )
    .await;
}

type Row = (String, Option<String>, Option<i32>, String, Option<String>);

async fn document(pool: &PgPool, id: Uuid) -> Row {
    sqlx::query_as(
        "SELECT d.doc_number, d.version_label, d.released_version, d.status, r.file_path \
         FROM controlled_documents d \
         JOIN document_revisions r ON r.document_id = d.id AND r.version = d.current_version \
         WHERE d.id = $1 AND d.doc_type = 'sop'",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("merged document")
}

async fn assert_merged(pool: &PgPool, user: Uuid, docs: &[Uuid; 4]) {
    let [active, draft, clash, controlled] = *docs;
    assert_eq!(
        document(pool, active).await,
        (
            "SOP-0001".into(),
            Some("2.1".into()),
            Some(1),
            "active".into(),
            Some("sop-documents/a.pdf".into())
        )
    );
    assert_eq!(document(pool, draft).await.2, None, "草稿不算已發行");
    let clash = document(pool, clash).await;
    assert_eq!((clash.0.as_str(), clash.2), ("SOP-0003-QA", None));
    let existing = document(pool, controlled).await;
    assert_eq!((existing.0.as_str(), existing.2), ("SOP-0003", Some(1)));

    let ack: (Uuid, i32, bool) = sqlx::query_as(
        "SELECT user_id, version_acknowledged, acknowledged_at = '2026-03-01 00:00:00+00' \
         FROM document_acknowledgments WHERE document_id = $1",
    )
    .bind(active)
    .fetch_one(pool)
    .await
    .expect("acknowledgment");
    assert_eq!(ack, (user, 1, true), "簽閱人與時間照原紀錄");

    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM qa_sop_documents")
        .fetch_one(pool)
        .await
        .expect("count");
    assert_eq!(kept, 3, "原清單保留，供退回使用");
    let codes: Vec<String> = sqlx::query_scalar(
        "SELECT p.code FROM role_permissions rp \
         JOIN roles r ON r.id = rp.role_id JOIN permissions p ON p.id = rp.permission_id \
         WHERE r.code = 'VET' AND (p.code LIKE 'dms.%' OR p.code LIKE 'qau.sop.%')",
    )
    .fetch_all(pool)
    .await
    .expect("codes");
    assert_eq!(codes, ["dms.document.manage"], "自訂授予要跟著搬");
}

#[tokio::test]
async fn sop_register_moves_into_controlled_documents() {
    let admin = test_db::connect_disposable(1).await;
    let name = format!("ipig_test_sop_merge_{}", Uuid::new_v4().simple());
    // SQL-SAFE: 名稱由固定前綴與 UUID 組成
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .expect("create database");
    let options = admin.connect_options().as_ref().clone().database(&name);
    let pool = PgPool::connect_with(options).await.expect("connect");

    let user = Uuid::new_v4();
    let docs = [(); 4].map(|_| Uuid::new_v4());
    migrate_to(&pool, BEFORE).await;
    seed_before_merge(&pool, user, &docs).await;
    migrate_to(&pool, MERGE).await;
    assert_merged(&pool, user, &docs).await;

    pool.close().await;
    // SQL-SAFE: 同上
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&admin)
        .await
        .expect("drop database");
}
