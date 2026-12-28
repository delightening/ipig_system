// HR 加班管理

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::{
        audit_diff::DataDiff, CompTimeBalance, CreateOvertimeRequest, OvertimeQuery,
        OvertimeRecord, OvertimeWithUser, PaginatedResponse, UpdateOvertimeRequest,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, StageEntity,
    },
    Result,
};

use super::HrService;

/// 假日加班的倍率（SOP AD-03-03 §6.2.2.2、§6.2.3.2：按平日每小時工資額加倍發給）。
pub const HOLIDAY_OT_MULTIPLIER: f64 = 2.0;

/// 工作性質：加班（依倍率計算）。
pub const WORK_KIND_OVERTIME: &str = "overtime";

/// 工作性質：值班（另計值班費，只記實際起訖與時數，不套加班倍率）。
pub const WORK_KIND_DUTY: &str = "duty";

/// 依加班類型回傳倍率（本系統只記倍率與時數，不計算金額）。
/// A=平日：倍率依分段記在 tier1/tier2，本欄固定 1.0；
/// B=例假日、C=國定假日、D=天災：加倍。值班不套倍率，由呼叫端給 1.0。
pub(super) fn overtime_multiplier(overtime_type: &str) -> f64 {
    match overtime_type {
        "B" | "C" | "D" => HOLIDAY_OT_MULTIPLIER,
        _ => 1.0,
    }
}

// ============================================================
// 勞基法合規常數
// ============================================================

/// 勞基法 §30：每日標準工時上限 8 小時
pub const DAILY_REGULAR_HOURS: f64 = 8.0;

/// 勞基法 §30：每週標準工時上限 40 小時
pub const WEEKLY_REGULAR_HOURS: f64 = 40.0;

/// 勞基法 §32：每月加班時數上限 46 小時
pub const MONTHLY_OVERTIME_LIMIT: f64 = 46.0;

/// 勞基法 §32：特殊情況每月加班上限 54 小時（需勞資協議）。
/// 另規定每三個月上限 138 小時（46×3），若未來實作季度檢查再補常數。
pub const MONTHLY_OVERTIME_LIMIT_EXTENDED: f64 = 54.0;

/// 平日加班分段結果
#[derive(Debug, Clone, serde::Serialize)]
pub struct WeekdayOvertimeTiers {
    /// 前 2 小時
    pub tier1_hours: f64,
    /// 超過 2 小時
    pub tier2_hours: f64,
    /// 總時數
    pub total_hours: f64,
}

/// 勞基法 §24：平日加班分段計算。
/// - 前 2 小時為第一段
/// - 超過 2 小時為第二段
///
/// 不做任何捨入：加班照實際分鐘計算（使用者 2026-12-24 決定，取代半小時捨入）。
pub fn split_weekday_overtime(hours: f64) -> WeekdayOvertimeTiers {
    let total = hours.max(0.0);
    WeekdayOvertimeTiers {
        tier1_hours: total.min(2.0),
        tier2_hours: (total - 2.0).max(0.0),
        total_hours: total,
    }
}

/// 加班類型代碼：A=平日加班（走加班費分段計算）。
pub const OVERTIME_TYPE_WEEKDAY: &str = "A";

/// 勞基法 §24：平日加班前 2 小時的加給係數（使用者 2026-12-24 決定用分數，不用 1.33、1.66）。
pub const WEEKDAY_OT_TIER1_MULTIPLIER: f64 = 4.0 / 3.0;

/// 勞基法 §24：平日加班超過 2 小時的加給係數（使用者 2026-12-24 決定用分數，不用 1.33、1.66）。
pub const WEEKDAY_OT_TIER2_MULTIPLIER: f64 = 5.0 / 3.0;

const MINUTES_PER_DAY: i64 = 24 * 60;

/// 起訖分鐘數（自午夜起算）換算為實際時數，不捨入；結束早於開始視為隔天結束。
pub(super) fn hours_from_minutes(start_minutes: i64, end_minutes: i64) -> f64 {
    (end_minutes - start_minutes).rem_euclid(MINUTES_PER_DAY) as f64 / 60.0
}

/// 組合起訖時間：當地時刻、標成 UTC 儲存。結束早於開始時，結束落在隔天；
/// 整筆仍歸屬開始那天（`overtime_date`）。
fn overtime_span(
    date: NaiveDate,
    start: NaiveTime,
    end: NaiveTime,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let end_date = if end < start {
        date + chrono::Duration::days(1)
    } else {
        date
    };
    (
        Utc.from_utc_datetime(&date.and_time(start)),
        Utc.from_utc_datetime(&end_date.and_time(end)),
    )
}

/// 平日加班加權係數時數 = tier1×(1又1/3) + tier2×(1又2/3)。
/// 供薪資模組換算加班費（加班費 = 加權係數時數 × 時薪）。
pub fn weekday_overtime_weighted_hours(tiers: &WeekdayOvertimeTiers) -> f64 {
    tiers.tier1_hours * WEEKDAY_OT_TIER1_MULTIPLIER
        + tiers.tier2_hours * WEEKDAY_OT_TIER2_MULTIPLIER
}

/// 加班上限驗證結果
#[derive(Debug, Clone, serde::Serialize)]
pub struct OvertimeLimitCheck {
    /// 本月已累計加班時數
    pub monthly_total: f64,
    /// 本次申請時數
    pub requested_hours: f64,
    /// 合併後總時數
    pub projected_total: f64,
    /// 是否超過標準上限 (46hr)
    pub exceeds_standard_limit: bool,
    /// 是否超過特殊上限 (54hr)
    pub exceeds_extended_limit: bool,
    /// 警告訊息（空表示通過）
    pub warnings: Vec<String>,
}

/// 工時驗證結果
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkHoursValidation {
    /// 當日實際工時
    pub daily_hours: f64,
    /// 本週累計工時
    pub weekly_hours: f64,
    /// 是否超過每日標準 (8hr)
    pub exceeds_daily_limit: bool,
    /// 是否超過每週標準 (40hr)
    pub exceeds_weekly_limit: bool,
    /// 建議加班時數（超出 8 小時部分）
    pub suggested_overtime_hours: f64,
    /// 警告訊息
    pub warnings: Vec<String>,
}

/// 加班單狀態的中文標籤（供錯誤訊息使用；前端另有一份 OVERTIME_STATUS_NAMES）。
pub(super) fn overtime_status_label(status: &str) -> &str {
    match status {
        "draft" => "草稿",
        "pending" | "pending_admin_staff" => "待行政審核",
        "pending_admin" => "待負責人審核",
        "approved" => "已核准",
        "rejected" => "已駁回",
        "voided" => "已作廢",
        other => other,
    }
}

