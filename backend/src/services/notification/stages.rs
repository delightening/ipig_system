//! 關卡待辦：把「這筆現在卡在誰手上」算出來，並把待處理清單**同步**到那個結果。
//!
//! # 為什麼是「同步」而不是「建立 / 解除」配對
//!
//! 既有的置頂待辦全部走「送出時建立、完成時解除」的配對寫法。2026-08-07 的巡場事故
//! 證明了那個形狀的代價：解除只掛在 happy path 上，撤回 / 刪除 / 作廢 / 轉單每多一條
//! 就多一次漏接機會，而漏接的後果是使用者的待辦永久卡死且**依設計不可手動清除**
//! （見 `reconcile.rs` 模組註解）。
//!
//! 本模組改成冪等的一次同步：**「這筆現在該在誰的待辦清單裡」是狀態的函數**，
//! 呼叫 [`NotificationService::sync_stage_todos_tx`] 就把清單對齊到那個答案——
//! 多的解除、缺的補上。呼叫端不必知道自己是哪一種轉換，也就沒有「這條路徑要不要
//! 記得解除」這個問題。同一筆重複呼叫不會產生第二則待辦。
//!
//! # 硬規則：收件人必須與該關卡的授權判準同源
//!
//! 每一關的權限碼 / 角色碼 / SoD 排除對象都標了抄自哪一行。分岔的後果是使用者收到
//! 一則點下去拿 403 的待辦——**比不通知更糟**，因為待辦不能手動清掉。
//!
//! ⚠️ 候選人查詢一律用 `repositories::pending_owner` 的三支
//! （它們處理了 `has_permission()` 對管理員短路這件事，見該檔註解），
//! 不要自己接 `user_roles` / `role_permissions`。
//!
//! # 與 `services/pending_owner.rs` 的分工
//!
//! 那邊算「卡在誰」給**列表頁顯示**（回人名與人數），這邊算「發給誰」給**待辦清單**。
//! 單據三關的判準已在那邊，故本模組直接呼叫它的
//! [`crate::services::pending_owner::document::stage_recipients_for_document`]，不重寫一份。
//! 其餘關卡的判準目前只有本模組有；`services/pending_owner` 日後展開到同樣的關卡時，
//! **兩邊必須收斂成一份**（TODO.md R112-7）。

use std::collections::HashSet;

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::constants::STAGE_TODO_SYNC_LOCK_PREFIX;
use crate::error::AppError;
use crate::models::{
    CreateNotificationRequest, NotificationType, PRIORITY_NORMAL, PRIORITY_PINNED,
    RECIPIENT_ROLE_APPROVER,
};
use crate::repositories::pending_owner as candidates;

use super::dispatcher::{EventContext, NotificationPayload};
use super::{stage_rules, stage_rules_admin, stage_rules_animal, NotificationService};

/// 會產生「等某人動作」關卡的業務實體。
///
/// 變體對應 `notifications.related_entity_type`，**新增變體要同步四處**：
/// [`StageEntity::entity_type`]、`services/notification/reconcile.rs` 的
/// `KNOWN_ENTITY_TYPES` 與其 UNION 分支、
/// [`NotificationService::sync_open_stage_todos`]、`frontend/src/lib/notificationRoute.ts` 的 case。
/// 漏掉第二處的後果是卡死的待辦沒有安全網；漏掉第三處是既有案件補不上待辦；
/// 漏掉第四處是點了待辦沒有落點。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageEntity {
    /// 設備報廢申請：待核准。
    EquipmentDisposal(Uuid),
    /// 設備閒置 / 復用申請：待核准。
    EquipmentIdle(Uuid),
    /// 設備維修 / 保養紀錄：待驗收。
    MaintenanceRecord(Uuid),
    /// 動物欄位修正申請（耳號、出生日期、進場日期…）：待審核。
    AnimalFieldCorrection(Uuid),
    /// ERP 單據：倉管核准、終審、沖銷核准。
    Document(Uuid),
    /// 加班申請：行政關、負責人終審。
    Overtime(Uuid),
    /// 計畫書：行政、獸醫、委員審查與補件。
    Protocol(Uuid),
    /// 變更申請：分類、獸醫、委員、召集人與補件。
    Amendment(Uuid),
    /// 動物轉讓：獸醫評估、指定計畫、PI 同意、完成。
    AnimalTransfer(Uuid),
    /// 緊急給藥（觀察紀錄）：待獸醫追認。
    EmergencyMedication(Uuid),
    /// 安樂死單：PI 回覆、暫緩裁決、執行。
    EuthanasiaOrder(Uuid),
    /// 人員訓練紀錄：待主管核對。
    TrainingRecord(Uuid),
    /// 計畫主持人帳號開通信：待核准寄出。
    PiInvite(Uuid),
    /// 管制文件：待核准發行。
    ControlledDocument(Uuid),
    /// 變更管制申請：待核准。
    ChangeRequest(Uuid),
    /// 計畫更新提醒：待負責人（SD）補資料。**id 是計畫的 id**，同一計畫的多項合成一則待辦。
    ProtocolFollowup(Uuid),
}

