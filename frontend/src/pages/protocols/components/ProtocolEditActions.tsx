import { useTranslation } from 'react-i18next'
import { Loader2, Save, Send } from 'lucide-react'
import { AIReviewButton } from '@/components/protocol/AIReviewButton'
import { Button } from '@/components/ui/button'
import type { useApplyAmendment } from '../hooks/useApplyAmendment'
import type { useProtocolSave } from '../hooks/useProtocolSave'

type ProtocolSave = ReturnType<typeof useProtocolSave>

/** 套用變更模式：只有「套用並存成新版本」 */
export function ApplyAmendmentButton({
  save,
  apply,
  isDirty,
}: {
  save: ProtocolSave
  apply: ReturnType<typeof useApplyAmendment>
  isDirty: boolean
}) {
  const { t } = useTranslation()
  return (
    <Button
      size="sm"
      onClick={save.handleApplyAmendment}
      disabled={!apply.amendment || apply.mutation.isPending || (!isDirty && !apply.remark.trim())}
    >
      {apply.mutation.isPending
        ? <Loader2 className="mr-2 h-4 w-4 animate-spin" />
        : <Save className="mr-2 h-4 w-4" />}
      {t('amendments.apply.save')}
    </Button>
  )
}

/** 一般模式：存草稿、AI 預審、送審；id 為空表示新增，還不能送審 */
export function ProtocolEditActions({
  id,
  save,
  isGuestUser,
}: {
  id: string | undefined
  save: ProtocolSave
  isGuestUser: boolean
}) {
  const { t } = useTranslation()
  return (
    <div className="flex gap-2">
      {/* R32: guest 看得到按鈕但點擊 no-op + toast（demo 體驗用，不能真寫 DB）*/}
      <Button
        size="sm"
        variant="outline"
        onClick={save.handleSave}
        disabled={!isGuestUser && save.isSaving}
        title={isGuestUser ? t('guest.demoSaveBlocked') : undefined}
      >
        {!isGuestUser && save.isSaving ? (
          <Loader2 className="mr-2 h-4 w-4 animate-spin" />
        ) : (
          <Save className="mr-2 h-4 w-4" />
        )}
        {t('aup.saveDraft')}
      </Button>
      {id && !isGuestUser && (
        <AIReviewButton protocolId={id} />
      )}
      {id && (
        <Button
          size="sm"
          onClick={save.handleSubmit}
          disabled={!isGuestUser && save.isSubmitting}
          title={isGuestUser ? t('guest.demoSubmitBlocked') : undefined}
        >
          {!isGuestUser && save.isSubmitting ? (
            <Loader2 className="mr-2 h-4 w-4 animate-spin" />
          ) : (
            <Send className="mr-2 h-4 w-4" />
          )}
          {t('aup.submitForReview')}
        </Button>
      )}
    </div>
  )
}
