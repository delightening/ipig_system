import api from './client'

/** 後端 `EuthanasiaOrderStatus`（serde snake_case） */
export type EuthanasiaOrderStatus =
  | 'pending_pi'
  | 'approved'
  | 'appealed'
  | 'chair_arbitration'
  | 'executed'
  | 'cancelled'

/** 後端 `EuthanasiaOrderResponse` */
export interface EuthanasiaOrder {
  id: string
  animal_id: string
  vet_user_id: string
  pi_user_id: string
  reason: string
  status: EuthanasiaOrderStatus
  deadline_at: string
  pi_responded_at: string | null
  executed_at: string | null
  executed_by: string | null
  created_at: string
  updated_at: string
  /** 樂觀鎖版本號，寫入時原樣帶回 */
  version: number
  animal_ear_tag?: string | null
  animal_iacuc_no?: string | null
  vet_name?: string | null
  pi_name?: string | null
  executed_by_name?: string | null
  /** 執行時在場的第二位合格人員（AD-04-03 §6.4.1） */
  witness_name?: string | null
}

/** 後端 `EuthanasiaExecutor`：可執行安樂死的在職人員 */
export interface EuthanasiaExecutor {
  id: string
  display_name: string
}

/** 後端 `EuthanasiaAppealSummary`：每張單最新一筆暫緩申請 */
export interface EuthanasiaAppealSummary {
  id: string
  reason: string
  /** null = 申請暫緩當下找不到主席，尚無指定裁決者 */
  chair_user_id: string | null
  chair_name: string | null
  chair_decision: string | null
  chair_decided_at: string | null
  chair_deadline_at: string | null
  created_at: string
  version: number
}

/** 後端 `EuthanasiaOrderActions`：由後端依目前使用者算好，前端只負責顯示按鈕 */
export interface EuthanasiaOrderActions {
  can_respond: boolean
  can_decide: boolean
  can_execute: boolean
  can_withdraw: boolean
}

/** 後端 `EuthanasiaOrderDetail` */
export interface EuthanasiaOrderDetail extends EuthanasiaOrder {
  appeal: EuthanasiaAppealSummary | null
  actions: EuthanasiaOrderActions
}

/** 簽章欄位。密碼必填（後端 SEC-BIZ-3），手寫簽名為加簽 */
export interface EuthanasiaSignature {
  password: string
  handwriting_svg?: string
  stroke_data?: object[]
}

export type ChairDecision = 'approve_appeal' | 'reject_appeal'

export const euthanasiaApi = {
  getOrder: (orderId: string) => api.get<EuthanasiaOrder>(`/euthanasia/orders/${orderId}`),
  listByAnimal: (animalId: string) =>
    api.get<EuthanasiaOrderDetail[]>(`/euthanasia/orders/by-animal/${animalId}`),
  listTodo: () => api.get<EuthanasiaOrderDetail[]>('/euthanasia/orders/todo'),
  approve: (orderId: string, body: EuthanasiaSignature & { version: number }) =>
    api.post<EuthanasiaOrder>(`/euthanasia/orders/${orderId}/approve`, body),
  appeal: (orderId: string, body: { reason: string; version: number }) =>
    api.post(`/euthanasia/orders/${orderId}/appeal`, body),
  decide: (
    appealId: string,
    body: EuthanasiaSignature & { decision: ChairDecision; comment?: string; version: number },
  ) => api.post(`/euthanasia/appeals/${appealId}/decide`, body),
  listExecutors: () => api.get<EuthanasiaExecutor[]>('/euthanasia/executors'),
  execute: (
    orderId: string,
    body: EuthanasiaSignature & { witness_user_id: string; version: number },
  ) =>
    api.post<EuthanasiaOrder>(`/euthanasia/orders/${orderId}/execute`, body),
  withdraw: (orderId: string, body: { reason: string; version: number }) =>
    api.post<EuthanasiaOrder>(`/euthanasia/orders/${orderId}/withdraw`, body),
}
