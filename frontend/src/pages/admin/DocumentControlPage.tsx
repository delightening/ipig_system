import { useState } from 'react'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { useAuthHasPermission } from '@/stores/auth'
import {
  listControlledDocuments,
  approveControlledDocument,
  updateControlledDocument,
  documentVersionText,
  type ControlledDocument,
} from '@/lib/api/controlledDocuments'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from '@/components/ui/table'
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from '@/components/ui/select'
import { Badge } from '@/components/ui/badge'
import { TableSkeleton } from '@/components/ui/table-skeleton'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { Plus, FileCheck, Inbox, Send } from 'lucide-react'
import { toast } from '@/components/ui/use-toast'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { getApiErrorMessage } from '@/lib/apiError'

import { DocumentDetailDialog } from './components/DocumentDetailDialog'
import { DocumentFormDialog } from './components/DocumentFormDialog'
import { DocumentReviseDialog } from './components/DocumentReviseDialog'
import { PasswordSignDialog } from './components/PasswordSignDialog'
import { DOC_TYPES, STATUS_LABEL_KEYS, STATUS_VARIANTS } from './constants/documentControl'

const COLUMN_COUNT = 9

type DocumentAction = 'details' | 'edit' | 'submit' | 'approve' | 'returnToDraft' | 'revise' | 'obsolete'

const ACTION_LABEL_KEYS: Record<DocumentAction, string> = {
  details: 'adminGlp.documentControl.action.details',
  edit: 'common.edit',
  submit: 'adminGlp.shared.submitForReview',
  approve: 'adminGlp.shared.approve',
  returnToDraft: 'adminGlp.documentControl.action.returnToDraft',
  revise: 'adminGlp.documentControl.action.revise',
  obsolete: 'adminGlp.documentControl.action.obsolete',
}

function availableActions(doc: ControlledDocument, canManage: boolean, canApprove: boolean): DocumentAction[] {
  const actions: DocumentAction[] = []
  const released = doc.released_version !== null && doc.released_version === doc.current_version
  if (canManage && doc.status === 'draft') actions.push('submit')
  if (canApprove && doc.status === 'under_review') actions.push('approve')
  if (canManage && doc.status === 'under_review') actions.push('returnToDraft')
  if (canManage && released && doc.status !== 'obsolete') actions.push('revise')
  actions.push('details')
  if (canManage && doc.status !== 'obsolete') actions.push('edit', 'obsolete')
  return actions
}

interface DocumentRowProps {
  doc: ControlledDocument
  actions: DocumentAction[]
  isPending: boolean
  onAction: (action: DocumentAction, doc: ControlledDocument) => void
}

function DocumentRow({ doc, actions, isPending, onAction }: DocumentRowProps) {
  const { t } = useTranslation()
  const docType = DOC_TYPES.find((d) => d.value === doc.doc_type)
  const current = documentVersionText(doc.current_version, doc.version_label)
  const editing = doc.status === 'draft' || doc.status === 'under_review'
  return (
    <TableRow>
      <TableCell className="font-mono text-sm whitespace-nowrap">{doc.doc_number}</TableCell>
      <TableCell className="font-medium">{doc.title}</TableCell>
      <TableCell>{docType ? t(docType.labelKey) : doc.doc_type}</TableCell>
      <TableCell>{editing ? t('adminGlp.documentControl.editingVersion', { version: current }) : current}</TableCell>
      <TableCell>
        {doc.released_version != null && doc.status !== 'obsolete'
          ? documentVersionText(doc.released_version, doc.released_version_label)
          : t('adminGlp.documentControl.notReleased')}
      </TableCell>
      <TableCell>{t('adminGlp.documentControl.ackPeople', { count: doc.ack_count })}</TableCell>
      <TableCell>
        <Badge variant={STATUS_VARIANTS[doc.status] ?? 'secondary'}>
          {STATUS_LABEL_KEYS[doc.status] ? t(STATUS_LABEL_KEYS[doc.status]) : doc.status}
        </Badge>
      </TableCell>
      <TableCell>{doc.owner_name ?? '-'}</TableCell>
      <TableCell>
        <div className="flex flex-wrap gap-1">
          {actions.map((action) => (
            <Button
              key={action}
              size="sm"
              variant={action === 'submit' || action === 'approve' ? 'outline' : 'ghost'}
              onClick={() => onAction(action, doc)}
              disabled={isPending}
            >
              {action === 'submit' && <Send className="h-3 w-3 mr-1" />}
              {action === 'approve' && <FileCheck className="h-3 w-3 mr-1" />}
              {t(ACTION_LABEL_KEYS[action])}
            </Button>
          ))}
        </div>
      </TableCell>
    </TableRow>
  )
}

