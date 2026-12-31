import type { ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { type ProtocolListItem, type ProtocolResponse } from '@/lib/api'
import { getApiErrorMessage } from '@/lib/apiError'
import { queryKeys } from '@/lib/queryKeys'
import { splitMultiValue } from '@/lib/utils'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { SkeletonPulse } from '@/components/ui/skeleton'

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[6rem_1fr] gap-2 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children || '-'}</dd>
    </div>
  )
}

/** Email 可能一欄填多筆：一行一個，各自可點開寄信 */
function EmailLinks({ value }: { value?: string }) {
  const emails = splitMultiValue(value)
  if (!emails.length) return <>-</>
  return emails.map((email) => (
    <a key={email} href={`mailto:${email}`} className="block break-all text-primary hover:underline">
      {email}
    </a>
  ))
}

const phoneWithExt = (phone?: string, ext?: string) => (phone && ext ? `${phone} #${ext}` : phone)

interface ProtocolContactDialogProps {
  /** 要看哪一件計畫的聯絡資料；null = 關閉 */
  project: ProtocolListItem | null
  onClose: () => void
}

/**
 * 計畫聯絡人基本資料。
 *
 * 清單「聯絡人」欄顯示的是計畫主持人（pi_name），計畫書另有委託單位的聯絡人，
 * 兩者可能不同人，因此分兩段都列出來。資料取自計畫書本身，檢視權限沿用 GET /protocols/{id}。
 */
export function ProtocolContactDialog({ project, onClose }: ProtocolContactDialogProps) {
  const { t } = useTranslation()
  const { data, isLoading, error } = useQuery({
    queryKey: queryKeys.protocols.detail(project?.id ?? ''),
    queryFn: async () => (await api.get<ProtocolResponse>(`/protocols/${project?.id}`)).data,
    enabled: !!project,
  })

  const basic = data?.protocol.working_content?.basic
  const pi = basic?.pi
  const sponsor = basic?.sponsor

  return (
    <Dialog open={!!project} onOpenChange={(open) => !open && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('myProjects.contact.title')}</DialogTitle>
          <DialogDescription>
            {[project?.iacuc_no, project?.title].filter(Boolean).join(' · ')}
          </DialogDescription>
        </DialogHeader>
        {isLoading ? (
          <SkeletonPulse className="h-40 w-full" />
        ) : error ? (
          <p role="alert" className="text-sm text-destructive">{getApiErrorMessage(error, t('common.error'))}</p>
        ) : data && (
          <div className="space-y-4">
            <section className="space-y-2">
              <h3 className="font-semibold">{t('protocols.content.sections.piInfo')}</h3>
              <dl className="space-y-2">
                <Field label={t('protocols.content.sections.piName')}>{data.pi_name}</Field>
                <Field label={t('protocols.content.sections.piPhone')}>{phoneWithExt(pi?.phone, pi?.phone_ext)}</Field>
                <Field label={t('protocols.content.sections.piEmail')}><EmailLinks value={data.pi_email} /></Field>
                <Field label={t('protocols.content.sections.piAddress')}>{pi?.address}</Field>
              </dl>
            </section>
            <section className="space-y-2 border-t pt-4">
              <h3 className="font-semibold">{t('protocols.content.sections.sponsorInfo')}</h3>
              <dl className="space-y-2">
                <Field label={t('protocols.content.sections.sponsorName')}>{data.pi_organization}</Field>
                <Field label={t('protocols.content.sections.contactPerson')}>
                  {splitMultiValue(sponsor?.contact_person).join(t('protocolComponents.shared.listSeparator'))}
                </Field>
                <Field label={t('protocols.content.sections.contactPhone')}>
                  {phoneWithExt(sponsor?.contact_phone, sponsor?.contact_phone_ext)}
                </Field>
                <Field label={t('protocols.content.sections.contactEmail')}><EmailLinks value={sponsor?.contact_email} /></Field>
              </dl>
            </section>
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}
