import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactElement } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (k: string) => k }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))
const { load } = vi.hoisted(() => ({ load: vi.fn() }))
vi.mock('@/lib/api', () => ({
  default: {},
  euthanasiaApi: { listTodo: load, listByAnimal: load },
}))
vi.mock('@/stores/auth', () => ({
  useAuthStore: (select: (s: { isGuest: () => boolean }) => unknown) =>
    select({ isGuest: () => false }),
}))
vi.mock('@/components/animal/euthanasia/EuthanasiaOrderCard', () => ({
  EuthanasiaOrderCard: () => null,
}))

import { EuthanasiaOrdersSection } from '@/components/animal/euthanasia/EuthanasiaOrdersSection'
import { EuthanasiaTodoBanner } from '@/components/dashboard/EuthanasiaTodoBanner'

const renderWithQuery = (ui: ReactElement) =>
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      {ui}
    </QueryClientProvider>,
  )

describe.each([
  ['儀表板待辦', () => <EuthanasiaTodoBanner />],
  ['動物頁', () => <EuthanasiaOrdersSection animalId="a-1" />],
])('安樂死單：%s', (_name, ui) => {
  beforeEach(() => load.mockReset())

  it('讀取失敗時顯示提示，重試成功後消失', async () => {
    load.mockRejectedValueOnce(new Error('500')).mockResolvedValue({ data: [] })
    renderWithQuery(ui())
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: 'common.retry' }))
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument())
  })

  it('沒有單時不顯示任何東西', async () => {
    load.mockResolvedValue({ data: [] })
    const { container } = renderWithQuery(ui())
    await waitFor(() => expect(load).toHaveBeenCalled())
    expect(container).toBeEmptyDOMElement()
  })
})
