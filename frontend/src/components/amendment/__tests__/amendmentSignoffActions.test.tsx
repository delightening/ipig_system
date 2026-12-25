import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'

const vetReview = vi.fn().mockResolvedValue({})
const chairDecision = vi.fn().mockResolvedValue({})

vi.mock('@/lib/api', () => ({
  amendmentApi: {
    vetReview: (...args: unknown[]) => vetReview(...args),
    chairDecision: (...args: unknown[]) => chairDecision(...args),
  },
}))
vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))
vi.mock('@/components/ui/handwritten-signature-pad', () => ({ HandwrittenSignaturePad: () => null }))

const { AmendmentSignoffActions } = await import('../AmendmentSignoffActions')
const { AmendmentDraftActions } = await import('@/components/protocol/AmendmentDraftActions')

const renderStage = (stage: 'vet' | 'chair') =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AmendmentSignoffActions amendmentId="a1" stage={stage} />
    </QueryClientProvider>,
  )

describe('變更申請的獸醫審查與召集人簽核', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-TW')
    vi.clearAllMocks()
  })

  it('獸醫要求修訂必須填意見', async () => {
    renderStage('vet')
    fireEvent.click(screen.getByRole('button', { name: '要求修訂' }))
    const confirm = screen.getByRole('button', { name: '確認' })
    expect(confirm).toBeDisabled()
    fireEvent.change(screen.getByLabelText('意見（必填，申請人會看到）'), { target: { value: '請說明採血量' } })
    fireEvent.click(confirm)
    await waitFor(() =>
      expect(vetReview).toHaveBeenCalledWith('a1', { decision: 'REVISION', comment: '請說明採血量' }),
    )
  })

  it('召集人簽核必須輸入密碼', async () => {
    renderStage('chair')
    fireEvent.click(screen.getByRole('button', { name: '簽核審查同意書' }))
    const sign = screen.getByRole('button', { name: '簽核審查同意書' })
    expect(sign).toBeDisabled()
    fireEvent.change(screen.getByLabelText(/^密碼/), { target: { value: 'secret' } })
    fireEvent.click(sign)
    await waitFor(() =>
      expect(chairDecision).toHaveBeenCalledWith('a1', {
        decision: 'APPROVE',
        comment: undefined,
        password: 'secret',
      }),
    )
  })

  it('需修訂時申請人可以編輯並重新提交，審查中則不行', () => {
    const props = { canManage: true, isSubmitting: false, onEdit: vi.fn(), onSubmit: vi.fn() }
    const { rerender } = render(<AmendmentDraftActions status="REVISION_REQUIRED" {...props} />)
    fireEvent.click(screen.getByRole('button', { name: '重新提交' }))
    expect(props.onSubmit).toHaveBeenCalled()
    expect(screen.getByRole('button', { name: '編輯' })).toBeInTheDocument()
    rerender(<AmendmentDraftActions status="VET_REVIEW" {...props} />)
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
  })
})
