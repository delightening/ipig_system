import { useState } from 'react'
import { useMutation, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Loader2 } from 'lucide-react'

import { amendmentApi, AMENDMENT_CHANGE_ITEM_OPTIONS } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { useInvalidateAmendment } from '@/hooks/useInvalidateAmendment'
import { queryKeys } from '@/lib/queryKeys'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input, Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { toast } from '@/components/ui/use-toast'
import type { Amendment, AmendmentChangeContent } from '@/types/amendment'

import { StructuredChangeEditor, type ChangeDetailRow } from './StructuredChangeEditor'

interface AmendmentFormDialogProps {
  protocolId: string
  /** 有值時為編輯草稿或需修訂的申請；沒有則為新增 */
  amendmentId?: string
  onClose: () => void
  onSaved: () => void
}

/** 建立或編輯變更申請。編輯時先取完整內容（列表不含變更明細）。 */
export function AmendmentFormDialog({ protocolId, amendmentId, onClose, onSaved }: AmendmentFormDialogProps) {
  const { t } = useTranslation()
  const mode = amendmentId ? 'edit' : 'create'
  const { data: amendment, isError } = useQuery({
    queryKey: queryKeys.amendments.detail(amendmentId ?? ''),
    queryFn: async () => (await amendmentApi.get(amendmentId!)).data,
    enabled: !!amendmentId,
    // 每次開啟都重新讀取，避免用舊版本覆蓋別人的修改
    staleTime: 0,
    gcTime: 0,
  })

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(mode === 'edit' ? 'protocols.amendments.dialog.editTitle' : 'protocols.amendments.dialog.title')}
          </DialogTitle>
          <DialogDescription>
            {t(mode === 'edit'
              ? 'protocols.amendments.dialog.editDescription'
              : 'protocols.amendments.dialog.description')}
          </DialogDescription>
        </DialogHeader>
        {amendmentId && !amendment ? (
          isError ? (
            <p className="py-6 text-sm text-status-error-text">{t('protocols.amendments.dialog.loadFailed')}</p>
          ) : (
            <Loader2 className="mx-auto my-6 h-6 w-6 animate-spin text-muted-foreground" />
          )
        ) : (
          <AmendmentForm protocolId={protocolId} amendment={amendment} onClose={onClose} onSaved={onSaved} />
        )}
      </DialogContent>
    </Dialog>
  )
}

interface AmendmentFormProps {
  protocolId: string
  amendment?: Amendment
  onClose: () => void
  onSaved: () => void
}

const toRows = (content?: AmendmentChangeContent): ChangeDetailRow[] =>
  (Array.isArray(content?.items) ? content.items : []).map((item) => ({ id: crypto.randomUUID(), ...item }))

