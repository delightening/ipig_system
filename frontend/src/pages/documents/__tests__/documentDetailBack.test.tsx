/** 單據詳情頁的返回鍵：有上一頁就回上一頁，沒有就到單據中心。用真的瀏覽器歷程測。 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createBrowserRouter, Navigate, RouterProvider } from 'react-router-dom'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import api from '@/lib/api'
import type { User } from '@/lib/api'
import i18n from '@/lib/i18n'
import { useAuthStore } from '@/stores/auth'
import { DocumentDetailPage } from '../DocumentDetailPage'

const doc = {
  id: 'd1',
  doc_type: 'PO',
  doc_no: 'PO-001',
  status: 'draft',
  doc_date: '2026-12-01',
  created_at: '2026-12-01T02:00:00Z',
  created_by: 'maker',
  lines: [],
}

let router: ReturnType<typeof createBrowserRouter>

function openAt(url: string) {
  // state 為 null 就是新分頁剛打開網址的樣子
  window.history.pushState(null, '', url)
  router = createBrowserRouter([
    { path: '/documents', element: <p>單據中心</p> },
    { path: '/documents/:id', element: <DocumentDetailPage /> },
    { path: '/reports', element: <p>報表</p> },
    { path: '/todo-link', element: <Navigate to="/documents/d1" replace /> },
  ])
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

const pressBack = async () =>
  fireEvent.click(await screen.findByRole('button', { name: i18n.t('erpDocs.shared.back') }))

beforeEach(() => {
  useAuthStore.setState({
    user: { id: 'viewer', roles: [], permissions: [] } as unknown as User,
    isAuthenticated: true,
  })
  vi.spyOn(api, 'get').mockResolvedValue({ data: doc })
})
afterEach(() => {
  router.dispose()
  vi.restoreAllMocks()
})

it('從別的頁面點進來，返回那一頁', async () => {
  openAt('/reports')
  await act(() => router.navigate('/documents/d1'))
  await pressBack()
  expect(await screen.findByText('報表')).toBeInTheDocument()
})

it.each([
  ['直接打開網址', '/documents/d1'],
  ['從通知連結轉址進來', '/todo-link'],
])('%s，返回單據中心', async (_name, url) => {
  openAt(url)
  await pressBack()
  expect(await screen.findByText('單據中心')).toBeInTheDocument()
})

it('找不到單據時，返回鍵也到單據中心', async () => {
  vi.spyOn(api, 'get').mockRejectedValue(new Error('404'))
  openAt('/documents/none')
  await pressBack()
  await waitFor(() => expect(window.location.pathname).toBe('/documents'))
})
