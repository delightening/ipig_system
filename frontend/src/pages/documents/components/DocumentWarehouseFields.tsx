import { useTranslation } from 'react-i18next'
import { WarehouseShelfTreeSelect } from '@/components/inventory/WarehouseShelfTreeSelect'
import { StocktakeExemptNotice } from '@/components/warehouse/StocktakeExemptNotice'
import { Label } from '@/components/ui/label'
import type { DocumentForm } from '../hooks/useDocumentForm'

interface PickerProps {
  value: string
  onChange: (id: string) => void
  placeholder: string
}

function WarehouseSelect({ value, onChange, placeholder, allowAll = false }: PickerProps & { allowAll?: boolean }) {
  return (
    <WarehouseShelfTreeSelect
      value={value ? `wh:${value}` : ''}
      onValueChange={(v) => onChange(v.startsWith('wh:') ? v.slice(3) : '')}
      selectLevel="warehouse"
      allowAll={allowAll}
      className="w-full"
      placeholder={placeholder}
    />
  )
}

/** 批次套用儲位：選了就套到所有明細 */
function BatchShelfSelect({ warehouseId, value, onChange, placeholder }: PickerProps & { warehouseId: string }) {
  return (
    <WarehouseShelfTreeSelect
      value={value ? `loc:${value}` : ''}
      onValueChange={(v) => onChange(v.startsWith('loc:') ? v.slice(4) : '')}
      selectLevel="shelf"
      parentId={warehouseId}
      allowAll={false}
      className="w-full"
      placeholder={placeholder}
    />
  )
}

/** 調撥單：來源與目標倉庫 */
function TransferWarehouseFields({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const {
    formData,
    updateField,
    batchStorageLocationFromId,
    batchStorageLocationToId,
    handleBatchShelfSelectFrom,
    handleBatchShelfSelectTo,
  } = form
  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="space-y-2">
        <Label>{t('erpDocs.documents.form.sourceWarehouseRequired')}</Label>
        <WarehouseSelect
          value={formData.warehouse_from_id}
          onChange={(id) => updateField('warehouse_from_id', id)}
          placeholder={t('erpDocs.documents.form.selectSourceWarehouse')}
        />
      </div>
      <div className="space-y-2">
        <Label>{t('erpDocs.documents.form.targetWarehouseRequired')}</Label>
        <WarehouseSelect
          value={formData.warehouse_to_id}
          onChange={(id) => updateField('warehouse_to_id', id)}
          placeholder={t('erpDocs.documents.form.selectTargetWarehouse')}
        />
      </div>
      {formData.warehouse_from_id && (
        <div className="space-y-2">
          <Label>{t('erpDocs.documents.form.batchSourceLocation')}</Label>
          <BatchShelfSelect
            warehouseId={formData.warehouse_from_id}
            value={batchStorageLocationFromId}
            onChange={handleBatchShelfSelectFrom}
            placeholder={t('erpDocs.shared.selectSourceLocation')}
          />
        </div>
      )}
      {formData.warehouse_to_id && (
        <div className="space-y-2">
          <Label>{t('erpDocs.documents.form.batchTargetLocation')}</Label>
          <BatchShelfSelect
            warehouseId={formData.warehouse_to_id}
            value={batchStorageLocationToId}
            onChange={handleBatchShelfSelectTo}
            placeholder={t('erpDocs.shared.selectTargetLocation')}
          />
        </div>
      )}
    </div>
  )
}

/** 單據的倉庫與批次套用儲位 */
export function DocumentWarehouseFields({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const { formData, updateField, needsShelf, batchStorageLocationId, handleBatchShelfSelect } = form
  if (form.isTransfer) return <TransferWarehouseFields form={form} />
  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="space-y-2">
        {/* SO 跨倉（#1004）：表頭倉庫僅為品項搜尋/批次套用的預設過濾，非必填；
            每行實際倉庫＝該行儲位所屬倉。其他單據仍必填。 */}
        <Label>
          {formData.doc_type === 'SO'
            ? t('erpDocs.documents.form.defaultWarehouseOptional')
            : t('erpDocs.documents.form.warehouseRequired')}
        </Label>
        <WarehouseSelect
          value={formData.warehouse_id}
          onChange={(id) => updateField('warehouse_id', id)}
          allowAll={formData.doc_type === 'SO'}
          placeholder={
            formData.doc_type === 'SO'
              ? t('erpDocs.documents.form.allWarehousesCross')
              : t('erpDocs.shared.selectWarehouse')
          }
        />
      </div>
      {formData.warehouse_id && needsShelf && (
        <div className="space-y-2">
          <Label>{t('erpDocs.documents.form.batchLocation')}</Label>
          <BatchShelfSelect
            warehouseId={formData.warehouse_id}
            value={batchStorageLocationId}
            onChange={handleBatchShelfSelect}
            placeholder={t('erpDocs.shared.selectStorageLocation')}
          />
        </div>
      )}
      {/* 盤點單選到「不排例行盤點」的倉庫（如儲藏室）時說明一句。
          只提示不阻擋——那些倉庫正是要在缺貨或異狀時單獨盤，
          擋下來會把唯一的校正路徑一起封死。 */}
      {formData.doc_type === 'STK' && (
        <StocktakeExemptNotice warehouseId={formData.warehouse_id} />
      )}
    </div>
  )
}
