/**
 * 實驗動物管理型別
 */

import { createLabelMap } from '@/lib/i18nLabels'

// 基本列舉
export type AnimalStatus = 'unassigned' | 'in_experiment' | 'completed' | 'euthanized' | 'sudden_death' | 'transferred'
export type AnimalBreed = 'minipig' | 'white' | 'lyd' | 'other'
export type AnimalGender = 'male' | 'female'
export type RecordType = 'abnormal' | 'experiment' | 'observation'

// 以下對照表皆為 getter 版（每次讀取才依當下語言翻譯，見 `@/lib/i18nLabels`），
// 文字沿用既有語言包鍵，不另建重複翻譯。

// 狀態名稱映射（`animals.statusLabels.*`）
export const animalStatusNames: Record<AnimalStatus, string> = createLabelMap(
    'animals.statusLabels',
    ['unassigned', 'in_experiment', 'completed', 'euthanized', 'sudden_death', 'transferred'],
)

// 全部狀態名稱（保留向後相容性）
export const allAnimalStatusNames: Record<AnimalStatus, string> = createLabelMap(
    'animals.statusLabels',
    ['unassigned', 'in_experiment', 'completed', 'euthanized', 'sudden_death', 'transferred'],
)

export const animalBreedNames: Record<AnimalBreed, string> = createLabelMap(
    'animals.breedLabels',
    ['minipig', 'white', 'lyd', 'other'],
)

export const animalGenderNames: Record<AnimalGender, string> = createLabelMap(
    'animals.genderLabels',
    ['male', 'female'],
)

export const recordTypeNames: Record<RecordType, string> = createLabelMap(
    'animalActions.recordType',
    ['abnormal', 'experiment', 'observation'],
)

// 動物來源
export interface AnimalSource {
    id: string
    code: string
    name: string
    address?: string
    contact?: string
    phone?: string
    phone_ext?: string
    is_active: boolean
    sort_order: number
}

// 動物
export interface Animal {
    id: string
    animal_no?: string
    animal_id?: string
    ear_tag: string
    status: AnimalStatus
    breed: AnimalBreed
    breed_other?: string
    source_id?: string
    source_name?: string
    gender: AnimalGender
    birth_date?: string
    entry_date: string
    entry_weight?: number
    pen_location?: string
    pen_id?: string
    species_id?: string
    /** 物種名稱（後端 JOIN species 帶出；沒對到物種時為 null）。顯示端優先用它，沒有時才回退 breed。 */
    species_name?: string | null
    pre_experiment_code?: string
    iacuc_no?: string
    experiment_date?: string
    experiment_assigned_by?: string
    experiment_assigned_by_name?: string
    /** 隔離結束日（YYYY-MM-DD），當天起可分配到計畫。單隻查詢才有值。 */
    quarantine_until?: string | null
    remark?: string
    deletion_reason?: string
    vet_last_viewed_at?: string
    created_by?: string
    created_at: string
    updated_at: string
    /** R30-B: optimistic lock 版本號，前端送 PUT 時帶回防 lost update */
    version?: number
}

/** 進行中轉讓申請的階段（`animal_transfers.status` 的未結案值）。 */
export type PendingTransferStatus = 'pending' | 'vet_evaluated' | 'plan_assigned' | 'pi_approved'

export interface AnimalListItem extends Animal {
    latest_weight?: number
    latest_weight_date?: string
    breed_other?: string
    has_abnormal_record?: boolean
    is_on_medication?: boolean
    last_medication_date?: string
    /**
     * 有進行中的轉讓申請時為該申請的階段，否則為 null。
     *
     * issue #180：「轉讓申請中」不再借用 `status === 'transferred'` 表示——簽核期間動物仍在原欄、
     * 狀態維持 `completed`。`transferred` 現專指「已交付其他機構、實際離場」的終態。
     */
    pending_transfer_status?: PendingTransferStatus | null
}

export interface AnimalStatsResponse {
    status_counts: Record<string, number>
    pen_animals_count: number
    /** 各棟舍的在欄動物數（key = buildings.code），供棟別 tag 各自顯示數字 */
    pen_counts_by_building: Record<string, number>
    total: number
}

// 觀察記錄
export interface AnimalObservation {
    id: number
    animal_id: string
    event_date: string
    record_type: RecordType
    equipment_used?: string[]
    anesthesia_start?: string
    anesthesia_end?: string
    content: string
    no_medication_needed: boolean
    treatments?: {
        drug: string
        dosage: string
        end_date?: string
    }[]
    remark?: string
    vet_read: boolean
    vet_read_at?: string
    /** 只有緊急給藥才有值 */
    emergency_status?: 'pending_review' | 'approved' | 'rejected' | null
    emergency_reason?: string | null
    emergency_review_note?: string | null
    reviewed_by_name?: string | null
    reviewed_at?: string | null
    created_by?: string
    created_by_name?: string
    created_at: string
    updated_at: string
}

