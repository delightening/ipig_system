import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { LoadErrorNotice } from '@/components/ui/load-error'
import api from '@/lib/api/client'
import { uiLocale } from '@/lib/utils'
import type { VoidedSacrifice } from '@/types/animal'

const formatDate = (value?: string) =>
  value ? new Date(value).toLocaleDateString(uiLocale(), { timeZone: 'Asia/Taipei' }) : '-'

/** 已作廢（誤登）的犧牲紀錄，唯讀；沒有時不顯示。 */
export function VoidedSacrifices({ animalId }: { animalId: string }) {
  const { t } = useTranslation()
  const { data, isLoadingError, refetch } = useQuery({
    queryKey: ['animal-sacrifice', animalId, 'voided'],
    queryFn: async () =>
      (await api.get<VoidedSacrifice[]>(`/animals/${animalId}/sacrifice/voided`)).data,
  })
  if (isLoadingError) {
    return <LoadErrorNotice message={t('animalActions.voidedSacrifice.loadFailed')} onRetry={refetch} />
  }
  if (!data?.length) return null

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('animalActions.voidedSacrifice.title')}</CardTitle>
        <CardDescription>{t('animalActions.voidedSacrifice.description')}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        {data.map((s) => {
          const methods = [
            s.zoletil_dose && `Zoletil-50 ${s.zoletil_dose} ml`,
            s.method_electrocution && t('animalActions.sacrifice.tab.electrocution200'),
            s.method_bloodletting && t('animalActions.sacrifice.bloodletting'),
            s.method_other,
          ]
          const sampling = [s.sampling, s.sampling_other, s.blood_volume_ml && `${s.blood_volume_ml} ml`]
          const rows: [string, string][] = [
            [t('animalActions.sacrifice.tab.sacrificeDate'), formatDate(s.sacrifice_date)],
            [t('animalActions.voidedSacrifice.method'), methods.filter(Boolean).join(', ') || '-'],
            [t('animalActions.sacrifice.tab.sampling'), sampling.filter(Boolean).join(', ') || '-'],
            [t('animalActions.voidedSacrifice.voidedAt'), formatDate(s.voided_at)],
            [t('animalActions.voidedSacrifice.voidedBy'), s.voided_by_name || '-'],
            [t('animalActions.voidedSacrifice.reason'), s.void_reason],
          ]
          return (
            <dl key={s.id} className="grid grid-cols-2 gap-4">
              {rows.map(([label, value]) => (
                <div key={label}>
                  <dt className="text-sm text-muted-foreground">{label}</dt>
                  <dd className="break-words font-medium">{value}</dd>
                </div>
              ))}
            </dl>
          )
        })}
      </CardContent>
    </Card>
  )
}
