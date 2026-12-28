import type { Product } from '@/lib/api'
import type { DocumentLine } from './types'

/** 品項有管理效期／批號才顯示；品項資料還沒載入時一律顯示 */
export function lineTracking(line: DocumentLine, products: Product[] | undefined) {
  const product = products?.find((p) => p.id === line.product_id)
  return {
    showExpiry: !product || product.track_expiry,
    showBatch: !product || product.track_batch,
  }
}
