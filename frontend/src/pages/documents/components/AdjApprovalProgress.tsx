import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'
import { AlertTriangle, CheckCircle, ShieldCheck, XCircle } from 'lucide-react'
import type { Document } from '@/lib/api'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { formatCurrency } from '@/lib/utils'

function managerApprovalLabel(t: TFunction, status: string): string | undefined {
  switch (status) {
    case 'pending':
      return t('erpDocs.documents.detail.managerApproval.pending')
    case 'wm_approved':
      return t('erpDocs.documents.detail.managerApproval.wmApproved')
    case 'approved':
      return t('erpDocs.documents.detail.managerApproval.approved')
    case 'rejected':
      return t('erpDocs.documents.detail.managerApproval.rejected')
    default:
      return undefined
  }
}

/** 大金額調整單的兩段審批進度 */
export function AdjApprovalProgress({ document }: { document: Document }) {
  const { t } = useTranslation()
  if (!document.requires_manager_approval) return null

  const status = document.manager_approval_status || 'pending'
  const isRejected = status === 'rejected'

  return (
    <Card className={isRejected ? 'border-destructive' : ''}>
      <CardHeader className="pb-3">
        <CardTitle className="text-sm flex items-center gap-2">
          {isRejected ? (
            <AlertTriangle className="h-4 w-4 text-destructive" />
          ) : (
            <ShieldCheck className="h-4 w-4 text-primary" />
          )}
          {t('erpDocs.documents.detail.adjProgress.title')}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="flex items-center gap-2">
          <Badge variant={
            status === 'pending' ? 'warning'
            : status === 'wm_approved' ? 'secondary'
            : status === 'approved' ? 'success'
            : 'destructive'
          }>
            {managerApprovalLabel(t, status) || status}
          </Badge>
          {document.scrap_total_amount && (
            <span className="text-xs text-muted-foreground">
              {t('erpDocs.documents.detail.adjProgress.amount', { amount: formatCurrency(document.scrap_total_amount) })}
            </span>
          )}
        </div>

        {/* 審批步驟 */}
        <div className="flex items-center gap-2 text-xs">
          <StepIndicator
            label={t('erpDocs.documents.detail.warehouseApprove')}
            done={status !== 'pending'}
            active={status === 'pending'}
          />
          <span className="text-muted-foreground">→</span>
          <StepIndicator
            label={t('erpDocs.documents.detail.adjProgress.stepAdmin')}
            done={status === 'approved'}
            active={status === 'wm_approved'}
            rejected={isRejected}
          />
        </div>

        {isRejected && document.manager_reject_reason && (
          <div className="rounded-md bg-destructive/10 p-3 text-sm">
            <span className="font-medium text-destructive">{t('erpDocs.documents.detail.adjProgress.rejectReason')}</span>
            <span>{document.manager_reject_reason}</span>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

function StepIndicator({ label, done, active, rejected }: {
  label: string
  done: boolean
  active: boolean
  rejected?: boolean
}) {
  return (
    <div className={`flex items-center gap-1 px-2 py-1 rounded-full border text-xs ${
      rejected ? 'border-destructive text-destructive bg-destructive/10'
      : done ? 'border-status-success-text text-status-success-text bg-status-success-bg'
      : active ? 'border-primary text-primary bg-primary/10'
      : 'border-muted text-muted-foreground'
    }`}>
      {rejected ? <XCircle className="h-3 w-3" /> :
       done ? <CheckCircle className="h-3 w-3" /> : null}
      {label}
    </div>
  )
}
