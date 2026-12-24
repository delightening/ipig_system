import { useQuery } from '@tanstack/react-query'

import { euthanasiaApi, type EuthanasiaOrderDetail } from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthStore } from '@/stores/auth'

import { EuthanasiaOrderCard } from './EuthanasiaOrderCard'

/** 尚未結束的單才需要佔動物頁的版面；結束的單留在稽核紀錄裡。 */
const isOpen = (order: EuthanasiaOrderDetail) =>
  order.status !== 'executed' && order.status !== 'cancelled'

/**
 * 動物詳情頁上的安樂死單區塊。
 *
 * 通知的落點是動物頁，PI、主席、執行者都從這裡進來。沒有進行中的單、或目前
 * 使用者無權看時整塊不顯示。
 */
export function EuthanasiaOrdersSection({ animalId }: { animalId: string }) {
  const isGuest = useAuthStore((s) => s.isGuest())
  const { data } = useQuery({
    queryKey: queryKeys.euthanasia.byAnimal(animalId),
    queryFn: async () => (await euthanasiaApi.listByAnimal(animalId)).data,
    enabled: !isGuest,
    // 有 24 小時期限的單：另一個人處理後，這裡不該停在舊狀態太久
    refetchInterval: 60_000,
  })

  const openOrders = Array.isArray(data) ? data.filter(isOpen) : []
  if (openOrders.length === 0) return null

  return (
    <div className="space-y-3">
      {openOrders.map((order) => (
        <EuthanasiaOrderCard key={order.id} order={order} />
      ))}
    </div>
  )
}
