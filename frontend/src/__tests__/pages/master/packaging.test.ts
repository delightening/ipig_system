import { describe, expect, it } from 'vitest'

import { outerConversion, toPackFields, uniqueUnitCodes } from '@/pages/master/packaging'

const threeLayer = {
  layers: 3 as const,
  outerUnit: '箱',
  innerUnit: '盒',
  baseUnit: '個',
  innerQty: 10,
  baseQty: 5,
}

describe('packaging', () => {
  it('兩層：外層是包裝單位，換算率為內層數量', () => {
    const p = { ...threeLayer, layers: 2 as const, baseUnit: '盒', baseQty: 1 }
    expect(toPackFields(p)).toEqual({ packUnit: '箱', packQty: 10 })
    expect(outerConversion(p)).toEqual([])
  })

  it('兩層但沒有外層：不需要換算', () => {
    const p = { ...threeLayer, layers: 2 as const, outerUnit: '' }
    expect(toPackFields(p)).toEqual({ packUnit: '盒', packQty: 1 })
  })

  it('三層：1 盒 = 5 個、1 箱 = 50 個，不可把外層數量乘進內層', () => {
    expect(toPackFields(threeLayer)).toEqual({ packUnit: '盒', packQty: 5 })
    expect(outerConversion(threeLayer)).toEqual([{ uom: '箱', factor_to_base: 50 }])
  })

  it('外層與其他層同單位（代碼與中文視為相同）時不重複送換算率', () => {
    expect(outerConversion({ ...threeLayer, outerUnit: 'BX' })).toEqual([])
  })

  it('單位代碼與中文名稱去重', () => {
    expect(uniqueUnitCodes(['盒', 'BX', undefined, '', '桶'])).toEqual(['BX', '桶'])
  })
})
