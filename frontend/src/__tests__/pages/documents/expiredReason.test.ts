import { describe, expect, it } from 'vitest'

import { needsExpiredReason } from '@/pages/documents/expiry'

describe('needsExpiredReason', () => {
  it('只有領用已過期的批號才要填原因', () => {
    expect(needsExpiredReason('SO', '2000-01-01')).toBe(true)
    expect(needsExpiredReason('SO', '2999-01-01')).toBe(false)
    expect(needsExpiredReason('SO', '')).toBe(false)
    expect(needsExpiredReason('SO', undefined)).toBe(false)
  })

  it('報廢、調撥、盤點可以直接處理過期品', () => {
    for (const type of ['ADJ', 'TR', 'STK']) expect(needsExpiredReason(type, '2000-01-01')).toBe(false)
  })
})
