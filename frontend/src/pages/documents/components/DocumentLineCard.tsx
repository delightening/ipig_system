import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Label } from '@/components/ui/label'
import { formatNumber } from '@/lib/utils'
import { useShelfFields } from '../hooks/useShelfFields'
import { lineTracking } from '../lineTracking'
import {
  BatchInput,
  ExpiredReasonField,
  ExpiryInput,
  QtyInput,
  RemoveLineButton,
  SelectItemButton,
  UnitPriceInput,
  UomSelect,
  type DocumentLineProps,
} from './documentLineFields'

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div>
      <Label className="text-xs text-muted-foreground">{label}</Label>
      {children}
    </div>
  )
}

/** 明細的一行（窄版卡片） */
export function DocumentLineCard(props: DocumentLineProps) {
  const { t } = useTranslation()
  const { line, index, docType, showPriceColumns, lineAmounts, updateLineField, products } = props
  const { showExpiry, showBatch } = lineTracking(line, products)
  const shelfFields = useShelfFields(props)

  return (
    <div className="rounded-lg border bg-card p-3 space-y-3">
      <div className="flex items-start justify-between gap-2">
        <div className="flex-1 min-w-0">
          <div className="text-xs text-muted-foreground">{t('erpDocs.documents.lines.lineNumber', { no: index + 1 })}</div>
          {line.product_id ? (
            <div className="mt-1">
              <div className="font-medium break-words">{line.product_name}</div>
              <div className="text-xs text-muted-foreground">{line.product_sku}</div>
            </div>
          ) : (
            <SelectItemButton line={line} onOpenSearch={props.onOpenSearch} className="mt-1" />
          )}
        </div>
        <RemoveLineButton line={line} onRemoveLine={props.onRemoveLine} className="shrink-0" />
      </div>

      <div className="grid grid-cols-2 gap-2">
        <Field label={t('erpDocs.shared.quantity')}>
          <QtyInput {...props} />
        </Field>
        <Field label={t('erpDocs.shared.unit')}>
          <UomSelect line={line} updateLineField={updateLineField} className="h-9 flex items-center text-sm" />
        </Field>
      </div>

      {showPriceColumns && (
        <div className="grid grid-cols-2 gap-2">
          <Field label={t('erpDocs.shared.unitPrice')}>
            <UnitPriceInput {...props} />
          </Field>
          <Field label={t('erpDocs.shared.amount')}>
            <div className="h-9 flex items-center text-sm font-medium">${formatNumber(lineAmounts[line.id] || 0, 2)}</div>
          </Field>
        </div>
      )}

      {shelfFields.length > 0 && (
        <div className="space-y-2">
          {shelfFields.map(({ label, control }) => (
            <Field key={label} label={label}>
              {control}
            </Field>
          ))}
        </div>
      )}

      {showExpiry && (
        <Field label={t('erpDocs.shared.expiryDate')}>
          <ExpiryInput {...props} />
        </Field>
      )}

      {showBatch && (
        <Field label={t('erpDocs.shared.batchNo')}>
          <BatchInput {...props} />
        </Field>
      )}

      <ExpiredReasonField line={line} docType={docType} updateLineField={updateLineField} />
    </div>
  )
}
