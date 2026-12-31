import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { euthanasiaApi, type EuthanasiaOrderDetail } from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { formatDateTime } from '@/lib/utils'
import { useAuthStore } from '@/stores/auth'

import { EuthanasiaLoadError } from './EuthanasiaLoadError'
import { EuthanasiaOrderCard } from './EuthanasiaOrderCard'

/** 尚未結束的單顯示完整卡片；已執行的只留一行執行紀錄，撤回的不顯示。 */
const isOpen = (order: EuthanasiaOrderDetail) =>
  order.status !== 'executed' && order.status !== 'cancelled'

/**
 * 動物詳情頁上的安樂死單區塊。
 *
 * 通知的落點是動物頁，PI、主席、執行者都從這裡進來。沒有單、或目前使用者
 * 無權看時（後端回空清單）整塊不顯示；讀取失敗則顯示提示。
 */
export function EuthanasiaOrdersSection({ animalId }: { animalId: string }) {
  const { t } = useTranslation()
  const isGuest = useAuthStore((s) => s.isGuest())
  const { data, isError, isFetching, refetch } = useQuery({
    queryKey: queryKeys.euthanasia.byAnimal(animalId),
    queryFn: async () => (await euthanasiaApi.listByAnimal(animalId)).data,
    enabled: !isGuest,
    // 有 24 小時期限的單：另一個人處理後，這裡不該停在舊狀態太久
    refetchInterval: 60_000,
  })

  const orders = Array.isArray(data) ? data : []
  if (orders.length === 0 && isError) {
    return <EuthanasiaLoadError onRetry={() => void refetch()} retrying={isFetching} />
  }
  const openOrders = orders.filter(isOpen)
  const executedOrders = orders.filter((order) => order.status === 'executed')
  if (openOrders.length === 0 && executedOrders.length === 0) return null

  return (
    <div className="space-y-3">
      {openOrders.map((order) => (
        <EuthanasiaOrderCard key={order.id} order={order} />
      ))}
      {executedOrders.map((order) => (
        <p key={order.id} className="rounded border px-3 py-2 text-sm text-muted-foreground">
          {t('animalActions.euthanasia.execute.record', {
            date: order.executed_at ? formatDateTime(order.executed_at) : '-',
            executor: order.executed_by_name ?? '-',
            witness: order.witness_name ?? t('animalActions.euthanasia.execute.noWitness'),
          })}
        </p>
      ))}
    </div>
  )
}
