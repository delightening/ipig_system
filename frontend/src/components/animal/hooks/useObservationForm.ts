import { useState, useEffect, useRef, useCallback } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import api, { AnimalObservation, RecordType } from '@/lib/api'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import type { FileInfo } from '@/components/ui/file-upload'
import type { PainAssessmentEntry } from '../painAssessmentConstants'
import { useIdempotencyKey } from '@/hooks/useIdempotencyKey'

export interface TreatmentItem {
    drug: string
    dosage: string
    end_date?: string
    drug_option_id?: string
    dosage_unit?: string
    /** 藥品類別（dewormer/antibiotic/other）；GLP/AAALAC 結構化用藥分類 */
    category?: string
    /** 施打途徑（IM/IV/SC/PO） */
    route?: string
}

export interface ObservationFormData {
    event_date: string
    record_type: RecordType
    equipment_used: string[]
    anesthesia_start: string
    anesthesia_end: string
    content: string
    no_medication_needed: boolean
    treatments: TreatmentItem[]
    remark: string
    photos: FileInfo[]
    attachments: FileInfo[]
    painAssessments: PainAssessmentEntry[]
}

const defaultFormData: ObservationFormData = {
    event_date: new Date().toISOString().split('T')[0],
    record_type: 'observation',
    equipment_used: [],
    anesthesia_start: '',
    anesthesia_end: '',
    content: '',
    no_medication_needed: false,
    treatments: [],
    remark: '',
    photos: [],
    attachments: [],
    painAssessments: [],
}

function isoToDateTimeLocal(isoString: string | undefined): string {
    if (!isoString) return ''
    try {
        const date = new Date(isoString)
        if (isNaN(date.getTime())) return ''
        const year = date.getFullYear()
        const month = String(date.getMonth() + 1).padStart(2, '0')
        const day = String(date.getDate()).padStart(2, '0')
        const hours = String(date.getHours()).padStart(2, '0')
        const minutes = String(date.getMinutes()).padStart(2, '0')
        return `${year}-${month}-${day}T${hours}:${minutes}`
    } catch {
        return ''
    }
}

function dateTimeLocalToISO(datetimeLocal: string | null | undefined): string | null {
    if (!datetimeLocal || datetimeLocal.trim() === '') return null
    try {
        const date = new Date(datetimeLocal)
        if (isNaN(date.getTime())) return null
        return date.toISOString()
    } catch {
        return null
    }
}

interface UseObservationFormOptions {
    open: boolean
    animalId: string
    observation?: AnimalObservation
    onOpenChange: (open: boolean) => void
}

