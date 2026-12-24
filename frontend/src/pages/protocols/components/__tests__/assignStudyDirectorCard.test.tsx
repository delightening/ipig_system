import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'
import type { Protocol } from '@/types'

const apiGet = vi.fn()
const apiPut = vi.fn().mockResolvedValue({})
const currentUser = vi.fn()

vi.mock('@/lib/api', () => ({
  default: {
    get: (...args: unknown[]) => apiGet(...args),
    put: (...args: unknown[]) => apiPut(...args),
  },
}))
vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))
vi.mock('@/stores/auth', () => ({
  useAuthUser: () => currentUser(),
  useAuthIsAdmin: () => false,
}))
vi.mock('@/components/ui/searchable-select', () => ({
  SearchableSelect: ({ options, value, onValueChange }: {
    options: { value: string; label: string }[]
    value: string
    onValueChange: (v: string) => void
  }) => (
    <select data-testid="sd" value={value} onChange={(e) => onValueChange(e.target.value)}>
      <option value="" />
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  ),
}))

const { AssignStudyDirectorCard } = await import('../AssignStudyDirectorCard')

const base = { id: 'p1', status: 'SUBMITTED', version: 3 } as Protocol

function renderCard(protocol: Protocol) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AssignStudyDirectorCard protocol={protocol} />
    </QueryClientProvider>,
  )
}

describe('AssignStudyDirectorCard', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    currentUser.mockReturnValue({ id: 'u1', roles: ['IACUC_STAFF'] })
    apiGet.mockResolvedValue({
      data: [{ id: 'sd1', display_name: '負責人', email: 'sd@test.local', roles: ['EXPERIMENT_STAFF'] }],
    })
  })

  it('缺計劃負責人時，執行秘書可在送審後補指派', async () => {
    renderCard(base)
    await screen.findByRole('option', { name: /負責人/ })
    fireEvent.change(screen.getByTestId('sd'), { target: { value: 'sd1' } })
    fireEvent.click(screen.getByRole('button', { name: i18n.t('protocols.assignSd.assign') }))
    await waitFor(() => expect(apiPut).toHaveBeenCalledWith('/protocols/p1', {
      study_director_user_id: 'sd1',
      version: 3,
    }))
  })

  it.each([
    ['已有負責人', { ...base, study_director_user_id: 'sd1' } as Protocol, ['IACUC_STAFF']],
    ['計畫已結案', { ...base, status: 'CLOSED' } as Protocol, ['IACUC_STAFF']],
    ['一般 PI', base, ['PI']],
  ])('%s時不顯示', (_name, protocol, roles) => {
    currentUser.mockReturnValue({ id: 'u1', roles })
    const { container } = renderCard(protocol)
    expect(container).toBeEmptyDOMElement()
  })
})
