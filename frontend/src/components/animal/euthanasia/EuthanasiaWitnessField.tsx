import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { euthanasiaApi } from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthUser } from '@/stores/auth'

interface EuthanasiaWitnessFieldProps {
  value: string
  onChange: (userId: string) => void
  disabled: boolean
}

/** 執行時在場的第二位合格人員（AD-04-03 §6.4.1 至少兩人）。執行者本人不列入。 */
export function EuthanasiaWitnessField({ value, onChange, disabled }: EuthanasiaWitnessFieldProps) {
  const { t } = useTranslation()
  const currentUserId = useAuthUser()?.id
  const { data, isError } = useQuery({
    queryKey: queryKeys.euthanasia.executors,
    queryFn: async () => (await euthanasiaApi.listExecutors()).data,
  })
  const candidates = (data ?? []).filter((person) => person.id !== currentUserId)

  return (
    <div className="space-y-2">
      <Label htmlFor="euthanasia-witness">
        {t('animalActions.euthanasia.execute.witnessLabel')}
      </Label>
      <Select value={value} onValueChange={onChange} disabled={disabled}>
        <SelectTrigger id="euthanasia-witness">
          <SelectValue placeholder={t('animalActions.euthanasia.execute.witnessPlaceholder')} />
        </SelectTrigger>
        <SelectContent>
          {candidates.map((person) => (
            <SelectItem key={person.id} value={person.id}>
              {person.display_name}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      <p className={isError ? 'text-xs text-destructive' : 'text-xs text-muted-foreground'}>
        {isError
          ? t('animalActions.euthanasia.execute.witnessLoadFailed')
          : t('animalActions.euthanasia.execute.witnessHint')}
      </p>
    </div>
  )
}
