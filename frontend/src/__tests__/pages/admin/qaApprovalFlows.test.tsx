/**
 * 品保與設備畫面送給後端的內容。
 *
 * 這幾個流程過去在畫面上走不完：不符合事項沒有狀態可改且空字串被後端拒收、受控文件與
 * 變更申請核准時沒帶密碼也沒有送審、報廢核准沒有簽章。
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactElement } from 'react'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const { qaPlan, documents, glp, apiGet } = vi.hoisted(() => ({
  qaPlan: {
    listNonConformances: vi.fn(),
    getNonConformance: vi.fn(),
    createNonConformance: vi.fn(),
    updateNonConformance: vi.fn(),
    createCapa: vi.fn(),
    updateCapa: vi.fn(),
  },
  documents: {
    listControlledDocuments: vi.fn(),
    updateControlledDocument: vi.fn(),
    approveControlledDocument: vi.fn(),
  },
  glp: {
    listChangeRequests: vi.fn(),
    createChangeRequest: vi.fn(),
    updateChangeRequest: vi.fn(),
    approveChangeRequest: vi.fn(),
  },
  apiGet: vi.fn(),
}))

vi.mock('@/lib/api/qaPlan', () => qaPlan)
vi.mock('@/lib/api/controlledDocuments', async (importOriginal) => ({ ...(await importOriginal<object>()), ...documents }))
vi.mock('@/lib/api/glpCompliance', () => glp)
vi.mock('@/lib/api', () => ({ default: { get: apiGet } }))
vi.mock('@/stores/auth', () => ({ useAuthHasPermission: () => () => true }))
vi.mock('@/components/ui/handwritten-signature-pad', () => ({
  HandwrittenSignaturePad: ({ onSignatureChange }: { onSignatureChange: (s: unknown) => void }) => (
    <button type="button" onClick={() => onSignatureChange({ svg: '<svg/>', strokeData: [] })}>draw</button>
  ),
}))

import { ChangeControlPage } from '@/pages/admin/ChangeControlPage'
import { DocumentControlPage } from '@/pages/admin/DocumentControlPage'
import { QANonConformancePage } from '@/pages/admin/QANonConformancePage'
import { DisposalSignDialog } from '@/pages/admin/components/DisposalSignDialog'
import type { DisposalWithDetails } from '@/pages/admin/types'

function renderPage(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>)
}

const NC = {
  id: 'nc-1', nc_number: 'NC-001', title: '溫度紀錄缺漏', description: '缺兩天',
  severity: 'minor', source: 'observation', assignee_id: null, assignee_name: null,
  due_date: null, status: 'pending_verification', root_cause: null, closure_notes: null, closed_at: null,
}

beforeEach(() => {
  vi.clearAllMocks()
  apiGet.mockResolvedValue({ data: [] })
})

describe('不符合事項', () => {
  it('編輯時可填根本原因與結案說明，未填的指派人與日期不送出空字串', async () => {
    qaPlan.listNonConformances.mockResolvedValue([NC])
    qaPlan.updateNonConformance.mockResolvedValue(NC)
    renderPage(<QANonConformancePage />)

    fireEvent.click(await screen.findByText('common.edit'))
    fireEvent.change(screen.getByLabelText('adminGlp.qaNonConformance.rootCause'), { target: { value: '交班未確認' } })
    fireEvent.change(screen.getByLabelText('adminGlp.qaNonConformance.closureNotes'), { target: { value: '已改交班表' } })
    fireEvent.click(screen.getByText('common.save'))

    await waitFor(() => expect(qaPlan.updateNonConformance).toHaveBeenCalled())
    expect(qaPlan.updateNonConformance).toHaveBeenCalledWith('nc-1', {
      title: '溫度紀錄缺漏',
      description: '缺兩天',
      assignee_id: undefined,
      due_date: undefined,
      status: 'pending_verification',
      root_cause: '交班未確認',
      closure_notes: '已改交班表',
    })
  })
})

describe.each([
  {
    name: '受控文件',
    page: <DocumentControlPage />,
    list: documents.listControlledDocuments, update: documents.updateControlledDocument, approve: documents.approveControlledDocument,
    submittedStatus: 'under_review',
  },
  {
    name: '變更申請',
    page: <ChangeControlPage />,
    list: glp.listChangeRequests, update: glp.updateChangeRequest, approve: glp.approveChangeRequest,
    submittedStatus: 'submitted',
  },
])('$name', ({ page, list, update, approve, submittedStatus }) => {
  const row = { id: 'x-1', title: '滅菌作業', created_at: '2026-01-01T00:00:00Z' }

  it('草稿只能送審，不能直接核准', async () => {
    list.mockResolvedValue([{ ...row, status: 'draft' }])
    update.mockResolvedValue({})
    renderPage(page)

    fireEvent.click(await screen.findByText('adminGlp.shared.submitForReview'))
    await waitFor(() => expect(update).toHaveBeenCalledWith('x-1', { status: submittedStatus }))
    expect(screen.queryByText('adminGlp.shared.approve')).toBeNull()
  })

  it('送審後以密碼簽章核准', async () => {
    list.mockResolvedValue([{ ...row, status: submittedStatus }])
    approve.mockResolvedValue({})
    renderPage(page)

    fireEvent.click(await screen.findByText('adminGlp.shared.approve'))
    const confirm = screen.getByText('adminGlp.shared.signApproval.confirm')
    expect(confirm.closest('button')).toBeDisabled()
    fireEvent.change(screen.getByLabelText('adminGlp.shared.signApproval.password'), { target: { value: 'pw' } })
    fireEvent.click(confirm)
    await waitFor(() => expect(approve).toHaveBeenCalledWith('x-1', { password: 'pw' }))
  })
})

describe('報廢簽章', () => {
  const record = { id: 'd-1', equipment_name: '離心機', reason: '老舊' } as DisposalWithDetails

  it('核准必須有手寫簽名與密碼', () => {
    const onSign = vi.fn()
    render(<DisposalSignDialog record={record} mode="approve" isPending={false} onClose={vi.fn()} onSign={onSign} onReject={vi.fn()} />)

    const submit = screen.getByText('admin.disposalSignDialog.approveButton')
    fireEvent.change(screen.getByLabelText(/passwordLabel/), { target: { value: 'pw' } })
    expect(submit).toBeDisabled()
    fireEvent.click(screen.getByText('draw'))
    fireEvent.click(submit)
    expect(onSign).toHaveBeenCalledWith({ password: 'pw', handwriting_svg: '<svg/>', stroke_data: [] })
  })

  it('駁回必須填寫原因，不需簽章', () => {
    const onReject = vi.fn()
    render(<DisposalSignDialog record={record} mode="reject" isPending={false} onClose={vi.fn()} onSign={vi.fn()} onReject={onReject} />)

    const submit = screen.getByText('admin.disposalSignDialog.rejectButton')
    expect(submit).toBeDisabled()
    fireEvent.change(screen.getByLabelText(/rejectionReason/), { target: { value: ' 仍可使用 ' } })
    fireEvent.click(submit)
    expect(onReject).toHaveBeenCalledWith('仍可使用')
  })
})
