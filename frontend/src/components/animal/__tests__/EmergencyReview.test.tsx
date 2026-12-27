import { describe, it, expect, vi, beforeEach } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

import { EmergencyReview } from '@/components/animal/EmergencyReview'
import type { AnimalObservation } from '@/lib/api'
import { PERMISSIONS } from '@/lib/permissions.generated'

vi.mock('react-i18next', () => ({
    useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'zh-TW' } }),
    initReactI18next: { type: '3rdParty', init: () => {} },
}))

const post = vi.hoisted(() => vi.fn((_url: string, _body: unknown) => Promise.resolve({ data: {} })))
vi.mock('@/lib/api', () => ({ default: { post } }))

const granted = new Set<string>()
vi.mock('@/components/auth', () => ({
    Can: ({ permission, children }: { permission: string; children: React.ReactNode }) =>
        granted.has(permission) ? children : null,
}))
vi.mock('@/components/ui/guest-hide', () => ({
    GuestHide: ({ children }: { children: React.ReactNode }) => children,
}))

const APPROVE = 'animalRecords.emergencyReview.approve'
const REJECT = 'animalRecords.emergencyReview.reject'

function renderReview(status: AnimalObservation['emergency_status']) {
    render(
        <QueryClientProvider client={new QueryClient()}>
            <EmergencyReview
                animalId="a-1"
                observation={{ id: 'o-1', emergency_status: status } as unknown as AnimalObservation}
            />
        </QueryClientProvider>,
    )
}

describe('EmergencyReview', () => {
    beforeEach(() => {
        post.mockClear()
        granted.clear()
        granted.add(PERMISSIONS.ANIMAL_VET_RECOMMEND)
    })

    it('獸醫可追認', async () => {
        renderReview('pending_review')
        fireEvent.click(screen.getByText(APPROVE))
        await waitFor(() =>
            expect(post).toHaveBeenCalledWith('/observations/o-1/emergency-review', { approved: true }))
    })

    it('退回時帶上原因', async () => {
        renderReview('pending_review')
        fireEvent.click(screen.getByText(REJECT))
        fireEvent.change(await screen.findByRole('textbox'), { target: { value: '劑量與處方不符' } })
        fireEvent.click(screen.getByText('ui.deleteReasonDialog.confirm'))
        await waitFor(() =>
            expect(post).toHaveBeenCalledWith('/observations/o-1/emergency-review', {
                approved: false,
                note: '劑量與處方不符',
            }))
    })

    it('沒有獸醫權限或已處理時不顯示按鈕', () => {
        renderReview('approved')
        granted.clear()
        renderReview('pending_review')
        expect(screen.queryByText(APPROVE)).toBeNull()
    })

    it('一般觀察紀錄不顯示任何內容', () => {
        renderReview(null)
        expect(screen.queryByText(/emergencyReview/)).toBeNull()
    })
})
