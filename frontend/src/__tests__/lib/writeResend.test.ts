import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { AxiosError } from 'axios'
import type { InternalAxiosRequestConfig } from 'axios'
import api from '@/lib/api/client'
import { IDEMPOTENCY_KEY_HEADER } from '@/hooks/useIdempotencyKey'

/** 前 `failures` 次回 503，之後成功；記下每次實際送出的請求。 */
function busyServer(failures: number) {
  const sent: InternalAxiosRequestConfig[] = []
  const adapter = async (config: InternalAxiosRequestConfig) => {
    sent.push(config)
    if (sent.length > failures) {
      return { data: 'ok', status: 200, statusText: 'OK', headers: {}, config }
    }
    const response = { data: {}, status: 503, statusText: '', headers: { 'retry-after': '2' }, config }
    throw new AxiosError('busy', '503', config, undefined, response)
  }
  return { sent, adapter }
}

describe('503 時的自動重送', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it.each(['post', 'put', 'patch', 'delete'] as const)('%s 不自動重送，避免重複寫入', async (method) => {
    const { sent, adapter } = busyServer(1)
    const result = api.request({ method, url: '/things', adapter }).catch((e: AxiosError) => e)
    await vi.runAllTimersAsync()

    expect((await result as AxiosError).response?.status).toBe(503)
    expect(sent).toHaveLength(1)
  })

  it('讀取照舊重試', async () => {
    const { sent, adapter } = busyServer(2)
    const result = api.get('/things', { adapter })
    await vi.runAllTimersAsync()

    expect((await result).data).toBe('ok')
    expect(sent).toHaveLength(3)
  })

  it('帶識別碼的寫入可以重送，且沿用同一個識別碼', async () => {
    const { sent, adapter } = busyServer(1)
    const result = api.post('/things', {}, { adapter, headers: { [IDEMPOTENCY_KEY_HEADER]: 'k1' } })
    await vi.runAllTimersAsync()

    expect((await result).data).toBe('ok')
    expect(sent.map((c) => c.headers.get(IDEMPOTENCY_KEY_HEADER))).toEqual(['k1', 'k1'])
  })
})
