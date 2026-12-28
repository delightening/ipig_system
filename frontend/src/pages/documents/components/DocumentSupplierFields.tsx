import React from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api from '@/lib/api'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import type { Document as ErpDocument } from '@/types/erp'
import type { DocumentForm } from '../hooks/useDocumentForm'
import { SelectEmpty, SelectLoading } from './SelectPlaceholders'

/** 採購類單據的供應商；入庫單另選來源採購單 */
export function DocumentSupplierFields({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const { formData, updateField, filteredPartners } = form

  const { data: allDocuments } = useQuery({
    queryKey: ['documents', { doc_type: 'PO', status: 'approved' }],
    queryFn: async () => {
      const response = await api.get('/documents?doc_type=PO&status=approved')
      return response.data || []
    },
    enabled: formData.doc_type === 'GRN',
    staleTime: 60000,
  })

  const availableSourcePos = React.useMemo(() => {
    if (!allDocuments || !formData.partner_id) return []
    return (allDocuments as ErpDocument[]).filter((d) => d.partner_id === formData.partner_id)
  }, [allDocuments, formData.partner_id])

  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="space-y-2">
        <Label>{t('erpDocs.documents.form.supplierRequired')}</Label>
        <Select
          value={formData.partner_id}
          onValueChange={(v) => {
            updateField('partner_id', v)
            if (formData.doc_type === 'GRN') {
              updateField('source_doc_id', '')
            }
          }}
        >
          <SelectTrigger>
            <SelectValue placeholder={t('erpDocs.documents.form.selectSupplier')} />
          </SelectTrigger>
          <SelectContent>
            {!filteredPartners ? (
              <SelectLoading />
            ) : filteredPartners.length === 0 ? (
              <SelectEmpty>{t('erpDocs.documents.form.noSuppliers')}</SelectEmpty>
            ) : (
              filteredPartners.map((partner) => (
                <SelectItem key={partner.id} value={partner.id}>
                  {partner.name}
                </SelectItem>
              ))
            )}
          </SelectContent>
        </Select>
      </div>

      {formData.doc_type === 'GRN' && (
        <div className="space-y-2">
          <Label>{t('erpDocs.documents.form.sourcePoRequired')}</Label>
          <Select
            value={formData.source_doc_id || ''}
            onValueChange={(v) => updateField('source_doc_id', v)}
            disabled={!formData.partner_id}
          >
            <SelectTrigger>
              <SelectValue placeholder={formData.partner_id ? t('erpDocs.documents.form.selectPo') : t('erpDocs.documents.form.selectSupplierFirst')} />
            </SelectTrigger>
            <SelectContent>
              {availableSourcePos.length === 0 ? (
                <SelectEmpty>{t('erpDocs.documents.form.noPos')}</SelectEmpty>
              ) : (
                availableSourcePos.map((doc) => (
                  <SelectItem key={doc.id} value={doc.id}>
                    {doc.doc_no} ({doc.doc_date})
                  </SelectItem>
                ))
              )}
            </SelectContent>
          </Select>
        </div>
      )}
    </div>
  )
}
