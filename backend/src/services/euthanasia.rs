use chrono::{Duration, Utc};
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::{
        audit_diff::DataDiff, AnimalStatus, ChairDecisionRequest, CreateEuthanasiaAppealRequest,
        CreateEuthanasiaOrderRequest, EuthanasiaAppeal, EuthanasiaAppealSummary,
        EuthanasiaExecutor, EuthanasiaOrder, EuthanasiaOrderActions, EuthanasiaOrderDetail,
        EuthanasiaOrderResponse, EuthanasiaOrderStatus, ExecuteEuthanasiaRequest,
        PiApproveEuthanasiaRequest, WithdrawEuthanasiaOrderRequest, DECISION_APPROVE_APPEAL,
        DECISION_REJECT_APPEAL,
    },
    repositories::animal::mark_left,
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos,
        signature::DelegationRef,
        AuditService, Created, IdempotencyService, IdempotentOperation, IdempotentRequest,
        NotificationService, OutboxService, SignatureService, SignatureType, StageEntity,
    },
};

// ============================================================
// Constants — entity_type / event_type / decision values
// ============================================================

const ORDER_ENTITY_TYPE: &str = "euthanasia_order";
const APPEAL_ENTITY_TYPE: &str = "euthanasia_appeal";

const EVT_ORDER_CREATED: &str = "EuthanasiaOrderCreated";
const EVT_ORDER_APPROVED: &str = "EuthanasiaOrderApproved";
const EVT_ORDER_APPEALED: &str = "EuthanasiaOrderAppealed";
const EVT_CHAIR_DECIDED: &str = "EuthanasiaChairDecided";
const EVT_ORDER_EXECUTED: &str = "EuthanasiaOrderExecuted";
const EVT_NOTIFY_FAILED: &str = "EuthanasiaNotificationFailed";
const EVT_ORDER_TIMEOUT: &str = "EuthanasiaOrderTimeout";
const EVT_ORDER_WITHDRAWN: &str = "EuthanasiaOrderWithdrawn";

const CONFLICT_MSG: &str = "此記錄已被其他人修改，請重新載入後再試。";

/// 輔助結構：查詢動物關聯 PI 資訊
#[derive(FromRow)]
struct AnimalPiRecord {
    #[sqlx(rename = "id")]
    _id: Uuid,
    ear_tag: String,
    iacuc_no: Option<String>,
    pi_user_id: Option<Uuid>,
}

/// 輔助結構：超時安樂死單 RETURNING
#[derive(FromRow)]
struct ExpiredOrderRow {
    id: Uuid,
    vet_user_id: Uuid,
}

/// 輔助結構：超時暫緩申請
#[derive(FromRow)]
struct ExpiredAppealRow {
    id: Uuid,
    order_id: Uuid,
    vet_user_id: Uuid,
}

/// 輔助結構：`list_orders_for_animal` 的查詢列（單據 + viewer 身分 + 最新暫緩申請）
#[derive(FromRow)]
struct OrderDetailRow {
    #[sqlx(flatten)]
    order: EuthanasiaOrderResponse,
    viewer_is_pi: bool,
    appeal_id: Option<Uuid>,
    appeal_reason: Option<String>,
    appeal_chair_user_id: Option<Uuid>,
    appeal_chair_name: Option<String>,
    appeal_chair_decision: Option<String>,
    appeal_chair_decided_at: Option<chrono::DateTime<Utc>>,
    appeal_chair_deadline_at: Option<chrono::DateTime<Utc>>,
    appeal_created_at: Option<chrono::DateTime<Utc>>,
    appeal_version: Option<i32>,
}

impl OrderDetailRow {
    fn into_detail(self, caps: ViewerCaps) -> EuthanasiaOrderDetail {
        // LEFT JOIN：沒有暫緩申請時 appeal_* 全為 NULL，以 id 判定有無。
        let appeal = match (
            self.appeal_id,
            self.appeal_reason,
            self.appeal_created_at,
            self.appeal_version,
        ) {
            (Some(id), Some(reason), Some(created_at), Some(version)) => {
                Some(EuthanasiaAppealSummary {
                    id,
                    reason,
                    chair_user_id: self.appeal_chair_user_id,
                    chair_name: self.appeal_chair_name,
                    chair_decision: self.appeal_chair_decision,
                    chair_decided_at: self.appeal_chair_decided_at,
                    chair_deadline_at: self.appeal_chair_deadline_at,
                    created_at,
                    version,
                })
            }
            _ => None,
        };
        let actions = order_actions(&self.order, self.viewer_is_pi, appeal.as_ref(), caps);
        EuthanasiaOrderDetail {
            order: self.order,
            appeal,
            actions,
        }
    }
}

/// viewer 與單據無關的能力（權限碼／身分），整個列表共用一份。
#[derive(Clone, Copy)]
struct ViewerCaps {
    user_id: Uuid,
    is_admin: bool,
    can_arbitrate: bool,
    can_execute: bool,
}

impl ViewerCaps {
    fn of(viewer: &CurrentUser) -> Self {
        Self {
            user_id: viewer.id,
            is_admin: viewer.is_admin(),
            can_arbitrate: viewer.has_permission("animal.euthanasia.arbitrate"),
            can_execute: viewer.has_permission("animal.euthanasia.execute"),
        }
    }

    /// 與單據無關就看得到全部的人：admin、持仲裁權、持執行權。
    fn sees_all(self) -> bool {
        self.is_admin || self.can_arbitrate || self.can_execute
    }
}

/// 目前使用者對一張單可做的動作（純函式）。
///
/// 每一條都對應一個寫入端點的前置條件，改那邊要記得改這邊：
/// - `can_respond` ↔ `pi_approve` / `pi_appeal`：PI 或生效中代理人，且單據 `pending_pi`
/// - `can_decide`  ↔ `chair_decide`：持仲裁權、單據等待裁決、暫緩申請未裁決，
///   且裁決者是自己或尚未指定
/// - `can_execute` ↔ `execute`：持執行權，且單據 `approved`
/// - `can_withdraw` ↔ `withdraw`：開單獸醫本人或 admin，且單據 `pending_pi`
fn order_actions(
    order: &EuthanasiaOrderResponse,
    viewer_is_pi: bool,
    appeal: Option<&EuthanasiaAppealSummary>,
    caps: ViewerCaps,
) -> EuthanasiaOrderActions {
    let pending_pi = order.status == EuthanasiaOrderStatus::PendingPi;
    let awaiting_decision = matches!(
        order.status,
        EuthanasiaOrderStatus::ChairArbitration | EuthanasiaOrderStatus::Appealed
    );
    let appeal_open_for_viewer = appeal.is_some_and(|a| {
        a.chair_decision.is_none() && a.chair_user_id.is_none_or(|chair| chair == caps.user_id)
    });
    EuthanasiaOrderActions {
        can_respond: viewer_is_pi && pending_pi,
        can_decide: caps.can_arbitrate && awaiting_decision && appeal_open_for_viewer,
        can_execute: caps.can_execute && order.status == EuthanasiaOrderStatus::Approved,
        can_withdraw: pending_pi && (caps.is_admin || order.vet_user_id == caps.user_id),
    }
}

/// 合格執行人員：在職，且角色授予安樂死執行權限（獸醫師、試驗工作人員）。
/// 只看實際授予的角色，不含 admin 的全權短路——系統管理員不等於訓練合格。
const QUALIFIED_EXECUTORS_SQL: &str = "SELECT u.id, u.display_name FROM users u \
     WHERE u.is_active AND EXISTS ( \
         SELECT 1 FROM user_roles ur \
         JOIN role_permissions rp ON rp.role_id = ur.role_id \
         JOIN permissions p ON p.id = rp.permission_id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = u.id AND p.code = 'animal.euthanasia.execute' \
           AND r.code NOT IN ('admin', 'SYSTEM_ADMIN')) \
     ORDER BY u.display_name";

