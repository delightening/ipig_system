import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Loader2, PenLine } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { HandwrittenSignaturePad, type SignatureData } from '@/components/ui/handwritten-signature-pad'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { SignRecordRequest } from '@/lib/api'

interface PasswordSignatureFormProps {
  /** 收到的 payload 一定同時帶手寫簽名與登入密碼，可直接送往 `/signatures/*` */
  onSign: (payload: SignRecordRequest) => void
  onCancel?: () => void
  isPending: boolean
}

/**
 * 手寫簽名 + 登入密碼。
 *
 * 後端規定手寫簽章仍須附密碼驗證身分（21 CFR Part 11），只送手寫會被退回，
 * 所以兩者在這裡綁在一起，缺一就不能送出。
 *
 * 刻意不用 `<form>`：本元件會放進其他表單裡，巢狀 form 會連外層一起送出。
 */
export function PasswordSignatureForm({ onSign, onCancel, isPending }: PasswordSignatureFormProps) {
  const { t } = useTranslation()
  const passwordId = useId()
  const [signature, setSignature] = useState<SignatureData | null>(null)
  const [password, setPassword] = useState('')

  const canSign = !!signature && password.length > 0 && !isPending

  const handleSign = () => {
    if (!signature || !canSign) return
    onSign({
      handwriting_svg: signature.svg,
      stroke_data: signature.strokeData,
      password,
    })
  }

  return (
    <div className="space-y-3">
      <HandwrittenSignaturePad onSignatureChange={setSignature} height={140} />
      <div className="space-y-2">
        <Label htmlFor={passwordId}>{t('signature.password')}</Label>
        <Input
          id={passwordId}
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== 'Enter') return
            e.preventDefault()
            handleSign()
          }}
          placeholder={t('signature.passwordPlaceholder')}
          autoComplete="current-password"
        />
      </div>
      <div className="flex justify-end gap-2">
        {onCancel && (
          <Button type="button" size="sm" variant="outline" onClick={onCancel} disabled={isPending}>
            {t('common.cancel')}
          </Button>
        )}
        <Button type="button" size="sm" onClick={handleSign} disabled={!canSign}>
          {isPending ? (
            <Loader2 className="mr-1 h-4 w-4 animate-spin" />
          ) : (
            <PenLine className="mr-1 h-4 w-4" />
          )}
          {t('signature.confirmSign')}
        </Button>
      </div>
    </div>
  )
}
