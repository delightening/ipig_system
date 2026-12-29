import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router-dom'
import { CheckCircle, Copy, Loader2, PackagePlus, Send, ShieldCheck, ShieldX, Undo2, XCircle, type LucideIcon } from 'lucide-react'
import type { Document } from '@/lib/api'
import { Button, type ButtonProps } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import type { DetailActions } from '../detailActions'
import { docTypeLabel } from '../docLabels'
import { storeDocumentCopy } from '../documentCopy'
import type { DocumentActionMutations } from '../hooks/useDocumentActions'
import { DOC_STATUS_NAMES } from '../types'

/** 執行中會停用並轉圈的按鈕 */
function ActionButton({
  icon: Icon,
  pending,
  onClick,
  variant,
  children,
}: Pick<ButtonProps, 'variant'> & { icon: LucideIcon; pending: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <Button variant={variant} onClick={onClick} disabled={pending}>
      {pending ? <Loader2 className="mr-2 h-4 w-4 animate-spin" /> : <Icon className="mr-2 h-4 w-4" />}
      {children}
    </Button>
  )
}

interface DocumentDetailActionsProps {
  document: Document
  actions: DetailActions
  mutations: DocumentActionMutations
  onReject: () => void
  onRevoke: () => void
}

/** 單據詳情頁右上角的按鈕，以及送出前的二次確認 */
export function DocumentDetailActions({ document, actions, mutations, onReject, onRevoke }: DocumentDetailActionsProps) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { dialogState, confirm } = useConfirmDialog()

  const handleCopy = () => {
    storeDocumentCopy(document)
    navigate(`/documents/new?type=${document.doc_type}&copy=true`)
  }

  // R71-10：最終核准（admin）為單據生效的關鍵動作，送出前加二次確認。
  const handleAdminApprove = async () => {
    const ok = await confirm({
      title: t('erpDocs.documents.detail.confirm.adminApproveTitle'),
      description: t('erpDocs.documents.detail.confirm.adminApproveDescription'),
      confirmLabel: t('erpDocs.documents.detail.confirm.adminApproveLabel'),
    })
    if (ok) mutations.adminApprove.mutate()
  }

  // R84-5：沖銷會反向動庫存與會計帳，且一張單只能沖銷一次，送出前二次確認。
  const handleReverse = async () => {
    const ok = await confirm({
      title: t('erpDocs.documents.detail.confirm.reverseTitle'),
      description: t('erpDocs.documents.detail.confirm.reverseDescription', { docNo: document.doc_no }),
      confirmLabel: t('erpDocs.documents.detail.confirm.reverseLabel'),
    })
    if (ok) mutations.reverse.mutate()
  }

  const handleReverseApprove = async () => {
    const ok = await confirm({
      title: t('erpDocs.documents.detail.confirm.reverseApproveTitle'),
      description: t('erpDocs.documents.detail.confirm.reverseApproveDescription'),
      confirmLabel: t('erpDocs.documents.detail.confirm.reverseApproveLabel'),
    })
    if (ok) mutations.reverseApprove.mutate()
  }

  // 2026-07-16：GRN（採購入庫）改軟擋——缺儲位仍可核准，但核准後這些量會變成「未分配」，
  // 需事後至倉庫頁分配上架。核准前若有未指定儲位的行，跳確認彈窗提醒。
  const handleApprove = async () => {
    const unshelvedCount =
      document.doc_type === 'GRN'
        ? (document.lines ?? []).filter((l) => !l.storage_location_id).length
        : 0
    if (unshelvedCount > 0) {
      const ok = await confirm({
        title: t('erpDocs.documents.detail.confirm.unshelvedTitle'),
        description: t('erpDocs.documents.detail.confirm.unshelvedDescription', { count: unshelvedCount }),
        confirmLabel: t('erpDocs.documents.detail.confirm.unshelvedLabel'),
      })
      if (!ok) return
    }
    mutations.approve.mutate()
  }

  const revokeBlockedHint = actions.revokeBlockedBy
    ? t('erpDocs.documents.detail.revokeBlocked', {
        type: docTypeLabel(t, actions.revokeBlockedBy.doc_type) ?? actions.revokeBlockedBy.doc_type,
        docNo: actions.revokeBlockedBy.doc_no,
        status: DOC_STATUS_NAMES[actions.revokeBlockedBy.status] ?? actions.revokeBlockedBy.status,
      })
    : actions.revokeBlockedReason

  return (
    <div className="flex gap-2">
      {actions.showCopy && (
        <Button variant="outline" onClick={handleCopy}>
          <Copy className="mr-2 h-4 w-4" />
          {t('erpDocs.documents.detail.copyDocument')}
        </Button>
      )}
      {actions.showCreateGrn && (
        <ActionButton icon={PackagePlus} pending={mutations.createGrn.isPending} onClick={() => mutations.createGrn.mutate()}>
          {t('erpDocs.documents.docType.GRN')}
        </ActionButton>
      )}
      {actions.showSubmit && (
        <ActionButton icon={Send} pending={mutations.submit.isPending} onClick={() => mutations.submit.mutate()}>
          {t('erpDocs.documents.detail.submit')}
        </ActionButton>
      )}
      {actions.showWmApprove && (
        <ActionButton icon={CheckCircle} pending={mutations.approve.isPending} onClick={handleApprove}>
          {actions.isAdjNeedsAdmin ? t('erpDocs.documents.detail.warehouseApprove') : t('erpDocs.documents.detail.approve')}
        </ActionButton>
      )}
      {actions.showAdminApprove && (
        <ActionButton icon={ShieldCheck} pending={mutations.adminApprove.isPending} onClick={handleAdminApprove}>
          {t('erpDocs.documents.detail.finalApprove')}
        </ActionButton>
      )}
      {actions.showAdminReject && (
        <Button variant="destructive" onClick={onReject}>
          <ShieldX className="mr-2 h-4 w-4" />
          {t('erpDocs.documents.detail.reject')}
        </Button>
      )}
      {actions.showRevoke && (
        <Button variant="outline" onClick={onRevoke} disabled={mutations.revoke.isPending}>
          <Undo2 className="mr-2 h-4 w-4" />
          {t('erpDocs.documents.detail.revokeDocument')}
        </Button>
      )}
      {revokeBlockedHint && (
        // 停用的「撤銷」旁直接寫出擋下的單號與原因（不靠 hover：停用的按鈕收不到指標事件，
        // 觸控裝置也沒有 hover）。這裡只讀後端的欄位，不自己查下游單據。
        <div className="flex items-center gap-2">
          <Button variant="outline" disabled aria-describedby="revoke-blocked-hint">
            <Undo2 className="mr-2 h-4 w-4" />
            {t('erpDocs.documents.detail.revokeDocument')}
          </Button>
          <span id="revoke-blocked-hint" className="text-sm text-muted-foreground">
            {revokeBlockedHint}
          </span>
        </div>
      )}
      {actions.showReverse && (
        <ActionButton variant="outline" icon={Undo2} pending={mutations.reverse.isPending} onClick={handleReverse}>
          {t('erpDocs.documents.detail.initiateReversal')}
        </ActionButton>
      )}
      {actions.showReversalApprove && (
        <ActionButton icon={ShieldCheck} pending={mutations.reverseApprove.isPending} onClick={handleReverseApprove}>
          {t('erpDocs.documents.detail.approveReversal')}
        </ActionButton>
      )}
      {actions.showCancel && (
        <ActionButton variant="destructive" icon={XCircle} pending={mutations.cancel.isPending} onClick={() => mutations.cancel.mutate()}>
          {t('erpDocs.documents.detail.voidDocument')}
        </ActionButton>
      )}
      <ConfirmDialog state={dialogState} />
    </div>
  )
}
