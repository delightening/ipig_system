import { useTranslation } from 'react-i18next'
import { CheckCircle2, Hand, Syringe, Undo2, XCircle } from 'lucide-react'

import { Button } from '@/components/ui/button'
import type { EuthanasiaOrderActions } from '@/lib/api'

/** 卡片上能開啟的對話框。一個動作對應一個（主席的兩種裁決各自一個）。 */
export type EuthanasiaDialogKind =
  | 'approve'
  | 'appeal'
  | 'decide-approve'
  | 'decide-reject'
  | 'execute'
  | 'withdraw'

interface EuthanasiaOrderActionBarProps {
  actions: EuthanasiaOrderActions
  onOpen: (dialog: EuthanasiaDialogKind) => void
}

/** 依後端給的 `actions` 顯示按鈕；沒有任何動作時不佔版面。 */
export function EuthanasiaOrderActionBar({ actions, onOpen }: EuthanasiaOrderActionBarProps) {
  const { t } = useTranslation()
  const { can_respond, can_decide, can_execute, can_withdraw } = actions
  if (!can_respond && !can_decide && !can_execute && !can_withdraw) return null

  return (
    <div className="flex flex-wrap gap-2 pt-1">
      {can_respond && (
        <>
          <Button size="sm" onClick={() => onOpen('approve')}>
            <CheckCircle2 className="mr-1 h-4 w-4" />
            {t('animalActions.euthanasia.pending.approveExecute')}
          </Button>
          <Button size="sm" variant="outline" onClick={() => onOpen('appeal')}>
            <Hand className="mr-1 h-4 w-4" />
            {t('animalActions.euthanasia.pending.requestDeferral')}
          </Button>
        </>
      )}
      {can_decide && (
        <>
          <Button size="sm" onClick={() => onOpen('decide-approve')}>
            <CheckCircle2 className="mr-1 h-4 w-4" />
            {t('animalActions.euthanasia.chair.approveDeferral')}
          </Button>
          <Button size="sm" variant="destructive" onClick={() => onOpen('decide-reject')}>
            <XCircle className="mr-1 h-4 w-4" />
            {t('animalActions.euthanasia.chair.rejectAppeal')}
          </Button>
        </>
      )}
      {can_execute && (
        <Button size="sm" variant="destructive" onClick={() => onOpen('execute')}>
          <Syringe className="mr-1 h-4 w-4" />
          {t('animalActions.euthanasia.execute.action')}
        </Button>
      )}
      {can_withdraw && (
        <Button size="sm" variant="outline" onClick={() => onOpen('withdraw')}>
          <Undo2 className="mr-1 h-4 w-4" />
          {t('animalActions.euthanasia.withdraw.action')}
        </Button>
      )}
    </div>
  )
}
