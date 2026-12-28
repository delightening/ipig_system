import { useCallback, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import api, { type WarehouseTreeNode } from '@/lib/api'
import type { DocumentLine } from '../types'

/** SO 跨倉儲位輔助資料（儲位→所屬倉映射 + 倉別 chip 顯示旗標） */
export interface SoShelfContext {
  openPicker: (lineId: string) => void
  shelfInfo: Map<string, { whId: string; whName: string; whIdx: number; label: string }>
  /** 單內出現 ≥2 個倉才顯示倉別 chip（單倉單零噪音，2026-07-21 定案） */
  showChips: boolean
}

/** 銷貨單的跨倉儲位：查出每個儲位屬於哪個倉，並管理目前開著挑選器的那一行 */
export function useSoShelf(isSo: boolean, lines: DocumentLine[]) {
  const [pickerLineId, setPickerLineId] = useState<string | null>(null)

  // SO 跨倉：儲位 → 所屬倉映射（標籤 / 倉別 chip / 批號過濾用；與樹選單共用快取）
  const { data: whTree } = useQuery({
    queryKey: ['warehouses-with-shelves'],
    queryFn: async () => {
      const res = await api.get<WarehouseTreeNode[]>('/warehouses/with-shelves')
      return res.data
    },
    staleTime: 5 * 60 * 1000,
    enabled: isSo,
  })
  const shelfInfo = useMemo(() => {
    const m = new Map<string, { whId: string; whName: string; whIdx: number; label: string }>()
    whTree?.forEach((wh, i) =>
      wh.shelves.forEach((s) =>
        m.set(s.id, { whId: wh.id, whName: wh.name, whIdx: i, label: `${wh.name} - ${s.name || s.code}` }),
      ),
    )
    return m
  }, [whTree])
  const distinctWhCount = useMemo(() => {
    if (!isSo) return 0
    const set = new Set<string>()
    lines.forEach((l) => {
      const whId =
        l.warehouse_id || (l.storage_location_id ? shelfInfo.get(l.storage_location_id)?.whId : undefined)
      if (whId) set.add(whId)
    })
    return set.size
  }, [isSo, lines, shelfInfo])
  const openPicker = useCallback((lineId: string) => setPickerLineId(lineId), [])
  const closePicker = useCallback(() => setPickerLineId(null), [])
  const soShelf: SoShelfContext | undefined = isSo
    ? { openPicker, shelfInfo, showChips: distinctWhCount >= 2 }
    : undefined

  return { soShelf, shelfInfo, pickerLineId, closePicker }
}
