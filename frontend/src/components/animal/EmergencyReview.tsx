import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import api, { AnimalObservation } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { PERMISSIONS } from '@/lib/permissions.generated'
import { cn, uiLocale } from '@/lib/utils'
import { Can } from '@/components/auth'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { DeleteReasonDialog } from '@/components/ui/delete-reason-dialog'
import { GuestHide } from '@/components/ui/guest-hide'
import { toast } from '@/components/ui/use-toast'

const STATUS_CLASS = {
  pending_review: 'bg-status-warning-bg text-status-warning-text',
  approved: 'bg-status-success-bg text-status-success-text',
  rejected: 'bg-status-error-bg text-status-error-text',
} as const

/** 緊急給藥的追認狀態；一般觀察紀錄不顯示。 */
export function EmergencyStatusBadge({ observation }: { observation: AnimalObservation }) {
  const { t } = useTranslation()
  const status = observation.emergency_status
  if (!status) return null
  return (
    <Badge className={cn('mt-1', STATUS_CLASS[status])}>
      {t(`animalRecords.emergencyReview.status.${status}`)}
    </Badge>
  )
}

interface EmergencyReviewProps {
  observation: AnimalObservation
  animalId: string
  className?: string
}

/** 緊急給藥的原因、追認結果，以及獸醫的「追認／退回」按鈕。 */
export function EmergencyReview({ observation, animalId, className }: EmergencyReviewProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [showReject, setShowReject] = useState(false)

  const reviewMutation = useMutation({
    mutationFn: (body: { approved: boolean; note?: string }) =>
      api.post(`/observations/${observation.id}/emergency-review`, body),
    onSuccess: (_data, { approved }) => {
      toast({
        title: t('common.success'),
        description: t(`animalRecords.emergencyReview.${approved ? 'approved' : 'rejected'}`),
      })
      setShowReject(false)
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalRecords.emergencyReview.failed')),
        variant: 'destructive',
      })
    },
    // 失敗也重新讀取：可能是另一位獸醫已經處理了
    onSettled: () => queryClient.invalidateQueries({ queryKey: ['animal-observations', animalId] }),
  })

  if (!observation.emergency_status) return null

  return (
    <div className={cn('rounded-lg border border-status-warning-border bg-card p-3 space-y-2 text-sm', className)}>
      <EmergencyStatusBadge observation={observation} />
      <p className="whitespace-pre-wrap break-words">
        {t('animalRecords.emergencyReview.reason', { reason: observation.emergency_reason || '-' })}
      </p>
      {observation.reviewed_at && (
        <p className="text-muted-foreground">
          {t('animalRecords.emergencyReview.reviewedBy', {
            name: observation.reviewed_by_name || '-',
            time: new Date(observation.reviewed_at).toLocaleString(uiLocale(), { timeZone: 'Asia/Taipei' }),
          })}
        </p>
      )}
      {observation.emergency_review_note && (
        <p className="whitespace-pre-wrap break-words">
          {t('animalRecords.emergencyReview.note', { note: observation.emergency_review_note })}
        </p>
      )}
      {observation.emergency_status === 'pending_review' && (
        <GuestHide>
          <Can permission={PERMISSIONS.ANIMAL_VET_RECOMMEND}>
            <div className="flex gap-2">
              <Button size="sm" disabled={reviewMutation.isPending} onClick={() => reviewMutation.mutate({ approved: true })}>
                {t('animalRecords.emergencyReview.approve')}
              </Button>
              <Button size="sm" variant="outline" disabled={reviewMutation.isPending} onClick={() => setShowReject(true)}>
                {t('animalRecords.emergencyReview.reject')}
              </Button>
            </div>
          </Can>
        </GuestHide>
      )}
      <DeleteReasonDialog
        open={showReject}
        onOpenChange={setShowReject}
        copy={{
          title: t('animalRecords.emergencyReview.rejectTitle'),
          description: t('animalRecords.emergencyReview.rejectDescription'),
          actionNoun: t('animalRecords.emergencyReview.reject'),
        }}
        onConfirm={(note) => reviewMutation.mutate({ approved: false, note })}
        isPending={reviewMutation.isPending}
      />
    </div>
  )
}
