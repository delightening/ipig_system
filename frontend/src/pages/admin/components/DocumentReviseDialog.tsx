import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/use-toast'
import { createRevision, documentVersionText, type ControlledDocument } from '@/lib/api/controlledDocuments'
import { getApiErrorMessage } from '@/lib/apiError'

interface DocumentReviseDialogProps {
  document: ControlledDocument
  onClose: () => void
}

/** 後端只能推算大寫英文字母版次的下一版；其他版次文字（例如 2.1）要由使用者填寫。 */
const needsVersionInput = (label: string | null) => label !== null && !/^[A-Z]+$/.test(label)

export function DocumentReviseDialog({ document, onClose }: DocumentReviseDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [summary, setSummary] = useState('')
  const [version, setVersion] = useState('')
  const versionRequired = needsVersionInput(document.version_label)

  const reviseMutation = useMutation({
    mutationFn: () =>
      createRevision(document.id, {
        change_summary: summary.trim(),
        version_label: version.trim() || undefined,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['controlled-documents'] })
      toast({ title: t('adminGlp.documentControl.toast.revised') })
      onClose()
    },
    onError: (err: unknown) =>
      toast({ title: t('adminGlp.shared.saveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('adminGlp.documentControl.revise.title', { name: document.title })}</DialogTitle>
          <DialogDescription>
            {t('adminGlp.documentControl.revise.hint', {
              version: documentVersionText(document.current_version, document.version_label),
            })}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="revise-summary">{t('adminGlp.documentControl.revise.changeSummary')}</Label>
            <Textarea id="revise-summary" rows={3} value={summary} onChange={(e) => setSummary(e.target.value)} />
          </div>
          <div className="space-y-2">
            <Label htmlFor="revise-version">{t('adminGlp.documentControl.revise.versionLabel')}</Label>
            <Input
              id="revise-version"
              value={version}
              placeholder={t(versionRequired ? 'adminGlp.documentControl.revise.versionRequired' : 'adminGlp.documentControl.revise.versionPlaceholder')}
              onChange={(e) => setVersion(e.target.value)}
            />
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button
            onClick={() => reviseMutation.mutate()}
            disabled={!summary.trim() || (versionRequired && !version.trim()) || reviseMutation.isPending}
          >
            {t('adminGlp.documentControl.revise.submit')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
