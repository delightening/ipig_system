import { lazy, Suspense, useState } from 'react'
import { useParams, useSearchParams } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ArrowLeft, Loader2 } from 'lucide-react'
import { AIReviewPanel } from '@/components/protocol/AIReviewPanel'
import { ValidationPanel } from '@/components/protocol/ValidationPanel'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { PageHeader } from '@/components/ui/page-header'
import { Skeleton } from '@/components/ui/skeleton'
import { UnsavedChangesDialog } from '@/components/UnsavedChangesDialog'
import { useGoBack } from '@/hooks/useGoBack'
import { useUnsavedChangesGuard } from '@/hooks/useUnsavedChangesGuard'
import api, { ProtocolResponse } from '@/lib/api'
import { normalizeFormVersion, type ProtocolFormVersion } from '@/lib/constants/protocolVersionManifests'
import { useAuthIsAdmin, useAuthUser, useAuthIsGuest } from '@/stores/auth'
import { ApplyAmendmentPanel } from './components/ApplyAmendmentPanel'
import { FormVersionSelect } from './components/FormVersionSelect'
import { ApplyAmendmentButton, ProtocolEditActions } from './components/ProtocolEditActions'
import { GuestDemoNotice, ProtocolSectionNav } from './components/ProtocolSectionNav'
import { useApplyAmendment } from './hooks/useApplyAmendment'
import { useProtocolForm } from './hooks/useProtocolForm'
import { useProtocolSave } from './hooks/useProtocolSave'
import { useStudyDirector } from './hooks/useStudyDirector'
import { AddPersonnelDialog } from './protocol-edit/AddPersonnelDialog'
import { sectionKeys } from './protocol-edit/constants'
import { ProtocolUploadContext } from './protocol-edit/protocolUploadContext'

const SectionBasic = lazy(() => import('./protocol-edit/SectionBasic').then(m => ({ default: m.SectionBasic })))
const SectionPurpose = lazy(() => import('./protocol-edit/SectionPurpose').then(m => ({ default: m.SectionPurpose })))
const SectionItems = lazy(() => import('./protocol-edit/SectionItems').then(m => ({ default: m.SectionItems })))
const SectionDesign = lazy(() => import('./protocol-edit/SectionDesign').then(m => ({ default: m.SectionDesign })))
const SectionGuidelines = lazy(() => import('./protocol-edit/SectionGuidelines').then(m => ({ default: m.SectionGuidelines })))
const SectionSurgery = lazy(() => import('./protocol-edit/SectionSurgery').then(m => ({ default: m.SectionSurgery })))
const SectionAnimals = lazy(() => import('./protocol-edit/SectionAnimals').then(m => ({ default: m.SectionAnimals })))
const SectionPersonnel = lazy(() => import('./protocol-edit/SectionPersonnel').then(m => ({ default: m.SectionPersonnel })))
const SectionAttachments = lazy(() => import('./protocol-edit/SectionAttachments').then(m => ({ default: m.SectionAttachments })))
const SectionSignature = lazy(() => import('./protocol-edit/SectionSignature').then(m => ({ default: m.SectionSignature })))

const SectionFallback = () => <Skeleton variant="form" fields={4} />

interface StaffMember {
  id: string
  display_name: string
  email: string
  phone?: string
  organization?: string
  entry_date?: string
  position?: string
  aup_roles?: string[]
  years_experience?: number
  trainings?: { code: string; certificate_no?: string; received_date?: string }[]
}

