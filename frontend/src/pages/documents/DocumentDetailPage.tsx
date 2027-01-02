import { useState } from 'react'
import { useParams, useNavigate } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ArrowLeft, Loader2 } from 'lucide-react'
import api, { Document } from '@/lib/api'
import { useAuthHasRole, useAuthHasPermission, useAuthIsAdmin, useAuthUser } from '@/stores/auth'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { LoadErrorNotice } from '@/components/ui/load-error'
import { isNotFoundError } from '@/lib/apiError'
import { PendingOwnerBadge, PendingOwnerInline } from '@/components/PendingOwnerBadge'
import { useGoBack } from '@/hooks/useGoBack'
import { useTableSort } from '@/hooks/useTableSort'
import { formatDate } from '@/lib/utils'
import { AdjApprovalProgress } from './components/AdjApprovalProgress'
import { DocumentDetailActions } from './components/DocumentDetailActions'
import { DocumentDetailInfo } from './components/DocumentDetailInfo'
import { DocumentDetailLines } from './components/DocumentDetailLines'
import { RejectDocumentDialog } from './components/RejectDocumentDialog'
import { ReversalNotice } from './components/ReversalNotice'
import { ReversalStateBadge } from './components/ReversalStateBadge'
import { RevokeDocumentDialog } from './components/RevokeDocumentDialog'
import { resolveDetailActions } from './detailActions'
import { docTypeLabel } from './docLabels'
import { detailReversalState } from './documentActionState'
import { useDocumentActions } from './hooks/useDocumentActions'
import { DOC_STATUS_NAMES } from './types'

function StatusBadge({ document }: { document: Document }) {
  const { status } = document
  switch (status) {
    case 'draft':
      return <Badge variant="secondary">{DOC_STATUS_NAMES[status]}</Badge>
    case 'submitted':
      return (
        <PendingOwnerBadge owner={document.pending_owner}>
          <Badge variant="warning">{DOC_STATUS_NAMES[status]}</Badge>
        </PendingOwnerBadge>
      )
    case 'approved':
      return <Badge variant="success">{DOC_STATUS_NAMES[status]}</Badge>
    case 'cancelled':
      return <Badge variant="destructive">{DOC_STATUS_NAMES[status]}</Badge>
    default:
      return <Badge variant="outline">{status}</Badge>
  }
}

export function DocumentDetailPage() {
  const { t } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const navigate = useNavigate()
  const goBack = useGoBack('/documents')
  const hasRole = useAuthHasRole()
  const hasPermission = useAuthHasPermission()
  const isAdmin = useAuthIsAdmin()
  const currentUser = useAuthUser()

  const [rejectDialogOpen, setRejectDialogOpen] = useState(false)
  const [rejectReason, setRejectReason] = useState('')
  const [revokeDialogOpen, setRevokeDialogOpen] = useState(false)

  const { data: document, isLoading, isLoadingError, error, refetch } = useQuery({
    queryKey: ['document', id],
    queryFn: async () => {
      const response = await api.get<Document>(`/documents/${id}`)
      return response.data
    },
    enabled: !!id,
  })

  const { sortedData: sortedLines, sort: lineSort, toggleSort: toggleLineSort } = useTableSort(document?.lines)

  const mutations = useDocumentActions({
    id,
    onRejected: () => {
      setRejectDialogOpen(false)
      setRejectReason('')
    },
    onRevoked: () => setRevokeDialogOpen(false),
  })

  if (isLoading) {
    return (
      <div className="flex items-center justify-center py-8">
        <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
      </div>
    )
  }

  if (isLoadingError && !isNotFoundError(error)) {
    return (
      <div className="space-y-4">
        <LoadErrorNotice onRetry={refetch} />
        <Button variant="outline" onClick={goBack}>{t('erpDocs.shared.back')}</Button>
      </div>
    )
  }

  if (!document) {
    return (
      <div className="text-center py-8">
        <p className="text-muted-foreground">{t('erpDocs.documents.detail.notFound')}</p>
        <Button variant="outline" className="mt-4" onClick={goBack}>
          {t('erpDocs.shared.back')}
        </Button>
      </div>
    )
  }

  const actions = resolveDetailActions(document, {
    userId: currentUser?.id,
    isAdmin,
    isWarehouseManager: hasRole('WAREHOUSE_MANAGER'),
    hasPermission,
  })

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-4">
          <Button variant="outline" size="icon" onClick={goBack} aria-label={t('erpDocs.shared.back')}>
            <ArrowLeft className="h-4 w-4" />
          </Button>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-3xl font-bold tracking-tight">{document.doc_no}</h1>
              <StatusBadge document={document} />
              <ReversalStateBadge state={detailReversalState(document)} />
            </div>
            <p className="text-muted-foreground">
              {t('erpDocs.documents.detail.createdOn', {
                type: docTypeLabel(t, document.doc_type) ?? document.doc_type,
                date: formatDate(document.created_at),
              })}
            </p>
            {/* 詳情頁不把「卡在誰」藏在 hover 後面：這裡是使用者來查進度的地方 */}
            <PendingOwnerInline
              owner={document.pending_owner}
              className="text-sm text-muted-foreground"
            />
          </div>
        </div>
        <DocumentDetailActions
          document={document}
          actions={actions}
          mutations={mutations}
          onReject={() => setRejectDialogOpen(true)}
          onRevoke={() => setRevokeDialogOpen(true)}
        />
      </div>

      {/* R84-5 沖銷關聯（雙向）：本單被沖銷 / 本單是沖銷單 */}
      <ReversalNotice document={document} navigate={navigate} />

      {/* 大金額 ADJ 審批進度（沖銷單走專屬流程，不顯示此卡） */}
      {document.requires_manager_approval && !document.reverses_doc_id && (
        <AdjApprovalProgress document={document} />
      )}

      <DocumentDetailInfo document={document} />

      <DocumentDetailLines lines={sortedLines ?? document.lines} sort={lineSort} onSort={toggleLineSort} />

      <RejectDocumentDialog
        open={rejectDialogOpen}
        onOpenChange={setRejectDialogOpen}
        reason={rejectReason}
        onReasonChange={setRejectReason}
        isPending={mutations.adminReject.isPending}
        onConfirm={(reason) => mutations.adminReject.mutate(reason)}
      />
      <RevokeDocumentDialog
        open={revokeDialogOpen}
        onOpenChange={setRevokeDialogOpen}
        docNo={document.doc_no}
        isPending={mutations.revoke.isPending}
        onConfirm={(reason) => mutations.revoke.mutate(reason)}
      />
    </div>
  )
}
