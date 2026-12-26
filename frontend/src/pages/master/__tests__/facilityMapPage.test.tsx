import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'

import { facilityMapApi } from '@/lib/api/facilityMap'
import i18n from '@/lib/i18n'
import { PERMISSIONS } from '@/lib/permissions.generated'

import { FacilityMapPage } from '../FacilityMapPage'

const granted = vi.hoisted(() => new Set<string>())
const toast = vi.hoisted(() => vi.fn())

vi.mock('@/lib/api/facilityMap', async (original) => ({
  ...(await original<typeof import('@/lib/api/facilityMap')>()),
  facilityMapApi: { get: vi.fn(), publish: vi.fn() },
}))
vi.mock('@/stores/auth', () => ({ useAuthHasPermission: () => (code: string) => granted.has(code) }))
vi.mock('@/components/ui/use-toast', () => ({ toast }))

const data = { electrical: [1, 2], equipment: [1], cameras: [], storage: [] }
const current = { data, updated_at: '2026-01-01T00:00:00Z', can_view_storage: true }

function renderPage() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <FacilityMapPage />
    </QueryClientProvider>,
  )
}

describe('FacilityMapPage', () => {
  beforeAll(async () => {
    await i18n.changeLanguage('zh-TW')
  })

  beforeEach(() => {
    vi.clearAllMocks()
    granted.clear()
    vi.mocked(facilityMapApi.get).mockResolvedValue(current)
  })

  it('只有檢視權限時看得到筆數，但不能上傳', async () => {
    renderPage()
    expect(await screen.findByText('2 筆')).toBeInTheDocument()
    expect(screen.queryByText('上傳標記檔')).not.toBeInTheDocument()
  })

  it('有管理權限時上傳檔案並更新筆數', async () => {
    granted.add(PERMISSIONS.FACILITY_MAP_MANAGE)
    const next = { ...data, electrical: [1, 2, 3] }
    vi.mocked(facilityMapApi.publish).mockResolvedValue({ ...current, data: next })
    renderPage()
    const input = await screen.findByLabelText('上傳標記檔')
    fireEvent.change(input, { target: { files: [new File([JSON.stringify(next)], 'map.json')] } })
    expect(await screen.findByText('3 筆')).toBeInTheDocument()
    expect(facilityMapApi.publish).toHaveBeenCalledWith(next)
  })

  it('不是 JSON 的檔案不會送出', async () => {
    granted.add(PERMISSIONS.FACILITY_MAP_MANAGE)
    renderPage()
    const input = await screen.findByLabelText('上傳標記檔')
    fireEvent.change(input, { target: { files: [new File(['不是 JSON'], 'map.json')] } })
    await waitFor(() => expect(toast).toHaveBeenCalled())
    expect(facilityMapApi.publish).not.toHaveBeenCalled()
  })
})
