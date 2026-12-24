import { useTranslation } from 'react-i18next'

import { AmendmentChangeDetail } from '@/components/amendment/AmendmentChangeDetail'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { Amendment, AmendmentChangeContent } from '@/types/amendment'

interface ApplyAmendmentPanelProps {
  amendment: Amendment
  remark: string
  onRemarkChange: (value: string) => void
}

/** 套用變更時放在計畫書表單上方：核准了什麼、要改哪裡。 */
export function ApplyAmendmentPanel({ amendment, remark, onRemarkChange }: ApplyAmendmentPanelProps) {
  const { t } = useTranslation()

  return (
    <Card className="border-status-warning-border">
      <CardHeader>
        <CardTitle className="text-lg">
          {t('amendments.apply.title', { no: amendment.amendment_no })}
        </CardTitle>
        <CardDescription>{t('amendments.apply.description')}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <div>
          <p className="font-medium">{amendment.title}</p>
          {amendment.description && (
            <p className="text-sm text-muted-foreground whitespace-pre-wrap break-words">
              {amendment.description}
            </p>
          )}
        </div>
        <AmendmentChangeDetail
          content={amendment.changes_content as AmendmentChangeContent | undefined}
        />
        <div className="space-y-2">
          <Label htmlFor="apply-amendment-remark">{t('amendments.apply.remark')}</Label>
          <Textarea
            id="apply-amendment-remark"
            value={remark}
            onChange={(e) => onRemarkChange(e.target.value)}
            placeholder={t('amendments.apply.remarkHint')}
            maxLength={1000}
            rows={2}
          />
        </div>
      </CardContent>
    </Card>
  )
}
