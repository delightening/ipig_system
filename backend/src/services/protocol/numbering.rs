use chrono::Utc;
use sqlx::{Postgres, Transaction};

use super::ProtocolService;
use crate::{models::ProtocolStatus, AppError, Result};

/// 於 transaction 內取得 protocol-numbering advisory lock。
/// 並發執行時後到的 tx 會在此阻塞，直到先到的 tx 結束。
///
/// 三個 generator（`generate_apig_no` / `generate_iacuc_no` /
/// `generate_apig_nos_batch`）**共用同一個 lock**，因 APIG 與 PIG 編號的
/// 流水號空間彼此交疊（APIG-115001 approved 後會變成 PIG-115001）。
///
/// R28-M3：lock key 集中於 `crate::constants::PROTOCOL_NUMBERING_LOCK_KEY`。
/// 搭配 `pg_advisory_xact_lock`：tx commit/rollback 時自動釋放。
async fn acquire_numbering_lock(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(crate::constants::PROTOCOL_NUMBERING_LOCK_KEY)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 從編號字串解析流水號。
/// 例如：`parse_no_sequence("APIG-115003", "APIG-115")` → `Some(3)`
///
/// 只認**剛好 3 碼 ASCII 數字**的後綴，與 `format_protocol_no` 的產出格式一致。
/// 其他格式（匯入的舊編號、多一碼、帶符號等）一律回 `None`、不參與取最大值：
/// 否則像 `PIG-1150012` 會被讀成流水號 50012，使該年度永遠超過 999 上限、
/// 再也產生不了新編號。被排除的編號字串與新產生的 `前綴+3碼` 不會相同，不會撞號。
pub(super) fn parse_no_sequence(no: &str, prefix: &str) -> Option<i32> {
    let suffix = no.strip_prefix(prefix)?;
    if suffix.len() != 3 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    suffix.parse::<i32>().ok()
}

/// 將前綴與流水號格式化為 3 位補零編號。
/// 例如：`format_protocol_no("APIG-115", 7)` → `"APIG-115007"`
pub(super) fn format_protocol_no(prefix: &str, seq: i32) -> String {
    format!("{}{:03}", prefix, seq)
}

/// 已使用的 APIG 編號：審查中的在 `iacuc_no`，核准後移到 `application_no`。
/// 兩處都要算，否則核准後保留下來的申請編號會被下一份新申請重複使用。
const USED_APIG_NOS_SQL: &str = "SELECT iacuc_no FROM protocols WHERE iacuc_no LIKE $1 \
     UNION SELECT application_no FROM protocols WHERE application_no LIKE $1";

/// 核准換發 PIG 編號時要保留的申請編號；不是由 APIG 換發時回 `None`。
pub(super) fn application_no_to_keep<'a>(
    current: Option<&'a str>,
    new: Option<&str>,
) -> Option<&'a str> {
    current.filter(|no| no.starts_with("APIG-") && new.is_some_and(|n| n.starts_with("PIG-")))
}

impl ProtocolService {
    /// 計畫進入 `to` 狀態後應有的編號：送審與行政預審用 APIG，核准用 PIG，其餘沿用。
    ///
    /// 已有對應編號就不重新產生。暫停復原也因此沿用原本的 PIG 編號——該編號已綁定動物
    /// iacuc_no 與客戶代碼，重新產生會讓既有綁定變成孤兒。
    pub(super) async fn iacuc_no_for_status_tx(
        tx: &mut Transaction<'_, Postgres>,
        current: Option<&str>,
        to: ProtocolStatus,
    ) -> Result<Option<String>> {
        let has = |prefix: &str| current.is_some_and(|no| no.starts_with(prefix));
        match to {
            ProtocolStatus::Submitted | ProtocolStatus::PreReview if !has("APIG-") => {
                Self::generate_apig_no(tx).await.map(Some)
            }
            _ if to.is_approved() && !has("PIG-") => Self::generate_iacuc_no(tx).await.map(Some),
            _ => Ok(current.map(str::to_string)),
        }
    }

    /// Pool-based wrapper：在獨立 mini-tx 內呼叫 `generate_apig_no`。
    ///
    /// **注意**：這是 **partial** race protection。advisory lock 序列化 gen 階段，
    /// 但 gen commit 後到呼叫者執行 UPDATE 前仍有短暫視窗。完整 race 修復需要
    /// 呼叫者本身是 transaction-aware（見 R26-7 `change_status` 完整重構）。
    /// `submit()` 已是 tx-aware 不走此 wrapper。
    pub(super) async fn generate_apig_no_pool(pool: &sqlx::PgPool) -> Result<String> {
        let mut tx = pool.begin().await?;
        let no = Self::generate_apig_no(&mut tx).await?;
        tx.commit().await?;
        Ok(no)
    }

