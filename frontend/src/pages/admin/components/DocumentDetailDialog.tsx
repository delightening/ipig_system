import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Download } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { toast } from '@/components/ui/use-toast'
import {
  documentVersionText,
  getControlledDocument,
  type ControlledDocument,
  type ControlledDocumentDetail,
} from '@/lib/api/controlledDocuments'
import { downloadFile } from '@/lib/download'
import { formatDate, formatDateTime } from '@/lib/utils'

interface DocumentDetailDialogProps {
  document: ControlledDocument
  onClose: () => void
}

function RevisionTable({ detail }: { detail: ControlledDocumentDetail }) {
  const { t } = useTranslation()
  const download = async (version: number) => {
    try {
      await downloadFile(`/admin/documents/${detail.document.id}/revisions/${version}/download`, detail.document.title)
    } catch {
      toast({ title: t('common.downloadFailed'), variant: 'destructive' })
    }
  }
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t('adminGlp.shared.version')}</TableHead>
          <TableHead>{t('adminGlp.documentControl.detail.changeSummary')}</TableHead>
          <TableHead>{t('adminGlp.documentControl.detail.approvedAt')}</TableHead>
          <TableHead>{t('common.actions')}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {detail.revisions.map((rev) => (
          <TableRow key={rev.id}>
            <TableCell>{documentVersionText(rev.version, rev.version_label)}</TableCell>
            <TableCell>{rev.change_summary}</TableCell>
            <TableCell>{rev.approved_at ? formatDate(rev.approved_at) : '—'}</TableCell>
            <TableCell>
              {rev.file_path ? (
                <Button size="sm" variant="ghost" onClick={() => download(rev.version)}>
                  <Download className="h-3.5 w-3.5 mr-1" />
                  {t('adminGlp.documentControl.detail.download')}
                </Button>
              ) : '—'}
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}

function AcknowledgmentTable({ detail }: { detail: ControlledDocumentDetail }) {
  const { t } = useTranslation()
  if (detail.acknowledgments.length === 0) {
    return <p className="text-sm text-muted-foreground">{t('adminGlp.documentControl.detail.noAcknowledgments')}</p>
  }
  const labels = new Map(detail.revisions.map((rev) => [rev.version, rev.version_label]))
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t('adminGlp.documentControl.detail.person')}</TableHead>
          <TableHead>{t('adminGlp.shared.version')}</TableHead>
          <TableHead>{t('adminGlp.documentControl.detail.acknowledgedAt')}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {detail.acknowledgments.map((ack) => (
          <TableRow key={`${ack.user_id}-${ack.version_acknowledged}`}>
            <TableCell>{ack.user_name}</TableCell>
            <TableCell>{documentVersionText(ack.version_acknowledged, labels.get(ack.version_acknowledged))}</TableCell>
            <TableCell>{formatDateTime(ack.acknowledged_at)}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}

export function DocumentDetailDialog({ document, onClose }: DocumentDetailDialogProps) {
  const { t } = useTranslation()
  const { data: detail } = useQuery({
    queryKey: ['controlled-documents', 'detail', document.id],
    queryFn: () => getControlledDocument(document.id),
  })
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
      <DialogContent size="lg">
        <DialogHeader>
          <DialogTitle>
            {t('adminGlp.documentControl.detail.title', { number: document.doc_number, name: document.title })}
          </DialogTitle>
        </DialogHeader>
        {detail ? (
          <div className="space-y-6">
            {detail.document.description && <p className="text-sm whitespace-pre-wrap">{detail.document.description}</p>}
            <section className="space-y-2">
              <h3 className="font-medium">{t('adminGlp.documentControl.detail.revisions')}</h3>
              <RevisionTable detail={detail} />
            </section>
            <section className="space-y-2">
              <h3 className="font-medium">{t('adminGlp.documentControl.detail.acknowledgments')}</h3>
              <AcknowledgmentTable detail={detail} />
            </section>
          </div>
        ) : (
          <Skeleton variant="table" rows={4} />
        )}
      </DialogContent>
    </Dialog>
  )
}
