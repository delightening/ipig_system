//! 匯入計畫的第一步：先替計畫主持人與委託單位聯絡人建好帳號。
//!
//! 使用者 2026-12-31 裁定：匯入前先有人，計畫才掛得上去；不寄啟用信，帳號在核准
//! 啟用前不能登入（`users.activation_pending`，migration 047）。
//!
//! 資料來源是計畫內容本身（`basic.pi`、`basic.sponsor`），這裡不另存一份聯絡資料。

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::ProtocolService;
use crate::{
    middleware::ActorContext,
    models::{audit_diff::DataDiff, ImportApprovedProtocolRequest, ProtocolRole, User},
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, AuthService,
    },
    AppError, Result,
};

/// 正式資料庫的 varchar 以位元組計（見 migration 044），以下上限都是位元組。
pub(super) const MAX_NAME_BYTES: usize = 100;
pub(super) const MAX_PHONE_BYTES: usize = 20;
pub(super) const MAX_ORGANIZATION_BYTES: usize = 200;

/// 計畫內容裡的一位主持人或聯絡人。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPerson {
    pub role: ProtocolRole,
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
    pub phone_ext: Option<String>,
    pub organization: Option<String>,
}

/// 這位人員的信箱目前對應到什麼帳號。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonAccount {
    /// 還沒有帳號，會新建
    Missing,
    /// 已有外部帳號，直接沿用
    External(Uuid),
    /// 內部員工，或具主持人、委託人以外的角色：不可當成外部人員連結
    Staff,
    /// 帳號已停用
    Inactive,
}

fn text_at<'a>(node: Option<&'a serde_json::Value>, key: &str) -> &'a str {
    node.and_then(|n| n.get(key))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
}

