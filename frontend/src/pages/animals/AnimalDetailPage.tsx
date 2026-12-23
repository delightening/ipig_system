import React, { useState, useCallback } from 'react'
import { useParams, Link, useNavigate, useSearchParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { ArrowLeft, Loader2, AlertCircle, Download, FileEdit } from 'lucide-react'
import { useConfirmDialog } from '@/hooks/useConfirmDialog'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { ExportDialog } from '@/components/animal/ExportDialog'
import { EmergencyMedicationDialog } from '@/components/animal/EmergencyMedicationDialog'
import { EuthanasiaOrderDialog } from '@/components/animal/EuthanasiaOrderDialog'
import { EuthanasiaOrdersSection } from '@/components/animal/euthanasia/EuthanasiaOrdersSection'
import { useAuthIsAdmin } from '@/stores/auth'
import { useUIPreferences } from '@/stores/uiPreferences'
import { GuestHide } from '@/components/ui/guest-hide'
import { Can } from '@/components/auth'
import { PERMISSIONS } from '@/lib/permissions.generated'

import { parseTabFromUrl } from './constants'
import type { TabType } from './constants'
import { useAnimalDetailQueries } from './hooks/useAnimalDetailQueries'
import { useAnimalDetailMutations } from './hooks/useAnimalDetailMutations'
import { AnimalHeaderCard } from './components/AnimalHeaderCard'
import { AnimalDetailActions } from './components/AnimalDetailActions'
import { TabBar, TabContent } from './components/AnimalDetailTabContent'
import { SuddenDeathDialog } from './components/SuddenDeathDialog'

export function AnimalDetailPage() {
  const { id } = useParams<{ id: string }>()
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()
  const { dialogState, confirm } = useConfirmDialog()
  const { t } = useTranslation()
  const animalId = id!

  const isAdmin = useAuthIsAdmin()
  const { developerMode, toggleDeveloperMode } = useUIPreferences()

  const tabParam = searchParams.get('tab')

  const [showExportDialog, setShowExportDialog] = useState(false)
  const [showEmergencyMedicationDialog, setShowEmergencyMedicationDialog] = useState(false)
  const [showEuthanasiaOrderDialog, setShowEuthanasiaOrderDialog] = useState(false)

  // Tab state derived from URL
  const activeTab = parseTabFromUrl(tabParam, undefined)
  const setActiveTab = useCallback(
    (tab: TabType) => {
      setSearchParams((prev) => {
        const next = new URLSearchParams(prev)
        if (tab === 'timeline') next.delete('tab')
        else next.set('tab', tab)
        return next
      })
    },
    [setSearchParams],
  )

  // Queries
  const queries = useAnimalDetailQueries({
    animalId,
    activeTab,
  })

  // Re-derive activeTab with actual animal status
  const resolvedActiveTab = parseTabFromUrl(tabParam, queries.animal?.status)

  // Mutations
  const mutations = useAnimalDetailMutations(animalId)

  if (queries.animalLoading) {
    return (
      <div className="flex items-center justify-center min-h-[400px]">
        <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
      </div>
    )
  }

  if (!queries.animal) {
    return (
      <div className="flex flex-col items-center justify-center min-h-[400px]">
        <AlertCircle className="h-12 w-12 text-muted-foreground mb-4" />
        <p className="text-muted-foreground">
          {t('animalDetail.notFound', '\u627E\u4E0D\u5230\u6B64\u52D5\u7269')}
        </p>
        <Button variant="outline" className="mt-4" onClick={() => navigate('/animals')}>
          {t('animalDetail.backToList', '\u8FD4\u56DE\u5217\u8868')}
        </Button>
      </div>
    )
  }

  const { animal } = queries

  const handleSuddenDeathConfirm = async () => {
    const ok = await confirm({
      title: t('animalPages.detail.registerSuddenDeath'),
      description: t('animalPages.detail.suddenDeathConfirmDescription', { earTag: animal.ear_tag }),
      variant: 'destructive',
      confirmLabel: t('animalPages.detail.suddenDeathConfirmLabel'),
    })
    if (ok) {
      mutations.createSuddenDeathMutation.mutate(mutations.suddenDeathForm)
    }
  }

  return (
    <div className="space-y-6">
      {/* Back Button & Export */}
      <div className="flex items-center justify-between">
        <Link
          to="/animals"
          className="inline-flex items-center text-muted-foreground hover:text-foreground"
        >
          <ArrowLeft className="h-4 w-4 mr-2" />
          {t('animalDetail.backToAnimalList', '\u56DE\u5230\u52D5\u7269\u5217\u8868')}
        </Link>
        <GuestHide>
          <div className="flex items-center gap-2">
            <Can permission={PERMISSIONS.ANIMAL_ANIMAL_EDIT}>
              <Button variant="outline" asChild>
                <Link to={`/animals/${animalId}/edit`}>
                  <FileEdit className="h-4 w-4 mr-2" />
                  {t('animalPages.detail.editAnimalInfo')}
                </Link>
              </Button>
            </Can>
            <Can permission={PERMISSIONS.ANIMAL_EXPORT_MEDICAL}>
              <Button variant="outline" onClick={() => setShowExportDialog(true)}>
                <Download className="h-4 w-4 mr-2" />
                {t('animalDetail.exportRecord', '\u532F\u51FA\u75C5\u6B77')}
              </Button>
            </Can>
          </div>
        </GuestHide>
      </div>

      {/* Emergency Actions */}
      <AnimalDetailActions
        status={animal.status}
        onEmergencyMedication={() => setShowEmergencyMedicationDialog(true)}
        onEuthanasiaOrder={() => setShowEuthanasiaOrderDialog(true)}
        onSuddenDeath={() => mutations.setShowSuddenDeathDialog(true)}
      />

      {/* 進行中的安樂死單：PI 回應、主席裁決、執行、撤回都在這裡 */}
      <EuthanasiaOrdersSection animalId={animalId} />

      {/* Animal Header Card */}
      <AnimalHeaderCard
        animalId={animalId}
        animal={animal}
        weights={queries.weights}
        approvedProtocols={queries.approvedProtocols}
        assignTrialMutation={mutations.assignTrialMutation}
      />

      {/* Tab Bar */}
      <TabBar
        activeTab={resolvedActiveTab}
        setActiveTab={setActiveTab}
        animalStatus={animal.status}
      />

      {/* Tab Content */}
      <TabContent
        activeTab={resolvedActiveTab}
        animal={animal}
        animalId={animalId}
        data={{
          afterParam: queries.afterParam,
          observations: queries.observations,
          surgeries: queries.surgeries,
          weights: queries.weights,
          vaccinations: queries.vaccinations,
          sacrifice: queries.sacrifice ?? undefined,
          suddenDeath: queries.suddenDeath ?? undefined,
          transfers: queries.transfers,
          iacucEvents: queries.iacucEvents,
        }}
        hasAdminRole={isAdmin}
        developerMode={developerMode}
        toggleDeveloperMode={toggleDeveloperMode}
        setActiveTab={setActiveTab}
      />

      {/* Dialogs */}
      <ExportDialog
        open={showExportDialog}
        onOpenChange={setShowExportDialog}
        type="single_animal"
        animalId={animalId}
        earTag={animal.ear_tag}
      />

      <EmergencyMedicationDialog
        open={showEmergencyMedicationDialog}
        onOpenChange={setShowEmergencyMedicationDialog}
        animalId={animalId}
        earTag={animal.ear_tag}
      />

      <EuthanasiaOrderDialog
        open={showEuthanasiaOrderDialog}
        onOpenChange={setShowEuthanasiaOrderDialog}
        animalId={animalId}
        earTag={animal.ear_tag}
        iacucNo={animal.iacuc_no}
      />

      <SuddenDeathDialog
        open={mutations.showSuddenDeathDialog}
        onOpenChange={mutations.setShowSuddenDeathDialog}
        earTag={animal.ear_tag}
        form={mutations.suddenDeathForm}
        onFormChange={mutations.setSuddenDeathForm}
        isPending={mutations.createSuddenDeathMutation.isPending}
        onConfirm={handleSuddenDeathConfirm}
      />

      <ConfirmDialog state={dialogState} />
    </div>
  )
}
