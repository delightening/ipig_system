import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { UserCheck, UserCog, Loader2, X } from 'lucide-react'

import api from '@/lib/api'
import { authorizePiDelegate, revokePiDelegate } from '@/lib/api/protocol'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Badge } from '@/components/ui/badge'
import {
  Select, SelectTrigger, SelectValue, SelectContent, SelectItem,
} from '@/components/ui/select'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import { formatDate } from '@/lib/utils'
import { queryKeys } from '@/lib/queryKeys'
import { hasAdminRole } from '@/lib/authRoles'
import { useAuthUser } from '@/stores/auth'
import { userLabel, type UserOption } from './import-review/users'
import type { ProtocolResponse } from '@/types'

interface Props {
  protocolId: string
}

/**
 * 本地日曆日的 `yyyy-MM-dd`，供 `<input type="date">` 的 `min` 使用。
 *
 * 不能用 `toISOString().slice(0, 10)`——那是 UTC 日期。台灣是 UTC+8，本地
 * 00:00–08:00 之間 UTC 還停在昨天，`min` 會鬆掉一天讓使用者選得到已過期的日期
 * （後端會擋，但使用者要按下去才知道）。負時區則相反，會把今天鎖掉。
 */
function localCalendarToday(): string {
  const d = new Date()
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
}

/**
 * PI 代理授權卡片：外部 PI（尚未開通系統帳號）計畫，由計劃負責人（SD）核准
 * 一位代理人，代替 PI 簽署結案 / 安樂死核准 / 修正案等動作，並留有核可證據
 * （見 backend/src/services/protocol/pi_delegate.rs）。
 *
 * 只有 PI 沒有帳號（pi_is_external）或帳號尚未啟用（pi_activation_pending）時才顯示；
 * PI 能自己登入就由本人處理。
 * 核准/撤銷的實際授權判斷在後端；這裡的顯示 gating 只是方便使用者，不是安全邊界。
 */
