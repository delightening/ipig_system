import { useCallback, useRef } from 'react'

/** 後端用來辨認「同一次操作」的標頭（backend/src/services/idempotency.rs）。 */
export const IDEMPOTENCY_KEY_HEADER = 'Idempotency-Key'

/**
 * 新增類請求的識別碼：同樣的內容重送時沿用同一個碼，後端會回傳原本那一筆而不是再建一筆。
 *
 * - 內容改過就換新碼（視為另一次操作）
 * - 成功後要呼叫 `reset`，之後再送相同內容才會真的新增第二筆
 */
export function useIdempotencyKey() {
  const current = useRef<{ content: string; key: string } | null>(null)

  const headersFor = useCallback((payload: unknown) => {
    const content = JSON.stringify(payload)
    if (current.current?.content !== content) {
      current.current = { content, key: crypto.randomUUID() }
    }
    return { [IDEMPOTENCY_KEY_HEADER]: current.current.key }
  }, [])

  const reset = useCallback(() => {
    current.current = null
  }, [])

  return { headersFor, reset }
}
