import { useState, useMemo } from 'react'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { format, addDays, isBefore, isAfter } from 'date-fns'
import { useTranslation } from 'react-i18next'

import api from '@/lib/api'
import { useAuthStore } from '@/stores/auth'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { useDialogSet } from '@/hooks/useDialogSet'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import type { PaginatedResponse } from '@/types/common'
import type { TrainingRecordWithUser, TrainingForm } from '../types/training'
import { EXPIRING_DAYS } from '../types/training'

function createEmptyForm(): TrainingForm {
  return {
    user_id: '',
    course_name: '',
    completed_at: format(new Date(), 'yyyy-MM-dd'),
    expires_at: '',
    notes: '',
  }
}

export function useTrainingRecords() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const { hasPermission, user } = useAuthStore()
  const canManage = hasPermission('training.manage') || hasPermission('training.manage_own')
  const canManageAll = hasPermission('training.manage')

  const dialogs = useDialogSet(['create', 'edit'] as const)
  const { dialogState, confirm } = useConfirmDialog()
  const [selectedUserId, setSelectedUserId] = useState('')
  const [searchQuery, setSearchQuery] = useState('')
  const [keyword, setKeyword] = useState('')
  const [page, setPage] = useState(1)
  const [editingRecord, setEditingRecord] = useState<TrainingRecordWithUser | null>(null)
  const [form, setForm] = useState<TrainingForm>(createEmptyForm)

  // 人員列表
  const { data: users = [] } = useQuery({
    queryKey: ['internal-users-for-training'],
    queryFn: async () => {
      const res = await api.get<{ id: string; display_name: string; email: string }[]>(
        '/hr/internal-users'
      )
      return res.data
    },
  })

  // 訓練紀錄（分頁、篩選）
  const { data, isLoading } = useQuery({
    queryKey: ['training-records', keyword, selectedUserId || undefined, page],
    queryFn: async () => {
      const params: Record<string, string | number> = { page, per_page: 20 }
      if (keyword) params.course_name = keyword
      if (selectedUserId) params.user_id = selectedUserId
      const res = await api.get<PaginatedResponse<TrainingRecordWithUser>>('/training-records', {
        params,
      })
      return res.data
    },
  })

  // 統計用：取全部紀錄
  const { data: allRecordsData } = useQuery({
    queryKey: ['training-records-stats'],
    queryFn: async () => {
      const res = await api.get<PaginatedResponse<TrainingRecordWithUser>>('/training-records', {
        params: { page: 1, per_page: 500 },
      })
      return res.data
    },
  })

  const expiringSoonCount = useMemo(() => {
    if (!allRecordsData?.data) return 0
    const now = new Date()
    const threshold = addDays(now, EXPIRING_DAYS)
    return allRecordsData.data.filter(
      (r) =>
        r.expires_at &&
        isBefore(new Date(r.expires_at), threshold) &&
        isAfter(new Date(r.expires_at), now)
    ).length
  }, [allRecordsData])

  const expiringSoonRecords = useMemo(() => {
    if (!allRecordsData?.data) return []
    const now = new Date()
    const threshold = addDays(now, EXPIRING_DAYS)
    return allRecordsData.data
      .filter(
        (r) =>
          r.expires_at &&
          isBefore(new Date(r.expires_at), threshold) &&
          isAfter(new Date(r.expires_at), now)
      )
      .sort((a, b) =>
        a.expires_at && b.expires_at
          ? new Date(a.expires_at).getTime() - new Date(b.expires_at).getTime()
          : 0
      )
  }, [allRecordsData])

  const resetForm = () => setForm(createEmptyForm())

  const createMutation = useMutation({
    mutationFn: (payload: TrainingForm) =>
      api.post('/training-records', {
        user_id: payload.user_id,
        course_name: payload.course_name,
        completed_at: payload.completed_at,
        expires_at: payload.expires_at || null,
        notes: payload.notes || null,
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['training-records'] })
      dialogs.close('create')
      resetForm()
      toast({ title: t('common.success'), description: t('adminUsers.trainingRecords.toast.added') })
    },
    onError: (err: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(err, t('adminUsers.shared.addFailed')), variant: 'destructive' })
    },
  })

  const updateMutation = useMutation({
    mutationFn: ({ id, payload }: { id: string; payload: Record<string, unknown> }) =>
      api.put(`/training-records/${id}`, payload),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['training-records'] })
      dialogs.close('edit')
      setEditingRecord(null)
      toast({ title: t('common.success'), description: t('adminUsers.trainingRecords.toast.updated') })
    },
    onError: (err: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(err, t('adminUsers.shared.updateFailed')), variant: 'destructive' })
    },
  })

  const verifyMutation = useMutation({
    mutationFn: (id: string) => api.post(`/training-records/${id}/verify`),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['training-records'] })
      toast({ title: t('common.success'), description: t('adminUsers.trainingRecords.toast.verified') })
    },
    onError: (err: unknown) => {
      toast({ title: t('common.error'), description: getApiErrorMessage(err, t('adminUsers.shared.updateFailed')), variant: 'destructive' })
    },
  })

  const openCreateDialog = () => {
    resetForm()
    if (!canManageAll && user?.id) setForm((f) => ({ ...f, user_id: user.id }))
    dialogs.open('create')
  }

  const openEditDialog = (record: TrainingRecordWithUser) => {
    setEditingRecord(record)
    setForm({
      user_id: record.user_id,
      course_name: record.course_name,
      completed_at: record.completed_at,
      expires_at: record.expires_at || '',
      notes: record.notes || '',
    })
    dialogs.open('edit')
  }

  const handleCreate = () => {
    const userId = canManageAll ? form.user_id : user?.id
    if (!userId || !form.course_name.trim() || !form.completed_at) {
      toast({ title: t('common.error'), description: t('adminUsers.trainingRecords.fillRequiredWithFields'), variant: 'destructive' })
      return
    }
    createMutation.mutate({ ...form, user_id: userId })
  }

  const handleUpdate = () => {
    if (!editingRecord) return
    if (!form.course_name.trim() || !form.completed_at) {
      toast({ title: t('common.error'), description: t('adminUsers.shared.fillRequired'), variant: 'destructive' })
      return
    }
    updateMutation.mutate({
      id: editingRecord.id,
      payload: {
        course_name: form.course_name,
        completed_at: form.completed_at,
        expires_at: form.expires_at || null,
        notes: form.notes || null,
      },
    })
  }

  const handleVerify = async (record: TrainingRecordWithUser) => {
    const ok = await confirm({
      title: t('adminUsers.trainingRecords.verifyTitle'),
      description: t('adminUsers.trainingRecords.confirmVerify', {
        user: record.user_name || record.user_email,
        name: record.course_name,
      }),
      confirmLabel: t('adminUsers.trainingRecords.verifyButton'),
    })
    if (ok) verifyMutation.mutate(record.id)
  }

  const records = data?.data ?? []
  const totalPages = data?.total_pages ?? 1
  const totalRecords = allRecordsData?.total ?? data?.total ?? 0

  const filteredUsers = users.filter(
    (u) =>
      (u.display_name || '').toLowerCase().includes(searchQuery.toLowerCase()) ||
      (u.email || '').toLowerCase().includes(searchQuery.toLowerCase())
  )

  return {
    // permissions
    canManage,
    canManageAll,
    user,
    // dialogs
    dialogs,
    // data
    users,
    filteredUsers,
    records,
    totalPages,
    totalRecords,
    isLoading,
    expiringSoonCount,
    expiringSoonRecords,
    // form
    form,
    setForm,
    editingRecord,
    // filters
    selectedUserId,
    setSelectedUserId,
    searchQuery,
    setSearchQuery,
    keyword,
    setKeyword,
    page,
    setPage,
    // actions
    openCreateDialog,
    openEditDialog,
    handleCreate,
    handleUpdate,
    handleVerify,
    confirmState: dialogState,
    createMutation,
    updateMutation,
  }
}
