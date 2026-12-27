import { describe, it, expect, vi, beforeEach } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

import { PathologyTab } from '@/components/animal/PathologyTab'

vi.mock('react-i18next', () => ({
    useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'zh-TW' } }),
    initReactI18next: { type: '3rdParty', init: () => {} },
}))

const { get, post, downloadFile } = vi.hoisted(() => ({
    get: vi.fn(),
    post: vi.fn(),
    downloadFile: vi.fn(() => Promise.resolve()),
}))
vi.mock('@/lib/api', () => ({ default: { get, post } }))
vi.mock('@/lib/download', () => ({ downloadFile }))
vi.mock('@/components/auth', () => ({ Can: ({ children }: { children: React.ReactNode }) => children }))
vi.mock('@/components/ui/guest-hide', () => ({
    GuestHide: ({ children }: { children: React.ReactNode }) => children,
}))

const pdf = (name: string) => new File(['%PDF'], name, { type: 'application/pdf' })
const uploadedNames = () =>
    post.mock.calls.map(([, body]) => ((body as FormData).get('file') as File).name)

function renderTab() {
    render(
        <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
            <PathologyTab animalId="a-1" earTag="001" />
        </QueryClientProvider>,
    )
}

async function pick(...names: string[]) {
    fireEvent.click(screen.getByText('animalRecords.pathology.uploadFile'))
    const input = document.querySelector('input[type="file"]') as HTMLInputElement
    fireEvent.change(input, { target: { files: names.map(pdf) } })
    await screen.findByText(names[names.length - 1])
}

const submit = () => fireEvent.click(screen.getByRole('button', { name: 'animalRecords.pathology.upload' }))

describe('PathologyTab', () => {
    beforeEach(() => {
        vi.clearAllMocks()
        get.mockResolvedValue({ data: [] })
        post.mockResolvedValue({ data: [{}] })
    })

    it('把檔案本體送到病理附件端點', async () => {
        renderTab()
        await pick('a.pdf', 'b.pdf')
        submit()

        await waitFor(() => expect(uploadedNames()).toEqual(['a.pdf', 'b.pdf']))
        expect(post.mock.calls[0][0]).toBe('/animals/a-1/pathology/attachments')
    })

    it('中途失敗後重送，不會重複上傳已成功的檔案', async () => {
        post.mockResolvedValueOnce({ data: [{}] }).mockRejectedValueOnce(new Error('offline'))
        renderTab()
        await pick('a.pdf', 'b.pdf')
        submit()
        await waitFor(() => expect(screen.queryByText('a.pdf')).toBeNull())
        await waitFor(() =>
            expect(screen.getByRole('button', { name: 'animalRecords.pathology.upload' })).toBeEnabled())
        submit()

        await waitFor(() => expect(uploadedNames()).toEqual(['a.pdf', 'b.pdf', 'b.pdf']))
    })

    it('列出並下載已上傳的檔案', async () => {
        get.mockResolvedValue({
            data: [{ id: 'f-1', file_name: 'report.pdf', file_size: 10, created_at: '2026-12-28T00:00:00Z' }],
        })
        renderTab()
        fireEvent.click((await screen.findAllByTitle('animalRecords.pathology.download'))[0])

        expect(get).toHaveBeenCalledWith('/attachments', {
            params: { entity_type: 'pathology', entity_id: 'a-1' },
        })
        await waitFor(() => expect(downloadFile).toHaveBeenCalledWith('/attachments/f-1', 'report.pdf'))
    })
})
