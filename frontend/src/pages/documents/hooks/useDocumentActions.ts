import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router-dom'
import api, { adminApproveDocument, adminRejectDocument, createGrnFromPo, reverseDocument, reverseApproveDocument, revokeDocument } from '@/lib/api'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import { documentChangeQueryKeys } from '../queryInvalidation'

interface UseDocumentActionsOptions {
  id: string | undefined
  onRejected: () => void
  onRevoked: () => void
}

/** 單據詳情頁各按鈕呼叫的動作：成功後更新畫面並提示，失敗時顯示後端的原因 */
export function useDocumentActions({ id, onRejected, onRevoked }: UseDocumentActionsOptions) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const queryClient = useQueryClient()

  // 單據狀態變更後失效相關 query；affectsStock=true 時一併失效庫存查詢，
  // 讓庫存頁面在核准後自動更新、毋須手動重新整理。
  const invalidateAfterDocChange = (affectsStock: boolean) => {
    for (const key of documentChangeQueryKeys(id, { affectsStock })) {
      queryClient.invalidateQueries({ queryKey: key })
    }
  }

  const succeed = (description: string, title = t('common.success')) => toast({ title, description })
  const failWith = (fallback: string) => (error: unknown) => {
    toast({ title: t('common.error'), description: getApiErrorMessage(error, fallback), variant: 'destructive' })
  }

  const submit = useMutation({
    mutationFn: () => api.post(`/documents/${id}/submit`),
    onSuccess: () => {
      invalidateAfterDocChange(false)
      succeed(t('erpDocs.documents.toast.submitted'))
    },
    onError: failWith(t('erpDocs.documents.toast.submitFailed')),
  })

  const approve = useMutation({
    mutationFn: () => api.post(`/documents/${id}/approve`),
    onSuccess: () => {
      invalidateAfterDocChange(true)
      succeed(t('erpDocs.documents.detail.toast.approved'))
    },
    onError: failWith(t('erpDocs.documents.detail.toast.approveFailed')),
  })

  const cancel = useMutation({
    mutationFn: () => api.post(`/documents/${id}/cancel`),
    onSuccess: () => {
      invalidateAfterDocChange(false)
      succeed(t('erpDocs.documents.detail.toast.cancelled'))
    },
    onError: failWith(t('erpDocs.documents.detail.toast.cancelFailed')),
  })

  const createGrn = useMutation({
    mutationFn: () => createGrnFromPo(id!),
    onSuccess: (data) => {
      succeed(t('erpDocs.documents.detail.toast.grnCreated'))
      navigate(`/documents/${data.id}/edit`)
    },
    onError: failWith(t('erpDocs.documents.detail.toast.createGrnFailed')),
  })

  const adminApprove = useMutation({
    mutationFn: () => adminApproveDocument(id!),
    onSuccess: () => {
      invalidateAfterDocChange(true)
      succeed(t('erpDocs.documents.detail.toast.adminApproved'))
    },
    onError: failWith(t('erpDocs.documents.detail.toast.adminApproveFailed')),
  })

  const adminReject = useMutation({
    mutationFn: (reason: string) => adminRejectDocument(id!, reason),
    onSuccess: () => {
      invalidateAfterDocChange(false)
      onRejected()
      succeed(t('erpDocs.documents.detail.toast.rejected'))
    },
    onError: failWith(t('erpDocs.documents.detail.toast.rejectFailed')),
  })

  // 撤銷已核准、無有效下游單據的採購單：PO 核准不寫庫存也不過帳，所以單人撤銷、不需二人核准。
  // 原因必填；已有有效入庫單時後端會拒絕並提示改走沖銷（訊息直接顯示給使用者）。
  const revoke = useMutation({
    mutationFn: (reason: string) => revokeDocument(id!, reason),
    onSuccess: () => {
      invalidateAfterDocChange(false)
      onRevoked()
      succeed(t('erpDocs.documents.detail.toast.revoked'))
    },
    onError: failWith(t('erpDocs.documents.detail.toast.revokeFailed')),
  })

  // R84-5 發起沖銷：建立待管理員核准的沖銷單，此階段不動庫存
  const reverse = useMutation({
    mutationFn: () => reverseDocument(id!),
    onSuccess: (data: { id?: string }) => {
      invalidateAfterDocChange(false)
      succeed(
        t('erpDocs.documents.detail.toast.reverseCreatedDesc'),
        t('erpDocs.documents.detail.toast.reverseCreatedTitle'),
      )
      if (data?.id) navigate(`/documents/${data.id}`)
    },
    onError: failWith(t('erpDocs.documents.detail.toast.reverseFailed')),
  })

  // R84-5 管理員核准沖銷：執行庫存與會計的反向鏡射
  const reverseApprove = useMutation({
    mutationFn: () => reverseApproveDocument(id!),
    onSuccess: () => {
      invalidateAfterDocChange(true)
      succeed(
        t('erpDocs.documents.detail.toast.reverseApprovedDesc'),
        t('erpDocs.documents.detail.toast.reverseApprovedTitle'),
      )
    },
    onError: failWith(t('erpDocs.documents.detail.toast.reverseApproveFailed')),
  })

  return { submit, approve, cancel, createGrn, adminApprove, adminReject, revoke, reverse, reverseApprove }
}

export type DocumentActionMutations = ReturnType<typeof useDocumentActions>
