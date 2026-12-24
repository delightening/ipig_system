import { render, screen } from '@testing-library/react'
import { beforeEach, describe, expect, it } from 'vitest'

import i18n from '@/lib/i18n'
import type { Protocol } from '@/lib/api'

import { ProtocolInfoCards } from '../ProtocolInfoCards'

function renderCards(numbers: Partial<Protocol>) {
  return render(<ProtocolInfoCards protocol={{ id: 'p1', ...numbers } as Protocol} />)
}

describe('ProtocolInfoCards 編號', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-TW')
  })

  it('核准後同時顯示核准編號與申請編號', () => {
    renderCards({ iacuc_no: 'PIG-115003', application_no: 'APIG-115005' })
    expect(screen.getByText('PIG-115003')).toBeInTheDocument()
    expect(screen.getByText('申請編號：APIG-115005')).toBeInTheDocument()
  })

  it('審查中只顯示申請編號一次', () => {
    renderCards({ iacuc_no: 'APIG-115005' })
    expect(screen.getByText('APIG-115005')).toBeInTheDocument()
    expect(screen.queryByText(/申請編號：/)).not.toBeInTheDocument()
  })
})