    /// Pool-based wrapper for `generate_apig_nos_batch`。
    pub(super) async fn generate_apig_nos_batch_pool(
        pool: &sqlx::PgPool,
        count: usize,
    ) -> Result<Vec<String>> {
        let mut tx = pool.begin().await?;
        let nos = Self::generate_apig_nos_batch(&mut tx, count).await?;
        tx.commit().await?;
        Ok(nos)
    }

    /// 生成 APIG 編號（`APIG-{ROC}{03}`，ROC = 西元年 - 1911）。
    ///
    /// 需 transaction 參數以支援 advisory lock —— lock 讓兩個同時核准計畫
    /// 的 request 序列化執行，避免 `max + 1` read-modify-write 產生重複
    /// 編號（對應 CRIT-01）。
    ///
    /// 注意：查詢時**同時考慮 APIG-* 與 PIG-*** 的流水號，避免重複使用
    /// 已經轉換為 PIG 的編號（例如 APIG-115001 approved 後成為 PIG-115001，
    /// 流水號 001 就不應再被新的 APIG 使用）。
    pub(super) async fn generate_apig_no(tx: &mut Transaction<'_, Postgres>) -> Result<String> {
        acquire_numbering_lock(tx).await?;

        let now = Utc::now();
        use chrono::Datelike;
        let roc_year = now.year() - 1911;

        let apig_prefix = format!("APIG-{}", roc_year);
        let apig_nos: Vec<String> = sqlx::query_scalar(USED_APIG_NOS_SQL)
            .bind(format!("{}%", apig_prefix))
            .fetch_all(&mut **tx)
            .await?;

        let iacuc_prefix = format!("PIG-{}", roc_year);
        let iacuc_nos: Vec<String> = sqlx::query_scalar(
            "SELECT iacuc_no FROM protocols WHERE iacuc_no LIKE $1 AND iacuc_no IS NOT NULL",
        )
        .bind(format!("{}%", iacuc_prefix))
        .fetch_all(&mut **tx)
        .await?;

        // 合併 APIG + PIG 的流水號找最大值
        let max_seq = apig_nos
            .iter()
            .filter_map(|no| parse_no_sequence(no, &apig_prefix))
            .chain(
                iacuc_nos
                    .iter()
                    .filter_map(|no| parse_no_sequence(no, &iacuc_prefix)),
            )
            .max();

        let seq = max_seq.map(|s| s + 1).unwrap_or(1);

        if seq > 999 {
            return Err(AppError::Internal(
                "APIG 編號流水號已達上限（999），無法生成新編號".to_string(),
            ));
        }

        Ok(format_protocol_no(&apig_prefix, seq))
    }

    /// 批量生成 N 個 APIG 編號（單一 tx + 單次 lock）。
    ///
    /// 注意：批量場景已序列化成 tx 內操作，之前的 `tokio::try_join!` 不適用
    /// （單一 `&mut Transaction` 不可同時被兩個 future 借用），改為循序等候
    /// 兩個 SELECT。效能影響極小（批量核准很罕見）。
    pub(super) async fn generate_apig_nos_batch(
        tx: &mut Transaction<'_, Postgres>,
        count: usize,
    ) -> Result<Vec<String>> {
        if count == 0 {
            return Ok(Vec::new());
        }

        acquire_numbering_lock(tx).await?;

        let now = Utc::now();
        use chrono::Datelike;
        let roc_year = now.year() - 1911;

        let apig_prefix = format!("APIG-{}", roc_year);
        let iacuc_prefix = format!("PIG-{}", roc_year);

        // 序列化執行（tx 不可被兩個 future 同時借用）
        let apig_nos: Vec<String> = sqlx::query_scalar(USED_APIG_NOS_SQL)
            .bind(format!("{}%", apig_prefix))
            .fetch_all(&mut **tx)
            .await?;
        let iacuc_nos: Vec<String> = sqlx::query_scalar(
            "SELECT iacuc_no FROM protocols WHERE iacuc_no LIKE $1 AND iacuc_no IS NOT NULL",
        )
        .bind(format!("{}%", iacuc_prefix))
        .fetch_all(&mut **tx)
        .await?;

        let mut all_used: Vec<i32> = apig_nos
            .iter()
            .filter_map(|no| parse_no_sequence(no, &apig_prefix))
            .chain(
                iacuc_nos
                    .iter()
                    .filter_map(|no| parse_no_sequence(no, &iacuc_prefix)),
            )
            .collect();
        all_used.sort_unstable();

        let max_seq = all_used.last().copied().unwrap_or(0);
        let start = max_seq + 1;

        if start + count as i32 - 1 > 999 {
            return Err(AppError::Internal(
                "APIG 編號流水號將超過上限（999）".to_string(),
            ));
        }

        Ok((start..start + count as i32)
            .map(|seq| format_protocol_no(&apig_prefix, seq))
            .collect())
    }

