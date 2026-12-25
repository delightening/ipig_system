import api from '@/lib/api'

/**
 * 從 Content-Disposition header 解析下載檔名（RFC 6266）。
 * 優先 `filename*=UTF-8''<percent-encoded>`（中文用），回退 `filename="..."`。
 * 解析失敗回 null，由 caller 提供 fallback。
 */
export function parseFilenameFromContentDisposition(header: string | undefined): string | null {
  if (!header) return null
  // RFC 5987：filename*=UTF-8''%E6%93%8D...
  const star = header.match(/filename\*\s*=\s*(?:UTF-8'[^']*')?([^;]+)/i)
  if (star?.[1]) {
    try {
      return decodeURIComponent(star[1].trim().replace(/^"|"$/g, ''))
    } catch {
      // 落到 plain filename 路徑
    }
  }
  const plain = header.match(/filename\s*=\s*"?([^";]+)"?/i)
  return plain?.[1]?.trim() || null
}

/** 下載後端回傳的檔案；檔名以 Content-Disposition 為準。 */
export async function downloadFile(url: string, fallbackName: string): Promise<void> {
  const res = await api.get<Blob>(url, { responseType: 'blob' })
  const objectUrl = URL.createObjectURL(res.data)
  const link = document.createElement('a')
  link.href = objectUrl
  link.download = parseFilenameFromContentDisposition(res.headers['content-disposition']) ?? fallbackName
  link.click()
  URL.revokeObjectURL(objectUrl)
}