export function useObservationForm({ open, animalId, observation, onOpenChange }: UseObservationFormOptions) {
    const { t } = useTranslation()
    const queryClient = useQueryClient()
    const isEdit = !!observation
    const [formData, setFormData] = useState<ObservationFormData>(defaultFormData)
    const pendingFilesRef = useRef<Map<string, File>>(new Map())

    useEffect(() => {
        if (observation) {
            setFormData({
                event_date: observation.event_date.split('T')[0],
                record_type: observation.record_type,
                equipment_used: observation.equipment_used || [],
                anesthesia_start: isoToDateTimeLocal(observation.anesthesia_start),
                anesthesia_end: isoToDateTimeLocal(observation.anesthesia_end),
                content: observation.content,
                no_medication_needed: observation.no_medication_needed,
                treatments: observation.treatments || [],
                remark: observation.remark || '',
                photos: [],
                attachments: [],
                painAssessments: [],
            })
        } else {
            setFormData(defaultFormData)
        }
    }, [observation, open])

    const handleEquipmentChange = (value: string, checked: boolean) => {
        setFormData((prev) => ({
            ...prev,
            equipment_used: checked
                ? [...prev.equipment_used, value]
                : prev.equipment_used.filter((e) => e !== value),
        }))
    }

    const uploadFilesToObservation = async (observationId: string) => {
        const files = Array.from(pendingFilesRef.current.values())
        if (files.length === 0) return
        const fd = new FormData()
        for (const file of files) fd.append('file', file)
        await api.post(`/observations/${observationId}/attachments`, fd, {
            headers: { 'Content-Type': 'multipart/form-data' },
        })
    }

    const handlePhotoUpload = async (file: File): Promise<FileInfo> => {
        if (!isEdit) {
            const id = `local-${Date.now()}-${Math.random().toString(36).substr(2, 9)}`
            pendingFilesRef.current.set(id, file)
            return {
                id,
                file_name: file.name,
                file_path: '',
                file_size: file.size,
                file_type: file.type,
                preview_url: file.type.startsWith('image/') ? URL.createObjectURL(file) : undefined,
            }
        }
        const fd = new FormData()
        fd.append('file', file)
        const res = await api.post(`/observations/${observation!.id}/attachments`, fd, {
            headers: { 'Content-Type': 'multipart/form-data' },
        })
        const uploaded = res.data[0]
        return { id: uploaded.id, file_name: uploaded.file_name, file_path: uploaded.file_path, file_size: uploaded.file_size }
    }

    const { headersFor, reset: resetIdempotencyKey } = useIdempotencyKey()
    const mutation = useMutation({
        mutationFn: async (data: ObservationFormData) => {
            const payload = {
                event_date: data.event_date,
                record_type: data.record_type,
                equipment_used: data.equipment_used.length > 0 ? data.equipment_used : null,
                anesthesia_start: dateTimeLocalToISO(data.anesthesia_start),
                anesthesia_end: dateTimeLocalToISO(data.anesthesia_end),
                content: data.content,
                no_medication_needed: data.no_medication_needed,
                treatments: data.treatments.length > 0 ? data.treatments : null,
                remark: data.remark || null,
            }
            if (isEdit) return api.put(`/observations/${observation.id}`, payload)
            return api.post(`/animals/${animalId}/observations`, payload, {
                headers: headersFor({ animalId, ...payload }),
            })
        },
        onSuccess: async (response) => {
            const observationId = isEdit ? observation!.id : response.data?.id

            // 上傳檔案
            try {
                if (!isEdit && pendingFilesRef.current.size > 0 && observationId) {
                    await uploadFilesToObservation(observationId)
                }
            } catch {
                toast({ title: t('animalRecords.observations.warning'), description: t('animalRecords.observations.filesUploadPartialFailed'), variant: 'destructive' })
            }
            pendingFilesRef.current.clear()

            // 批次建立新的疼痛評估紀錄
            const newPainEntries = formData.painAssessments.filter((e) => !e.id)
            if (newPainEntries.length > 0 && observationId) {
                try {
                    await Promise.all(
                        newPainEntries.map((entry, index) => {
                            const assessment = {
                                record_type: 'observation',
                                record_id: observationId,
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
                            return api.post(`/animals/${animalId}/care-records`, assessment, {
                                headers: headersFor({ animalId, ...assessment }, `assessment:${index}`),
                            })
                        })
                    )
                } catch {
                    toast({ title: t('animalRecords.observations.warning'), description: t('animalRecords.observations.painAssessmentPartialFailed'), variant: 'destructive' })
                }
            }

            resetIdempotencyKey()
            queryClient.invalidateQueries({ queryKey: ['animal-observations', animalId] })
            queryClient.invalidateQueries({ queryKey: ['animal-care-records', animalId] })
            toast({ title: t('common.success'), description: isEdit ? t('animalRecords.observations.updated') : t('animalRecords.observations.created') })
            onOpenChange(false)
        },
        onError: (error: unknown) => {
            toast({ title: t('common.error'), description: getApiErrorMessage(error, t('animalRecords.shared.saveFailed')), variant: 'destructive' })
        },
    })

    const handleSubmit = (e: React.FormEvent) => {
        e.preventDefault()
        if (!formData.content.trim()) {
            toast({ title: t('common.error'), description: t('animalRecords.observations.contentRequiredError'), variant: 'destructive' })
            return
        }
        mutation.mutate(formData)
    }

    const jumpToNextEmptyField = useCallback(() => {
        const fields = [
            { id: 'event_date', value: formData.event_date },
            { id: 'anesthesia_start', value: formData.anesthesia_start },
            { id: 'anesthesia_end', value: formData.anesthesia_end },
            { id: 'content', value: formData.content },
            { id: 'remark', value: formData.remark },
        ]
        const nextEmpty = fields.find(f => !f.value || f.value.trim() === '')
        if (nextEmpty) {
            const element = document.getElementById(nextEmpty.id)
            if (element) {
                element.focus()
                toast({ title: t('animalRecords.shared.jumped'), description: t('animalRecords.shared.jumpedToNextEmpty'), duration: 2000 })
                return
            }
        }
        toast({ title: t('animalRecords.shared.done'), description: t('animalRecords.observations.allKeyFieldsFilled'), duration: 2000 })
    }, [formData, t])

    useEffect(() => {
        const handleKeyDown = (e: KeyboardEvent) => {
            if (e.altKey && e.key === 'n') {
                e.preventDefault()
                jumpToNextEmptyField()
            }
        }
        window.addEventListener('keydown', handleKeyDown)
        return () => window.removeEventListener('keydown', handleKeyDown)
    }, [jumpToNextEmptyField])

    return {
        formData, setFormData, isEdit, mutation,
        handleEquipmentChange, handlePhotoUpload, handleSubmit, jumpToNextEmptyField,
    }
}
