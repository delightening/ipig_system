import { useTranslation } from 'react-i18next'
import { Loader2, Pencil, Send } from 'lucide-react'

import { Button } from '@/components/ui/button'
import type { AmendmentStatus } from '@/types/amendment'

interface AmendmentDraftActionsProps {
  status: AmendmentStatus
  canManage: boolean
  isSubmitting: boolean
  onEdit: () => void
  onSubmit: () => void
}

/** 申請人在草稿或需修訂時的操作：編輯內容、提交（需修訂時為重新提交）。 */
export function AmendmentDraftActions({ status, canManage, isSubmitting, onEdit, onSubmit }: AmendmentDraftActionsProps) {
  const { t } = useTranslation()
  if (!canManage || (status !== 'DRAFT' && status !== 'REVISION_REQUIRED')) return null

  return (
    <>
      <Button variant="outline" size="sm" onClick={onEdit} disabled={isSubmitting}>
        <Pencil className="mr-1 h-4 w-4" />
        {t('common.edit')}
      </Button>
      <Button variant="outline" size="sm" onClick={onSubmit} disabled={isSubmitting}>
        {isSubmitting ? <Loader2 className="mr-1 h-4 w-4 animate-spin" /> : <Send className="mr-1 h-4 w-4" />}
        {t(status === 'DRAFT' ? 'protocols.amendments.submit' : 'protocols.amendments.resubmit')}
      </Button>
    </>
  )
}
