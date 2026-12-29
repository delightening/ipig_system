import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Check, ListTodo } from 'lucide-react'

import { completeProtocolFollowup, followupOverdueDays, getOpenProtocolFollowups } from '@/lib/api/protocolFollowups'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'
import { cn, formatDate } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { toast } from '@/components/ui/use-toast'

/** 負責人（SD）要更新的項目。後端只回給負責人與行政，其他人看不到這張卡片。 */
export function ProtocolFollowupsCard({ protocolId }: { protocolId: string }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const { data: items } = useQuery({
    queryKey: ['protocol-followups', protocolId],
    queryFn: () => getOpenProtocolFollowups(protocolId),
    staleTime: 30_000,
  })

  const completeMutation = useMutation({
    mutationFn: completeProtocolFollowup,
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('protocolPages.followups.completed') })
      queryClient.invalidateQueries({ queryKey: ['protocol-followups'] })
      queryClient.invalidateQueries({ queryKey: queryKeys.notifications.actionRequired })
      queryClient.invalidateQueries({ queryKey: queryKeys.notifications.actionRequiredCount })
    },
    onError: (error: unknown) =>
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('protocolPages.followups.completeFailed')),
        variant: 'destructive',
      }),
  })

  if (!items?.length) return null

  return (
    <Card className="border-status-warning-border">
      <CardHeader className="pb-3">
        <CardTitle className="flex items-center gap-2 text-base">
          <ListTodo className="h-4 w-4 text-status-warning-text" />
          {t('protocolPages.followups.cardTitle', { count: items.length })}
        </CardTitle>
        <CardDescription>{t('protocolPages.followups.cardDescription')}</CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="divide-y">
          {items.map((item) => (
            <li key={item.id} className="flex items-start justify-between gap-3 py-2">
              <div className="text-sm">
                <p className="whitespace-pre-wrap">{item.content}</p>
                <DueDate dueOn={item.due_on} />
              </div>
              <Button
                size="sm"
                variant="outline"
                className="shrink-0"
                disabled={completeMutation.isPending}
                onClick={() => completeMutation.mutate(item.id)}
              >
                <Check className="mr-1 h-4 w-4" />
                {t('protocolPages.followups.done')}
              </Button>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}

function DueDate({ dueOn }: { dueOn: string }) {
  const { t } = useTranslation()
  const days = followupOverdueDays(dueOn)
  return (
    <p className={cn('text-xs text-muted-foreground', days > 0 && 'font-medium text-status-error-text')}>
      {t('protocolPages.followups.due', { date: formatDate(dueOn) })}
      {days > 0 && ` · ${t('protocolPages.followups.overdue', { days })}`}
    </p>
  )
}
