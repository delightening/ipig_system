import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (k: string) => k }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const get = vi.hoisted(() => vi.fn())
vi.mock('@/lib/api', () => ({ default: { get } }))

import { StaffAttendanceWidget } from '@/components/dashboard/StaffAttendanceWidget'

describe('StaffAttendanceWidget', () => {
  afterEach(() => vi.useRealTimers())

  it('查詢台灣當天的全員出勤（#327）', async () => {
    // UTC 仍是前一天，台灣已是 12/26 早上 7:30
    vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-25T23:30:00Z') })
    get.mockResolvedValue({
      data: {
        data: [
          { user_name: '王甲', clock_in_time: null, clock_out_time: null, status: 'normal' },
          { user_name: '陳乙', clock_in_time: null, clock_out_time: null, status: 'normal' },
        ],
      },
    })
    render(
      <QueryClientProvider client={new QueryClient()}>
        <StaffAttendanceWidget />
      </QueryClientProvider>,
    )

    expect(await screen.findByText('陳乙')).toBeInTheDocument()
    const params = new URL(get.mock.calls[0][0], 'http://x').searchParams
    expect(params.get('view_all')).toBe('true')
    expect(params.get('from')).toBe('2026-12-26')
    expect(params.get('to')).toBe('2026-12-26')
  })
})
