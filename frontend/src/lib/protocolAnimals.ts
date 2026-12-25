/**
 * 動物總數：由動物清單各列數量加總（表單沒有獨立的總數欄位）
 */
export function sumAnimals(animals: { number?: number }[] | undefined): number {
  return (animals ?? []).reduce((sum, a) => sum + (a.number || 0), 0)
}
