// 請假審核關卡判定：這一關誰能批、卡在誰手上

use std::collections::{HashMap, HashSet};

use sqlx::PgConnection;
use uuid::Uuid;

use crate::{constants::ROLE_DIRECTOR, middleware::CurrentUser, models::LeaveStatus, Result};

use super::HrService;

/// 判定審核資格要用的資料，一次查齊一批假單（固定 4 次查詢，不隨張數增加）。
///
/// 「誰能批」與「該通知誰」都由這裡回答，單張與整頁清單走同一份規則。兩者一旦各寫一份，
/// 會出現「被通知卻 403」或「跳過這關但還是通知了這關的人」，而且不會有任何錯誤訊息。
pub(super) struct LeaveStageFacts {
    /// 申請人的部門主管與「是否在職」
    managers: HashMap<Uuid, (Uuid, bool)>,
    /// 在職的負責人
    directors: Vec<Uuid>,
    /// 在職的管理員
    admins: Vec<Uuid>,
    /// (假單, 已核准過審核關的人)
    approved: HashSet<(Uuid, Uuid)>,
}

impl LeaveStageFacts {
    /// `leaves` 為 (假單, 申請人)。空清單不查詢。
    pub(super) async fn load(conn: &mut PgConnection, leaves: &[(Uuid, Uuid)]) -> Result<Self> {
        let mut facts = Self {
            managers: HashMap::new(),
            directors: Vec::new(),
            admins: Vec::new(),
            approved: HashSet::new(),
        };
        if leaves.is_empty() {
            return Ok(facts);
        }
        let (leave_ids, applicants): (Vec<Uuid>, Vec<Uuid>) = leaves.iter().copied().unzip();

        facts.managers = sqlx::query_as::<_, (Uuid, Uuid, bool)>(
            r#"SELECT u.id, m.id, m.is_active AND m.deleted_at IS NULL
                FROM users u
                JOIN departments d ON u.department_id = d.id
                JOIN users m ON m.id = d.manager_id
                WHERE u.id = ANY($1)"#,
        )
        .bind(&applicants)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|(applicant, manager, active)| (applicant, (manager, active)))
        .collect();

        facts.directors = sqlx::query_scalar(
            r#"SELECT DISTINCT u.id FROM users u
                JOIN user_roles ur ON ur.user_id = u.id
                JOIN roles r ON r.id = ur.role_id
                WHERE r.code = $1 AND u.is_active = true AND u.deleted_at IS NULL"#,
        )
        .bind(ROLE_DIRECTOR)
        .fetch_all(&mut *conn)
        .await?;

        // 不在這裡排除申請人：一批有多位申請人，改在 `approvers` 逐張排除。
        facts.admins = HrService::admin_roster(&mut *conn, Uuid::nil()).await?;

        // 代理確認（PENDING_PROXY）不算審核，故排除——否則「單位主管兼代理人」確認代理後
        // 會被職責分離擋住而無法審核 PENDING_L1，導致假單卡關。
        facts.approved = sqlx::query_as::<_, (Uuid, Uuid)>(
            r#"SELECT leave_request_id, approver_id FROM leave_approvals
                WHERE leave_request_id = ANY($1) AND action = 'APPROVE'
                  AND approval_level <> 'PENDING_PROXY'"#,
        )
        .bind(&leave_ids)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();

        Ok(facts)
    }

    /// 使用者是否為申請人所屬部門的主管。
    pub(super) fn is_dept_manager(&self, applicant: Uuid, user: Uuid) -> bool {
        self.managers.get(&applicant).is_some_and(|m| m.0 == user)
    }

    /// 單位主管關的合法審核人：在職、且不是申請人本人。
    pub(super) fn l1_manager(&self, applicant: Uuid) -> Option<Uuid> {
        let (manager, active) = *self.managers.get(&applicant)?;
        (active && manager != applicant).then_some(manager)
    }

    /// 終審關的合法審核人：在職負責人、非申請人、且未批過本單前關（職責分離）。
    fn eligible_directors(&self, leave: Uuid, applicant: Uuid) -> Vec<Uuid> {
        self.directors
            .iter()
            .copied()
            .filter(|d| *d != applicant && !self.approved.contains(&(leave, *d)))
            .collect()
    }

    /// 這一關該由誰處理。沒有合法審核人時退回在職管理員，但排除申請人本人——
    /// 任何人都不能審自己的假單，通知他只會換來 403。
    /// 非審核關（`DRAFT`、`PENDING_PROXY`、終態）回空。
    pub(super) fn approvers(&self, leave: Uuid, status: &str, applicant: Uuid) -> Vec<Uuid> {
        let designated: Vec<Uuid> = if status == LeaveStatus::PendingL1.as_str() {
            self.l1_manager(applicant).into_iter().collect()
        } else if status == LeaveStatus::PendingDirector.as_str() {
            self.eligible_directors(leave, applicant)
        } else {
            return Vec::new();
        };
        if !designated.is_empty() {
            return designated;
        }
        self.admins
            .iter()
            .copied()
            .filter(|a| *a != applicant)
            .collect()
    }

    /// 使用者能否審核（核准/駁回）此單當前關卡。
    /// 規則：不可批自己、批過前關者不得再批（職責分離）、該關指定審核人可批、
    /// admin 僅在「該關無其他合法審核人（卡關）」時可代批。
    pub(super) fn can_approve(
        &self,
        leave: Uuid,
        status: &str,
        applicant: Uuid,
        user: &CurrentUser,
    ) -> bool {
        // 不可審核自己的假單（任何關卡、任何角色皆不放寬）
        if applicant == user.id {
            return false;
        }
        let has_prior = self.approved.contains(&(leave, user.id));
        if status == LeaveStatus::PendingL1.as_str() {
            // 批過前關者不得再批本關（L1 不放寬）。
            !has_prior
                && (self.is_dept_manager(applicant, user.id)
                    || (user.is_admin() && self.l1_manager(applicant).is_none()))
        } else if status == LeaveStatus::PendingDirector.as_str() {
            let is_director = user.roles.iter().any(|r| r == ROLE_DIRECTOR);
            // 終審卡關代批刻意放寬職責分離：無其他合法負責人時，admin 即使批過前關仍可代批。
            // 否則在單一審批人組織下，admin 於前關用掉額度後終審關無人可簽，假單永久死鎖。
            (is_director && !has_prior)
                || (user.is_admin() && self.eligible_directors(leave, applicant).is_empty())
        } else {
            false
        }
    }
}
