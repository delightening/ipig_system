import { useTranslation } from 'react-i18next'
import { FileText, History, ListTodo, UserPlus, ClipboardCheck } from 'lucide-react'

import { PageHeader } from '@/components/ui/page-header'
import { PageTabs, PageTabContent } from '@/components/ui/page-tabs'
import { useAuthHasPermission, useAuthIsAdmin } from '@/stores/auth'

import { ProtocolListTab } from './components/ProtocolListTab'
import { ProtocolTemplateVersionsTab } from './components/template-versions/ProtocolTemplateVersionsTab'
import { ApplicationNoticesTab } from './components/application-notices/ApplicationNoticesTab'
import { ProtocolFollowupsTab } from './components/ProtocolFollowupsTab'
import { PiAccountInvitesTab } from './components/PiAccountInvitesTab'

/**
 * 計畫書管理：計畫書清單分頁 + 計畫書範本版本登記分頁（後者僅系統管理員可見）。
 */
export function ProtocolsPage() {
  const { t } = useTranslation()
  const isAdmin = useAuthIsAdmin()
  const canManageFollowups = useAuthHasPermission()('aup.protocol.change_status')

  const tabs = [
    { value: 'list', label: t('protocols.title'), icon: FileText },
    { value: 'followups', label: t('protocolPages.list.tabs.followups'), icon: ListTodo, hidden: !canManageFollowups },
    { value: 'templates', label: t('protocolPages.list.tabs.templates'), icon: History, hidden: !isAdmin },
    { value: 'app-notices', label: t('protocolPages.list.tabs.appNotices'), icon: ClipboardCheck, hidden: !isAdmin },
    { value: 'pi-invites', label: t('protocolPages.list.tabs.piInvites'), icon: UserPlus, hidden: !isAdmin },
  ]

  return (
    <div className="space-y-6">
      <PageHeader title={t('protocols.title')} description={t('protocols.subtitle')} />
      <PageTabs tabs={tabs} defaultTab="list">
        <PageTabContent value="list">
          <ProtocolListTab />
        </PageTabContent>
        <PageTabContent value="followups">
          <ProtocolFollowupsTab />
        </PageTabContent>
        <PageTabContent value="templates">
          <ProtocolTemplateVersionsTab />
        </PageTabContent>
        <PageTabContent value="app-notices">
          <ApplicationNoticesTab />
        </PageTabContent>
        <PageTabContent value="pi-invites">
          <PiAccountInvitesTab />
        </PageTabContent>
      </PageTabs>
    </div>
  )
}
