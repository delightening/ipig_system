import { Trans, useTranslation } from 'react-i18next'
import { ArrowRight } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import type { ProtocolFormVersion } from '@/lib/constants/protocolVersionManifests'
import type { ProtocolFormData } from '@/types/protocol'
import { sectionKeys } from '../protocol-edit/constants'
import { findNextEmptyField } from '../protocol-edit/validation'

/** 訪客試用新增頁的提醒：內容為範例，不會儲存 */
export function GuestDemoNotice() {
  const { t } = useTranslation()
  return (
    <Card className="border-status-warning-border bg-status-warning-bg">
      <CardContent className="p-4 space-y-2">
        <div className="font-semibold text-status-warning-text">{t('protocolPages.edit.demo.title')}</div>
        <p className="text-sm text-status-warning-text">
          <Trans i18nKey="protocolPages.edit.demo.description" components={{ strong: <strong /> }} />
        </p>
        <p className="text-xs text-status-warning-text/80">
          {t('protocolPages.edit.demo.hint')}
        </p>
      </CardContent>
    </Card>
  )
}

interface ProtocolSectionNavProps {
  activeSection: string
  onSelect: (section: string) => void
  formData: ProtocolFormData
  formVersion: ProtocolFormVersion
}

/** 左側章節清單，下方帶到下一個必填空白欄位 */
export function ProtocolSectionNav({ activeSection, onSelect, formData, formVersion }: ProtocolSectionNavProps) {
  const { t } = useTranslation()
  const next = findNextEmptyField(formData, t, formVersion)
  return (
    <Card className="h-fit">
      <CardHeader>
        <CardTitle className="text-lg">{t('aup.sections')}</CardTitle>
      </CardHeader>
      <CardContent className="p-2">
        <nav className="space-y-1">
          {sectionKeys.map((section) => (
            <button
              key={section.key}
              onClick={() => onSelect(section.key)}
              className={`w-full flex items-start gap-3 px-3 py-2 rounded-lg text-left transition-colors ${activeSection === section.key
                ? 'bg-primary/10 text-primary'
                : 'text-muted-foreground hover:bg-muted'
                }`}
            >
              <section.icon className="h-4 w-4 mt-0.5 shrink-0" />
              <span className="text-sm font-medium">{t(section.labelKey)}</span>
            </button>
          ))}
        </nav>
        {next && (
          <div className="mt-3 px-2">
            <Button
              variant="outline"
              size="sm"
              className="gap-1 max-w-full"
              onClick={() => onSelect(next.section)}
            >
              <span className="text-xs">{t('aup.nextEmptyField')}</span>
              <ArrowRight className="h-3.5 w-3.5 shrink-0" />
            </Button>
            <p className="text-[11px] text-muted-foreground mt-1 px-1 truncate">{next.label}</p>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
