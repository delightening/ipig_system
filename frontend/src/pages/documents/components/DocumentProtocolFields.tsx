import { useTranslation } from 'react-i18next'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import type { DocumentForm } from '../hooks/useDocumentForm'
import { SelectEmpty, SelectLoading } from './SelectPlaceholders'

/** 銷貨類：直接選已核准計畫（計畫即客戶） */
export function SalesProtocolField({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const { formData, activeProtocols, loadingProtocols, handleProtocolSelect } = form
  return (
    <div className="space-y-2">
      <Label>{t('erpDocs.documents.form.salesProtocolRequired')}</Label>
      <Select
        value={formData.protocol_id || ''}
        onValueChange={handleProtocolSelect}
      >
        <SelectTrigger>
          <SelectValue placeholder={t('erpDocs.documents.form.selectSalesProtocol')} />
        </SelectTrigger>
        <SelectContent>
          {loadingProtocols ? (
            <SelectLoading />
          ) : activeProtocols && activeProtocols.length > 0 ? (
            activeProtocols.map((protocol) => (
              <SelectItem key={protocol.id} value={protocol.id}>
                {protocol.iacuc_no || protocol.protocol_no} - {protocol.title}
              </SelectItem>
            ))
          ) : (
            <SelectEmpty>{t('erpDocs.documents.form.noActiveProtocols')}</SelectEmpty>
          )}
        </SelectContent>
      </Select>
    </div>
  )
}

/** 採購類：選填 IACUC 費用歸屬計畫 */
export function CostProtocolField({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const { formData, activeProtocols, loadingProtocols, handleIacucNoSelect } = form
  return (
    <div className="space-y-2">
      <Label>{t('erpDocs.documents.form.costProtocol')}</Label>
      <Select
        value={formData.protocol_no || ''}
        onValueChange={handleIacucNoSelect}
      >
        <SelectTrigger>
          <SelectValue placeholder={t('erpDocs.documents.form.selectIacucNo')} />
        </SelectTrigger>
        <SelectContent>
          {loadingProtocols ? (
            <SelectLoading />
          ) : activeProtocols && activeProtocols.length > 0 ? (
            <>
              <SelectItem value="PUBLIC">
                {t('erpDocs.documents.form.publicOption')}
              </SelectItem>
              {activeProtocols.map((protocol) => (
                <SelectItem
                  key={protocol.iacuc_no}
                  value={protocol.iacuc_no || ''}
                >
                  {protocol.iacuc_no} - {protocol.title}
                </SelectItem>
              ))}
            </>
          ) : (
            <SelectEmpty>{t('erpDocs.documents.form.noProtocols')}</SelectEmpty>
          )}
        </SelectContent>
      </Select>
    </div>
  )
}
