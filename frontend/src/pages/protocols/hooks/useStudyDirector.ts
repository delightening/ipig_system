import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { type ProtocolResponse } from '@/lib/api'
import { useAuthIsAdmin, useAuthUser } from '@/stores/auth'
import { isStaff, userLabel, type UserOption } from '../components/import-review/users'
import type { SdFieldMode } from '../protocol-edit/SectionBasic'

interface UseStudyDirectorOptions {
  isNew: boolean
  protocol: ProtocolResponse['protocol'] | undefined
  sdName: ProtocolResponse['sd_name'] | undefined
}

/** 計畫書編輯頁的試驗負責人欄位：誰看得到、誰能改、存檔要不要帶上 */
export function useStudyDirector({ isNew, protocol, sdName }: UseStudyDirectorOptions) {
  const { t } = useTranslation()
  const user = useAuthUser()
  const isAdmin = useAuthIsAdmin()

  // ── 計劃負責人（SD）角色化指派 ──────────────────────────────
  // 規則：SD = 本公司內部 EXPERIMENT_STAFF，由執行秘書/admin 指定（客戶/PI 不填）。
  //  · 執秘/admin → 下拉指派任意 staff（select）
  //  · EXPERIMENT_STAFF 本人新增 → 自動帶入自己、唯讀（self）
  //  · 客戶/外部 PI → 隱藏 SD 區塊（hidden），待執秘事後於編輯頁指派
  // GLP 鎖：GLP 計劃一旦已指派 SD 即不可變更（後端亦守一層）。
  const roles = user?.roles ?? []
  const canAssignSd = isAdmin || roles.includes('IACUC_STAFF')
  const isExperimentStaff = roles.includes('EXPERIMENT_STAFF')
  const sdMode: SdFieldMode = canAssignSd ? 'select' : isExperimentStaff ? 'self' : 'hidden'
  const [sdUserId, setSdUserId] = useState('')

  // SD 候選名單（僅執秘/admin 需要；其餘角色不撈以免無權限 403）
  const { data: assignableUsers = [], isLoading: sdLoading } = useQuery({
    queryKey: ['protocols', 'assignable-users'],
    queryFn: async () => (await api.get<UserOption[]>('/protocols/assignable-users')).data,
    enabled: canAssignSd,
  })
  const sdOptions = assignableUsers.filter(isStaff).map((u) => ({ id: u.id, label: userLabel(u) }))

  // 初始化 SD 選擇：新增 + self → 帶入本人；編輯 → 沿用既有 SD；其餘情境清空，
  // 避免同一元件實例切換 context（新建↔編輯、或無 SD 計畫）時殘留 stale 值被送出。
  useEffect(() => {
    if (isNew) {
      setSdUserId(sdMode === 'self' && user?.id ? user.id : '')
    } else if (protocol?.study_director_user_id) {
      setSdUserId(protocol.study_director_user_id)
    } else {
      setSdUserId('')
    }
  }, [isNew, sdMode, user?.id, protocol?.study_director_user_id])

  const selfLabel = user?.display_name || user?.email || ''
  // GLP 鎖以「已持久化的計畫」GLP 狀態為準（非可變 formData），與後端鎖一致：
  // 使用者本地翻 GLP off 不應在 UI 解鎖（後端仍會拒絕）。
  const persistedIsGlp = protocol?.working_content?.basic?.is_glp === true
  const sdLocked = !isNew && persistedIsGlp && !!protocol?.study_director_user_id
  // self 模式顯示：新增帶本人；編輯顯示既有 SD 名（無則提示待指派）
  const sdSelfLabel = isNew
    ? selfLabel
    : sdName || t('aup.basic.sdPendingAssign')

  // SD 僅在「可設定」時帶上：執秘/admin 下拉值；staff 本人新增帶自己。
  // self 模式編輯（staff 不可改）/ 客戶隱藏 → 省略（後端 COALESCE 保留既有）。
  const sdSubmitId =
    sdMode === 'select' ? sdUserId : sdMode === 'self' && isNew ? user?.id : undefined

  return {
    setUserId: setSdUserId,
    submitId: sdSubmitId || undefined,
    fieldProps: { sdMode, sdUserId, sdOptions, sdSelfLabel, sdLocked, sdLoading },
  }
}