impl StageEntity {
    /// 寫進 `notifications.related_entity_type` 的值。
    pub fn entity_type(self) -> &'static str {
        match self {
            Self::EquipmentDisposal(_) => "equipment_disposal",
            Self::EquipmentIdle(_) => "equipment_idle_request",
            Self::MaintenanceRecord(_) => "maintenance_record",
            Self::AnimalFieldCorrection(_) => "animal_field_correction",
            Self::Document(_) => "document",
            Self::Overtime(_) => "overtime_record",
            Self::Protocol(_) => "protocol",
            Self::Amendment(_) => "amendment",
            Self::AnimalTransfer(_) => "animal_transfer",
            Self::EmergencyMedication(_) => "emergency_medication",
            Self::EuthanasiaOrder(_) => "euthanasia_order",
            Self::TrainingRecord(_) => "training_record",
            Self::PiInvite(_) => "pi_account_invite",
            Self::ControlledDocument(_) => "controlled_document",
            Self::ChangeRequest(_) => "change_request",
            Self::ProtocolFollowup(_) => "protocol_followup",
        }
    }

    pub fn id(self) -> Uuid {
        match self {
            Self::EquipmentDisposal(id)
            | Self::EquipmentIdle(id)
            | Self::MaintenanceRecord(id)
            | Self::AnimalFieldCorrection(id)
            | Self::Document(id)
            | Self::Overtime(id)
            | Self::Protocol(id)
            | Self::Amendment(id)
            | Self::AnimalTransfer(id)
            | Self::EmergencyMedication(id)
            | Self::EuthanasiaOrder(id)
            | Self::TrainingRecord(id)
            | Self::PiInvite(id)
            | Self::ControlledDocument(id)
            | Self::ChangeRequest(id)
            | Self::ProtocolFollowup(id) => id,
        }
    }

    /// 對應的 `notification_routing` 事件碼，**只用來決定 email 管道**，不決定收件人。
    ///
    /// `None` ＝ 該關卡沒有對應的路由事件（例：動物轉讓），只發站內。
    fn channel_event(self) -> Option<&'static str> {
        match self {
            Self::EquipmentDisposal(_) => Some("equipment_disposal"),
            Self::EquipmentIdle(_) => Some("equipment_idle_request"),
            Self::MaintenanceRecord(_) => Some("equipment_maintenance_review"),
            Self::Document(_) => Some("document_submitted"),
            Self::Overtime(_) => Some("overtime_submitted"),
            // 計畫、變更申請、緊急給藥與安樂死的寄信仍由各自的通知負責，這裡不重複寄
            Self::AnimalFieldCorrection(_)
            | Self::Protocol(_)
            | Self::Amendment(_)
            | Self::AnimalTransfer(_)
            | Self::EmergencyMedication(_)
            | Self::EuthanasiaOrder(_)
            | Self::TrainingRecord(_)
            | Self::PiInvite(_)
            | Self::ControlledDocument(_)
            | Self::ChangeRequest(_)
            | Self::ProtocolFollowup(_) => None,
        }
    }
}

/// 本次同步**新建**的待辦中、依 routing 該收 email 的那批，供 commit 後寄出。
///
/// 由 [`NotificationService::sync_stage_todos_tx`] 回傳、
/// [`NotificationService::send_stage_emails`] 消費。email 不進 tx：rollback 收不回已寄出的信。
pub struct StageEmailBatch {
    event_type: &'static str,
    payload: NotificationPayload,
    recipients: Vec<Uuid>,
}