function AmendmentForm({ protocolId, amendment, onClose, onSaved }: AmendmentFormProps) {
  const { t } = useTranslation()
  const invalidateAmendment = useInvalidateAmendment(amendment?.id ?? '')
  const content = amendment?.changes_content as AmendmentChangeContent | undefined
  const [title, setTitle] = useState(amendment?.title ?? '')
  const [description, setDescription] = useState(amendment?.description ?? '')
  // 舊資料可能是小寫代碼
  const [changeItems, setChangeItems] = useState<string[]>(
    () => (amendment?.change_items ?? []).map((item) => item.toUpperCase()),
  )
  // R71-12：結構化變更明細（變更目的 + 多列 項次/改動前/改動後），存入 changes_content
  const [purpose, setPurpose] = useState(content?.purpose ?? '')
  const [rows, setRows] = useState<ChangeDetailRow[]>(() => toRows(content))

  const mutation = useMutation({
    mutationFn: async () => {
      // 只保留有內容的列；新增時目的與明細都空就不送 changes_content
      const items = rows
        .map((r) => ({ section: r.section.trim(), before: r.before.trim(), after: r.after.trim() }))
        .filter((r) => r.section || r.before || r.after)
      const hasContent = !!purpose.trim() || items.length > 0
      const data = {
        title: title.trim(),
        change_items: changeItems,
        changes_content: hasContent || amendment
          ? { ...content, purpose: purpose.trim(), items }
          : undefined,
      }
      return amendment
        ? amendmentApi.update(amendment.id, { ...data, description: description.trim(), version: amendment.version })
        : amendmentApi.create({ ...data, protocol_id: protocolId, description: description.trim() || undefined })
    },
    onSuccess: () => {
      toast({
        title: t('common.success'),
        description: t(amendment ? 'protocols.amendments.updateSuccess' : 'protocols.amendments.createSuccess'),
      })
      if (amendment) invalidateAmendment()
      onSaved()
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(
          error,
          t(amendment ? 'protocols.amendments.updateFailed' : 'protocols.amendments.createFailed'),
        ),
        variant: 'destructive',
      })
    },
  })

  const handleSubmit = () => {
    const invalid = !title.trim()
      ? 'protocols.amendments.validation.titleRequired'
      : changeItems.length === 0
        ? 'protocols.amendments.validation.changeItemsRequired'
        : null
    if (invalid) {
      toast({ title: t('common.error'), description: t(invalid), variant: 'destructive' })
      return
    }
    mutation.mutate()
  }

  const toggleItem = (value: string) =>
    setChangeItems((prev) => (prev.includes(value) ? prev.filter((i) => i !== value) : [...prev, value]))

  return (
    <>
      <div className="space-y-4 py-4">
        <div className="space-y-2">
          <Label htmlFor="amendment-title">{t('protocols.amendments.dialog.amendmentTitle')}</Label>
          <Input
            id="amendment-title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t('protocols.amendments.dialog.titlePlaceholder')}
          />
        </div>

        <div className="space-y-2">
          <Label>{t('protocols.amendments.dialog.changeItems')}</Label>
          <div className="grid grid-cols-2 gap-2 mt-2">
            {AMENDMENT_CHANGE_ITEM_OPTIONS.map((option) => (
              <div key={option.value} className="flex items-center space-x-2">
                <Checkbox
                  id={`change-item-${option.value}`}
                  checked={changeItems.includes(option.value)}
                  onCheckedChange={() => toggleItem(option.value)}
                />
                <label
                  htmlFor={`change-item-${option.value}`}
                  className="text-sm font-medium leading-none peer-disabled:cursor-not-allowed peer-disabled:opacity-70 cursor-pointer"
                >
                  {t(`amendments.changeItemLabels.${option.value}`, { defaultValue: option.label })}
                </label>
              </div>
            ))}
          </div>
          {changeItems.length > 0 && (
            <p className="text-xs text-muted-foreground mt-1">
              {t('protocols.amendments.dialog.selectedCount', { count: changeItems.length })}
            </p>
          )}
        </div>

        <div className="space-y-2">
          <Label htmlFor="amendment-description">{t('protocols.amendments.dialog.amendmentDescription')}</Label>
          <Textarea
            id="amendment-description"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder={t('protocols.amendments.dialog.descriptionPlaceholder')}
            rows={4}
          />
        </div>

        <StructuredChangeEditor
          purpose={purpose}
          onPurposeChange={setPurpose}
          rows={rows}
          onAddRow={() => setRows((prev) => [...prev, { id: crypto.randomUUID(), section: '', before: '', after: '' }])}
          onRemoveRow={(idx) => setRows((prev) => prev.filter((_, i) => i !== idx))}
          onUpdateRow={(idx, field, value) =>
            setRows((prev) => prev.map((r, i) => (i === idx ? { ...r, [field]: value } : r)))
          }
        />
      </div>
      <DialogFooter>
        <Button variant="outline" onClick={onClose}>
          {t('protocols.amendments.dialog.cancel')}
        </Button>
        <Button onClick={handleSubmit} disabled={mutation.isPending}>
          {mutation.isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
          {t(amendment ? 'common.save' : 'protocols.amendments.dialog.create')}
        </Button>
      </DialogFooter>
    </>
  )
}
