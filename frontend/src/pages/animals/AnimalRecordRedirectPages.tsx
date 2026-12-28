import { useQuery } from '@tanstack/react-query'
import { Navigate, useNavigate, useParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { AlertCircle, Loader2 } from 'lucide-react'

import { Button } from '@/components/ui/button'
import api, { euthanasiaApi, type AnimalObservation } from '@/lib/api'
import { transferApi } from '@/lib/api/transfer'

interface RecordRedirectProps {
  queryKey: string
  fetchRecord: (id: string) => Promise<{ data: { animal_id: string } }>
  /** 動物頁要開啟的分頁；不填則落在預設分頁 */
  tab?: string
}

/**
 * 紀錄 id → 所屬動物的詳情頁。
 *
 * 待處理與通知的關聯實體是「紀錄」，但處理的畫面在動物頁。前端手上只有紀錄 id，
 * 得先查一次才知道是哪一隻動物，所以落點多這一跳。
 */
function RecordRedirect({ queryKey, fetchRecord, tab }: RecordRedirectProps) {
  const { id } = useParams<{ id: string }>()
  const navigate = useNavigate()
  const { t } = useTranslation()
  const recordId = id ?? ''

  const { data, isLoading } = useQuery({
    queryKey: [queryKey, recordId],
    queryFn: async () => (await fetchRecord(recordId)).data,
    enabled: recordId !== '',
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
    return <Navigate to={`/animals/${data.animal_id}${tab ? `?tab=${tab}` : ''}`} replace />
  }

  return (
    <div className="flex min-h-[400px] flex-col items-center justify-center">
      <AlertCircle className="mb-4 h-12 w-12 text-muted-foreground" />
      <p className="text-muted-foreground">{t('animalActions.recordRedirect.notFound')}</p>
      <Button variant="outline" className="mt-4" onClick={() => navigate('/dashboard')}>
        {t('animalActions.recordRedirect.backToDashboard')}
      </Button>
    </div>
  )
}

/** `/euthanasia/orders/:id` */
export function EuthanasiaOrderRedirectPage() {
  return <RecordRedirect queryKey="euthanasia-order" fetchRecord={euthanasiaApi.getOrder} />
}

/** `/animals/transfers/:id` */
export function AnimalTransferRedirectPage() {
  return <RecordRedirect queryKey="animal-transfer" fetchRecord={transferApi.get} tab="transfer" />
}

/** `/animals/observations/:id` */
export function EmergencyMedicationRedirectPage() {
  return (
    <RecordRedirect
      queryKey="animal-observation"
      fetchRecord={(id) => api.get<AnimalObservation>(`/observations/${id}`)}
      tab="observations"
    />
  )
}
