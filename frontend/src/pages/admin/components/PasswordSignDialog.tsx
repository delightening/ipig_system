/**
 * 核准用的密碼簽章對話框。
 * 送出後由呼叫端決定何時關閉；失敗時保持開啟，錯誤由呼叫端以 toast 顯示後端原因
 * （密碼錯誤與職權分離是不同的錯，不可一律寫成「密碼錯誤」）。
 */
import { useEffect, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

interface PasswordSignDialogProps {
  open: boolean
  onClose: () => void
  title: string
  description: string
  isPending: boolean
  onSign: (password: string) => void
}

export function PasswordSignDialog({
  open, onClose, title, description, isPending, onSign,
}: PasswordSignDialogProps) {
  const { t } = useTranslation()
  const [password, setPassword] = useState('')

  useEffect(() => {
    if (!open) setPassword('')
  }, [open])

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault()
    if (password && !isPending) onSign(password)
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next) onClose() }}>
      <DialogContent size="sm">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <form onSubmit={handleSubmit} className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="sign-approval-password">{t('adminGlp.shared.signApproval.password')}</Label>
            <Input
              id="sign-approval-password"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder={t('adminGlp.shared.signApproval.passwordPlaceholder')}
              autoComplete="current-password"
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
            <Button type="submit" disabled={!password || isPending}>
              {isPending ? t('adminGlp.shared.signApproval.signing') : t('adminGlp.shared.signApproval.confirm')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
