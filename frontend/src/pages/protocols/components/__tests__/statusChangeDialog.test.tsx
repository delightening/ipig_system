import type { ComponentProps } from 'react'
import { render, screen } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'

import { StatusChangeDialog } from '../StatusChangeDialog'

const reviewers = ['r1', 'r2', 'r3', 'r4'].map((id) => ({
  id,
  email: `${id}@test.local`,
  display_name: id,
}))

function renderDialog(selectedReviewerIds: string[]) {
  const props: ComponentProps<typeof StatusChangeDialog> = {
    open: true,
    onOpenChange: vi.fn(),
    currentStatus: 'VET_REVIEW',
    newStatus: 'UNDER_REVIEW',
    onNewStatusChange: vi.fn(),
    statusRemark: '',
    onStatusRemarkChange: vi.fn(),
    availableTransitions: ['UNDER_REVIEW'],
    availableReviewers: reviewers,
    hasProtocolSignature: undefined,
    canSignApproval: false,
    onSignApproval: vi.fn(),
    isSigningApproval: false,
    selectedReviewerIds,
    onReviewerToggle: vi.fn(),
    onConfirm: vi.fn(),
    isChanging: false,
  }
  render(<StatusChangeDialog {...props} />)
  return screen.getByRole('button', { name: i18n.t('protocols.detail.dialogs.status.confirm') })
}

describe('StatusChangeDialog 審查委員人數', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-TW')
  })

  it.each([
    [['r1', 'r2'], false],
    [['r1', 'r2', 'r3'], true],
    [['r1', 'r2', 'r3', 'r4'], false],
  ])('選了 %j 時可否送出：%s', (selected, enabled) => {
    const button = renderDialog(selected)
    if (enabled) expect(button).toBeEnabled()
    else expect(button).toBeDisabled()
  })
})
