import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router-dom'
import { Inbox, Send } from 'lucide-react'

import {
  createProtocolFollowups,
  followupOverdueDays,
  listProtocolFollowups,
  parseFollowupLines,
  type FollowupResult,
} from '@/lib/api/protocolFollowups'
import { getApiErrorMessage } from '@/lib/apiError'
import { taipeiDayKey } from '@/lib/waitingDays'
import { formatDate } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { TableSkeleton } from '@/components/ui/table-skeleton'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/use-toast'

/** 行政交代各計畫負責人要更新的內容：貼上清單，一行一個計畫，送出後進負責人的待處理。 */
export function ProtocolFollowupsTab() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [text, setText] = useState('')
  const [dueOn, setDueOn] = useState('')
  const [results, setResults] = useState<FollowupResult[]>([])
  const { items, invalid } = parseFollowupLines(text)

  const { data: followups, isLoading } = useQuery({
    queryKey: ['protocol-followups', 'all'],
    queryFn: listProtocolFollowups,
    staleTime: 30_000,
  })

  const createMutation = useMutation({
    mutationFn: createProtocolFollowups,
    onSuccess: (data) => {
      setResults(data)
      setText('')
      queryClient.invalidateQueries({ queryKey: ['protocol-followups'] })
    },
    onError: (error: unknown) =>
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('protocolPages.followups.createFailed')),
        variant: 'destructive',
      }),
  })

  const created = results.filter((r) => r.outcome === 'created')
  const skipped = results.filter((r) => r.outcome !== 'created')

  return (
    <div className="space-y-4">
      <div className="space-y-2 rounded-lg border bg-card p-4">
        <Label htmlFor="followup-lines">{t('protocolPages.followups.inputLabel')}</Label>
        <p className="text-sm text-muted-foreground">{t('protocolPages.followups.inputHint')}</p>
        <Textarea
          id="followup-lines"
          rows={6}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t('protocolPages.followups.placeholder')}
        />
        <div className="space-y-2">
          <Label htmlFor="followup-due">{t('protocolPages.followups.dueLabel')}</Label>
          <Input
            id="followup-due"
            type="date"
            className="w-44"
            min={taipeiDayKey(new Date())}
            value={dueOn}
            onChange={(e) => setDueOn(e.target.value)}
          />
        </div>
        {invalid.length > 0 && (
          <div className="text-sm text-status-error-text">
            <p>{t('protocolPages.followups.invalidLines')}</p>
            <ul className="list-disc pl-5">
              {invalid.map((line, i) => <li key={i}>{line}</li>)}
            </ul>
          </div>
        )}
        <Button
          disabled={!dueOn || items.length === 0 || invalid.length > 0 || createMutation.isPending}
          onClick={() => createMutation.mutate({ due_on: dueOn, items })}
        >
          <Send className="mr-1 h-4 w-4" />
          {t('protocolPages.followups.send', { count: items.length })}
        </Button>
        {results.length > 0 && (
          <div role="status" className="text-sm">
            <p>{t('protocolPages.followups.createdSummary', { count: created.length })}</p>
            {skipped.length > 0 && (
              <ul className="list-disc pl-5 text-status-warning-text">
                {skipped.map((r, i) => (
                  <li key={i}>{r.iacuc_no}：{t(`protocolPages.followups.outcome.${r.outcome}`)}</li>
                ))}
              </ul>
            )}
          </div>
        )}
      </div>

      <div className="overflow-hidden rounded-lg border bg-card">
        <Table>
          <TableHeader>
            <TableRow className="bg-muted/50 hover:bg-muted/50">
              <TableHead>{t('protocolPages.followups.columns.protocol')}</TableHead>
              <TableHead>{t('protocolPages.followups.columns.director')}</TableHead>
              <TableHead>{t('protocolPages.followups.columns.content')}</TableHead>
              <TableHead>{t('protocolPages.followups.columns.createdAt')}</TableHead>
              <TableHead>{t('protocolPages.followups.columns.dueOn')}</TableHead>
              <TableHead>{t('protocolPages.followups.columns.status')}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {isLoading ? (
              <TableRow>
                <TableCell colSpan={6} className="p-0"><TableSkeleton rows={5} cols={6} /></TableCell>
              </TableRow>
            ) : followups?.length ? (
              followups.map((f) => (
                <TableRow key={f.id}>
                  <TableCell className="font-mono">
                    <Link to={`/protocols/${f.protocol_id}`} className="hover:underline">{f.iacuc_no ?? '-'}</Link>
                  </TableCell>
                  <TableCell>{f.director_name ?? '-'}</TableCell>
                  <TableCell className="whitespace-normal break-words">{f.content}</TableCell>
                  <TableCell>{formatDate(f.created_at)}</TableCell>
                  <TableCell>{formatDate(f.due_on)}</TableCell>
                  <TableCell>
                    {f.completed_at
                      ? t('protocolPages.followups.completedBy', {
                          name: f.completed_by_name ?? '-',
                          date: formatDate(f.completed_at),
                        })
                      : followupOverdueDays(f.due_on) > 0
                        ? <span className="font-medium text-status-error-text">{t('protocolPages.followups.overdue', { days: followupOverdueDays(f.due_on) })}</span>
                        : <span className="text-status-warning-text">{t('protocolPages.followups.open')}</span>}
                  </TableCell>
                </TableRow>
              ))
            ) : (
              <TableEmptyRow colSpan={6} icon={Inbox} title={t('protocolPages.followups.empty')} />
            )}
          </TableBody>
        </Table>
      </div>
    </div>
  )
}
