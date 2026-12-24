/**
 * 安樂死單卡片的動作列與倒數。
 *
 * 要釘住的契約：
 * 1. 按鈕只看後端給的 `actions`，前端不自己推權限。沒有任何動作時整列不渲染。
 * 2. 每個按鈕開啟對應的對話框；主席的「核准暫緩」與「駁回」是兩個不同的對話框。
 * 3. 期限已過顯示「已到期」，不顯示負數時間。
 */
import { describe, it, expect, vi } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import type { TFunction } from 'i18next'

// t() 回傳 key 本身，斷言比對 key，不受文案改寫與語系影響。
vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

import { EuthanasiaOrderActionBar } from '@/components/animal/euthanasia/EuthanasiaOrderActionBar'
import { formatCountdown } from '@/components/animal/euthanasia/countdown'
import type { EuthanasiaOrderActions } from '@/lib/api'

const K = 'animalActions.euthanasia'
const none: EuthanasiaOrderActions = {
  can_respond: false,
  can_decide: false,
  can_execute: false,
  can_withdraw: false,
}

describe('EuthanasiaOrderActionBar', () => {
  it('沒有任何動作時不渲染', () => {
    const { container } = render(<EuthanasiaOrderActionBar actions={none} onOpen={vi.fn()} />)
    expect(container).toBeEmptyDOMElement()
  })

  it('PI 只看到同意與申請暫緩', () => {
    const onOpen = vi.fn()
    render(<EuthanasiaOrderActionBar actions={{ ...none, can_respond: true }} onOpen={onOpen} />)

    expect(screen.getAllByRole('button')).toHaveLength(2)
    fireEvent.click(screen.getByText(`${K}.pending.approveExecute`))
    fireEvent.click(screen.getByText(`${K}.pending.requestDeferral`))
    expect(onOpen.mock.calls).toEqual([['approve'], ['appeal']])
  })

  it('主席的兩種裁決各自開啟不同的對話框', () => {
    const onOpen = vi.fn()
    render(<EuthanasiaOrderActionBar actions={{ ...none, can_decide: true }} onOpen={onOpen} />)

    expect(screen.getAllByRole('button')).toHaveLength(2)
    fireEvent.click(screen.getByText(`${K}.chair.approveDeferral`))
    fireEvent.click(screen.getByText(`${K}.chair.rejectAppeal`))
    expect(onOpen.mock.calls).toEqual([['decide-approve'], ['decide-reject']])
  })

  it('執行與撤回各自獨立，互不帶出對方', () => {
    const onOpen = vi.fn()
    const { rerender } = render(
      <EuthanasiaOrderActionBar actions={{ ...none, can_execute: true }} onOpen={onOpen} />,
    )
    expect(screen.getAllByRole('button')).toHaveLength(1)
    fireEvent.click(screen.getByText(`${K}.execute.action`))

    rerender(<EuthanasiaOrderActionBar actions={{ ...none, can_withdraw: true }} onOpen={onOpen} />)
    expect(screen.getAllByRole('button')).toHaveLength(1)
    fireEvent.click(screen.getByText(`${K}.withdraw.action`))

    expect(onOpen.mock.calls).toEqual([['execute'], ['withdraw']])
  })
})

describe('formatCountdown', () => {
  // 把 key 與插值一起印出來，才驗得到算出的時數與分鐘
  const t = ((key: string, vars?: Record<string, number>) =>
    vars ? `${key}:${JSON.stringify(vars)}` : key) as unknown as TFunction
  const now = new Date('2026-12-24T00:00:00Z')

  it('超過一小時顯示時與分', () => {
    expect(formatCountdown('2026-12-24T05:30:00Z', t, now)).toBe(
      `${K}.countdown.hoursMinutes:{"hours":5,"minutes":30}`,
    )
  })

  it('不足一小時只顯示分', () => {
    expect(formatCountdown('2026-12-24T00:45:00Z', t, now)).toBe(
      `${K}.countdown.minutes:{"minutes":45}`,
    )
  })

  it('期限已過或日期無效顯示已到期', () => {
    expect(formatCountdown('2026-12-23T23:00:00Z', t, now)).toBe(`${K}.countdown.expired`)
    expect(formatCountdown('not-a-date', t, now)).toBe(`${K}.countdown.expired`)
  })
})
