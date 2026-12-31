import { useTranslation } from 'react-i18next'
import { AlertTriangle } from 'lucide-react'

import { Button } from '@/components/ui/button'

interface Props {
  onRetry: () => void
  retrying: boolean
}

/**
 * 安樂死單讀取失敗的提示。
 *
 * 這些單逾時會自動放行，讀取失敗時不可跟「沒有單」一樣整塊不顯示。
 */
export function EuthanasiaLoadError({ onRetry, retrying }: Props) {
  const { t } = useTranslation()
  return (
    <div
      role="alert"
      className="flex items-center justify-between gap-3 rounded border border-status-error-border p-3 text-sm"
    >
      <span className="flex items-center gap-2">
        <AlertTriangle className="h-4 w-4 shrink-0 text-status-error-solid" />
        {t('animalActions.euthanasia.loadError.message')}
      </span>
      <Button variant="outline" size="sm" onClick={onRetry} disabled={retrying}>
        {t('common.retry')}
      </Button>
    </div>
  )
}
