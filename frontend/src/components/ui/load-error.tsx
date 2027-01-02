import { AlertTriangle } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'

interface LoadErrorNoticeProps {
  /** 說明是哪一份資料讀不到；省略時用共用文案 */
  message?: string
  onRetry: () => unknown
  className?: string
}

/**
 * 讀取失敗的提示與重試鈕。讀取失敗不可顯示成「沒有資料」。
 *
 * 呼叫端用 query 的 `isLoadingError` 判斷（第一次就失敗、手上沒有資料），
 * 不用 `isError`：已有資料而重取失敗時，舊資料要留在畫面上。
 */
export function LoadErrorNotice({ message, onRetry, className }: LoadErrorNoticeProps) {
  const { t } = useTranslation()
  return (
    <div
      role="alert"
      className={cn(
        'flex items-center justify-between gap-3 rounded border border-status-error-border p-3 text-sm',
        className,
      )}
    >
      <span className="flex items-center gap-2">
        <AlertTriangle className="h-4 w-4 shrink-0 text-status-error-solid" />
        {message ?? t('common.loadFailed')}
      </span>
      <Button type="button" variant="outline" size="sm" onClick={() => void onRetry()}>
        {t('common.retry')}
      </Button>
    </div>
  )
}
