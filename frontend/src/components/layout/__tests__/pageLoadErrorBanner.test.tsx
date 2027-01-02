import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { AxiosError, type AxiosResponse } from 'axios'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { PageLoadErrorBanner } from '../PageLoadErrorBanner'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (k: string, o?: { count: number }) => (o ? `${k}:${o.count}` : k),
  }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const load = vi.fn()
const httpError = (status: number) =>
  new AxiosError('x', undefined, undefined, undefined, { status, data: {} } as AxiosResponse)

/** 沒有處理讀取失敗的畫面：失敗時什麼都不顯示。 */
function SilentScreen({ id }: { id: string }) {
  const { data } = useQuery({ queryKey: [id], queryFn: () => load() })
  return <p>{data ?? 'blank'}</p>
}

const renderPage = (showScreen = true) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const ui = (show: boolean) => (
    <QueryClientProvider client={client}>
      <PageLoadErrorBanner />
      {show && <SilentScreen id="a" />}
    </QueryClientProvider>
  )
  const view = render(ui(showScreen))
  return { leavePage: () => view.rerender(ui(false)), client }
}

describe('全站讀取失敗提示', () => {
  beforeEach(() => {
    load.mockReset()
  })

  it.each([
    ['後端錯誤', httpError(500)],
    ['斷線', new AxiosError('x', 'ERR_NETWORK')],
  ])('%s時顯示提示，重試成功後消失', async (_name, error) => {
    load.mockRejectedValueOnce(error).mockResolvedValue('loaded')
    renderPage()
    expect(await screen.findByRole('alert')).toHaveTextContent('layout.loadErrorBanner:1')
    fireEvent.click(screen.getByRole('button', { name: 'common.retry' }))
    expect(await screen.findByText('loaded')).toBeInTheDocument()
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument())
  })

  it.each([403, 404])('後端明確回 %i 時不提示', async (status) => {
    load.mockRejectedValue(httpError(status))
    const { client } = renderPage()
    await waitFor(() => expect(client.getQueryState(['a'])?.status).toBe('error'))
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('離開該頁後提示消失', async () => {
    load.mockRejectedValue(httpError(500))
    const { leavePage } = renderPage()
    await screen.findByRole('alert')
    leavePage()
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument())
  })

  it('已有資料而重取失敗時不提示', async () => {
    load.mockResolvedValueOnce('old').mockRejectedValue(httpError(500))
    const { client } = renderPage()
    await screen.findByText('old')
    await client.refetchQueries()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(screen.getByText('old')).toBeInTheDocument()
  })
})
