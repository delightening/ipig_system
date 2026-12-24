import api from './client'
import type { Protocol } from '@/types/aup'

export interface SignRecordRequest {
  password?: string
  signature_type?: string
  handwriting_svg?: string
  stroke_data?: object[]
}

export interface SignRecordResponse {
  signature_id: string
  signed_at: string
  is_locked: boolean
}

export interface SignatureInfo {
  id: string
  signature_type: string
  signer_name: string | null
  signed_at: string
  signature_method: string | null
  handwriting_svg: string | null
}

export interface SignatureStatusResponse {
  is_signed: boolean
  is_locked: boolean
  signatures: SignatureInfo[]
}

/** 結案雙簽的哪一欄；對應後端兩支分開的端點 */
export type ClosureSide = 'pi' | 'sd'

export interface ClosureSignature {
  signer_name: string | null
  signed_at: string
}

export interface ProtocolClosureStatus {
  pi: ClosureSignature | null
  sd: ClosureSignature | null
  can_sign_pi: boolean
  can_sign_sd: boolean
}

export const signatureApi = {
  signSacrifice: (sacrificeId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/sacrifice/${sacrificeId}`, data),
  getSacrificeStatus: (sacrificeId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/sacrifice/${sacrificeId}`),

  signObservation: (observationId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/observation/${observationId}`, data),

  signEuthanasia: (orderId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/euthanasia/${orderId}`, data),
  getEuthanasiaStatus: (orderId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/euthanasia/${orderId}`),

  signTransfer: (transferId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/transfer/${transferId}`, data),
  getTransferStatus: (transferId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/transfer/${transferId}`),

  signProtocol: (protocolId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/protocol/${protocolId}`, data),
  getProtocolStatus: (protocolId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/protocol/${protocolId}`),

  getProtocolClosureStatus: (protocolId: string) =>
    api.get<ProtocolClosureStatus>(`/signatures/protocol-closure/${protocolId}`),
  /** 第二簽落地時後端會同時結案，故回傳更新後的計畫 */
  signProtocolClosure: (protocolId: string, side: ClosureSide, data: SignRecordRequest) =>
    api.post<Protocol>(`/signatures/protocol-closure/${protocolId}/${side}`, data),

  signDisposalApplicant: (disposalId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/disposal/${disposalId}/applicant`, data),
  signDisposalApprover: (disposalId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/disposal/${disposalId}/approver`, data),
  getDisposalStatus: (disposalId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/disposal/${disposalId}`),

  signMaintenanceReviewer: (recordId: string, data: SignRecordRequest) =>
    api.post<SignRecordResponse>(`/signatures/maintenance/${recordId}/reviewer`, data),
  getMaintenanceStatus: (recordId: string) =>
    api.get<SignatureStatusResponse>(`/signatures/maintenance/${recordId}`),
}
