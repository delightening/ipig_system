/**
 * 單據詳情頁的行為基準：誰在什麼狀態看得到哪些按鈕、每顆按鈕呼叫哪個端點。
 *
 * 拆分頁面之前先把結果記下來；拆分的 PR 不得修改這裡的預期值。
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import api from '@/lib/api'
import type { Document, User } from '@/lib/api'
import i18n from '@/lib/i18n'
import { useAuthStore } from '@/stores/auth'
import { DocumentDetailPage } from '../DocumentDetailPage'

const ERP = 'erp.document.'
const KEEPER = {
  id: 'keeper',
  roles: ['WAREHOUSE_MANAGER'],
  permissions: ['approve', 'cancel', 'create', 'submit'].map((p) => ERP + p),
}
const DIRECTOR = {
  id: 'director',
  roles: ['DIRECTOR'],
  permissions: ['final_approve', 'reverse_approve'].map((p) => ERP + p),
}
const VIEWER = { id: 'viewer', roles: ['EXPERIMENT_STAFF'], permissions: [] }

const baseDoc = {
  id: 'd1',
  doc_type: 'PO',
  doc_no: 'PO-001',
  status: 'draft',
  doc_date: '2026-12-01',
  created_at: '2026-12-01T02:00:00Z',
  created_by: 'maker',
  created_by_name: '建單人',
  partner_id: 'pt1',
  warehouse_id: 'w1',
  remark: '單據備註',
  lines: [
    {
      id: 'l1',
      line_no: 1,
      product_id: 'p1',
      product_name: '手套',
      product_sku: 'SKU-1',
      product_base_uom: '雙',
      product_alt_uoms: ['盒'],
      qty: '2',
      uom: '盒',
      unit_price: '150',
      batch_no: 'B1',
      expiry_date: '2030-01-31',
      remark: '明細備註',
      storage_location_id: 's1',
    },
  ],
}

type TestUser = { id: string; roles: string[]; permissions: string[] }

let post: ReturnType<typeof vi.spyOn>

function Location() {
  const { pathname, search } = useLocation()
  return <div data-testid="path">{pathname + search}</div>
}

async function open(doc: Record<string, unknown>, user: TestUser = KEEPER) {
  useAuthStore.setState({ user: user as unknown as User, isAuthenticated: true })
  vi.spyOn(api, 'get').mockResolvedValue({ data: { ...baseDoc, ...doc } as unknown as Document })
  const view = render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={['/documents/d1']}>
        <Location />
        <Routes>
          <Route path="/documents/:id" element={<DocumentDetailPage />} />
          <Route path="*" element={null} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
  await screen.findByRole('heading', { name: 'PO-001' })
  return view
}

/** 頁首由左到右的按鈕文字；停用的加上「（停用）」。不含返回鍵與明細排序鍵。 */
function actions(): string[] {
  const header = screen.getByRole('heading', { name: 'PO-001' }).closest('.justify-between') as HTMLElement
  return within(header)
    .getAllByRole('button')
    .filter((b) => b.textContent)
    .map((b) => b.textContent + ((b as HTMLButtonElement).disabled ? '（停用）' : ''))
}

const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const dialogPress = async (role: 'dialog' | 'alertdialog', name: string) =>
  fireEvent.click(within(await screen.findByRole(role)).getByRole('button', { name }))

const previousLanguage = i18n.language
beforeAll(async () => {
  await i18n.changeLanguage('zh-TW')
})
afterAll(async () => {
  await i18n.changeLanguage(previousLanguage)
})
beforeEach(() => {
  vi.restoreAllMocks()
  sessionStorage.clear()
  post = vi.spyOn(api, 'post').mockResolvedValue({ data: { id: 'new1' } })
})

const bigAdj = { doc_type: 'ADJ', status: 'submitted', requires_manager_approval: true }
const reversal = {
  ...bigAdj,
  doc_type: 'REV',
  manager_approval_status: 'wm_approved',
  reverses_doc_id: 'orig',
}

