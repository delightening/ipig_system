import type { TFunction } from 'i18next'
import type { ProtocolFormData } from '@/types/protocol'

type WorkingContent = ProtocolFormData['working_content']

/** 改寫內容中的一個欄位；path 以「.」分層，空字串代表整個章節就是一個值 */
export function setWorkingContentValue(
  content: WorkingContent,
  section: keyof WorkingContent,
  path: string,
  value: unknown,
): WorkingContent {
  const newContent = { ...content }
  if (path === '') {
    // 頂層純量欄位（如 document_archiving）：section 本身即為值
    ;(newContent as Record<string, unknown>)[section] = value
    return newContent as WorkingContent
  }
  const sectionData: Record<string, unknown> = { ...(newContent[section] as Record<string, unknown>) }
  if (path.includes('.')) {
    const parts = path.split('.')
    let current = sectionData as Record<string, unknown>
    for (let i = 0; i < parts.length - 1; i++) {
      current[parts[i]] = { ...(current[parts[i]] as Record<string, unknown>) }
      current = current[parts[i]] as Record<string, unknown>
    }
    current[parts[parts.length - 1]] = value
  } else {
    sectionData[path] = value
  }
  ;(newContent as Record<string, unknown>)[section] = sectionData
  return newContent as WorkingContent
}

/** 新增計畫書時先填好機構、飼養地點、人道終點與屍體處理 */
export function withNewProtocolDefaults(prev: ProtocolFormData, t: TFunction): ProtocolFormData {
  const updated = { ...prev }
  if (!updated.working_content.basic.facility?.title?.trim()) {
    updated.working_content.basic.facility = {
      ...updated.working_content.basic.facility,
      title: t('aup.defaults.facilityName'),
    }
  }
  if (!updated.working_content.basic.housing_location?.trim()) {
    updated.working_content.basic.housing_location = t('aup.defaults.housingLocation')
  }
  if (!updated.working_content.design.endpoints.humane_endpoint?.trim()) {
    updated.working_content.design.endpoints.humane_endpoint = t('aup.defaults.humaneEndpoint')
  }
  if (!updated.working_content.design.carcass_disposal.method?.trim()) {
    updated.working_content.design.carcass_disposal.method = t('aup.defaults.carcassDisposal')
  }
  return updated
}
