import { useState, useEffect, useCallback } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import api, { AnimalSurgery } from '@/lib/api'
import { FileInfo } from '@/components/ui/file-upload'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import type { PainAssessmentEntry, MedicationItem } from './painAssessmentConstants'
import { useIdempotencyKey } from '@/hooks/useIdempotencyKey'

export type { MedicationItem }

/**
 * 固定姿勢選項。value 是存進資料庫（positioning 欄，逗號串接）的既有繁中值，不可改動
 * （與歷史資料、後端匯出比對用）；顯示文字走 labelKey，渲染時才 t()。
 */
export const POSTURE_OPTIONS = [
  { value: '正趴', labelKey: 'animalRecords.surgeries.posture.prone' },
  { value: '左側躺', labelKey: 'animalRecords.surgeries.posture.leftLateral' },
  { value: '右側躺', labelKey: 'animalRecords.surgeries.posture.rightLateral' },
  { value: '仰躺', labelKey: 'animalRecords.surgeries.posture.supine' },
] as const

/** 誘導麻醉藥物項目 */
export interface AnesthesiaDrug {
  name: string
  dose: string
  enabled: boolean
}

/** 生理數值項目 */
export interface VitalSign {
  time: string
  breathing_method: string
  heart_rate: string
  respiration_rate: string
  temperature: string
  spo2: string
}

/** 表單狀態 */
export interface SurgeryFormData {
  is_first_experiment: boolean
  surgery_date: string
  surgery_site: string
  induction: {
    atropine: AnesthesiaDrug
    stroless: AnesthesiaDrug
    zoletil50: AnesthesiaDrug
    others: MedicationItem[]
  }
  pre_surgery: {
    medications: MedicationItem[]
    others: MedicationItem[]
  }
  positioning: string[]
  maintenance: {
    o2: AnesthesiaDrug
    n2o: AnesthesiaDrug
    isoflurane: AnesthesiaDrug
    others: MedicationItem[]
  }
  anesthesia_observation: string
  vital_signs: VitalSign[]
  reflex_recovery: string
  respiration_rate_auto: string
  post_ointment: boolean
  post_medications: MedicationItem[]
  remark: string
  no_medication_needed: boolean
  painAssessments: PainAssessmentEntry[]
  photos: FileInfo[]
  attachments: FileInfo[]
}

const defaultFormData: SurgeryFormData = {
  is_first_experiment: true,
  surgery_date: new Date().toISOString().split('T')[0],
  surgery_site: '',
  induction: {
    atropine: { name: 'Atropine', dose: '', enabled: false },
    stroless: { name: 'Stroless', dose: '', enabled: false },
    zoletil50: { name: 'Zoletil-50', dose: '', enabled: false },
    others: [],
  },
  pre_surgery: {
    medications: [],
    others: [],
  },
  positioning: [],
  maintenance: {
    o2: { name: 'O2', dose: '', enabled: false },
    n2o: { name: 'N2O', dose: '', enabled: false },
    isoflurane: { name: 'Isoflurane', dose: '', enabled: false },
    others: [],
  },
  anesthesia_observation: '',
  vital_signs: [],
  reflex_recovery: '',
  respiration_rate_auto: '',
  post_ointment: false,
  post_medications: [],
  remark: '',
  no_medication_needed: false,
  painAssessments: [],
  photos: [],
  attachments: [],
}

function toMedicationItems(val: unknown): MedicationItem[] {
  if (!Array.isArray(val)) return []
  return val
    .filter((x): x is MedicationItem => x != null && typeof x === 'object' && 'name' in x && 'dose' in x)
    .map((x) => ({
      name: String((x as { name?: unknown }).name ?? ''),
      dose: String((x as { dose?: unknown }).dose ?? ''),
      drug_option_id: (x as MedicationItem).drug_option_id,
      dosage_unit: (x as MedicationItem).dosage_unit,
    }))
}