export function PiDelegateCard({ protocolId }: Props) {
  const { t } = useTranslation()
  const qc = useQueryClient()
  const user = useAuthUser()
  const [selectedDelegate, setSelectedDelegate] = useState('')
  // 到期日（`<input type="date">` 的 yyyy-MM-dd）；空字串 = 不設期限。
  const [expiresOn, setExpiresOn] = useState('')

  const { data: protocolResponse } = useQuery({
    queryKey: queryKeys.protocols.detail(protocolId),
    queryFn: async () => (await api.get<ProtocolResponse>(`/protocols/${protocolId}`)).data,
  })

  const isStudyDirector = !!user?.id && protocolResponse?.protocol.study_director_user_id === user.id
  const hasEscalationPrivilege = hasAdminRole(user?.roles) || (user?.roles?.includes('IACUC_STAFF') ?? false)
  // 顯示表單的門檻取寬鬆的一邊（SD 或執秘/admin 皆可能被後端放行，實際規則
  // 依「核准他人 vs 核准 SD 自己」而異，見 pi_delegate.rs）；真正把關在後端。
  const canManage = isStudyDirector || hasEscalationPrivilege

  const { data: candidates } = useQuery({
    queryKey: ['protocols', 'assignable-users'],
    queryFn: async () => (await api.get<UserOption[]>('/protocols/assignable-users')).data,
    enabled: canManage,
  })

  const authorizeMutation = useMutation({
    mutationFn: (delegateUserId: string) =>
      authorizePiDelegate(
        protocolId,
        delegateUserId,
        undefined,
        // 日期選到當天，語意是「那天結束前都有效」，所以送當天的 23:59:59 而不是 00:00。
        // 送 00:00 會讓「有效到今天」的授權在使用者按下去的當下就已經過期。
        expiresOn ? new Date(`${expiresOn}T23:59:59`).toISOString() : undefined
      ),
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('protocols.piDelegate.authorizeSuccess') })
      qc.invalidateQueries({ queryKey: queryKeys.protocols.detail(protocolId) })
      setSelectedDelegate('')
      setExpiresOn('')
    },
    onError: (e) => toast({
      title: t('common.error'),
      description: getApiErrorMessage(e, t('protocols.piDelegate.authorizeFailed')),
      variant: 'destructive',
    }),
  })

  const revokeMutation = useMutation({
    mutationFn: () => revokePiDelegate(protocolId),
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('protocols.piDelegate.revokeSuccess') })
      qc.invalidateQueries({ queryKey: queryKeys.protocols.detail(protocolId) })
    },
    onError: (e) => toast({
      title: t('common.error'),
      description: getApiErrorMessage(e, t('protocols.piDelegate.revokeFailed')),
      variant: 'destructive',
    }),
  })

  if (!protocolResponse?.protocol.pi_is_external && !protocolResponse?.pi_activation_pending) return null

  const delegate = protocolResponse.pi_delegate

  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="text-base flex items-center gap-2">
          <UserCog className="h-4 w-4" />
          {t('protocols.piDelegate.title')}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3">
        <p className="text-sm text-muted-foreground">
          {t('protocols.piDelegate.description')}
        </p>

        {delegate ? (
          <div className="flex items-center justify-between gap-3 rounded border bg-muted/30 px-3 py-2">
            <div className="flex items-center gap-2 text-sm">
              <UserCheck className="h-4 w-4 text-status-success-text" />
              <span>
                {t('protocols.piDelegate.currentLabel')}
                <span className="font-medium">{delegate.delegate_name}</span>
                {protocolResponse.is_pi_delegate && (
                  <Badge variant="outline" className="ml-2">
                    {t('protocols.piDelegate.actingBadge')}
                  </Badge>
                )}
              </span>
              <span className="text-muted-foreground">
                {t('protocols.piDelegate.authorizedBy', {
                  name: delegate.authorized_by_name,
                  date: formatDate(delegate.authorized_at),
                })}
              </span>
              <span className="text-muted-foreground">
                {delegate.expires_at
                  ? t('protocols.piDelegate.validUntil', {
                      date: formatDate(delegate.expires_at),
                    })
                  : t('protocols.piDelegate.noExpiry')}
              </span>
            </div>
            {canManage && (
              <Button
                size="sm"
                variant="outline"
                onClick={() => revokeMutation.mutate()}
                disabled={revokeMutation.isPending}
              >
                {revokeMutation.isPending
                  ? <Loader2 className="h-4 w-4 mr-2 animate-spin" />
                  : <X className="h-4 w-4 mr-2" />}
                {t('protocols.piDelegate.revoke')}
              </Button>
            )}
          </div>
        ) : (
          <div className="text-sm text-status-warning-text">
            {t('protocols.piDelegate.none')}
          </div>
        )}

        {canManage && !delegate && (
          <div className="flex items-center gap-2">
            <Select value={selectedDelegate} onValueChange={setSelectedDelegate}>
              <SelectTrigger className="max-w-xs">
                <SelectValue placeholder={t('protocols.piDelegate.selectPlaceholder')} />
              </SelectTrigger>
              <SelectContent>
                {candidates?.map((c) => (
                  <SelectItem key={c.id} value={c.id}>{userLabel(c)}</SelectItem>
                ))}
              </SelectContent>
            </Select>
            <label className="flex items-center gap-1 text-sm text-muted-foreground">
              {t('protocols.piDelegate.expiresLabel')}
              <input
                type="date"
                className="rounded border bg-background px-2 py-1 text-sm"
                value={expiresOn}
                min={localCalendarToday()}
                onChange={(e) => setExpiresOn(e.target.value)}
                aria-label={t('protocols.piDelegate.expiresLabel')}
              />
            </label>
            <Button
              size="sm"
              disabled={!selectedDelegate || authorizeMutation.isPending}
              onClick={() => authorizeMutation.mutate(selectedDelegate)}
            >
              {authorizeMutation.isPending && <Loader2 className="h-4 w-4 mr-2 animate-spin" />}
              {t('protocols.piDelegate.authorize')}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