export function ProtocolEditPage() {
  const { t } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const goBack = useGoBack(id ? `/protocols/${id}` : '/protocols')
  const user = useAuthUser()
  const isGuestUser = useAuthIsGuest()
  const isNew = !id

  const [searchParams, setSearchParams] = useSearchParams()
  const validKeys = sectionKeys.map(s => s.key)
  const sectionParam = searchParams.get('section')
  const activeSection = sectionParam && validKeys.includes(sectionParam) ? sectionParam : 'basic'
  const setActiveSection = (key: string) => {
    const next = new URLSearchParams(searchParams)
    next.set('section', key)
    setSearchParams(next, { replace: false })
  }
  const [isAddPersonnelDialogOpen, setIsAddPersonnelDialogOpen] = useState(false)
  // 編輯中的人員列 index；null 表示新增模式
  const [editingPersonnelIndex, setEditingPersonnelIndex] = useState<number | null>(null)
  // 版本名冊：重選版本（僅補登匯入計畫可改）；null=沿用 protocol.source_form_version
  const [versionOverride, setVersionOverride] = useState<ProtocolFormVersion | null>(null)

  const isAdmin = useAuthIsAdmin()
  const isIACUCStaff = isAdmin || (user?.roles?.includes('IACUC_STAFF') ?? false)

  const { data: protocolResponse, isLoading } = useQuery({
    queryKey: ['protocol', id],
    queryFn: async () => {
      const response = await api.get<ProtocolResponse>(`/protocols/${id}`)
      return response.data
    },
    enabled: !isNew,
  })

  const protocol = protocolResponse?.protocol
  // 版本名冊：本計畫的表單版本（重選覆寫 > protocol 值 > 最新版）
  const effectiveVersion = versionOverride ?? normalizeFormVersion(protocol?.source_form_version)

  const { data: staffMembers = [] } = useQuery({
    queryKey: ['staff'],
    queryFn: async () => {
      // include_external=true：計畫書人員不是人事作業，外聘獸醫 / 外部委員本來就會
      // 掛在計畫書上。端點預設只回本場受僱人員，這裡要明確放寬。
      const response = await api.get<StaffMember[]>('/hr/staff?include_external=true')
      return response.data
    },
  })

  const studyDirector = useStudyDirector({ isNew, protocol, sdName: protocolResponse?.sd_name })

  const { formData, editFormData, updateWorkingContent, isDirty, setIsDirty } = useProtocolForm({
    isNew,
    isGuestUser,
    protocol,
  })
  const { isBlocked, proceed, reset, markSaved } = useUnsavedChangesGuard(isDirty)
  const clearDirty = () => {
    markSaved()
    setIsDirty(false)
  }

  const apply = useApplyAmendment(searchParams.get('applyAmendment'), id, clearDirty)

  const save = useProtocolSave({
    id,
    protocol,
    formData,
    isDirty,
    clearDirty,
    isGuestUser,
    isIACUCStaff,
    studyDirectorId: studyDirector.submitId,
    effectiveVersion,
    versionOverride,
    applyMutation: apply.mutation,
  })

  const sectionProps = {
    formData,
    updateWorkingContent,
    setFormData: editFormData,
    t,
    isIACUCStaff,
    isNew,
    formVersion: effectiveVersion,
    refinementUpgradeHint:
      !!protocol?.source_form_version &&
      normalizeFormVersion(protocol.source_form_version) !== 'F' &&
      effectiveVersion === 'F',
  }

  const sectionComponents: Record<string, React.ReactNode> = {
    // 匯入計畫：補登中（import_pending）仍可改研究資料，完成補登後才鎖定（之後走 amendment）。
    // 對齊後端 update：import_pending 期間允許編輯 working_content。
    basic: (
      <SectionBasic
        {...sectionProps}
        disabled={!!protocol?.imported_at && !protocol?.import_pending && !apply.isApplying}
        {...studyDirector.fieldProps}
        onSdChange={(v) => { studyDirector.setUserId(v); setIsDirty(true) }}
      />
    ),
    purpose: <SectionPurpose {...sectionProps} />,
    items: <SectionItems {...sectionProps} />,
    design: <SectionDesign {...sectionProps} />,
    guidelines: <SectionGuidelines {...sectionProps} />,
    surgery: <SectionSurgery {...sectionProps} />,
    animals: <SectionAnimals {...sectionProps} />,
    personnel: (
      <SectionPersonnel
        {...sectionProps}
        isExternal={!!protocol?.imported_at}
        onAddPersonnel={() => {
          setEditingPersonnelIndex(null)
          setIsAddPersonnelDialogOpen(true)
        }}
        onEditPersonnel={(index) => {
          setEditingPersonnelIndex(index)
          setIsAddPersonnelDialogOpen(true)
        }}
      />
    ),
    attachments: <SectionAttachments {...sectionProps} />,
    signature: <SectionSignature {...sectionProps} />,
  }

  if (!isNew && isLoading) {
    return (
      <div className="flex items-center justify-center py-12">
        <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
      </div>
    )
  }

  return (
    <div className="space-y-6">
      <div className="flex items-center gap-4">
        <Button variant="ghost" size="icon" onClick={goBack} aria-label={t('protocolPages.shared.back')}>
          <ArrowLeft className="h-5 w-5" />
        </Button>
        <PageHeader
          title={isNew ? t('aup.newProtocol') : apply.isApplying ? t('amendments.apply.action') : t('aup.editProtocol')}
          className="flex-1"
          actions={
            apply.isApplying
              ? <ApplyAmendmentButton save={save} apply={apply} isDirty={isDirty} />
              : <ProtocolEditActions id={id} save={save} isGuestUser={isGuestUser} />
          }
        />
      </div>

      {apply.amendment && (
        <ApplyAmendmentPanel
          amendment={apply.amendment}
          remark={apply.remark}
          onRemarkChange={apply.setRemark}
        />
      )}

      {/* R20-3: Validation Panel */}
      {save.validationResult && (
        <ValidationPanel
          result={save.validationResult}
          hasErrors={save.validationResult.errors.length > 0}
          onDismiss={save.dismissValidation}
          onIgnoreAndSubmit={save.validationResult.errors.length === 0 ? save.handleIgnoreAndSubmit : undefined}
        />
      )}

      {/* R20-6: AI Review Panel */}
      {!isNew && id && !apply.isApplying && (
        <AIReviewPanel protocolId={id} />
      )}

      <div className="grid gap-6 lg:grid-cols-[320px_minmax(0,1fr)]">
        <div className="space-y-4">
          {/* R51 follow-up：guest 進 /protocols/new 的 demo 提醒 — sticky 跟著 nav 一起捲動 */}
          {isGuestUser && isNew && <GuestDemoNotice />}
          <ProtocolSectionNav
            activeSection={activeSection}
            onSelect={setActiveSection}
            formData={formData}
            formVersion={effectiveVersion}
          />
        </div>

        <div className="space-y-6">
          {/* R49 follow-up：guest 看完整表單但全部 input disabled（fieldset 原生禁用後代 form controls）*/}
          <fieldset disabled={isGuestUser} className="border-0 m-0 p-0 min-w-0 disabled:opacity-70">
            {protocol?.imported_at && (
              <FormVersionSelect
                value={effectiveVersion}
                onChange={(v) => { setVersionOverride(v); setIsDirty(true) }}
                importPending={!!protocol.import_pending}
              />
            )}
            <ProtocolUploadContext.Provider value={id}>
              <Suspense fallback={<SectionFallback />}>
                {sectionComponents[activeSection]}
              </Suspense>
            </ProtocolUploadContext.Provider>
          </fieldset>
        </div>
      </div>

      <AddPersonnelDialog
        open={isAddPersonnelDialogOpen}
        onOpenChange={(open) => {
          setIsAddPersonnelDialogOpen(open)
          if (!open) setEditingPersonnelIndex(null)
        }}
        staffMembers={staffMembers}
        isIACUCStaff={isIACUCStaff}
        editingIndex={editingPersonnelIndex}
        editingPerson={
          editingPersonnelIndex != null
            ? formData.working_content.personnel?.[editingPersonnelIndex]
            : null
        }
        onAdd={(personnel) => {
          editFormData((prev) => ({
            ...prev,
            working_content: {
              ...prev.working_content,
              personnel: [...(prev.working_content.personnel || []), personnel],
            },
          }))
        }}
        onSave={(index, personnel) => {
          editFormData((prev) => {
            const list = [...(prev.working_content.personnel || [])]
            // 保留既有 id 等欄位，僅以表單內容覆蓋可編輯欄位
            list[index] = { ...list[index], ...personnel }
            return {
              ...prev,
              working_content: { ...prev.working_content, personnel: list },
            }
          })
        }}
      />
      <ConfirmDialog state={save.dialogState} />
      <UnsavedChangesDialog isBlocked={isBlocked} onProceed={proceed} onReset={reset} />
    </div>
  )
}
