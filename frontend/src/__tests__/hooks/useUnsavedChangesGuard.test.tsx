import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, render, screen } from '@testing-library/react'
import { createMemoryRouter, RouterProvider } from 'react-router-dom'
import { useUnsavedChangesGuard } from '@/hooks/useUnsavedChangesGuard'

let guard: ReturnType<typeof useUnsavedChangesGuard>

function EditPage({ isDirty }: { isDirty: boolean }) {
  guard = useUnsavedChangesGuard(isDirty)
  return <p>{guard.isBlocked ? '已攔下' : '編輯中'}</p>
}

function renderEdit(isDirty: boolean) {
  const router = createMemoryRouter(
    [
      { path: '/list', element: <p>列表</p> },
      { path: '/edit', element: <EditPage isDirty={isDirty} /> },
    ],
    { initialEntries: ['/list', '/edit'], initialIndex: 1 },
  )
  return { router, ...render(<RouterProvider router={router} />) }
}

const beforeUnloadCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(([type]) => type === 'beforeunload')

describe('useUnsavedChangesGuard', () => {
  afterEach(() => vi.restoreAllMocks())

  it('沒有未儲存內容時可以直接離開', async () => {
    const { router } = renderEdit(false)
    await act(() => router.navigate('/list'))
    expect(screen.getByText('列表')).toBeInTheDocument()
  })

  it('有未儲存內容時攔下站內換頁，選擇繼續編輯會留在原頁', async () => {
    const { router } = renderEdit(true)
    await act(() => router.navigate('/list'))
    expect(screen.getByText('已攔下')).toBeInTheDocument()

    act(() => guard.reset())
    expect(screen.getByText('編輯中')).toBeInTheDocument()
    expect(router.state.location.pathname).toBe('/edit')
  })

  it('選擇離開會前往原本要去的頁面', async () => {
    const { router } = renderEdit(true)
    await act(() => router.navigate('/list'))
    await act(async () => guard.proceed())
    expect(screen.getByText('列表')).toBeInTheDocument()
  })

  it('瀏覽器上一頁也會攔下', async () => {
    const { router } = renderEdit(true)
    await act(() => router.navigate(-1))
    expect(await screen.findByText('已攔下')).toBeInTheDocument()
  })

  it('切換章節只改網址參數，不攔', async () => {
    const { router } = renderEdit(true)
    await act(() => router.navigate('/edit?section=animals'))
    expect(screen.getByText('編輯中')).toBeInTheDocument()
    expect(router.state.location.search).toBe('?section=animals')
  })

  it('存檔成功後同一輪接著換頁，不攔', async () => {
    const { router } = renderEdit(true)
    await act(async () => {
      guard.markSaved()
      await router.navigate('/list')
    })
    expect(screen.getByText('列表')).toBeInTheDocument()
  })

  it('只有未儲存時才監聽關閉分頁，離開頁面後移除', () => {
    const add = vi.spyOn(window, 'addEventListener')
    const remove = vi.spyOn(window, 'removeEventListener')

    renderEdit(false).unmount()
    expect(beforeUnloadCalls(add)).toHaveLength(0)

    renderEdit(true).unmount()
    expect(beforeUnloadCalls(add).length).toBeGreaterThan(0)
    expect(beforeUnloadCalls(remove)).toHaveLength(beforeUnloadCalls(add).length)
  })
})
