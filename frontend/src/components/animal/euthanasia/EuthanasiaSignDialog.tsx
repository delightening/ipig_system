import { useEffect, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Loader2, PenLine } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  HandwrittenSignaturePad,
  type SignatureData,
} from '@/components/ui/handwritten-signature-pad'
import type { EuthanasiaSignature } from '@/lib/api'

interface EuthanasiaSignDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: string
  confirmLabel: string
  /** 危險動作（執行、駁回暫緩）用紅色確認鈕 */
  destructive?: boolean
  isPending: boolean
  /** 額外欄位還沒填好時，確認鈕不能按 */
  confirmDisabled?: boolean
  /** 簽章欄位上方的額外內容（例如主席的裁決說明） */
  children?: ReactNode
  onConfirm: (signature: EuthanasiaSignature) => void
}

/**
 * 安樂死流程共用的簽章對話框：同意執行、主席裁決、執行三個節點都用它。
 *
 * 後端規則（`SignatureService`，SEC-BIZ-3）：密碼必填，手寫簽名是加簽。
 * 所以這裡密碼是必填欄位，手寫板可留空。
 */
export function EuthanasiaSignDialog({
  open,
  onOpenChange,
  title,
  description,
  confirmLabel,
  destructive = false,
  isPending,
  confirmDisabled = false,
  children,
  onConfirm,
}: EuthanasiaSignDialogProps) {
  const { t } = useTranslation()
  const [password, setPassword] = useState('')
  const [signature, setSignature] = useState<SignatureData | null>(null)

  // 每次開啟都從空白開始：密碼不該留在上一次操作的 state 裡
  useEffect(() => {
    if (open) {
      setPassword('')
      setSignature(null)
    }
  }, [open])

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (!password || confirmDisabled) return
    onConfirm({
      password,
      ...(signature?.svg
        ? { handwriting_svg: signature.svg, stroke_data: signature.strokeData }
        : {}),
    })
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent size="md">
        <form onSubmit={handleSubmit} className="space-y-4">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <PenLine className="h-5 w-5" />
              {title}
            </DialogTitle>
            <DialogDescription>{description}</DialogDescription>
          </DialogHeader>

          {children}

          <div className="space-y-2">
            <Label htmlFor="euthanasia-sign-password">
              {t('animalActions.euthanasia.sign.passwordLabel')}
            </Label>
            <Input
              id="euthanasia-sign-password"
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              disabled={isPending}
              required
            />
          </div>

          <div className="space-y-2">
            <Label>{t('animalActions.euthanasia.sign.handwritingLabel')}</Label>
            <HandwrittenSignaturePad
              onSignatureChange={setSignature}
              height={140}
              disabled={isPending}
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
            <Button
              type="submit"
              variant={destructive ? 'destructive' : 'default'}
              disabled={isPending || !password || confirmDisabled}
            >
              {isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
              {confirmLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
