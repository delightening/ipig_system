import { useCallback, useRef } from 'react'

/** 後端用來辨認「同一次操作」的標頭（backend/src/services/idempotency.rs）。 */
export const IDEMPOTENCY_KEY_HEADER = 'Idempotency-Key'

/**
 * 新增類請求的識別碼：同樣的內容重送時沿用同一個碼，後端會回傳原本那一筆而不是再建一筆。
 *
 * - 內容改過就換新碼（視為另一次操作）
 * - 成功後要呼叫 `reset`，之後再送相同內容才會真的新增第二筆
 * - 一次送出多筆時，每筆給不同的 `slot`，各自保有自己的碼
 */
export function useIdempotencyKey() {
  const current = useRef(new Map<string, { content: string; key: string }>())

  const headersFor = useCallback((payload: unknown, slot = '') => {
    const content = JSON.stringify(payload)
    let entry = current.current.get(slot)
    if (entry?.content !== content) {
      entry = { content, key: crypto.randomUUID() }
      current.current.set(slot, entry)
    }
    return { [IDEMPOTENCY_KEY_HEADER]: entry.key }
  }, [])

  const reset = useCallback(() => {
    current.current.clear()
  }, [])

  return { headersFor, reset }
}
