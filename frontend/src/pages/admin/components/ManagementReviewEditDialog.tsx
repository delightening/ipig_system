/**
 * 編輯管理審查：狀態、會議紀錄、決議與待辦事項。
 * 呼叫端以 key 重新掛載，表單初值直接取自該筆審查。
 */
import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import {
  Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle,
} from '@/components/ui/dialog'
import { FormField } from '@/components/ui/form-field'
import { Input } from '@/components/ui/input'
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/use-toast'
import { updateManagementReview, type ManagementReview } from '@/lib/api/glpCompliance'
import { getApiErrorMessage } from '@/lib/apiError'

interface ManagementReviewEditDialogProps {
  review: ManagementReview
  statusOptions: { value: string; labelKey: string }[]
  onClose: () => void
}

const toLines = (items: unknown[] | null) =>
  (items ?? []).map((item) => (typeof item === 'string' ? item : JSON.stringify(item))).join('\n')

const fromLines = (text: string) =>
  text.split('\n').map((line) => line.trim()).filter(Boolean)

export function ManagementReviewEditDialog({
  review, statusOptions, onClose,
}: ManagementReviewEditDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [initial] = useState(() => ({
    title: review.title,
    review_date: review.review_date,
    status: review.status,
    agenda: review.agenda ?? '',
    minutes: review.minutes ?? '',
    decisions: toLines(review.decisions),
    action_items: toLines(review.action_items),
  }))
  const [form, setForm] = useState(initial)
  const set = (field: keyof typeof form) => (value: string) =>
    setForm((f) => ({ ...f, [field]: value }))

  const saveMutation = useMutation({
    mutationFn: () => updateManagementReview(review.id, {
      title: form.title,
      review_date: form.review_date,
      status: form.status,
      agenda: form.agenda,
      minutes: form.minutes,
      // 只在改過時才送，避免把既有的結構化資料改寫成純文字。
      decisions: form.decisions === initial.decisions ? undefined : fromLines(form.decisions),
      action_items: form.action_items === initial.action_items ? undefined : fromLines(form.action_items),
    }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['management-reviews'] })
      toast({ title: t('adminGlp.shared.saved') })
      onClose()
    },
    onError: (err: unknown) => toast({ title: t('adminGlp.shared.saveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader><DialogTitle>{t('adminGlp.managementReview.edit')}</DialogTitle></DialogHeader>
        <div className="space-y-4">
          <FormField label={t('adminGlp.shared.title')} htmlFor="review-title" required>
            <Input id="review-title" value={form.title} onChange={(e) => set('title')(e.target.value)} />
          </FormField>
          <div className="grid grid-cols-2 gap-4">
            <FormField label={t('adminGlp.managementReview.col.reviewDate')} htmlFor="review-date" required>
              <Input id="review-date" type="date" value={form.review_date} onChange={(e) => set('review_date')(e.target.value)} />
            </FormField>
            <FormField label={t('adminGlp.shared.status')} htmlFor="review-status">
              <Select value={form.status} onValueChange={set('status')}>
                <SelectTrigger id="review-status"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {statusOptions.map((s) => (
                    <SelectItem key={s.value} value={s.value}>{t(s.labelKey)}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </FormField>
          </div>
          <FormField label={t('adminGlp.managementReview.dialog.agenda')} htmlFor="review-agenda">
            <Textarea id="review-agenda" rows={2} value={form.agenda} onChange={(e) => set('agenda')(e.target.value)} />
          </FormField>
          <FormField label={t('adminGlp.managementReview.dialog.minutes')} htmlFor="review-minutes">
            <Textarea id="review-minutes" rows={3} value={form.minutes} onChange={(e) => set('minutes')(e.target.value)} />
          </FormField>
          <FormField label={t('adminGlp.managementReview.dialog.decisions')} htmlFor="review-decisions">
            <Textarea id="review-decisions" rows={2} value={form.decisions} onChange={(e) => set('decisions')(e.target.value)} />
          </FormField>
          <FormField label={t('adminGlp.managementReview.dialog.actionItems')} htmlFor="review-actions">
            <Textarea id="review-actions" rows={2} value={form.action_items} onChange={(e) => set('action_items')(e.target.value)} />
          </FormField>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button onClick={() => saveMutation.mutate()} disabled={!form.title || !form.review_date || saveMutation.isPending}>
            {saveMutation.isPending ? t('adminGlp.shared.saving') : t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