// 手術記錄
export interface AnimalSurgery {
    id: number
    animal_id: string
    is_first_experiment: boolean
    surgery_date: string
    surgery_site: string
    induction_anesthesia?: Record<string, unknown>
    pre_surgery_medication?: Record<string, unknown>
    positioning?: string
    anesthesia_maintenance?: Record<string, unknown>
    anesthesia_observation?: string
    vital_signs?: {
        time: string
        heart_rate: number
        respiration_rate: number
        temperature: number
        spo2: number
    }[]
    reflex_recovery?: string
    respiration_rate?: number
    post_surgery_medication?: Record<string, unknown>
    remark?: string
    no_medication_needed: boolean
    vet_read: boolean
    vet_read_at?: string
    created_by?: string
    created_by_name?: string
    created_at: string
    updated_at: string
}

// 體重記錄
export interface AnimalWeight {
    id: number
    animal_id: string
    measure_date: string
    weight: number
    created_by?: string
    created_by_name?: string
    created_at: string
}

// 疫苗記錄（id 為 UUID 字串）
export interface AnimalVaccination {
    id: string
    animal_id: string
    administered_date: string
    vaccine?: string
    deworming_dose?: string
    created_by?: string
    created_by_name?: string
    created_at: string
}

// 犧牲記錄（後端 id 為 UUID）
export interface AnimalSacrifice {
    id: string
    animal_id: string
    sacrifice_date?: string
    zoletil_dose?: string
    method_electrocution: boolean
    method_bloodletting: boolean
    method_other?: string
    sampling?: string
    sampling_other?: string
    blood_volume_ml?: number
    confirmed_sacrifice: boolean
    created_by?: string
    created_by_name?: string
    created_at: string
    updated_at: string
}

/** 已作廢（誤登）的犧牲紀錄 */
export interface VoidedSacrifice extends AnimalSacrifice {
    voided_at: string
    void_reason: string
    voided_by_name: string | null
}

// 病理報告
export interface AnimalPathologyReport {
    id: number
    animal_id: string
    attachments?: {
        id: string
        file_name: string
        file_path: string
        file_size: number
        created_at: string
    }[]
    created_by?: string
    created_by_name?: string
    created_at: string
    updated_at: string
}

// 猝死記錄
export interface AnimalSuddenDeath {
    id: string
    animal_id: string
    discovered_at: string
    discovered_by: string
    probable_cause?: string
    iacuc_no?: string
    location?: string
    remark?: string
    requires_pathology: boolean
    created_at: string
}

// 血液檢查
export interface BloodTestTemplate {
    id: string
    code: string
    name: string
    default_unit?: string
    reference_range?: string
    default_price?: number
    sort_order: number
    is_active: boolean
    created_at: string
    updated_at: string
}

export interface BloodTestListItem {
    id: string
    animal_id: string
    test_date: string
    lab_name?: string
    remark?: string
    vet_read: boolean
    created_at: string
    created_by_name?: string
    item_count: number
    abnormal_count: number
}

export interface AnimalBloodTestItem {
    id: string
    blood_test_id: string
    template_id?: string
    item_name: string
    result_value?: string
    result_unit?: string
    reference_range?: string
    is_abnormal: boolean
    remark?: string
    sort_order: number
    created_at: string
    /** R30-16: 指向修正後的 row id；NULL 表示 current（最新版） */
    superseded_by_id?: string
    /** R30-16: 此筆被 supersede 的時間 */
    superseded_at?: string
    /** R30-16: 執行修正者 */
    corrected_by?: string
    /** R30-16: 修正原因（GLP §11.10(e)；被 supersede 的舊 row 必填） */
    correction_reason?: string
}

/** R30-16: 修正單筆 item 請求；correction_reason 必填 ≥10 字 */
export interface CorrectBloodTestItemRequest {
    item_name: string
    template_id?: string
    result_value?: string
    result_unit?: string
    reference_range?: string
    is_abnormal: boolean
    remark?: string
    sort_order: number
    correction_reason: string
}

export interface AnimalBloodTestWithItems {
    blood_test: {
        id: string
        animal_id: string
        test_date: string
        lab_name?: string
        remark?: string
        vet_read: boolean
        deleted_at?: string | null
        created_by?: string
        created_at: string
        updated_at: string
    }
    items: AnimalBloodTestItem[]
    created_by_name?: string
}

export interface BloodTestItemInput {
    template_id?: string
    item_name: string
    result_value?: string
    result_unit?: string
    reference_range?: string
    is_abnormal: boolean
    remark?: string
    sort_order: number
}

