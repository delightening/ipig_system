import { useTranslation } from 'react-i18next'
import { ShelfSelect, SoShelfCell, type DocumentLineProps } from '../components/documentLineFields'

/** 這一行要填哪些儲位：調撥是來源與目標兩個，銷貨改用跨倉挑選器，不需要儲位的單據則沒有 */
export function useShelfFields({ line, docType, needsShelf, soShelf, updateLineField }: DocumentLineProps) {
  const { t } = useTranslation()
  if (docType === 'TR') {
    return [
      {
        label: t('erpDocs.shared.sourceLocation'),
        control: <ShelfSelect line={line} field="storage_location_from_id" placeholder={t('erpDocs.shared.selectSourceLocation')} updateLineField={updateLineField} />,
      },
      {
        label: t('erpDocs.shared.targetLocation'),
        control: <ShelfSelect line={line} field="storage_location_to_id" placeholder={t('erpDocs.shared.selectTargetLocation')} updateLineField={updateLineField} />,
      },
    ]
  }
  if (!needsShelf) return []
  return [
    {
      label: t('erpDocs.shared.storageLocation'),
      control: soShelf ? (
        <SoShelfCell line={line} soShelf={soShelf} />
      ) : (
        <ShelfSelect line={line} field="storage_location_id" placeholder={t('erpDocs.shared.selectStorageLocation')} updateLineField={updateLineField} />
      ),
    },
  ]
}
