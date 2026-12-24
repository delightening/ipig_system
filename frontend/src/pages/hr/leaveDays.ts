/**
 * 請假日數：週末與國定假日不算請假，產假依曆連續計算。
 * 後端 `services/hr/leave_workdays.rs` 用同一規則檢查上限。
 */

export const HOURS_PER_DAY = 8

/** 一次向後端查詢的天數；後端單次上限 800 天。 */
export const NON_WORKING_LOOKAHEAD_DAYS = 730

/** 病假連續超過此天數後，超過的部分併計假日。 */
const SICK_LEAVE_CALENDAR_THRESHOLD_DAYS = 30

/** 日曆日加減。以 UTC 運算，避免本地時區把日期推前或推後一天。 */
export function addDays(date: string, days: number): string {
    const d = new Date(`${date}T00:00:00Z`)
    d.setUTCDate(d.getUTCDate() + days)
    return d.toISOString().slice(0, 10)
}

export function calendarDays(start: string, end: string): number {
    return (Date.parse(end) - Date.parse(start)) / 86_400_000 + 1
}

const isWeekend = (date: string): boolean => [0, 6].includes(new Date(`${date}T00:00:00Z`).getUTCDay())

const countsAsLeave = (leaveType: string, date: string, nonWorking: ReadonlySet<string>): boolean =>
    leaveType === 'MATERNITY' || !(isWeekend(date) || nonWorking.has(date))

/** 期間內（含頭尾）須請假的日數。`nonWorking` 未載入時仍會扣週末。 */
export function countLeaveDays(
    leaveType: string,
    start: string,
    end: string,
    nonWorking: ReadonlySet<string>,
): number {
    let count = 0
    for (let date = start; date <= end; date = addDays(date, 1)) {
        if (countsAsLeave(leaveType, date, nonWorking)) count += 1
    }
    return count
}

/** 從開始日起，請滿 `days` 天的最後一天。 */
export function leaveEndDate(
    leaveType: string,
    start: string,
    days: number,
    nonWorking: ReadonlySet<string>,
): string {
    let end = start
    let remaining = days
    for (let i = 0; i < NON_WORKING_LOOKAHEAD_DAYS && remaining > 0; i += 1) {
        end = addDays(start, i)
        if (countsAsLeave(leaveType, end, nonWorking)) remaining -= 1
    }
    return end
}

export const isLongSickLeave = (leaveType: string, start: string, end: string): boolean =>
    leaveType === 'SICK' && calendarDays(start, end) > SICK_LEAVE_CALENDAR_THRESHOLD_DAYS
