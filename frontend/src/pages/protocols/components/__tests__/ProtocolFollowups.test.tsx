import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { MemoryRouter } from 'react-router-dom'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (k: string) => k, i18n: { language: 'zh-TW' } }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const { get, post } = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }))
vi.mock('@/lib/api/client', () => ({ default: { get, post } }))

import { parseFollowupLines } from '@/lib/api/protocolFollowups'
import { ProtocolFollowupsCard } from '../ProtocolFollowupsCard'
import { ProtocolFollowupsTab } from '../ProtocolFollowupsTab'

const wrap = (ui: React.ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>{ui}</MemoryRouter>
    </QueryClientProvider>,
  )

beforeEach(() => {
  get.mockReset()
  post.mockReset()
})

describe('parseFollowupLines', () => {
  it('只寫數字時補 PIG-，讀不懂的行列出來', () => {
    expect(parseFollowupLines('115000 補信件\n\npig-115001：更新 結束日\n請大家更新')).toEqual({
      items: [
        { iacuc_no: 'PIG-115000', content: '補信件' },
        { iacuc_no: 'PIG-115001', content: '更新 結束日' },
      ],
      invalid: ['請大家更新'],
    })
  })
})

describe('ProtocolFollowupsTab', () => {
  it('送出清單並列出沒放進去的計畫', async () => {
    get.mockResolvedValue({ data: [] })
    post.mockResolvedValue({
      data: [
        { iacuc_no: 'PIG-115000', outcome: 'created', director_name: '甲' },
        { iacuc_no: 'PIG-115999', outcome: 'not_found', director_name: null },
      ],
    })
    wrap(<ProtocolFollowupsTab />)
    fireEvent.change(screen.getByRole('textbox'), { target: { value: '115000 a\n115999 b' } })
    expect(screen.getByRole('button')).toBeDisabled() // 沒填期限不能送
    fireEvent.change(screen.getByLabelText('protocolPages.followups.dueLabel'), { target: { value: '2099-01-20' } })
    fireEvent.click(screen.getByRole('button'))

    expect(await screen.findByText(/PIG-115999.*outcome\.not_found/)).toBeInTheDocument()
    expect(post).toHaveBeenCalledWith('/protocol-followups', {
      due_on: '2099-01-20',
      items: [
        { iacuc_no: 'PIG-115000', content: 'a' },
        { iacuc_no: 'PIG-115999', content: 'b' },
      ],
    })
  })
})

describe('ProtocolFollowupsCard', () => {
  it('按「已更新」後項目消失', async () => {
    get.mockResolvedValueOnce({ data: [{ id: 'f1', content: '補延期信件', due_on: '2020-01-20' }] }).mockResolvedValue({ data: [] })
    post.mockResolvedValue({ data: null })
    wrap(<ProtocolFollowupsCard protocolId="p1" />)
    expect(await screen.findByText('補延期信件')).toBeInTheDocument()
    expect(screen.getByText(/followups\.overdue/)).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button'))
    await waitFor(() => expect(screen.queryByText('補延期信件')).not.toBeInTheDocument())
    expect(post).toHaveBeenCalledWith('/protocol-followups/f1/complete')
  })
})
