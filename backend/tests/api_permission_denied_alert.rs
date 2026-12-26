//! 短時間多次 403：只通知管理員，不自動停用帳號、不封鎖來源 IP（使用者 2026-12-26 裁定）。
//!
//! 一般同仁打開幾個沒有權限的頁面就會累積到門檻；自動封鎖會連帶擋掉共用同一個
//! 對外 IP 的整個辦公室。

mod common;

use common::TestApp;
use serial_test::serial;
use std::time::Duration;
use uuid::Uuid;

use erp_backend::constants::ROLE_PI;

const DENIED_REQUESTS: usize = 22;

#[tokio::test]
#[serial]
async fn repeated_403_notifies_admin_without_blocking() {
    let app = TestApp::spawn().await;
    let token = app.login_new_user_with_role("denied", ROLE_PI).await;
    let me: serde_json::Value = TestApp::json(app.auth_get("/api/v1/me", &token).await).await;
    let user_id: Uuid = me["id"]
        .as_str()
        .expect("me.id")
        .parse()
        .expect("parse user id");

    for _ in 0..DENIED_REQUESTS {
        let res = app
            .auth_get("/api/v1/warehouses/with-shelves", &token)
            .await;
        assert_eq!(res.status(), 403);
    }

    // 警示由背景 task 寫入，輪詢等它完成。
    let mut alert_id: Option<Uuid> = None;
    for _ in 0..50 {
        alert_id = sqlx::query_scalar(
            "SELECT id FROM security_alerts \
             WHERE alert_type = 'idor_probe' AND context_data->>'user_id' = $1 LIMIT 1",
        )
        .bind(user_id.to_string())
        .fetch_optional(&app.db_pool)
        .await
        .expect("query alert");
        if alert_id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let alert_id = alert_id.expect("達門檻應建立警示");

    let mut notified: i64 = 0;
    for _ in 0..50 {
        notified = sqlx::query_scalar(
            "SELECT COUNT(*) FROM notifications \
             WHERE related_entity_type = 'security_alert' AND related_entity_id = $1",
        )
        .bind(alert_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query notifications");
        if notified > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(notified > 0, "應站內通知管理員");

    // 通知排在（已關閉的）自動封鎖之後，所以此時檢查不會漏看尚未執行的封鎖。
    let active: bool = sqlx::query_scalar("SELECT is_active FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query user");
    assert!(active, "帳號不得被自動停用");
    let blocked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ip_blocklist WHERE alert_id = $1")
        .bind(alert_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query blocklist");
    assert_eq!(blocked, 0, "來源 IP 不得被自動封鎖");
}
