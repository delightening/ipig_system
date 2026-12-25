import { useCallback, useEffect, useRef } from 'react'
import { useBlocker, type BlockerFunction } from 'react-router-dom'

interface UnsavedChangesGuard {
  isBlocked: boolean
  proceed: () => void
  reset: () => void
  /** 已存檔時呼叫：同一輪接著 navigate 不會被攔下（此時 isDirty 還沒重新渲染） */
  markSaved: () => void
}

/**
 * 有未儲存內容時，攔下離開頁面的動作：
 * 站內換頁與瀏覽器上一頁由 useBlocker 攔截，關閉分頁與重新整理由 beforeunload 攔截。
 * 只改網址參數（切換章節）不算離開。
 */
export function useUnsavedChangesGuard(isDirty: boolean): UnsavedChangesGuard {
  const isDirtyRef = useRef(isDirty)

  useEffect(() => {
    isDirtyRef.current = isDirty
    if (!isDirty) return
    const handler = (e: BeforeUnloadEvent) => {
      e.preventDefault()
      e.returnValue = ''
    }
    window.addEventListener('beforeunload', handler)
    return () => window.removeEventListener('beforeunload', handler)
  }, [isDirty])

  const shouldBlock = useCallback<BlockerFunction>(
    ({ currentLocation, nextLocation }) =>
      isDirtyRef.current && currentLocation.pathname !== nextLocation.pathname,
    [],
  )
  const blocker = useBlocker(shouldBlock)

  const markSaved = useCallback(() => {
    isDirtyRef.current = false
  }, [])

  return {
    isBlocked: blocker.state === 'blocked',
    proceed: () => blocker.proceed?.(),
    reset: () => blocker.reset?.(),
    markSaved,
  }
}
