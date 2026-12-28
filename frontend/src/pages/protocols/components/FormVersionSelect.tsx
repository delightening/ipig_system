import { useTranslation } from 'react-i18next'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import {
  PROTOCOL_FORM_VERSION_LABELS,
  PROTOCOL_FORM_VERSIONS,
  type ProtocolFormVersion,
} from '@/lib/constants/protocolVersionManifests'

interface FormVersionSelectProps {
  value: ProtocolFormVersion
  onChange: (version: ProtocolFormVersion) => void
  /** 補登中才能改版本 */
  importPending: boolean
}

/** 匯入計畫的表單版本 */
export function FormVersionSelect({ value, onChange, importPending }: FormVersionSelectProps) {
  const { t } = useTranslation()
  return (
    <div className="mb-4 flex flex-wrap items-center gap-2 rounded-md border bg-muted/40 p-3">
      <span className="text-sm font-medium">{t('protocolPages.edit.formVersion.label')}</span>
      <Select
        value={value}
        onValueChange={(v) => onChange(v as ProtocolFormVersion)}
        disabled={!importPending}
      >
        <SelectTrigger className="w-auto min-w-[220px]">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {PROTOCOL_FORM_VERSIONS.map((v) => (
            <SelectItem key={v} value={v}>{PROTOCOL_FORM_VERSION_LABELS[v]}</SelectItem>
          ))}
        </SelectContent>
      </Select>
      <span className="text-xs text-muted-foreground">
        {t(importPending ? 'protocolPages.edit.formVersion.hint' : 'protocolPages.edit.formVersion.hintLocked')}
      </span>
    </div>
  )
}
