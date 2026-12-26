import type { CostSummaryReport } from '@/types/report'

export interface WarehouseValue {
  warehouse_id: string
  warehouse_name: string
  value: number
  itemCount: number
}

/** 沒有進貨單價、無法估價（畫面標示「未估價」）；價值會算成 0，讓合計偏低。 */
export function isMissingCost(row: { avg_cost?: string | null }): boolean {
  return !(parseFloat(row.avg_cost ?? '') > 0)
}

/** 各倉庫的庫存價值小計，價值高的在前。 */
export function summarizeByWarehouse(rows: CostSummaryReport[]): WarehouseValue[] {
  const byId = new Map<string, WarehouseValue>()
  for (const row of rows) {
    const entry = byId.get(row.warehouse_id) ?? {
      warehouse_id: row.warehouse_id,
      warehouse_name: row.warehouse_name,
      value: 0,
      itemCount: 0,
    }
    entry.value += parseFloat(row.total_value ?? '') || 0
    entry.itemCount += 1
    byId.set(row.warehouse_id, entry)
  }
  return [...byId.values()].sort((a, b) => b.value - a.value)
}

/** 不重複的品項數（同一品項放在多個倉庫只算一項）。 */
export function countProducts(rows: CostSummaryReport[]): number {
  return new Set(rows.map((r) => r.product_id)).size
}
