import { useCallback } from 'react'
import { useNavigate } from 'react-router-dom'

/**
 * 返回上一頁；站內沒有上一頁時（新分頁、信件連結、直接輸入網址）改到 fallback。
 *
 * 看 React Router 寫在 history.state 的 idx（本分頁第幾個站內頁面，從 0 起算），
 * 不看 location.key：從轉址進來時（例如 TodoLinkRedirect）key 已經換掉，但仍是第一頁。
 */
export function useGoBack(fallback: string) {
  const navigate = useNavigate()

  return useCallback(() => {
    const idx: unknown = window.history.state?.idx
    if (typeof idx === 'number' && idx > 0) {
      navigate(-1)
    } else {
      navigate(fallback, { replace: true })
    }
  }, [navigate, fallback])
}
