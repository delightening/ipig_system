import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Loader2, PenLine, RotateCcw } from 'lucide-react'

import { EuthanasiaSignDialog } from '@/components/animal/euthanasia/EuthanasiaSignDialog'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { toast } from '@/components/ui/use-toast'
import { useInvalidateAmendment } from '@/hooks/useInvalidateAmendment'
import { amendmentApi, type EuthanasiaSignature } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'

type SignoffAction = 'vetApprove' | 'vetRevision' | 'chairApprove' | 'chairReturn'

interface AmendmentSignoffActionsProps {
  amendmentId: string
  /** 目前輪到哪一關；沒有權限或不在這兩關時不渲染本元件 */
  stage: 'vet' | 'chair'
}

/** 退回類的動作必須讓申請人知道要改什麼 */
const REQUIRES_COMMENT: SignoffAction[] = ['vetRevision', 'chairReturn']

/**
 * AD-04-01 圖 5.2 的兩個關卡：獸醫師審查主要變更、召集人簽核審查同意書。
 * 召集人核准要輸入密碼簽章，其餘動作只留意見。
 */
export function AmendmentSignoffActions({ amendmentId, stage }: AmendmentSignoffActionsProps) {
  const { t } = useTranslation()
  const invalidateAmendment = useInvalidateAmendment(amendmentId)
  const [action, setAction] = useState<SignoffAction | null>(null)
  const [comment, setComment] = useState('')

  const open = (next: SignoffAction) => {
    setComment('')
    setAction(next)
  }
  const text = (key: string) => t(`amendments.signoff.${action ?? 'vetApprove'}.${key}`)

  const mutation = useMutation({
    mutationFn: ({ target, signature }: { target: SignoffAction; signature?: EuthanasiaSignature }) => {
      const note = comment.trim() || undefined
      switch (target) {
        case 'vetApprove':
          return amendmentApi.vetReview(amendmentId, { decision: 'APPROVE', comment: note })
        case 'vetRevision':
          return amendmentApi.vetReview(amendmentId, { decision: 'REVISION', comment: note })
        case 'chairApprove':
          return amendmentApi.chairDecision(amendmentId, { decision: 'APPROVE', comment: note, ...signature })
        case 'chairReturn':
          return amendmentApi.chairDecision(amendmentId, { decision: 'RETURN', comment: note })
      }
    },
    onSuccess: (_, { target }) => {
      invalidateAmendment()
      toast({ title: t('common.success'), description: t(`amendments.signoff.${target}.success`) })
      setAction(null)
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('amendments.signoff.failed')),
        variant: 'destructive',
      })
    },
  })

  const commentRequired = !!action && REQUIRES_COMMENT.includes(action)
  const commentField = (
    <div className="space-y-2">
      <Label htmlFor="amendment-signoff-comment">
        {t(commentRequired ? 'amendments.signoff.commentRequired' : 'amendments.signoff.commentOptional')}
      </Label>
      <Textarea
        id="amendment-signoff-comment"
        value={comment}
        onChange={(e) => setComment(e.target.value)}
        maxLength={1000}
        rows={4}
      />
    </div>
  )
  const [approve, sendBack]: [SignoffAction, SignoffAction] =
    stage === 'vet' ? ['vetApprove', 'vetRevision'] : ['chairApprove', 'chairReturn']

  return (
    <>
      <Button size="sm" onClick={() => open(approve)}>
        {stage === 'vet' ? <CheckCircle2 className="mr-1 h-4 w-4" /> : <PenLine className="mr-1 h-4 w-4" />}
        {t(`amendments.signoff.${approve}.action`)}
      </Button>
      <Button variant="outline" size="sm" onClick={() => open(sendBack)}>
        <RotateCcw className="mr-1 h-4 w-4" />
        {t(`amendments.signoff.${sendBack}.action`)}
      </Button>

      <EuthanasiaSignDialog
        open={action === 'chairApprove'}
        onOpenChange={(o) => { if (!o) setAction(null) }}
        title={text('title')}
        description={text('description')}
        confirmLabel={text('action')}
        isPending={mutation.isPending}
        onConfirm={(signature) => mutation.mutate({ target: 'chairApprove', signature })}
      >
        {commentField}
      </EuthanasiaSignDialog>

      <Dialog
        open={!!action && action !== 'chairApprove'}
        onOpenChange={(o) => { if (!o) setAction(null) }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{text('title')}</DialogTitle>
            <DialogDescription>{text('description')}</DialogDescription>
          </DialogHeader>
          {commentField}
          <DialogFooter>
            <Button variant="outline" onClick={() => setAction(null)} disabled={mutation.isPending}>
              {t('common.cancel')}
            </Button>
            <Button
              onClick={() => action && mutation.mutate({ target: action })}
              disabled={mutation.isPending || (commentRequired && !comment.trim())}
            >
              {mutation.isPending && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
              {t('common.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
