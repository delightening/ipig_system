import type { TFunction } from 'i18next'
import { DOC_TYPE_NAMES } from './types'

/** 單據類型顯示名稱；SR／RTN 已從 DocType 移除，僅舊單據可能出現，故在此個別處理。 */
export function docTypeLabel(t: TFunction, docType: string): string | undefined {
  if (docType === 'SR') return t('erpDocs.documents.docType.SR')
  if (docType === 'RTN') return t('erpDocs.documents.docType.RTN')
  return (DOC_TYPE_NAMES as Record<string, string>)[docType]
}
