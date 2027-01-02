import type { NotificationKind } from '@/types/notification'

/**
 * 收件人不一定開得了目的頁的提醒：持有其中任一權限才給連結，與 `App.tsx` 的頁面守衛一致。
 * 稽查提醒會寄給稽查負責人、訓練提醒會寄給受訓本人，這兩種人都可能沒有該頁的權限。
 */
const PAGE_PERMISSIONS: Record<string, string[]> = {
    qa_schedule_overdue: ['qau.schedule.view'],
    training_expiry: ['training.view', 'training.manage', 'training.manage_own'],
}

/**
 * 通知 → 目的地路徑的**唯一**對照表。
 *
 * 這張表原本各自複製在 NotificationDropdown、NotificationsPage 兩處，
 * 分家後驚嘆號入口會是第三處。三份副本已經漂移：
 * 通知中心那份少了 `report`、且 `low_stock` 沒帶 `?filter=`（點進去看到的是未過濾的庫存頁）。
 * 抽成一處後這些差異一併收斂到較完整的那份。
 *
 * 回傳 `null` ＝ 這則通知沒有可跳轉的目的地（呼叫端據此決定不顯示外連圖示）。
 *
 * 帶入 `hasPermission` 時，收件人開不了的頁面也回 `null`，讓通知改為就地展開全文，
 * 而不是點了才看到「無權限訪問」。
 */
export function notificationTargetPath(notification: {
    related_entity_type?: string
    related_entity_id?: string
    kind?: NotificationKind
}, hasPermission?: (permission: string) => boolean): string | null {
    const { related_entity_type: type, related_entity_id: id, kind } = notification
    if (!type) return null
    if (hasPermission && PAGE_PERMISSIONS[type] && !PAGE_PERMISSIONS[type].some(hasPermission)) {
        return null
    }

    switch (type) {
        // 以下四種都要 id 才有落點。`related_entity_id` 是選填，少了它直接內插
        // 會產出 `/protocols/undefined` —— 呼叫端只看 `if (path)`，於是會顯示外連
        // 圖示、點下去導到不存在的頁面。缺 id 一律回 null，與下面 euthanasia 一致。
        // 更新提醒的 id 就是計畫的 id，要更新的項目列在計畫頁最上面
        case 'protocol_followup':
        case 'protocol':
            return id ? `/protocols/${id}` : null
        case 'document':
            return id ? `/documents/${id}` : null
        case 'animal':
            return id ? `/animals/${id}` : null
        case 'amendment':
            return id ? `/protocols/amendments/${id}` : null
        // kind='action' 的請假/加班通知（代理確認、單位主管/負責人待審）都是「待我審核」
        // 分頁才看得到、按得下去的項目——落在預設的「我的請假/加班」分頁等於要使用者自己
        // 找路。kind='info'（如核准/駁回/取消通知）給申請人看的，維持落在預設分頁。
        case 'leave_request':
            return kind === 'action' ? '/hr/leaves?tab=approvals' : '/hr/leaves'
        case 'overtime_record':
        case 'overtime':
            return kind === 'action' ? '/hr/overtime?tab=approvals' : '/hr/overtime'
        case 'euthanasia_order':
            // id 是「單據」的 id，不是動物的：先到中繼頁查出動物再轉過去
            // （直接拼 `/animals/${id}` 會落在不存在的動物頁）。
            return id ? `/euthanasia/orders/${id}` : null
        case 'animal_transfer':
            return id ? `/animals/transfers/${id}` : null
        case 'emergency_medication':
            return id ? `/animals/observations/${id}` : null
        case 'euthanasia_appeal':
            // 舊通知才有這個型別，id 是暫緩申請的 id，沒有端點能反查到動物。
            // 落在儀表板：輪到自己的單會列在頂端的安樂死待辦。
            return '/dashboard'
        case 'invitation':
            return '/hr/invitations'
        case 'expiry_warning':
            return '/inventory?filter=expiry_warning'
        case 'low_stock':
            return '/inventory?filter=low_stock'
        case 'equipment':
            return '/equipment'
        // 設備三種關卡待辦各自落在自己的分頁。落在 `/equipment` 預設分頁等於要使用者
        // 自己找路——那些紀錄在各自的分頁裡，預設分頁上看不到。
        case 'maintenance_record':
            return '/equipment?tab=maintenance'
        case 'equipment_disposal':
            // 分頁 id 是複數（`EquipmentPage.tsx` 的 `PageTabContent value="disposals"`），
            // 與 entity type 的單數不同，不要照抄。
            return '/equipment?tab=disposals'
        case 'equipment_idle_request':
            return '/equipment?tab=idle'
        case 'animal_field_correction':
            return '/animals/animal-field-corrections'
        case 'pi_account_invite':
            return '/protocols?tab=pi-invites'
        case 'controlled_document':
            return '/admin/document-control'
        case 'change_request':
            return '/admin/change-control'
        case 'qa_schedule_overdue':
            return '/admin/qau/schedules'
        case 'balance_expiry':
            return '/hr/leaves'
        case 'training_expiry':
        case 'training_record':
            return '/hr/training-records'
        case 'vet_patrol_reports':
            return '/vet-patrol-reports'
        case 'report':
            // 月報的內文就是整份報表，點擊展開全文即可。原本導到 `/admin/settings`，
            // 收件的倉庫管理員沒有系統設定的權限，點了只看到「無權限訪問」。
            return null
        default:
            return null
    }
}
