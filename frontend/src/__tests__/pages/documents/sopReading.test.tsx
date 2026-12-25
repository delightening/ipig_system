/** 同仁閱讀與簽閱 SOP、品保改版時畫面送出的內容。 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactElement } from 'react'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const { documents } = vi.hoisted(() => ({
  documents: { listReleasedDocuments: vi.fn(), acknowledgeDocument: vi.fn(), createRevision: vi.fn() },
}))
vi.mock('@/lib/api/controlledDocuments', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  ...documents,
}))

import type { ControlledDocument, ReleasedDocument } from '@/lib/api/controlledDocuments'
import { DocumentReviseDialog } from '@/pages/admin/components/DocumentReviseDialog'
import { SopReadingPage } from '@/pages/documents/SopReadingPage'

const renderWithClient = (ui: ReactElement) =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      {ui}
    </QueryClientProvider>,
  )

const sop = (over: Partial<ReleasedDocument>): ReleasedDocument => ({
  id: 'a', doc_number: 'AD-03-03-00', title: '加班作業', doc_type: 'sop', category: null,
  version: 2, version_label: 'B', change_summary: '修訂 6.1', approved_at: '2026-12-01T00:00:00Z',
  has_file: true, my_acknowledged_at: null, ...over,
})

beforeEach(() => vi.clearAllMocks())

describe('SOP 閱讀與簽閱', () => {
  it('確認後才送出簽閱', async () => {
    documents.listReleasedDocuments.mockResolvedValue([sop({})])
    documents.acknowledgeDocument.mockResolvedValue({})
    renderWithClient(<SopReadingPage />)

    fireEvent.click(await screen.findByText('adminGlp.sopReading.acknowledge'))
    expect(documents.acknowledgeDocument).not.toHaveBeenCalled()
    fireEvent.click(await screen.findByText('adminGlp.sopReading.confirm.submit'))
    await waitFor(() => expect(documents.acknowledgeDocument.mock.calls[0]?.[0]).toBe('a'))
  })

  it('沒有檔案或已簽閱的文件沒有簽閱按鈕', async () => {
    documents.listReleasedDocuments.mockResolvedValue([
      sop({ id: 'a', has_file: false }),
      sop({ id: 'b', title: '稱重', my_acknowledged_at: '2026-12-02T00:00:00Z' }),
    ])
    renderWithClient(<SopReadingPage />)

    expect(await screen.findByText('adminGlp.sopReading.noFile')).toBeInTheDocument()
    expect(screen.getAllByText('adminGlp.sopReading.download')).toHaveLength(1)
    expect(screen.queryByText('adminGlp.sopReading.acknowledge')).toBeNull()
  })

  it('可只看尚未簽閱並以編號搜尋', async () => {
    documents.listReleasedDocuments.mockResolvedValue([
      sop({ id: 'a' }),
      sop({ id: 'b', doc_number: 'TU-05-00-00', title: '稱重', my_acknowledged_at: '2026-12-02T00:00:00Z' }),
    ])
    renderWithClient(<SopReadingPage />)

    await screen.findByText('稱重')
    fireEvent.click(screen.getByLabelText('adminGlp.sopReading.onlyPending'))
    expect(screen.queryByText('稱重')).toBeNull()
    fireEvent.change(screen.getByLabelText('adminGlp.sopReading.search'), { target: { value: 'tu-05' } })
    expect(screen.queryByText('加班作業')).toBeNull()
  })
})

describe('改版', () => {
  const doc = (version_label: string | null) =>
    ({ id: 'a', title: '滅菌', current_version: 1, version_label }) as ControlledDocument
  const submit = () => screen.getByText('adminGlp.documentControl.revise.submit')
  const fillSummary = () =>
    fireEvent.change(screen.getByLabelText('adminGlp.documentControl.revise.changeSummary'), { target: { value: '修訂 5.2' } })

  it('英文字母版次可留空，由系統取下一版', async () => {
    documents.createRevision.mockResolvedValue({})
    renderWithClient(<DocumentReviseDialog document={doc('A')} onClose={vi.fn()} />)
    expect(submit()).toBeDisabled()
    fillSummary()
    fireEvent.click(submit())
    await waitFor(() =>
      expect(documents.createRevision).toHaveBeenCalledWith('a', { change_summary: '修訂 5.2', version_label: undefined }))
  })

  it('由舊清單併入的數字版次必須填新版次', () => {
    renderWithClient(<DocumentReviseDialog document={doc('2.1')} onClose={vi.fn()} />)
    fillSummary()
    expect(submit()).toBeDisabled()
    fireEvent.change(screen.getByLabelText('adminGlp.documentControl.revise.versionLabel'), { target: { value: '2.2' } })
    expect(submit()).toBeEnabled()
  })
})
