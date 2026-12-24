/**
 * 編輯風險：狀態、緩解計畫、殘餘風險分數與評分。
 * 呼叫端以 key 重新掛載，表單初值直接取自該筆風險。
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
import { updateRisk, type RiskEntry } from '@/lib/api/glpCompliance'
import { getApiErrorMessage } from '@/lib/apiError'

interface RiskEditDialogProps {
  risk: RiskEntry
  statusLabelKeys: Record<string, string>
  scoreOptions: number[]
  onClose: () => void
}

export function RiskEditDialog({ risk, statusLabelKeys, scoreOptions, onClose }: RiskEditDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [form, setForm] = useState({
    title: risk.title,
    status: risk.status,
    severity: String(risk.severity),
    likelihood: String(risk.likelihood),
    description: risk.description ?? '',
    mitigation_plan: risk.mitigation_plan ?? '',
    residual_risk_score: risk.residual_risk_score?.toString() ?? '',
  })
  const set = (field: keyof typeof form) => (value: string) =>
    setForm((f) => ({ ...f, [field]: value }))

  const saveMutation = useMutation({
    mutationFn: () => updateRisk(risk.id, {
      title: form.title,
      status: form.status,
      severity: Number(form.severity),
      likelihood: Number(form.likelihood),
      description: form.description,
      mitigation_plan: form.mitigation_plan,
      residual_risk_score: form.residual_risk_score ? Number(form.residual_risk_score) : undefined,
    }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['risks'] })
      toast({ title: t('adminGlp.shared.saved') })
      onClose()
    },
    onError: (err: unknown) => toast({ title: t('adminGlp.shared.saveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  const scoreSelect = (field: 'severity' | 'likelihood') => (
    <Select value={form[field]} onValueChange={set(field)}>
      <SelectTrigger id={`risk-${field}`}><SelectValue /></SelectTrigger>
      <SelectContent>
        {scoreOptions.map((n) => <SelectItem key={n} value={String(n)}>{n}</SelectItem>)}
      </SelectContent>
    </Select>
  )

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader><DialogTitle>{t('adminGlp.riskRegister.edit')}</DialogTitle></DialogHeader>
        <div className="space-y-4">
          <FormField label={t('adminGlp.shared.title')} htmlFor="risk-title" required>
            <Input id="risk-title" value={form.title} onChange={(e) => set('title')(e.target.value)} />
          </FormField>
          <div className="grid grid-cols-2 gap-4">
            <FormField label={t('adminGlp.shared.status')} htmlFor="risk-status">
              <Select value={form.status} onValueChange={set('status')}>
                <SelectTrigger id="risk-status"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {Object.entries(statusLabelKeys).map(([value, labelKey]) => (
                    <SelectItem key={value} value={value}>{t(labelKey)}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </FormField>
            <FormField label={t('adminGlp.riskRegister.dialog.residualScore')} htmlFor="risk-residual">
              <Input id="risk-residual" type="number" min={1} value={form.residual_risk_score} onChange={(e) => set('residual_risk_score')(e.target.value)} />
            </FormField>
            <FormField label={t('adminGlp.shared.severity')} htmlFor="risk-severity">{scoreSelect('severity')}</FormField>
            <FormField label={t('adminGlp.riskRegister.col.likelihood')} htmlFor="risk-likelihood">{scoreSelect('likelihood')}</FormField>
          </div>
          <FormField label={t('adminGlp.shared.description')} htmlFor="risk-description">
            <Textarea id="risk-description" rows={2} value={form.description} onChange={(e) => set('description')(e.target.value)} />
          </FormField>
          <FormField label={t('adminGlp.riskRegister.dialog.mitigationPlan')} htmlFor="risk-mitigation">
            <Textarea id="risk-mitigation" rows={3} value={form.mitigation_plan} onChange={(e) => set('mitigation_plan')(e.target.value)} />
          </FormField>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button onClick={() => saveMutation.mutate()} disabled={!form.title || saveMutation.isPending}>
            {saveMutation.isPending ? t('adminGlp.shared.saving') : t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
