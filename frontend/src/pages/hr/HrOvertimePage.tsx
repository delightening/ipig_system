import { useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { CheckCircle, Clock, Users } from 'lucide-react'

import api from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthHasPermission, useAuthIsAdmin } from '@/stores/auth'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { GuestHide } from '@/components/ui/guest-hide'
import { PageHeader } from '@/components/ui/page-header'
import { PageTabs, PageTabContent } from '@/components/ui/page-tabs'
import { LoadErrorNotice } from '@/components/ui/load-error'
import { CreateOvertimeDialog } from './components/CreateOvertimeDialog'
import { MyOvertimeTabContent } from './components/MyOvertimeTabContent'
import { PendingApprovalsTabContent } from './components/PendingApprovalsTabContent'
import { AllRecordsTabContent } from './components/AllRecordsTabContent'
import { useMyOvertime, usePendingOvertime, useOvertimeMutations } from './hooks/useOvertimeMutations'
import type { CreateOvertimeData } from './constants'

export function HrOvertimePage() {
    const { t } = useTranslation()
    const [showCreateDialog, setShowCreateDialog] = useState(false)
    const hasPermission = useAuthHasPermission()
    const isAdmin = useAuthIsAdmin()
    const { dialogState, confirm } = useConfirmDialog()

    // 與後端 list_overtime 的判準對齊（`is_admin || has_permission("hr.overtime.view_all")`）。
    // 原本硬編 admin/ADMIN_STAFF 兩個角色名，漏掉同樣持有該權限的 DIRECTOR。
    const canViewAll = isAdmin || hasPermission('hr.overtime.view_all')

    // 取得員工清單（供申請人篩選用）
    const { data: staffList, isLoadingError: staffFailed, refetch: refetchStaff } = useQuery({
        queryKey: queryKeys.hr.internalUsers,
        queryFn: async () => {
            const res = await api.get<{ id: string; display_name: string; email: string }[]>('/hr/internal-users')
            return res.data
        },
        enabled: canViewAll,
    })

    const { data: myOvertime, isLoading: loadingOvertime, isLoadingError: overtimeFailed, refetch: refetchOvertime } = useMyOvertime()
    const { data: pendingOvertime, isLoading: loadingPending, isLoadingError: pendingFailed, refetch: refetchPending } = usePendingOvertime()

    const {
        createOvertime,
        submitOvertime,
        approveOvertime,
        rejectOvertime,
        deleteOvertime,
    } = useOvertimeMutations()

    const handleCreateOvertime = (data: CreateOvertimeData) => {
        createOvertime.mutate(data, {
            onSuccess: () => setShowCreateDialog(false),
        })
    }

    const [searchParams] = useSearchParams()
    const activeTab = searchParams.get('tab') ?? 'my-overtime'

    return (
        <div className="space-y-6">
            <PageHeader
                title={t('nav.hrOvertime')}
                description={t('hrPages.overtime.page.description')}
                actions={
                    <GuestHide>
                        <CreateOvertimeDialog
                            open={showCreateDialog}
                            onOpenChange={setShowCreateDialog}
                            onSubmit={handleCreateOvertime}
                            isPending={createOvertime.isPending}
                        />
                    </GuestHide>
                }
            />

            <PageTabs
                tabs={[
                    { value: 'my-overtime', label: t('hrPages.overtime.tabs.myOvertime'), icon: Clock },
                    { value: 'approvals', label: t('hrPages.shared.pendingMyReview'), icon: CheckCircle, badge: pendingOvertime?.total },
                    { value: 'all-records', label: t('hrPages.overtime.tabs.allRecords'), icon: Users, hidden: !canViewAll },
                ]}
                defaultTab="my-overtime"
            >
                <PageTabContent value="my-overtime" className="space-y-4">
                    <MyOvertimeTabContent
                        overtimeData={myOvertime}
                        isLoading={loadingOvertime}
                        onRetryFailedLoad={overtimeFailed ? refetchOvertime : undefined}
                        onSubmit={(id) => submitOvertime.mutate(id)}
                        onDelete={(id) => deleteOvertime.mutate(id)}
                        isSubmitting={submitOvertime.isPending}
                        isDeleting={deleteOvertime.isPending}
                    />
                </PageTabContent>

                <PageTabContent value="approvals" className="space-y-4">
                    <PendingApprovalsTabContent
                        pendingData={pendingOvertime}
                        isLoading={loadingPending}
                        onRetryFailedLoad={pendingFailed ? refetchPending : undefined}
                        onApprove={async (id) => {
                            // R72-2：核准前二次確認（已開啟確認框時忽略，避免並發覆寫狀態）
                            if (dialogState.open) return
                            const ok = await confirm({
                                title: t('hrPages.overtime.confirm.approveTitle'),
                                description: t('hrPages.overtime.confirm.approveDescription'),
                                confirmLabel: t('hrPages.shared.action.confirmApprove'),
                            })
                            if (ok) approveOvertime.mutate(id)
                        }}
                        onReject={async (id, reason) => {
                            if (dialogState.open) return
                            const ok = await confirm({
                                title: t('hrPages.overtime.confirm.rejectTitle'),
                                description: t('hrPages.overtime.confirm.rejectDescription'),
                                variant: 'destructive',
                                confirmLabel: t('hrPages.shared.action.confirmReject'),
                            })
                            if (ok) rejectOvertime.mutate({ id, reason })
                        }}
                        isApproving={approveOvertime.isPending}
                        isRejecting={rejectOvertime.isPending}
                    />
                </PageTabContent>

                {canViewAll && (
                    <PageTabContent value="all-records" className="space-y-4">
                        {staffFailed && (
                            <LoadErrorNotice message={t('hrPages.overtime.applicantsLoadFailed')} onRetry={refetchStaff} />
                        )}
                        <AllRecordsTabContent
                            isActive={canViewAll && activeTab === 'all-records'}
                            staffList={staffList}
                        />
                    </PageTabContent>
                )}
            </PageTabs>
            <ConfirmDialog state={dialogState} />
        </div>
    )
}

export default HrOvertimePage
