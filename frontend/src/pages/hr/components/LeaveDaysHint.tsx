import { useTranslation } from 'react-i18next'

import type { useLeaveRequestForm } from '../hooks/useLeaveRequestForm'
import { calendarDays, countLeaveDays, isLongSickLeave } from '../leaveDays'

/** 說明請假時數扣掉了哪些日子 */
export function LeaveDaysHint({ leaveForm }: { leaveForm: ReturnType<typeof useLeaveRequestForm> }) {
    const { t } = useTranslation()
    const { leaveType, startDate, endDate } = leaveForm.form
    if (!startDate || !endDate || endDate < startDate) return null

    if (leaveType === 'MATERNITY') {
        return <p className="text-xs text-muted-foreground">{t('hrPages.leaves.create.maternityCalendarDays')}</p>
    }

    const days = countLeaveDays(leaveType, startDate, endDate, leaveForm.nonWorking)
    if (days === 0) {
        return <p className="text-sm text-destructive">{t('hrPages.leaves.create.noWorkingDays')}</p>
    }
    const holidaysMissing = leaveForm.yearsWithoutHolidays.some(
        (year) => year >= Number(startDate.slice(0, 4)) && year <= Number(endDate.slice(0, 4)),
    )
    return (
        <div className="space-y-1 text-xs text-muted-foreground">
            <p>
                {t('hrPages.leaves.create.workingDaysHint', {
                    days,
                    excluded: calendarDays(startDate, endDate) - days,
                })}
            </p>
            {holidaysMissing && (
                <p className="text-status-warning-text">{t('hrPages.leaves.create.holidaysMissing')}</p>
            )}
            {isLongSickLeave(leaveType, startDate, endDate) && <p>{t('hrPages.leaves.create.longSickHint')}</p>}
        </div>
    )
}
