import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router-dom'

import { toast } from '@/components/ui/use-toast'
import { useInvalidateAmendment } from '@/hooks/useInvalidateAmendment'
import { amendmentApi } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'
import type { ApplyAmendmentRequest } from '@/types/amendment'

/**
 * 計畫書編輯頁的「套用變更」模式：網址帶 `?applyAmendment=<id>` 時，
 * 儲存改為把內容套用成新版本，而不是存草稿。
 */
export function useApplyAmendment(
  amendmentId: string | null,
  protocolId: string | undefined,
  onApplied: () => void,
) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const invalidateAmendment = useInvalidateAmendment(amendmentId ?? '')
  const [remark, setRemark] = useState('')

  const { data: amendment } = useQuery({
    queryKey: queryKeys.amendments.detail(amendmentId ?? ''),
    queryFn: async () => (await amendmentApi.get(amendmentId!)).data,
    enabled: !!amendmentId,
  })

  const mutation = useMutation({
    mutationFn: (data: ApplyAmendmentRequest) =>
      amendmentApi.apply(amendmentId!, { ...data, remark: remark.trim() || undefined }),
    onSuccess: () => {
      onApplied()
      toast({ title: t('common.success'), description: t('amendments.apply.success') })
      invalidateAmendment()
      queryClient.invalidateQueries({ queryKey: ['protocol', protocolId] })
      queryClient.invalidateQueries({ queryKey: ['protocols'] })
      queryClient.invalidateQueries({ queryKey: ['protocol-versions', protocolId] })
      navigate(`/protocols/${protocolId}?tab=amendments`)
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('amendments.apply.failed')),
        variant: 'destructive',
      })
    },
  })

  return { isApplying: !!amendmentId, amendment, remark, setRemark, mutation }
}
