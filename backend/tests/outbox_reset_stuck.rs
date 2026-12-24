//! `OutboxService::reset_stuck` 必須有上限。
//!
//! 信已寄出但 `mark_done` 寫入失敗時，row 會留在 SENDING，由 `reset_stuck` 排回 PENDING。
//! 舊版沒有遞增 `attempt_count`，這種事件會每 10 分鐘重寄一次，永遠到不了 DEAD。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::services::OutboxService;

async fn seed_sending(app: &TestApp, attempt_count: i32, minutes_ago: i32) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO event_outbox (channel, payload, status, attempt_count, started_at) \
         VALUES ('email', '{}'::jsonb, 'SENDING', $1, NOW() - make_interval(mins => $2)) \
         RETURNING id",
    )
    .bind(attempt_count)
    .bind(minutes_ago)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert outbox row")
}

async fn state_of(app: &TestApp, id: Uuid) -> (String, i32) {
    sqlx::query_as("SELECT status, attempt_count FROM event_outbox WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query outbox row")
}

/// 一直「寄出成功、標記失敗」的事件，第 6 次重設時進 DEAD。
#[tokio::test]
#[serial]
async fn repeatedly_stuck_event_ends_in_dead() {
    let app = TestApp::spawn().await;
    let id = seed_sending(&app, 0, 11).await;

    for attempt in 1..=6 {
        OutboxService::reset_stuck(&app.db_pool)
            .await
            .expect("reset_stuck");
        let expected = if attempt < 6 { "PENDING" } else { "DEAD" };
        assert_eq!(state_of(&app, id).await, (expected.to_string(), attempt));

        if attempt < 6 {
            // 模擬 worker 再次取走後又卡住
            sqlx::query(
                "UPDATE event_outbox SET status = 'SENDING', \
                 started_at = NOW() - INTERVAL '11 minutes' WHERE id = $1",
            )
            .bind(id)
            .execute(&app.db_pool)
            .await
            .expect("simulate stuck again");
        }
    }

    // DEAD 是終態，不會再被撿回來
    OutboxService::reset_stuck(&app.db_pool)
        .await
        .expect("reset_stuck");
    assert_eq!(state_of(&app, id).await, ("DEAD".to_string(), 6));
}

/// 還在 10 分鐘內的 row 不動，也不計次。
#[tokio::test]
#[serial]
async fn in_flight_event_is_left_alone() {
    let app = TestApp::spawn().await;
    let id = seed_sending(&app, 2, 5).await;
    OutboxService::reset_stuck(&app.db_pool)
        .await
        .expect("reset_stuck");
    assert_eq!(state_of(&app, id).await, ("SENDING".to_string(), 2));
}
