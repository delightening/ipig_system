import { useEffect, useCallback, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useForm } from 'react-hook-form'

import api from '@/lib/api'
import { queryKeys } from '@/lib/queryKeys'
import { useAuthIsGuest } from '@/stores/auth'

import {
  addDays,
  countLeaveDays,
  HOURS_PER_DAY,
  leaveEndDate,
  NON_WORKING_LOOKAHEAD_DAYS,
} from '../leaveDays'

interface LeaveRequestFormData {
  leaveType: string
  startDate: string
  endDate: string
  totalHours: string
  reason: string
  proxyUserId: string
  supportingImages: string[]
}

/** 以 0.5 小時為單位四捨五入 */
export const roundToHalfHour = (value: number): number =>
  Math.round(value * 2) / 2

interface NonWorkingDays {
  dates: string[]
  years_without_holidays: number[]
}

export function useLeaveRequestForm() {
  const form = useForm<LeaveRequestFormData>({
    defaultValues: {
      leaveType: '',
      startDate: '',
      endDate: '',
      totalHours: '8',
      reason: '',
      proxyUserId: '',
      supportingImages: [],
    },
  })

  const [uploadingImage, setUploadingImage] = useState(false)
  const [lastChangedField, setLastChangedField] = useState<
    'startDate' | 'endDate' | 'totalHours' | null
  >(null)

  const { watch, setValue, getValues, reset: resetRHF } = form

  const startDate = watch('startDate')
  const endDate = watch('endDate')
  const totalHours = watch('totalHours')
  const leaveType = watch('leaveType')
  const proxyUserId = watch('proxyUserId')
  const reason = watch('reason')
  const supportingImages = watch('supportingImages')

  const handleStartDateChange = useCallback((value: string) => {
    setValue('startDate', value)
    setLastChangedField('startDate')
  }, [setValue])

  const handleEndDateChange = useCallback((value: string) => {
    setValue('endDate', value)
    setLastChangedField('endDate')
  }, [setValue])

  const handleTotalHoursChange = useCallback((value: string) => {
    setValue('totalHours', value)
    setLastChangedField('totalHours')
  }, [setValue])

  const isGuest = useAuthIsGuest()
  const { data: nonWorkingDays } = useQuery({
    queryKey: queryKeys.hr.nonWorkingDays(startDate),
    queryFn: async () => {
      const res = await api.get<NonWorkingDays>('/hr/leaves/non-working-days', {
        params: { start_date: startDate, end_date: addDays(startDate, NON_WORKING_LOOKAHEAD_DAYS) },
      })
      return res.data
    },
    enabled: !!startDate && !isGuest,
    staleTime: 60 * 60 * 1000,
  })
  const nonWorking = useMemo(() => new Set(nonWorkingDays?.dates), [nonWorkingDays])

  // 自動計算日期/時數（雙向計算，以 0.5 小時為單位）；週末與國定假日不計入
  useEffect(() => {
    if (!lastChangedField || !startDate) return

    if (lastChangedField !== 'totalHours') {
      if (endDate && endDate >= startDate && endDate <= addDays(startDate, NON_WORKING_LOOKAHEAD_DAYS)) {
        setValue('totalHours', String(countLeaveDays(leaveType, startDate, endDate, nonWorking) * HOURS_PER_DAY))
      }
      return
    }

    const hours = parseFloat(totalHours)
    if (hours >= 0.5) {
      const newEndDate = leaveEndDate(leaveType, startDate, Math.ceil(hours / HOURS_PER_DAY), nonWorking)
      if (newEndDate !== endDate) {
        setValue('endDate', newEndDate)
      }
    }
  }, [leaveType, startDate, endDate, totalHours, nonWorking, lastChangedField, setValue])

  const resetForm = useCallback(() => {
    resetRHF()
    setLastChangedField(null)
  }, [resetRHF])

  const addSupportingImages = useCallback((urls: string[]) => {
    const current = getValues('supportingImages') || []
    setValue('supportingImages', [...current, ...urls])
  }, [getValues, setValue])

  const removeSupportingImage = useCallback((index: number) => {
    const current = getValues('supportingImages') || []
    setValue('supportingImages', current.filter((_, i) => i !== index))
  }, [getValues, setValue])

  const isAnnualLeave = leaveType === 'ANNUAL'

  const buildSubmitPayload = useCallback(() => {
    const values = getValues()
    const hours = roundToHalfHour(parseFloat(values.totalHours) || 0)
    return {
      leave_type: values.leaveType,
      start_date: values.startDate,
      end_date: values.endDate,
      total_hours: hours,
      total_days: hours / HOURS_PER_DAY,
      reason: values.reason.trim() || undefined,
      supporting_documents:
        values.supportingImages.length > 0 ? values.supportingImages : undefined,
      proxy_user_id:
        values.proxyUserId && values.proxyUserId !== '__none__' ? values.proxyUserId : undefined,
    }
  }, [getValues])

  return {
    form: { leaveType, startDate, endDate, totalHours, proxyUserId, reason, supportingImages },
    rhf: form,
    updateField: <K extends keyof LeaveRequestFormData>(key: K, value: LeaveRequestFormData[K]) => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      setValue(key, value as any) // react-hook-form PathValue 型別限制
    },
    uploadingImage,
    setUploadingImage,
    handleStartDateChange,
    handleEndDateChange,
    handleTotalHoursChange,
    resetForm,
    addSupportingImages,
    removeSupportingImage,
    isAnnualLeave,
    nonWorking,
    yearsWithoutHolidays: nonWorkingDays?.years_without_holidays ?? [],
    buildSubmitPayload,
  }
}