/// 依加班類型回傳補休時數。
/// C/D 類型固定給 8 小時，其餘為 0。
pub(super) fn comp_time_hours_for_type(overtime_type: &str) -> f64 {
    match overtime_type {
        "C" | "D" => 8.0,
        _ => 0.0,
    }
}

/// 由類型、性質與起訖時間推得的所有計算欄位。建立與修改共用，避免改了時間卻沒重算。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OvertimeFigures {
    pub hours: f64,
    pub tier1_hours: f64,
    pub tier2_hours: f64,
    /// 時數 × 倍率（平日分段加總、假日加倍）；值班為 0，因值班費另計。
    pub weighted_hours: f64,
    pub calc_unit: &'static str,
    pub multiplier: f64,
    pub comp_time_hours: f64,
}

/// 驗證輸入並計算時數、分段與倍率。
pub(super) fn compute_overtime_figures(
    overtime_type: &str,
    work_kind: &str,
    start: NaiveTime,
    end: NaiveTime,
) -> Result<OvertimeFigures> {
    if !matches!(overtime_type, "A" | "B" | "C" | "D") {
        return Err(AppError::Validation("無效的加班類型".into()));
    }
    if work_kind != WORK_KIND_OVERTIME && work_kind != WORK_KIND_DUTY {
        return Err(AppError::Validation("無效的工作性質".into()));
    }
    let is_weekday = overtime_type == OVERTIME_TYPE_WEEKDAY;
    let is_duty = work_kind == WORK_KIND_DUTY;
    if is_weekday && is_duty {
        return Err(AppError::Validation(
            "平日只能登錄加班，不能登錄值班".into(),
        ));
    }

    let minutes = |t: NaiveTime| t.hour() as i64 * 60 + t.minute() as i64;
    let hours = hours_from_minutes(minutes(start), minutes(end));
    if hours <= 0.0 {
        return Err(AppError::Validation("開始時間和結束時間不能相同".into()));
    }

    let multiplier = if is_duty {
        1.0
    } else {
        overtime_multiplier(overtime_type)
    };
    let tiers = split_weekday_overtime(if is_weekday { hours } else { 0.0 });
    let weighted_hours = if is_duty {
        0.0
    } else if is_weekday {
        weekday_overtime_weighted_hours(&tiers)
    } else {
        hours * multiplier
    };

    Ok(OvertimeFigures {
        hours,
        tier1_hours: tiers.tier1_hours,
        tier2_hours: tiers.tier2_hours,
        weighted_hours,
        calc_unit: if is_duty { "day" } else { "hour" },
        multiplier,
        comp_time_hours: comp_time_hours_for_type(overtime_type),
    })
}

/// 稽核紀錄的顯示名稱。
fn overtime_audit_display(record: &OvertimeRecord) -> String {
    let kind = if record.work_kind == WORK_KIND_DUTY {
        "值班"
    } else {
        "加班"
    };
    format!(
        "{} {} {} ({}h)",
        record.overtime_date, record.overtime_type, kind, record.hours
    )
}

/// 行政審核中。新送出的單不再進入這一關；保留供既有單據走完流程。
const STATUS_PENDING_STAFF: &str = "pending_admin_staff";

/// 待負責人終審。
const STATUS_PENDING_FINAL: &str = "pending_admin";

fn has_role(user: &CurrentUser, code: &str) -> bool {
    user.roles.iter().any(|r| r == code)
}

/// 行政關：行政人員或管理員。
fn can_review_staff_stage(user: &CurrentUser) -> bool {
    user.is_admin() || has_role(user, crate::constants::ROLE_ADMIN_STAFF)
}

/// 終審關：必須在合法核准人名單內。名單為空（每個人都批過前關）時放行負責人或
/// 管理員代批，免得單一審批人的組織把單卡死。
fn can_review_final_stage(user: &CurrentUser, eligible: &[Uuid]) -> bool {
    if eligible.is_empty() {
        return user.is_admin() || has_role(user, crate::constants::ROLE_DIRECTOR);
    }
    eligible.contains(&user.id)
}

impl HrService {
    // ============================================
    // Overtime
    // ============================================

