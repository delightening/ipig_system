import { describe, it, expect } from 'vitest'

import { notificationTargetPath } from '@/lib/notificationRoute'

/**
 * 這張對照表原本各自複製在鈴鐺下拉與通知中心兩處，且已經漂移
 * （通知中心那份少了 `report`、`low_stock` 也沒帶 `?filter=`）。
 * 分家後驚嘆號入口成為第三個呼叫端，故抽成一處。
 *
 * 本測試鎖住合併後的行為，避免日後又被就地複製回去而各自演化。
 */
describe('notificationTargetPath', () => {
    it('帶 id 的實體導向該實體詳情頁', () => {
        expect(
            notificationTargetPath({ related_entity_type: 'protocol', related_entity_id: 'p1' }),
        ).toBe('/protocols/p1')
        expect(
            notificationTargetPath({ related_entity_type: 'animal', related_entity_id: 'a1' }),
        ).toBe('/animals/a1')
        expect(
            notificationTargetPath({ related_entity_type: 'amendment', related_entity_id: 'm1' }),
        ).toBe('/protocols/amendments/m1')
    })

    it('別名指向同一目的地', () => {
        expect(notificationTargetPath({ related_entity_type: 'overtime' })).toBe('/hr/overtime')
        expect(notificationTargetPath({ related_entity_type: 'overtime_record' })).toBe(
            '/hr/overtime',
        )
    })

    it('請假/加班待處理通知（kind=action）落點帶 tab=approvals，一般通知（kind=info 或未帶）維持預設分頁', () => {
        expect(
            notificationTargetPath({ related_entity_type: 'leave_request', kind: 'action' }),
        ).toBe('/hr/leaves?tab=approvals')
        expect(
            notificationTargetPath({ related_entity_type: 'leave_request', kind: 'info' }),
        ).toBe('/hr/leaves')
        expect(notificationTargetPath({ related_entity_type: 'leave_request' })).toBe('/hr/leaves')
        expect(
            notificationTargetPath({ related_entity_type: 'overtime', kind: 'action' }),
        ).toBe('/hr/overtime?tab=approvals')
        // overtime_record 與 overtime 是同一個 match arm 的 fall-through 別名，
        // 兩者都要覆蓋 action／info，否則日後有人把別名拆成獨立分支時測不出來。
        expect(
            notificationTargetPath({ related_entity_type: 'overtime_record', kind: 'action' }),
        ).toBe('/hr/overtime?tab=approvals')
        expect(
            notificationTargetPath({ related_entity_type: 'overtime_record', kind: 'info' }),
        ).toBe('/hr/overtime')
    })

    it('動物資料修正待辦導向修正審核頁', () => {
        expect(
            notificationTargetPath({
                related_entity_type: 'animal_field_correction',
                related_entity_id: 'r1',
                kind: 'action',
            }),
        ).toBe('/animals/animal-field-corrections')
    })

    it('庫存類通知要帶過濾參數，否則點進去看到的是未過濾的庫存頁', () => {
        expect(notificationTargetPath({ related_entity_type: 'low_stock' })).toBe(
            '/inventory?filter=low_stock',
        )
        expect(notificationTargetPath({ related_entity_type: 'expiry_warning' })).toBe(
            '/inventory?filter=expiry_warning',
        )
    })

    it('需要 id 的實體缺 id 時回 null，不得產出 /protocols/undefined', () => {
        // 呼叫端只用 `if (path)` 判斷。回一個內含 undefined 的字串會讓外連圖示照樣
        // 顯示、點下去導到不存在的頁面——比不給連結更糟。
        for (const type of ['protocol', 'document', 'animal', 'amendment']) {
            expect(notificationTargetPath({ related_entity_type: type })).toBeNull()
        }
    })

    it('安樂死單的 id 是單據 id，不是動物 id：經中繼頁查出動物，不直接拼動物路徑', () => {
        // 原本回 `/animals/<單據 id>`，點下去是一隻不存在的動物。
        expect(
            notificationTargetPath({
                related_entity_type: 'euthanasia_order',
                related_entity_id: 'o9',
            }),
        ).toBe('/euthanasia/orders/o9')
        expect(notificationTargetPath({ related_entity_type: 'euthanasia_order' })).toBeNull()
    })

    it('舊的暫緩申請通知無法反查動物，一律落在儀表板的安樂死待辦', () => {
        expect(notificationTargetPath({ related_entity_type: 'euthanasia_appeal' })).toBe(
            '/dashboard',
        )
        expect(
            notificationTargetPath({
                related_entity_type: 'euthanasia_appeal',
                related_entity_id: 'ap1',
            }),
        ).toBe('/dashboard')
    })

    it('沒有實體或不認得的實體回 null，呼叫端據此不顯示外連圖示', () => {
        expect(notificationTargetPath({})).toBeNull()
        expect(notificationTargetPath({ related_entity_type: 'something_new' })).toBeNull()
    })

    it('月報沒有落點，點擊展開全文；不得導到只有管理員能開的系統設定', () => {
        expect(notificationTargetPath({ related_entity_type: 'report' })).toBeNull()
    })

    it('設備三種關卡待辦各自落在自己的分頁，不是 /equipment 預設分頁', () => {
        // 落在預設分頁等於要使用者自己找路——那些紀錄在各自的分頁裡，預設分頁上看不到。
        expect(notificationTargetPath({ related_entity_type: 'equipment' })).toBe('/equipment')
        expect(notificationTargetPath({ related_entity_type: 'maintenance_record' })).toBe(
            '/equipment?tab=maintenance',
        )
        // ⚠️ 分頁 id 是**複數** `disposals`（`EquipmentPage.tsx` 的 PageTabContent value），
        // 與 entity type 的單數 `equipment_disposal` 不同。照抄 entity type 會導到不存在的分頁，
        // 而那不會報錯、只會停在預設分頁——所以這一條要用字面值鎖住。
        expect(notificationTargetPath({ related_entity_type: 'equipment_disposal' })).toBe(
            '/equipment?tab=disposals',
        )
        expect(notificationTargetPath({ related_entity_type: 'equipment_idle_request' })).toBe(
            '/equipment?tab=idle',
        )
    })

    it('稽查逾期與訓練到期提醒落在各自的列表頁', () => {
        expect(notificationTargetPath({ related_entity_type: 'qa_schedule_overdue' })).toBe(
            '/admin/qau/schedules',
        )
        expect(notificationTargetPath({ related_entity_type: 'training_expiry' })).toBe(
            '/hr/training-records',
        )
    })

    it('動物轉讓與緊急給藥先到中繼頁查出是哪一隻動物', () => {
        expect(
            notificationTargetPath({ related_entity_type: 'animal_transfer', related_entity_id: 't1' }),
        ).toBe('/animals/transfers/t1')
        expect(
            notificationTargetPath({
                related_entity_type: 'emergency_medication',
                related_entity_id: 'b1',
            }),
        ).toBe('/animals/observations/b1')
        expect(notificationTargetPath({ related_entity_type: 'animal_transfer' })).toBeNull()
    })

    it('訓練核對、開通信、管制文件與變更管制落在各自的核准畫面', () => {
        const path = (type: string) => notificationTargetPath({ related_entity_type: type })
        expect(path('training_record')).toBe('/hr/training-records')
        expect(path('pi_account_invite')).toBe('/protocols?tab=pi-invites')
        expect(path('controlled_document')).toBe('/admin/document-control')
        expect(path('change_request')).toBe('/admin/change-control')
    })

    it('計畫更新提醒落在該計畫的頁面', () => {
        expect(
            notificationTargetPath({ related_entity_type: 'protocol_followup', related_entity_id: 'p1' }),
        ).toBe('/protocols/p1')
    })

    it('特休與補休到期提醒落在請假頁', () => {
        expect(
            notificationTargetPath({ related_entity_type: 'balance_expiry', related_entity_id: 'x' }),
        ).toBe('/hr/leaves')
    })

    it('收件人沒有該頁權限時不給連結，有任一權限才導頁', () => {
        const target = (type: string, permissions: string[]) =>
            notificationTargetPath({ related_entity_type: type }, (p) => permissions.includes(p))
        expect(target('training_expiry', [])).toBeNull()
        expect(target('training_expiry', ['training.manage_own'])).toBe('/hr/training-records')
        expect(target('qa_schedule_overdue', [])).toBeNull()
        expect(target('qa_schedule_overdue', ['qau.schedule.view'])).toBe('/admin/qau/schedules')
        // 沒列在權限表的類型不受影響
        expect(target('low_stock', [])).toBe('/inventory?filter=low_stock')
    })

    it('巡場報告（合併前通知中心漏掉的）', () => {
        expect(notificationTargetPath({ related_entity_type: 'vet_patrol_reports' })).toBe(
            '/vet-patrol-reports',
        )
    })
})
