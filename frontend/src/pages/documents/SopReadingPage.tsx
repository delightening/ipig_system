/**
 * SOP 閱讀與簽閱：同仁看目前發行的版次、下載閱讀並簽閱。
 * 改版後要重新簽閱；改版期間仍顯示上一個已核准的版次。
 */
import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Download, Inbox, PenLine } from 'lucide-react'

import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { GuestHide } from '@/components/ui/guest-hide'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { PageHeader } from '@/components/ui/page-header'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { TableSkeleton } from '@/components/ui/table-skeleton'
import { toast } from '@/components/ui/use-toast'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import {
  acknowledgeDocument,
  documentVersionText,
  listReleasedDocuments,
  type ReleasedDocument,
} from '@/lib/api/controlledDocuments'
import { getApiErrorMessage } from '@/lib/apiError'
import { downloadFile } from '@/lib/download'
import { formatDate } from '@/lib/utils'

const COLUMN_COUNT = 7

interface RowProps {
  doc: ReleasedDocument
  isSigning: boolean
  onDownload: (doc: ReleasedDocument) => void
  onSign: (doc: ReleasedDocument) => void
}

function SopRow({ doc, isSigning, onDownload, onSign }: RowProps) {
  const { t } = useTranslation()
  return (
    <TableRow>
      <TableCell className="font-mono text-sm whitespace-nowrap">{doc.doc_number}</TableCell>
      <TableCell className="font-medium">{doc.title}</TableCell>
      <TableCell>{documentVersionText(doc.version, doc.version_label)}</TableCell>
      <TableCell className="text-muted-foreground">{doc.change_summary}</TableCell>
      <TableCell className="whitespace-nowrap">{doc.approved_at ? formatDate(doc.approved_at) : '—'}</TableCell>
      <TableCell className="whitespace-nowrap">
        {doc.my_acknowledged_at ? (
          <span className="flex items-center gap-1 text-sm">
            <CheckCircle2 className="h-3.5 w-3.5 text-status-success-text" />
            {formatDate(doc.my_acknowledged_at)}
          </span>
        ) : (
          t('adminGlp.sopReading.pending')
        )}
      </TableCell>
      <TableCell>
        {doc.has_file ? (
          <GuestHide>
            <div className="flex gap-1">
              <Button size="sm" variant="outline" onClick={() => onDownload(doc)}>
                <Download className="h-3.5 w-3.5 mr-1" />
                {t('adminGlp.sopReading.download')}
              </Button>
              {!doc.my_acknowledged_at && (
                <Button size="sm" onClick={() => onSign(doc)} disabled={isSigning}>
                  <PenLine className="h-3.5 w-3.5 mr-1" />
                  {t('adminGlp.sopReading.acknowledge')}
                </Button>
              )}
            </div>
          </GuestHide>
        ) : (
          <span className="text-sm text-muted-foreground">{t('adminGlp.sopReading.noFile')}</span>
        )}
      </TableCell>
    </TableRow>
  )
}

const canSign = (doc: ReleasedDocument) => doc.has_file && !doc.my_acknowledged_at

export function SopReadingPage() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const { dialogState, confirm } = useConfirmDialog()
  const [search, setSearch] = useState('')
  const [onlyPending, setOnlyPending] = useState(false)

  const { data: documents = [], isLoading } = useQuery({
    queryKey: ['released-documents'],
    queryFn: listReleasedDocuments,
  })
  const pendingCount = documents.filter(canSign).length

  const visible = useMemo(() => {
    const keyword = search.trim().toLowerCase()
    return documents.filter(
      (doc) =>
        (!onlyPending || !doc.my_acknowledged_at) &&
        `${doc.doc_number} ${doc.title}`.toLowerCase().includes(keyword),
    )
  }, [documents, search, onlyPending])

  const acknowledgeMutation = useMutation({
    mutationFn: acknowledgeDocument,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['released-documents'] })
      toast({ title: t('adminGlp.sopReading.toast.acknowledged') })
    },
    onError: (err: unknown) =>
      toast({ title: t('adminGlp.sopReading.toast.failed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  const handleDownload = async (doc: ReleasedDocument) => {
    try {
      await downloadFile(`/released-documents/${doc.id}/download`, doc.title)
    } catch {
      toast({ title: t('common.downloadFailed'), variant: 'destructive' })
    }
  }

  const handleSign = async (doc: ReleasedDocument) => {
    const confirmed = await confirm({
      title: t('adminGlp.sopReading.confirm.title', { name: doc.title }),
      description: t('adminGlp.sopReading.confirm.description', {
        number: doc.doc_number,
        version: documentVersionText(doc.version, doc.version_label),
      }),
      confirmLabel: t('adminGlp.sopReading.confirm.submit'),
    })
    if (confirmed) acknowledgeMutation.mutate(doc.id)
  }

  return (
    <div className="space-y-6">
      <PageHeader title={t('adminGlp.sopReading.title')} description={t('adminGlp.sopReading.subtitle')} />

      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center gap-4">
            <Input
              className="w-64"
              aria-label={t('adminGlp.sopReading.search')}
              placeholder={t('adminGlp.sopReading.search')}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            <div className="flex items-center gap-2">
              <Checkbox id="only-pending" checked={onlyPending} onCheckedChange={(v) => setOnlyPending(v === true)} />
              <Label htmlFor="only-pending">{t('adminGlp.sopReading.onlyPending')}</Label>
            </div>
            {documents.length > 0 && (
              <span className="text-sm text-muted-foreground">
                {pendingCount > 0
                  ? t('adminGlp.sopReading.pendingCount', { count: pendingCount })
                  : t('adminGlp.sopReading.allDone')}
              </span>
            )}
          </div>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{t('adminGlp.shared.documentNumber')}</TableHead>
                <TableHead>{t('adminGlp.shared.title')}</TableHead>
                <TableHead>{t('adminGlp.shared.version')}</TableHead>
                <TableHead>{t('adminGlp.sopReading.col.changeSummary')}</TableHead>
                <TableHead>{t('adminGlp.sopReading.col.releasedAt')}</TableHead>
                <TableHead>{t('adminGlp.sopReading.col.myStatus')}</TableHead>
                <TableHead>{t('common.actions')}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {isLoading ? (
                <TableRow><TableCell colSpan={COLUMN_COUNT} className="p-0"><TableSkeleton rows={8} cols={COLUMN_COUNT} /></TableCell></TableRow>
              ) : visible.length === 0 ? (
                <TableEmptyRow colSpan={COLUMN_COUNT} icon={Inbox} title={t('adminGlp.sopReading.empty')} />
              ) : (
                visible.map((doc) => (
                  <SopRow
                    key={doc.id}
                    doc={doc}
                    isSigning={acknowledgeMutation.isPending}
                    onDownload={handleDownload}
                    onSign={handleSign}
                  />
                ))
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <ConfirmDialog state={dialogState} />
    </div>
  )
}
