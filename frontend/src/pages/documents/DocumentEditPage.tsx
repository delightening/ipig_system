import React from 'react'
import { useSearchParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { Skeleton } from '@/components/ui/skeleton'
import { UnsavedChangesDialog } from '@/components/UnsavedChangesDialog'
import type { DocType } from '@/lib/api'
import { useSkuCategories } from '@/hooks/useSkuCategories'
import { DocumentFormHeader } from './components/DocumentFormHeader'
import { DocumentLineEditor } from './components/DocumentLineEditor'
import { DocumentPreview } from './components/DocumentPreview'
import { CostProtocolField, SalesProtocolField } from './components/DocumentProtocolFields'
import { DocumentSupplierFields } from './components/DocumentSupplierFields'
import { DocumentWarehouseFields } from './components/DocumentWarehouseFields'
import { IacucWarningDialog } from './components/IacucWarningDialog'
import { StocktakeScopeField } from './components/StocktakeScopeField'
import { useDocumentForm } from './hooks/useDocumentForm'
import { stocktakeBlockReason } from './stocktakeScope'
import { DOC_TYPE_NAMES } from './types'
import { carriesSourceDoc } from './sourceDocRules'

export type AdjMode = 'add' | 'modify'

export function DocumentEditPage() {
  const { t } = useTranslation()
  const [searchParams] = useSearchParams()
  const defaultType = (searchParams.get('type') as DocType) || ''
  const [adjMode, setAdjMode] = React.useState<AdjMode>('modify')

  const form = useDocumentForm({ defaultType })
  const { isEdit, formData, updateField, saveMutation, submitMutation, leaveGuard } = form

  // 盤點品類選單的資料源，與新增/編輯產品、產品清單篩選同一份（GET /sku/categories）。
  // 條件看 formData.doc_type 而非 URL 的 defaultType——單別在頁內可由下拉切換
  // （見下方 doc_type 的 Select），直接進 /documents/new 再選「盤點單」時 defaultType
  // 是空的，若照它判斷就會出現「欄位顯示得出來、品類一個都選不到」的空清單。
  const needsSkuCategories = formData.doc_type === 'STK' && !isEdit
  const skuCategories = useSkuCategories({ enabled: needsSkuCategories })

  // 清單沒成功載入之前不准建單（理由見 stocktakeBlockReason 的說明）
  const stocktakeBlockedReason = stocktakeBlockReason({
    needed: needsSkuCategories,
    loading: skuCategories.categoriesLoading,
    error: skuCategories.categoriesError,
  })

  const showTotalAmount = ['PO', 'GRN'].includes(formData.doc_type)

  if (isEdit && form.loadingDocument) {
    return <Skeleton variant="form" fields={6} />
  }

  return (
    <div className="space-y-6">
      <DocumentFormHeader
        isEdit={isEdit}
        docTypeName={formData.doc_type ? DOC_TYPE_NAMES[formData.doc_type] : ''}
        onSave={() => saveMutation.mutate()}
        onSubmit={() => submitMutation.mutate()}
        isSaving={saveMutation.isPending}
        isSubmitting={submitMutation.isPending}
        hasLines={formData.lines.length > 0}
        blockedReason={stocktakeBlockedReason}
      />

      <div className="grid gap-6 md:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle>{t('erpDocs.shared.docInfo')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="grid grid-cols-2 gap-4">
              <div className="space-y-2">
                <Label>{t('erpDocs.shared.docType')}</Label>
                <Select
                  value={formData.doc_type || undefined}
                  onValueChange={(v) => {
                    updateField('doc_type', v as DocType)
                    // 來源採購單只屬於入庫單；換成別的類型就清掉，避免殘留值被送出（issue #189）
                    if (!carriesSourceDoc(v)) updateField('source_doc_id', '')
                  }}
                  disabled={isEdit}
                >
                  <SelectTrigger>
                    <SelectValue placeholder={t('erpDocs.documents.form.selectType')} />
                  </SelectTrigger>
                  <SelectContent>
                    {/* 沖銷單（REV）只能由「發起沖銷」建立，後端的新增端點會拒絕它，
                        所以建立時不列為選項；只有正在看一張既有 REV 單據時才保留，下拉才顯得出值。 */}
                    {Object.entries(DOC_TYPE_NAMES)
                      .filter(([key]) => key !== 'REV' || formData.doc_type === 'REV')
                      .map(([key, name]) => (
                        <SelectItem key={key} value={key}>
                          {name}
                        </SelectItem>
                      ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-2">
                <Label>{t('erpDocs.shared.docDate')}</Label>
                <Input
                  type="date"
                  value={formData.doc_date}
                  onChange={(e) => updateField('doc_date', e.target.value)}
                  disabled={!formData.doc_type}
                />
              </div>
            </div>

            {formData.doc_type && (
              <>
                <DocumentWarehouseFields form={form} />
                {/* 只在**建立**時顯示——改單時明細已存在，後端不會重新產生底稿，
                    此時給一個不生效的欄位只會誤導。 */}
                {needsSkuCategories && <StocktakeScopeField form={form} source={skuCategories} />}
                {form.needsPartner && <DocumentSupplierFields form={form} />}
                {form.needsProtocol && <SalesProtocolField form={form} />}
                {form.needsPartner && !form.iacucDisabled && <CostProtocolField form={form} />}

                {formData.doc_type === 'ADJ' && (
                  <div className="space-y-2">
                    <Label>{t('erpDocs.documents.form.adjMode')}</Label>
                    <Select value={adjMode} onValueChange={(v) => setAdjMode(v as AdjMode)}>
                      <SelectTrigger>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="modify">{t('erpDocs.documents.form.adjModify')}</SelectItem>
                        <SelectItem value="add">{t('erpDocs.documents.form.adjAdd')}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                )}

                <div className="space-y-2">
                  <Label>{t('erpDocs.shared.remark')}</Label>
                  <Input
                    value={formData.remark}
                    onChange={(e) => updateField('remark', e.target.value)}
                    placeholder={t('erpDocs.documents.form.remarkPlaceholder')}
                  />
                </div>
              </>
            )}
          </CardContent>
        </Card>

        <DocumentPreview
          formData={formData}
          totalAmount={form.totalAmount}
          showTotalAmount={showTotalAmount}
        />
      </div>

      {formData.doc_type && (
        <DocumentLineEditor
          formData={formData}
          lineAmounts={form.lineAmounts}
          inputRefs={form.inputRefs}
          productSearchOpen={form.productSearchOpen}
          setProductSearchOpen={form.setProductSearchOpen}
          productSearch={form.productSearch}
          setProductSearch={form.setProductSearch}
          products={form.products}
          addLine={form.addLine}
          removeLine={form.removeLine}
          selectProduct={form.selectProduct}
          openProductSearch={form.openProductSearch}
          handleBatchChange={form.handleBatchChange}
          handleLineBlur={form.handleLineBlur}
          updateLineAmount={form.updateLineAmount}
          updateLineField={form.updateLineField}
          setFormData={form.setFormData}
          needsShelf={form.needsShelf}
          poReceiptStatus={form.poReceiptStatus}
          categoryCode={form.categoryCode}
          setCategoryCode={form.setCategoryCode}
          adjMode={formData.doc_type === 'ADJ' ? adjMode : undefined}
          batchStorageLocationFromId={form.batchStorageLocationFromId}
          batchStorageLocationId={form.batchStorageLocationId}
        />
      )}

      <IacucWarningDialog form={form} />

      <UnsavedChangesDialog
        isBlocked={leaveGuard.isBlocked}
        onProceed={leaveGuard.proceed}
        onReset={leaveGuard.reset}
      />
    </div>
  )
}