function DocumentTable({ documents, isLoading, renderRow }: {
  documents: ControlledDocument[]
  isLoading: boolean
  renderRow: (doc: ControlledDocument) => React.ReactNode
}) {
  const { t } = useTranslation()
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>{t('adminGlp.shared.documentNumber')}</TableHead>
          <TableHead>{t('adminGlp.shared.title')}</TableHead>
          <TableHead>{t('adminGlp.shared.type')}</TableHead>
          <TableHead>{t('adminGlp.shared.version')}</TableHead>
          <TableHead>{t('adminGlp.documentControl.col.releasedVersion')}</TableHead>
          <TableHead>{t('adminGlp.documentControl.col.acknowledged')}</TableHead>
          <TableHead>{t('adminGlp.shared.status')}</TableHead>
          <TableHead>{t('adminGlp.shared.owner')}</TableHead>
          <TableHead>{t('common.actions')}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {isLoading ? (
          <TableRow><TableCell colSpan={COLUMN_COUNT} className="p-0"><TableSkeleton rows={8} cols={COLUMN_COUNT} /></TableCell></TableRow>
        ) : documents.length === 0 ? (
          <TableEmptyRow colSpan={COLUMN_COUNT} icon={Inbox} title={t('adminGlp.documentControl.empty')} />
        ) : (
          documents.map(renderRow)
        )}
      </TableBody>
    </Table>
  )
}

/** 開啟中的對話框與其對象；一次只會開一個 */
type OpenDialog =
  | { kind: 'create' }
  | { kind: 'edit' | 'details' | 'approve' | 'revise'; doc: ControlledDocument }

