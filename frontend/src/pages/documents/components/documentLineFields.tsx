/**
 * 單據明細一行的各個欄位。
 *
 * 寬版表格（DocumentLineRow）與窄版卡片（DocumentLineCard）共用同一份欄位，
 * 兩邊只決定排版；欄位的規則（何時唯讀、存進哪個欄位）只寫在這裡。
 */
import React from 'react'
import { useTranslation } from 'react-i18next'
import { Search, Trash2 } from 'lucide-react'
import type { Product, DocType } from '@/lib/api'
import { WarehouseShelfTreeSelect, type WarehouseShelfValue } from '@/components/inventory/WarehouseShelfTreeSelect'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { DateTextInput } from '@/components/ui/DateTextInput'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { cn, formatUom } from '@/lib/utils'
import type { DocumentLine } from '../types'
import { buildUomOptions, isUomReadOnly, selectedUomValue } from '../uomOptions'
import type { InputRefs } from '../hooks/useDocumentForm'
import type { SoShelfContext } from '../hooks/useSoShelf'
import { BatchNumberSelect } from './BatchNumberSelect'
import { warehouseChipStyle, warehouseColor } from '../warehouseColors'
import { needsExpiredReason } from '../expiry'

export interface DocumentLineProps {
  line: DocumentLine
  index: number
  docType: DocType
  warehouseId: string
  showPriceColumns: boolean
  needsShelf: boolean
  lineAmounts: Record<string, number>
  inputRefs: React.MutableRefObject<InputRefs>
  onOpenSearch: (lineId: string) => void
  onBatchChange: (lineId: string, batchNo: string, expiryDate?: string, sourceIacuc?: string) => void
  onLineBlur: (lineId: string) => void
  onUpdateLineAmount: (lineId: string) => void
  updateLineField: <K extends keyof DocumentLine>(lineId: string, field: K, value: DocumentLine[K]) => void
  onRemoveLine: (lineId: string) => void
  products: Product[] | undefined
  /** SO 跨倉儲位模式（僅 SO 有值）：儲位欄改開挑選器、倉別 chip、批號按行倉過濾 */
  soShelf?: SoShelfContext
}

/**
 * 明細單位選擇器。
 *
 * 選項＝該品項的 base_uom + 換算表裡的其他單位（alt_uoms），與後端
 * `assert_lines_uom_defined` 的判準同源——填不在這組裡的單位會被擋成 400，
 * 所以這裡不提供自由輸入。
 *
 * 唯一選項就是現值時（品項沒建任何換算率）退回純文字：一個選項的下拉只是噪音，
 * 也維持既有版面高度不變。判準交給 `isUomReadOnly`——**不是**單純看選項數，
 * 否則帶著舊自由字串單位的行會被鎖成唯讀而無法修正，理由見該函式註解。
 */