describe('頁首按鈕', () => {
  it.each<[string, Record<string, unknown>, TestUser, string[]]>([
    ['草稿，倉管', {}, KEEPER, ['複製單據', '送審']],
    ['草稿，沒有權限的人', {}, VIEWER, []],
    ['待核准，倉管', { status: 'submitted' }, KEEPER, ['複製單據', '核准', '作廢']],
    ['待核准入庫單，倉管就是建單人', { doc_type: 'GRN', status: 'submitted', created_by: 'keeper' }, KEEPER, ['複製單據', '作廢']],
    ['待核准採購單，倉管就是建單人', { status: 'submitted', created_by: 'keeper' }, KEEPER, ['複製單據', '核准', '作廢']],
    ['待核准，負責人', { status: 'submitted' }, DIRECTOR, []],
    ['大金額調整，等倉管', { ...bigAdj, manager_approval_status: 'pending' }, KEEPER, ['複製單據', '倉庫核准', '作廢']],
    ['大金額調整，倉管已核准，倉管看', { ...bigAdj, manager_approval_status: 'wm_approved' }, KEEPER, ['複製單據', '作廢']],
    ['大金額調整，倉管已核准，負責人看', { ...bigAdj, manager_approval_status: 'wm_approved' }, DIRECTOR, ['最終核准', '駁回']],
    ['大金額調整，負責人就是第一階段核准人', { ...bigAdj, manager_approval_status: 'wm_approved', approved_by: 'director' }, DIRECTOR, ['駁回']],
    ['沖銷單，負責人', reversal, DIRECTOR, ['核准沖銷']],
    ['沖銷單，負責人就是發起人', { ...reversal, created_by: 'director' }, DIRECTOR, []],
    ['已核准採購單，未入庫，可撤銷', { status: 'approved', receipt_status: 'pending', can_revoke: true }, KEEPER, ['複製單據', '採購入庫', '撤銷']],
    ['已核准採購單，已有入庫單', { status: 'approved', receipt_status: 'complete', has_effective_downstream: true }, KEEPER, ['複製單據', '發起沖銷']],
    ['已核准採購單，下游是草稿', { status: 'approved', receipt_status: 'partial', revoke_blocked_by: { doc_type: 'GRN', doc_no: 'GRN-9', status: 'draft' } }, KEEPER, ['複製單據', '採購入庫', '撤銷（停用）']],
    ['已核准採購單，下游是已核准的退貨', { status: 'approved', receipt_status: 'complete', revoke_blocked_reason: '請先沖銷 PR-9' }, KEEPER, ['複製單據', '撤銷（停用）']],
    ['已核准入庫單', { doc_type: 'GRN', status: 'approved' }, KEEPER, ['複製單據', '發起沖銷']],
    ['已沖銷的入庫單', { doc_type: 'GRN', status: 'approved', reversed_by_doc_id: 'r1', reversed_at: '2026-12-02T00:00:00Z' }, KEEPER, ['複製單據']],
    ['已作廢', { status: 'cancelled' }, KEEPER, ['複製單據']],
  ])('%s', async (_name, doc, user, expected) => {
    await open(doc, user)
    expect(actions()).toEqual(expected)
  })
})

