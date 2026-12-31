/** 「我的計劃」點聯絡人 → 顯示該計畫的主持人與委託單位聯絡資料。 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router-dom'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))
const { apiGet } = vi.hoisted(() => ({ apiGet: vi.fn() }))
vi.mock('@/lib/api', () => ({ default: { get: apiGet, post: vi.fn() } }))
vi.mock('@/components/dashboard', () => ({ RoleWelcomeGuide: () => null }))

import { MyProjectsPage } from '@/pages/my-projects/MyProjectsPage'

const project = { id: 'p1', iacuc_no: 'PIG-1', title: '測試計畫', status: 'APPROVED', pi_name: '王主持' }

function openContact(detail: () => Promise<unknown>) {
  apiGet.mockImplementation((url: string) =>
    url === '/my-projects' ? Promise.resolve({ data: [project] }) : detail(),
  )
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter><MyProjectsPage /></MemoryRouter>
    </QueryClientProvider>,
  )
}

describe('MyProjectsPage 聯絡人', () => {
  beforeEach(() => { apiGet.mockReset() })

  it('點名字後列出主持人與委託單位聯絡人，多筆 email 各自成連結', async () => {
    openContact(() => Promise.resolve({
      data: {
        pi_name: '王主持', pi_email: 'pi@example.com', pi_organization: '測試大學',
        protocol: { working_content: { basic: {
          pi: { phone: '02-1234', phone_ext: '56', address: '台北市' },
          sponsor: { contact_person: '李聯絡', contact_phone: '03-9999', contact_email: 'a@example.com;b@example.com' },
        } } },
      },
    }))
    fireEvent.click((await screen.findAllByRole('button', { name: '王主持' }))[0])

    const dialog = within(await screen.findByRole('dialog'))
    expect(await dialog.findByText('02-1234 #56')).toBeInTheDocument()
    expect(dialog.getByText('李聯絡')).toBeInTheDocument()
    expect(dialog.getByText('測試大學')).toBeInTheDocument()
    expect(dialog.getAllByRole('link').map((a) => a.getAttribute('href'))).toEqual([
      'mailto:pi@example.com', 'mailto:a@example.com', 'mailto:b@example.com',
    ])
    expect(apiGet).toHaveBeenCalledWith('/protocols/p1')
  })

  it('計畫書沒有內容時不崩潰，缺的欄位顯示 -', async () => {
    openContact(() => Promise.resolve({ data: { pi_name: '王主持', protocol: {} } }))
    fireEvent.click((await screen.findAllByRole('button', { name: '王主持' }))[0])
    const dialog = within(await screen.findByRole('dialog'))
    expect((await dialog.findAllByText('-')).length).toBe(7)
  })

  it('讀取失敗時顯示錯誤', async () => {
    openContact(() => Promise.reject(new Error('x')))
    fireEvent.click((await screen.findAllByRole('button', { name: '王主持' }))[0])
    expect(await screen.findByRole('alert')).toBeInTheDocument()
  })
})
