/**
 * 確認犧牲必須與簽名一次送出：勾選確認後沒有單獨的「儲存」，
 * 簽名會把表單內容、確認與簽章放在同一個請求。
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const { post, signSacrifice } = vi.hoisted(() => ({
  post: vi.fn(async () => ({ data: {} })),
  signSacrifice: vi.fn(async () => ({ data: {} })),
}))
vi.mock('@/lib/api', () => ({
  default: { post },
  signatureApi: {
    signSacrifice,
    getSacrificeStatus: async () => ({ data: { is_signed: false, is_locked: false, signatures: [] } }),
  },
}))
vi.mock('@/components/ui/password-signature-form', () => ({
  PasswordSignatureForm: ({ onSign }: { onSign: (p: object) => void }) => (
    <button type="button" onClick={() => onSign({ password: 'pw', handwriting_svg: '<svg/>' })}>sign</button>
  ),
}))

import { SacrificeFormDialog } from '@/components/animal/SacrificeFormDialog'
import type { AnimalSacrifice } from '@/lib/api'

function open(sacrifice?: AnimalSacrifice) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <SacrificeFormDialog open onOpenChange={() => {}} animalId="a1" earTag="001" sacrifice={sacrifice} />
    </QueryClientProvider>,
  )
}

describe('SacrificeFormDialog', () => {
  beforeEach(() => vi.clearAllMocks())

  it('勾選確認犧牲後只能以簽名送出', async () => {
    open()
    expect(screen.getByText('common.save')).toBeTruthy()
    fireEvent.click(screen.getByLabelText('animalActions.sacrifice.confirmedSacrifice'))
    expect(screen.queryByText('common.save')).toBeNull()

    fireEvent.click(screen.getByText('sign'))
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(post).toHaveBeenCalledWith('/animals/a1/sacrifice', expect.objectContaining({
      confirmed_sacrifice: true,
      signature: { password: 'pw', handwriting_svg: '<svg/>' },
    }))
  })

  it('已確認但沒簽名的舊紀錄，內容沒改時只補簽', async () => {
    open({
      id: 's1', animal_id: 'a1', sacrifice_date: '2026-05-01', confirmed_sacrifice: true,
      method_electrocution: true, method_bloodletting: true,
    } as AnimalSacrifice)
    fireEvent.click(screen.getByText('sign'))
    await waitFor(() => expect(signSacrifice).toHaveBeenCalledWith('s1', expect.objectContaining({ password: 'pw' })))
    expect(post).not.toHaveBeenCalled()
  })
})
