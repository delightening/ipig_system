// 受控文件（含 SOP）API

import api from './client'
import type { SignRecordRequest } from './signature'

export interface ControlledDocument {
  id: string
  doc_number: string
  title: string
  doc_type: string
  category: string | null
  description: string | null
  /** 編輯中的版次；version_label 是同一版次的文字（例如 B） */
  current_version: number
  version_label: string | null
  /** 同仁目前閱讀的版次；從未核准過時為 null */
  released_version: number | null
  released_version_label: string | null
  has_file: boolean
  /** 已簽閱目前發行版次的人數 */
  ack_count: number
  status: string
  effective_date: string | null
  review_due_date: string | null
  owner_id: string | null
  owner_name: string | null
  approved_by: string | null
  approved_at: string | null
  retention_years: number | null
  created_at: string
  updated_at: string
}

export interface DocumentRevision {
  id: string
  document_id: string
  version: number
  version_label: string | null
  change_summary: string
  revised_by: string | null
  reviewed_by: string | null
  approved_by: string | null
  approved_at: string | null
  file_path: string | null
  created_at: string
}

export interface DocumentAcknowledgment {
  user_id: string
  user_name: string
  version_acknowledged: number
  acknowledged_at: string
}

export interface ControlledDocumentDetail {
  document: ControlledDocument
  revisions: DocumentRevision[]
  acknowledgments: DocumentAcknowledgment[]
}

export interface ReleasedDocument {
  id: string
  doc_number: string
  title: string
  doc_type: string
  category: string | null
  version: number
  version_label: string | null
  change_summary: string
  approved_at: string | null
  has_file: boolean
  my_acknowledged_at: string | null
}

export interface CreateControlledDocumentPayload {
  doc_number?: string
  title: string
  doc_type: string
  version_label?: string
  category?: string
  description?: string
  effective_date?: string
  review_due_date?: string
  retention_years?: number
}

export type UpdateControlledDocumentPayload = Partial<
  Omit<CreateControlledDocumentPayload, 'doc_number' | 'doc_type' | 'version_label'>
> & { status?: string }

/** 版次的顯示文字：有版次文字就用文字，否則用 v1、v2 */
export const documentVersionText = (version: number, label: string | null | undefined) =>
  label || `v${version}`

export const listControlledDocuments = async (params?: {
  doc_type?: string
  status?: string
  category?: string
}) => {
  const res = await api.get<{ data: ControlledDocument[] }>('/admin/documents', { params })
  return res.data.data
}

export const getControlledDocument = async (id: string) => {
  const res = await api.get<ControlledDocumentDetail>(`/admin/documents/${id}`)
  return res.data
}

export const createControlledDocument = async (payload: CreateControlledDocumentPayload) => {
  const res = await api.post<ControlledDocument>('/admin/documents', payload)
  return res.data
}

export const updateControlledDocument = async (id: string, payload: UpdateControlledDocumentPayload) => {
  const res = await api.put<ControlledDocument>(`/admin/documents/${id}`, payload)
  return res.data
}

export const uploadControlledDocument = async (id: string, file: File) => {
  const form = new FormData()
  form.append('file', file)
  await api.post(`/admin/documents/${id}/upload`, form)
}

export const approveControlledDocument = async (id: string, payload: SignRecordRequest) => {
  const res = await api.post<ControlledDocument>(`/admin/documents/${id}/approve`, payload)
  return res.data
}

export const createRevision = async (id: string, payload: { change_summary: string; version_label?: string }) => {
  const res = await api.post<DocumentRevision>(`/admin/documents/${id}/revisions`, payload)
  return res.data
}

export const listReleasedDocuments = async () => {
  const res = await api.get<{ data: ReleasedDocument[] }>('/released-documents')
  return res.data.data
}

export const acknowledgeDocument = async (id: string) => {
  const res = await api.post(`/released-documents/${id}/acknowledge`)
  return res.data
}
