import { describe, it, expect, vi, beforeEach } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

import type { Protocol } from '@/lib/api'
import { ProtocolClosureCard } from '../ProtocolClosureCard'

const getProtocolClosureStatus = vi.fn()
const signProtocolClosure = vi.fn()

vi.mock('@/lib/api', () => ({
  signatureApi: {
    getProtocolClosureStatus: (...args: unknown[]) => getProtocolClosureStatus(...args),
    signProtocolClosure: (...args: unknown[]) => signProtocolClosure(...args),
  },
}))

// jsdom 沒有 canvas：以按鈕代替手寫板，按下即等於簽了一筆
vi.mock('@/components/ui/handwritten-signature-pad', () => ({
  HandwrittenSignaturePad: ({ onSignatureChange }: { onSignatureChange: (d: unknown) => void }) => (
    <button
      type="button"
      onClick={() => onSignatureChange({ svg: '<svg/>', strokeData: [], timestamp: '' })}
    >
      draw
    </button>
  ),
}))

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

function renderCard(overrides: Partial<Protocol> = {}) {
  const protocol = { id: 'p1', status: 'APPROVED', import_pending: false, ...overrides } as Protocol
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <ProtocolClosureCard protocol={protocol} />
    </QueryClientProvider>,
  )
}

describe('ProtocolClosureCard', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    getProtocolClosureStatus.mockResolvedValue({
      data: { pi: null, sd: null, can_sign_pi: true, can_sign_sd: false },
    })
    signProtocolClosure.mockResolvedValue({ data: { status: 'APPROVED' } })
  })

  it('手寫與密碼都齊才能簽，且兩者一起送往自己那一欄', async () => {
    renderCard()

    // 只有 PI 那一欄可簽 → 只出現一顆簽署按鈕
    fireEvent.click(await screen.findByRole('button', { name: 'protocols.closure.sign' }))
    const confirm = screen.getByRole('button', { name: 'signature.confirmSign' })

    fireEvent.click(screen.getByRole('button', { name: 'draw' }))
    expect(confirm).toBeDisabled()
    fireEvent.change(screen.getByLabelText('signature.password'), { target: { value: 'secret' } })
    expect(confirm).toBeEnabled()
    fireEvent.click(confirm)

    await waitFor(() =>
      expect(signProtocolClosure).toHaveBeenCalledWith('p1', 'pi', {
        handwriting_svg: '<svg/>',
        stroke_data: [],
        password: 'secret',
      }),
    )
  })

  it.each([
    ['補登中', { import_pending: true }],
    ['審查中', { status: 'UNDER_REVIEW' as const }],
  ])('%s 的計畫不顯示、也不查詢', (_label, overrides) => {
    const { container } = renderCard(overrides)
    expect(container).toBeEmptyDOMElement()
    expect(getProtocolClosureStatus).not.toHaveBeenCalled()
  })
})
