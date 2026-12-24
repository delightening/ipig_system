import { useQuery } from '@tanstack/react-query'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { AlertCircle, Loader2 } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { euthanasiaApi } from '@/lib/api'

/**
 * `/euthanasia/orders/:id` → 該單所屬動物的詳情頁。
 *
 * 安樂死通知的關聯實體是「單據」，但處理的畫面在動物頁。前端手上只有單據 id，
 * 得先查一次才知道是哪一隻動物，所以落點多這一跳。
 */
export function EuthanasiaOrderRedirectPage() {
  const { id } = useParams<{ id: string }>()
  const navigate = useNavigate()
  const { t } = useTranslation()
  const orderId = id ?? ''

  const { data, isLoading } = useQuery({
    queryKey: ['euthanasia-order', orderId],
    queryFn: async () => (await euthanasiaApi.getOrder(orderId)).data,
    enabled: orderId !== '',
    retry: false,
  })

  if (isLoading) {
    return (
      <div className="flex min-h-[400px] items-center justify-center">
        <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
      </div>
    )
  }

  if (data?.animal_id) {
    return <Navigate to={`/animals/${data.animal_id}`} replace />
  }

  return (
    <div className="flex min-h-[400px] flex-col items-center justify-center">
      <AlertCircle className="mb-4 h-12 w-12 text-muted-foreground" />
      <p className="text-muted-foreground">{t('animalActions.euthanasia.redirect.notFound')}</p>
      <Button variant="outline" className="mt-4" onClick={() => navigate('/dashboard')}>
        {t('animalActions.euthanasia.redirect.backToDashboard')}
      </Button>
    </div>
  )
}
