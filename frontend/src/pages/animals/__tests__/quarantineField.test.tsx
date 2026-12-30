import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'
import type { Animal } from '@/lib/api'

const apiPut = vi.fn().mockResolvedValue({})
const canAdjust = vi.fn()

vi.mock('@/lib/api', () => ({ default: { put: (...args: unknown[]) => apiPut(...args) } }))
vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))
vi.mock('@/components/ui/guest-hide', () => ({
  GuestHide: ({ children }: { children: React.ReactNode }) => children,
}))
vi.mock('@/components/auth', () => ({
  Can: ({ children }: { children: React.ReactNode }) => (canAdjust() ? children : null),
}))

const { QuarantineField } = await import('../components/QuarantineField')

const base = {
  id: 'a1', ear_tag: '101', status: 'unassigned', entry_date: '2026-12-20', quarantine_until: '2999-01-03',
} as Animal

function renderField(animal: Animal) {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <QuarantineField animal={animal} />
    </QueryClientProvider>,
  )
}

describe('QuarantineField', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    canAdjust.mockReturnValue(true)
  })

  it('獸醫師填原因後才能延後，且不能早於進場後 14 天', async () => {
    renderField(base)
    expect(screen.getByText(i18n.t('animalPages.quarantine.active', { date: '2999-01-03' }))).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: i18n.t('animalPages.quarantine.adjust') }))
    const save = screen.getByRole('button', { name: i18n.t('common.save') })
    expect(save).toBeDisabled()

    fireEvent.change(document.getElementById('quarantine-end')!, { target: { value: '2027-01-02' } })
    fireEvent.change(document.getElementById('quarantine-reason')!, { target: { value: ' 下痢，延長觀察 ' } })
    expect(save).toBeDisabled()

    fireEvent.change(document.getElementById('quarantine-end')!, { target: { value: '2027-01-05' } })
    fireEvent.click(save)
    await waitFor(() => expect(apiPut).toHaveBeenCalledWith('/animals/a1/quarantine-end', {
      end_date: '2027-01-05',
      reason: '下痢，延長觀察',
    }))
  })

  it('沒有獸醫師權限時只看得到日期', () => {
    canAdjust.mockReturnValue(false)
    renderField({ ...base, quarantine_until: '2020-01-01' })
    expect(screen.getByText(i18n.t('animalPages.quarantine.done', { date: '2020-01-01' }))).toBeInTheDocument()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('已分配的動物不顯示', () => {
    const { container } = renderField({ ...base, status: 'in_experiment' } as Animal)
    expect(container).toBeEmptyDOMElement()
  })
})