/// 執行安樂死至少要兩人（AD-04-03 §6.4.1）：第二人必填、不得為執行者，且須為合格執行人員。
async fn require_witness_tx(
    tx: &mut Transaction<'_, Postgres>,
    executor_id: Uuid,
    witness_id: Option<Uuid>,
) -> Result<Uuid, AppError> {
    let witness_id =
        witness_id.ok_or_else(|| AppError::Validation("請選擇另一位在場的執行人員".to_string()))?;
    if witness_id == executor_id {
        return Err(AppError::Validation(
            "在場人員不可以是執行者本人".to_string(),
        ));
    }
    let qualified = sqlx::query_as::<_, EuthanasiaExecutor>(QUALIFIED_EXECUTORS_SQL)
        .fetch_all(&mut **tx)
        .await?
        .iter()
        .any(|person| person.id == witness_id);
    if !qualified {
        return Err(AppError::Validation(
            "在場人員須為在職且可執行安樂死的人員".to_string(),
        ));
    }
    Ok(witness_id)
}

pub struct EuthanasiaService;

impl EuthanasiaService {
    /// 建立安樂死單據（獸醫開立）
    ///
    /// R30-A：
    /// - 單 INSERT 原子性，無需顯式 tx；audit 與 INSERT 用同一 tx 包起來保證原子。
    /// - 通知改為 commit 後 fire-and-forget；失敗時 tracing::error! + 寫一筆
    ///   `EuthanasiaNotificationFailed` audit（獨立 tx，業務不受影響）。
    /// - 不需簽章（建單階段，後續 pi_approve / execute 才簽）。
    pub async fn create_order(
        pool: &PgPool,
        actor: &ActorContext,
        req: &CreateEuthanasiaOrderRequest,
        idempotency: Option<&IdempotentRequest>,
    ) -> Result<Created<EuthanasiaOrder>, AppError> {
        let user = actor.require_user()?;
        let vet_user_id = user.id;

        // 查詢動物的關聯 PI（tx 外，read-only）
        let animal_record = sqlx::query_as::<_, AnimalPiRecord>(
            r#"
            SELECT p.id, p.ear_tag, p.iacuc_no, pr.pi_user_id
            FROM animals p
            LEFT JOIN protocols pr ON p.iacuc_no = pr.iacuc_no
            WHERE p.id = $1 AND p.deleted_at IS NULL
            "#,
        )
        .bind(req.animal_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到指定的動物".to_string()))?;

        let pi_user_id = animal_record
            .pi_user_id
            .filter(|u| !u.is_nil())
            .ok_or_else(|| {
                AppError::BadRequest("該動物尚未關聯至任何計畫，無法開立安樂死單".to_string())
            })?;

        let deadline_at = Utc::now() + Duration::hours(24);

        let mut tx = pool.begin().await?;

        let id = Uuid::new_v4();
        if let Some(existing) = IdempotencyService::claim_tx(
            &mut tx,
            vet_user_id,
            IdempotentOperation::EuthanasiaOrderCreate,
            idempotency,
            id,
        )
        .await?
        {
            tx.rollback().await?;
            return Ok(Created::replayed(
                sqlx::query_as("SELECT * FROM euthanasia_orders WHERE id = $1")
                    .bind(existing)
                    .fetch_optional(pool)
                    .await?
                    .ok_or_else(|| AppError::NotFound("找不到安樂死單".into()))?,
            ));
        }
        Self::ensure_no_open_order(&mut tx, req.animal_id).await?;

        let order = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            INSERT INTO euthanasia_orders (id, animal_id, vet_user_id, pi_user_id, reason, deadline_at)
            VALUES ($1, $2, $3, $4, $5, $6)
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by,
                      created_at, updated_at, version
            "#,
        )
        .bind(id)
        .bind(req.animal_id)
        .bind(vet_user_id)
        .bind(pi_user_id)
        .bind(&req.reason)
        .bind(deadline_at)
        .fetch_one(&mut *tx)
        .await?;

        let display = format!(
            "{} / {}",
            animal_record.ear_tag,
            animal_record.iacuc_no.as_deref().unwrap_or("-")
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_ORDER_CREATED,
                entity: Some(AuditEntity::new(ORDER_ENTITY_TYPE, order.id, &display)),
                data_diff: Some(DataDiff::create_only(&order)),
                request_context: None,
            },
        )
        .await?;

