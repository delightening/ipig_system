import { useQuery } from '@tanstack/react-query'
import { Link } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { AlertOctagon, ChevronRight } from 'lucide-react'

import { EuthanasiaLoadError } from '@/components/animal/euthanasia/EuthanasiaLoadError'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { euthanasiaApi } from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthStore } from '@/stores/auth'

/**
 * 儀表板頂端的安樂死待辦：輪到目前使用者處理的單（由後端判定）。
 *
 * 刻意不做成可隱藏的 widget：這些單有 24 小時期限，逾時系統會自動放行，
 * 不能因為某個人的版面設定而看不到。沒有待辦時整塊不顯示，
 * 讀取失敗則要明說，不可跟沒有待辦混在一起。
 */
export function EuthanasiaTodoBanner() {
  const { t } = useTranslation()
  const isGuest = useAuthStore((s) => s.isGuest())
  const { data, isError, isFetching, refetch } = useQuery({
    queryKey: queryKeys.euthanasia.todo,
    queryFn: async () => (await euthanasiaApi.listTodo()).data,
    enabled: !isGuest,
    refetchInterval: 60_000,
  })

  const orders = Array.isArray(data) ? data : []
  if (orders.length === 0) {
    return isError ? <EuthanasiaLoadError onRetry={() => void refetch()} retrying={isFetching} /> : null
  }

  return (
    <Card className="border-status-error-border">
      <CardHeader className="pb-2">
        <CardTitle className="flex items-center gap-2 text-base">
          <AlertOctagon className="h-5 w-5 text-status-error-solid" />
          {t('animalActions.euthanasia.todo.title')}
        </CardTitle>
        <CardDescription>
          {t('animalActions.euthanasia.todo.description', { count: orders.length })}
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-2">
        {orders.map((order) => (
          <Link
            key={order.id}
            to={`/animals/${order.animal_id}`}
            className="flex items-center justify-between rounded border p-3 text-sm hover:bg-muted"
          >
            <span className="flex flex-wrap items-center gap-2">
              <span className="font-medium">#{order.animal_ear_tag ?? '-'}</span>
              {order.animal_iacuc_no && <Badge variant="outline">{order.animal_iacuc_no}</Badge>}
              <Badge variant="secondary">
                {t(`animalActions.euthanasia.status.${order.status}`)}
              </Badge>
            </span>
            <ChevronRight className="h-4 w-4 text-muted-foreground" />
          </Link>
        ))}
      </CardContent>
    </Card>
  )
}