/// 與前端 `splitMultiValue` 同一組分隔符號，另收全形的分號、逗號與頓號。
fn split_multi(value: &str) -> Vec<&str> {
    value
        .split(['/', ';', ',', '\n', '；', '，', '、'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn is_email(value: &str) -> bool {
    !value.contains(char::is_whitespace)
        && value
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'))
}

/// 放不進欄位就不帶：電話、單位只是方便查看，完整內容仍在計畫裡。
fn fitting(value: &str, max_bytes: usize) -> Option<String> {
    (!value.is_empty() && value.len() <= max_bytes).then(|| value.to_string())
}

/// 主持人；沒有姓名或可用的信箱時為 `None`（系統帳號一定要有信箱）。
pub(super) fn pi_from_content(content: Option<&serde_json::Value>) -> Option<ImportPerson> {
    let basic = content.and_then(|c| c.get("basic"));
    let pi = basic.and_then(|b| b.get("pi"));
    let (name, email) = (text_at(pi, "name"), text_at(pi, "email"));
    (!name.is_empty() && is_email(email)).then(|| ImportPerson {
        role: ProtocolRole::Pi,
        name: name.to_string(),
        email: email.to_string(),
        phone: fitting(text_at(pi, "phone"), MAX_PHONE_BYTES),
        phone_ext: fitting(text_at(pi, "phone_ext"), MAX_PHONE_BYTES),
        organization: fitting(
            text_at(basic.and_then(|b| b.get("sponsor")), "name"),
            MAX_ORGANIZATION_BYTES,
        ),
    })
}

/// 聯絡人；可有多位。姓名、電話與信箱筆數相同才逐一對應，否則不猜誰是誰。
fn contacts_from_content(content: Option<&serde_json::Value>) -> Vec<ImportPerson> {
    let basic = content.and_then(|c| c.get("basic"));
    let sponsor = basic.and_then(|b| b.get("sponsor"));
    let pi_email = text_at(basic.and_then(|b| b.get("pi")), "email");
    let emails = split_multi(text_at(sponsor, "contact_email"));
    let paired = |key: &str, i: usize| {
        let values = split_multi(text_at(sponsor, key));
        (values.len() == emails.len()).then(|| values[i].to_string())
    };

    let mut people: Vec<ImportPerson> = Vec::new();
    for (i, email) in emails.iter().enumerate() {
        let seen = email.eq_ignore_ascii_case(pi_email)
            || people.iter().any(|p| p.email.eq_ignore_ascii_case(email));
        if seen || !is_email(email) {
            continue;
        }
        people.push(ImportPerson {
            role: ProtocolRole::Client,
            name: paired("contact_person", i).unwrap_or_else(|| email.to_string()),
            email: email.to_string(),
            phone: paired("contact_phone", i).and_then(|v| fitting(&v, MAX_PHONE_BYTES)),
            phone_ext: paired("contact_phone_ext", i).and_then(|v| fitting(&v, MAX_PHONE_BYTES)),
            organization: fitting(text_at(sponsor, "name"), MAX_ORGANIZATION_BYTES),
        });
    }
    people
}

/// 這次匯入要先建好的人。已指定系統內主持人時，不從計畫內容另建主持人。
pub fn import_people(req: &ImportApprovedProtocolRequest) -> Vec<ImportPerson> {
    let content = req.working_content.as_ref();
    let pi = match req.pi_user_id {
        Some(_) => None,
        None => pi_from_content(content),
    };
    pi.into_iter()
        .chain(contacts_from_content(content))
        .collect()
}

pub(super) async fn find_person_account(
    conn: &mut sqlx::PgConnection,
    email: &str,
) -> Result<PersonAccount> {
    let row: Option<(Uuid, bool, bool)> = sqlx::query_as(
        r#"
        SELECT u.id, u.is_active,
               u.is_internal OR EXISTS(
                   SELECT 1 FROM user_roles ur
                   JOIN roles r ON ur.role_id = r.id
                   WHERE ur.user_id = u.id AND r.code NOT IN ('PI', 'CLIENT')
               ) AS is_staff
        FROM users u
        WHERE LOWER(u.email) = LOWER($1) AND u.deleted_at IS NULL
        "#,
    )
    .bind(email)
    .fetch_optional(conn)
    .await?;
    Ok(match row {
        None => PersonAccount::Missing,
        Some((_, _, true)) => PersonAccount::Staff,
        Some((_, false, _)) => PersonAccount::Inactive,
        Some((id, true, false)) => PersonAccount::External(id),
    })
}

/// 沿用或新建外部帳號，並確保有對應角色。回傳 (帳號, 是否新建)。
///
/// `password_hash` 是隨機密碼的雜湊，由呼叫端在交易外先算好（Argon2 很慢）。
pub(super) async fn ensure_external_account_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    person: &ImportPerson,
    password_hash: &str,
) -> Result<(Uuid, bool)> {
    let (user_id, created) = match find_person_account(&mut *tx, &person.email).await? {
        PersonAccount::External(id) => (id, false),
        PersonAccount::Staff => {
            return Err(AppError::BusinessRule(
                "此 Email 已對應內部或具管理權限的帳號，不可作為外部 PI 開通；\
                 請改選系統內的主持人、改用其他 Email，或聯絡系統管理員"
                    .into(),
            ))
        }
        PersonAccount::Inactive => {
            return Err(AppError::BusinessRule(format!(
                "{} 的帳號已停用，請先由系統管理員重新啟用或改用其他 Email",
                person.name
            )))
        }
        PersonAccount::Missing => (
            create_external_account_tx(tx, actor, person, password_hash).await?,
            true,
        ),
    };

    let role_code = match person.role {
        ProtocolRole::Pi => "PI",
        ProtocolRole::Client => "CLIENT",
    };
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT $1, id FROM roles WHERE code = $2 AND is_active ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(role_code)
    .execute(&mut **tx)
    .await?;
    Ok((user_id, created))
}

async fn create_external_account_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    person: &ImportPerson,
    password_hash: &str,
) -> Result<Uuid> {
    if person.name.len() > MAX_NAME_BYTES {
        return Err(AppError::Validation(format!(
            "姓名過長，無法建立帳號：{}",
            person.name
        )));
    }
    let user: User = sqlx::query_as(
        r#"INSERT INTO users (id, email, password_hash, display_name, phone, phone_ext, organization,
                is_internal, is_active, must_change_password, activation_pending, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, false, true, true, true, NOW(), NOW())
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(&person.email)
    .bind(password_hash)
    .bind(&person.name)
    .bind(&person.phone)
    .bind(&person.phone_ext)
    .bind(&person.organization)
    .fetch_one(&mut **tx)
    .await?;

    // 此路徑未走 UserService::create，不補稽核的話新帳號在 user 軸上會隱形
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "ADMIN",
            event_type: "USER_CREATE",
            entity: Some(AuditEntity::new("user", user.id, &person.name)),
            data_diff: Some(DataDiff::create_only(&user)),
            request_context: None,
        },
    )
    .await?;
    Ok(user.id)
}

/// 替每個人準備一組隨機密碼的雜湊；沒有人知道密碼，啟用時才由本人設定。
pub(super) fn random_password_hash() -> Result<String> {
    AuthService::hash_password(&Uuid::new_v4().to_string())
}