        // 生效中的 PI 代理人也要收到通知（migration 010）。**在 commit 前的同一個 tx 內
        // 取**，拿到的才是與這張單同一個時間點的授權狀態。
        //
        // join 路徑與 `lock_order_for_pi` 的授權判準逐字相同——收得到通知的人，
        // 正好就是按得下核准的人。用 `fetch_all` 而非 `fetch_optional`：
        // 部分唯一索引只保證「一份計畫一位生效代理人」，`iacuc_no` 對到多份計畫時
        // 仍可能解出多位，漏掉任何一位都是漏通知。
        let delegate_user_ids: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT DISTINCT d.delegate_user_id
            FROM protocol_pi_delegates d
            JOIN protocols pr ON pr.id = d.protocol_id
            JOIN animals a ON a.iacuc_no = pr.iacuc_no
            JOIN euthanasia_orders eo ON eo.animal_id = a.id
            WHERE eo.id = $1 AND d.revoked_at IS NULL AND d.delegate_user_id <> $2
              AND (d.expires_at IS NULL OR d.expires_at > now())
            "#,
        )
        .bind(order.id)
        .bind(pi_user_id)
        .fetch_all(&mut *tx)
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order.id)).await;

        // 通知 PI 與生效中代理人（commit 後 fire-and-forget）
        let order_id = order.id;
        let reason = req.reason.clone();
        let ear_tag = animal_record.ear_tag.clone();
        let iacuc_no = animal_record.iacuc_no.clone();
        let pool_clone = pool.clone();
        let actor_clone = actor.clone();
        tokio::spawn(async move {
            let notification_service = NotificationService::new(pool_clone.clone());
            // 一位收件人失敗不影響其餘：每位各自記一筆失敗稽核，不 early-return。
            for recipient in std::iter::once(pi_user_id).chain(delegate_user_ids) {
                if let Err(e) = notification_service
                    .notify_euthanasia_order(
                        order_id,
                        &ear_tag,
                        iacuc_no.as_deref(),
                        &reason,
                        recipient,
                    )
                    .await
                {
                    tracing::error!("發送安樂死通知失敗（收件人 {recipient}）: {e}");
                    Self::log_notification_failure(
                        &pool_clone,
                        &actor_clone,
                        order_id,
                        &e.to_string(),
                    )
                    .await;
                }
            }
        });

        Ok(Created::new(order))
    }

    /// 同一隻動物同時只能有一張處理中的安樂死單。
    ///
    /// 先鎖動物列：兩位獸醫同時開單時，後到的要等前一張寫完再檢查。
    async fn ensure_no_open_order(
        conn: &mut sqlx::PgConnection,
        animal_id: Uuid,
    ) -> Result<(), AppError> {
        sqlx::query("SELECT id FROM animals WHERE id = $1 FOR UPDATE")
            .bind(animal_id)
            .execute(&mut *conn)
            .await?;
        let has_open: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM euthanasia_orders
                WHERE animal_id = $1 AND status NOT IN ('executed', 'cancelled')
            )
            "#,
        )
        .bind(animal_id)
        .fetch_one(&mut *conn)
        .await?;
        if has_open {
            return Err(AppError::Conflict(
                "這隻動物已有處理中的安樂死單，不能重複開立".into(),
            ));
        }
        Ok(())
    }

    /// 紀錄通知失敗事件（獨立 tx；不影響業務）
    async fn log_notification_failure(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        error_msg: &str,
    ) {
        let display = format!("通知失敗: {error_msg}");
        if let Err(e) = AuditService::log_activity_oneshot(
            pool,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_NOTIFY_FAILED,
                entity: Some(AuditEntity::new(ORDER_ENTITY_TYPE, order_id, &display)),
                data_diff: None,
                request_context: None,
            },
        )
        .await
        {
            tracing::error!("寫入 EuthanasiaNotificationFailed audit 失敗: {e}");
        }
    }

    /// 取得安樂死單據詳情
    pub async fn get_order_by_id(
        pool: &PgPool,
        id: Uuid,
    ) -> Result<EuthanasiaOrderResponse, AppError> {
        let order = sqlx::query_as::<_, EuthanasiaOrderResponse>(
            r#"
            SELECT
                eo.id, eo.animal_id, eo.vet_user_id, eo.pi_user_id, eo.reason,
                eo.status,
                eo.deadline_at, eo.pi_responded_at, eo.executed_at, eo.executed_by,
                eo.created_at, eo.updated_at, eo.version,
                p.ear_tag as animal_ear_tag,
                p.iacuc_no as animal_iacuc_no,
                uv.display_name as vet_name,
                up.display_name as pi_name,
                ue.display_name as executed_by_name,
                uw.display_name as witness_name
            FROM euthanasia_orders eo
            JOIN animals p ON eo.animal_id = p.id
            JOIN users uv ON eo.vet_user_id = uv.id
            JOIN users up ON eo.pi_user_id = up.id
            LEFT JOIN users ue ON ue.id = eo.executed_by
            LEFT JOIN users uw ON uw.id = eo.witness_user_id
            WHERE eo.id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到安樂死單據".to_string()))?;

        Ok(order)
    }

    /// 取得 PI 的待處理安樂死單據。
    ///
    /// 「PI」含**生效中的 PI 代理人**（`protocol_pi_delegates`，migration 010）：
    /// 代理人既然被 `lock_order_for_pi` 允許核准/暫緩，就必須看得到單子，否則等於
    /// 給了一個行使不了的權利——這張單有 24 小時期限且逾時自動核准
    /// （`check_expired_orders`），看不到就只能眼睜睜等它過期。
    ///
    /// 代理人條件與 `lock_order_for_pi` 的授權判準**必須保持一致**（同一條
    /// `animals.iacuc_no = protocols.iacuc_no` 路徑、同樣要求 `revoked_at IS NULL`）：
    /// 看得到的集合與按得下去的集合不一致，就會變成列表有單但一點就 404，
    /// 或反過來有權卻查不到。改一邊要記得改另一邊。
    pub async fn get_pending_orders_for_pi(
        pool: &PgPool,
        pi_user_id: Uuid,
    ) -> Result<Vec<EuthanasiaOrderResponse>, AppError> {
        let orders = sqlx::query_as::<_, EuthanasiaOrderResponse>(
            r#"
            SELECT
                eo.id, eo.animal_id, eo.vet_user_id, eo.pi_user_id, eo.reason,
                eo.status,
                eo.deadline_at, eo.pi_responded_at, eo.executed_at, eo.executed_by,
                eo.created_at, eo.updated_at, eo.version,
                p.ear_tag as animal_ear_tag,
                p.iacuc_no as animal_iacuc_no,
                uv.display_name as vet_name,
                up.display_name as pi_name
            FROM euthanasia_orders eo
            JOIN animals p ON eo.animal_id = p.id
            JOIN users uv ON eo.vet_user_id = uv.id
            JOIN users up ON eo.pi_user_id = up.id
            WHERE eo.status = 'pending_pi'
              AND (
                eo.pi_user_id = $1
                OR EXISTS (
                  SELECT 1
                  FROM protocol_pi_delegates d
                  JOIN protocols pr ON pr.id = d.protocol_id
                  WHERE pr.iacuc_no = p.iacuc_no
                    AND d.delegate_user_id = $1
                    AND d.revoked_at IS NULL
                    AND (d.expires_at IS NULL OR d.expires_at > now())
                )
              )
            ORDER BY eo.deadline_at ASC
            "#,
        )
        .bind(pi_user_id)
        .fetch_all(pool)
        .await?;

        Ok(orders)
    }

    /// 列出某隻動物的安樂死單（新到舊），附最新一筆暫緩申請與 viewer 可做的動作。
    ///
    /// 動物詳情頁用：PI、主席、執行者都從那裡進來，需要一次拿到
    /// 「這隻動物現在有沒有單、輪到誰、我能做什麼」。
    ///
    /// 可見範圍 = `get_order` handler 的 IDOR 判準（admin／仲裁權／單據 PI／開單獸醫），
    /// 再加兩種人：
    /// - 持執行權者：否則核准後的單沒有人看得到，也就沒有人能執行。
    /// - 生效中的 PI 代理人：判準與 [`Self::lock_order_for_pi`]、
    ///   [`Self::get_pending_orders_for_pi`] 及待辦的 `euthanasia_responders` 相同，四處必須同步。
    pub async fn list_orders_for_animal(
        pool: &PgPool,
        viewer: &CurrentUser,
        animal_id: Uuid,
    ) -> Result<Vec<EuthanasiaOrderDetail>, AppError> {
        let caps = ViewerCaps::of(viewer);
        let rows = Self::fetch_order_details(pool, viewer.id, Some(animal_id), false).await?;
        Ok(rows
            .into_iter()
            .filter(|row| caps.sees_all() || row.viewer_is_pi || row.order.vet_user_id == viewer.id)
            .map(|row| row.into_detail(caps))
            .collect())
    }

    /// 列出「輪到目前使用者處理」的安樂死單（儀表板待辦用，最急的排最前）。
    ///
    /// 只看尚未結束的單，再以 [`order_actions`] 判定：至少有一個動作可做才列入。
    /// 可見性不必另外過濾：能做動作的人必然有權看這張單。
    pub async fn list_actionable_orders(
        pool: &PgPool,
        viewer: &CurrentUser,
    ) -> Result<Vec<EuthanasiaOrderDetail>, AppError> {
        let caps = ViewerCaps::of(viewer);
        let rows = Self::fetch_order_details(pool, viewer.id, None, true).await?;
        let mut orders: Vec<EuthanasiaOrderDetail> = rows
            .into_iter()
            .map(|row| row.into_detail(caps))
            .filter(|detail| detail.actions != EuthanasiaOrderActions::default())
            .collect();
        orders.sort_by_key(|detail| detail.order.deadline_at);
        Ok(orders)
    }

    /// 單據 + viewer 是否為 PI／代理人 + 最新一筆暫緩申請。
    ///
    /// `animal_id = None` 不限動物；`open_only = true` 只取尚未結束的單
    /// （`executed`／`cancelled` 以外）。兩個條件都用 bind 參數開關，SQL 本身是定值。
    async fn fetch_order_details(
        pool: &PgPool,
        viewer_id: Uuid,
        animal_id: Option<Uuid>,
        open_only: bool,
    ) -> Result<Vec<OrderDetailRow>, AppError> {
        let rows = sqlx::query_as::<_, OrderDetailRow>(
            r#"
            SELECT
                eo.id, eo.animal_id, eo.vet_user_id, eo.pi_user_id, eo.reason,
                eo.status,
                eo.deadline_at, eo.pi_responded_at, eo.executed_at, eo.executed_by,
                eo.created_at, eo.updated_at, eo.version,
                p.ear_tag as animal_ear_tag,
                p.iacuc_no as animal_iacuc_no,
                uv.display_name as vet_name,
                up.display_name as pi_name,
                ue.display_name as executed_by_name,
                uw.display_name as witness_name,
                (
                  eo.pi_user_id = $2
                  OR EXISTS (
                    SELECT 1
                    FROM protocol_pi_delegates d
                    JOIN protocols pr ON pr.id = d.protocol_id
                    WHERE pr.iacuc_no = p.iacuc_no
                      AND d.delegate_user_id = $2
                      AND d.revoked_at IS NULL
                      AND (d.expires_at IS NULL OR d.expires_at > now())
                  )
                ) as viewer_is_pi,
                ea.id as appeal_id,
                ea.reason as appeal_reason,
                ea.chair_user_id as appeal_chair_user_id,
                uc.display_name as appeal_chair_name,
                ea.chair_decision as appeal_chair_decision,
                ea.chair_decided_at as appeal_chair_decided_at,
                ea.chair_deadline_at as appeal_chair_deadline_at,
                ea.created_at as appeal_created_at,
                ea.version as appeal_version
            FROM euthanasia_orders eo
            JOIN animals p ON eo.animal_id = p.id
            JOIN users uv ON eo.vet_user_id = uv.id
            JOIN users up ON eo.pi_user_id = up.id
            LEFT JOIN users ue ON ue.id = eo.executed_by
            LEFT JOIN users uw ON uw.id = eo.witness_user_id
            LEFT JOIN LATERAL (
                SELECT a.id, a.reason, a.chair_user_id, a.chair_decision, a.chair_decided_at,
                       a.chair_deadline_at, a.created_at, a.version
                FROM euthanasia_appeals a
                WHERE a.order_id = eo.id
                ORDER BY a.created_at DESC
                LIMIT 1
            ) ea ON true
            LEFT JOIN users uc ON uc.id = ea.chair_user_id
            WHERE ($1::uuid IS NULL OR eo.animal_id = $1)
              AND (NOT $3 OR eo.status NOT IN ('executed', 'cancelled'))
            ORDER BY eo.created_at DESC
            "#,
        )
        .bind(animal_id)
        .bind(viewer_id)
        .bind(open_only)
        .fetch_all(pool)
        .await?;
        Ok(rows)
    }

    /// 可執行安樂死的在職人員（執行時選第二位在場人員用）。
    pub async fn list_executors(pool: &PgPool) -> Result<Vec<EuthanasiaExecutor>, AppError> {
        Ok(
            sqlx::query_as::<_, EuthanasiaExecutor>(QUALIFIED_EXECUTORS_SQL)
                .fetch_all(pool)
                .await?,
        )
    }

    /// 開單獸醫撤回安樂死單（PI 尚未回應前）。
    ///
    /// tx + FOR UPDATE + version optimistic lock + audit，全 tx 原子。
    /// - 只有開單獸醫本人或 admin 可撤回；其他人一律 `NotFound`（不洩漏單據存在與否）。
    /// - 只有 `pending_pi` 可撤回：PI 一旦回應，單據就進入同意／仲裁流程，不再由開單端單方面取消。
    /// - 不是簽章節點（開單本身也不簽），但理由必填，寫進 `change_reasons` 與 audit。
    pub async fn withdraw(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        req: &WithdrawEuthanasiaOrderRequest,
    ) -> Result<EuthanasiaOrder, AppError> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            SELECT id, animal_id, vet_user_id, pi_user_id, reason,
                   status,
                   deadline_at, pi_responded_at, executed_at, executed_by,
                   created_at, updated_at, version
            FROM euthanasia_orders
            WHERE id = $1 AND (vet_user_id = $2 OR $3)
            FOR UPDATE
            "#,
        )
        .bind(order_id)
        .bind(user.id)
        .bind(user.is_admin())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到指定的安樂死單據".to_string()))?;

        if before.status != EuthanasiaOrderStatus::PendingPi {
            return Err(AppError::BadRequest(format!(
                "單據狀態為「{}」，不可撤回",
                before.status.display_name()
            )));
        }

        let after = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            UPDATE euthanasia_orders
            SET status = 'cancelled',
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
              AND status = 'pending_pi'
              AND ($2::INT IS NULL OR version = $2)
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by,
                      created_at, updated_at, version
            "#,
        )
        .bind(order_id)
        .bind(req.version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict(CONFLICT_MSG.to_string()))?;

        Self::record_withdrawal_tx(&mut tx, actor, &before, &after, &req.reason).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order_id)).await;

        Self::spawn_notify(
            pool,
            actor,
            order_id,
            after.pi_user_id,
            NotifyKind::Withdrawn,
        );
        Ok(after)
    }

    /// 撤回的理由與 audit（與單據 UPDATE 同 tx）。
    async fn record_withdrawal_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        before: &EuthanasiaOrder,
        after: &EuthanasiaOrder,
        reason: &str,
    ) -> Result<(), AppError> {
        let user = actor.require_user()?;
        sqlx::query(
            r#"
            INSERT INTO change_reasons (entity_type, entity_id, change_type, reason, changed_by)
            VALUES ($1, $2::text, 'WITHDRAW', $3, $4)
            "#,
        )
        .bind(ORDER_ENTITY_TYPE)
        .bind(after.id.to_string())
        .bind(reason)
        .bind(user.id)
        .execute(&mut **tx)
        .await?;

        let display = format!("撤回安樂死單 (原因: {reason})");
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_ORDER_WITHDRAWN,
                entity: Some(AuditEntity::new(ORDER_ENTITY_TYPE, after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(before), Some(after))),
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }

    /// PI 同意執行安樂死
    ///
    /// R30-A：tx + FOR UPDATE + version optimistic lock + audit + sign_record_tx。
    /// 全 tx 原子；簽章失敗整 tx rollback，不留簽章孤兒。
    pub async fn pi_approve(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        req: &PiApproveEuthanasiaRequest,
    ) -> Result<EuthanasiaOrder, AppError> {
        let user = actor.require_user()?;
        let acting_user_id = user.id;

        let mut tx = pool.begin().await?;

        let (before, delegation) =
            Self::lock_order_for_pi(&mut tx, order_id, acting_user_id).await?;
        if before.status != EuthanasiaOrderStatus::PendingPi {
            return Err(AppError::BadRequest(format!(
                "單據狀態為「{}」，不可執行此操作",
                before.status.display_name()
            )));
        }

        // version optimistic lock + 一次 UPDATE 到 approved
        let after = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            UPDATE euthanasia_orders
            SET status = 'approved',
                pi_responded_at = NOW(),
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
              AND status = 'pending_pi'
              AND ($2::INT IS NULL OR version = $2)
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by,
                      created_at, updated_at, version
            "#,
        )
        .bind(order_id)
        .bind(req.version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict(CONFLICT_MSG.to_string()))?;

        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_ORDER_APPROVED,
                entity: Some(AuditEntity::new(
                    ORDER_ENTITY_TYPE,
                    order_id,
                    &order_id.to_string(),
                )),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        // 簽章 — PI 批准必須簽（或持生效中代理授權的代理人代簽，見 lock_order_for_pi）
        let content = format!("euthanasia_pi_approve:{order_id}");
        if let Some((delegation_id, delegation_protocol_id)) = delegation {
            SignatureService::sign_record_delegated_tx(
                &mut tx,
                pool,
                actor,
                ORDER_ENTITY_TYPE,
                &order_id.to_string(),
                acting_user_id,
                DelegationRef {
                    id: delegation_id,
                    protocol_id: delegation_protocol_id,
                },
                SignatureType::Approve,
                &content,
                req.password.as_deref(),
                req.handwriting_svg.as_deref(),
                req.stroke_data.as_ref(),
            )
            .await?;
        } else {
            SignatureService::sign_record_tx(
                &mut tx,
                pool,
                actor,
                ORDER_ENTITY_TYPE,
                &order_id.to_string(),
                acting_user_id,
                SignatureType::Approve,
                &content,
                req.password.as_deref(),
                req.handwriting_svg.as_deref(),
                req.stroke_data.as_ref(),
            )
            .await?;
        }

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order_id)).await;

        // 通知獸醫（commit 後 fire-and-forget）
        Self::spawn_notify(
            pool,
            actor,
            order_id,
            after.vet_user_id,
            NotifyKind::Approved,
        );

        Ok(after)
    }

    /// PI 申請暫緩
    ///
    /// R30-A 設計決策 D2：取消「先 appealed → 再 chair_arbitration」中間態，
    /// 改為「無 chair → appealed」「有 chair → chair_arbitration」一次到位，
    /// 消除 race window。整 fn 包一個 tx；不需簽章（PI 申訴不是非否認性節點，
    /// chair_decide 才是）。
    pub async fn pi_appeal(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        req: &CreateEuthanasiaAppealRequest,
    ) -> Result<EuthanasiaAppeal, AppError> {
        let user = actor.require_user()?;
        // 代理人申請暫緩時，`euthanasia_appeals.pi_user_id` 記的是實際操作者
        // （代理人自己），與 `euthanasia_orders.pi_user_id`（借位值/真 PI）不必然相同。
        //
        // ⚠️ 這一句「語意不變」原本寫得太寬鬆（CodeRabbit #53 第四輪指出的方向）：
        // 在本次改動之前，授權檢查寫死 `pi_user_id = $2`，所以這欄**必然**是計畫 PI；
        // 開放代理人之後它可能是代理人。欄位名沒變、值的意義變了——事後稽核很容易
        // 誤讀成「PI 本人親自申請了暫緩」。所以下面把授權本身記進 `delegation_id`
        // （migration 010），讓紀錄自己說得出是不是代簽。
        let acting_user_id = user.id;

        let mut tx = pool.begin().await?;

        let (before, delegation) =
            Self::lock_order_for_pi(&mut tx, order_id, acting_user_id).await?;
        if before.status != EuthanasiaOrderStatus::PendingPi {
            return Err(AppError::BadRequest(format!(
                "單據狀態為「{}」，不可申請暫緩",
                before.status.display_name()
            )));
        }

        // 查找 CHAIR 用戶（在 tx 內，但 read-only — 與業務 row 無關）
        let chair: Option<(Uuid,)> = sqlx::query_as(
            r#"
            SELECT u.id
            FROM users u
            JOIN user_roles ur ON u.id = ur.user_id
            JOIN roles r ON ur.role_id = r.id
            WHERE r.code = 'IACUC_CHAIR' AND u.is_active = true
            LIMIT 1
            "#,
        )
        .fetch_optional(&mut *tx)
        .await?;

        let chair_user_id = chair.map(|c| c.0);
        let chair_deadline = Utc::now() + Duration::hours(24);

        // 代簽授權在同一個 tx 內重驗並鎖住（與代簽簽章共用同一道判準，見
        // `SignatureService::assert_delegation_still_valid_tx`）。
        //
        // `lock_order_for_pi` 解出授權時**沒有**對授權列下鎖，所以「撤銷交易在解出
        // 之後、寫入之前 commit」這個時序是成立的——那正是第二輪在簽章側修掉的同一
        // 個競態，暫緩這條路徑同樣要關門，否則會出現一筆「依已撤銷的授權提出」的
        // 暫緩申請，而它還會據此改動單據狀態。
        if let Some((delegation_id, delegation_protocol_id)) = delegation {
            SignatureService::assert_delegation_still_valid_tx(
                &mut tx,
                DelegationRef {
                    id: delegation_id,
                    protocol_id: delegation_protocol_id,
                },
                acting_user_id,
            )
            .await?;
        }

        // 建立暫緩申請
        let appeal = sqlx::query_as::<_, EuthanasiaAppeal>(
            r#"
            INSERT INTO euthanasia_appeals (
                order_id, pi_user_id, reason, attachment_path, chair_user_id, chair_deadline_at,
                delegation_id
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING id, order_id, pi_user_id, reason, attachment_path, chair_user_id,
                      chair_decision, chair_decided_at, chair_deadline_at, created_at, version,
                      delegation_id
            "#,
        )
        .bind(order_id)
        .bind(acting_user_id)
        .bind(&req.reason)
        .bind(&req.attachment_path)
        .bind(chair_user_id)
        .bind(chair_deadline)
        .bind(delegation.map(|(id, _)| id))
        .fetch_one(&mut *tx)
        .await?;

        // D2：一次 UPDATE 到正確終態 — 有 chair → chair_arbitration，否則 → appealed
        // 同時 version optimistic lock。
        let target_status = if chair_user_id.is_some() {
            "chair_arbitration"
        } else {
            "appealed"
        };
        let after = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            UPDATE euthanasia_orders
            SET status = ($2::TEXT)::euthanasia_order_status,
                pi_responded_at = NOW(),
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
              AND status = 'pending_pi'
              AND ($3::INT IS NULL OR version = $3)
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by,
                      created_at, updated_at, version
            "#,
        )
        .bind(order_id)
        .bind(target_status)
        .bind(req.version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict(CONFLICT_MSG.to_string()))?;

        let display = format!("申訴: {}", req.reason);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_ORDER_APPEALED,
                entity: Some(AuditEntity::new(ORDER_ENTITY_TYPE, order_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order_id)).await;

        // 通知裁決者（commit 後 fire-and-forget）。
        // 有主席 → 通知主席；找不到在職主席 → 通知系統管理員：IACUC 不該沒有主席，
        // 這代表角色指派出了問題，而這張單在有人持仲裁權接手之前不會前進。
        let reason = req.reason.clone();
        let pool_clone = pool.clone();
        let actor_clone = actor.clone();
        tokio::spawn(async move {
            let svc = NotificationService::new(pool_clone.clone());
            let res = match chair_user_id {
                Some(chair_id) => {
                    svc.notify_euthanasia_appeal(order_id, chair_id, &reason)
                        .await
                }
                None => svc.notify_euthanasia_appeal_unassigned(order_id).await,
            };
            if let Err(e) = res {
                tracing::error!("發送暫緩通知失敗: {e}");
                Self::log_notification_failure(&pool_clone, &actor_clone, order_id, &e.to_string())
                    .await;
            }
        });

        Ok(appeal)
    }

    /// CHAIR 裁決
    ///
    /// R30-A：tx + FOR UPDATE + version optimistic lock + audit + sign_record_tx。
    pub async fn chair_decide(
        pool: &PgPool,
        actor: &ActorContext,
        appeal_id: Uuid,
        req: &ChairDecisionRequest,
    ) -> Result<EuthanasiaAppeal, AppError> {
        let user = actor.require_user()?;
        let chair_user_id = user.id;

        let mut tx = pool.begin().await?;

        // FOR UPDATE 鎖 appeal row
        let appeal_before: EuthanasiaAppeal = sqlx::query_as::<_, EuthanasiaAppeal>(
            r#"
            SELECT id, order_id, pi_user_id, reason, attachment_path, chair_user_id,
                   chair_decision, chair_decided_at, chair_deadline_at, created_at, version,
                   delegation_id
            FROM euthanasia_appeals
            WHERE id = $1 AND (chair_user_id = $2 OR chair_user_id IS NULL)
            FOR UPDATE
            "#,
        )
        .bind(appeal_id)
        .bind(chair_user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到待裁決的暫緩申請".to_string()))?;
        // `chair_user_id IS NULL` = 申請暫緩當下沒有任何在職主席（見 `pi_appeal`）。
        // 這種單原本沒有任何人過得了上面的 `chair_user_id = $2`，單據就永遠停在
        // `appealed`。現在由第一位持仲裁權（handler 已檢查）的人接手，並在下方 UPDATE
        // 把自己寫進 `chair_user_id` 留下紀錄。已指定裁決者的單維持只認被指定的人。

        if appeal_before.chair_decision.is_some() {
            return Err(AppError::Conflict("此暫緩申請已被裁決".to_string()));
        }

        // 同 tx 內鎖 order row（後面要 UPDATE order.status）
        let order_id = appeal_before.order_id;
        let order_before: EuthanasiaOrder = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            SELECT id, animal_id, vet_user_id, pi_user_id, reason,
                   status,
                   deadline_at, pi_responded_at, executed_at, executed_by,
                   created_at, updated_at, version
            FROM euthanasia_orders
            WHERE id = $1
            FOR UPDATE
            "#,
        )
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到對應的安樂死單據".to_string()))?;

        // 只有仍在等待裁決的單可以被裁決。下方 UPDATE order 沒有 status 條件，
        // 少了這道檢查，一筆未裁決的暫緩申請就能把任何狀態的單改寫成 cancelled／approved。
        if !matches!(
            order_before.status,
            EuthanasiaOrderStatus::ChairArbitration | EuthanasiaOrderStatus::Appealed
        ) {
            return Err(AppError::BadRequest(format!(
                "單據狀態為「{}」，不可裁決",
                order_before.status.display_name()
            )));
        }

        // 決定 order 終態 — fail-closed 白名單：未知 decision 一律拒絕，
        // 絕不預設走「approved（可執行安樂死）」路徑（Critical / #262 fail-open）。
        // 放在任何 UPDATE 之前，非法值不寫入 appeal / order。
        let new_status = match req.decision.as_str() {
            DECISION_APPROVE_APPEAL => "cancelled", // 暫緩成功，取消安樂死
            DECISION_REJECT_APPEAL => "approved",   // 駁回暫緩，可以執行安樂死
            _ => {
                return Err(AppError::BadRequest(
                    "無效的仲裁決定（須為 approve_appeal 或 reject_appeal）".to_string(),
                ))
            }
        };

        // UPDATE appeal — version optimistic lock
        let appeal_after = sqlx::query_as::<_, EuthanasiaAppeal>(
            r#"
            UPDATE euthanasia_appeals
            SET chair_decision = $1,
                chair_decided_at = NOW(),
                chair_user_id = COALESCE(chair_user_id, $4),
                version = version + 1
            WHERE id = $2
              AND chair_decision IS NULL
              AND ($3::INT IS NULL OR version = $3)
            RETURNING id, order_id, pi_user_id, reason, attachment_path, chair_user_id,
                      chair_decision, chair_decided_at, chair_deadline_at, created_at, version,
                      delegation_id
            "#,
        )
        .bind(&req.decision)
        .bind(appeal_id)
        .bind(req.version)
        .bind(chair_user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict(CONFLICT_MSG.to_string()))?;

        // UPDATE order — 根據裁決結果改終態（new_status 已於上方 fail-closed 決定）
        let order_after = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            UPDATE euthanasia_orders
            SET status = ($2::TEXT)::euthanasia_order_status,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by,
                      created_at, updated_at, version
            "#,
        )
        .bind(order_id)
        .bind(new_status)
        .fetch_one(&mut *tx)
        .await?;

        // Audit — 1 筆 chair decided（覆蓋 appeal + order 兩個變更）
        let display = format!("仲裁決定: {} → order={}", req.decision, new_status);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_CHAIR_DECIDED,
                entity: Some(AuditEntity::new(APPEAL_ENTITY_TYPE, appeal_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&order_before), Some(&order_after))),
                request_context: None,
            },
        )
        .await?;

        // 簽章 — chair 決定為 21 CFR §11 非否認性終決
        let content = format!("euthanasia_chair_decide:{appeal_id}:{}", req.decision);
        SignatureService::sign_record_tx(
            &mut tx,
            pool,
            actor,
            APPEAL_ENTITY_TYPE,
            &appeal_id.to_string(),
            chair_user_id,
            SignatureType::Approve,
            &content,
            req.password.as_deref(),
            req.handwriting_svg.as_deref(),
            req.stroke_data.as_ref(),
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(appeal_after.order_id)).await;

        Ok(appeal_after)
    }

    /// 執行安樂死
    ///
    /// R30-A：tx + FOR UPDATE + version + audit + sign_record_tx + animal status
    /// update + sacrifice insert 全部同 tx。執行為不可逆操作，必須簽章。
    pub async fn execute(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        req: &ExecuteEuthanasiaRequest,
    ) -> Result<EuthanasiaOrder, AppError> {
        let user = actor.require_user()?;
        let executor_id = user.id;

        let mut tx = pool.begin().await?;

        // FOR UPDATE 鎖 order
        let before: EuthanasiaOrder = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            SELECT id, animal_id, vet_user_id, pi_user_id, reason,
                   status,
                   deadline_at, pi_responded_at, executed_at, executed_by,
                   created_at, updated_at, version
            FROM euthanasia_orders
            WHERE id = $1
            FOR UPDATE
            "#,
        )
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("找不到安樂死單據".to_string()))?;

        if before.status != EuthanasiaOrderStatus::Approved {
            return Err(AppError::BadRequest(format!(
                "單據狀態為「{}」，不可執行",
                before.status.display_name()
            )));
        }

        // 核准後、執行前動物可能已登記猝死、犧牲或轉出；照樣執行會覆寫原本的離場紀錄。
        // 鎖住動物列，與其他離場流程序列化。
        let animal_status: AnimalStatus =
            sqlx::query_scalar("SELECT status FROM animals WHERE id = $1 FOR UPDATE")
                .bind(before.animal_id)
                .fetch_one(&mut *tx)
                .await?;
        if animal_status.is_terminal() {
            return Err(AppError::BusinessRule(format!(
                "動物已離場（{}），不可再執行安樂死單",
                animal_status.display_name()
            )));
        }

        let witness_id = require_witness_tx(&mut tx, executor_id, req.witness_user_id).await?;

        // UPDATE order — version optimistic lock
        let after = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            UPDATE euthanasia_orders
            SET status = 'executed',
                executed_at = NOW(),
                executed_by = $1,
                witness_user_id = $4,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $2
              AND status = 'approved'
              AND ($3::INT IS NULL OR version = $3)
            RETURNING id, animal_id, vet_user_id, pi_user_id, reason,
                      status,
                      deadline_at, pi_responded_at, executed_at, executed_by, witness_user_id,
                      created_at, updated_at, version
            "#,
        )
        .bind(executor_id)
        .bind(order_id)
        .bind(req.version)
        .bind(witness_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict(CONFLICT_MSG.to_string()))?;

        // 動物狀態 → Euthanized；移出欄位
        mark_left(&mut tx, before.animal_id, AnimalStatus::Euthanized).await?;

        // 自動建立空犧牲紀錄供執行者填寫
        sqlx::query(
            r#"
            INSERT INTO animal_sacrifices (
                animal_id, sacrifice_date, zoletil_dose,
                method_electrocution, method_bloodletting,
                confirmed_sacrifice, created_by, created_at, updated_at
            )
            VALUES ($1, $3, NULL, false, false, false, $2, NOW(), NOW())
            ON CONFLICT (animal_id) WHERE voided_at IS NULL DO NOTHING
            "#,
        )
        .bind(before.animal_id)
        .bind(executor_id)
        .bind(crate::time::today_taiwan_naive())
        .execute(&mut *tx)
        .await?;

        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: EVT_ORDER_EXECUTED,
                entity: Some(AuditEntity::new(
                    ORDER_ENTITY_TYPE,
                    order_id,
                    &order_id.to_string(),
                )),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        // 在場人員一併進入簽章內容，事後改欄位就會與簽章不符
        let content = format!("euthanasia_execute:{order_id}:witness:{witness_id}");
        SignatureService::sign_record_tx(
            &mut tx,
            pool,
            actor,
            ORDER_ENTITY_TYPE,
            &order_id.to_string(),
            executor_id,
            SignatureType::Confirm,
            &content,
            req.password.as_deref(),
            req.handwriting_svg.as_deref(),
            req.stroke_data.as_ref(),
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order_id)).await;

        Ok(after)
    }

    /// 檢查並處理超時的安樂死單據（供排程器呼叫）
    ///
    /// R30-A：scheduler 呼叫，actor 為 System；不需簽章。
    /// R30-3b：每筆超時改用 [`approve_timeout_order_tx`] / [`approve_timeout_appeal_tx`]
    /// service fn，把 UPDATE + audit + in-app notification + email outbox 包進同一 tx，
    /// 達成 all-or-nothing。本 cron 函式收斂為 thin loop（拓 SELECT + iterate）。
    /// 詳見 `docs/dev/notification-and-outbox.md`。
    ///
    /// `now` 由 caller 一次取定後 propagate 到 SELECT + per-row UPDATE，避免 app 時鐘
    /// 與 DB `NOW()` 漂移造成 SELECT 選中但 UPDATE WHERE 失敗的浪費（gemini PR #306）。
    pub async fn check_expired_orders(pool: &PgPool) -> Result<i32, AppError> {
        let actor = ActorContext::System {
            reason: "euthanasia_timeout_scheduler",
        };
        let now = Utc::now();
        let mut count = 0;

        // PI 超時未回應的單據 candidates（read-only SELECT）
        // gemini PR #307 medium：LIMIT 100 防超時單據暴量導致排程執行時間過長
        // 與下一輪重疊；剩餘 candidates 由下一輪 cron tick（5min）處理
        let candidates = sqlx::query_as::<_, ExpiredOrderRow>(
            "SELECT id, vet_user_id FROM euthanasia_orders \
             WHERE status = 'pending_pi' AND deadline_at < $1 \
             ORDER BY deadline_at LIMIT 100",
        )
        .bind(now)
        .fetch_all(pool)
        .await?;

        for order in &candidates {
            match Self::approve_timeout_order_tx(pool, &actor, order.id, order.vet_user_id, now)
                .await
            {
                Ok(true) => count += 1,
                Ok(false) => {} // race: 已被另一個 worker 處理，noop
                Err(e) => tracing::error!(
                    order_id = %order.id,
                    error = %e,
                    "approve_timeout_order_tx failed; will retry next tick"
                ),
            }
        }

        // CHAIR 超時未裁決的暫緩申請 candidates（同上：LIMIT 100 + 排序，剩餘下輪處理）
        let appeal_candidates = sqlx::query_as::<_, ExpiredAppealRow>(
            r#"
            SELECT ea.id, ea.order_id, eo.vet_user_id
            FROM euthanasia_appeals ea
            JOIN euthanasia_orders eo ON ea.order_id = eo.id
            WHERE ea.chair_decision IS NULL
              AND ea.chair_deadline_at < $1
              AND eo.status = 'chair_arbitration'
            ORDER BY ea.chair_deadline_at LIMIT 100
            "#,
        )
        .bind(now)
        .fetch_all(pool)
        .await?;

        for appeal in &appeal_candidates {
            match Self::approve_timeout_appeal_tx(pool, &actor, appeal, now).await {
                Ok(true) => count += 1,
                Ok(false) => {} // race
                Err(e) => tracing::error!(
                    appeal_id = %appeal.id,
                    order_id = %appeal.order_id,
                    error = %e,
                    "approve_timeout_appeal_tx failed; will retry next tick"
                ),
            }
        }

        Ok(count)
    }

    /// R30-3b：原子處理一筆 PI 超時 order — UPDATE + audit + in-app notification +
    /// email outbox 全在同一 tx。回傳 true = 成功處理；false = race（被別 worker 搶）。
    ///
    /// 與 [`check_expired_orders`] 拆開讓邏輯可獨立測試 + 未來其他 caller（admin
    /// 手動 timeout、batch CLI 等）可複用。
    async fn approve_timeout_order_tx(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        vet_user_id: Uuid,
        now: chrono::DateTime<Utc>,
    ) -> Result<bool, AppError> {
        let mut tx = pool.begin().await?;

        // CAS UPDATE：confirm 仍在 pending_pi 且已過期，否則 race → noop
        // 用 caller 傳入的 now 取代 DB NOW() 確保與 SELECT candidates 使用同一時間戳
        let updated: Option<(i32,)> = sqlx::query_as(
            r#"
            UPDATE euthanasia_orders
            SET status = 'approved', updated_at = NOW(), version = version + 1
            WHERE id = $1 AND status = 'pending_pi' AND deadline_at < $2
            RETURNING version
            "#,
        )
        .bind(order_id)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;

        if updated.is_none() {
            tx.rollback().await?;
            return Ok(false);
        }

        let audit_display = format!("PI 超時未回應，自動核准 (order_id={})", order_id);
        let email_body = format!(
            "因 PI 超時未回應，order_id={} 已自動核准。請登入系統完成執行。",
            order_id
        );
        finalize_timeout_approval_tx(
            &mut tx,
            actor,
            TimeoutApprovalArgs {
                entity_type: ORDER_ENTITY_TYPE,
                entity_id: order_id,
                order_id,
                vet_user_id,
                audit_display: &audit_display,
                email_body: &email_body,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(order_id)).await;
        Ok(true)
    }

    /// R30-3b：原子處理一筆 CHAIR 超時 appeal — 同 [`approve_timeout_order_tx`] 模式。
    async fn approve_timeout_appeal_tx(
        pool: &PgPool,
        actor: &ActorContext,
        appeal: &ExpiredAppealRow,
        now: chrono::DateTime<Utc>,
    ) -> Result<bool, AppError> {
        let mut tx = pool.begin().await?;

        // CAS UPDATE appeal：confirm 仍未裁決且已過期
        let appeal_updated: Option<(i32,)> = sqlx::query_as(
            r#"
            UPDATE euthanasia_appeals
            SET chair_decision = 'timeout_rejected',
                chair_decided_at = NOW(),
                version = version + 1
            WHERE id = $1 AND chair_decision IS NULL AND chair_deadline_at < $2
            RETURNING version
            "#,
        )
        .bind(appeal.id)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;

        if appeal_updated.is_none() {
            tx.rollback().await?;
            return Ok(false);
        }

        // 連帶把 order 從 chair_arbitration 推回 approved
        // gemini PR #306 high：必須驗證 rows_affected 否則 appeal/order 狀態會 drift
        let order_update = sqlx::query(
            "UPDATE euthanasia_orders \
             SET status = 'approved', updated_at = NOW(), version = version + 1 \
             WHERE id = $1 AND status = 'chair_arbitration'",
        )
        .bind(appeal.order_id)
        .execute(&mut *tx)
        .await?;

        if order_update.rows_affected() != 1 {
            tx.rollback().await?;
            tracing::error!(
                order_id = %appeal.order_id,
                appeal_id = %appeal.id,
                rows_affected = order_update.rows_affected(),
                "approve_timeout_appeal_tx: order UPDATE expected 1 row but got {}, rolled back to avoid appeal/order drift",
                order_update.rows_affected()
            );
            return Err(AppError::Internal(format!(
                "appeal {} order {} update affected {} rows (expected 1, status may have drifted)",
                appeal.id,
                appeal.order_id,
                order_update.rows_affected()
            )));
        }

        let audit_display = format!(
            "CHAIR 超時未裁決，自動駁回暫緩 (order_id={}, appeal_id={})",
            appeal.order_id, appeal.id
        );
        let email_body = format!(
            "因 CHAIR 超時未裁決暫緩申請，order_id={} 已自動核准。請登入系統完成執行。",
            appeal.order_id
        );
        finalize_timeout_approval_tx(
            &mut tx,
            actor,
            TimeoutApprovalArgs {
                entity_type: APPEAL_ENTITY_TYPE,
                entity_id: appeal.id,
                order_id: appeal.order_id,
                vet_user_id: appeal.vet_user_id,
                audit_display: &audit_display,
                email_body: &email_body,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(appeal.order_id)).await;
        Ok(true)
    }

    // ============================================================
    // Helpers
    // ============================================================

    /// FOR UPDATE 鎖 order，並驗證 PI 身分。
    /// 鎖定並回傳這張安樂死單，同時解出「操作者是 PI 本人還是代理人」——回傳的
    /// `Option` 非 NULL 時是 `(protocol_pi_delegates.id, protocol_id)`，兩者都要
    /// 往下傳給 `sign_record_delegated_tx`（它會在同 tx 內對這筆授權下 `FOR UPDATE`
    /// 逐項重驗，見該函式說明）；PI 本人操作則為 `None`。
    /// `protocol_id` 一併回傳的理由：`euthanasia_orders` 沒有 protocol 欄位，
    /// 而簽章端要驗「這筆授權屬於這份計畫」，從 `entity_id`（order id）推不出來。
    ///
    /// ⚠️ 這仍是本服務唯一的 IDOR 防線（handler 層不重驗，見 `handlers/euthanasia.rs`
    /// 的 `approve_order`/`appeal_order`）：對不上 `pi_user_id` 本人、也對不上
    /// 任何生效中代理人時一律 `NotFound`（不是 `Forbidden`，避免洩漏單據存在與否）。
    ///
    /// `euthanasia_orders` 本身沒有 `protocol_id` 欄位，代理人比對需經
    /// `animals.iacuc_no = protocols.iacuc_no` 解到計畫（與 `access.rs` 的
    /// `get_animal_protocol_id` 同一個 join 路徑）。`FOR UPDATE OF eo` 只鎖單據列，
    /// 不連帶鎖 animals/protocols/protocol_pi_delegates。
    async fn lock_order_for_pi(
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        acting_user_id: Uuid,
    ) -> Result<(EuthanasiaOrder, Option<(Uuid, Uuid)>), AppError> {
        let direct = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            SELECT id, animal_id, vet_user_id, pi_user_id, reason,
                   status,
                   deadline_at, pi_responded_at, executed_at, executed_by,
                   created_at, updated_at, version
            FROM euthanasia_orders
            WHERE id = $1 AND pi_user_id = $2
            FOR UPDATE
            "#,
        )
        .bind(order_id)
        .bind(acting_user_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(order) = direct {
            return Ok((order, None));
        }

        // sqlx 的 tuple FromRow 是逐欄 Decode，不支援「巢狀 FromRow 結構 + 一個純量欄」
        // 混在同一個 tuple 裡解——分兩句查：先確認代理資格（順帶拿 delegation id），
        // 通過才對單據本身下 FOR UPDATE。
        let delegation: Option<(Uuid, Uuid)> = sqlx::query_as(
            r#"
            SELECT d.id, d.protocol_id
            FROM protocol_pi_delegates d
            JOIN protocols pr ON pr.id = d.protocol_id
            JOIN animals a ON a.iacuc_no = pr.iacuc_no
            JOIN euthanasia_orders eo ON eo.animal_id = a.id
            WHERE eo.id = $1 AND d.delegate_user_id = $2 AND d.revoked_at IS NULL
              AND (d.expires_at IS NULL OR d.expires_at > now())
            "#,
        )
        .bind(order_id)
        .bind(acting_user_id)
        .fetch_optional(&mut **tx)
        .await?;

        let Some(delegation) = delegation else {
            return Err(AppError::NotFound("找不到指定的安樂死單據".to_string()));
        };

        let order = sqlx::query_as::<_, EuthanasiaOrder>(
            r#"
            SELECT id, animal_id, vet_user_id, pi_user_id, reason,
                   status,
                   deadline_at, pi_responded_at, executed_at, executed_by,
                   created_at, updated_at, version
            FROM euthanasia_orders
            WHERE id = $1
            FOR UPDATE
            "#,
        )
        .bind(order_id)
        .fetch_one(&mut **tx)
        .await?;

        Ok((order, Some(delegation)))
    }

    fn spawn_notify(
        pool: &PgPool,
        actor: &ActorContext,
        order_id: Uuid,
        recipient_id: Uuid,
        kind: NotifyKind,
    ) {
        let pool_clone = pool.clone();
        let actor_clone = actor.clone();
        tokio::spawn(async move {
            let svc = NotificationService::new(pool_clone.clone());
            let res = match kind {
                NotifyKind::Approved => {
                    svc.notify_euthanasia_approved(order_id, recipient_id).await
                }
                NotifyKind::Withdrawn => {
                    svc.notify_euthanasia_withdrawn(order_id, recipient_id)
                        .await
                }
            };
            if let Err(e) = res {
                tracing::error!("發送安樂死通知失敗: {e}");
                Self::log_notification_failure(&pool_clone, &actor_clone, order_id, &e.to_string())
                    .await;
            }
        });
    }
}

enum NotifyKind {
    /// PI 已同意 → 通知開單獸醫
    Approved,
    /// 開單獸醫已撤回 → 通知 PI
    Withdrawn,
}

/// R30-3b: 「超時自動核准」共用後置處理參數封裝。
///
/// CLAUDE.md §2「函數參數數量 ≤ 5 個（超過封裝為 struct）」— 8 參數 → 6 個業務欄位
/// 進 struct，主 fn 只剩 `tx` / `actor` / `args`。
struct TimeoutApprovalArgs<'a> {
    /// audit entity_type — `ORDER_ENTITY_TYPE` / `APPEAL_ENTITY_TYPE`
    entity_type: &'a str,
    /// audit entity_id — order_id 或 appeal_id（依 entity_type 對應）
    entity_id: Uuid,
    /// in-app notification + email outbox 的 source — 永遠是 order_id
    order_id: Uuid,
    /// 通知收件人 user
    vet_user_id: Uuid,
    /// audit display 文字
    audit_display: &'a str,
    /// email plain body 文字（caller 已 i18n）
    email_body: &'a str,
}

