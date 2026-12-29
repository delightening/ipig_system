import { Navigate, useSearchParams } from 'react-router-dom'

import { notificationTargetPath } from '@/lib/notificationRoute'

/**
 * `/todo-link?type=&id=`：桌面儀表的待辦連結。
 *
 * 桌面程式只知道待辦的類型與 id；對應到哪一頁由 `notificationTargetPath` 決定，
 * 頁面搬家時不必重裝桌面程式。沒有對應頁面就到通知中心。
 */
export function TodoLinkRedirect() {
  const [params] = useSearchParams()
  const target = notificationTargetPath({
    related_entity_type: params.get('type') ?? undefined,
    related_entity_id: params.get('id') ?? undefined,
    kind: 'action',
  })
  return <Navigate to={target ?? '/notifications'} replace />
}
