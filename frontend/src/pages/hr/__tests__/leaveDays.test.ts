import { describe, expect, it } from 'vitest'

import type { AttendanceWithUser } from '@/types/hr'

import { pickClockRecords } from '../attendanceShift'
import { countLeaveDays, isLongSickLeave, leaveEndDate } from '../leaveDays'

// 2026-10-09（五）為國慶補假
const holidays = new Set(['2026-10-09', '2026-10-10'])

describe('請假日數不含週末與國定假日', () => {
    it('由起訖日算天數', () => {
        expect(countLeaveDays('ANNUAL', '2026-10-08', '2026-10-13', holidays)).toBe(3)
        expect(countLeaveDays('ANNUAL', '2026-10-08', '2026-10-13', new Set())).toBe(4)
        expect(countLeaveDays('ANNUAL', '2026-10-10', '2026-10-11', holidays)).toBe(0)
    })

    it('由天數推結束日，跳過假日', () => {
        expect(leaveEndDate('ANNUAL', '2026-10-08', 2, holidays)).toBe('2026-10-12')
        expect(leaveEndDate('ANNUAL', '2026-10-10', 1, holidays)).toBe('2026-10-12')
    })

    it('產假算曆日，長病假另外提醒', () => {
        expect(countLeaveDays('MATERNITY', '2026-10-08', '2026-10-13', holidays)).toBe(6)
        expect(leaveEndDate('MATERNITY', '2026-03-02', 56, holidays)).toBe('2026-04-26')
        expect(isLongSickLeave('SICK', '2026-06-01', '2026-06-30')).toBe(false)
        expect(isLongSickLeave('SICK', '2026-06-01', '2026-07-01')).toBe(true)
    })
})

describe('跨夜班的下班卡', () => {
    const record = (work_date: string, clock_in_time: string | null, clock_out_time: string | null = null) =>
        ({ id: work_date, work_date, clock_in_time, clock_out_time }) as AttendanceWithUser
    const now = new Date('2026-12-24T17:30:00Z') // 台灣 12/25 01:30
    const yesterday = record('2026-12-24', '2026-12-24T10:00:00Z')

    it('今天還沒上班時，下班卡打在昨天未結束的紀錄', () => {
        expect(pickClockRecords([yesterday], '2026-12-25', now).openShift).toBe(yesterday)
    })

    it('今天已上班、昨天已下班或超過 24 小時都不算跨夜班', () => {
        const today = record('2026-12-25', '2026-12-24T17:00:00Z')
        expect(pickClockRecords([today, yesterday], '2026-12-25', now)).toEqual({ today, openShift: null })
        const closed = record('2026-12-24', '2026-12-24T10:00:00Z', '2026-12-24T16:00:00Z')
        expect(pickClockRecords([closed], '2026-12-25', now).openShift).toBeNull()
        const stale = record('2026-12-24', '2026-12-23T17:00:00Z')
        expect(pickClockRecords([stale], '2026-12-25', now).openShift).toBeNull()
    })
})