export interface CreateBloodTestRequest {
    test_date: string
    lab_name?: string
    remark?: string
    items: BloodTestItemInput[]
}

/**
 * R30-16: 更新血檢主表三欄；items 改走 correctItem endpoint。
 * 不再支援 items 整批覆蓋。
 */
export interface UpdateBloodTestRequest {
    test_date?: string
    lab_name?: string
    remark?: string
}

export interface CreateBloodTestTemplateRequest {
    code: string
    name: string
    default_unit?: string
    reference_range?: string
    default_price?: number
    sort_order: number
    panel_id?: string
}

export interface UpdateBloodTestTemplateRequest {
    name?: string
    default_unit?: string
    reference_range?: string
    default_price?: number
    sort_order?: number
    is_active?: boolean
    panel_id?: string
}

// 血液檢查組合
export interface BloodTestPanel {
    id: string
    key: string
    name: string
    icon?: string
    sort_order: number
    is_active: boolean
    items: BloodTestTemplate[]
    created_at: string
    updated_at: string
}

export interface CreateBloodTestPanelRequest {
    key: string
    name: string
    icon?: string
    sort_order?: number
    template_ids?: string[]
}

export interface UpdateBloodTestPanelRequest {
    name?: string
    icon?: string
    sort_order?: number
    is_active?: boolean
}

export interface UpdateBloodTestPanelItemsRequest {
    template_ids: string[]
}

// 血液檢查常用組合（分析頁一鍵選取）
export interface BloodTestPreset {
    id: string
    name: string
    icon?: string
    panel_keys: string[]
    sort_order: number
    is_active: boolean
    created_at: string
    updated_at: string
}

export interface CreateBloodTestPresetRequest {
    name: string
    icon?: string
    panel_keys?: string[]
    sort_order?: number
}

export interface UpdateBloodTestPresetRequest {
    name?: string
    icon?: string
    panel_keys?: string[]
    sort_order?: number
    is_active?: boolean
}

// 動物請求型別
export interface CreateAnimalRequest {
    ear_tag: string
    /** 物種主檔 id。動物種類的真相源，後端由它推導 breed。 */
    species_id?: string
    /** 相容欄位：未帶 species_id 時才會被採用（後端會反查補上 species_id）。兩者皆未提供則 422。 */
    breed?: AnimalBreed
    breed_other?: string
    gender: AnimalGender
    source_id?: string
    birth_date?: string
    entry_date: string
    entry_weight?: number
    pen_location?: string
    pen_id?: string
    pre_experiment_code?: string
    remark?: string
}

export interface UpdateAnimalRequest {
    ear_tag?: string
    status?: AnimalStatus
    breed?: AnimalBreed
    gender?: AnimalGender
    source_id?: string
    birth_date?: string
    entry_date?: string
    entry_weight?: number
    pen_location?: string
    pen_id?: string
    species_id?: string
    pre_experiment_code?: string
    iacuc_no?: string
    experiment_date?: string
    remark?: string
    /** R30-B: optimistic lock。從 query 結果取當前 version 回送防 lost update */
    version?: number
}

/** P2-R4-13: Timeline 可編輯的紀錄類型 */
export type AnimalTimelineRecord = AnimalObservation | AnimalSurgery

/** UpdateAnimalRequest 欄位值（依 key 而異） */
export type UpdateAnimalRequestValue = UpdateAnimalRequest[keyof UpdateAnimalRequest]

/** 可申請修正的欄位 */
export const CORRECTABLE_FIELDS = ['ear_tag', 'birth_date', 'gender', 'breed', 'entry_date'] as const
export type CorrectableField = (typeof CORRECTABLE_FIELDS)[number]

/** 更正誤登離場後可用的狀態 */
export type ExitCorrectionStatus = 'in_experiment' | 'completed' | 'unassigned'

/** 動物欄位修正申請 */
export interface AnimalFieldCorrectionRequest {
    id: string
    animal_id: string
    field_name: string
    old_value: string | null
    new_value: string
    reason: string
    status: 'pending' | 'approved' | 'rejected'
    requested_by: string
    requested_by_name: string | null
    reviewed_by: string | null
    reviewed_at: string | null
    created_at: string
    animal_ear_tag: string | null
    /** 僅 exit_status（更正誤登離場）有值 */
    details?: {
        pen_code: string
        sacrifice_date: string | null
        observations: { id: string; event_date: string; content: string }[]
    } | null
}

/** 建立動物欄位修正申請 */
export interface CreateAnimalFieldCorrectionRequest {
    field_name: string
    new_value: string
    reason: string
    /** field_name 為 exit_status 時必填 */
    exit_status?: { pen_location: string; observation_ids: string[] }
}