/// R30-3b: 「超時自動核准」共用後置處理 — audit + in-app notification + email outbox。
///
/// 抽出讓 [`approve_timeout_order_tx`] / [`approve_timeout_appeal_tx`] 共用，
/// 避免重複 + 讓兩主 fn ≤50 行（CLAUDE.md §2）。
async fn finalize_timeout_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    args: TimeoutApprovalArgs<'_>,
) -> Result<(), AppError> {
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "ANIMAL",
            event_type: EVT_ORDER_TIMEOUT,
            entity: Some(AuditEntity::new(
                args.entity_type,
                args.entity_id,
                args.audit_display,
            )),
            data_diff: None,
            request_context: None,
        },
    )
    .await?;

    NotificationService::notify_euthanasia_timeout_approved_tx(tx, args.order_id, args.vet_user_id)
        .await?;

    enqueue_timeout_email_tx(
        tx,
        actor,
        args.vet_user_id,
        args.order_id,
        "[超時核准] 安樂死執行權限已解鎖",
        args.email_body,
    )
    .await?;

    Ok(())
}

/// R30-3b: 把超時通知 email 排進 outbox（同 tx）。
///
/// 查 vet user 的 email 後組 payload；email 缺失（或 user 已停用 / 軟刪除）
/// 時 log warn 但**不中斷 tx**（通知是 best-effort 的延伸，業務 mutation
/// 已成功）。送達由 outbox worker 接手 retry 5 次（exp backoff）+
/// DEAD-letter alert。
///
/// gemini PR #307 medium：query 加 `is_active = true AND deleted_at IS NULL`
/// 守衛，避免發給已停用 / 已刪除的使用者產生無效 outbox 任務。
async fn enqueue_timeout_email_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    vet_user_id: Uuid,
    order_id: Uuid,
    subject: &str,
    plain_body: &str,
) -> Result<(), AppError> {
    let vet_email: Option<String> = sqlx::query_scalar(
        "SELECT email FROM users \
         WHERE id = $1 AND email IS NOT NULL AND is_active = true AND deleted_at IS NULL",
    )
    .bind(vet_user_id)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(email) = vet_email else {
        tracing::warn!(
            vet_user_id = %vet_user_id,
            order_id = %order_id,
            "outbox: skip euthanasia timeout email — vet has no email on record (or user inactive/deleted)"
        );
        return Ok(());
    };

    // gemini PR #306 security-medium：plain_body 進 HTML 前必須 escape 防 XSS
    // utils::html_escape::html_escape_minimal — 通用 helper，其他 outbox caller 都應用此
    let html_body = format!(
        "<p>{}</p><p>order_id: <code>{}</code></p>",
        crate::utils::html_escape::html_escape_minimal(plain_body),
        order_id
    );
    let payload = serde_json::json!({
        "to": email,
        "subject": subject,
        "plain_body": plain_body,
        "html_body": html_body,
    });

    OutboxService::enqueue_tx(tx, actor, "email", payload, (ORDER_ENTITY_TYPE, order_id)).await?;
    Ok(())
}
