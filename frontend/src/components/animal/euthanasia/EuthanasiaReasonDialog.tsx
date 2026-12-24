import { useEffect, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Loader2 } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'

/** 後端 `reason` 欄位上限（1–2000 字） */
const REASON_MAX_LENGTH = 2000

interface EuthanasiaReasonDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: string
  reasonLabel: string
  reasonHint: string
  confirmLabel: string
  isPending: boolean
  /** 理由欄位上方的說明（例如暫緩申請的注意事項） */
  children?: ReactNode
  onConfirm: (reason: string) => void
}

/** 只需要填理由、不需要簽章的節點共用：PI 申請暫緩、獸醫撤回。 */
export function EuthanasiaReasonDialog({
  open,
  onOpenChange,
  title,
  description,
  reasonLabel,
  reasonHint,
  confirmLabel,
  isPending,
  children,
  onConfirm,
}: EuthanasiaReasonDialogProps) {
  const { t } = useTranslation()
  const [reason, setReason] = useState('')

  useEffect(() => {
    if (open) setReason('')
  }, [open])

  const trimmed = reason.trim()

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (!trimmed) return
    onConfirm(trimmed)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent size="md">
        <form onSubmit={handleSubmit} className="space-y-4">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>{description}</DialogDescription>
          </DialogHeader>

          {children}

          <div className="space-y-2">
            <Label htmlFor="euthanasia-reason">{reasonLabel}</Label>
            <Textarea
              id="euthanasia-reason"
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              placeholder={reasonHint}
              maxLength={REASON_MAX_LENGTH}
              rows={5}
              disabled={isPending}
              required
            />
          </div>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => onOpenChange(false)}
              disabled={isPending}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={isPending || !trimmed}>
              {isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
              {confirmLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
