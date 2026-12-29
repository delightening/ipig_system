import type { Document } from '@/lib/api'
import { resolveReverseRevokeButtons } from './documentActionState'

export interface DetailActionViewer {
  userId: string | undefined
  isAdmin: boolean
  isWarehouseManager: boolean
  hasPermission: (code: string) => boolean
}

/** 單據詳情頁：這個人在這個狀態下看得到哪些按鈕。後端才是真正的閘，這裡只決定顯示。 */
export function resolveDetailActions(
  document: Document,
  { userId, isAdmin, isWarehouseManager, hasPermission }: DetailActionViewer,
) {
  // R71-8：核准/作廢按鈕 gate 補 permission token（與後端 require_permission! 對齊）；
  // 倉庫核准 vs 終審的分層保留。
  const canApproveDoc = hasPermission('erp.document.approve')
  const canCancelDoc = hasPermission('erp.document.cancel')
  // R97-1c：終審與沖銷核准改看權限碼，不再看「是不是系統管理員」。
  //
  // 負責人（DIRECTOR）刻意不具備倉管的 `erp.document.approve`——他不建單、不送審，
  // 只監督與終審。因此這兩顆按鈕**不可**再 && canApproveDoc，否則負責人看不到。
  // 後端 handler 已同步改為只要求這兩個碼。
  const canFinalApprove = hasPermission('erp.document.final_approve')
  const canReverseApprove = hasPermission('erp.document.reverse_approve')
  // 補齊 R71-8 未涵蓋的三顆：複製（建新單）、採購入庫（建 GRN）、送審。
  // 前兩者後端都是 create_document / create_grn_from_po → erp.document.create；
  // 送審是 submit_document → erp.document.submit（原本完全沒閘）。
  const canCreateDoc = hasPermission('erp.document.create')
  const canSubmitDoc = hasPermission('erp.document.submit')

  const isSubmitted = document.status === 'submitted'
  const isAdjNeedsAdmin = document.requires_manager_approval === true
  const managerStatus = document.manager_approval_status

  // R97-1 SoD：ADJ / GRN 的建立者不得自行核准（後端 services/document/workflow.rs
  // 的 assert_document_sod 為真正的閘）。前端同步隱藏按鈕，避免新增一個
  // 「能點但必定 403」的落點——那正是 R89 已記錄的既有問題類型，不該再長出新的。
  // TR / STK / PO / SO 刻意不在範圍內，理由見後端常數註解。
  const isSodRestrictedType = document.doc_type === 'ADJ' || document.doc_type === 'GRN'
  const isOwnDocument = !!userId && userId === document.created_by
  const blockedBySelfApproval = isSodRestrictedType && isOwnDocument

  // R97-1 SoD 第二道：`admin_approve` 另外擋「第一階段的 WM 核准人再來做最終核准」
  // （approved_by === admin_id）。前端要一起擋，否則同時具 WM + admin 的人會看到
  // 一顆必定 403 的「管理員核准」鈕。
  const blockedByAlreadyApprovedByMe =
    !!userId && !!document.approved_by && userId === document.approved_by

  // 沖銷核准的 SoD **不分單據類型**（後端 approve_reversal 對所有 doc_type 都擋
  // 「沖銷單發起人自核」），故不能沿用只涵蓋 ADJ/GRN 的 blockedBySelfApproval。
  const blockedByReversalSelfApproval = isOwnDocument

  // 倉庫核准按鈕：submitted 且 (非大金額 ADJ 或大金額 ADJ pending)
  const showWmApprove = isSubmitted && canApproveDoc && isWarehouseManager && (
    !isAdjNeedsAdmin || managerStatus === 'pending'
  ) && !blockedBySelfApproval

  // R84-5：沖銷單同樣是 requires_manager_approval + wm_approved，必須從一般「最終核准」
  // 排除——那條路會重跑業務邏輯而非鏡射原單（後端 admin_approve 亦已擋下）。
  const isReversal = !!document.reverses_doc_id

  // 終審核准/駁回按鈕：submitted 且大金額 ADJ 已倉庫核准（不含沖銷單）
  //
  // 終審階段的共同前提（核准與駁回都要滿足）。
  // R97-1c：閘改為 `canFinalApprove`（權限碼），不再是 `canApproveDoc && isAdmin`——
  // 終審者是業務負責人，不具備倉管的 approve 權，用舊條件他會看不到按鈕。
  const adminStageReady = isSubmitted && canFinalApprove && isAdjNeedsAdmin
    && managerStatus === 'wm_approved' && !isReversal

  // 最終核准：受兩道 SoD 守衛（後端 admin_approve 為真正的閘）。
  const showAdminApprove = adminStageReady
    && !blockedBySelfApproval && !blockedByAlreadyApprovedByMe

  // 駁回：**刻意不受 SoD 守衛**，後端 admin_reject 亦然。
  //
  // 理由有二。其一，駁回只是把單退回草稿，不寫庫存也不過帳，屬「不作為」，
  // 而 SoD 防的是未經第二人同意的「作為」（CodeRabbit 於 PR #139 建議連 admin_reject
  // 一併加守衛，此處刻意不採）。
  //
  // 其二更關鍵——**駁回是這條流程唯一的逃生口**：終審者若同時被兩道守衛擋住
  // （例如他既是建單者、又做過第一階段核准），此時若連駁回也一起隱藏，
  // 這張單在介面上將既不能核准也不能駁回，永久卡死。
  // 兩顆按鈕因此必須分開判斷，不可共用同一個旗標。
  const showAdminReject = adminStageReady

  // 沖銷核准；後端 approve_reversal 擋發起人自核。
  // R97-1c：同樣改看權限碼，理由同上。
  const showReversalApprove = isSubmitted && canReverseApprove && isReversal
    && !blockedByReversalSelfApproval

  // 撤銷／沖銷分流（規則與四種情況見 resolveReverseRevokeButtons，全部讀後端欄位、不自行推導）：
  // - 可撤銷 → 撤銷；有有效入庫單 → 沖銷；
  // - 只有草稿／待核准的下游單據 → 撤銷顯示但停用並點名單號，沖銷不出現；
  // - 下游是已核准的非入庫單 → 撤銷顯示但停用並寫出後端給的原因；
  // - 已被沖銷的單兩顆都不顯示（改由標題列徽章與 ReversalNotice 說明）。
  const reverseRevoke = resolveReverseRevokeButtons(
    document,
    canApproveDoc && (isWarehouseManager || isAdmin),
  )

  // 作廢按鈕：submitted 且 (倉庫管理員或 admin)
  const showCancel = isSubmitted && canCancelDoc && (isWarehouseManager || isAdmin)

  // 採購入庫按鈕：PO 已核准且未完全入庫，倉庫管理員可用
  // 採購入庫建立 GRN 單 → 後端 create_grn_from_po 要求 erp.document.create。
  // 原本只看角色，倉管若沒有該權限會看到一顆必定 403 的按鈕。角色層保留
  // （這是誰該做入庫的業務分工），permission 層是後端真正的閘，兩層都要。
  const showCreateGrn =
    document.doc_type === 'PO' &&
    document.status === 'approved' &&
    (document.receipt_status === 'pending' || document.receipt_status === 'partial') &&
    canCreateDoc &&
    (isWarehouseManager || isAdmin)

  return {
    // 沖銷單只能由「發起沖銷」產生，新建單據表單沒有 REV 類型，複製過去只會開出壞表單
    showCopy: canCreateDoc && document.doc_type !== 'REV',
    showCreateGrn,
    showSubmit: document.status === 'draft' && canSubmitDoc,
    showWmApprove,
    isAdjNeedsAdmin,
    showAdminApprove,
    showAdminReject,
    ...reverseRevoke,
    showReversalApprove,
    showCancel,
  }
}

export type DetailActions = ReturnType<typeof resolveDetailActions>
