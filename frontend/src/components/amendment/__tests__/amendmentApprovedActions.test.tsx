import { fireEvent, render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router-dom'
import { describe, expect, it, vi } from 'vitest'

import i18n from '@/lib/i18n'
import type { AmendmentStatus } from '@/types/amendment'
import { AmendmentApprovedActions } from '../AmendmentApprovedActions'

const onMarkEffective = vi.fn()

function renderActions(opts: {
  status?: AmendmentStatus
  isApplied?: boolean
  canApply?: boolean
  canMarkEffective?: boolean
}) {
  return render(
    <MemoryRouter>
      <AmendmentApprovedActions
        amendment={{ id: 'a1', protocol_id: 'p1', status: opts.status ?? 'APPROVED' }}
        isApplied={opts.isApplied ?? false}
        canApply={opts.canApply ?? true}
        canMarkEffective={opts.canMarkEffective ?? true}
        isMarking={false}
        onMarkEffective={onMarkEffective}
      />
    </MemoryRouter>,
  )
}

const effectiveButton = () =>
  screen.queryByRole('button', { name: i18n.t('protocols.amendments.markEffective') })

describe('AmendmentApprovedActions', () => {
  it('還沒套用時只能套用，不能標記生效', () => {
    renderActions({})
    expect(screen.getByRole('link', { name: i18n.t('amendments.apply.action') }))
      .toHaveAttribute('href', '/protocols/p1/edit?applyAmendment=a1')
    expect(effectiveButton()).toBeNull()
  })

  it('套用後可以標記生效', () => {
    renderActions({ isApplied: true })
    fireEvent.click(effectiveButton()!)
    expect(onMarkEffective).toHaveBeenCalledOnce()
  })

  it('不能套用的人看到正在等執行秘書', () => {
    renderActions({ canApply: false })
    expect(screen.getByText(i18n.t('amendments.apply.waiting'))).toBeInTheDocument()
    expect(screen.queryByRole('link')).toBeNull()
  })

  it('未核准的變更不顯示', () => {
    const { container } = renderActions({ status: 'UNDER_REVIEW' })
    expect(container).toBeEmptyDOMElement()
  })
})
