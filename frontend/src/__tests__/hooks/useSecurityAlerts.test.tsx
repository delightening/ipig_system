import { act, renderHook } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const { get, toast } = vi.hoisted(() => ({ get: vi.fn(), toast: vi.fn() }))
vi.mock('@/lib/api', () => ({ default: { get } }))
vi.mock('@/components/ui/use-toast', () => ({ toast }))
vi.mock('@/stores/auth', () => {
  const state = { isAdmin: () => true, isAuthenticated: true, accessTokenExpiresAt: null }
  return { useAuthStore: Object.assign(() => state, { getState: () => state }) }
})

import { useSecurityAlerts } from '@/hooks/useSecurityAlerts'

const alert = (id: string) => ({
  id,
  alert_type: 'brute_force',
  severity: 'critical',
  title: id,
  description: null,
  created_at: '',
})

/** 依序回傳每次輪詢的結果，回傳全部輪詢後跳過的通知標題。 */
async function pollThrough(polls: ReturnType<typeof alert>[][]) {
  for (const data of polls) get.mockResolvedValueOnce({ data })
  const client = new QueryClient()
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  )
  const { unmount } = renderHook(() => useSecurityAlerts(), { wrapper })
  await act(() => vi.advanceTimersByTimeAsync(1_000))
  for (let i = 1; i < polls.length; i++) await act(() => vi.advanceTimersByTimeAsync(30_000))
  unmount()
  return toast.mock.calls.map(([arg]) => arg.title)
}

beforeEach(() => {
  vi.useFakeTimers()
  get.mockReset()
  toast.mockReset()
})
afterEach(() => vi.useRealTimers())

it('開頁時沒有警報，之後的第一則就要通知', async () => {
  expect(await pollThrough([[], [alert('A')]])).toEqual(['🔔 A'])
})

it('開頁時已存在的警報不通知，之後新增的才通知', async () => {
  expect(await pollThrough([[alert('A')], [alert('A'), alert('B')]])).toEqual(['🔔 B'])
})
