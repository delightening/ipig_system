import { useTranslation } from 'react-i18next'

import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { formatUom } from '@/lib/utils'
import { toPackFields, uniqueUnitCodes } from '../packaging'
import type { ProductEditFormReturn } from '../hooks/useProductEditForm'

interface EditInventoryCardProps {
  formReturn: ProductEditFormReturn
}

/**
 * 安全庫存／補貨點的單位選單。
 * 既有值若沒有換算率仍保留在選單並提示：後端會直接拿原數字當基本單位比較。
 */
function ThresholdUnitSelect({
  value,
  units,
  onChange,
}: {
  value: string
  units: string[]
  onChange: (value: string) => void
}) {
  const { t } = useTranslation()
  const isUndefined = !!value && !units.includes(value)
  const options = isUndefined ? [...units, value] : units

  return (
    <>
      <Select value={value} onValueChange={onChange}>
        <SelectTrigger>
          <SelectValue placeholder={t('erpMaster.packaging.selectUnit')} />
        </SelectTrigger>
        <SelectContent>
          {options.map((code) => (
            <SelectItem key={code} value={code}>
              {formatUom(code)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {isUndefined && (
        <p className="text-xs text-status-warning-text">
          {t('erpMaster.productEdit.thresholdUnitUndefined', { unit: formatUom(value) })}
        </p>
      )}
    </>
  )
}

export function EditInventoryCard({ formReturn }: EditInventoryCardProps) {
  const { t } = useTranslation()
  const { form, updateField, product } = formReturn
  // 只列得出換算率的單位：基本單位、表單目前的包裝單位、換算表已有的單位
  const { packUnit } = toPackFields({
    layers: form.packagingLayers,
    outerUnit: form.outerUnitCode,
    innerUnit: form.innerUnitCode,
    baseUnit: form.baseUnitCode,
    innerQty: form.innerQty,
    baseQty: form.baseQty,
  })
  const convertibleUnits = uniqueUnitCodes([
    product?.base_uom,
    packUnit,
    ...(product?.uom_conversions?.map((c) => c.uom) ?? []),
  ])

  return (
    <Card>
      <CardHeader>
        <CardTitle>{t('erpMaster.productDetail.inventoryManagement')}</CardTitle>
        <CardDescription>{t('erpMaster.productEdit.inventoryDescription')}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="grid grid-cols-2 gap-4">
          <div className="grid gap-2">
            <Label htmlFor="safetyStock">{t('erpMaster.products.safetyStock')}</Label>
            <Input
              id="safetyStock"
              type="number"
              min={0}
              value={form.safetyStock}
              onChange={(e) =>
                updateField(
                  'safetyStock',
                  e.target.value === '' ? '' : parseFloat(e.target.value),
                )
              }
              placeholder={t('erpMaster.common.optional')}
            />
          </div>
          <div className="grid gap-2">
            <Label>{t('erpMaster.productEdit.safetyStockUnit')}</Label>
            <ThresholdUnitSelect
              value={form.safetyStockUom}
              units={convertibleUnits}
              onChange={(v) => updateField('safetyStockUom', v)}
            />
          </div>
        </div>
        <div className="grid grid-cols-2 gap-4">
          <div className="grid gap-2">
            <Label htmlFor="reorderPoint">{t('erpMaster.productDetail.reorderPoint')}</Label>
            <Input
              id="reorderPoint"
              type="number"
              min={0}
              value={form.reorderPoint}
              onChange={(e) =>
                updateField(
                  'reorderPoint',
                  e.target.value === '' ? '' : parseFloat(e.target.value),
                )
              }
              placeholder={t('erpMaster.common.optional')}
            />
          </div>
          <div className="grid gap-2">
            <Label>{t('erpMaster.productEdit.reorderPointUnit')}</Label>
            <ThresholdUnitSelect
              value={form.reorderPointUom}
              units={convertibleUnits}
              onChange={(v) => updateField('reorderPointUom', v)}
            />
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
