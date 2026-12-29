import { taipeiDayKey } from '@/lib/waitingDays'

import api from './client'

export interface ProtocolFollowup {
  id: string
  protocol_id: string
  iacuc_no: string | null
  director_name: string | null
  content: string
  /** 期限（台灣日期 YYYY-MM-DD） */
  due_on: string
  created_at: string
  completed_at: string | null
  completed_by_name: string | null
}

export type FollowupOutcome = 'created' | 'due_changed' | 'duplicate' | 'not_found' | 'not_active' | 'no_director'

export interface FollowupResult {
  iacuc_no: string
  outcome: FollowupOutcome
  director_name: string | null
}

export interface FollowupInput {
  iacuc_no: string
  content: string
}

/** 逾期幾天；沒逾期為 0 以下 */
export const followupOverdueDays = (dueOn: string) =>
  Math.round((Date.parse(taipeiDayKey(new Date())) - Date.parse(dueOn)) / 86_400_000)

/** 全部未完成與近 30 天完成的更新提醒（需可推進計畫狀態） */
export const listProtocolFollowups = async () =>
  (await api.get<ProtocolFollowup[]>('/protocol-followups')).data

export const createProtocolFollowups = async (req: { due_on: string; items: FollowupInput[] }) =>
  (await api.post<FollowupResult[]>('/protocol-followups', req)).data

/** 某計畫未完成的更新提醒；不是負責人或行政時為空 */
export const getOpenProtocolFollowups = async (protocolId: string) =>
  (await api.get<ProtocolFollowup[]>(`/protocols/${protocolId}/followups`)).data

export const completeProtocolFollowup = async (id: string) => {
  await api.post(`/protocol-followups/${id}/complete`)
}

/**
 * 把貼上的清單拆成一行一筆：「編號 內容」，中間可用空白、逗號、冒號或 Tab。
 * 只寫數字（115006）時補上 PIG-；讀不懂的行回傳在 invalid，不靜默略過。
 */
export function parseFollowupLines(text: string): { items: FollowupInput[]; invalid: string[] } {
  const items: FollowupInput[] = []
  const invalid: string[] = []
  for (const raw of text.split('\n')) {
    const line = raw.trim()
    if (!line) continue
    const match = /^([A-Za-z]+-)?(\d[\w-]*)[\s:：,，、]+(\S.*)$/.exec(line)
    if (match) {
      items.push({ iacuc_no: `${match[1] ?? 'PIG-'}${match[2]}`.toUpperCase(), content: match[3] })
    } else {
      invalid.push(line)
    }
  }
  return { items, invalid }
}
