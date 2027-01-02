import { useCallback, useSyncExternalStore } from 'react'
import { notifyManager, useQueryClient, type Query } from '@tanstack/react-query'
import { AxiosError } from 'axios'
import { useTranslation } from 'react-i18next'

import { LoadErrorNotice } from '@/components/ui/load-error'

/**
 * 沒權限（401／403）與查無資料（404）是後端明確的回答，由各畫面自己決定怎麼顯示；
 * 其餘（斷線、逾時、後端錯誤）都代表「不知道有沒有資料」。
 */
const ANSWERED_STATUSES = [401, 403, 404]

/** 畫面正在使用、第一次就讀取失敗、手上沒有資料可顯示的查詢。 */
function isUnknownData(query: Query): boolean {
  const { status, data, error } = query.state
  if (status !== 'error' || data !== undefined || !query.isActive()) return false
  const httpStatus = error instanceof AxiosError ? error.response?.status : undefined
  return !httpStatus || !ANSWERED_STATUSES.includes(httpStatus)
}

/**
 * 全站共用的讀取失敗提示：還沒有各自處理讀取失敗的畫面會把失敗顯示成空白，
 * 這裡至少讓使用者知道空白不等於沒有資料，並可一次重試。
 */
export function PageLoadErrorBanner() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const cache = queryClient.getQueryCache()

  const failedCount = useSyncExternalStore(
    useCallback((onChange) => cache.subscribe(notifyManager.batchCalls(onChange)), [cache]),
    () => cache.findAll({ predicate: isUnknownData }).length,
    () => 0,
  )
  if (failedCount === 0) return null

  return (
    <LoadErrorNotice
      className="mb-4 bg-card"
      message={t('layout.loadErrorBanner', { count: failedCount })}
      onRetry={() => queryClient.refetchQueries({ predicate: isUnknownData })}
    />
  )
}
