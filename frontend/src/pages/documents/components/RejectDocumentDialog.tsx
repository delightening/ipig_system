import { useTranslation } from 'react-i18next'
import { AlertTriangle, Loader2, ShieldX } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Textarea } from '@/components/ui/textarea'

interface RejectDocumentDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** 由頁面保存：取消後再開啟仍保留已輸入的原因，駁回成功才清空 */
  reason: string
  onReasonChange: (reason: string) => void
  isPending: boolean
  onConfirm: (reason: string) => void
}

/** 終審駁回：原因必填 */
export function RejectDocumentDialog({ open, onOpenChange, reason, onReasonChange, isPending, onConfirm }: RejectDocumentDialogProps) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="h-5 w-5 text-destructive" />
            {t('erpDocs.documents.detail.rejectDialog.title')}
          </DialogTitle>
          <DialogDescription>
            {t('erpDocs.documents.detail.rejectDialog.description')}
          </DialogDescription>
        </DialogHeader>
        <Textarea
          placeholder={t('erpDocs.documents.detail.rejectDialog.placeholder')}
          value={reason}
          onChange={(e) => onReasonChange(e.target.value)}
          rows={3}
        />
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="destructive"
            onClick={() => onConfirm(reason)}
            disabled={!reason.trim() || isPending}
          >
            {isPending ? (
              <Loader2 className="mr-2 h-4 w-4 animate-spin" />
            ) : (
              <ShieldX className="mr-2 h-4 w-4" />
            )}
            {t('erpDocs.documents.detail.rejectDialog.confirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
