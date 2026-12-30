import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { addDays, format, parseISO } from 'date-fns'
import { Loader2 } from 'lucide-react'

import api, { Animal } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { PERMISSIONS } from '@/lib/permissions.generated'
import { taipeiTodayIso } from '@/lib/utils'
import { Can } from '@/components/auth'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { GuestHide } from '@/components/ui/guest-hide'
import { Input, Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { toast } from '@/components/ui/use-toast'

/** 與後端 `QUARANTINE_DAYS` 一致 */
const QUARANTINE_DAYS = 14

/** 新進豬隻隔離期（TU-03-07 §6.3）。未分配的動物一律顯示；獸醫師只能延後結束日。 */
export function QuarantineField({ animal }: { animal: Animal }) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const until = animal.quarantine_until

  if (animal.status !== 'unassigned' || !until) return null

  const inQuarantine = until > taipeiTodayIso()
  return (
    <div>
      <span className="text-sm text-muted-foreground">{t('animalPages.quarantine.label')}</span>
      <div className="flex items-center gap-2">
        <p className={inQuarantine ? 'font-medium text-status-warning-text' : 'font-medium'}>
          {t(inQuarantine ? 'animalPages.quarantine.active' : 'animalPages.quarantine.done', { date: until })}
        </p>
        <GuestHide>
          <Can permission={PERMISSIONS.ANIMAL_VET_RECOMMEND}>
            <Button variant="outline" size="sm" onClick={() => setOpen(true)}>
              {t('animalPages.quarantine.adjust')}
            </Button>
          </Can>
        </GuestHide>
      </div>
      {open && <QuarantineDialog animal={animal} until={until} onClose={() => setOpen(false)} />}
    </div>
  )
}

function QuarantineDialog({ animal, until, onClose }: { animal: Animal; until: string; onClose: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [endDate, setEndDate] = useState(until)
  const [reason, setReason] = useState('')
  const earliest = format(addDays(parseISO(animal.entry_date), QUARANTINE_DAYS), 'yyyy-MM-dd')

  const mutation = useMutation({
    mutationFn: () =>
      api.put(`/animals/${animal.id}/quarantine-end`, { end_date: endDate, reason: reason.trim() }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['animal', animal.id] })
      queryClient.invalidateQueries({ queryKey: ['animals'] })
      toast({ title: t('common.success'), description: t('animalPages.quarantine.updated') })
      onClose()
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalPages.shared.updateFailed')),
        variant: 'destructive',
      })
    },
  })

  return (
    <Dialog open onOpenChange={(next) => !next && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('animalPages.quarantine.dialogTitle', { earTag: animal.ear_tag })}</DialogTitle>
          <DialogDescription>{t('animalPages.quarantine.description')}</DialogDescription>
        </DialogHeader>
        <div className="space-y-4 py-4">
          <div className="space-y-2">
            <Label htmlFor="quarantine-end">{t('animalPages.quarantine.endDate')} *</Label>
            <Input
              id="quarantine-end"
              type="date"
              min={earliest}
              value={endDate}
              onChange={(e) => setEndDate(e.target.value)}
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="quarantine-reason">{t('animalPages.quarantine.reason')} *</Label>
            <Textarea
              id="quarantine-reason"
              maxLength={500}
              value={reason}
              onChange={(e) => setReason(e.target.value)}
            />
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button
            onClick={() => mutation.mutate()}
            disabled={mutation.isPending || !endDate || endDate < earliest || !reason.trim()}
          >
            {mutation.isPending && <Loader2 className="h-4 w-4 mr-2 animate-spin" />}
            {t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