/// 尚未啟用的帳號掛上計畫時，留一封待核准的開通信（不寄出）。
pub(super) async fn queue_invite_if_inactive_tx(
    tx: &mut Transaction<'_, Postgres>,
    protocol_id: Uuid,
    user_id: Uuid,
    role: ProtocolRole,
    provisioned_by: Uuid,
) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO pi_account_invites
               (protocol_id, pi_user_id, email, status, provisioned_by, provisioned_at, role_in_protocol)
           SELECT $1, u.id, u.email, 'pending', $3, NOW(), $4
           FROM users u WHERE u.id = $2 AND u.activation_pending
           ON CONFLICT DO NOTHING"#,
    )
    .bind(protocol_id)
    .bind(user_id)
    .bind(provisioned_by)
    .bind(role)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl Default for ImportPerson {
    fn default() -> Self {
        Self {
            role: ProtocolRole::Pi,
            name: String::new(),
            email: String::new(),
            phone: None,
            phone_ext: None,
            organization: None,
        }
    }
}

impl ProtocolService {
    /// 唯讀：這次匯入的每個人目前對應到什麼帳號。供匯入工具預覽。
    pub async fn preview_import_people(
        pool: &PgPool,
        req: &ImportApprovedProtocolRequest,
    ) -> Result<Vec<(ImportPerson, PersonAccount)>> {
        let mut conn = pool.acquire().await?;
        let mut out = Vec::new();
        for person in import_people(req) {
            let account = find_person_account(&mut conn, &person.email).await?;
            out.push((person, account));
        }
        Ok(out)
    }

    /// 建好這次匯入的主持人與聯絡人（不寄信、不能登入）。回傳 (人員, 帳號, 是否新建)。
    ///
    /// 聯絡人的信箱若是內部員工或已停用的帳號就略過，員工本來就有自己的權限；
    /// 主持人遇到同樣情形則回錯，因為計畫不能掛在猜的人身上。
    pub async fn prepare_import_people(
        pool: &PgPool,
        actor: &ActorContext,
        req: &ImportApprovedProtocolRequest,
    ) -> Result<Vec<(ImportPerson, Uuid, bool)>> {
        let people = with_password_hashes(import_people(req))?;
        let mut tx = pool.begin().await?;
        let out = prepare_people_tx(&mut tx, actor, people).await?;
        tx.commit().await?;
        Ok(out)
    }
}

pub(super) fn with_password_hashes(
    people: Vec<ImportPerson>,
) -> Result<Vec<(ImportPerson, String)>> {
    people
        .into_iter()
        .map(|p| Ok((p, random_password_hash()?)))
        .collect()
}

pub(super) async fn prepare_people_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    people: Vec<(ImportPerson, String)>,
) -> Result<Vec<(ImportPerson, Uuid, bool)>> {
    let mut out = Vec::new();
    for (person, password_hash) in people {
        if person.role == ProtocolRole::Client {
            let account = find_person_account(&mut *tx, &person.email).await?;
            if matches!(account, PersonAccount::Staff | PersonAccount::Inactive) {
                continue;
            }
        }
        let (id, created) = ensure_external_account_tx(tx, actor, &person, &password_hash).await?;
        out.push((person, id, created));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn contact_same_as_pi_is_not_a_second_person() {
        let content = json!({"basic": {
            "pi": {"name": "甲", "email": "A@x.tw"},
            "sponsor": {"contact_person": "甲", "contact_email": "a@x.tw"}
        }});
        assert_eq!(
            pi_from_content(Some(&content)).map(|p| p.name),
            Some("甲".into())
        );
        assert!(contacts_from_content(Some(&content)).is_empty());
    }

    #[test]
    fn contacts_pair_only_when_counts_match() {
        let content = json!({"basic": {"sponsor": {
            "name": "某公司", "contact_person": "乙；丙", "contact_phone": "0911",
            "contact_email": "b@x.tw; c@x.tw; b@x.tw"
        }}});
        // 三個信箱、兩個姓名：不猜，以信箱當名稱；重複的只留一筆
        let names: Vec<_> = contacts_from_content(Some(&content))
            .into_iter()
            .map(|p| (p.name, p.phone))
            .collect();
        assert_eq!(
            names,
            vec![("b@x.tw".into(), None), ("c@x.tw".into(), None)]
        );

        let content = json!({"basic": {"sponsor": {
            "contact_person": "乙/丙", "contact_phone": "0911/0922", "contact_email": "b@x.tw/c@x.tw"
        }}});
        let names: Vec<_> = contacts_from_content(Some(&content))
            .into_iter()
            .map(|p| (p.name, p.phone))
            .collect();
        assert_eq!(
            names,
            vec![
                ("乙".into(), Some("0911".into())),
                ("丙".into(), Some("0922".into()))
            ]
        );
    }

    #[test]
    fn unusable_email_or_long_phone_is_left_out() {
        let content = json!({"basic": {"pi": {"name": "甲", "email": "無"}}});
        assert!(pi_from_content(Some(&content)).is_none());
        let content = json!({"basic": {"pi": {"name": "甲", "email": "a@x.tw", "phone": "02-1234-5678 分機 1234"}}});
        assert_eq!(pi_from_content(Some(&content)).and_then(|p| p.phone), None);
    }
}
