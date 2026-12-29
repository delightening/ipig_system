/** 各頁的返回鍵在沒有上一頁時（新分頁、直接打開網址）要有地方可去。用真的瀏覽器歷程測。 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { ReactElement } from 'react'
import { createBrowserRouter, RouterProvider } from 'react-router-dom'
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { RequirePermission } from '@/components/auth/RequirePermission'
import api from '@/lib/api'
import type { User } from '@/lib/api'
import i18n from '@/lib/i18n'
import { WarehouseReportPage } from '@/pages/inventory/WarehouseReportPage'
import { NotFoundPage } from '@/pages/NotFoundPage'
import { PrivacyPolicyPage } from '@/pages/PrivacyPolicyPage'
import { ProtocolEditPage } from '@/pages/protocols/ProtocolEditPage'
import { TermsOfServicePage } from '@/pages/TermsOfServicePage'
import { useAuthStore } from '@/stores/auth'

const responses: Record<string, unknown> = {
  '/hr/staff': [],
  '/protocols/assignable-users': [],
  '/protocols/p1': {
    protocol: { id: 'p1', protocol_no: 'P-1', title: '計畫', status: 'DRAFT', version: 1, working_content: {} },
  },
  '/warehouses/w1/report': {
    warehouse: { id: 'w1', code: 'W1', name: '儲藏室' },
    summary: { total_locations: 0, total_items: 0, total_qty: '0', total_value: '0' },
    locations: [],
  },
}

type Case = [name: string, path: string, url: string, element: ReactElement, fallback: string]
const cases: Case[] = [
  ['計畫編輯', '/protocols/:id/edit', '/protocols/p1/edit', <ProtocolEditPage />, '/protocols/p1'],
  ['新增計畫', '/protocols/new', '/protocols/new', <ProtocolEditPage />, '/protocols'],
  ['倉庫報表', '/inventory/warehouse-report/:warehouseId', '/inventory/warehouse-report/w1', <WarehouseReportPage />, '/warehouses'],
  ['隱私權政策', '/privacy', '/privacy', <PrivacyPolicyPage />, '/'],
  ['服務條款', '/terms', '/terms', <TermsOfServicePage />, '/'],
  ['找不到頁面', '/nowhere', '/nowhere', <NotFoundPage />, '/'],
  ['沒有權限', '/secret', '/secret', <RequirePermission permission="x">內容</RequirePermission>, '/'],
]

let router: ReturnType<typeof createBrowserRouter>

function openAt(url: string, path: string, element: ReactElement) {
  // state 為 null 就是新分頁剛打開網址的樣子
  window.history.pushState(null, '', url)
  router = createBrowserRouter([{ path, element }, { path: '*', element: null }])
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

const pressBack = async () => fireEvent.click(await screen.findByRole('button', { name: /^返回(上一頁)?$/ }))

const previousLanguage = i18n.language
beforeAll(async () => {
  await i18n.changeLanguage('zh-TW')
})
afterAll(async () => {
  await i18n.changeLanguage(previousLanguage)
})
beforeEach(() => {
  useAuthStore.setState({
    user: { id: 'u', roles: ['PI'], permissions: [] } as unknown as User,
    isAuthenticated: true,
    isInitialized: true,
  })
  vi.spyOn(api, 'get').mockImplementation(async (url: string) => ({ data: responses[url.split('?')[0]] ?? null }))
})
afterEach(() => {
  router.dispose()
  vi.restoreAllMocks()
})

describe('沒有上一頁', () => {
  it.each(cases)('%s', async (_name, path, url, element, fallback) => {
    openAt(url, path, element)
    await pressBack()
    await waitFor(() => expect(window.location.pathname).toBe(fallback))
  })
})

describe('有上一頁就回上一頁', () => {
  it.each(cases)('%s', async (_name, path, url, element) => {
    openAt('/came-from', path, element)
    await act(() => router.navigate(url))
    await pressBack()
    await waitFor(() => expect(window.location.pathname).toBe('/came-from'))
  })
})
