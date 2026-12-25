import { describe, expect, it } from 'vitest'
import type { TFunction } from 'i18next'

import { calculateOvertimeHours, formatDuration, formatOvertimeRange, OVERTIME_CATEGORIES } from '../constants'

const t = ((key: string, opts: Record<string, unknown>) =>
    `${key.split('.').pop()} ${Object.values(opts).join(',')}`) as unknown as TFunction

describe('加班照實際分鐘計算', () => {
    it('不捨入到半小時', () => {
        expect(calculateOvertimeHours('18:00', '18:25')).toBeCloseTo(25 / 60)
        expect(calculateOvertimeHours('18:00', '18:00')).toBe(0)
    })

    it('時數顯示到分鐘', () => {
        expect(formatDuration(t, 0.4167)).toBe('minutesValue 25')
        expect(formatDuration(t, 2.25)).toBe('hoursMinutesValue 2,15')
        expect(formatDuration(t, 3)).toBe('hoursValue 3')
    })

    it('起訖時間顯示登錄時的時分，不換算時區', () => {
        expect(
            formatOvertimeRange(t, { start_time: '2026-12-26T08:30:00Z', end_time: '2026-12-26T12:10:00Z' }),
        ).toBe('08:30 ~ 12:10')
    })

    it('跨夜時結束在隔天', () => {
        expect(calculateOvertimeHours('22:00', '01:30')).toBe(3.5)
        expect(
            formatOvertimeRange(t, { start_time: '2026-12-31T22:00:00Z', end_time: '2027-01-01T01:30:00Z' }),
        ).toBe('22:00 ~ nextDayTime 01:30')
    })

    it('平日只有加班，假日各有值班與加班', () => {
        expect(OVERTIME_CATEGORIES.map((c) => c.value)).toEqual([
            'A:overtime',
            'B:duty',
            'B:overtime',
            'C:duty',
            'C:overtime',
            'D:duty',
            'D:overtime',
        ])
    })
})