export function DocumentControlPage() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const hasPermission = useAuthHasPermission()
  const canManage = hasPermission('dms.document.manage')
  const canApprove = hasPermission('dms.document.approve')
  const { dialogState, confirm } = useConfirmDialog()

  const [filterType, setFilterType] = useState<string>('')
  const [filterStatus, setFilterStatus] = useState<string>('')
  const [dialog, setDialog] = useState<OpenDialog | null>(null)
  const closeDialog = () => setDialog(null)

  const { data: documents = [], isLoading } = useQuery({
    queryKey: ['controlled-documents', filterType, filterStatus],
    queryFn: () =>
      listControlledDocuments({
        doc_type: filterType || undefined,
        status: filterStatus || undefined,
      }),
  })

  const refresh = () => {
    queryClient.invalidateQueries({ queryKey: ['controlled-documents'] })
    queryClient.invalidateQueries({ queryKey: ['released-documents'] })
  }

  const statusMutation = useMutation({
    mutationFn: ({ id, status }: { id: string; status: string; doneKey: string }) =>
      updateControlledDocument(id, { status }),
    onSuccess: (_data, { doneKey }) => {
      refresh()
      toast({ title: t(doneKey) })
    },
    onError: (err: unknown) => toast({ title: t('adminGlp.shared.saveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  const approveMutation = useMutation({
    mutationFn: ({ id, password }: { id: string; password: string }) =>
      approveControlledDocument(id, { password }),
    onSuccess: () => {
      closeDialog()
      refresh()
      toast({ title: t('adminGlp.documentControl.toast.approved') })
    },
    onError: (err: unknown) => toast({ title: t('adminGlp.shared.approveFailed'), description: getApiErrorMessage(err), variant: 'destructive' }),
  })

  const makeObsolete = async (doc: ControlledDocument) => {
    const confirmed = await confirm({
      title: t('adminGlp.documentControl.obsoleteConfirm.title'),
      description: t('adminGlp.documentControl.obsoleteConfirm.description', { name: doc.title }),
      variant: 'destructive',
      confirmLabel: t('adminGlp.documentControl.action.obsolete'),
    })
    if (confirmed) {
      statusMutation.mutate({ id: doc.id, status: 'obsolete', doneKey: 'adminGlp.documentControl.toast.obsoleted' })
    }
  }

  const handleAction = (action: DocumentAction, doc: ControlledDocument) => {
    switch (action) {
      case 'submit':
        return statusMutation.mutate({ id: doc.id, status: 'under_review', doneKey: 'adminGlp.shared.submitted' })
      case 'returnToDraft':
        return statusMutation.mutate({ id: doc.id, status: 'draft', doneKey: 'adminGlp.shared.saved' })
      case 'obsolete':
        return void makeObsolete(doc)
      default:
        return setDialog({ kind: action, doc })
    }
  }

  const approveTarget = dialog?.kind === 'approve' ? dialog.doc : null

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">{t('adminGlp.documentControl.title')}</h1>
          <p className="text-muted-foreground">{t('adminGlp.documentControl.subtitle')}</p>
        </div>
        {canManage && (
          <Button onClick={() => setDialog({ kind: 'create' })}>
            <Plus className="mr-2 h-4 w-4" />
            {t('adminGlp.documentControl.create')}
          </Button>
        )}
      </div>

      <Card>
        <CardHeader>
          <div className="flex gap-4">
            <Select value={filterType} onValueChange={setFilterType}>
              <SelectTrigger className="w-[180px]">
                <SelectValue placeholder={t('adminGlp.shared.allTypes')} />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="">{t('adminGlp.shared.allTypes')}</SelectItem>
                {DOC_TYPES.map((dt) => (
                  <SelectItem key={dt.value} value={dt.value}>{t(dt.labelKey)}</SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Select value={filterStatus} onValueChange={setFilterStatus}>
              <SelectTrigger className="w-[180px]">
                <SelectValue placeholder={t('adminGlp.shared.allStatuses')} />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="">{t('adminGlp.shared.allStatuses')}</SelectItem>
                {Object.entries(STATUS_LABEL_KEYS).map(([status, labelKey]) => (
                  <SelectItem key={status} value={status}>{t(labelKey)}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </CardHeader>
        <CardContent>
          <DocumentTable
            documents={documents}
            isLoading={isLoading}
            renderRow={(doc) => (
              <DocumentRow
                key={doc.id}
                doc={doc}
                actions={availableActions(doc, canManage, canApprove)}
                isPending={statusMutation.isPending}
                onAction={handleAction}
              />
            )}
          />
        </CardContent>
      </Card>

      {dialog?.kind === 'create' && <DocumentFormDialog document={null} onClose={closeDialog} />}
      {dialog?.kind === 'edit' && <DocumentFormDialog document={dialog.doc} onClose={closeDialog} />}
      {dialog?.kind === 'revise' && <DocumentReviseDialog document={dialog.doc} onClose={closeDialog} />}
      {dialog?.kind === 'details' && <DocumentDetailDialog document={dialog.doc} onClose={closeDialog} />}
      <ConfirmDialog state={dialogState} />
      <PasswordSignDialog
        open={approveTarget !== null}
        onClose={closeDialog}
        title={t('adminGlp.documentControl.sign.title')}
        description={t('adminGlp.documentControl.sign.description', { name: approveTarget?.title ?? '' })}
        isPending={approveMutation.isPending}
        onSign={(password) => approveTarget && approveMutation.mutate({ id: approveTarget.id, password })}
      />
    </div>
  )
}
