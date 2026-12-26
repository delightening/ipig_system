import { useId, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Loader2 } from 'lucide-react'

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/use-toast'
import api from '@/lib/api/client'
import { animalFieldCorrectionApi } from '@/lib/api/animalFieldCorrection'
import { getApiErrorMessage } from '@/lib/apiError'
import type { Animal, AnimalObservation, ExitCorrectionStatus } from '@/types/animal'

interface CorrectExitDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  animal: Pick<Animal, 'id' | 'ear_tag' | 'iacuc_no'>
}

/**
 * 更正誤登離場：動物被登記為犧牲、實際仍在場內時，申請改回在場。
 *
 * 只送出申請，由另一人在「修正審核」核准後才生效；能否更正由後端判斷，錯誤訊息直接顯示在對話框。
 */
export function CorrectExitDialog({ open, onOpenChange, animal }: CorrectExitDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const id = useId()
  const statuses: ExitCorrectionStatus[] = animal.iacuc_no
    ? ['completed', 'in_experiment']
    : ['unassigned']
  const [status, setStatus] = useState<ExitCorrectionStatus>(statuses[0])
  const [pen, setPen] = useState('')
  const [reason, setReason] = useState('')
  const [observationIds, setObservationIds] = useState<string[]>([])

  const observations = useQuery({
    queryKey: ['animal-observations', animal.id, 'exit-correction'],
    queryFn: async () =>
      (await api.get<AnimalObservation[]>(`/animals/${animal.id}/observations`)).data,
    enabled: open,
  })

  const mutation = useMutation({
    mutationFn: () =>
      animalFieldCorrectionApi.create(animal.id, {
        field_name: 'exit_status',
        new_value: status,
        reason: reason.trim(),
        exit_status: { pen_location: pen.trim(), observation_ids: observationIds },
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['animals-animal-field-corrections-pending'] })
      toast({ title: t('common.success'), description: t('animalActions.exitCorrection.submitted') })
      close()
    },
  })

  const close = () => {
    setStatus(statuses[0])
    setPen('')
    setReason('')
    setObservationIds([])
    mutation.reset()
    onOpenChange(false)
  }

  const canSubmit = pen.trim() !== '' && reason.trim() !== '' && !mutation.isPending

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (canSubmit) mutation.mutate()
  }

  const toggleObservation = (observationId: string, checked: boolean) =>
    setObservationIds((prev) =>
      checked ? [...prev, observationId] : prev.filter((x) => x !== observationId),
    )

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !mutation.isPending) close()
      }}
    >
      <DialogContent size="sm">
        <DialogHeader>
          <DialogTitle>{t('animalActions.exitCorrection.title')}</DialogTitle>
          <DialogDescription>
            {t('animalActions.exitCorrection.description', { earTag: animal.ear_tag })}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={handleSubmit}>
          <div className="space-y-4 py-4">
            <div className="space-y-2">
              <Label htmlFor={`${id}-status`}>{t('animalActions.exitCorrection.status')}</Label>
              <Select value={status} onValueChange={(v) => setStatus(v as ExitCorrectionStatus)}>
                <SelectTrigger id={`${id}-status`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {statuses.map((s) => (
                    <SelectItem key={s} value={s}>
                      {t(`animals.statusLabels.${s}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-2">
              <Label htmlFor={`${id}-pen`}>{t('animalActions.exitCorrection.pen')}</Label>
              <Input
                id={`${id}-pen`}
                value={pen}
                onChange={(e) => setPen(e.target.value)}
                placeholder={t('animalActions.exitCorrection.penHint')}
                aria-required
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor={`${id}-reason`}>{t('animalActions.correction.reasonLabel')}</Label>
              <Textarea
                id={`${id}-reason`}
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder={t('animalActions.exitCorrection.reasonHint')}
                rows={3}
                aria-required
              />
            </div>
            <fieldset className="space-y-2">
              <legend className="text-sm font-medium">
                {t('animalActions.exitCorrection.observations')}
              </legend>
              <p className="text-xs text-muted-foreground">
                {t('animalActions.exitCorrection.observationsHint')}
              </p>
              {observations.isError && (
                <p className="text-sm text-destructive" role="alert">
                  {getApiErrorMessage(observations.error)}
                </p>
              )}
              {observations.data?.length === 0 && (
                <p className="text-sm text-muted-foreground">
                  {t('animalActions.exitCorrection.noObservations')}
                </p>
              )}
              <div className="max-h-48 space-y-2 overflow-y-auto">
                {observations.data?.map((o) => (
                  <Checkbox
                    key={o.id}
                    label={`${o.event_date} ${o.content}`}
                    checked={observationIds.includes(String(o.id))}
                    onCheckedChange={(checked) => toggleObservation(String(o.id), checked)}
                  />
                ))}
              </div>
            </fieldset>
            {mutation.isError && (
              <p className="text-sm text-destructive" role="alert">
                {getApiErrorMessage(mutation.error)}
              </p>
            )}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close} disabled={mutation.isPending}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {mutation.isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
              {t('animalActions.correction.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
