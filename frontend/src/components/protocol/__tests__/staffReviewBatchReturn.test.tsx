import { describe, it, expect, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

import { StaffReviewAssistPanel } from '@/components/protocol/StaffReviewAssistPanel'

vi.mock('react-i18next', () => ({
    useTranslation: () => ({ t: (key: string) => key }),
    initReactI18next: { type: '3rdParty', init: () => {} },
}))

const flag = { flag_type: 'concern', section: '動物數量', message: '未說明', suggestion: '請補充' }
const batchReturn = vi.hoisted(() => vi.fn(() => Promise.resolve({ created_comments: 1, status: 'x' })))
vi.mock('@/lib/api/aiReview', () => ({
    aiReviewApi: {
        getLatestStaffReview: () =>
            Promise.resolve({ id: 'review-1', ai_result: { summary: '', flags: [flag] } }),
        batchReturn,
    },
}))

describe('StaffReviewAssistPanel', () => {
    it('退回補件時帶上標註紀錄 id 與每則標註的類型', async () => {
        render(
            <QueryClientProvider client={new QueryClient()}>
                <StaffReviewAssistPanel protocolId="p-1" />
            </QueryClientProvider>,
        )
        fireEvent.click(await screen.findByRole('checkbox'))
        fireEvent.click(screen.getByRole('button', { name: /batchReturn|returnSelected|returnButton/ }))
        fireEvent.click(await screen.findByText('protocolComponents.staffReviewAssist.confirmReturn'))

        await waitFor(() =>
            expect(batchReturn).toHaveBeenCalledWith('p-1', {
                ai_review_id: 'review-1',
                flags: [flag],
                additional_note: undefined,
            }))
    })
})
