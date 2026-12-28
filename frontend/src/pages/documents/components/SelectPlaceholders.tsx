import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Loader2 } from 'lucide-react'

/** 下拉選單內容：載入中 */
export function SelectLoading() {
  const { t } = useTranslation()
  return (
    <div className="flex items-center justify-center p-2 text-sm text-muted-foreground">
      <Loader2 className="mr-2 h-4 w-4 animate-spin" />
      {t('common.loading')}
    </div>
  )
}

/** 下拉選單內容：沒有可選的項目 */
export function SelectEmpty({ children }: { children: ReactNode }) {
  return <div className="p-2 text-sm text-muted-foreground text-center">{children}</div>
}
