import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { SearchableMultiSelect } from '@/components/ui/searchable-multi-select'
import type { useSkuCategories } from '@/hooks/useSkuCategories'
import type { DocumentForm } from '../hooks/useDocumentForm'
import { buildStocktakeScope } from '../stocktakeScope'

interface StocktakeScopeFieldProps {
  form: DocumentForm
  source: Pick<
    ReturnType<typeof useSkuCategories>,
    'categories' | 'categoriesLoading' | 'categoriesError' | 'refetchCategories'
  >
}

/** 盤點單：限定品類（例：準備室只盤藥品，耗材不列入底稿） */
export function StocktakeScopeField({ form, source }: StocktakeScopeFieldProps) {
  const { t } = useTranslation()
  const { formData, updateField } = form
  const { categories, categoriesLoading, categoriesError, refetchCategories } = source
  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="space-y-2">
        <Label>{t('erpDocs.documents.form.stocktakeCategories')}</Label>
        {/* 載入中／失敗時一律停用：空清單與「沒有品類」在畫面上長得一樣，
            讓人以為無從篩選而直接送出，就是一次非預期的全盤。 */}
        <SearchableMultiSelect
          options={categories.map((c) => ({ value: c.code, label: `${c.name}（${c.code}）` }))}
          value={formData.stocktake_scope?.category_codes ?? []}
          onValueChange={(codes) =>
            updateField('stocktake_scope', buildStocktakeScope(codes))
          }
          disabled={categoriesLoading || categoriesError}
          placeholder={
            categoriesLoading
              ? t('erpDocs.documents.form.categoriesLoading')
              : categoriesError
                ? t('erpDocs.documents.form.categoriesFailed')
                : t('erpDocs.documents.form.allCategories')
          }
          searchPlaceholder={t('erpDocs.documents.form.searchCategories')}
          className="w-full"
        />
        {categoriesError ? (
          <div className="flex items-center gap-2">
            <p className="text-xs text-destructive">
              {t('erpDocs.documents.form.categoriesLoadFailedHint')}
            </p>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => void refetchCategories()}
            >
              {t('common.retry')}
            </Button>
          </div>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t('erpDocs.documents.form.categoriesHint')}
          </p>
        )}
      </div>
    </div>
  )
}
