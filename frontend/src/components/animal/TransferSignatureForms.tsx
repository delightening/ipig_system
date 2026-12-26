import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { transferApi, signatureApi, type SignRecordRequest } from '@/lib/api'
import { Card, CardContent } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { PasswordSignatureForm } from '@/components/ui/password-signature-form'
import { toast } from '@/components/ui/use-toast'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { getApiErrorMessage } from '@/lib/apiError'
import { CheckCircle2, Loader2, PenLine } from 'lucide-react'

// --- Approve Form (PI signature) ---

export function ApproveForm({ transferId, invalidate }: { transferId: string; invalidate: () => void }) {
    const { t } = useTranslation()
    const [showSignature, setShowSignature] = useState(false)

    const mutation = useMutation({
        mutationFn: async (payload: SignRecordRequest) => {
            await signatureApi.signTransfer(transferId, { ...payload, signature_type: 'APPROVE' })
            return transferApi.approve(transferId)
        },
        onSuccess: () => {
            toast({ title: t('common.success'), description: t('animalActions.transfer.approve.approved') })
            setShowSignature(false)
            invalidate()
        },
        onError: (e: unknown) => toast({ title: t('common.error'), description: getApiErrorMessage(e, t('animalActions.transfer.approve.failed')), variant: 'destructive' }),
    })

    return (
        <Card className="border-status-success-border">
            <CardContent className="pt-4 space-y-3">
                {!showSignature ? (
                    <Button
                        onClick={() => setShowSignature(true)}
                        className="bg-status-success-solid hover:bg-status-success-solid/90"
                    >
                        <PenLine className="h-4 w-4 mr-2" />
                        {t('animalActions.transfer.approve.button')}
                    </Button>
                ) : (
                    <div className="space-y-3">
                        <div className="flex items-center gap-2 text-sm font-medium text-foreground">
                            <PenLine className="h-4 w-4" />
                            {t('animalActions.transfer.approve.signatureConfirm', { signature: t('signature.handwriting') })}
                        </div>
                        <PasswordSignatureForm
                            onSign={(payload) => mutation.mutate(payload)}
                            onCancel={() => setShowSignature(false)}
                            isPending={mutation.isPending}
                        />
                    </div>
                )}
            </CardContent>
        </Card>
    )
}

// --- Complete Form（執行秘書確認即可，不需簽章）---

export function CompleteForm({ transferId, external, invalidate }: { transferId: string; external: boolean; invalidate: () => void }) {
    const { t } = useTranslation()
    const { dialogState, confirm } = useConfirmDialog()

    const mutation = useMutation({
        mutationFn: () => transferApi.complete(transferId),
        onSuccess: () => {
            toast({ title: t('common.success'), description: t(external ? 'animalActions.transfer.complete.completedExternal' : 'animalActions.transfer.complete.completed') })
            invalidate()
        },
        onError: (e: unknown) => toast({ title: t('common.error'), description: getApiErrorMessage(e, t('animalActions.transfer.complete.failed')), variant: 'destructive' }),
    })

    const handleComplete = async () => {
        const ok = await confirm({
            title: t('animalActions.transfer.complete.button'),
            description: t('animalActions.transfer.complete.confirmDescription'),
            confirmLabel: t('animalActions.transfer.complete.button'),
        })
        if (ok) mutation.mutate()
    }

    return (
        <Card className="border-status-info-border">
            <CardContent className="pt-4 space-y-3">
                <Button
                    onClick={handleComplete}
                    disabled={mutation.isPending}
                    className="bg-primary hover:bg-primary/90"
                >
                    {mutation.isPending
                        ? <Loader2 className="h-4 w-4 mr-2 animate-spin" />
                        : <CheckCircle2 className="h-4 w-4 mr-2" />}
                    {t('animalActions.transfer.complete.button')}
                </Button>
                <ConfirmDialog state={dialogState} />
            </CardContent>
        </Card>
    )
}
