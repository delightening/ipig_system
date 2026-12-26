import { useTranslation } from 'react-i18next'

import type { Animal } from '@/types/animal'

/** 未分配的動物填了計畫編號後，說明儲存時狀態會怎麼變。 */
export function PlanAssignHint({ animal, iacucNo }: { animal: Animal; iacucNo?: string }) {
  const { t } = useTranslation()
  if (animal.status !== 'unassigned' || !iacucNo) return null
  // 計畫早就填了、狀態卻停在未分配：後端要收到新的實驗日期才會切換
  const key = iacucNo === animal.iacuc_no ? 'existingPlan' : 'newPlan'
  return <p className="text-xs text-muted-foreground">{t(`animalPages.planAssignHint.${key}`)}</p>
}
