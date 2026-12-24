import { UOM_MAP } from '@/lib/utils'

/**
 * 單位代碼或中文名稱 → 單位代碼（查不到的自填量詞原樣回傳）。
 * ⚠️ 這裡比對的是 UOM_MAP 的**固定 zh-TW 名稱**（後端與舊資料把中文單位名存進單位欄位），
 * 與目前 UI 語系無關，所以刻意不改走 i18n。
 */
export function unitToCode(value: string | null | undefined): string {
  if (!value?.trim()) return ''
  if (UOM_MAP[value]) return value
  const entry = Object.entries(UOM_MAP).find(([, name]) => name === value)
  return entry ? entry[0] : value
}

export interface PackagingLayers {
  layers: 2 | 3
  outerUnit: string
  innerUnit: string
  baseUnit: string
  /** 1 外層 = innerQty 內層 */
  innerQty: number
  /** 1 內層 = baseQty 基礎單位（三層才有意義） */
  baseQty: number
}

/**
 * 包裝結構 → 後端的 pack_unit / pack_qty。
 * pack_qty 的定義是「1 個 pack_unit 等於多少基本單位」，後端直接拿它當換算率。
 *
 * 三層時 pack_unit 是內層，所以只能乘 baseQty；乘上 innerQty 會變成外層的換算率，
 * 「1 箱 = 10 盒、1 盒 = 5 個」會被記成「1 盒 = 50 個」。外層另由 {@link outerConversion} 帶入。
 */
export function toPackFields(p: PackagingLayers): { packUnit: string; packQty: number } {
  if (p.layers === 3) return { packUnit: p.innerUnit || p.baseUnit, packQty: p.baseQty }
  return { packUnit: p.outerUnit || p.innerUnit, packQty: p.outerUnit ? p.innerQty : 1 }
}

/** 三層包裝中外層對基本單位的換算率；兩層或外層與其他層同單位時不需要。 */
export function outerConversion(
  p: PackagingLayers,
): Array<{ uom: string; factor_to_base: number }> {
  if (p.layers !== 3 || !p.outerUnit) return []
  const outer = unitToCode(p.outerUnit)
  if (outer === unitToCode(p.innerUnit) || outer === unitToCode(p.baseUnit)) return []
  return [{ uom: p.outerUnit, factor_to_base: p.innerQty * p.baseQty }]
}

/** 去重後的單位代碼清單（空值略過，保留順序）。 */
export function uniqueUnitCodes(values: Array<string | null | undefined>): string[] {
  return [...new Set(values.map(unitToCode).filter(Boolean))]
}