/** 審核動物欄位修正申請 */
export interface ReviewAnimalFieldCorrectionRequest {
    approved: boolean
    reject_reason?: string
}

export interface BatchAssignAnimalsRequest {
    animal_ids: number[]
    iacuc_no: string
}

export interface BatchStartExperimentRequest {
    animal_ids: number[]
}

// 血液檢查分析原始列
export interface BloodTestAnalysisRow {
    animal_id: string
    ear_tag: string
    iacuc_no?: string
    test_date: string
    lab_name?: string
    item_name: string
    template_code?: string
    result_value?: string
    result_unit?: string
    reference_range?: string
    is_abnormal: boolean
}

// ============================================
// 轉讓流程
// ============================================

export type AnimalTransferStatus = 'pending' | 'vet_evaluated' | 'plan_assigned' | 'pi_approved' | 'completed' | 'rejected'

/** 轉讓狀態名稱（getter 版；沿用 `animalActions.transfer.status.*`） */
export const transferStatusNames: Record<AnimalTransferStatus, string> = createLabelMap(
    'animalActions.transfer.status',
    ['pending', 'vet_evaluated', 'plan_assigned', 'pi_approved', 'completed', 'rejected'],
)

/** 轉讓類型：external = 轉給其他機構（完成時清空欄位），internal = 仍在機構內（保留欄位） */
export type TransferType = 'external' | 'internal'

/** 轉讓類型名稱（getter 版；沿用 `animalActions.transfer.type.*`） */
export const transferTypeNames: Record<TransferType, string> = createLabelMap(
    'animalActions.transfer.type',
    ['external', 'internal'],
)

export interface AnimalTransfer {
    id: string
    animal_id: string
    from_iacuc_no: string
    /** internal：轉入計畫；external：對方機構的計畫編號（可能沒有） */
    to_iacuc_no?: string
    /** external 專用：接收機構名稱 */
    to_institution?: string
    status: AnimalTransferStatus
    /** 轉讓類型：external = 轉給其他機構，internal = 仍在機構內。舊資料可能無此欄位，視為 internal */
    transfer_type?: TransferType
    initiated_by: string
    reason: string
    remark?: string
    rejected_by?: string
    rejected_reason?: string
    completed_at?: string
    created_at: string
    updated_at: string
}

export interface TransferVetEvaluation {
    id: string
    transfer_id: string
    vet_id: string
    health_status: string
    is_fit_for_transfer: boolean
    conditions?: string
    evaluated_at: string
}

// 轉讓 DTO
export interface CreateTransferRequest {
    reason: string
    remark?: string
    /** 轉讓類型：external = 轉給其他機構（完成時清空欄位），internal = 仍在機構內。預設 internal */
    transfer_type?: TransferType
}

export interface VetEvaluateTransferRequest {
    health_status: string
    is_fit_for_transfer: boolean
    conditions?: string
}

export interface AssignTransferPlanRequest {
    /** internal 必填 */
    to_iacuc_no?: string
    /** external 必填 */
    to_institution?: string
}

export interface RejectTransferRequest {
    reason: string
}

// IACUC 變更事件（時間軸用）
export interface AnimalEvent {
    id: string
    event_type: string
    actor_name?: string
    /** IACUC 變更事件的舊值；`iacuc_no` 為 null 代表原本沒有。 */
    before_data?: { iacuc_no?: string | null } | null
    /**
     * IACUC 變更事件的新值。首次分配時另帶 `experiment_date`（YYYY-MM-DD，實際分配日期）；
     * 之後轉換計畫與歷史事件沒有。
     */
    after_data?: { iacuc_no?: string | null; experiment_date?: string | null } | null
    /** 系統寫入這筆稽核紀錄的時間（不可修改），不一定等於事情實際發生的日期。 */
    created_at: string
    /**
     * 補登的實際變更日期（YYYY-MM-DD）。**只代表補登的日期**，沒補登過為 null；
     * 首次分配事件原本就帶的日期仍在 `after_data.experiment_date`。
     */
    actual_date?: string | null
    /** 補登資訊（補登人、時間、原因）；沒補登過為 null。 */
    backfill?: IacucEventBackfill | null
}

/** IACUC 變更事件的補登資訊 */
export interface IacucEventBackfill {
    by_name?: string | null
    /** 補登時間（ISO 8601） */
    at: string
    reason: string
}

/** 為 IACUC 變更事件補登實際日期（只新增不覆蓋，再補登一次以最新一筆為準）。 */
export interface BackfillIacucEventDateRequest {
    /** 實際變更日期（YYYY-MM-DD） */
    actual_date: string
    /** 補登原因（必填，最多 500 字） */
    reason: string
}

export interface BackfillIacucEventDateResponse {
    event_id: string
    actual_date: string
    backfill: IacucEventBackfill
}