/// 一個關卡的待辦內容與收件人。
pub struct StageTodo {
    /// 這一關的合法處理人（**已扣除 SoD**）。空集合是合法結果，代表沒有人能處理。
    pub recipients: Vec<Uuid>,
    pub title: String,
    pub content: Option<String>,
    pub notification_type: NotificationType,
}

/// 一筆實體「現在卡在誰手上」。`None` ＝ 不在等任何人（草稿、終態、已刪）。
///
/// 讀取一律走 `pool` 而非呼叫端的 tx：這些是唯讀查詢，不需要與業務 tx 同一連線，
/// 而放進 tx 會讓候選名單查詢也被業務 tx 的列鎖拖住。
/// ⚠️ **例外**：實體本身的狀態必須讀得到呼叫端 tx 內的最新值，否則同步的是舊狀態——
/// 故呼叫端必須在**狀態已寫入該 tx 之後**才呼叫 [`NotificationService::sync_stage_todos_tx`]，
/// 且該函式改用 tx 讀實體狀態（見其實作）。
async fn resolve_stage(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    entity: StageEntity,
) -> Result<Option<StageTodo>, AppError> {
    match entity {
        StageEntity::EquipmentDisposal(id) => disposal_stage(pool, tx, id).await,
        StageEntity::EquipmentIdle(id) => idle_stage(pool, tx, id).await,
        StageEntity::MaintenanceRecord(id) => maintenance_stage(pool, tx, id).await,
        StageEntity::AnimalFieldCorrection(id) => field_correction_stage(pool, tx, id).await,
        StageEntity::Document(id) => stage_rules::document_stage(pool, tx, id).await,
        StageEntity::Overtime(id) => stage_rules::overtime_stage(pool, tx, id).await,
        StageEntity::Protocol(id) => stage_rules::protocol_stage(pool, tx, id).await,
        StageEntity::Amendment(id) => stage_rules::amendment_stage(pool, tx, id).await,
        StageEntity::AnimalTransfer(id) => stage_rules_animal::transfer_stage(pool, tx, id).await,
        StageEntity::EmergencyMedication(id) => {
            stage_rules_animal::emergency_stage(pool, tx, id).await
        }
        StageEntity::EuthanasiaOrder(id) => {
            stage_rules_animal::euthanasia_stage(pool, tx, id).await
        }
        StageEntity::TrainingRecord(id) => stage_rules_admin::training_stage(pool, tx, id).await,
        // 使用者決定（2026-12-29）開通信先不列待辦；保留這一類，已發出的待辦才會被解除
        StageEntity::PiInvite(_) => Ok(None),
        StageEntity::ControlledDocument(id) => {
            stage_rules_admin::controlled_document_stage(pool, tx, id).await
        }
        StageEntity::ChangeRequest(id) => {
            stage_rules_admin::change_request_stage(pool, tx, id).await
        }
        StageEntity::ProtocolFollowup(id) => stage_rules::followup_stage(tx, id).await,
    }
}

// ── 各關卡的判準 ─────────────────────────────────────────────────────────

/// 設備報廢待核准。判準：`equipment.disposal.approve`（`services/equipment/disposal.rs:325`）、
/// 狀態必須是 `pending`（`:334`）、申請人不得自核（`:340`）。
async fn disposal_stage(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, Uuid, Uuid)> = sqlx::query_as(
        "SELECT status::text, applied_by, equipment_id FROM equipment_disposals WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    applied_stage(pool, row, "equipment.disposal.approve", "報廢").await
}

/// 設備閒置 / 復用待核准。判準：`equipment.idle.approve`（`services/equipment/idle.rs:162`）、
/// 狀態必須是 `pending`（`:191`）、申請人不得自核（`:196`）。
async fn idle_stage(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, Uuid, Uuid)> = sqlx::query_as(
        "SELECT status::text, applied_by, equipment_id FROM equipment_idle_requests WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    applied_stage(pool, row, "equipment.idle.approve", "閒置/復用").await
}

