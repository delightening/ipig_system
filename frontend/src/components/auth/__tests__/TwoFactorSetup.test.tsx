import { describe, it, expect, vi, beforeEach } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (k: string) => k }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const post = vi.hoisted(() => vi.fn())
const confirmPassword = vi.hoisted(() => vi.fn())
vi.mock('@/lib/api', () => ({ default: { post }, confirmPassword }))

import { TwoFactorSetup } from '@/components/auth/TwoFactorSetup'

function setup() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <TwoFactorSetup totpEnabled={false} onStatusChange={vi.fn()} />
    </QueryClientProvider>,
  )
  fireEvent.click(screen.getByRole('button', { name: 'auth.twoFactor.enableButton' }))
}

function submitPassword(password: string) {
  fireEvent.change(screen.getByLabelText('auth.confirmPassword.passwordLabel'), {
    target: { value: password },
  })
  fireEvent.click(screen.getByRole('button', { name: 'common.confirm' }))
}

describe('TwoFactorSetup 啟用流程', () => {
  beforeEach(() => {
    post.mockReset()
    confirmPassword.mockReset()
  })

  it('先確認密碼，再帶 X-Reauth-Token 呼叫 setup 並顯示 QR Code（#326）', async () => {
    confirmPassword.mockResolvedValue({ reauth_token: 'reauth-abc', expires_in: 300 })
    post.mockResolvedValue({
      data: { otpauth_uri: 'otpauth://totp/x?secret=ABC', backup_codes: ['12345678'] },
    })
    setup()
    expect(post).not.toHaveBeenCalled()

    submitPassword('my-password')

    expect(await screen.findByText('auth.twoFactor.setupDialogTitle')).toBeInTheDocument()
    expect(confirmPassword).toHaveBeenCalledWith('my-password')
    expect(post).toHaveBeenCalledWith('/auth/2fa/setup', undefined, {
      headers: { 'X-Reauth-Token': 'reauth-abc' },
    })
  })

  it('密碼錯誤時留在密碼視窗，不呼叫 setup', async () => {
    confirmPassword.mockRejectedValue(new Error('401'))
    setup()
    submitPassword('wrong')

    await waitFor(() =>
      expect(screen.getByText('auth.confirmPassword.wrongPassword')).toBeInTheDocument(),
    )
    expect(post).not.toHaveBeenCalled()
  })
})
