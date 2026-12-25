import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'

import type { EuthanasiaDialogKind } from './EuthanasiaOrderActionBar'
import { EuthanasiaReasonDialog } from './EuthanasiaReasonDialog'
import { EuthanasiaSignDialog } from './EuthanasiaSignDialog'
import { EuthanasiaWitnessField } from './EuthanasiaWitnessField'
import type { useEuthanasiaActions } from './useEuthanasiaActions'

interface EuthanasiaOrderDialogsProps {
  dialog: EuthanasiaDialogKind | null
  onClose: () => void
  mutations: ReturnType<typeof useEuthanasiaActions>
}

interface DecisionNoteFieldProps {
  value: string
  onChange: (value: string) => void
  disabled: boolean
}

/** 主席的裁決說明（選填） */
function DecisionNoteField({ value, onChange, disabled }: DecisionNoteFieldProps) {
  const { t } = useTranslation()
  return (
    <div className="space-y-2">
      <Label htmlFor="euthanasia-decision-note">
        {t('animalActions.euthanasia.chair.decisionNoteOptional')}
      </Label>
      <Textarea
        id="euthanasia-decision-note"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={t('animalActions.euthanasia.chair.decisionNoteHint')}
        rows={3}
        disabled={disabled}
      />
    </div>
  )
}

/** 一張單的所有對話框。同一時間只開一個，由 `dialog` 決定。 */
export function EuthanasiaOrderDialogs({ dialog, onClose, mutations }: EuthanasiaOrderDialogsProps) {
  const { t } = useTranslation()
  const { approve, appeal, decide, execute, withdraw } = mutations
  const [comment, setComment] = useState('')
  const [witnessId, setWitnessId] = useState('')
  const closeOnDismiss = (open: boolean) => {
    if (!open) onClose()
  }
  const deciding = dialog === 'decide-approve' || dialog === 'decide-reject'
  const decision = dialog === 'decide-approve' ? 'approve_appeal' : 'reject_appeal'

  // 裁決說明與在場人員跟著對話框走：換一個動作或重新開啟都從空白開始
  useEffect(() => {
    setComment('')
    setWitnessId('')
  }, [dialog])

  return (
    <>
      <EuthanasiaSignDialog
        open={dialog === 'approve'}
        onOpenChange={closeOnDismiss}
        title={t('animalActions.euthanasia.pending.approveExecute')}
        description={t('animalActions.euthanasia.sign.approveDescription')}
        confirmLabel={t('animalActions.euthanasia.pending.approveExecute')}
        isPending={approve.isPending}
        onConfirm={(signature) => approve.mutate(signature)}
      />

      <EuthanasiaReasonDialog
        open={dialog === 'appeal'}
        onOpenChange={closeOnDismiss}
        title={t('animalActions.euthanasia.pending.appealTitle')}
        description={t('animalActions.euthanasia.pending.appealNote1')}
        reasonLabel={t('animalActions.euthanasia.pending.appealReasonRequired')}
        reasonHint={t('animalActions.euthanasia.pending.appealReasonHint')}
        confirmLabel={t('animalActions.euthanasia.pending.submitAppeal')}
        isPending={appeal.isPending}
        onConfirm={(reason) => appeal.mutate(reason)}
      >
        <p className="text-sm text-status-warning-text">
          {t('animalActions.euthanasia.pending.appealNote2')}
        </p>
      </EuthanasiaReasonDialog>

      <EuthanasiaSignDialog
        open={deciding}
        onOpenChange={closeOnDismiss}
        title={
          decision === 'approve_appeal'
            ? t('animalActions.euthanasia.chair.approveDeferral')
            : t('animalActions.euthanasia.chair.rejectDeferral')
        }
        description={
          decision === 'approve_appeal'
            ? t('animalActions.euthanasia.chair.approveExplain')
            : t('animalActions.euthanasia.chair.rejectExplain')
        }
        confirmLabel={t('animalActions.euthanasia.chair.confirmDecision')}
        destructive={decision === 'reject_appeal'}
        isPending={decide.isPending}
        onConfirm={(signature) => decide.mutate({ decision, comment, signature })}
      >
        <DecisionNoteField value={comment} onChange={setComment} disabled={decide.isPending} />
      </EuthanasiaSignDialog>

      <EuthanasiaSignDialog
        open={dialog === 'execute'}
        onOpenChange={closeOnDismiss}
        title={t('animalActions.euthanasia.execute.title')}
        description={t('animalActions.euthanasia.execute.description')}
        confirmLabel={t('animalActions.euthanasia.execute.confirm')}
        destructive
        isPending={execute.isPending}
        confirmDisabled={!witnessId}
        onConfirm={(signature) => execute.mutate({ signature, witnessId })}
      >
        <EuthanasiaWitnessField
          value={witnessId}
          onChange={setWitnessId}
          disabled={execute.isPending}
        />
      </EuthanasiaSignDialog>

      <EuthanasiaReasonDialog
        open={dialog === 'withdraw'}
        onOpenChange={closeOnDismiss}
        title={t('animalActions.euthanasia.withdraw.title')}
        description={t('animalActions.euthanasia.withdraw.description')}
        reasonLabel={t('animalActions.euthanasia.withdraw.reasonLabel')}
        reasonHint={t('animalActions.euthanasia.withdraw.reasonHint')}
        confirmLabel={t('animalActions.euthanasia.withdraw.confirm')}
        isPending={withdraw.isPending}
        onConfirm={(reason) => withdraw.mutate(reason)}
      />
    </>
  )
}
