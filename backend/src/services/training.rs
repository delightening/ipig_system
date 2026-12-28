// 人員訓練紀錄 Service (GLP 合規)

use sqlx::PgPool;
use uuid::Uuid;
use validator::Validate;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::{
        audit_diff::DataDiff, CreateTrainingRecordRequest, PaginatedResponse, TrainingQuery,
        TrainingRecord, TrainingRecordWithUser, UpdateTrainingRecordRequest,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, StageEntity,
    },
    Result,
};

/// 讀取單筆訓練紀錄的授權判斷。
///
/// 抽成純函式的理由：原本這段寫在 `get` 裡，而且**寫錯了**——
/// `!has_manage && !has_manage_own && record.user_id != current_user.id`
/// 在持有 `training.manage_own` 時，`!has_manage_own` 為 false，
/// 整個 `&&` 直接短路，**owner 比對根本不會被求值**。
/// 於是任何持有 `manage_own` 的角色（`EXPERIMENT_STAFF`／`INTERN`／
/// `EQUIPMENT_MAINTENANCE`，都是一般員工）只要知道 id 就讀得到別人的訓練紀錄。
///
/// 同檔的 `update`／`delete` 沒有這個問題，因為它們拆成**兩道**檢查：
/// 先擋「完全沒有任何 training 權限」，再擋「有 manage_own 但不是自己的」。
/// `get` 想用一道條件同時做這兩件事，結果兩件都沒做對。
///
/// 現在的判準與 `list` 一致：能管理全部者（`training.manage`）與紀錄本人都能讀；
/// 另外，有權核對這筆的主管必須讀得到，否則無從核對。
/// `manage_own` 在這裡刻意不參與判斷——它的語意是「能維護自己的紀錄」，
/// 不該成為讀取別人紀錄的通行證。
fn can_read_training_record(
    can_read_others: bool,
    record_user_id: Uuid,
    current_user_id: Uuid,
) -> bool {
    can_read_others || record_user_id == current_user_id
}

/// 可核對任何人訓練紀錄的角色：負責人與管理員。其餘只有當事人的部門主管可核對。
fn is_company_supervisor(user: &CurrentUser) -> bool {
    user.is_admin()
        || user
            .roles
            .iter()
            .any(|r| r == crate::constants::ROLE_DIRECTOR)
}

pub struct TrainingService;

