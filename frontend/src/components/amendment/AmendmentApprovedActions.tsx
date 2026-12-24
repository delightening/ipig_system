import { useTranslation } from 'react-i18next'
import { Link } from 'react-router-dom'
import { CheckCircle2, FilePen, Loader2 } from 'lucide-react'

import { Button } from '@/components/ui/button'
import type { AmendmentStatus } from '@/types/amendment'

interface AmendmentApprovedActionsProps {
  amendment: { id: string; protocol_id: string; status: AmendmentStatus }
  /** 是否已有由這筆變更套用而來的計畫書版本 */
  isApplied: boolean
  canApply: boolean
  canMarkEffective: boolean
  isMarking: boolean
  onMarkEffective: () => void
}

/**
 * 已核准變更的下一步：先由執行秘書套用到計畫書，套用後才能標記生效
 * （後端 `mark_effective` 同樣守衛）。
 */
export function AmendmentApprovedActions({
  amendment,
  isApplied,
  canApply,
  canMarkEffective,
  isMarking,
  onMarkEffective,
}: AmendmentApprovedActionsProps) {
  const { t } = useTranslation()
  if (amendment.status !== 'APPROVED' && amendment.status !== 'ADMIN_APPROVED') return null

  return (
    <>
      {canApply && (
        <Button variant={isApplied ? 'ghost' : 'outline'} size="sm" asChild>
          <Link to={`/protocols/${amendment.protocol_id}/edit?applyAmendment=${amendment.id}`}>
            <FilePen className="mr-1 h-4 w-4" />
            {t(isApplied ? 'amendments.apply.again' : 'amendments.apply.action')}
          </Link>
        </Button>
      )}
      {!isApplied && !canApply && (
        <span className="text-xs text-muted-foreground">{t('amendments.apply.waiting')}</span>
      )}
      {isApplied && canMarkEffective && (
        <Button variant="outline" size="sm" onClick={onMarkEffective} disabled={isMarking}>
          {isMarking ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <>
              <CheckCircle2 className="mr-1 h-4 w-4" />
              {t('protocols.amendments.markEffective')}
            </>
          )}
        </Button>
      )}
    </>
  )
}
