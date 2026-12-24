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

function renderDialog(overrides: Partial<ComponentProps<typeof StatusChangeDialog>>) {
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
    selectedReviewerIds: [],
    onReviewerToggle: vi.fn(),
    onConfirm: vi.fn(),
    isChanging: false,
    ...overrides,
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
    const button = renderDialog({ selectedReviewerIds: selected })
    if (enabled) expect(button).toBeEnabled()
    else expect(button).toBeDisabled()
  })
})

describe('StatusChangeDialog 補件中改回審查', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-TW')
  })

  it.each([
    ['PRE_REVIEW_REVISION_REQUIRED', 'PRE_REVIEW'],
    ['VET_REVISION_REQUIRED', 'VET_REVIEW'],
  ] as const)('%s → %s 必填理由', (currentStatus, newStatus) => {
    expect(renderDialog({ currentStatus, newStatus, statusRemark: '  ' })).toBeDisabled()
    expect(
      screen.getByText(i18n.t('protocols.detail.dialogs.status.reasonRequired')),
    ).toBeInTheDocument()
  })

  it('填了理由即可送出', () => {
    const button = renderDialog({
      currentStatus: 'VET_REVISION_REQUIRED',
      newStatus: 'VET_REVIEW',
      statusRemark: '誤退',
    })
    expect(button).toBeEnabled()
  })

  it('申請人重送後回到審查不需理由', () => {
    expect(renderDialog({ currentStatus: 'RESUBMITTED', newStatus: 'VET_REVIEW' })).toBeEnabled()
  })
})