export function UomSelect({
  line,
  updateLineField,
  className,
}: Pick<DocumentLineProps, 'line' | 'updateLineField'> & { className?: string }) {
  const { t } = useTranslation()
  const options = buildUomOptions(line)

  if (isUomReadOnly(line)) {
    return <span className={className ?? 'text-sm'}>{formatUom(line.uom) || '-'}</span>
  }

  return (
    <Select value={selectedUomValue(line)} onValueChange={(v) => updateLineField(line.id, 'uom', v)}>
      <SelectTrigger className="h-9" aria-label={t('erpDocs.shared.unit')}>
        {/* value 經 selectedUomValue 正規化：現值不在選項內（舊資料的無效單位）時
            傳空字串，Radix 才會顯示 placeholder。直接傳那個無效值的話 trigger
            會是一片空白——理由見 selectedUomValue 的註解。 */}
        <SelectValue placeholder={formatUom(line.uom) || t('erpDocs.documents.lines.selectUnit')} />
      </SelectTrigger>
      <SelectContent>
        {options.map((uom) => (
          <SelectItem key={uom} value={uom}>
            {formatUom(uom)}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

/** SO 儲位挑選按鈕 + 倉別 chip（表格/卡片共用；行倉庫＝儲位所屬倉） */
export function SoShelfCell({
  line,
  soShelf,
}: {
  line: DocumentLine
  soShelf: SoShelfContext
}) {
  const { t } = useTranslation()
  const info = line.storage_location_id ? soShelf.shelfInfo.get(line.storage_location_id) : undefined
  return (
    <div className="space-y-1">
      <button
        type="button"
        onClick={() => soShelf.openPicker(line.id)}
        className="flex w-full items-center gap-1.5 rounded-md border px-2 py-1.5 text-left text-xs transition-colors hover:border-primary hover:text-primary"
      >
        {info && (
          <span
            className="h-2 w-2 shrink-0 rounded-sm"
            style={{ backgroundColor: warehouseColor(info.whIdx) }}
          />
        )}
        <span className="truncate">
          {info?.label || (line.storage_location_id ? t('erpDocs.documents.lines.locationSelected') : t('erpDocs.shared.selectStorageLocation'))}
        </span>
      </button>
      {soShelf.showChips && info && (
        <span
          className="inline-block rounded-full px-2 py-0.5 text-[10px] font-semibold"
          style={warehouseChipStyle(info.whIdx)}
        >
          {info.whName}
        </span>
      )}
    </div>
  )
}

/** 過期品領用原因：只在領用已過期的批號時出現，存進該項明細的備註 */
export function ExpiredReasonField({
  line,
  docType,
  updateLineField,
}: Pick<DocumentLineProps, 'line' | 'docType' | 'updateLineField'>) {
  const { t } = useTranslation()
  if (!needsExpiredReason(docType, line.expiry_date)) return null
  return (
    <div className="mt-2 space-y-1">
      <Label className="text-xs text-status-error-text">{t('erpDocs.documents.lines.expiredReason')}</Label>
      <Input
        value={line.remark}
        onChange={(e) => updateLineField(line.id, 'remark', e.target.value)}
        placeholder={t('erpDocs.documents.lines.expiredReasonHint')}
        aria-label={t('erpDocs.documents.lines.expiredReason')}
      />
    </div>
  )
}

/** SO 行的批號過濾倉：行倉庫（儲位所屬倉）優先，未選儲位時退回表頭預設倉 */
function soLineWarehouseId(line: DocumentLine, soShelf: SoShelfContext, headerWarehouseId: string): string {
  return (
    line.warehouse_id ||
    (line.storage_location_id ? soShelf.shelfInfo.get(line.storage_location_id)?.whId : undefined) ||
    headerWarehouseId
  )
}

/** 把輸入框登記到 inputRefs，存檔與離開欄位時由 useDocumentLines 讀值 */
function registerInput(inputRefs: DocumentLineProps['inputRefs'], lineId: string, field: keyof InputRefs[string]) {
  return (el: HTMLInputElement | null) => {
    if (!el) return
    if (!inputRefs.current[lineId]) inputRefs.current[lineId] = {}
    inputRefs.current[lineId][field] = el
  }
}

export function SelectItemButton({ line, onOpenSearch, className }: Pick<DocumentLineProps, 'line' | 'onOpenSearch'> & { className?: string }) {
  const { t } = useTranslation()
  return (
    <Button variant="outline" size="sm" onClick={() => onOpenSearch(line.id)} className={cn('w-full justify-start', className)}>
      <Search className="mr-2 h-4 w-4" />
      {t('erpDocs.shared.selectItem')}
    </Button>
  )
}

export function RemoveLineButton({ line, onRemoveLine, className }: Pick<DocumentLineProps, 'line' | 'onRemoveLine'> & { className?: string }) {
  const { t } = useTranslation()
  return (
    <Button variant="ghost" size="icon" onClick={() => onRemoveLine(line.id)} className={cn('text-destructive hover:text-destructive/80', className)} aria-label={t('common.delete')}>
      <Trash2 className="h-4 w-4" />
    </Button>
  )
}

export function QtyInput({
  line,
  inputRefs,
  showPriceColumns,
  updateLineField,
  onUpdateLineAmount,
  onLineBlur,
}: DocumentLineProps) {
  return (
    <Input
      type="number"
      value={line.qty ?? ''}
      ref={registerInput(inputRefs, line.id, 'qty')}
      className="text-right"
      min="0"
      onChange={(e) => {
        updateLineField(line.id, 'qty', e.target.value)
        if (showPriceColumns) onUpdateLineAmount(line.id)
      }}
      onBlur={() => onLineBlur(line.id)}
    />
  )
}

export function UnitPriceInput({ line, inputRefs, updateLineField, onLineBlur }: DocumentLineProps) {
  return (
    <Input
      type="number"
      value={line.unit_price ?? ''}
      ref={registerInput(inputRefs, line.id, 'unit_price')}
      className="text-right"
      min="0"
      step="0.01"
      onChange={(e) => updateLineField(line.id, 'unit_price', e.target.value)}
      onBlur={() => onLineBlur(line.id)}
    />
  )
}

type ShelfField = 'storage_location_id' | 'storage_location_from_id' | 'storage_location_to_id'

export function ShelfSelect({
  line,
  field,
  placeholder,
  updateLineField,
}: Pick<DocumentLineProps, 'line' | 'updateLineField'> & { field: ShelfField; placeholder: string }) {
  return (
    <WarehouseShelfTreeSelect
      value={line[field] ? `loc:${line[field]}` : ''}
      onValueChange={(v: WarehouseShelfValue) => updateLineField(line.id, field, v.startsWith('loc:') ? v.slice(4) : '')}
      selectLevel="shelf"
      allowAll={false}
      className="w-full text-xs"
      placeholder={placeholder}
    />
  )
}

/** 效期：領用時由批號帶出，不能自己填 */
export function ExpiryInput({ line, docType, inputRefs, updateLineField, onLineBlur }: DocumentLineProps) {
  const common = {
    defaultValue: String(line.expiry_date || ''),
    ref: registerInput(inputRefs, line.id, 'expiry_date'),
  }
  if (['SO', 'DO'].includes(docType)) {
    return <DateTextInput {...common} readOnly disabled className="bg-muted cursor-not-allowed" />
  }
  return (
    <DateTextInput
      {...common}
      onChange={(iso) => updateLineField(line.id, 'expiry_date', iso)}
      onBlur={() => onLineBlur(line.id)}
    />
  )
}

export function BatchInput({ line, docType, warehouseId, soShelf, inputRefs, onBatchChange, onLineBlur }: DocumentLineProps) {
  return (
    <BatchNumberSelect
      productId={line.product_id}
      warehouseId={soShelf ? soLineWarehouseId(line, soShelf, warehouseId) : warehouseId}
      batchNo={String(line.batch_no || '')}
      docType={docType}
      onBatchChange={(batchNo, expiryDate, sourceIacuc) => onBatchChange(line.id, batchNo, expiryDate, sourceIacuc)}
      onBlur={() => onLineBlur(line.id)}
      inputRef={registerInput(inputRefs, line.id, 'batch_no')}
    />
  )
}
