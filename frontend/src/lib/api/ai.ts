import api from './client'

export interface AiApiKeyInfo {
  id: string
  name: string
  key_prefix: string
  scopes: string[]
  is_active: boolean
  expires_at: string | null
  last_used_at: string | null
  usage_count: number
  rate_limit_per_minute: number
  created_at: string
  todo_user_name: string | null
}

export interface CreateAiApiKeyRequest {
  name: string
  scopes: string[]
  expires_at?: string | null
  rate_limit_per_minute: number
  /** 桌面儀表要顯示誰的待處理清單；null = 不顯示待辦 */
  todo_user_id: string | null
}

export interface CreateAiApiKeyResponse {
  id: string
  name: string
  api_key: string
  scopes: string[]
  expires_at: string | null
  rate_limit_per_minute: number
  created_at: string
}

export const aiApi = {
  listKeys: () =>
    api.get<AiApiKeyInfo[]>('/ai/admin/keys').then(r => r.data),

  createKey: (req: CreateAiApiKeyRequest) =>
    api.post<CreateAiApiKeyResponse>('/ai/admin/keys', req).then(r => r.data),

  toggleKey: (id: string, is_active: boolean) =>
    api.put(`/ai/admin/keys/${id}/toggle`, { is_active }),

  deleteKey: (id: string) =>
    api.delete(`/ai/admin/keys/${id}`),
}
