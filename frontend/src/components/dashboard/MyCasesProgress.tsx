import { useQuery } from '@tanstack/react-query'
import { Link } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { ClipboardList } from 'lucide-react'
import api from '@/lib/api'
import { cn } from '@/lib/utils'
import { taipeiDayKey } from '@/lib/waitingDays'

type CaseStage = 'surgery' | 'follow_up' | 'running' | 'preparing' | 'reporting'

/** 後端 `DashboardCase`（GET /my-projects/progress） */
interface MyCase {
    id: string
    iacuc_no: string | null
    title: string
    sponsor_name: string | null
    pigs_approved: number
    pigs_used: number
    stage: CaseStage
    end_date: string | null
    overdue_days: number
}

/** 剩這麼多天以內就標示提醒色 */
const DUE_SOON_DAYS = 60

function daysLeft(endDate: string): number {
    return Math.round((Date.parse(endDate) - Date.parse(taipeiDayKey(new Date()))) / 86_400_000)
}

/** 登入者擔任負責人（SD）的案子：階段、頭數與期限。沒有案子時不顯示。 */
export function MyCasesProgress() {
    const { t } = useTranslation()
    const { data: cases, isError } = useQuery({
        queryKey: ['my-case-progress'],
        queryFn: async () => (await api.get<MyCase[]>('/my-projects/progress')).data,
        staleTime: 60_000,
    })

    if (isError) {
        return <p className="mb-3 text-xs text-status-error-text">{t('dashboard.widgets.common.loadFailed')}</p>
    }
    if (!cases?.length) return null

    return (
        <section className="mb-4">
            <h3 className="mb-1 flex items-center gap-1 text-xs font-medium">
                <ClipboardList className="h-3 w-3" />
                {t('dashboard.widgets.projects.myCases')} ({cases.length})
            </h3>
            <ul className="space-y-1">
                {cases.map((c) => (
                    <li
                        key={c.id}
                        className={cn(
                            'rounded border p-2 text-xs',
                            c.overdue_days > 0 && 'border-status-error-border bg-status-error-bg',
                        )}
                    >
                        <Link to={`/protocols/${c.id}`} className="block hover:underline">
                            <span className="font-medium">{c.iacuc_no}</span>
                            {c.sponsor_name && <span className="ml-2 text-muted-foreground">{c.sponsor_name}</span>}
                            <span className="line-clamp-2">{c.title}</span>
                        </Link>
                        <div className="mt-1 flex flex-wrap gap-x-3 text-muted-foreground">
                            <span className="font-medium text-foreground">
                                {t(`dashboard.widgets.projects.stage.${c.stage}`)}
                            </span>
                            <span>
                                {c.pigs_approved > 0
                                    ? t('dashboard.widgets.projects.pigs', { used: c.pigs_used, approved: c.pigs_approved })
                                    : t('dashboard.widgets.projects.pigsUsed', { used: c.pigs_used })}
                            </span>
                            <CaseDeadline item={c} />
                            {c.overdue_days > 0 && (
                                <Link to={`/protocols/${c.id}?tab=attachments`} className="text-primary underline">
                                    {t('dashboard.widgets.projects.addEvidence')}
                                </Link>
                            )}
                        </div>
                    </li>
                ))}
            </ul>
        </section>
    )
}

function CaseDeadline({ item }: { item: MyCase }) {
    const { t } = useTranslation()
    if (!item.end_date) return <span>{t('dashboard.widgets.projects.noEndDate')}</span>
    if (item.overdue_days > 0) {
        return (
            <span className="font-medium text-status-error-text">
                {t('dashboard.widgets.projects.overdue', { days: item.overdue_days })}
            </span>
        )
    }
    const days = daysLeft(item.end_date)
    return (
        <span className={cn(days <= DUE_SOON_DAYS && 'font-medium text-status-warning-text')}>
            {t('dashboard.widgets.projects.daysLeft', { days })}
        </span>
    )
}
