/**
 * 執行安樂死要有第二位在場人員（AD-04-03 §6.4.1）。
 *
 * 1. 沒選人之前，確認鈕不能按，即使密碼已填。
 * 2. 名單不含目前使用者；選好後把第二人一併送出。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen } from '@testing-library/react'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))
vi.mock('@/stores/auth', () => ({ useAuthUser: () => ({ id: 'me' }) }))
vi.mock('@/components/ui/handwritten-signature-pad', () => ({
  HandwrittenSignaturePad: () => null,
}))
vi.mock('@/lib/api', () => ({
  euthanasiaApi: {
    listExecutors: async () => ({
      data: [
        { id: 'me', display_name: 'Me' },
        { id: 'other', display_name: 'Other' },
      ],
    }),
  },
}))

import { EuthanasiaOrderDialogs } from '@/components/animal/euthanasia/EuthanasiaOrderDialogs'

const K = 'animalActions.euthanasia'
const execute = vi.fn()
const idle = { isPending: false, mutate: vi.fn() }
const mutations = {
  approve: idle,
  appeal: idle,
  decide: idle,
  withdraw: idle,
  execute: { isPending: false, mutate: execute },
} as unknown as Parameters<typeof EuthanasiaOrderDialogs>[0]['mutations']

beforeEach(() => {
  execute.mockClear()
  Element.prototype.scrollIntoView = vi.fn()
  Element.prototype.hasPointerCapture = vi.fn(() => false)
})

describe('執行安樂死的第二位在場人員', () => {
  it('未選人不能確認；選好後連同簽章送出，名單不含自己', async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <EuthanasiaOrderDialogs dialog="execute" onClose={() => {}} mutations={mutations} />
      </QueryClientProvider>,
    )
    const confirm = screen.getByRole('button', { name: `${K}.execute.confirm` })
    fireEvent.change(screen.getByLabelText(`${K}.sign.passwordLabel`), {
      target: { value: 'pw' },
    })
    expect(confirm).toBeDisabled()

    fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
    const option = await screen.findByRole('option', { name: 'Other' })
    expect(screen.queryByRole('option', { name: 'Me' })).toBeNull()
    fireEvent.click(option)
    fireEvent.keyDown(option, { key: 'Enter' })

    expect(confirm).toBeEnabled()
    fireEvent.click(confirm)
    expect(execute).toHaveBeenCalledWith({ signature: { password: 'pw' }, witnessId: 'other' })
  })
})
