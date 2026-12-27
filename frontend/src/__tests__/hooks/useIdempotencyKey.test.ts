import { describe, expect, it } from 'vitest'
import { renderHook } from '@testing-library/react'
import { IDEMPOTENCY_KEY_HEADER, useIdempotencyKey } from '@/hooks/useIdempotencyKey'

describe('useIdempotencyKey', () => {
  it('同樣內容沿用同一個碼，內容改過或成功後換新碼', () => {
    const { result } = renderHook(() => useIdempotencyKey())
    const keyFor = (payload: unknown) => result.current.headersFor(payload)[IDEMPOTENCY_KEY_HEADER]

    const first = keyFor({ amount: 1 })
    expect(keyFor({ amount: 1 })).toBe(first)

    const changed = keyFor({ amount: 2 })
    expect(changed).not.toBe(first)

    result.current.reset()
    expect(keyFor({ amount: 2 })).not.toBe(changed)
  })
})