describe('按鈕的動作', () => {
  it.each<[string, Record<string, unknown>, TestUser, string, string]>([
    ['送審', {}, KEEPER, '送審', '/documents/d1/submit'],
    ['核准', { status: 'submitted' }, KEEPER, '核准', '/documents/d1/approve'],
    ['作廢', { status: 'submitted' }, KEEPER, '作廢', '/documents/d1/cancel'],
  ])('%s不需要再確認', async (_name, doc, user, button, endpoint) => {
    await open(doc, user)
    press(button)
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(post).toHaveBeenCalledWith(endpoint)
  })

  it.each<[string, Record<string, unknown>, TestUser, string, string, string]>([
    ['最終核准', { ...bigAdj, manager_approval_status: 'wm_approved' }, DIRECTOR, '最終核准', '確認核准', '/documents/d1/admin-approve'],
    ['核准沖銷', reversal, DIRECTOR, '核准沖銷', '確認沖銷', '/documents/d1/reverse-approve'],
    ['發起沖銷', { doc_type: 'GRN', status: 'approved' }, KEEPER, '發起沖銷', '建立沖銷單', '/documents/d1/reverse'],
    ['核准沒填儲位的入庫單', { doc_type: 'GRN', status: 'submitted', lines: [{ ...baseDoc.lines[0], storage_location_id: null }] }, KEEPER, '核准', '仍要核准', '/documents/d1/approve'],
  ])('%s要先確認，取消就不送出', async (_name, doc, user, button, confirmLabel, endpoint) => {
    await open(doc, user)
    press(button)
    await dialogPress('alertdialog', '取消')
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(post).not.toHaveBeenCalled()

    press(button)
    await dialogPress('alertdialog', confirmLabel)
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(post).toHaveBeenCalledWith(endpoint)
  })

  it('駁回要填原因', async () => {
    await open({ ...bigAdj, manager_approval_status: 'wm_approved' }, DIRECTOR)
    press('駁回')
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByRole('button', { name: '確認駁回' })).toBeDisabled()
    fireEvent.change(within(dialog).getByRole('textbox'), { target: { value: '數量不對' } })
    await dialogPress('dialog', '確認駁回')
    await waitFor(() =>
      expect(post).toHaveBeenCalledWith('/documents/d1/admin-reject', { reason: '數量不對' }),
    )
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('撤銷要填原因', async () => {
    await open({ status: 'approved', can_revoke: true })
    press('撤銷')
    fireEvent.change(await screen.findByLabelText('撤銷原因'), { target: { value: '供應商停產了' } })
    await dialogPress('dialog', '確認撤銷')
    await waitFor(() =>
      expect(post).toHaveBeenCalledWith('/documents/d1/revoke', { reason: '供應商停產了' }),
    )
  })

  it('被下游單據擋住撤銷時，寫出是哪一張', async () => {
    await open({
      status: 'approved',
      revoke_blocked_by: { doc_type: 'GRN', doc_no: 'GRN-9', status: 'draft' },
    })
    expect(screen.getByText('請先處理採購入庫 GRN-9（草稿）')).toBeInTheDocument()
  })

  it('被已核准的非入庫單擋住撤銷時，寫出後端給的原因', async () => {
    await open({ status: 'approved', revoke_blocked_reason: '此採購單已有已核准的單據 PR-9，請先沖銷該單據' })
    expect(screen.getByText('此採購單已有已核准的單據 PR-9，請先沖銷該單據')).toBeInTheDocument()
  })

  it('建立入庫單後開啟它的編輯頁', async () => {
    await open({ status: 'approved', receipt_status: 'pending' })
    press('採購入庫')
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/documents/new1/edit'))
    expect(post).toHaveBeenCalledWith('/documents/d1/create-grn')
  })

  it('發起沖銷後開啟沖銷單', async () => {
    await open({ doc_type: 'GRN', status: 'approved' })
    post.mockResolvedValue({ data: { id: 'rev1' } })
    press('發起沖銷')
    await dialogPress('alertdialog', '建立沖銷單')
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/documents/rev1'))
  })

  it('複製單據帶走明細內容與單位選項，但不帶儲位', async () => {
    await open({})
    press('複製單據')
    expect(screen.getByTestId('path')).toHaveTextContent('/documents/new?type=PO&copy=true')
    expect(JSON.parse(sessionStorage.getItem('document_copy_data') ?? '')).toEqual({
      doc_type: 'PO',
      warehouse_id: 'w1',
      warehouse_from_id: '',
      warehouse_to_id: '',
      partner_id: 'pt1',
      protocol_id: '',
      remark: '單據備註',
      lines: [
        {
          product_id: 'p1',
          product_name: '手套',
          product_sku: 'SKU-1',
          base_uom: '雙',
          alt_uoms: ['盒'],
          qty: '2',
          uom: '盒',
          unit_price: '150',
          batch_no: 'B1',
          expiry_date: '2030-01-31',
          remark: '明細備註',
        },
      ],
    })
  })
})

describe('頁面內容', () => {
  it('大金額調整被駁回時，顯示進度與原因', async () => {
    await open({
      ...bigAdj,
      status: 'draft',
      manager_approval_status: 'rejected',
      manager_reject_reason: '數量不對',
    })
    expect(screen.getByText('大金額調整單審批進度')).toBeInTheDocument()
    expect(screen.getByText('管理員已駁回')).toBeInTheDocument()
    expect(screen.getByText('數量不對')).toBeInTheDocument()
  })

  it('沖銷單不顯示大金額調整的進度，改顯示沖銷說明', async () => {
    await open({ ...reversal, reverses_doc_no: 'GRN-1' })
    expect(screen.queryByText('大金額調整單審批進度')).not.toBeInTheDocument()
    expect(screen.getByText('本單是沖銷單')).toBeInTheDocument()
  })

  it('明細在寬版表格與窄版卡片各顯示一次', async () => {
    await open({})
    const row = within(screen.getByRole('table')).getAllByRole('row')[1]
    expect(within(row).getAllByRole('cell').map((c) => c.textContent)).toEqual([
      '1', '手套SKU-1備註：明細備註', '2', '盒', '$150', '$300', 'B1', '2030/01/31',
    ])
    expect(screen.getAllByText('手套')).toHaveLength(2)
    expect(screen.getByText(/批號: B1/)).toBeInTheDocument()
  })
})