    pub async fn list_overtime(
        pool: &PgPool,
        query: &OvertimeQuery,
        current_user: &crate::middleware::CurrentUser,
    ) -> Result<PaginatedResponse<OvertimeWithUser>> {
        let page = query.page.unwrap_or(1);
        let per_page = query.per_page.unwrap_or(50).min(500);
        let offset = (page - 1) * per_page;

        // Handle comma-separated status values (e.g., "pending_admin_staff,pending_admin")
        let total: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*) FROM overtime_records
            WHERE ($1::uuid IS NULL OR user_id = $1)
              AND ($2::text IS NULL OR status = ANY(string_to_array($2, ',')))
              AND ($3::date IS NULL OR overtime_date >= $3)
              AND ($4::date IS NULL OR overtime_date <= $4)
            "#,
        )
        .bind(query.user_id)
        .bind(&query.status)
        .bind(query.from)
        .bind(query.to)
        .fetch_one(pool)
        .await?;

        let mut data = sqlx::query_as::<_, OvertimeWithUser>(
            r#"
            SELECT
                o.id, o.user_id, u.email as user_email, u.display_name as user_name,
                o.overtime_date, o.start_time, o.end_time, o.hours,
                o.overtime_type, o.work_kind, o.multiplier, o.comp_time_hours, o.comp_time_expires_at,
                o.status, o.reason, o.void_reason
            FROM overtime_records o
            INNER JOIN users u ON o.user_id = u.id
            WHERE ($1::uuid IS NULL OR o.user_id = $1)
              AND ($2::text IS NULL OR o.status = ANY(string_to_array($2, ',')))
              AND ($3::date IS NULL OR o.overtime_date >= $3)
              AND ($4::date IS NULL OR o.overtime_date <= $4)
            ORDER BY o.overtime_date DESC
            LIMIT $5 OFFSET $6
            "#,
        )
        .bind(query.user_id)
        .bind(&query.status)
        .bind(query.from)
        .bind(query.to)
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await?;

        // R72-2：逐列計算「當前使用者是否可核准」，與 approve_overtime handler 授權邏輯一致
        // （加班無部門主管階段）。
        let final_ids: Vec<Uuid> = data
            .iter()
            .filter(|r| r.status == STATUS_PENDING_FINAL)
            .map(|r| r.id)
            .collect();
        let eligible = if final_ids.is_empty() {
            std::collections::HashMap::new()
        } else {
            Self::final_stage_eligible_approvers(pool, &final_ids).await?
        };
        for row in &mut data {
            // 不可審核自己的申請由服務端強制執行，這裡只是不顯示注定失敗的按鈕。
            row.can_approve = row.user_id != current_user.id
                && match row.status.as_str() {
                    STATUS_PENDING_STAFF => can_review_staff_stage(current_user),
                    STATUS_PENDING_FINAL => can_review_final_stage(
                        current_user,
                        eligible.get(&row.id).map_or(&[][..], Vec::as_slice),
                    ),
                    _ => false,
                };
        }

        // 「卡在誰」整頁批次補算：只送待審中的 id 進去，候選名單每關只查一次
        // （見 services/pending_owner）。與上面的 can_approve 同源——兩者都出自
        // overtime.rs:247-249 的那組判準。
        let pending_ids: Vec<Uuid> = data
            .iter()
            .filter(|r| r.status.starts_with("pending_admin"))
            .map(|r| r.id)
            .collect();
        if !pending_ids.is_empty() {
            let mut owners =
                crate::services::pending_owner::resolve_for_overtime(pool, &pending_ids).await?;
            for row in &mut data {
                row.pending_owner = owners.remove(&row.id);
            }
        }

        Ok(PaginatedResponse::new(data, total.0, page, per_page))
    }

    pub async fn get_overtime(
        pool: &PgPool,
        id: Uuid,
        current_user: &CurrentUser,
    ) -> Result<OvertimeWithUser> {
        let record = sqlx::query_as::<_, OvertimeWithUser>(
            r#"
            SELECT 
                o.id, o.user_id, u.email as user_email, u.display_name as user_name,
                o.overtime_date, o.start_time, o.end_time, o.hours,
                o.overtime_type, o.work_kind, o.multiplier, o.comp_time_hours, o.comp_time_expires_at,
                o.status, o.reason, o.void_reason
            FROM overtime_records o
            INNER JOIN users u ON o.user_id = u.id
            WHERE o.id = $1
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;

        let has_view_all = current_user.has_permission("hr.overtime.view_all");
        let is_owner = record.user_id == current_user.id;
        if !has_view_all && !is_owner {
            return Err(AppError::Forbidden("無權存取此加班紀錄".into()));
        }

        Ok(record)
    }

    pub async fn create_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        payload: &CreateOvertimeRequest,
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let user_id = user.id;

        let (start_datetime, end_datetime) =
            overtime_span(payload.overtime_date, payload.start_time, payload.end_time);

        let work_kind = payload.work_kind.as_deref().unwrap_or(WORK_KIND_OVERTIME);
        let figures = compute_overtime_figures(
            &payload.overtime_type,
            work_kind,
            payload.start_time,
            payload.end_time,
        )?;
        let expires_at = payload.overtime_date + chrono::Duration::days(365);

        let id = Uuid::new_v4();
        let mut tx = pool.begin().await?;

        // R86-2：補登腳本中斷後重跑會把同一時段建成兩筆，兩筆各自核准就各授一份補休。
        // 這裡先查一次是為了給得出「撞到哪一筆」的訊息；真正的防線是 migration 142 的
        // partial unique index（並發重送時 check-then-insert 擋不住）。
        Self::ensure_no_duplicate_overtime(
            &mut tx,
            user_id,
            payload.overtime_date,
            start_datetime,
            end_datetime,
        )
        .await?;

        let record = sqlx::query_as::<_, OvertimeRecord>(
            r#"
            INSERT INTO overtime_records (
                id, user_id, overtime_date, start_time, end_time, hours,
                overtime_type, multiplier, comp_time_hours, comp_time_expires_at,
                calc_unit, tier1_hours, tier2_hours, weighted_hours,
                status, reason, work_kind
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'draft', $15, $16)
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(user_id)
        .bind(payload.overtime_date)
        .bind(start_datetime)
        .bind(end_datetime)
        .bind(figures.hours)
        .bind(&payload.overtime_type)
        .bind(figures.multiplier)
        .bind(figures.comp_time_hours)
        .bind(expires_at)
        .bind(figures.calc_unit)
        .bind(figures.tier1_hours)
        .bind(figures.tier2_hours)
        .bind(figures.weighted_hours)
        .bind(&payload.reason)
        .bind(work_kind)
        .fetch_one(&mut *tx)
        .await?;

        let display = overtime_audit_display(&record);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_CREATE",
                entity: Some(AuditEntity::new("overtime_record", record.id, &display)),
                data_diff: Some(DataDiff::create_only(&record)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;

        Self::get_overtime_inner(pool, id).await
    }

    /// 同一人、同一天、同一起訖時間是否已有有效加班單（駁回／作廢的不算）。
    ///
    /// 對應 migration 142 的 `idx_overtime_records_no_duplicate`——條件必須與該索引一致，
    /// 否則會出現「應用層放行、DB 擋下」的 500。
    async fn ensure_no_duplicate_overtime(
        conn: &mut sqlx::PgConnection,
        user_id: Uuid,
        overtime_date: NaiveDate,
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
    ) -> Result<()> {
        let existing: Option<(String,)> = sqlx::query_as(
            r#"
            SELECT status FROM overtime_records
            WHERE user_id = $1
              AND overtime_date = $2
              AND start_time = $3
              AND end_time = $4
              AND status NOT IN ('rejected', 'voided')
            LIMIT 1
            "#,
        )
        .bind(user_id)
        .bind(overtime_date)
        .bind(start_time)
        .bind(end_time)
        .fetch_optional(conn)
        .await?;

        match existing {
            Some((status,)) => Err(AppError::Conflict(format!(
                "{} 這個時段已有一筆加班紀錄（{}），請勿重複建立",
                overtime_date,
                overtime_status_label(&status)
            ))),
            None => Ok(()),
        }
    }

    pub async fn update_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateOvertimeRequest,
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, OvertimeRecord>(
            "SELECT * FROM overtime_records WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("加班紀錄不存在".into()))?;

        if before.user_id != user.id && !user.is_admin() {
            return Err(AppError::Forbidden("無權修改他人的加班紀錄".into()));
        }

        if before.status != "draft" {
            return Err(AppError::BusinessRule("僅草稿狀態的加班可更新".into()));
        }

        // 時間以「當地時刻、標成 UTC」儲存（見 overtime_span），故直接取 naive time 沿用。
        let start = payload
            .start_time
            .unwrap_or_else(|| before.start_time.time());
        let end = payload.end_time.unwrap_or_else(|| before.end_time.time());
        let overtime_type = payload
            .overtime_type
            .as_deref()
            .unwrap_or(&before.overtime_type);
        let work_kind = payload.work_kind.as_deref().unwrap_or(&before.work_kind);
        let figures = compute_overtime_figures(overtime_type, work_kind, start, end)?;
        let (start_datetime, end_datetime) = overtime_span(before.overtime_date, start, end);

        let after = sqlx::query_as::<_, OvertimeRecord>(
            r#"
            UPDATE overtime_records
            SET start_time = $2, end_time = $3, overtime_type = $4, work_kind = $5,
                reason = COALESCE($6, reason), hours = $7, multiplier = $8,
                comp_time_hours = $9, calc_unit = $10, tier1_hours = $11,
                tier2_hours = $12, weighted_hours = $13, updated_at = NOW()
            WHERE id = $1 AND status = 'draft'
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(start_datetime)
        .bind(end_datetime)
        .bind(overtime_type)
        .bind(work_kind)
        .bind(&payload.reason)
        .bind(figures.hours)
        .bind(figures.multiplier)
        .bind(figures.comp_time_hours)
        .bind(figures.calc_unit)
        .bind(figures.tier1_hours)
        .bind(figures.tier2_hours)
        .bind(figures.weighted_hours)
        .fetch_one(&mut *tx)
        .await?;

        let display = overtime_audit_display(&after);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_UPDATE",
                entity: Some(AuditEntity::new("overtime_record", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;

        Self::get_overtime_inner(pool, id).await
    }

    pub async fn delete_overtime(pool: &PgPool, actor: &ActorContext, id: Uuid) -> Result<()> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, OvertimeRecord>(
            "SELECT * FROM overtime_records WHERE id = $1 AND status = 'draft' FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("加班紀錄不存在或非草稿狀態".into()))?;

        if before.user_id != user.id && !user.is_admin() {
            return Err(AppError::Forbidden("無權刪除他人的加班紀錄".into()));
        }

        sqlx::query("DELETE FROM overtime_records WHERE id = $1 AND status = 'draft'")
            .bind(id)
            .execute(&mut *tx)
            .await?;

        let display = overtime_audit_display(&before);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_DELETE",
                entity: Some(AuditEntity::new("overtime_record", before.id, &display)),
                data_diff: Some(DataDiff::delete_only(&before)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;

        Ok(())
    }

    pub async fn submit_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, OvertimeRecord>(
            "SELECT * FROM overtime_records WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("加班紀錄不存在".into()))?;

        if before.user_id != user.id && !user.is_admin() {
            return Err(AppError::Forbidden("無權送審他人的加班紀錄".into()));
        }

        if before.status != "draft" {
            return Err(AppError::BusinessRule("僅草稿狀態的加班可送審".into()));
        }

        let after = sqlx::query_as::<_, OvertimeRecord>(
            r#"
            UPDATE overtime_records
            SET status = 'pending_admin', submitted_at = NOW(), updated_at = NOW()
            WHERE id = $1 AND status = 'draft'
            RETURNING *
            "#,
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;

        let display = overtime_audit_display(&after);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_SUBMIT",
                entity: Some(AuditEntity::new("overtime_record", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Overtime(id)).await;

        Self::get_overtime_inner(pool, id).await
    }

    /// 此人是否已在本單「核准」過任一關卡（SoD 判定基礎）。
    ///
    /// 對照 `leave.rs::has_prior_approval`。加班只有兩關且無代理確認關卡，
    /// 故不需排除 PENDING_PROXY 之類的中性動作。
    async fn has_prior_overtime_approval(
        conn: &mut sqlx::PgConnection,
        overtime_id: Uuid,
        user_id: Uuid,
    ) -> Result<bool> {
        let exists: (bool,) = sqlx::query_as(
            r#"SELECT EXISTS(
                SELECT 1 FROM overtime_approvals
                WHERE overtime_record_id = $1 AND approver_id = $2 AND action = 'APPROVE'
            )"#,
        )
        .bind(overtime_id)
        .bind(user_id)
        .fetch_one(conn)
        .await?;
        Ok(exists.0)
    }

    /// 終審關目前的合法核准人：在職**負責人**（DIRECTOR）、非申請人本人、且未核准過本單。
    /// 沒有這樣的負責人時（例如負責人自己的加班單），才由符合同樣條件的管理員代批。
    ///
    /// 這是「終審關卡在誰手上」的**權威來源**——`approve_overtime` 的 SoD 守衛與
    /// `services/pending_owner/hr.rs` 的候選名單都建在這上面，不各寫一份條件。
    /// 對照 `leave.rs::director_eligible_directors`，那邊早就是這個形狀；加班沒有，
    /// 於是 pending_owner 手刻了一份而刻歪（CodeRabbit 於 #30 指出）。
    ///
    /// 一次算多筆：pending_owner 要對一整頁的加班單解析，逐筆 roundtrip 划不來。
    ///
    /// **回傳契約**：`overtime_records` 裡存在的 id **一律有一筆**，查無合法人選時
    /// 對應**空 Vec**；不存在的 id 才會缺席。用 `LEFT JOIN LATERAL` 就是為了這個——
    /// 若改成內層 JOIN，「無人可簽」會退化成「查無此單」，兩者在呼叫端的意思完全不同：
    /// 前者要觸發卡關代批，後者什麼都不該做。
    ///
    /// ⚠️ 這個區分原本只存在於註解裡，而 `pending_owner` 的退回邏輯正好也接受
    /// 缺席，所以**兩種寫法在當時都會通過測試**——mutation 打不到那條路才發現。
    /// `pub` 而非 `pub(crate)`：整合測試是獨立 crate，必須看得到它才能直接釘住
    /// 「守衛與名單同源」這個不變式（`tests/pending_owner_overtime_sod.rs`）。
    pub async fn final_stage_eligible_approvers(
        executor: impl sqlx::PgExecutor<'_>,
        overtime_ids: &[Uuid],
    ) -> Result<std::collections::HashMap<Uuid, Vec<Uuid>>> {
        let rows: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
            r#"
            SELECT o.id, eligible.user_id
            FROM overtime_records o
            LEFT JOIN LATERAL (
                SELECT u.id AS user_id,
                       BOOL_OR(r.code = $2) AS is_director,
                       BOOL_OR(BOOL_OR(r.code = $2)) OVER () AS has_director
                FROM users u
                JOIN user_roles ur ON ur.user_id = u.id
                JOIN roles r ON r.id = ur.role_id
                WHERE r.code IN ($2, $3, $4)
                  AND u.is_active = true AND u.deleted_at IS NULL
                  AND u.id <> o.user_id
                  AND NOT EXISTS (
                    SELECT 1 FROM overtime_approvals oa
                    WHERE oa.overtime_record_id = o.id AND oa.approver_id = u.id
                      AND oa.action = 'APPROVE'
                  )
                GROUP BY u.id
            ) eligible ON eligible.is_director OR NOT eligible.has_director
            WHERE o.id = ANY($1)
            "#,
        )
        .bind(overtime_ids)
        .bind(crate::constants::ROLE_DIRECTOR)
        .bind(crate::constants::ROLE_SYSTEM_ADMIN)
        .bind(crate::constants::ROLE_ADMIN_LEGACY)
        .fetch_all(executor)
        .await?;

        let mut map: std::collections::HashMap<Uuid, Vec<Uuid>> = std::collections::HashMap::new();
        for (record_id, user_id) in rows {
            // 單一 NULL 列＝這筆存在但無人可簽 → 留下空 Vec，不是缺席。
            let entry = map.entry(record_id).or_default();
            if let Some(user_id) = user_id {
                entry.push(user_id);
            }
        }
        Ok(map)
    }

    /// 目前這一關是否輪到此人審核；核准與駁回共用同一組判準。
    async fn ensure_can_review_overtime(
        conn: &mut sqlx::PgConnection,
        record: &OvertimeRecord,
        user: &CurrentUser,
    ) -> Result<()> {
        if record.status == STATUS_PENDING_STAFF {
            return if can_review_staff_stage(user) {
                Ok(())
            } else {
                Err(AppError::Forbidden("此階段需要行政審核".into()))
            };
        }

        let mut eligible = Self::final_stage_eligible_approvers(&mut *conn, &[record.id]).await?;
        let eligible = eligible.remove(&record.id).unwrap_or_default();
        if can_review_final_stage(user, &eligible) {
            return Ok(());
        }
        if Self::has_prior_overtime_approval(conn, record.id, user.id).await? {
            return Err(AppError::BusinessRule(
                "職責分離：您已核准本單前一關卡，終審請由其他負責人進行".into(),
            ));
        }
        Err(AppError::Forbidden("此階段需要負責人審核".into()))
    }

    /// 目前這一關該通知誰（通知 resolver `overtime_current_stage_approvers` 用）。
    /// 走 pending_owner 同一組判準；非待審狀態回空。
    pub async fn current_overtime_stage_approvers(
        pool: &PgPool,
        overtime_id: Uuid,
    ) -> Result<Vec<Uuid>> {
        let row: Option<(String, Uuid)> =
            sqlx::query_as("SELECT status, user_id FROM overtime_records WHERE id = $1")
                .bind(overtime_id)
                .fetch_optional(pool)
                .await?;
        let Some((status, applicant_id)) = row else {
            return Ok(vec![]);
        };
        if status != STATUS_PENDING_FINAL {
            return Ok(vec![]);
        }
        let mut eligible = Self::final_stage_eligible_approvers(pool, &[overtime_id]).await?;
        let eligible = eligible.remove(&overtime_id).unwrap_or_default();
        if !eligible.is_empty() {
            return Ok(eligible);
        }
        Self::admin_roster(pool, applicant_id).await
    }

    /// 授出補休。同一人同一天的值班與加班分成兩筆登錄，但補假只有一天
    /// （SOP AD-03-03 §6.2.2.3「值班或加班另行補假一天」），第二筆起記 0。
    /// 回傳實際授出的時數。
    async fn grant_comp_time(
        conn: &mut sqlx::PgConnection,
        record: &OvertimeRecord,
    ) -> Result<OvertimeRecord> {
        Self::lock_comp_time_day(conn, record.user_id, record.overtime_date).await?;

        let record: OvertimeRecord = sqlx::query_as(
            r#"
            UPDATE overtime_records o
            SET comp_time_hours = CASE WHEN EXISTS (
                    SELECT 1 FROM comp_time_balances b
                    JOIN overtime_records s ON s.id = b.overtime_record_id
                    WHERE s.user_id = o.user_id AND s.overtime_date = o.overtime_date
                      AND s.id <> o.id AND s.status = 'approved' AND b.original_hours > 0
                ) THEN 0 ELSE o.comp_time_hours END
            WHERE o.id = $1
            RETURNING *
            "#,
        )
        .bind(record.id)
        .fetch_one(&mut *conn)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO comp_time_balances (
                id, user_id, overtime_record_id, original_hours, earned_date, expires_at
            ) VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(record.user_id)
        .bind(record.id)
        .bind(record.comp_time_hours)
        .bind(record.overtime_date)
        .bind(record.comp_time_expires_at)
        .execute(conn)
        .await?;
        Ok(record)
    }

    /// 作廢持有補休的那筆後，把當天的補假移給同日仍有效的另一筆（若有），
    /// 否則作廢其中一筆會連另一筆應得的補假一起消失。回傳移轉前後的紀錄供稽核。
    async fn transfer_comp_time_to_sibling(
        conn: &mut sqlx::PgConnection,
        voided: &OvertimeRecord,
    ) -> Result<Option<(OvertimeRecord, OvertimeRecord)>> {
        let sibling: Option<OvertimeRecord> = sqlx::query_as(
            r#"
            SELECT * FROM overtime_records
            WHERE user_id = $1 AND overtime_date = $2 AND id <> $3
              AND status = 'approved' AND comp_time_hours = 0
              AND overtime_type IN ('C', 'D')
            ORDER BY start_time LIMIT 1
            FOR UPDATE SKIP LOCKED
            "#,
        )
        .bind(voided.user_id)
        .bind(voided.overtime_date)
        .bind(voided.id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(before) = sibling else {
            return Ok(None);
        };

        let hours = comp_time_hours_for_type(&before.overtime_type);
        let after: OvertimeRecord = sqlx::query_as(
            "UPDATE overtime_records SET comp_time_hours = $2, updated_at = NOW() \
             WHERE id = $1 RETURNING *",
        )
        .bind(before.id)
        .bind(hours)
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE comp_time_balances SET original_hours = $2, updated_at = NOW() \
             WHERE overtime_record_id = $1",
        )
        .bind(before.id)
        .bind(hours)
        .execute(conn)
        .await?;
        Ok(Some((before, after)))
    }

    /// 序列化同一人同一天的補休授予與移轉，避免兩筆同時核准各授一天。
    async fn lock_comp_time_day(
        conn: &mut sqlx::PgConnection,
        user_id: Uuid,
        date: NaiveDate,
    ) -> Result<()> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!(
                "{}:{user_id}:{date}",
                crate::constants::COMP_TIME_DAY_LOCK_KEY_PREFIX
            ))
            .execute(conn)
            .await?;
        Ok(())
    }

    pub async fn approve_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        approval_level: &str, // "admin_staff" or "admin"
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let approver_id = user.id;
        let mut tx = pool.begin().await?;

        // SELECT FOR UPDATE：行鎖 + before 快照
        let before: OvertimeRecord =
            sqlx::query_as("SELECT * FROM overtime_records WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("加班紀錄不存在".into()))?;

        // Determine next status based on current status and approval level
        let (expected_status, next_status, is_final) = match approval_level {
            "admin_staff" => ("pending_admin_staff", "pending_admin", false),
            "admin" => ("pending_admin", "approved", true),
            _ => return Err(AppError::Validation("無效的審核層級".to_string())),
        };

        // Verify current status matches expected
        if before.status != expected_status {
            return Err(AppError::Validation(format!(
                "目前狀態為 {}，無法進行 {} 層級審核",
                before.status, approval_level
            )));
        }

        // 不可審核自己的加班申請（任何關卡、任何角色皆不放寬，與請假一致：
        // services/hr/leave.rs 的 can_approve）。
        // 先前僅在列表的 can_approve 旗標上過濾（本檔 list 迴圈），動作端沒擋——
        // 直接呼叫本 API 即可核准自己的加班。
        if before.user_id == approver_id {
            return Err(AppError::Forbidden("不可審核自己的加班申請".to_string()));
        }

        // 角色與職責分離：終審只認負責人，沒有合格負責人時才由管理員代批。
        Self::ensure_can_review_overtime(&mut tx, &before, user).await?;

        // Update status
        let mut after: OvertimeRecord = sqlx::query_as(
            r#"
            UPDATE overtime_records
            SET status = $2, approved_by = $3, approved_at = NOW(), updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(next_status)
        .bind(approver_id)
        .fetch_one(&mut *tx)
        .await?;

        // Record approval in overtime_approvals table
        sqlx::query(
            r#"
            INSERT INTO overtime_approvals (id, overtime_record_id, approver_id, approval_level, action)
            VALUES ($1, $2, $3, $4, 'APPROVE')
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(id)
        .bind(approver_id)
        .bind(approval_level)
        .execute(&mut *tx)
        .await?;

        // Only credit comp_time after final approval (admin level)
        // 授予的補休餘額必須與 overtime 狀態變更在同一 tx 內（GLP 合規：
        // 補休餘額來源可追溯到特定加班紀錄與審核動作）
        if is_final {
            after = Self::grant_comp_time(&mut tx, &after).await?;
        }

        // event_type 區分中途核准（行政）與最終核准（負責人 + 補休授予）
        let event_type = if is_final {
            "OVERTIME_APPROVE_FINAL"
        } else {
            "OVERTIME_APPROVE_INTERIM"
        };
        let display = overtime_audit_display(&after);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type,
                entity: Some(AuditEntity::new("overtime_record", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Overtime(id)).await;

        Self::get_overtime_inner(pool, id).await
    }

    /// 作廢已核准的加班單（R86-2）。
    ///
    /// 存在理由：`delete_overtime` 只受理 draft，`reject_overtime` 只受理待審——
    /// 已核准的錯誤單（補登重跑造成的重複、時段填錯）此前完全沒有撤銷路徑，
    /// 而它已經授出補休餘額。
    ///
    /// 規則（2026-07-31 使用者裁定）：
    /// - ADMIN 單簽即可，但**理由必填**、且不得作廢自己的加班單。
    /// - 補休已被請假使用（`used_hours > 0`）或已折算加班費者一律擋下，
    ///   要求先處理掉已使用部分，避免造出負餘額或默默改到已核准的假單。
    /// - 原單保留（status='voided' + 作廢人/時間/理由），不刪除，稽核鏈完整。
    pub async fn void_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        reason: &str,
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let reason = Self::validate_void_request(user, reason)?;

        let mut tx = pool.begin().await?;
        let before = Self::load_voidable_overtime(&mut tx, id, user.id).await?;
        Self::lock_comp_time_day(&mut tx, before.user_id, before.overtime_date).await?;
        let balance = Self::take_unused_comp_time_balance(&mut tx, id).await?;

        let after: OvertimeRecord = sqlx::query_as(
            r#"
            UPDATE overtime_records
            SET status = 'voided', voided_by = $2, voided_at = NOW(),
                void_reason = $3, updated_at = NOW()
            WHERE id = $1 AND status = 'approved'
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(user.id)
        .bind(reason)
        .fetch_one(&mut *tx)
        .await?;

        let display = overtime_audit_display(&after);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_VOID",
                entity: Some(AuditEntity::new("overtime_record", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        if balance
            .as_ref()
            .is_some_and(|b| b.original_hours > Decimal::ZERO)
        {
            if let Some((sib_before, sib_after)) =
                Self::transfer_comp_time_to_sibling(&mut tx, &after).await?
            {
                let display = overtime_audit_display(&sib_after);
                AuditService::log_activity_tx(
                    &mut tx,
                    actor,
                    ActivityLogEntry {
                        event_category: "HR",
                        event_type: "COMP_TIME_TRANSFER",
                        entity: Some(AuditEntity::new("overtime_record", sib_after.id, &display)),
                        data_diff: Some(DataDiff::compute(Some(&sib_before), Some(&sib_after))),
                        request_context: None,
                    },
                )
                .await?;
            }
        }

        // 收回的補休餘額另記一筆——上面那筆 diff 只涵蓋 overtime_records，
        // 沒有這筆的話稽核者無法從日誌重建「究竟收回了幾小時、哪一批」。
        if let Some(balance) = balance {
            let display = format!("{} ({}h)", balance.earned_date, balance.original_hours);
            AuditService::log_activity_tx(
                &mut tx,
                actor,
                ActivityLogEntry {
                    event_category: "HR",
                    event_type: "COMP_TIME_REVOKE",
                    entity: Some(AuditEntity::new("comp_time_balance", balance.id, &display)),
                    data_diff: Some(DataDiff::delete_only(&balance)),
                    request_context: None,
                },
            )
            .await?;
        }

        tx.commit().await?;

        Self::get_overtime_inner(pool, id).await
    }

    /// 作廢的前置檢查（不需 DB）：權限 + 理由必填。回傳 trim 後的理由。
    fn validate_void_request<'a>(user: &CurrentUser, reason: &'a str) -> Result<&'a str> {
        if !user.is_admin() && !has_role(user, crate::constants::ROLE_DIRECTOR) {
            return Err(AppError::Forbidden(
                "僅負責人可作廢已核准的加班單".to_string(),
            ));
        }
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::Validation("作廢理由為必填".to_string()));
        }
        Ok(reason)
    }

    /// 取出並鎖定可作廢的加班單：必須存在、為已核准、且不是作廢者自己的單。
    async fn load_voidable_overtime(
        conn: &mut sqlx::PgConnection,
        id: Uuid,
        actor_id: Uuid,
    ) -> Result<OvertimeRecord> {
        let before: OvertimeRecord =
            sqlx::query_as("SELECT * FROM overtime_records WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(conn)
                .await?
                .ok_or_else(|| AppError::NotFound("加班紀錄不存在".into()))?;

        if before.status != "approved" {
            return Err(AppError::BusinessRule(format!(
                "僅已核准的加班單可作廢（目前狀態：{}）",
                overtime_status_label(&before.status)
            )));
        }
        if before.user_id == actor_id {
            return Err(AppError::Forbidden(
                "不可作廢自己的加班單，請由其他負責人處理".to_string(),
            ));
        }
        Ok(before)
    }

    /// 收回該加班單授出的補休餘額，回傳被刪除的整列（供稽核記錄）。
    ///
    /// 餘額必須還沒被動用：已請假使用或已折算加班費就擋下，
    /// 否則作廢會造出負餘額或默默影響已核准的假單。
    async fn take_unused_comp_time_balance(
        conn: &mut sqlx::PgConnection,
        overtime_id: Uuid,
    ) -> Result<Option<CompTimeBalance>> {
        let balance: Option<CompTimeBalance> = sqlx::query_as(
            "SELECT * FROM comp_time_balances WHERE overtime_record_id = $1 FOR UPDATE",
        )
        .bind(overtime_id)
        .fetch_optional(&mut *conn)
        .await?;

        let Some(balance) = balance else {
            return Ok(None);
        };
        if balance.used_hours > Decimal::ZERO {
            return Err(AppError::BusinessRule(format!(
                "此加班授出的補休已使用 {} 小時，請先取消對應的補休假單再作廢",
                balance.used_hours
            )));
        }
        if balance.converted_to_pay {
            return Err(AppError::BusinessRule(
                "此加班的補休已折算加班費，無法作廢".to_string(),
            ));
        }

        // 餘額與加班單狀態必須同一 tx（同 approve_overtime 授予補休的理由）。
        sqlx::query("DELETE FROM comp_time_balances WHERE id = $1")
            .bind(balance.id)
            .execute(conn)
            .await?;
        Ok(Some(balance))
    }

    /// 內部用：不做權限檢查的 overtime 查詢（callers 已在 tx 內做過授權）
    async fn get_overtime_inner(pool: &PgPool, id: Uuid) -> Result<OvertimeWithUser> {
        let record = sqlx::query_as::<_, OvertimeWithUser>(
            r#"
            SELECT
                o.id, o.user_id, u.email as user_email, u.display_name as user_name,
                o.overtime_date, o.start_time, o.end_time, o.hours,
                o.overtime_type, o.work_kind, o.multiplier, o.comp_time_hours, o.comp_time_expires_at,
                o.status, o.reason, o.void_reason
            FROM overtime_records o
            INNER JOIN users u ON o.user_id = u.id
            WHERE o.id = $1
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        Ok(record)
    }

    // ============================================================
    // 勞基法合規驗證
    // ============================================================

    /// 勞基法 §32：檢查本月加班上限。
    /// 查詢該員工當月已核准/待審加班時數，加上本次申請是否超限。
    pub async fn check_monthly_overtime_limit(
        pool: &PgPool,
        user_id: Uuid,
        overtime_date: NaiveDate,
        requested_hours: f64,
    ) -> Result<OvertimeLimitCheck> {
        let year = overtime_date.year();
        let month = overtime_date.month();

        let row: (f64,) = sqlx::query_as(
            r#"
            SELECT COALESCE(SUM(hours), 0)::float8
            FROM overtime_records
            WHERE user_id = $1
              AND EXTRACT(YEAR FROM overtime_date) = $2
              AND EXTRACT(MONTH FROM overtime_date) = $3
              AND status NOT IN ('rejected', 'cancelled')
            "#,
        )
        .bind(user_id)
        .bind(year as f64)
        .bind(month as f64)
        .fetch_one(pool)
        .await?;

        let monthly_total = row.0;
        let projected = monthly_total + requested_hours;
        let mut warnings = Vec::new();

        if projected > MONTHLY_OVERTIME_LIMIT {
            warnings.push(format!(
                "本月加班將達 {:.1} 小時，超過勞基法§32標準上限 {} 小時",
                projected, MONTHLY_OVERTIME_LIMIT
            ));
        }
        if projected > MONTHLY_OVERTIME_LIMIT_EXTENDED {
            warnings.push(format!(
                "本月加班將達 {:.1} 小時，超過勞基法§32特殊上限 {} 小時（需勞資協議）",
                projected, MONTHLY_OVERTIME_LIMIT_EXTENDED
            ));
        }

        Ok(OvertimeLimitCheck {
            monthly_total,
            requested_hours,
            projected_total: projected,
            exceeds_standard_limit: projected > MONTHLY_OVERTIME_LIMIT,
            exceeds_extended_limit: projected > MONTHLY_OVERTIME_LIMIT_EXTENDED,
            warnings,
        })
    }

    /// 勞基法 §30：驗證日/週工時。
    /// 計算指定日期的實際工時，以及該週的累計工時。
    pub async fn validate_work_hours(
        pool: &PgPool,
        user_id: Uuid,
        work_date: NaiveDate,
    ) -> Result<WorkHoursValidation> {
        use chrono::Datelike;

        // 查詢當日工時
        let daily: (f64,) = sqlx::query_as(
            r#"
            SELECT COALESCE(regular_hours, 0)::float8
            FROM attendance_records
            WHERE user_id = $1 AND work_date = $2
            "#,
        )
        .bind(user_id)
        .bind(work_date)
        .fetch_optional(pool)
        .await?
        .unwrap_or((0.0,));

        // 計算該週的週一到週日
        let weekday = work_date.weekday().num_days_from_monday(); // 0=Mon
        let week_start = work_date - chrono::Duration::days(weekday as i64);
        let week_end = week_start + chrono::Duration::days(6);

        // 查詢本週累計工時
        let weekly: (f64,) = sqlx::query_as(
            r#"
            SELECT COALESCE(SUM(regular_hours), 0)::float8
            FROM attendance_records
            WHERE user_id = $1 AND work_date BETWEEN $2 AND $3
            "#,
        )
        .bind(user_id)
        .bind(week_start)
        .bind(week_end)
        .fetch_one(pool)
        .await?;

        let daily_hours = daily.0;
        let weekly_hours = weekly.0;
        let mut warnings = Vec::new();

        let exceeds_daily = daily_hours > DAILY_REGULAR_HOURS;
        let exceeds_weekly = weekly_hours > WEEKLY_REGULAR_HOURS;
        let suggested_ot = (daily_hours - DAILY_REGULAR_HOURS).max(0.0);

        if exceeds_daily {
            warnings.push(format!(
                "當日工時 {:.1}hr 超過勞基法§30標準 {}hr，建議登錄 {:.1}hr 加班",
                daily_hours, DAILY_REGULAR_HOURS, suggested_ot
            ));
        }
        if exceeds_weekly {
            warnings.push(format!(
                "本週累計 {:.1}hr 超過勞基法§30標準 {}hr",
                weekly_hours, WEEKLY_REGULAR_HOURS
            ));
        }

        Ok(WorkHoursValidation {
            daily_hours,
            weekly_hours,
            exceeds_daily_limit: exceeds_daily,
            exceeds_weekly_limit: exceeds_weekly,
            suggested_overtime_hours: suggested_ot,
            warnings,
        })
    }

    /// 勞基法 §24：計算平日加班分段時數。
    pub fn calculate_weekday_overtime_tiers(hours: f64) -> WeekdayOvertimeTiers {
        split_weekday_overtime(hours)
    }

    pub async fn reject_overtime(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        reason: &str,
    ) -> Result<OvertimeWithUser> {
        let user = actor.require_user()?;
        let rejecter_id = user.id;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, OvertimeRecord>(
            "SELECT * FROM overtime_records WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("加班紀錄不存在".into()))?;

        // SEC-BIZ: 只有待審核（pending_*）的加班可駁回。
        // 缺少此守衛時，已核准的加班可被翻成 rejected 但補休餘額不會回收，
        // 造成幽靈補休 + 釋放月加班上限額度。
        if before.status != "pending_admin_staff" && before.status != "pending_admin" {
            return Err(AppError::Conflict(format!(
                "只有待審核的加班可駁回（目前狀態：{}）",
                before.status
            )));
        }

        // SEC-BIZ: 職權分離 — 不可駁回自己的加班（對齊 approve 端的自核守衛）
        if before.user_id == rejecter_id {
            return Err(AppError::BusinessRule("不可駁回自己的加班申請".into()));
        }
        Self::ensure_can_review_overtime(&mut tx, &before, user).await?;

        let after = sqlx::query_as::<_, OvertimeRecord>(
            r#"
            UPDATE overtime_records
            SET status = 'rejected', rejected_by = $2, rejected_at = NOW(), rejection_reason = $3, updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(rejecter_id)
        .bind(reason)
        .fetch_one(&mut *tx)
        .await?;

        let display = overtime_audit_display(&after);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type: "OVERTIME_REJECT",
                entity: Some(AuditEntity::new("overtime_record", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Overtime(id)).await;

        Self::get_overtime_inner(pool, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        comp_time_hours_for_type, compute_overtime_figures, hours_from_minutes,
        overtime_multiplier, overtime_span, split_weekday_overtime,
        weekday_overtime_weighted_hours, OvertimeFigures, WORK_KIND_DUTY, WORK_KIND_OVERTIME,
    };
    use chrono::{NaiveDate, NaiveTime};

    fn figures(ty: &str, kind: &str, start: (u32, u32), end: (u32, u32)) -> OvertimeFigures {
        let t = |(h, m)| NaiveTime::from_hms_opt(h, m, 0).expect("valid time");
        compute_overtime_figures(ty, kind, t(start), t(end)).expect("valid input")
    }

    #[test]
    fn multiplier_doubles_on_holidays_only() {
        assert_eq!(overtime_multiplier("A"), 1.0);
        assert_eq!(overtime_multiplier("B"), 2.0);
        assert_eq!(overtime_multiplier("C"), 2.0);
        assert_eq!(overtime_multiplier("D"), 2.0);
    }

    #[test]
    fn comp_time_only_for_national_holiday_and_disaster() {
        assert_eq!(comp_time_hours_for_type("A"), 0.0);
        assert_eq!(comp_time_hours_for_type("B"), 0.0);
        assert_eq!(comp_time_hours_for_type("C"), 8.0);
        assert_eq!(comp_time_hours_for_type("D"), 8.0);
    }

    #[test]
    fn hours_keep_every_minute() {
        assert_eq!(hours_from_minutes(0, 25), 25.0 / 60.0);
        assert_eq!(hours_from_minutes(0, 35), 35.0 / 60.0);
        assert_eq!(hours_from_minutes(60, 60), 0.0);
    }

    #[test]
    fn weekday_tiers_split_at_two_hours_without_rounding() {
        let t = split_weekday_overtime(130.0 / 60.0);
        assert_eq!(t.tier1_hours, 2.0);
        assert!((t.tier2_hours - 10.0 / 60.0).abs() < 1e-9);
        assert_eq!(split_weekday_overtime(1.5).tier2_hours, 0.0);
        assert_eq!(split_weekday_overtime(-1.0).total_hours, 0.0);
    }

    #[test]
    fn weekday_weighted_hours_use_exact_thirds() {
        // 2×4/3 + 1×5/3 = 13/3；用 1.33、1.66 會得 4.32，少給。
        let w = weekday_overtime_weighted_hours(&split_weekday_overtime(3.0));
        assert!((w - 13.0 / 3.0).abs() < 1e-9, "expected 13/3, got {w}");
    }

    #[test]
    fn weekend_morning_duty_and_afternoon_overtime() {
        let duty = figures("B", WORK_KIND_DUTY, (8, 30), (12, 10));
        assert!(
            (duty.hours - 220.0 / 60.0).abs() < 1e-9,
            "值班也要記實際時數"
        );
        assert_eq!((duty.weighted_hours, duty.calc_unit), (0.0, "day"));

        let ot = figures("B", WORK_KIND_OVERTIME, (13, 0), (15, 15));
        assert_eq!((ot.weighted_hours, ot.calc_unit), (4.5, "hour"));
    }

    #[test]
    fn end_before_start_means_next_day() {
        let ot = figures("A", WORK_KIND_OVERTIME, (22, 0), (1, 30));
        assert_eq!((ot.hours, ot.tier1_hours, ot.tier2_hours), (3.5, 2.0, 1.5));

        let t = |h| NaiveTime::from_hms_opt(h, 0, 0).expect("valid time");
        let new_year_eve = NaiveDate::from_ymd_opt(2026, 12, 31).expect("valid date");
        let (start, end) = overtime_span(new_year_eve, t(22), t(1));
        assert_eq!(end - start, chrono::Duration::hours(3));
        assert_eq!(end.date_naive(), new_year_eve + chrono::Duration::days(1));
    }

    #[test]
    fn invalid_combinations_are_rejected() {
        let t = |h| NaiveTime::from_hms_opt(h, 0, 0).expect("valid time");
        let bad = |ty, kind, a, b| compute_overtime_figures(ty, kind, t(a), t(b)).is_err();
        assert!(bad("A", WORK_KIND_DUTY, 8, 12), "平日沒有值班");
        assert!(bad("X", WORK_KIND_OVERTIME, 8, 12));
        assert!(bad("B", "other", 8, 12));
        assert!(bad("B", WORK_KIND_DUTY, 12, 12));
    }
}
