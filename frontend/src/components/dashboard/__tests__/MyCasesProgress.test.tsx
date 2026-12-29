import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router-dom'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (k: string, o?: object) => (o ? `${k} ${JSON.stringify(o)}` : k),
  }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const get = vi.hoisted(() => vi.fn())
vi.mock('@/lib/api', () => ({ default: { get } }))

import { MyCasesProgress } from '@/components/dashboard/MyCasesProgress'

const base = {
  title: '試驗',
  sponsor_name: '單位',
  pigs_approved: 5,
  pigs_used: 2,
  stage: 'running',
  overdue_days: 0,
}

const renderWidget = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <MyCasesProgress />
      </MemoryRouter>
    </QueryClientProvider>,
  )

describe('MyCasesProgress', () => {
  afterEach(() => vi.useRealTimers())

  it('逾期的案子連到附件頁補延期信件，未逾期的以台灣日期算剩餘天數', async () => {
    // UTC 仍是 12/29，台灣已是 12/30
    vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-29T23:30:00Z') })
    get.mockResolvedValue({
      data: [
        { ...base, id: 'a', iacuc_no: 'PIG-1', end_date: '2026-12-20', overdue_days: 10 },
        { ...base, id: 'b', iacuc_no: 'PIG-2', end_date: '2027-01-09' },
      ],
    })
    renderWidget()

    expect(await screen.findByText('PIG-1')).toBeInTheDocument()
    expect(screen.getByText(/projects\.overdue \{"days":10\}/)).toBeInTheDocument()
    expect(screen.getByText(/projects\.daysLeft \{"days":10\}/)).toBeInTheDocument()
    const evidence = screen.getAllByText('dashboard.widgets.projects.addEvidence')
    expect(evidence).toHaveLength(1)
    expect(evidence[0]).toHaveAttribute('href', '/protocols/a?tab=attachments')
  })

  it('沒有負責的案子時不顯示區塊', async () => {
    get.mockResolvedValue({ data: [] })
    const { container } = renderWidget()
    await vi.waitFor(() => expect(get).toHaveBeenCalledWith('/my-projects/progress'))
    expect(container).toBeEmptyDOMElement()
  })
})
