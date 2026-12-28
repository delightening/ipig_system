import { Trans, useTranslation } from 'react-i18next'
import { AlertTriangle } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import type { DocumentForm } from '../hooks/useDocumentForm'

/** 領用的批號是為別的計畫採購時的提醒；只提醒，不阻擋 */
export function IacucWarningDialog({ form }: { form: DocumentForm }) {
  const { t } = useTranslation()
  const { formData, activeProtocols, showIacucWarning, setShowIacucWarning, iacucWarningData } = form
  return (
    <Dialog open={showIacucWarning} onOpenChange={setShowIacucWarning}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="h-5 w-5 text-status-warning-solid" />
            {t('erpDocs.documents.form.iacucWarning.title')}
          </DialogTitle>
          <DialogDescription>
            <Trans
              i18nKey="erpDocs.documents.form.iacucWarning.description"
              values={{
                batchNo: iacucWarningData?.batch_no ?? '',
                sourceIacuc: iacucWarningData?.source_iacuc ?? '',
                currentProtocol: formData.protocol_id
                  ? activeProtocols?.find((p) => p.id === formData.protocol_id)?.iacuc_no
                    || activeProtocols?.find((p) => p.id === formData.protocol_id)?.protocol_no
                    || formData.protocol_id
                  : t('erpDocs.shared.unspecified'),
              }}
              components={{
                hl: <span className="font-bold text-primary" />,
                cur: <span className="font-bold text-destructive" />,
              }}
            />
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" onClick={() => setShowIacucWarning(false)}>
            {t('erpDocs.documents.form.iacucWarning.goBack')}
          </Button>
          <Button onClick={() => setShowIacucWarning(false)}>
            {t('erpDocs.documents.form.iacucWarning.continue')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
