import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/use-toast'
import {
  createControlledDocument,
  updateControlledDocument,
  uploadControlledDocument,
  type ControlledDocument,
} from '@/lib/api/controlledDocuments'
import { getApiErrorMessage } from '@/lib/apiError'

import { DOC_TYPES, MAX_DOCUMENT_FILE_BYTES } from '../constants/documentControl'

interface DocumentFormDialogProps {
  /** null 表示新增 */
  document: ControlledDocument | null
  onClose: () => void
}

const initialForm = (doc: ControlledDocument | null) => ({
  doc_number: doc?.doc_number ?? '',
  title: doc?.title ?? '',
  doc_type: doc?.doc_type ?? 'sop',
  version_label: doc?.version_label ?? '',
  category: doc?.category ?? '',
  effective_date: doc?.effective_date ?? '',
  review_due_date: doc?.review_due_date ?? '',
  retention_years: doc?.retention_years?.toString() ?? '',
  description: doc?.description ?? '',
})

type DocumentForm = ReturnType<typeof initialForm>

function sharedPayload(form: DocumentForm) {
  return {
    title: form.title.trim(),
    category: form.category || undefined,
    description: form.description || undefined,
    effective_date: form.effective_date || undefined,
    review_due_date: form.review_due_date || undefined,
    retention_years: form.retention_years ? Number(form.retention_years) : undefined,
  }
}

/** 新增或編輯文件；呼叫端以 key 控制重置，關閉即卸載。 */
export function DocumentFormDialog({ document, onClose }: DocumentFormDialogProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [form, setForm] = useState(() => initialForm(document))
  const [file, setFile] = useState<File | null>(null)
  const canUpload = !document || document.status === 'draft'
  const set = (field: keyof DocumentForm) => (value: string) => setForm((f) => ({ ...f, [field]: value }))

  const saveMutation = useMutation({
    mutationFn: async () => {
      const saved = document
        ? await updateControlledDocument(document.id, sharedPayload(form))
        : await createControlledDocument({
            ...sharedPayload(form),
            doc_type: form.doc_type,
            doc_number: form.doc_number.trim() || undefined,
            version_label: form.version_label.trim() || undefined,
          })
      if (!file) return null
      // 文件已存檔；上傳失敗時關閉表單並說明，避免重按儲存又建立一份。
      return uploadControlledDocument(saved.id, file).then(() => null, (err: unknown) => err ?? new Error())
    },
    onSuccess: (uploadError) => {
      queryClient.invalidateQueries({ queryKey: ['controlled-documents'] })
      if (uploadError) {
        toast({
          title: t('adminGlp.documentControl.dialog.uploadFailed'),
          description: getApiErrorMessage(uploadError),
          variant: 'destructive',
        })
      } else {
        toast({ title: t(document ? 'adminGlp.shared.saved' : 'adminGlp.documentControl.toast.created') })
      }
      onClose()
    },
    onError: (err: unknown) =>
      toast({ title: t('adminGlp.shared.saveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  const chooseFile = (chosen: File | undefined) => {
    if (chosen && chosen.size > MAX_DOCUMENT_FILE_BYTES) {
      toast({ title: t('adminGlp.documentControl.dialog.fileTooLarge'), variant: 'destructive' })
      return
    }
    setFile(chosen ?? null)
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(document ? 'adminGlp.documentControl.dialog.editTitle' : 'adminGlp.documentControl.dialog.title')}
          </DialogTitle>
        </DialogHeader>
        <div className="space-y-4">
          <TextField id="doc-title" label={t('adminGlp.shared.titleRequired')} value={form.title} onChange={set('title')} />
          {!document && <NumberingFields form={form} set={set} />}
          <div className="grid grid-cols-2 gap-3">
            <TextField id="doc-category" label={t('adminGlp.documentControl.dialog.category')} value={form.category} onChange={set('category')} />
            <TextField id="doc-retention" type="number" label={t('adminGlp.documentControl.dialog.retentionYears')} value={form.retention_years} onChange={set('retention_years')} />
            <TextField id="doc-effective" type="date" label={t('adminGlp.documentControl.dialog.effectiveDate')} value={form.effective_date} onChange={set('effective_date')} />
            <TextField id="doc-review" type="date" label={t('adminGlp.documentControl.dialog.reviewDueDate')} value={form.review_due_date} onChange={set('review_due_date')} />
          </div>
          <div className="space-y-2">
            <Label htmlFor="doc-file">{t('adminGlp.documentControl.dialog.file')}</Label>
            {canUpload && (
              <Input id="doc-file" type="file" accept=".pdf,.doc,.docx" onChange={(e) => chooseFile(e.target.files?.[0])} />
            )}
            <p className="text-xs text-muted-foreground">{t(fileHintKey(canUpload, document))}</p>
          </div>
          <div className="space-y-2">
            <Label htmlFor="doc-description">{t('adminGlp.documentControl.dialog.description')}</Label>
            <Textarea id="doc-description" rows={2} value={form.description} onChange={(e) => set('description')(e.target.value)} />
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t('common.cancel')}</Button>
          <Button onClick={() => saveMutation.mutate()} disabled={!form.title.trim() || saveMutation.isPending}>
            {saveMutation.isPending ? t('adminGlp.shared.saving') : t('common.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function fileHintKey(canUpload: boolean, document: ControlledDocument | null) {
  if (!canUpload) return 'adminGlp.documentControl.dialog.fileLocked'
  return document?.has_file
    ? 'adminGlp.documentControl.dialog.replaceFile'
    : 'adminGlp.documentControl.dialog.selectFile'
}

interface TextFieldProps {
  id: string
  label: string
  value: string
  onChange: (value: string) => void
  type?: string
  placeholder?: string
}

function TextField({ id, label, value, onChange, type, placeholder }: TextFieldProps) {
  return (
    <div className="space-y-2">
      <Label htmlFor={id}>{label}</Label>
      <Input id={id} type={type} value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
    </div>
  )
}

interface NumberingFieldsProps {
  form: DocumentForm
  set: (field: keyof DocumentForm) => (value: string) => void
}

/** 類型、編號與首版版次只在新增時填寫，之後不可修改。 */
function NumberingFields({ form, set }: NumberingFieldsProps) {
  const { t } = useTranslation()
  return (
    <>
      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-2">
          <Label htmlFor="doc-type">{t('adminGlp.documentControl.dialog.docTypeRequired')}</Label>
          <Select value={form.doc_type} onValueChange={set('doc_type')}>
            <SelectTrigger id="doc-type"><SelectValue /></SelectTrigger>
            <SelectContent>
              {DOC_TYPES.map((dt) => (
                <SelectItem key={dt.value} value={dt.value}>{t(dt.labelKey)}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <TextField
          id="doc-version"
          label={t('adminGlp.documentControl.dialog.versionLabel')}
          placeholder={t('adminGlp.documentControl.dialog.versionPlaceholder')}
          value={form.version_label}
          onChange={set('version_label')}
        />
      </div>
      <TextField
        id="doc-number"
        label={t('adminGlp.documentControl.dialog.docNumber')}
        placeholder={t('adminGlp.documentControl.dialog.docNumberPlaceholder')}
        value={form.doc_number}
        onChange={set('doc_number')}
      />
    </>
  )
}