/// 報廢與閒置的形狀完全相同（`status` / `applied_by` / `equipment_id`），只差權限碼與字樣，
/// 故查詢在各自的函式內（**SQL 必須是字面值**——CI 有守衛擋 `format!` 拼 SQL，
/// 見 `.github/workflows/ci.yml`），共用的只有查完之後的判斷。
async fn applied_stage(
    pool: &PgPool,
    row: Option<(String, Uuid, Uuid)>,
    permission: &'static str,
    label: &str,
) -> Result<Option<StageTodo>, AppError> {
    let Some((status, applied_by, equipment_id)) = row else {
        return Ok(None);
    };
    if status != "pending" {
        return Ok(None);
    }

    let recipients = candidates::list_users_with_permission(pool, permission)
        .await?
        .into_iter()
        .map(|(uid, _)| uid)
        .filter(|uid| *uid != applied_by)
        .collect();

    let name = equipment_name(pool, equipment_id).await?;
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 設備{label}申請待核准 - {name}"),
        content: Some(format!("設備「{name}」的{label}申請待您核准。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 維修 / 保養待驗收。判準：`equipment.maintenance.review` **或** `equipment.manage`
/// （`services/equipment/maintenance.rs` 的 `review_maintenance_record`）、
/// 狀態必須是 `pending_review`、登錄者不得自驗（同檔 `assert_not_self_approval`）。
async fn maintenance_stage(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT status::text, created_by, equipment_id, maintenance_type::text \
         FROM equipment_maintenance_records WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, created_by, equipment_id, maintenance_type)) = row else {
        return Ok(None);
    };
    if status != "pending_review" {
        return Ok(None);
    }

    // 兩個權限任一即可 → 取聯集後去重。
    let mut seen: HashSet<Uuid> = HashSet::new();
    let mut recipients = Vec::new();
    for permission in ["equipment.maintenance.review", "equipment.manage"] {
        for (uid, _) in candidates::list_users_with_permission(pool, permission).await? {
            if uid != created_by && seen.insert(uid) {
                recipients.push(uid);
            }
        }
    }

    let name = equipment_name(pool, equipment_id).await?;
    let type_text = if maintenance_type == "repair" {
        "維修"
    } else {
        "保養"
    };
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 設備{type_text}待驗收 - {name}"),
        content: Some(format!("「{name}」的{type_text}紀錄已標記完修，待您驗收。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 動物欄位修正待審核。判準：`animal.field_correction.review`
/// （`handlers/animal/field_correction.rs::review_animal_field_correction`）、
/// 狀態必須是 `pending`、申請人不得自核（`AnimalFieldCorrectionService::review`）。
///
/// 動物已軟刪除時視為不在等人：審核頁（`list_pending`）也不列這種申請。
async fn field_correction_stage(
    pool: &PgPool,
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, Uuid, String)> = sqlx::query_as(
        "SELECT r.field_name, r.requested_by, a.ear_tag \
         FROM animal_field_correction_requests r \
         JOIN animals a ON a.id = r.animal_id AND a.deleted_at IS NULL \
         WHERE r.id = $1 AND r.status = 'pending'",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((field_name, requested_by, ear_tag)) = row else {
        return Ok(None);
    };

    let recipients = candidates::list_users_with_permission(pool, "animal.field_correction.review")
        .await?
        .into_iter()
        .map(|(uid, _)| uid)
        .filter(|uid| *uid != requested_by)
        .collect();

    let field = correction_field_label(&field_name);
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 動物資料修正待審核 - 耳號 {ear_tag}"),
        content: Some(format!("耳號 {ear_tag} 的「{field}」修正申請待您審核。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// `CORRECTABLE_FIELDS` 各欄位的顯示名稱，用字同審核頁。
fn correction_field_label(field_name: &str) -> &str {
    match field_name {
        "ear_tag" => "耳號",
        "birth_date" => "出生日期",
        "entry_date" => "進場日期",
        "gender" => "性別",
        "breed" => "品種",
        "exit_status" => "離場狀態",
        other => other,
    }
}

async fn equipment_name(pool: &PgPool, equipment_id: Uuid) -> Result<String, AppError> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM equipment WHERE id = $1")
        .bind(equipment_id)
        .fetch_optional(pool)
        .await?;
    Ok(name.unwrap_or_else(|| "設備".to_string()))
}

// ── 同步 ────────────────────────────────────────────────────────────────

impl NotificationService {
    /// 把某筆實體的待處理清單**同步**到它目前關卡該有的樣子。
    ///
    /// 呼叫時機：任何可能改變「誰在等這筆」的狀態寫入之後、**同一個 tx 內、commit 之前**。
    /// 送出 / 核准 / 駁回 / 撤回 / 作廢 / 轉關 / 刪除都是同一句呼叫，不必分辨。
    ///
    /// 冪等：重複呼叫不會產生第二則待辦，也不會把已解除的重新點亮。
    ///
    /// 回傳「本次**新建**的待辦中、依 routing 該收 email 的收件人」，供呼叫端在
    /// **commit 之後**呼叫 [`Self::send_routed_emails`]。只對新建的寄——否則每次同步
    /// 都會對同一批人重寄一次。
    pub async fn sync_stage_todos_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        entity: StageEntity,
        actor_id: Option<Uuid>,
    ) -> Result<Option<StageEmailBatch>, AppError> {
        let entity_type = entity.entity_type();
        let entity_id = entity.id();

        // 同一筆實體的同步必須序列化：下面是「先查既有、再補缺」的 read-then-write，
        // 兩個併發 tx 會各自看到「沒有」而各插一筆待辦。業務端多半已對實體列
        // `SELECT ... FOR UPDATE`（因而天然序列化），但那是**呼叫端的性質、不是本
        // 函式的保證**——公開 API 不能靠呼叫端的巧合成立。
        //
        // 鎖是 xact-scoped，隨呼叫端的 tx 一起釋放；per-entity，不阻塞不相干的實體。
        // 為什麼不用 partial unique index（正統解法）見 `STAGE_TODO_SYNC_LOCK_PREFIX`。
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!(
                "{STAGE_TODO_SYNC_LOCK_PREFIX}:{entity_type}:{entity_id}"
            ))
            .execute(&mut **tx)
            .await?;

        let todo = resolve_stage(&self.db, tx, entity).await?;

        let desired: Vec<Uuid> = todo
            .as_ref()
            .map(|t| {
                t.recipients
                    .iter()
                    .copied()
                    // 觸發這次轉換的人不必收到自己造成的待辦。與 dispatcher 的
                    // 「不通知觸發者本人」同一條規則，但這裡是每次同步都要套用，
                    // 否則自己送出的單會在自己的清單裡。
                    .filter(|uid| Some(*uid) != actor_id)
                    .collect()
            })
            .unwrap_or_default();

        // ① 解除「還置頂、但已不在收件人名單」的——涵蓋轉關、終態、撤回、SoD 變動。
        //    標題不同代表已轉到下一關而收件人剛好相同，舊的一併解除、由②建立新的。
        //    只降 priority 不動 is_read/read_at（理由見 reconcile.rs：會踩到 GC 條件）。
        //
        // ⚠️ `recipient_role` 這個條件不可省：同一個 `document` id 上還掛著採購單
        //    未入庫提醒（`recipient_role` 為 NULL），少了它會在單據轉關時把倉管的
        //    未入庫待辦一起清掉——而那筆的完成條件是入庫，與核准關卡無關。
        sqlx::query(
            r#"
            UPDATE notifications
            SET priority = $4
            WHERE related_entity_type = $1
              AND related_entity_id = $2
              AND priority > $4
              AND recipient_role = $5
              AND (NOT (user_id = ANY($3)) OR title IS DISTINCT FROM $6)
            "#,
        )
        .bind(entity_type)
        .bind(entity_id)
        .bind(&desired)
        .bind(PRIORITY_NORMAL)
        .bind(RECIPIENT_ROLE_APPROVER)
        .bind(todo.as_ref().map(|t| t.title.as_str()))
        .execute(&mut **tx)
        .await?;

        let Some(todo) = todo else {
            return Ok(None);
        };
        if desired.is_empty() {
            return Ok(None);
        }

        // ② 補上缺的。已有未完成待辦者跳過——這就是冪等的來源。
        let existing: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT user_id FROM notifications
            WHERE related_entity_type = $1 AND related_entity_id = $2 AND priority > $3
              AND recipient_role = $4
            "#,
        )
        .bind(entity_type)
        .bind(entity_id)
        .bind(PRIORITY_NORMAL)
        .bind(RECIPIENT_ROLE_APPROVER)
        .fetch_all(&mut **tx)
        .await?;
        let existing: HashSet<Uuid> = existing.into_iter().collect();

        let mut created = Vec::new();
        for uid in desired {
            if existing.contains(&uid) {
                continue;
            }
            Self::create_notification_tx_with_priority(
                tx,
                CreateNotificationRequest {
                    user_id: uid,
                    notification_type: todo.notification_type.clone(),
                    title: todo.title.clone(),
                    content: todo.content.clone(),
                    related_entity_type: Some(entity_type.to_string()),
                    related_entity_id: Some(entity_id),
                },
                PRIORITY_PINNED,
                // 一律標成「本關的處理人」。**這不是裝飾**：`document` 這個
                // entity_type 同時掛著採購單未入庫提醒（`erp.rs::notify_po_pending_receipt`，
                // `recipient_role` 為 NULL）與本模組的三關核准待辦，對帳只看
                // (type, id) 分不出兩者——未入庫提醒綁的是**已核准**的 PO，
                // 若用「status 不是 submitted 就降級」的規則會把它們全部誤清。
                // 請假當初加這個欄位（R92-1）解的是同一類問題。
                Some(RECIPIENT_ROLE_APPROVER),
            )
            .await?;
            created.push(uid);
        }

        if created.is_empty() {
            return Ok(None);
        }

        // **routing 在這裡只決定管道、不決定收件人**——R112-1 裁定的分工：
        // 「誰該處理」抄授權碼（上面各 `*_stage`），「要不要寄信」留給 admin 在路由頁調。
        let Some(event_type) = entity.channel_event() else {
            return Ok(None);
        };
        let ctx = EventContext {
            actor_id,
            entity_id: Some(entity_id),
            ..Default::default()
        };
        // 查不到 / 查詢失敗 → 只發站內。email 是加值不是必要條件，不值得為它讓業務 tx 失敗。
        let email_users = match self.email_channel_users(event_type, &ctx).await {
            Ok(users) => users,
            Err(e) => {
                tracing::warn!(event_type, "查詢 email 管道設定失敗，本次只發站內: {e}");
                return Ok(None);
            }
        };
        let recipients: Vec<Uuid> = created
            .into_iter()
            .filter(|uid| email_users.contains(uid))
            .collect();
        if recipients.is_empty() {
            return Ok(None);
        }

        Ok(Some(StageEmailBatch {
            event_type,
            payload: NotificationPayload {
                notification_type: todo.notification_type,
                title: todo.title,
                content: todo.content,
                related_entity_type: Some(entity_type.to_string()),
                related_entity_id: Some(entity_id),
            },
            recipients,
        }))
    }

    /// 把所有「正在等人」與「還掛著待辦」的實體重新對齊一次，回傳處理的筆數。
    ///
    /// 各業務動作完成時已各自同步；這支補的是那些時點涵蓋不到的情況：接上待辦之前就
    /// 在等的案件、之後才取得權限的人、同步當下失敗，以及沒有呼叫同步的寫入路徑
    /// （例如盤點核准自動產生的調整單）。只補站內待辦，不寄信。
    /// 單筆失敗只記錄，不影響其他筆。設備三種由各自的流程同步，不在此列。
    pub async fn sync_open_stage_todos(&self) -> Result<usize, AppError> {
        let rows: Vec<(String, Uuid)> = sqlx::query_as(
            r#"
            SELECT 'animal_field_correction', id FROM animal_field_correction_requests
                WHERE status = 'pending'
            UNION
            SELECT 'document', id FROM documents WHERE status = 'submitted'
            UNION
            SELECT 'overtime_record', id FROM overtime_records
                WHERE status IN ('pending_admin_staff', 'pending_admin')
            UNION
            SELECT 'protocol', id FROM protocols
                WHERE status::text IN ('SUBMITTED', 'PRE_REVIEW', 'RESUBMITTED', 'VET_REVIEW',
                    'UNDER_REVIEW', 'REVISION_REQUIRED', 'PRE_REVIEW_REVISION_REQUIRED',
                    'VET_REVISION_REQUIRED')
                   OR (status::text IN ('APPROVED', 'APPROVED_WITH_CONDITIONS')
                       AND end_date < $2 AND study_director_user_id IS NOT NULL)
            UNION
            SELECT 'amendment', id FROM amendments
                WHERE NOT is_historical AND status::text IN ('SUBMITTED', 'RESUBMITTED',
                    'VET_REVIEW', 'CLASSIFIED', 'UNDER_REVIEW', 'PENDING_CHAIR',
                    'REVISION_REQUIRED')
            UNION
            SELECT 'animal_transfer', id FROM animal_transfers
                WHERE status IN ('pending', 'vet_evaluated', 'plan_assigned', 'pi_approved')
            UNION
            SELECT 'emergency_medication', id FROM animal_observations
                WHERE emergency_status = 'pending_review' AND deleted_at IS NULL
            UNION
            SELECT 'euthanasia_order', id FROM euthanasia_orders
                WHERE status IN ('pending_pi', 'appealed', 'chair_arbitration', 'approved')
            UNION
            SELECT 'training_record', id FROM training_records WHERE verified_at IS NULL
            UNION
            SELECT 'controlled_document', id FROM controlled_documents
                WHERE status = 'under_review'
            UNION
            SELECT 'change_request', id FROM change_requests
                WHERE status IN ('submitted', 'under_review')
            UNION
            SELECT 'protocol_followup', protocol_id FROM protocol_followups
                WHERE completed_at IS NULL
            UNION
            SELECT related_entity_type, related_entity_id FROM notifications
                WHERE priority > 0 AND recipient_role = $1 AND related_entity_id IS NOT NULL
                  AND related_entity_type IN ('animal_field_correction', 'document',
                      'overtime_record', 'protocol', 'amendment', 'animal_transfer',
                      'emergency_medication', 'euthanasia_order', 'training_record',
                      'pi_account_invite', 'controlled_document', 'change_request',
                      'protocol_followup')
            "#,
        )
        .bind(RECIPIENT_ROLE_APPROVER)
        .bind(crate::time::today_taiwan_naive())
        .fetch_all(&self.db)
        .await?;

        let mut synced = 0;
        for (entity_type, id) in rows {
            let entity = match entity_type.as_str() {
                "animal_field_correction" => StageEntity::AnimalFieldCorrection(id),
                "document" => StageEntity::Document(id),
                "overtime_record" => StageEntity::Overtime(id),
                "protocol" => StageEntity::Protocol(id),
                "amendment" => StageEntity::Amendment(id),
                "animal_transfer" => StageEntity::AnimalTransfer(id),
                "emergency_medication" => StageEntity::EmergencyMedication(id),
                "euthanasia_order" => StageEntity::EuthanasiaOrder(id),
                "training_record" => StageEntity::TrainingRecord(id),
                "pi_account_invite" => StageEntity::PiInvite(id),
                "controlled_document" => StageEntity::ControlledDocument(id),
                "change_request" => StageEntity::ChangeRequest(id),
                "protocol_followup" => StageEntity::ProtocolFollowup(id),
                _ => continue,
            };
            match self.sync_stage_todos(entity).await {
                Ok(_) => synced += 1,
                Err(e) => tracing::warn!(entity_type, %id, "關卡待辦對齊失敗: {e}"),
            }
        }
        Ok(synced)
    }

    /// 自成一個交易的 [`Self::sync_stage_todos_tx`]。
    async fn sync_stage_todos(
        &self,
        entity: StageEntity,
    ) -> Result<Option<StageEmailBatch>, AppError> {
        let mut tx = self.db.begin().await?;
        let emails = self.sync_stage_todos_tx(&mut tx, entity, None).await?;
        tx.commit().await?;
        Ok(emails)
    }

    /// [`Self::sync_stage_todos_tx`] 的 commit 後配套：把該批 email 寄出去。
    /// 傳 `None`（沒有人要收信）是常態，直接略過。
    pub async fn send_stage_emails(&self, batch: Option<StageEmailBatch>) {
        let Some(batch) = batch else { return };
        self.send_routed_emails(batch.event_type, &batch.payload, &batch.recipients)
            .await;
    }
}

/// 業務交易 commit 之後，把這筆案件的待辦對齊到最新狀態並寄出該寄的信。
///
/// 失敗只記錄、不回傳：業務動作已經完成，待辦晚一點由排程的
/// [`NotificationService::sync_open_stage_todos`] 補上即可。
pub async fn refresh_stage_todos(pool: &PgPool, entity: StageEntity) {
    let svc = NotificationService::new(pool.clone());
    match svc.sync_stage_todos(entity).await {
        Ok(emails) => svc.send_stage_emails(emails).await,
        Err(e) => tracing::warn!(?entity, "更新關卡待辦失敗: {e}"),
    }
}
