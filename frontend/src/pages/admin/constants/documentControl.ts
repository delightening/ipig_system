// labelKey 是 i18n 鍵（渲染時才 t()），避免 module 級常數凍結語言。
export const DOC_TYPES = [
  { value: 'quality_manual', labelKey: 'adminGlp.documentControl.docType.qualityManual' },
  { value: 'sop', labelKey: 'adminGlp.documentControl.docType.sop' },
  { value: 'form', labelKey: 'adminGlp.documentControl.docType.form' },
  { value: 'external', labelKey: 'adminGlp.documentControl.docType.external' },
  { value: 'policy', labelKey: 'adminGlp.documentControl.docType.policy' },
  { value: 'report', labelKey: 'adminGlp.documentControl.docType.report' },
]

export const STATUS_VARIANTS: Record<string, 'default' | 'secondary' | 'destructive' | 'success' | 'warning'> = {
  draft: 'secondary',
  under_review: 'warning',
  approved: 'success',
  active: 'success',
  obsolete: 'destructive',
}

export const STATUS_LABEL_KEYS: Record<string, string> = {
  draft: 'adminGlp.shared.statusLabel.draft',
  under_review: 'adminGlp.shared.statusLabel.underReview',
  approved: 'adminGlp.shared.statusLabel.approved',
  active: 'adminGlp.shared.statusLabel.active',
  obsolete: 'adminGlp.documentControl.status.obsolete',
}

/** 與後端 FILE_MAX_SOP_DOCUMENT 一致 */
export const MAX_DOCUMENT_FILE_BYTES = 30 * 1024 * 1024