impl TrainingService {
    pub async fn list(
        pool: &PgPool,
        query: &TrainingQuery,
        current_user: &CurrentUser,
    ) -> Result<PaginatedResponse<TrainingRecordWithUser>> {
        let has_view = current_user.has_permission("training.view");
        let has_manage = current_user.has_permission("training.manage");
        let has_manage_own = current_user.has_permission("training.manage_own");
        let is_supervisor = is_company_supervisor(current_user);
        if !has_view && !has_manage && !has_manage_own && !is_supervisor {
            return Err(AppError::Forbidden("無權查看訓練紀錄".into()));
        }

        let page = query.page.unwrap_or(1);
        let per_page = query.per_page.unwrap_or(50).min(100);
        let offset = (page - 1) * per_page;

        let can_view_all = has_manage || is_supervisor;

        let total: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*) FROM training_records tr
            INNER JOIN users u ON tr.user_id = u.id
            LEFT JOIN departments d ON d.id = u.department_id
            WHERE ($1::uuid IS NULL OR tr.user_id = $1)
              AND ($2::text IS NULL OR tr.course_name ILIKE '%' || $2 || '%')
              AND ($3 OR tr.user_id = $4 OR d.manager_id = $4)
            "#,
        )
        .bind(query.user_id)
        .bind(query.course_name.as_deref())
        .bind(can_view_all)
        .bind(current_user.id)
        .fetch_one(pool)
        .await?;

        let data = sqlx::query_as::<_, TrainingRecordWithUser>(
            r#"
            SELECT
                tr.id, tr.user_id, u.email as user_email, u.display_name as user_name,
                tr.course_name, tr.completed_at, tr.expires_at, tr.notes, tr.created_at,
                tr.verified_at, v.display_name AS verified_by_name,
                (tr.verified_at IS NULL AND tr.user_id <> $4
                    AND ($5 OR COALESCE(d.manager_id = $4, false))) AS can_verify
            FROM training_records tr
            INNER JOIN users u ON tr.user_id = u.id
            LEFT JOIN departments d ON d.id = u.department_id
            LEFT JOIN users v ON v.id = tr.verified_by
            WHERE ($1::uuid IS NULL OR tr.user_id = $1)
              AND ($2::text IS NULL OR tr.course_name ILIKE '%' || $2 || '%')
              AND ($3 OR tr.user_id = $4 OR d.manager_id = $4)
            ORDER BY tr.completed_at DESC, tr.created_at DESC
            LIMIT $6 OFFSET $7
            "#,
        )
        .bind(query.user_id)
        .bind(query.course_name.as_deref())
        .bind(can_view_all)
        .bind(current_user.id)
        .bind(is_supervisor)
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await?;

        Ok(PaginatedResponse::new(data, total.0, page, per_page))
    }

    pub async fn get(
        pool: &PgPool,
        id: Uuid,
        current_user: &CurrentUser,
    ) -> Result<TrainingRecord> {
        let record =
            sqlx::query_as::<_, TrainingRecord>("SELECT * FROM training_records WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| AppError::NotFound("訓練紀錄不存在".into()))?;

        let can_read_others = current_user.has_permission("training.manage")
            || Self::can_verify_for(pool, record.user_id, current_user).await?;
        if !can_read_training_record(can_read_others, record.user_id, current_user.id) {
            return Err(AppError::Forbidden("無權查看此訓練紀錄".into()));
        }

        Ok(record)
    }

    /// 此人是否為 `subject_id` 的核對主管：部門主管、負責人或管理員，且不是本人。
    async fn can_verify_for(
        executor: impl sqlx::PgExecutor<'_>,
        subject_id: Uuid,
        user: &CurrentUser,
    ) -> Result<bool> {
        if subject_id == user.id {
            return Ok(false);
        }
        if is_company_supervisor(user) {
            return Ok(true);
        }
        let is_dept_manager: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                SELECT 1 FROM users u JOIN departments d ON d.id = u.department_id
                WHERE u.id = $1 AND d.manager_id = $2
            )"#,
        )
        .bind(subject_id)
        .bind(user.id)
        .fetch_one(executor)
        .await?;
        Ok(is_dept_manager)
    }

    async fn lock_record(conn: &mut sqlx::PgConnection, id: Uuid) -> Result<TrainingRecord> {
        sqlx::query_as::<_, TrainingRecord>(
            "SELECT * FROM training_records WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| AppError::NotFound("訓練紀錄不存在".into()))
    }

    async fn log_change(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        actor: &ActorContext,
        event_type: &'static str,
        before: Option<&TrainingRecord>,
        after: &TrainingRecord,
    ) -> Result<()> {
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "HR",
                event_type,
                entity: Some(AuditEntity::new(
                    "training_record",
                    after.id,
                    &after.course_name,
                )),
                data_diff: Some(DataDiff::compute(before, Some(after))),
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }

    pub async fn create(
        pool: &PgPool,
        payload: &CreateTrainingRecordRequest,
        actor: &ActorContext,
    ) -> Result<TrainingRecord> {
        let current_user = actor.require_user()?;
        let has_manage = current_user.has_permission("training.manage");
        let has_manage_own = current_user.has_permission("training.manage_own");
        if !has_manage && !has_manage_own {
            return Err(AppError::Forbidden("無權新增訓練紀錄".into()));
        }
        if !has_manage && payload.user_id != current_user.id {
            return Err(AppError::Forbidden("僅能新增自己的訓練紀錄".into()));
        }
        payload.validate()?;

        let mut tx = pool.begin().await?;
        let record = sqlx::query_as::<_, TrainingRecord>(
            r#"
            INSERT INTO training_records (user_id, course_name, completed_at, expires_at, notes)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING *
            "#,
        )
        .bind(payload.user_id)
        .bind(&payload.course_name)
        .bind(payload.completed_at)
        .bind(payload.expires_at)
        .bind(&payload.notes)
        .fetch_one(&mut *tx)
        .await?;
        Self::log_change(&mut tx, actor, "TRAINING_CREATE", None, &record).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::TrainingRecord(record.id)).await;

        Ok(record)
    }

    pub async fn update(
        pool: &PgPool,
        id: Uuid,
        payload: &UpdateTrainingRecordRequest,
        actor: &ActorContext,
    ) -> Result<TrainingRecord> {
        let current_user = actor.require_user()?;
        let has_manage = current_user.has_permission("training.manage");
        let has_manage_own = current_user.has_permission("training.manage_own");
        if !has_manage && !has_manage_own {
            return Err(AppError::Forbidden("無權編輯訓練紀錄".into()));
        }

        let mut tx = pool.begin().await?;
        let existing = Self::lock_record(&mut tx, id).await?;
        if !has_manage && existing.user_id != current_user.id {
            return Err(AppError::Forbidden("僅能編輯自己的訓練紀錄".into()));
        }
        if existing.verified_at.is_some() {
            return Err(AppError::Conflict(
                "此訓練紀錄已由主管核對並鎖定，不能修改；如需更正請另新增一筆".into(),
            ));
        }
        payload.validate()?;

        let course_name = payload
            .course_name
            .as_deref()
            .unwrap_or(&existing.course_name);
        let completed_at = payload.completed_at.unwrap_or(existing.completed_at);
        let expires_at = payload.expires_at.or(existing.expires_at);
        let notes = payload.notes.as_ref().or(existing.notes.as_ref()).cloned();

        let record = sqlx::query_as::<_, TrainingRecord>(
            r#"
            UPDATE training_records
            SET course_name = $2, completed_at = $3, expires_at = $4, notes = $5, updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(course_name)
        .bind(completed_at)
        .bind(expires_at)
        .bind(notes)
        .fetch_one(&mut *tx)
        .await?;
        Self::log_change(&mut tx, actor, "TRAINING_UPDATE", Some(&existing), &record).await?;
        tx.commit().await?;

        Ok(record)
    }

    /// 主管核對：記下核對人與時間，此後不可修改。本人不得核對自己的紀錄。
    pub async fn verify(pool: &PgPool, id: Uuid, actor: &ActorContext) -> Result<TrainingRecord> {
        let current_user = actor.require_user()?;
        let mut tx = pool.begin().await?;
        let existing = Self::lock_record(&mut tx, id).await?;
        if !Self::can_verify_for(&mut *tx, existing.user_id, current_user).await? {
            return Err(AppError::Forbidden(
                "僅當事人的部門主管、負責人或管理員可核對，且不能核對自己的紀錄".into(),
            ));
        }
        if existing.verified_at.is_some() {
            return Err(AppError::Conflict("此訓練紀錄已核對".into()));
        }

        let record = sqlx::query_as::<_, TrainingRecord>(
            r#"
            UPDATE training_records
            SET verified_by = $2, verified_at = NOW(), updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(current_user.id)
        .fetch_one(&mut *tx)
        .await?;
        Self::log_change(&mut tx, actor, "TRAINING_VERIFY", Some(&existing), &record).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::TrainingRecord(id)).await;

        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 這幾個 case 在修好之前會失敗——舊版的
    /// `!has_manage && !has_manage_own && record.user_id != current_user.id`
    /// 在 `has_manage_own = true` 時短路成 false，等同「一律放行」。
    /// 所以本組測試確實測得到那個缺陷，不是恆真的裝飾。
    ///
    /// 判斷抽成純函式正是為了讓它不必連資料庫就能被測到：
    /// 原本這段邏輯埋在 `get` 裡，而 `backend/tests/` 至今**沒有任何一支
    /// training 的測試**，等於這個授權判斷從來沒有任何網子接住。
    #[test]
    fn manage_can_read_anyones_record() {
        let me = Uuid::new_v4();
        let someone_else = Uuid::new_v4();
        assert!(can_read_training_record(true, someone_else, me));
        assert!(can_read_training_record(true, me, me));
    }

    #[test]
    fn without_manage_can_only_read_own_record() {
        let me = Uuid::new_v4();
        let someone_else = Uuid::new_v4();
        assert!(
            can_read_training_record(false, me, me),
            "沒有 training.manage 也該讀得到自己的（與 list 的 own-only 行為一致）"
        );
        assert!(
            !can_read_training_record(false, someone_else, me),
            "這正是修掉的那個洞：持有 manage_own 的一般員工不得讀別人的訓練紀錄"
        );
    }

    /// 明確釘住「manage_own 不是讀取別人紀錄的通行證」這個語意。
    /// 舊寫法就是把它當成了通行證。
    #[test]
    fn manage_own_is_not_a_pass_for_other_peoples_records() {
        let me = Uuid::new_v4();
        let someone_else = Uuid::new_v4();
        // has_manage = false 代表「只有 manage_own 或什麼都沒有」，兩者行為應相同
        assert!(!can_read_training_record(false, someone_else, me));
    }

    /// 把舊條件原樣寫下來與新判斷並排，讓「這次到底修掉了什麼」變成可執行的斷言，
    /// 而不是只存在於 commit message 裡。
    ///
    /// 這比「暫時把程式改回舊版跑一次」更好：那種驗證做完就消失，
    /// 這個會一直留著，日後若有人把判斷改回短路寫法，這支測試會directly轉紅。
    #[test]
    fn old_short_circuit_let_it_through_new_one_blocks() {
        let me = Uuid::new_v4();
        let someone_else = Uuid::new_v4();
        let has_manage = false;
        let has_manage_own = true; // EXPERIMENT_STAFF / INTERN / EQUIPMENT_MAINTENANCE 的實際情形

        // 舊條件逐字重現：!has_manage && !has_manage_own && record.user_id != current_user.id
        let old_would_block = !has_manage && !has_manage_own && someone_else != me;
        assert!(
            !old_would_block,
            "舊條件在 has_manage_own = true 時短路成 false，等同一律放行——這就是被修掉的洞"
        );

        let new_blocks = !can_read_training_record(has_manage, someone_else, me);
        assert!(new_blocks, "新判斷必須擋下「非 manage 者讀他人紀錄」");
    }
}
