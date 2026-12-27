import type { ReactNode } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { act, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router-dom'
import api from '@/lib/api'
import { IDEMPOTENCY_KEY_HEADER } from '@/hooks/useIdempotencyKey'
import { useDocumentSubmit } from '@/pages/documents/hooks/useDocumentSubmit'
import type { DocumentFormData } from '@/pages/documents/types'

const formData = {
  doc_type: 'PO',
  doc_date: '2026-12-27',
  warehouse_id: 'w1',
  partner_id: 'p1',
  remark: '',
  lines: [{ id: 'l1', line_no: 1, product_id: 'prod1', qty: '1', uom: 'EA', unit_price: '10' }],
} as unknown as DocumentFormData

function setup() {
  const client = new QueryClient()
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/documents/new']}>{children}</MemoryRouter>
    </QueryClientProvider>
  )
  return renderHook(
    () => ({
      path: useLocation().pathname,
      ...useDocumentSubmit({
        id: undefined,
        isEdit: false,
        formData,
        collectLineValues: () => ({}),
        collectAllLineValues: () => {},
        setUnsavedChanges: () => {},
        products: undefined,
        isShelfRequired: false,
        inputRefs: { current: {} },
      }),
    }),
    { wrapper },
  )
}

describe('新增單據並送審', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('草稿已存好但送審失敗時，改到那張草稿的編輯頁，不留在新增頁', async () => {
    vi.spyOn(api, 'post').mockImplementation(async (url: string) => {
      if (url === '/documents') return { data: { id: 'doc1' } }
      throw new Error('submit failed')
    })
    const { result } = setup()

    act(() => result.current.submitMutation.mutate())

    await waitFor(() => expect(result.current.path).toBe('/documents/doc1/edit'))
  })

  it('建立失敗後再按一次，沿用同一個識別碼', async () => {
    const post = vi.spyOn(api, 'post').mockRejectedValue(new Error('network'))
    const { result } = setup()

    for (let i = 1; i <= 2; i++) {
      act(() => result.current.submitMutation.mutate())
      await waitFor(() => expect(post).toHaveBeenCalledTimes(i))
      await waitFor(() => expect(result.current.submitMutation.isError).toBe(true))
    }

    const keys = post.mock.calls.map((c) => c[2]?.headers?.[IDEMPOTENCY_KEY_HEADER])
    expect(keys[0]).toBeTruthy()
    expect(keys[1]).toBe(keys[0])
    expect(result.current.path).toBe('/documents/new')
  })
})
