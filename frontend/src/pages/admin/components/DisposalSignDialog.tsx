/**
 * 報廢申請的簽章與審核 Dialog
 * - applicant：申請人為自己的申請簽章
 * - approve：核准人簽章後核准（後端要求核准前已有本人簽章）
 * - reject：填寫原因後駁回，不需簽章
 *
 * 呼叫端以 key 重新掛載，關閉後不保留密碼與簽名。
 */
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from '@/components/ui/dialog'
import { FormField } from '@/components/ui/form-field'
import { HandwrittenSignaturePad, type SignatureData } from '@/components/ui/handwritten-signature-pad'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import type { SignRecordRequest } from '@/lib/api/signature'

import type { DisposalWithDetails } from '../types'

export type DisposalSignMode = 'applicant' | 'approve' | 'reject'

interface DisposalSignDialogProps {
  record: DisposalWithDetails
  mode: DisposalSignMode
  isPending: boolean
  onClose: () => void
  onSign: (signature: SignRecordRequest) => void
  onReject: (reason: string) => void
}

export function DisposalSignDialog({
  record, mode, isPending, onClose, onSign, onReject,
}: DisposalSignDialogProps) {
  const { t } = useTranslation()
  const [reason, setReason] = useState('')
  const [signature, setSignature] = useState<SignatureData | null>(null)
  const [password, setPassword] = useState('')

  const isReject = mode === 'reject'
  const canSubmit = isReject ? reason.trim() !== '' : signature !== null && password !== ''

  const handleSubmit = () => {
    if (isReject) {
      onReject(reason.trim())
    } else if (signature) {
      onSign({ password, handwriting_svg: signature.svg, stroke_data: signature.strokeData })
    }
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t(`admin.disposalSignDialog.${mode}Title`)}</DialogTitle>
          <DialogDescription>{t(`admin.disposalSignDialog.${mode}Description`)}</DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <div className="p-3 bg-muted rounded-lg text-sm space-y-1">
            <p><span className="text-muted-foreground">{t('admin.disposalSignDialog.equipmentLabel')}</span>{record.equipment_name}</p>
            <p><span className="text-muted-foreground">{t('admin.disposalSignDialog.reasonLabel')}</span>{record.reason}</p>
          </div>

          {isReject ? (
            <FormField label={t('admin.disposalSignDialog.rejectionReason')} htmlFor="disposal-rejection-reason" required>
              <Textarea id="disposal-rejection-reason" rows={3} value={reason} onChange={(e) => setReason(e.target.value)} />
            </FormField>
          ) : (
            <>
              <div className="space-y-2">
                <Label>{t('admin.disposalSignDialog.signatureLabel')}</Label>
                <HandwrittenSignaturePad onSignatureChange={setSignature} height={140} />
              </div>
              <FormField label={t('admin.disposalSignDialog.passwordLabel')} htmlFor="disposal-sign-password" required>
                <Input
                  id="disposal-sign-password"
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={t('admin.disposalSignDialog.passwordPlaceholder')}
                  autoComplete="current-password"
                />
              </FormField>
            </>
          )}
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button variant={isReject ? 'destructive' : 'default'} onClick={handleSubmit} disabled={!canSubmit || isPending}>
            {isPending ? t('common.processed') : t(`admin.disposalSignDialog.${mode}Button`)}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
