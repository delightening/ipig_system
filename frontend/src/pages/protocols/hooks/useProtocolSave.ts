import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router-dom'
import { toast } from '@/components/ui/use-toast'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import api, {
  aiReviewApi,
  type CreateProtocolRequest,
  type ProtocolResponse,
  type UpdateProtocolRequest,
} from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import type { ProtocolFormVersion } from '@/lib/constants/protocolVersionManifests'
import { sumAnimals } from '@/lib/protocolAnimals'
import type { ValidationResult } from '@/types/aiReview'
import type { ProtocolFormData } from '@/types/protocol'
import { validateRequiredFields } from '../protocol-edit/validation'
import type { useApplyAmendment } from './useApplyAmendment'

interface UseProtocolSaveOptions {
  id: string | undefined
  protocol: ProtocolResponse['protocol'] | undefined
  formData: ProtocolFormData
  isDirty: boolean
  clearDirty: () => void
  isGuestUser: boolean
  isIACUCStaff: boolean
  studyDirectorId: string | undefined
  effectiveVersion: ProtocolFormVersion
  versionOverride: ProtocolFormVersion | null
  applyMutation: ReturnType<typeof useApplyAmendment>['mutation']
}

/** 計畫書編輯頁的三種存檔：存草稿、送審（存檔、檢查、確認、送出）、套用變更 */
export function useProtocolSave({
  id,
  protocol,
  formData,
  isDirty,
  clearDirty,
  isGuestUser,
  isIACUCStaff,
  studyDirectorId,
  effectiveVersion,
  versionOverride,
  applyMutation,
}: UseProtocolSaveOptions) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const { dialogState, confirm } = useConfirmDialog()
  const isNew = !id
  const [validationResult, setValidationResult] = useState<ValidationResult | null>(null)
  const [isValidating, setIsValidating] = useState(false)

  const createMutation = useMutation({
    mutationFn: async (data: CreateProtocolRequest) => api.post('/protocols', data),
    onSuccess: (response) => {
      clearDirty()
      toast({ title: t('common.success'), description: t('aup.messages.created') })
      queryClient.invalidateQueries({ queryKey: ['protocols'] })
      navigate(`/protocols/${response.data.id}`)
    },
    onError: (error: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(error, t('aup.messages.createFailed')), variant: 'destructive' })
    },
  })

  const updateMutation = useMutation({
    mutationFn: async (data: UpdateProtocolRequest) => api.put(`/protocols/${id}`, data),
    onSuccess: () => {
      clearDirty()
      toast({ title: t('common.success'), description: t('aup.messages.saved') })
      queryClient.invalidateQueries({ queryKey: ['protocol', id] })
      queryClient.invalidateQueries({ queryKey: ['protocols'] })
    },
    onError: (error: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(error, t('aup.messages.saveFailed')), variant: 'destructive' })
    },
  })

  const submitMutation = useMutation({
    mutationFn: async () => api.post(`/protocols/${id}/submit`),
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('aup.messages.submitted') })
      queryClient.invalidateQueries({ queryKey: ['protocol', id] })
      navigate(`/protocols/${id}`)
    },
    onError: (error: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(error, t('aup.messages.submitFailed')), variant: 'destructive' })
    },
  })

  const buildSaveData = () => {
    const basicContent = {
      ...formData.working_content.basic,
      study_title: formData.title,
      start_date: formData.start_date,
      end_date: formData.end_date,
    }
    if (!isIACUCStaff) {
      basicContent.apply_study_number = ''
    }
    return {
      title: formData.title,
      working_content: {
        ...formData.working_content,
        basic: basicContent,
        animals: {
          ...formData.working_content.animals,
          total_animals: sumAnimals(formData.working_content.animals.animals),
        },
      },
      start_date: formData.start_date || undefined,
      end_date: formData.end_date || undefined,
      study_director_user_id: studyDirectorId,
      source_form_version: versionOverride ?? undefined,
    }
  }

  const requireTitle = () => {
    if (formData.title.trim()) return true
    toast({ title: t('common.error'), description: t('aup.basic.validation.titleRequired'), variant: 'destructive' })
    return false
  }

  const handleSave = () => {
    if (isGuestUser) {
      toast({ title: t('guest.demoMode'), description: t('guest.demoSaveBlocked') })
      return
    }
    if (!requireTitle()) return

    const data = buildSaveData()
    if (isNew) {
      createMutation.mutate(data)
    } else {
      // R30-B: 帶當前 version 防 lost update（version 從 query 結果取，避免 form
      // state 的 stale value）
      updateMutation.mutate(
        { ...data, version: protocol?.version },
        { onSuccess: clearDirty },
      )
    }
  }

  const handleApplyAmendment = () => {
    if (protocol?.version == null) return
    if (!requireTitle()) return
    // 沒有改動時沿用原內容：表單載入會補上預設值，直接送出會被當成有變更
    const { title, working_content, start_date, end_date } = buildSaveData()
    applyMutation.mutate(
      isDirty
        ? { title, working_content, start_date, end_date, version: protocol.version }
        : { working_content: protocol.working_content, version: protocol.version },
    )
  }

  const confirmAndSubmit = async () => {
    const ok = await confirm({
      title: t('protocolPages.shared.submitConfirmTitle'),
      description: t('aup.messages.confirmSubmit'),
      confirmLabel: t('protocolPages.shared.submitConfirmLabel'),
    })
    if (ok) submitMutation.mutate()
  }

  const handleSubmit = async () => {
    if (isGuestUser) {
      toast({ title: t('guest.demoMode'), description: t('guest.demoSubmitBlocked') })
      return
    }
    if (!id) return
    const validationError = validateRequiredFields(formData, t, effectiveVersion)
    if (validationError) {
      toast({ title: t('common.error'), description: validationError, variant: 'destructive' })
      return
    }
    // §7 最小體重 <20kg：送出前二次確認（不阻擋，提醒為體型很小的豬隻）
    const hasSmallPig = formData.working_content.animals.animals?.some(
      a => a.species === 'pig' && !a.weight_unlimited && a.weight_min != null && a.weight_min < 20,
    )
    if (hasSmallPig) {
      const proceed = await confirm({
        title: t('aup.animals.labels.smallPigConfirmTitle'),
        description: t('aup.animals.labels.smallPigConfirmDesc'),
        confirmLabel: t('common.confirm'),
      })
      if (!proceed) return
    }
    const data = buildSaveData()
    // R30-B: 帶當前 version 防 lost update
    updateMutation.mutate({ ...data, version: protocol?.version }, {
      onSuccess: async () => {
        clearDirty()
        // R20-3: 先呼叫 validate endpoint
        setIsValidating(true)
        try {
          const result = await aiReviewApi.validate(id)
          setIsValidating(false)
          if (result.errors.length > 0 || result.warnings.length > 0) {
            setValidationResult(result)
            return
          }
        } catch {
          setIsValidating(false)
          // 驗證 API 失敗不阻擋提交
        }
        await confirmAndSubmit()
      },
    })
  }

  const handleIgnoreAndSubmit = async () => {
    setValidationResult(null)
    await confirmAndSubmit()
  }

  return {
    handleSave,
    handleSubmit,
    handleApplyAmendment,
    handleIgnoreAndSubmit,
    isSaving: createMutation.isPending || updateMutation.isPending,
    isSubmitting: submitMutation.isPending || isValidating,
    validationResult,
    dismissValidation: () => setValidationResult(null),
    dialogState,
  }
}
