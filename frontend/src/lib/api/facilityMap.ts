import api from './client'

export const FACILITY_MAP_LAYERS = ['electrical', 'equipment', 'cameras', 'storage'] as const

/** 各圖層元素的格式由 3D 網站定義，這裡只保管與計數 */
export type FacilityMapData = Record<(typeof FACILITY_MAP_LAYERS)[number], unknown[]>

export interface FacilityMapResponse {
  data: FacilityMapData
  updated_at: string | null
  can_view_storage: boolean
}

export const facilityMapApi = {
  get: () => api.get<FacilityMapResponse>('/facility-map').then((res) => res.data),
  publish: (data: FacilityMapData) =>
    api.put<FacilityMapResponse>('/facility-map', data).then((res) => res.data),
}
