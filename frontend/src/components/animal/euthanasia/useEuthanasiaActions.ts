import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { toast } from '@/components/ui/use-toast'
import {
  euthanasiaApi,
  type ChairDecision,
  type EuthanasiaOrderDetail,
  type EuthanasiaSignature,
} from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'

interface DecideInput {
  decision: ChairDecision
  comment: string
  signature: EuthanasiaSignature
}

interface ExecuteInput {
  signature: EuthanasiaSignature
  witnessId: string
}

/**
 * 一張安樂死單上的五個寫入動作。
 *
 * 每個動作都帶 `version`（樂觀鎖）：兩個人同時處理同一張單時，後到的那一個會收到
 * 409 而不是覆蓋前一個人的決定。成功後一律 invalidate 安樂死單與該動物：
 * 執行會改動物狀態，其他動作會改卡片上顯示的階段。
 */
export function useEuthanasiaActions(order: EuthanasiaOrderDetail, onDone: () => void) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()

  const succeed = (title: string, description: string) => {
    queryClient.invalidateQueries({ queryKey: queryKeys.euthanasia.orders })
    queryClient.invalidateQueries({ queryKey: ['animal', order.animal_id] })
    toast({ title, description })
    onDone()
  }

  const fail = (error: unknown) => {
    toast({
      title: t('common.error'),
      description: getApiErrorMessage(error, t('animalActions.common.operationFailed')),
      variant: 'destructive',
    })
  }

  const approve = useMutation({
    mutationFn: (signature: EuthanasiaSignature) =>
      euthanasiaApi.approve(order.id, { ...signature, version: order.version }),
    onSuccess: () =>
      succeed(
        t('animalActions.euthanasia.pending.approvedTitle'),
        t('animalActions.euthanasia.pending.approvedDescription'),
      ),
    onError: fail,
  })

  const appeal = useMutation({
    mutationFn: (reason: string) =>
      euthanasiaApi.appeal(order.id, { reason, version: order.version }),
    onSuccess: () =>
      succeed(
        t('animalActions.euthanasia.pending.appealSubmittedTitle'),
        t('animalActions.euthanasia.pending.appealSubmittedDescription'),
      ),
    onError: fail,
  })

  const decide = useMutation({
    mutationFn: ({ decision, comment, signature }: DecideInput) => {
      // 按鈕只在 actions.can_decide 時出現，而 can_decide 為真必有暫緩申請
      if (!order.appeal) throw new Error('appeal missing')
      return euthanasiaApi.decide(order.appeal.id, {
        ...signature,
        decision,
        comment: comment.trim() || undefined,
        version: order.appeal.version,
      })
    },
    onSuccess: (_data, { decision }) =>
      succeed(
        t('animalActions.euthanasia.chair.decisionSubmitted'),
        decision === 'approve_appeal'
          ? t('animalActions.euthanasia.chair.approvedDescription')
          : t('animalActions.euthanasia.chair.rejectedDescription'),
      ),
    onError: fail,
  })

  const execute = useMutation({
    mutationFn: ({ signature, witnessId }: ExecuteInput) =>
      euthanasiaApi.execute(order.id, {
        ...signature,
        witness_user_id: witnessId,
        version: order.version,
      }),
    onSuccess: () =>
      succeed(
        t('animalActions.euthanasia.execute.doneTitle'),
        t('animalActions.euthanasia.execute.doneDescription'),
      ),
    onError: fail,
  })

  const withdraw = useMutation({
    mutationFn: (reason: string) =>
      euthanasiaApi.withdraw(order.id, { reason, version: order.version }),
    onSuccess: () =>
      succeed(
        t('animalActions.euthanasia.withdraw.doneTitle'),
        t('animalActions.euthanasia.withdraw.doneDescription'),
      ),
    onError: fail,
  })

  return { approve, appeal, decide, execute, withdraw }
}
