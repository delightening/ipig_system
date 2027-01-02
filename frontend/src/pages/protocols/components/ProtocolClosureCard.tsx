import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { CheckCircle2, FileCheck, PenLine } from 'lucide-react'

import {
  signatureApi,
  type ClosureSide,
  type ClosureSignature,
  type Protocol,
  type SignRecordRequest,
} from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { GuestHide } from '@/components/ui/guest-hide'
import { PasswordSignatureForm } from '@/components/ui/password-signature-form'
import { toast } from '@/components/ui/use-toast'
import { LoadErrorNotice } from '@/components/ui/load-error'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'
import { uiLocale } from '@/lib/utils'

interface Props {
  protocol: Protocol
}

/**
 * 結案雙簽卡片：PI 與計劃負責人（SD）各簽一次，兩簽齊備後端自動結案。
 *
 * 只在「已核准、且補登已完成」時顯示——其他情況後端一律不收結案簽章。
 * 誰能簽由後端回傳的 `can_sign_*` 決定，前端不自行推算。
 */
export function ProtocolClosureCard({ protocol }: Props) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [signingSide, setSigningSide] = useState<ClosureSide | null>(null)

  const isClosable =
    (protocol.status === 'APPROVED' || protocol.status === 'APPROVED_WITH_CONDITIONS')
    && !protocol.import_pending

  const { data: closure, isLoadingError, refetch } = useQuery({
    queryKey: queryKeys.signatures.protocolClosure(protocol.id),
    queryFn: async () => (await signatureApi.getProtocolClosureStatus(protocol.id)).data,
    enabled: isClosable,
  })

  const signMutation = useMutation({
    mutationFn: ({ side, payload }: { side: ClosureSide; payload: SignRecordRequest }) =>
      signatureApi.signProtocolClosure(protocol.id, side, payload),
    onSuccess: (response) => {
      toast({
        title: t('common.success'),
        description: response.data.status === 'CLOSED'
          ? t('protocols.closure.closed')
          : t('protocols.closure.signed'),
      })
      setSigningSide(null)
      queryClient.invalidateQueries({ queryKey: queryKeys.signatures.protocolClosure(protocol.id) })
      queryClient.invalidateQueries({ queryKey: queryKeys.protocols.detail(protocol.id) })
      queryClient.invalidateQueries({ queryKey: queryKeys.protocols.statusHistory(protocol.id) })
      queryClient.invalidateQueries({ queryKey: queryKeys.myProjects.all })
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('signature.signFailed')),
        variant: 'destructive',
      })
    },
  })

  if (!isClosable) return null
  if (isLoadingError) return <LoadErrorNotice message={t('protocols.closure.loadFailed')} onRetry={refetch} />
  if (!closure) return null

  const sides: { side: ClosureSide; signature: ClosureSignature | null; canSign: boolean }[] = [
    { side: 'pi', signature: closure.pi, canSign: closure.can_sign_pi },
    { side: 'sd', signature: closure.sd, canSign: closure.can_sign_sd },
  ]

  return (
    <Card id="protocol-closure">
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-lg">
          <FileCheck className="h-5 w-5" />
          {t('protocols.closure.title')}
        </CardTitle>
        <CardDescription>{t('protocols.closure.description')}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        {sides.map(({ side, signature, canSign }) => (
          <div key={side} className="space-y-3 rounded-lg border p-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <p className="font-medium">{t(`protocols.closure.${side}`)}</p>
                <p className="text-sm text-muted-foreground">
                  {signature
                    ? t('signature.signedBy', {
                        name: signature.signer_name || '—',
                        date: new Date(signature.signed_at).toLocaleString(uiLocale(), { timeZone: 'Asia/Taipei' }),
                      })
                    : t('signature.notSigned')}
                </p>
              </div>
              {signature && <CheckCircle2 className="h-5 w-5 text-status-success-text" />}
              {canSign && signingSide !== side && (
                <GuestHide>
                  <Button size="sm" onClick={() => setSigningSide(side)}>
                    <PenLine className="mr-2 h-4 w-4" />
                    {t('protocols.closure.sign')}
                  </Button>
                </GuestHide>
              )}
            </div>
            {canSign && signingSide === side && (
              <PasswordSignatureForm
                onSign={(payload) => signMutation.mutate({ side, payload })}
                onCancel={() => setSigningSide(null)}
                isPending={signMutation.isPending}
              />
            )}
          </div>
        ))}
      </CardContent>
    </Card>
  )
}