    /// 生成 IACUC 編號（`PIG-{ROC}{03}`，approved 計畫使用）。
    ///
    /// 需 transaction 參數以支援 advisory lock（對應 CRIT-01，同 `generate_apig_no`）。
    pub(super) async fn generate_iacuc_no(tx: &mut Transaction<'_, Postgres>) -> Result<String> {
        acquire_numbering_lock(tx).await?;

        let now = Utc::now();
        use chrono::Datelike;
        let roc_year = now.year() - 1911;

        let prefix = format!("PIG-{}", roc_year);
        let iacuc_nos: Vec<String> = sqlx::query_scalar(
            "SELECT iacuc_no FROM protocols WHERE iacuc_no LIKE $1 AND iacuc_no IS NOT NULL",
        )
        .bind(format!("{}%", prefix))
        .fetch_all(&mut **tx)
        .await?;

        let max_seq = iacuc_nos
            .iter()
            .filter_map(|no| parse_no_sequence(no, &prefix))
            .max();

        let seq = max_seq.map(|s| s + 1).unwrap_or(1);

        if seq > 999 {
            return Err(AppError::Internal(
                "IACUC 編號流水號已達上限（999），無法生成新編號".to_string(),
            ));
        }

        Ok(format_protocol_no(&prefix, seq))
    }
}

#[cfg(test)]
mod tests {
    use super::{application_no_to_keep, format_protocol_no, parse_no_sequence};

    #[test]
    fn test_application_no_to_keep_only_when_apig_becomes_pig() {
        let apig = Some("APIG-115005");
        assert_eq!(application_no_to_keep(apig, Some("PIG-115003")), apig);
        assert_eq!(application_no_to_keep(apig, apig), None);
        assert_eq!(
            application_no_to_keep(Some("PIG-115003"), Some("PIG-115003")),
            None
        );
        assert_eq!(application_no_to_keep(None, Some("PIG-115003")), None);
    }

    // --- parse_no_sequence ---

    #[test]
    fn test_parse_no_sequence_normal() {
        assert_eq!(parse_no_sequence("APIG-115001", "APIG-115"), Some(1));
        assert_eq!(parse_no_sequence("APIG-115042", "APIG-115"), Some(42));
        assert_eq!(parse_no_sequence("PIG-114017", "PIG-114"), Some(17));
    }

    #[test]
    fn test_parse_no_sequence_wrong_prefix() {
        assert_eq!(parse_no_sequence("APIG-115001", "PIG-115"), None);
        assert_eq!(parse_no_sequence("PIG-115001", "APIG-115"), None);
    }

    #[test]
    fn test_parse_no_sequence_non_numeric_suffix() {
        assert_eq!(parse_no_sequence("APIG-115abc", "APIG-115"), None);
        assert_eq!(parse_no_sequence("APIG-115", "APIG-115"), None);
    }

    #[test]
    fn test_parse_no_sequence_exact_prefix() {
        // 前綴長度等於字串長度（無後綴）應回 None
        assert_eq!(parse_no_sequence("PIG-115", "PIG-115"), None);
    }

    #[test]
    fn test_parse_no_sequence_rejects_non_three_digit_suffix() {
        // 多於或少於 3 碼都不算流水號：多一碼的舊編號不得把上限墊爆
        assert_eq!(parse_no_sequence("PIG-1150012", "PIG-115"), None);
        assert_eq!(parse_no_sequence("PIG-11512345", "PIG-115"), None);
        assert_eq!(parse_no_sequence("PIG-11501", "PIG-115"), None);
        // 帶符號、帶分隔符也不算
        assert_eq!(parse_no_sequence("PIG-115+12", "PIG-115"), None);
        assert_eq!(parse_no_sequence("PIG-115-01", "PIG-115"), None);
        // 剛好 3 碼的邊界值
        assert_eq!(parse_no_sequence("PIG-115000", "PIG-115"), Some(0));
        assert_eq!(parse_no_sequence("PIG-115999", "PIG-115"), Some(999));
    }

    #[test]
    fn test_parse_no_sequence_roundtrip_with_format() {
        // 產生端與解析端格式一致
        for seq in [1, 42, 999] {
            assert_eq!(
                parse_no_sequence(&format_protocol_no("APIG-115", seq), "APIG-115"),
                Some(seq)
            );
        }
    }

    // --- format_protocol_no ---

    #[test]
    fn test_format_protocol_no_zero_pad() {
        assert_eq!(format_protocol_no("APIG-115", 1), "APIG-115001");
        assert_eq!(format_protocol_no("PIG-114", 17), "PIG-114017");
        assert_eq!(format_protocol_no("APIG-115", 999), "APIG-115999");
    }

    #[test]
    fn test_format_protocol_no_over_three_digits() {
        // 超過 999 時不補零（溢位由呼叫端阻擋）
        assert_eq!(format_protocol_no("PIG-115", 1000), "PIG-1151000");
    }
}
