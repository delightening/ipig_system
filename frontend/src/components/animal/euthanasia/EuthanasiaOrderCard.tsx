import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { AlertOctagon, Clock } from 'lucide-react'

import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import type { EuthanasiaOrderDetail } from '@/lib/api'

import { formatCountdown } from './countdown'
import { EuthanasiaOrderActionBar, type EuthanasiaDialogKind } from './EuthanasiaOrderActionBar'
import { EuthanasiaOrderDialogs } from './EuthanasiaOrderDialogs'
import { useEuthanasiaActions } from './useEuthanasiaActions'

/** 目前階段的期限：等 PI 回應看單據期限，等裁決看主席期限，其餘階段沒有期限。 */
function activeDeadline(order: EuthanasiaOrderDetail): string | null {
  if (order.status === 'pending_pi') return order.deadline_at
  if (order.status === 'chair_arbitration') return order.appeal?.chair_deadline_at ?? null
  return null
}

/**
 * 一張安樂死單：目前階段、開單與暫緩的理由、輪到目前使用者時的動作按鈕。
 *
 * 能做什麼由後端的 `order.actions` 決定（PI 代理人、仲裁權、執行權的判準都在後端），
 * 這裡不自己推權限。
 */
export function EuthanasiaOrderCard({ order }: { order: EuthanasiaOrderDetail }) {
  const { t } = useTranslation()
  const [dialog, setDialog] = useState<EuthanasiaDialogKind | null>(null)
  const actions = useEuthanasiaActions(order, () => setDialog(null))
  const deadline = activeDeadline(order)
  // 找不到主席時暫緩申請沒有裁決者，單據不會自動前進，要讓看的人知道原因
  const awaitingArbitrator = order.status === 'appealed' && !order.appeal?.chair_user_id

  return (
    <Card className="border-status-error-border">
      <CardHeader className="pb-3">
        <CardTitle className="flex flex-wrap items-center gap-2 text-base">
          <AlertOctagon className="h-5 w-5 text-status-error-solid" />
          {t('animalActions.euthanasia.card.title')}
          <Badge variant="outline">{t(`animalActions.euthanasia.status.${order.status}`)}</Badge>
          {order.animal_ear_tag && <Badge variant="secondary">#{order.animal_ear_tag}</Badge>}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3 text-sm">
        <div className="grid gap-2 sm:grid-cols-2">
          <p>{t('animalActions.euthanasia.pending.orderingVet', { name: order.vet_name ?? '-' })}</p>
          <p>
            {t('animalActions.euthanasia.chair.piLabel')}
            <span className="ml-1">{order.pi_name ?? '-'}</span>
          </p>
        </div>

        <div className="rounded bg-status-error-bg p-3">
          <p className="mb-1 font-medium text-muted-foreground">
            {t('animalActions.euthanasia.chair.vetReasonLabel')}
          </p>
          <p className="whitespace-pre-wrap text-foreground">{order.reason}</p>
        </div>

        {order.appeal && (
          <div className="rounded bg-status-warning-bg p-3">
            <p className="mb-1 font-medium text-muted-foreground">
              {t('animalActions.euthanasia.chair.piAppealReasonLabel')}
            </p>
            <p className="whitespace-pre-wrap text-foreground">{order.appeal.reason}</p>
          </div>
        )}

        {awaitingArbitrator && (
          <p className="text-status-warning-text">
            {t('animalActions.euthanasia.card.awaitingArbitrator')}
          </p>
        )}

        {deadline && (
          <p className="flex items-center gap-2 text-status-warning-text">
            <Clock className="h-4 w-4" />
            {t('animalActions.euthanasia.pending.timeRemaining', {
              time: formatCountdown(deadline, t),
            })}
          </p>
        )}

        <EuthanasiaOrderActionBar actions={order.actions} onOpen={setDialog} />
      </CardContent>

      <EuthanasiaOrderDialogs
        dialog={dialog}
        onClose={() => setDialog(null)}
        mutations={actions}
      />
    </Card>
  )
}