export function useSurgeryForm({
  open,
  onOpenChange,
  animalId,
  surgery,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  animalId: string
  surgery?: AnimalSurgery
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const isEdit = !!surgery

  const [formData, setFormData] = useState<SurgeryFormData>(defaultFormData)

  useEffect(() => {
    if (surgery) {
      const induction = (surgery.induction_anesthesia as Record<string, unknown>) || {}
      const maintenance = (surgery.anesthesia_maintenance as Record<string, unknown>) || {}
      const preSurgery = (surgery.pre_surgery_medication as Record<string, unknown>) || {}
      const postSurgery = (surgery.post_surgery_medication as Record<string, unknown>) || {}

      setFormData({
        is_first_experiment: surgery.is_first_experiment,
        surgery_date: surgery.surgery_date.split('T')[0],
        surgery_site: surgery.surgery_site,
        induction: {
          atropine: { name: 'Atropine', dose: String(induction.atropine ?? ''), enabled: !!induction.atropine },
          stroless: { name: 'Stroless', dose: String(induction.stroless ?? ''), enabled: !!induction.stroless },
          zoletil50: { name: 'Zoletil-50', dose: String(induction.zoletil50 ?? ''), enabled: !!induction.zoletil50 },
          others: toMedicationItems(induction.others),
        },
        pre_surgery: {
          medications: toMedicationItems(preSurgery.medications),
          others: toMedicationItems(preSurgery.others),
        },
        positioning: surgery.positioning ? surgery.positioning.split(',').filter(Boolean) : [],
        maintenance: {
          o2: { name: 'O2', dose: String(maintenance.o2 ?? ''), enabled: !!maintenance.o2 },
          n2o: { name: 'N2O', dose: String(maintenance.n2o ?? ''), enabled: !!maintenance.n2o },
          isoflurane: {
            name: 'Isoflurane',
            dose: String(maintenance.isoflurane ?? ''),
            enabled: !!maintenance.isoflurane,
          },
          others: toMedicationItems(maintenance.others),
        },
        anesthesia_observation: surgery.anesthesia_observation || '',
        vital_signs: (surgery.vital_signs || []).map(
          (vs: {
            time?: string
            breathing_method?: string
            heart_rate?: number
            respiration_rate?: number
            temperature?: number
            spo2?: number
          }) => ({
            time: vs.time || '',
            breathing_method: (vs as { breathing_method?: string }).breathing_method || '',
            heart_rate: String(vs.heart_rate || ''),
            respiration_rate: String(vs.respiration_rate || ''),
            temperature: String(vs.temperature || ''),
            spo2: String(vs.spo2 || ''),
          })
        ),
        reflex_recovery: surgery.reflex_recovery || '',
        respiration_rate_auto: surgery.respiration_rate ? String(surgery.respiration_rate) : '',
        post_ointment: !!postSurgery.ointment,
        post_medications: toMedicationItems(postSurgery.others),
        remark: surgery.remark || '',
        no_medication_needed: surgery.no_medication_needed,
        painAssessments: [],
        photos: [],
        attachments: [],
      })
    } else {
      setFormData(defaultFormData)
    }
  }, [surgery, open])

  const { headersFor, reset: resetIdempotencyKey } = useIdempotencyKey()
  const mutation = useMutation({
    mutationFn: async (data: SurgeryFormData) => {
      const inductionAnesthesia: Record<string, unknown> = {}
      if (data.induction.atropine.enabled) inductionAnesthesia.atropine = data.induction.atropine.dose
      if (data.induction.stroless.enabled) inductionAnesthesia.stroless = data.induction.stroless.dose
      if (data.induction.zoletil50.enabled) inductionAnesthesia.zoletil50 = data.induction.zoletil50.dose
      if (data.induction.others.length > 0) inductionAnesthesia.others = data.induction.others

      const anesthesiaMaintenance: Record<string, unknown> = {}
      if (data.maintenance.o2.enabled) anesthesiaMaintenance.o2 = data.maintenance.o2.dose
      if (data.maintenance.n2o.enabled) anesthesiaMaintenance.n2o = data.maintenance.n2o.dose
      if (data.maintenance.isoflurane.enabled) anesthesiaMaintenance.isoflurane = data.maintenance.isoflurane.dose
      if (data.maintenance.others.length > 0) anesthesiaMaintenance.others = data.maintenance.others

      const preSurgeryMedication: Record<string, unknown> = {}
      if (data.pre_surgery.medications.length > 0) preSurgeryMedication.medications = data.pre_surgery.medications
      if (data.pre_surgery.others.length > 0) preSurgeryMedication.others = data.pre_surgery.others

      const postSurgeryMedication: Record<string, unknown> = {}
      if (data.post_ointment) postSurgeryMedication.ointment = true
      if (data.post_medications.length > 0) postSurgeryMedication.others = data.post_medications

      const payload = {
        is_first_experiment: data.is_first_experiment,
        surgery_date: data.surgery_date,
        surgery_site: data.surgery_site,
        induction_anesthesia:
          Object.keys(inductionAnesthesia).length > 0 ? inductionAnesthesia : null,
        pre_surgery_medication:
          Object.keys(preSurgeryMedication).length > 0 ? preSurgeryMedication : null,
        positioning: data.positioning.length > 0 ? data.positioning.join(',') : null,
        anesthesia_maintenance:
          Object.keys(anesthesiaMaintenance).length > 0 ? anesthesiaMaintenance : null,
        anesthesia_observation: data.anesthesia_observation || null,
        vital_signs:
          data.vital_signs.length > 0
            ? data.vital_signs.map((vs) => ({
                time: vs.time,
                breathing_method: vs.breathing_method,
                heart_rate: parseFloat(vs.heart_rate) || 0,
                respiration_rate: parseFloat(vs.respiration_rate) || 0,
                temperature: parseFloat(vs.temperature) || 0,
                spo2: parseFloat(vs.spo2) || 0,
              }))
            : null,
        reflex_recovery: data.reflex_recovery || null,
        respiration_rate: data.respiration_rate_auto ? parseFloat(data.respiration_rate_auto) : null,
        post_surgery_medication:
          Object.keys(postSurgeryMedication).length > 0 ? postSurgeryMedication : null,
        remark: data.remark || null,
        no_medication_needed: data.no_medication_needed,
      }

      let surgeryId: string
      if (isEdit && surgery) {
        const res = await api.put<AnimalSurgery>(`/surgeries/${surgery.id}`, payload)
        surgeryId = String(res.data.id)
      } else {
        const res = await api.post<AnimalSurgery>(`/animals/${animalId}/surgeries`, payload, {
          headers: headersFor({ animalId, ...payload }, 'surgery'),
        })
        surgeryId = String(res.data.id)
      }

      // 儲存新增的疼痛評估紀錄
      const newAssessments = data.painAssessments.filter((e) => !e.id)
      for (const [index, entry] of newAssessments.entries()) {
        const assessment = {
          record_type: 'surgery',
          record_id: surgeryId,
          record_mode: 'pain_assessment',
          post_op_days: entry.post_op_days ? parseInt(entry.post_op_days) : null,
          time_period: entry.time_period || null,
          incision: entry.incision !== '' ? parseInt(entry.incision) : null,
          attitude_behavior: entry.attitude_behavior !== '' ? parseInt(entry.attitude_behavior) : null,
          appetite: entry.appetite !== '' ? parseInt(entry.appetite) : null,
          feces: entry.feces !== '' ? parseInt(entry.feces) : null,
          urine: entry.urine !== '' ? parseInt(entry.urine) : null,
          pain_score: entry.pain_score !== '' ? parseInt(entry.pain_score) : null,
          post_medications: entry.post_medications.length > 0 ? entry.post_medications : null,
        }
        await api.post(`/animals/${animalId}/care-records`, assessment, {
          headers: headersFor({ animalId, ...assessment }, `assessment:${index}`),
        })
      }
    },
    onSuccess: () => {
      resetIdempotencyKey()
      queryClient.invalidateQueries({ queryKey: ['animal-surgeries', animalId] })
      queryClient.invalidateQueries({ queryKey: ['animal-care-records', animalId] })
      toast({
        title: t('common.success'),
        description: isEdit ? t('animalRecords.surgeries.updated') : t('animalRecords.surgeries.created'),
      })
      onOpenChange(false)
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalRecords.shared.saveFailed')),
        variant: 'destructive',
      })
    },
  })

  const jumpToNextEmptyField = useCallback(() => {
    const fields = [
      { id: 'surgery_date', value: formData.surgery_date },
      { id: 'surgery_site', value: formData.surgery_site },
      { id: 'anesthesia_observation', value: formData.anesthesia_observation },
      { id: 'reflex_recovery', value: formData.reflex_recovery },
      { id: 'respiration_auto', value: formData.respiration_rate_auto },
      { id: 'remark', value: formData.remark },
    ]

    const nextEmpty = fields.find(
      (f) => !f.value || (typeof f.value === 'string' && f.value.trim() === '')
    )
    if (nextEmpty) {
      const element = document.getElementById(nextEmpty.id)
      if (element) {
        element.focus()
        toast({ title: t('animalRecords.shared.jumped'), description: t('animalRecords.shared.jumpedToNextEmpty'), duration: 2000 })
        return
      }
    }
    toast({ title: t('animalRecords.shared.done'), description: t('animalRecords.surgeries.allKeyFieldsFilled'), duration: 2000 })
  }, [formData, t])

  return { formData, setFormData, mutation, jumpToNextEmptyField }
}
