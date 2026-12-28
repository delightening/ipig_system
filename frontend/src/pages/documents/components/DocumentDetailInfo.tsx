import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Document } from '@/lib/api'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { formatDate } from '@/lib/utils'
import { docTypeLabel } from '../docLabels'

function InfoRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex justify-between">
      <span className="text-muted-foreground">{label}</span>
      <span>{children}</span>
    </div>
  )
}

/** 單據資訊與處理資訊兩張卡片 */
export function DocumentDetailInfo({ document }: { document: Document }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-6 md:grid-cols-2">
      <Card>
        <CardHeader>
          <CardTitle>{t('erpDocs.shared.docInfo')}</CardTitle>
        </CardHeader>
        <CardContent className="space-y-2">
          <InfoRow label={t('erpDocs.shared.docType')}>{docTypeLabel(t, document.doc_type)}</InfoRow>
          <InfoRow label={t('erpDocs.shared.docDate')}>{formatDate(document.doc_date)}</InfoRow>
          {document.warehouse_name && <InfoRow label={t('erpDocs.shared.warehouse')}>{document.warehouse_name}</InfoRow>}
          {document.warehouse_from_name && <InfoRow label={t('erpDocs.shared.sourceWarehouse')}>{document.warehouse_from_name}</InfoRow>}
          {document.warehouse_to_name && <InfoRow label={t('erpDocs.shared.targetWarehouse')}>{document.warehouse_to_name}</InfoRow>}
          {document.partner_name && <InfoRow label={t('erpDocs.shared.partner')}>{document.partner_name}</InfoRow>}
          {document.remark && <InfoRow label={t('erpDocs.shared.remark')}>{document.remark}</InfoRow>}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>{t('erpDocs.documents.detail.processingInfo')}</CardTitle>
        </CardHeader>
        <CardContent className="space-y-2">
          <InfoRow label={t('erpDocs.shared.createdBy')}>{document.created_by_name}</InfoRow>
          <InfoRow label={t('erpDocs.documents.detail.createdAt')}>{formatDate(document.created_at)}</InfoRow>
          {document.approved_by_name && (
            <>
              <InfoRow label={t('erpDocs.documents.detail.approvedBy')}>{document.approved_by_name}</InfoRow>
              <InfoRow label={t('erpDocs.documents.detail.approvedAt')}>{document.approved_at ? formatDate(document.approved_at) : '-'}</InfoRow>
            </>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
