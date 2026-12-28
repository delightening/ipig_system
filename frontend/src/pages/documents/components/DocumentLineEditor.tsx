import React, { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Product, PoReceiptStatus } from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import {
  Table,
  TableBody,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { Plus } from 'lucide-react'
import type { DocumentFormData, DocumentLine } from '../types'
import type { InputRefs } from '../hooks/useDocumentForm'
import { useSoShelf } from '../hooks/useSoShelf'
import type { AdjMode } from '../DocumentEditPage'
import { DocumentLineCard } from './DocumentLineCard'
import type { DocumentLineProps } from './documentLineFields'
import { DocumentLineRow } from './DocumentLineRow'
import { ProductSearchDialog, type ProductSelectExtraData } from './ProductSearchDialog'
import { ShelfPickerDialog } from './ShelfPickerDialog'

interface DocumentLineEditorProps {
  formData: DocumentFormData
  lineAmounts: Record<string, number>
  inputRefs: React.MutableRefObject<InputRefs>
  productSearchOpen: boolean
  setProductSearchOpen: (open: boolean) => void
  productSearch: string
  setProductSearch: (v: string) => void
  products: Product[] | undefined
  addLine: () => void
  removeLine: (lineId: string) => void
  selectProduct: (product: Product) => void
  openProductSearch: (lineId: string) => void
  handleBatchChange: (lineId: string, batchNo: string, expiryDate?: string, sourceIacuc?: string) => void
  handleLineBlur: (lineId: string) => void
  updateLineAmount: (lineId: string) => void
  updateLineField: <K extends keyof DocumentLine>(lineId: string, field: K, value: DocumentLine[K]) => void
  setFormData: React.Dispatch<React.SetStateAction<DocumentFormData>>
  needsShelf: boolean
  poReceiptStatus?: PoReceiptStatus
  categoryCode?: string
  setCategoryCode: (code: string | undefined) => void
  adjMode?: AdjMode
  /** 批次套用儲位（TR: 來源儲位；其他庫存模式：當前儲位）— 用於品項清單過濾 */
  batchStorageLocationFromId?: string
  batchStorageLocationId?: string
}

export function DocumentLineEditor({
  formData,
  lineAmounts,
  inputRefs,
  productSearchOpen,
  setProductSearchOpen,
  productSearch,
  setProductSearch,
  products,
  addLine,
  removeLine,
  selectProduct: _originalSelectProduct,
  openProductSearch,
  handleBatchChange,
  handleLineBlur,
  updateLineAmount,
  updateLineField,
  setFormData,
  needsShelf,
  poReceiptStatus,
  categoryCode,
  setCategoryCode,
  adjMode,
  batchStorageLocationFromId,
  batchStorageLocationId,
}: DocumentLineEditorProps) {
  const { t } = useTranslation()
  // SO 為內部耗材領用不記金額（2026-07-21 裁定；byproduct 另有模組），不顯示單價欄；
  // DO 已棄用僅舊單顯示相容。
  const showPriceColumns = ['PO', 'GRN'].includes(formData.doc_type)
  const isSo = formData.doc_type === 'SO'
  const [activeLineId, setActiveLineId] = useState<string | null>(null)

  const { soShelf, shelfInfo, pickerLineId, closePicker } = useSoShelf(isSo, formData.lines)
  const pickerLine = formData.lines.find((l) => l.id === pickerLineId)
  const isPoLinkedGrn = formData.doc_type === 'GRN' && !!formData.source_doc_id
  const targetWarehouseId = formData.doc_type === 'TR' ? formData.warehouse_from_id : formData.warehouse_id
  const filterStorageLocationId =
    formData.doc_type === 'TR' ? batchStorageLocationFromId : batchStorageLocationId

  const handleOpenSearch = (lineId: string) => {
    setActiveLineId(lineId)
    openProductSearch(lineId)
  }

  const handleSelectProduct = (product: Product, extraData?: ProductSelectExtraData) => {
    _originalSelectProduct(product)

    if (activeLineId) {
      setFormData((prev) => ({
        ...prev,
        lines: prev.lines.map((l) => {
          if (l.id !== activeLineId) return l

          const newLine: DocumentLine = {
            ...l,
            product_id: product.id,
            product_sku: product.sku,
            product_name: product.name,
            uom: product.base_uom,
            base_uom: product.base_uom,
            alt_uoms: product.alt_uoms ?? [],
          }

          if (isPoLinkedGrn && extraData) {
            newLine.unit_price = String(extraData.unit_price || '')
            newLine.qty = String(extraData.remaining_qty || '')
            // 數量與單價都以採購單那一行的單位計，單位必須一起帶，否則 10 盒會變成 10 雙
            if (extraData.uom && extraData.uom !== product.base_uom) {
              newLine.uom = extraData.uom
              newLine.alt_uoms = [extraData.uom]
            }
          } else if (extraData) {
            newLine.batch_no = extraData.batch_no || ''
            newLine.expiry_date = extraData.expiry_date || ''
            if (formData.doc_type === 'TR') {
              newLine.storage_location_from_id = extraData.storage_location_id || l.storage_location_from_id
            } else if (needsShelf) {
              newLine.storage_location_id = extraData.storage_location_id || l.storage_location_id
              // SO 跨倉：行倉庫＝存貨列來源倉（未分配列也正確）→ 儲位反推；
              // shelfInfo 未載入時清空，讓 soLineWarehouseId 之後重推，不沿用可能錯配的舊值。
              if (isSo) {
                newLine.warehouse_id =
                  extraData.warehouse_id ||
                  (newLine.storage_location_id
                    ? shelfInfo.get(newLine.storage_location_id)?.whId
                    : undefined)
              }
            }
          }
          return newLine
        })
      }))

      // qty / unit_price 已為 controlled input，不需直接寫 DOM ref
      if (extraData && !isPoLinkedGrn) {
        const refs = inputRefs.current[activeLineId]
        if (refs?.batch_no) refs.batch_no.value = extraData.batch_no || ''
        if (refs?.expiry_date) {
          const dateEl = refs.expiry_date as HTMLInputElement & { setIsoValue?: (v: string) => void }
          if (dateEl.setIsoValue) {
            dateEl.setIsoValue(extraData.expiry_date || '')
          }
        }
      }
    }
    setProductSearchOpen(false)
  }

  const lineProps = (line: DocumentLine, index: number): DocumentLineProps => ({
    line,
    index,
    docType: formData.doc_type,
    warehouseId: formData.warehouse_id,
    showPriceColumns,
    needsShelf,
    lineAmounts,
    inputRefs,
    onOpenSearch: handleOpenSearch,
    onBatchChange: handleBatchChange,
    onLineBlur: handleLineBlur,
    onUpdateLineAmount: updateLineAmount,
    updateLineField,
    onRemoveLine: removeLine,
    products,
    soShelf,
  })

  return (
    <>
      <Card>
        <CardHeader className="flex flex-row items-center justify-between">
          <CardTitle>{t('erpDocs.shared.docLines')}</CardTitle>
          <Button onClick={addLine} size="sm">
            <Plus className="mr-2 h-4 w-4" />
            {t('erpDocs.documents.lines.add')}
          </Button>
        </CardHeader>
        <CardContent className="@container">
          {formData.lines.length === 0 ? (
            <div className="text-center py-8">
              <p className="text-muted-foreground">{t('erpDocs.documents.lines.empty')}</p>
            </div>
          ) : (
            <>
              <div className="hidden @[900px]:block">
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead className="w-[60px]">{t('erpDocs.shared.lineNo')}</TableHead>
                      <TableHead className="w-[300px]">{t('erpDocs.shared.item')}</TableHead>
                      <TableHead className="w-[100px] text-right">{t('erpDocs.shared.quantity')}</TableHead>
                      <TableHead className="w-[80px]">{t('erpDocs.shared.unit')}</TableHead>
                      {showPriceColumns && (
                        <>
                          <TableHead className="w-[100px] text-right">{t('erpDocs.shared.unitPrice')}</TableHead>
                          <TableHead className="w-[100px] text-right">{t('erpDocs.shared.amount')}</TableHead>
                        </>
                      )}
                      {formData.doc_type === 'TR' ? (
                        <>
                          <TableHead className="w-[180px]">{t('erpDocs.shared.sourceLocation')}</TableHead>
                          <TableHead className="w-[180px]">{t('erpDocs.shared.targetLocation')}</TableHead>
                        </>
                      ) : needsShelf ? (
                        <TableHead className="w-[180px]">{t('erpDocs.shared.storageLocation')}</TableHead>
                      ) : null}
                      <TableHead className="w-[120px]">{t('erpDocs.shared.expiryDate')}</TableHead>
                      <TableHead className="w-[120px]">{t('erpDocs.shared.batchNo')}</TableHead>
                      <TableHead className="w-[50px]" />
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {formData.lines.map((line, index) => (
                      <DocumentLineRow key={line.id} {...lineProps(line, index)} />
                    ))}
                  </TableBody>
                </Table>
              </div>

              <div className="@[900px]:hidden space-y-3">
                {formData.lines.map((line, index) => (
                  <DocumentLineCard key={line.id} {...lineProps(line, index)} />
                ))}
              </div>
            </>
          )}
        </CardContent>
      </Card>

      {isSo && (
        <ShelfPickerDialog
          open={!!pickerLineId}
          onOpenChange={(o) => {
            if (!o) closePicker()
          }}
          productId={pickerLine?.product_id || ''}
          productName={pickerLine?.product_name}
          defaultWarehouseId={formData.warehouse_id || undefined}
          value={pickerLine?.storage_location_id || undefined}
          onSelect={(sel) => {
            if (pickerLineId) {
              updateLineField(pickerLineId, 'storage_location_id', sel.locationId)
              updateLineField(pickerLineId, 'warehouse_id', sel.warehouseId)
            }
          }}
        />
      )}

      <ProductSearchDialog
        open={productSearchOpen}
        onOpenChange={setProductSearchOpen}
        docType={formData.doc_type}
        targetWarehouseId={targetWarehouseId}
        filterStorageLocationId={filterStorageLocationId}
        isPoLinkedGrn={isPoLinkedGrn}
        poReceiptStatus={poReceiptStatus}
        productSearch={productSearch}
        setProductSearch={setProductSearch}
        categoryCode={categoryCode}
        setCategoryCode={setCategoryCode}
        products={products}
        onSelect={handleSelectProduct}
        adjMode={adjMode}
      />
    </>
  )
}
