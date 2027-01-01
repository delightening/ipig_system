//! 替已匯入的計畫補建聯絡人帳號（不寄信、啟用前不能登入）。
//!
//! 新匯入的計畫在匯入時就會先建好人（見 `import_people`）；這裡只處理在那之前匯入的計畫。
//! 名單由呼叫端逐筆指定，不從計畫內容推測：舊計畫的聯絡資料有漏填、寫錯信箱、
//! 或姓名與信箱不是同一人的情形，要先由人核對過。

use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    import_people::{
        ensure_external_account_tx, find_person_account, is_email, queue_invite_if_inactive_tx,
        random_password_hash, ImportPerson, PersonAccount, MAX_NAME_BYTES, MAX_ORGANIZATION_BYTES,
        MAX_PHONE_BYTES,
    },
    ProtocolService,
};
use crate::{
    middleware::{ActorContext, SYSTEM_USER_ID},
    models::{
        audit_diff::{AuditRedact, DataDiff},
        ProtocolRole,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// 名單上的一列：哪件計畫、哪位聯絡人。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactEntry {
    pub iacuc_no: String,
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
}

/// 這一列會怎麼處理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactOutcome {
    /// 新建帳號並掛上計畫
    Created,
    /// 沿用既有外部帳號並掛上計畫
    Linked,
    /// 本來就是這件計畫的成員，不動
    AlreadyMember,
}

/// 稽核要看得出掛上的是哪個帳號（信箱在 USER_CREATE 那筆）。
#[derive(Serialize)]
struct ContactLinkSnapshot {
    contact_user_id: Uuid,
    account_created: bool,
}
impl AuditRedact for ContactLinkSnapshot {}

impl ContactEntry {
    fn into_person(self) -> Result<ImportPerson> {
        let clean = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let person = ImportPerson {
            role: ProtocolRole::Client,
            name: self.name.trim().to_string(),
            email: self.email.trim().to_string(),
            phone: clean(self.phone),
            phone_ext: None,
            organization: clean(self.organization),
        };
        let too_long = |v: &Option<String>, max: usize| v.as_ref().is_some_and(|s| s.len() > max);
        let problem = if person.name.is_empty() || person.name.len() > MAX_NAME_BYTES {
            "姓名空白或過長"
        } else if !is_email(&person.email) {
            "信箱格式不正確"
        } else if too_long(&person.phone, MAX_PHONE_BYTES) {
            "電話過長"
        } else if too_long(&person.organization, MAX_ORGANIZATION_BYTES) {
            "單位名稱過長"
        } else {
            return Ok(person);
        };
        Err(AppError::Validation(format!(
            "{} {}：{problem}",
            self.iacuc_no, person.name
        )))
    }
}

async fn find_imported_protocol(
    conn: &mut sqlx::PgConnection,
    iacuc_no: &str,
) -> Result<(Uuid, String)> {
    sqlx::query_as(
        "SELECT id, title FROM protocols \
         WHERE iacuc_no = $1 AND imported_at IS NOT NULL AND status::text <> 'DELETED'",
    )
    .bind(iacuc_no.trim())
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("找不到匯入的計畫：{iacuc_no}")))
}

async fn is_member(conn: &mut sqlx::PgConnection, protocol_id: Uuid, email: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_protocols up JOIN users u ON u.id = up.user_id \
         WHERE up.protocol_id = $1 AND LOWER(u.email) = LOWER($2) AND u.deleted_at IS NULL)",
    )
    .bind(protocol_id)
    .bind(email)
    .fetch_one(conn)
    .await?)
}

async fn add_contact_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    protocol: &(Uuid, String),
    person: &ImportPerson,
    password_hash: &str,
) -> Result<ContactOutcome> {
    let (protocol_id, title) = protocol;
    if is_member(&mut *tx, *protocol_id, &person.email).await? {
        return Ok(ContactOutcome::AlreadyMember);
    }
    let (user_id, created) = ensure_external_account_tx(tx, actor, person, password_hash).await?;
    sqlx::query(
        "INSERT INTO user_protocols (user_id, protocol_id, role_in_protocol, granted_at, granted_by) \
         VALUES ($1, $2, $3, NOW(), $4)",
    )
    .bind(user_id)
    .bind(protocol_id)
    .bind(person.role)
    .bind(SYSTEM_USER_ID)
    .execute(&mut **tx)
    .await?;
    queue_invite_if_inactive_tx(tx, *protocol_id, user_id, person.role, SYSTEM_USER_ID).await?;
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "AUP",
            event_type: "PROTOCOL_CONTACT_LINKED",
            entity: Some(AuditEntity::new("protocol", *protocol_id, title)),
            data_diff: Some(DataDiff::create_only(&ContactLinkSnapshot {
                contact_user_id: user_id,
                account_created: created,
            })),
            request_context: None,
        },
    )
    .await?;
    Ok(if created {
        ContactOutcome::Created
    } else {
        ContactOutcome::Linked
    })
}

impl ProtocolService {
    /// 唯讀預覽，檢查與寫入時相同；同一人在名單上第二次出現時顯示為沿用。
    pub async fn preview_contact_accounts(
        pool: &PgPool,
        entries: Vec<ContactEntry>,
    ) -> Result<Vec<ContactOutcome>> {
        let mut conn = pool.acquire().await?;
        let (mut out, mut planned) = (Vec::new(), Vec::<String>::new());
        for entry in entries {
            let (id, _) = find_imported_protocol(&mut conn, &entry.iacuc_no).await?;
            let person = entry.into_person()?;
            let email = person.email.to_lowercase();
            let outcome = if is_member(&mut conn, id, &email).await? {
                ContactOutcome::AlreadyMember
            } else {
                match find_person_account(&mut conn, &email).await? {
                    PersonAccount::Missing if !planned.contains(&email) => ContactOutcome::Created,
                    PersonAccount::Missing | PersonAccount::External(_) => ContactOutcome::Linked,
                    PersonAccount::Staff | PersonAccount::Inactive => {
                        return Err(AppError::BusinessRule(format!(
                            "{} 的信箱是內部員工或已停用的帳號，不能當成聯絡人",
                            person.name
                        )))
                    }
                }
            };
            planned.push(email);
            out.push(outcome);
        }
        Ok(out)
    }

    /// 建立帳號並掛上計畫。整份名單同一個交易：任何一列有問題就全部不寫。
    pub async fn add_contact_accounts(
        pool: &PgPool,
        actor: &ActorContext,
        entries: Vec<ContactEntry>,
    ) -> Result<Vec<ContactOutcome>> {
        // Argon2 很慢，雜湊在交易外先算好
        let mut prepared = Vec::new();
        for entry in entries {
            let iacuc_no = entry.iacuc_no.clone();
            prepared.push((iacuc_no, entry.into_person()?, random_password_hash()?));
        }
        let mut tx = pool.begin().await?;
        let mut out = Vec::new();
        for (iacuc_no, person, password_hash) in &prepared {
            let protocol = find_imported_protocol(&mut tx, iacuc_no).await?;
            out.push(add_contact_tx(&mut tx, actor, &protocol, person, password_hash).await?);
        }
        tx.commit().await?;
        Ok(out)
    }
}
