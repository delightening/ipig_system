import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { AxiosError, type AxiosResponse } from 'axios'
import type { ReactElement } from 'react'
import { MemoryRouter, Route, Routes } from 'react-router-dom'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (k: string) => k, i18n: { language: 'zh-TW' } }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))
const { load } = vi.hoisted(() => ({ load: vi.fn() }))
vi.mock('@/lib/api', async (original) => ({
  ...(await original<object>()),
  default: { get: load },
  signatureApi: { getProtocolClosureStatus: load },
  amendmentApi: { get: load, getAssignments: load, getHistory: load },
}))
vi.mock('@/stores/auth', () => ({
  useAuthStore: Object.assign(() => ({ user: { id: 'u-1' }, isInitialized: true }), {
    getState: () => ({ isAuthenticated: false }),
  }),
  useAuthUser: () => ({ id: 'u-1', roles: [] }),
  useAuthHasPermission: () => () => false,
}))

import { ActionRequiredDropdown } from '@/components/layout/ActionRequiredDropdown'
import { AmendmentDetailPage } from '@/pages/amendments/AmendmentDetailPage'
import { MyAmendmentsPage } from '@/pages/amendments/MyAmendmentsPage'
import { BatchNumberSelect } from '@/pages/documents/components/BatchNumberSelect'
import { StockLedgerPage } from '@/pages/inventory/StockLedgerPage'
import { ProtocolClosureCard } from '@/pages/protocols/components/ProtocolClosureCard'
import type { Protocol } from '@/lib/api'

const renderScreen = (ui: ReactElement) =>
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <MemoryRouter initialEntries={['/a-1']}>
        <Routes>
          <Route path="/:id" element={ui} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )

const httpError = (status: number) =>
  new AxiosError('x', undefined, undefined, undefined, { status, data: {} } as AxiosResponse)

// 大括號不可省：beforeEach 回傳的函式會被當成收尾動作執行
beforeEach(() => {
  load.mockReset()
})

describe('讀取失敗時顯示錯誤，不顯示成沒有資料', () => {
  it.each([
    [
      '結案簽章',
      <ProtocolClosureCard key="a" protocol={{ id: 'p-1', status: 'APPROVED' } as Protocol} />,
      undefined,
    ],
    ['變更申請清單', <MyAmendmentsPage key="b" />, 'amendments.noData'],
    ['庫存異動', <StockLedgerPage key="c" />, 'erpDocs.inventory.ledger.empty'],
    [
      '銷貨批號',
      <BatchNumberSelect
        key="d"
        productId="p"
        warehouseId="w"
        batchNo=""
        docType="SO"
        onBatchChange={() => {}}
      />,
      undefined,
    ],
  ])('%s', async (_name, ui, emptyText) => {
    load.mockRejectedValue(httpError(500))
    renderScreen(ui)
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    if (emptyText) expect(screen.queryByText(emptyText)).not.toBeInTheDocument()
  })

  it('變更申請清單重試成功後，錯誤消失並顯示空狀態', async () => {
    load.mockRejectedValueOnce(httpError(500)).mockResolvedValue({ data: [] })
    renderScreen(<MyAmendmentsPage />)
    fireEvent.click(await screen.findByRole('button', { name: 'common.retry' }))
    expect(await screen.findByText('amendments.noData')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('待處理數量讀不到時顯示問號，打開清單不說「沒有待辦」', async () => {
    load.mockRejectedValue(httpError(500))
    renderScreen(<ActionRequiredDropdown />)
    expect(await screen.findByTestId('action-required-count-failed')).toBeInTheDocument()
    fireEvent.click(screen.getByTestId('action-required-bell'))
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    expect(screen.queryByText('common.noActionRequired')).not.toBeInTheDocument()
  })
})

describe('變更申請內容頁', () => {
  it.each([
    [404, true],
    [500, false],
  ])('後端回 %i 時，是否顯示「找不到」：%s', async (status, notFound) => {
    load.mockRejectedValue(httpError(status))
    renderScreen(<AmendmentDetailPage />)
    await waitFor(() =>
      expect(screen.queryByText('common.loading') ?? document.querySelector('.animate-spin')).toBeNull(),
    )
    expect(!!screen.queryByText('amendments.decision.notFound')).toBe(notFound)
    expect(!!screen.queryByRole('alert')).toBe(!notFound)
  })
})
