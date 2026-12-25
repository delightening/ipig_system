import { describe, expect, it } from 'vitest'

import type { CostSummaryReport } from '@/types/report'
import { countProducts, isMissingCost, summarizeByWarehouse } from '../inventoryValue'

function row(over: Partial<CostSummaryReport>): CostSummaryReport {
  return {
    warehouse_id: 'w1',
    warehouse_code: 'W1',
    warehouse_name: '主倉',
    product_id: 'p1',
    product_sku: 'S1',
    product_name: '手套',
    qty_on_hand: '10',
    avg_cost: '5',
    total_value: '50',
    ...over,
  }
}

describe('inventoryValue', () => {
  it('沒有平均進價或進價為 0 都算沒有進價', () => {
    expect(isMissingCost(row({ avg_cost: undefined }))).toBe(true)
    expect(isMissingCost(row({ avg_cost: '0.0000' }))).toBe(true)
    expect(isMissingCost(row({ avg_cost: '0.5' }))).toBe(false)
  })

  it('依倉庫小計，價值高的在前；同品項跨倉只算一項', () => {
    const rows = [
      row({}),
      row({ product_id: 'p2', avg_cost: undefined, total_value: '0' }),
      row({ warehouse_id: 'w2', warehouse_name: '冷藏倉', total_value: '80' }),
    ]
    expect(summarizeByWarehouse(rows)).toEqual([
      { warehouse_id: 'w2', warehouse_name: '冷藏倉', value: 80, itemCount: 1 },
      { warehouse_id: 'w1', warehouse_name: '主倉', value: 50, itemCount: 2 },
    ])
    expect(countProducts(rows)).toBe(2)
  })
})
