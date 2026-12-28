import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { ProtocolResponse } from '@/lib/api'
import { DEMO_PROTOCOL_DETAIL_P1 } from '@/lib/guest-demo/protocols'
import type { ProtocolFormData } from '@/types/protocol'
import { defaultFormData } from '../protocol-edit/constants'
import { mergeProtocolData } from '../protocol-edit/mergeProtocolData'
import { setWorkingContentValue, withNewProtocolDefaults } from '../protocol-edit/workingContent'

interface UseProtocolFormOptions {
  isNew: boolean
  isGuestUser: boolean
  protocol: ProtocolResponse['protocol'] | undefined
}

/** 計畫書表單內容：載入既有內容或預設值，並記錄有沒有未儲存的修改 */
export function useProtocolForm({ isNew, isGuestUser, protocol }: UseProtocolFormOptions) {
  const { t } = useTranslation()
  const [formData, setFormData] = useState<ProtocolFormData>(() => structuredClone(defaultFormData))
  const [isDirty, setIsDirty] = useState(false)

  useEffect(() => {
    if (!isNew) return
    // R51 follow-up：guest 進 /protocols/new 改為預填 demo 計畫書讓使用者體驗表單流程
    //（fieldset disabled 已擋寫入；左欄 sticky 提醒不會儲存）。
    if (isGuestUser) {
      setFormData((prev) => mergeProtocolData(DEMO_PROTOCOL_DETAIL_P1.protocol, prev, t))
      return
    }
    // 一般 user：保留原本「最小預設值」行為（避免 PI 看到完全空表覺得不友善）
    setFormData((prev) => withNewProtocolDefaults(prev, t))
  }, [isNew, isGuestUser, t])

  useEffect(() => {
    if (protocol) {
      setFormData((prev) => mergeProtocolData(protocol, prev, t))
    }
  }, [protocol, t])

  // 各章節直接寫 formData 的欄位（名稱、日期、附件、簽名）也要標記未儲存
  const editFormData: typeof setFormData = (update) => {
    setIsDirty(true)
    setFormData(update)
  }

  const updateWorkingContent = (section: keyof ProtocolFormData['working_content'], path: string, value: unknown) =>
    editFormData((prev) => ({
      ...prev,
      working_content: setWorkingContentValue(prev.working_content, section, path, value),
    }))

  return { formData, editFormData, updateWorkingContent, isDirty, setIsDirty }
}
