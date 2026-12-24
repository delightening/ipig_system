import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'

const classify = vi.fn().mockResolvedValue({})

vi.mock('@/lib/api', () => ({ amendmentApi: { classify: (...args: unknown[]) => classify(...args) } }))
vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))
vi.mock('@/components/ui/select', () => ({
  Select: ({ value, onValueChange, children }: {
    value: string
    onValueChange: (v: string) => void
    children: React.ReactNode
  }) => (
    <select data-testid="type" value={value} onChange={(e) => onValueChange(e.target.value)}>
      {children}
    </select>
  ),
  SelectTrigger: () => null,
  SelectValue: () => null,
  SelectContent: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  SelectItem: ({ value, children }: { value: string; children: React.ReactNode }) => (
    <option value={value}>{children}</option>
  ),
}))

const { AmendmentClassifyDialog } = await import('../AmendmentClassifyDialog')

describe('AmendmentClassifyDialog', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-TW')
    classify.mockClear()
  })

  it('重大變更須填原因才能送出', async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AmendmentClassifyDialog amendmentId="a1" open onOpenChange={vi.fn()} />
      </QueryClientProvider>,
    )
    const confirm = screen.getByRole('button', { name: '確認分類' })
    expect(confirm).toBeEnabled()

    fireEvent.change(screen.getByTestId('type'), { target: { value: 'REAPPLY' } })
    expect(confirm).toBeDisabled()

    fireEvent.change(screen.getByLabelText('重新申請的原因（必填）'), { target: { value: '研究目的變更' } })
    fireEvent.click(confirm)
    await waitFor(() =>
      expect(classify).toHaveBeenCalledWith('a1', { amendment_type: 'REAPPLY', remark: '研究目的變更' }),
    )
  })
})
