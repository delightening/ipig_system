import type { ProtocolStatus } from '@/types/aup'

export type StatusColorVariant = 'default' | 'secondary' | 'success' | 'warning' | 'destructive' | 'outline'

export const statusColors: Record<ProtocolStatus, StatusColorVariant> = {
  DRAFT: 'secondary',
  SUBMITTED: 'default',
  PRE_REVIEW: 'default',
  PRE_REVIEW_REVISION_REQUIRED: 'destructive',
  VET_REVIEW: 'warning',
  VET_REVISION_REQUIRED: 'destructive',
  UNDER_REVIEW: 'warning',
  REVISION_REQUIRED: 'destructive',
  RESUBMITTED: 'default',
  APPROVED: 'success',
  APPROVED_WITH_CONDITIONS: 'success',
  DEFERRED: 'secondary',
  REJECTED: 'destructive',
  SUSPENDED: 'destructive',
  CLOSED: 'outline',
  DELETED: 'outline',
}

// 必須是後端 `ProtocolStatus::can_change_status_to` 的子集，
// 由 backend/tests/protocol_transition_frontend_sync.rs 守門。
// 送審與重送不在此表：只能由「送審」按鈕（POST /protocols/:id/submit）進行。
export const allowedTransitions: Record<ProtocolStatus, ProtocolStatus[]> = {
  DRAFT: [],
  SUBMITTED: ['PRE_REVIEW'],
  PRE_REVIEW: ['VET_REVIEW', 'PRE_REVIEW_REVISION_REQUIRED'],
  PRE_REVIEW_REVISION_REQUIRED: ['PRE_REVIEW'],
  VET_REVIEW: ['UNDER_REVIEW', 'VET_REVISION_REQUIRED'],
  VET_REVISION_REQUIRED: ['VET_REVIEW'],
  UNDER_REVIEW: ['REVISION_REQUIRED', 'APPROVED', 'APPROVED_WITH_CONDITIONS', 'REJECTED', 'DEFERRED'],
  REVISION_REQUIRED: [],
  // 實際只能回到要求補件的那一關，由後端回傳的 `resubmitted_return_stage` 收斂
  RESUBMITTED: ['PRE_REVIEW', 'VET_REVIEW', 'UNDER_REVIEW'],
  APPROVED: ['SUSPENDED', 'CLOSED'],
  APPROVED_WITH_CONDITIONS: ['APPROVED', 'SUSPENDED', 'CLOSED'],
  DEFERRED: ['UNDER_REVIEW', 'CLOSED'],
  REJECTED: [],
  SUSPENDED: ['APPROVED', 'APPROVED_WITH_CONDITIONS', 'CLOSED'],
  CLOSED: [],
  DELETED: [],
}

export const REVIEWABLE_STATUSES: ProtocolStatus[] = [
  'SUBMITTED', 'PRE_REVIEW', 'VET_REVIEW', 'UNDER_REVIEW', 'APPROVED', 'APPROVED_WITH_CONDITIONS',
]

/** 每份計畫送正式審查時須指派的審查委員人數（SOP 規定三位，後端同步檢查） */
export const REQUIRED_REVIEWERS = 3
