import type { AttendanceWithUser } from '@/types/hr'

/** 與後端 `MAX_ATTENDANCE_SPAN_HOURS` 同值：超過就不能直接打下班卡，要走補卡。 */
const MAX_SHIFT_HOURS = 24

/**
 * 目前要打卡的那一筆。今天已上班就是今天；否則若昨天上班後還沒下班（跨夜班），
 * 下班卡會打在昨天那筆上。
 */
export function pickClockRecords(
    records: AttendanceWithUser[],
    today: string,
    now: Date,
): { today: AttendanceWithUser | null; openShift: AttendanceWithUser | null } {
    const todayRecord = records.find((r) => r.work_date === today) ?? null
    if (todayRecord?.clock_in_time) return { today: todayRecord, openShift: null }

    const openShift = records.find(
        (r) =>
            r.work_date < today &&
            r.clock_in_time !== null &&
            r.clock_out_time === null &&
            now.getTime() - Date.parse(r.clock_in_time) < MAX_SHIFT_HOURS * 3_600_000,
    )
    return { today: todayRecord, openShift: openShift ?? null }
}
