import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2, UserCog } from 'lucide-react'

import api, { type Protocol } from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { SearchableSelect } from '@/components/ui/searchable-select'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthIsAdmin, useAuthUser } from '@/stores/auth'
import { isStaff, userLabel, type UserOption } from './import-review/users'

/**
 * 補指派計劃負責人（SD）。
 *
 * 進入審查與結案都需要 SD，但送審後計畫內容已鎖定、進不了編輯頁，漏指派的計畫就沒有地方補。
 * 只在「尚未指派、計畫未結束」時對執行秘書／管理員顯示。
 */
export function AssignStudyDirectorCard({ protocol }: { protocol: Protocol }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const user = useAuthUser()
  const isAdmin = useAuthIsAdmin()
  const [sdUserId, setSdUserId] = useState('')

  const visible = (isAdmin || (user?.roles?.includes('IACUC_STAFF') ?? false))
    && !protocol.study_director_user_id
    && !['REJECTED', 'CLOSED', 'DELETED'].includes(protocol.status)

  const { data: users = [], isLoading } = useQuery({
    queryKey: ['protocols', 'assignable-users'],
    queryFn: async () => (await api.get<UserOption[]>('/protocols/assignable-users')).data,
    enabled: visible,
  })

  const assignMutation = useMutation({
    mutationFn: async () =>
      api.put(`/protocols/${protocol.id}`, {
        study_director_user_id: sdUserId,
        version: protocol.version,
      }),
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('protocols.assignSd.success') })
      queryClient.invalidateQueries({ queryKey: queryKeys.protocols.detail(protocol.id) })
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('protocols.assignSd.failed')),
        variant: 'destructive',
      })
    },
  })

  if (!visible) return null

  const options = users.filter(isStaff).map((u) => ({ value: u.id, label: userLabel(u) }))

  return (
    <Card className="border-status-warning-border">
      <CardHeader className="pb-3">
        <CardTitle className="text-lg flex items-center gap-2">
          <UserCog className="h-5 w-5" />
          {t('protocols.assignSd.title')}
        </CardTitle>
        <CardDescription>{t('protocols.assignSd.description')}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 sm:flex-row">
        <div className="flex-1">
          <SearchableSelect
            options={options}
            value={sdUserId}
            onValueChange={setSdUserId}
            placeholder={t('protocols.assignSd.placeholder')}
            disabled={isLoading || assignMutation.isPending}
          />
        </div>
        <Button
          onClick={() => assignMutation.mutate()}
          disabled={!sdUserId || assignMutation.isPending}
        >
          {assignMutation.isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
          {t('protocols.assignSd.assign')}
        </Button>
      </CardContent>
    </Card>
  )
}
