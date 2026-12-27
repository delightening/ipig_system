use sqlx::PgConnection;
use uuid::Uuid;

use crate::models::AnimalStatus;

/// 動物離場的唯一寫入點：犧牲、安樂死、猝死、轉出都由這裡改狀態並移出欄位。
///
/// 死亡保留 `pen_id`，供追溯死亡時所在的欄位；轉出的動物不再歸本院管理，一併清空。
/// 能否離場（狀態、權限、鎖定動物列）與稽核紀錄由各流程自行負責。
pub(crate) async fn mark_left(
    conn: &mut PgConnection,
    animal_id: Uuid,
    status: AnimalStatus,
) -> sqlx::Result<()> {
    debug_assert!(status.is_terminal(), "{status:?} 不是離場狀態");
    sqlx::query(
        "UPDATE animals SET status = $2, pen_location = NULL, \
         pen_id = CASE WHEN $3 THEN pen_id END, updated_at = NOW() WHERE id = $1",
    )
    .bind(animal_id)
    .bind(status)
    .bind(status != AnimalStatus::Transferred)
    .execute(conn)
    .await?;
    Ok(())
}
