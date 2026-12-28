/**
 * 單據新增／編輯頁的行為基準：各類單據顯示哪些欄位、明細怎麼編輯、存檔送出什麼內容。
 *
 * 拆分頁面與明細編輯器之前先把結果記下來；拆分的 PR 不得修改這裡的預期值。
 * 明細同時渲染寬版表格與窄版卡片（由 CSS 決定顯示哪一份），所以兩邊都要測。
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { createMemoryRouter, Link, Outlet, RouterProvider, useLocation } from 'react-router-dom'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { toast } from '@/components/ui/use-toast'
import api from '@/lib/api'
import i18n from '@/lib/i18n'
import { DocumentEditPage } from '../DocumentEditPage'

vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))

const TREE = [
  { id: 'w1', code: 'W1', name: '主倉', shelves: [{ id: 's1', code: 'A1', name: 'A1' }, { id: 's2', code: 'A2', name: 'A2' }] },
  { id: 'w2', code: 'W2', name: '副倉', shelves: [{ id: 's3', code: 'B1', name: 'B1' }] },
]
const PROTOCOLS = [{ id: 'pr1', protocol_no: 'P-1', iacuc_no: 'PIG-115001', title: '測試計畫' }]
const PRODUCT = { id: 'p2', sku: 'SKU-2', name: '紗布', base_uom: '片', alt_uoms: ['包'], track_batch: true, track_expiry: true }

const savedLine = {
  id: 'l1',
  line_no: 1,
  product_id: 'p1',
  product_name: '手套',
  product_sku: 'SKU-1',
  product_base_uom: '雙',
  product_alt_uoms: ['盒'],
  qty: '2.0000',
  uom: '盒',
  unit_price: '150.0000',
  batch_no: 'B1',
  expiry_date: '2030-01-31',
  storage_location_id: 's1',
  storage_location_from_id: null,
  storage_location_to_id: null,
  warehouse_id: null,
  remark: '',
}
const savedDoc = (doc: Record<string, unknown>) => ({
  id: 'd1',
  doc_no: 'X-1',
  status: 'draft',
  doc_date: '2026-12-01',
  warehouse_id: 'w1',
  partner_id: null,
  protocol_id: null,
  remark: '原備註',
  lines: [savedLine],
  ...doc,
})

let responses: Record<string, unknown>
let put: ReturnType<typeof vi.spyOn>
let post: ReturnType<typeof vi.spyOn>

const previousLanguage = i18n.language
beforeAll(async () => {
  await i18n.changeLanguage('zh-TW')
})
afterAll(async () => {
  await i18n.changeLanguage(previousLanguage)
})

beforeEach(() => {
  vi.restoreAllMocks()
  vi.mocked(toast).mockClear()
  sessionStorage.clear()
  responses = {
    '/warehouses/with-shelves': TREE,
    '/warehouses': [],
    '/partners': [
      { id: 'pt1', name: '供應商甲', partner_type: 'supplier' },
      { id: 'pt2', name: '客戶乙', partner_type: 'customer' },
    ],
    '/protocols': PROTOCOLS,
    '/sku/categories': { categories: [{ code: 'DRG', name: '藥品' }] },
    '/products': [PRODUCT],
    '/inventory/on-hand': [],
    '/inventory/ledger': [],
  }
  vi.spyOn(api, 'get').mockImplementation(async (url: string) => {
    const path = url.split('?')[0]
    return { data: responses[path] ?? [] }
  })
  put = vi.spyOn(api, 'put').mockResolvedValue({ data: {} })
  post = vi.spyOn(api, 'post').mockResolvedValue({ data: { id: 'new1' } })
})

function Layout() {
  const { pathname, search } = useLocation()
  return (
    <>
      <div data-testid="path">{pathname + search}</div>
      <Link to="/elsewhere">去別頁</Link>
      <Outlet />
    </>
  )
}

function open(path: string) {
  const router = createMemoryRouter(
    [
      {
        element: <Layout />,
        children: [
          { path: '/documents/new', element: <DocumentEditPage /> },
          { path: '/documents/:id/edit', element: <DocumentEditPage /> },
          { path: '*', element: null },
        ],
      },
    ],
    { initialEntries: [path] },
  )
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

async function openSaved(doc: Record<string, unknown>) {
  responses['/documents/d1'] = savedDoc(doc)
  const view = open('/documents/d1/edit')
  await screen.findByRole('heading', { name: '編輯單據' })
  await screen.findAllByText('手套')
  return view
}

const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const table = () => screen.getByRole('table')
const dataRow = (n = 1) => within(table()).getAllByRole('row')[n]
const card = (n = 1) => screen.getByText(`項次 #${n}`).closest('.rounded-lg') as HTMLElement
/** 單據資訊區的欄位名稱（由上到下） */
const headerLabels = () => {
  const section = screen.getByText('單據資訊').closest('.space-y-6 > .grid > div') as HTMLElement
  return Array.from(section.querySelectorAll('label')).map((l) => l.textContent)
}
const columns = () =>
  within(table())
    .getAllByRole('columnheader')
    .map((h) => h.textContent)
    .filter(Boolean)
const fieldBy = (label: string) =>
  within(screen.getByText(label, { selector: 'label' }).parentElement as HTMLElement).getByRole('combobox')

/** 倉庫／儲位樹狀選單 */
async function pickFromTree(trigger: HTMLElement, name: string) {
  await waitFor(() => expect(trigger).toBeEnabled())
  fireEvent.click(trigger)
  fireEvent.click(await screen.findByRole('button', { name: new RegExp(name) }))
}
/** 一般下拉選單 */
async function pickOption(trigger: HTMLElement, name: string | RegExp) {
  fireEvent.keyDown(trigger, { key: 'Enter' })
  fireEvent.keyDown(await screen.findByRole('option', { name }), { key: 'Enter' })
}
const lastPayload = (spy: ReturnType<typeof vi.spyOn>) => spy.mock.calls[0][1] as Record<string, unknown>

describe('各類單據顯示的欄位', () => {
  it('還沒選類型時，只有類型和日期', () => {
    open('/documents/new')
    expect(headerLabels()).toEqual(['單據類型', '單據日期'])
    expect(screen.queryByText('單據明細')).not.toBeInTheDocument()
  })

  it.each<[string, string[], string[]]>([
    ['PO', ['倉庫 *', '供應商 *', '費用歸屬計畫 (選填)'], ['單價', '金額']],
    ['GRN', ['倉庫 *', '批次套用儲位 (選填)', '供應商 *', '來源採購單 *'], ['單價', '金額', '儲位']],
    ['PR', ['倉庫 *', '批次套用儲位 (選填)', '供應商 *', '費用歸屬計畫 (選填)'], ['儲位']],
    ['SO', ['預設倉庫（選填）', '批次套用儲位 (選填)', '銷貨計畫 *'], ['儲位']],
    ['TR', ['來源倉庫 *', '目標倉庫 *', '批次套用來源儲位 (選填)', '批次套用目標儲位 (選填)'], ['來源儲位', '目標儲位']],
    ['STK', ['倉庫 *', '批次套用儲位 (選填)'], ['儲位']],
    ['ADJ', ['倉庫 *', '批次套用儲位 (選填)', '調整模式'], ['儲位']],
  ])('%s', async (type, labels, cols) => {
    await openSaved({ doc_type: type, warehouse_from_id: 'w1', warehouse_to_id: 'w2' })
    expect({ labels: headerLabels(), cols: columns() }).toEqual({
      labels: ['單據類型', '單據日期', ...labels, '備註'],
      cols: ['項次', '品項', '數量', '單位', ...cols, '效期', '批號'],
    })
  })
})

describe('編輯既有單據', () => {
  it('不改內容直接儲存，送出與原本相同的資料', async () => {
    await openSaved({ doc_type: 'PO', partner_id: 'pt1' })
    press('儲存草稿')
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/documents?type=PO'))
    expect(put).toHaveBeenCalledTimes(1)
    expect(put.mock.calls[0][0]).toBe('/documents/d1')
    expect(lastPayload(put)).toEqual({
      doc_type: 'PO',
      doc_date: '2026-12-01',
      warehouse_id: 'w1',
      warehouse_from_id: null,
      warehouse_to_id: null,
      partner_id: 'pt1',
      protocol_id: null,
      source_doc_id: null,
      remark: '原備註',
      stocktake_scope: null,
      lines: [
        {
          product_id: 'p1',
          qty: 2,
          uom: '盒',
          unit_price: 150,
          batch_no: 'B1',
          expiry_date: '2030-01-31',
          storage_location_id: 's1',
          storage_location_from_id: null,
          storage_location_to_id: null,
          remark: null,
        },
      ],
    })
  })

  it('儲存並送審：先存檔再送審，然後開啟單據', async () => {
    await openSaved({ doc_type: 'PO', partner_id: 'pt1' })
    press('儲存並送審')
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/documents/d1'))
    await waitFor(() => expect(screen.getByTestId('path')).not.toHaveTextContent('edit'))
    expect(put).toHaveBeenCalledTimes(1)
    expect(post).toHaveBeenCalledWith('/documents/d1/submit')
  })

  it.each([
    ['寬版表格', () => dataRow()],
    ['窄版卡片', () => card()],
  ])('在%s修改明細', async (_name, area) => {
    await openSaved({ doc_type: 'GRN', partner_id: 'pt1' })
    const [qty, price] = within(area()).getAllByRole('spinbutton')
    fireEvent.change(qty, { target: { value: '3' } })
    fireEvent.change(price, { target: { value: '20.5' } })
    await waitFor(() => expect(within(area()).getByText('$61.50')).toBeInTheDocument())
    const batch = within(area()).getByLabelText('批號')
    fireEvent.change(batch, { target: { value: 'B2' } })
    fireEvent.blur(batch)
    const expiry = within(area()).getByPlaceholderText('YYYY/MM/DD')
    fireEvent.change(expiry, { target: { value: '20310228' } })
    fireEvent.blur(expiry)
    await pickOption(within(area()).getByRole('combobox', { name: '單位' }), '雙')
    await pickFromTree(within(area()).getByText('主倉 - A1').closest('button') as HTMLElement, 'A2')

    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
    expect(lastPayload(put).lines).toEqual([
      expect.objectContaining({
        qty: 3,
        unit_price: 20.5,
        batch_no: 'B2',
        expiry_date: '2031-02-28',
        uom: '雙',
        storage_location_id: 's2',
      }),
    ])
  })

  it.each([
    ['寬版表格', () => dataRow()],
    ['窄版卡片', () => card()],
  ])('在%s刪除明細後就不能存', async (_name, area) => {
    await openSaved({ doc_type: 'PO', partner_id: 'pt1' })
    fireEvent.click(within(area()).getByRole('button', { name: '刪除' }))
    expect(screen.getByText('尚無明細，請點擊「新增明細」')).toBeInTheDocument()
    press('儲存草稿')
    await waitFor(() => expect(toast).toHaveBeenCalled())
    expect(put).not.toHaveBeenCalled()
  })

  it('批次套用儲位會套到每一行', async () => {
    await openSaved({ doc_type: 'ADJ', lines: [savedLine, { ...savedLine, id: 'l2', line_no: 2 }] })
    await pickFromTree(fieldBy('批次套用儲位 (選填)'), 'A2')
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
    expect((lastPayload(put).lines as { storage_location_id: string }[]).map((l) => l.storage_location_id)).toEqual(['s2', 's2'])
  })

  it('調撥單逐行選來源與目標儲位', async () => {
    await openSaved({ doc_type: 'TR', warehouse_id: null, warehouse_from_id: 'w1', warehouse_to_id: 'w2' })
    const [source, target] = within(dataRow()).getAllByRole('combobox').slice(-2)
    for (const [trigger, warehouse, shelf] of [[source, /主倉/, 'A1'], [target, /副倉/, 'B1']] as const) {
      await waitFor(() => expect(trigger).toBeEnabled())
      fireEvent.click(trigger)
      const group = (await screen.findByRole('button', { name: warehouse })).parentElement as HTMLElement
      fireEvent.click(within(group).getByRole('button', { name: '展開貨架' }))
      fireEvent.click(await screen.findByRole('button', { name: new RegExp(shelf) }))
    }
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
    expect(lastPayload(put)).toMatchObject({
      warehouse_id: null,
      warehouse_from_id: 'w1',
      warehouse_to_id: 'w2',
      lines: [{ storage_location_from_id: 's1', storage_location_to_id: 's3' }],
    })
  })
})

describe('銷貨單', () => {
  const so = { doc_type: 'SO', warehouse_id: null, protocol_id: 'pr1' }

  it('過期的批號要填領用原因', async () => {
    await openSaved({ ...so, lines: [{ ...savedLine, unit_price: null, expiry_date: '2020-01-31' }] })
    expect(within(dataRow()).getByLabelText('過期品領用原因（必填）')).toBeInTheDocument()
    fireEvent.change(within(card()).getByLabelText('過期品領用原因（必填）'), { target: { value: '教學用' } })
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
    expect(lastPayload(put)).toMatchObject({ protocol_id: 'pr1', lines: [{ remark: '教學用', unit_price: null }] })
  })

  it('明細分屬兩個倉庫時才標示倉庫', async () => {
    await openSaved({ ...so, lines: [savedLine, { ...savedLine, id: 'l2', line_no: 2, storage_location_id: 's3' }] })
    expect(await within(dataRow(1)).findByText('主倉')).toBeInTheDocument()
    expect(within(dataRow(2)).getByText('副倉')).toBeInTheDocument()
  })

  it('只有一個倉庫時不標示', async () => {
    await openSaved(so)
    expect(await within(dataRow()).findByText('主倉 - A1')).toBeInTheDocument()
    expect(within(dataRow()).queryByText('主倉')).not.toBeInTheDocument()
  })

  it('儲位從挑選視窗選擇', async () => {
    responses['/inventory/on-hand'] = [
      { product_id: 'p1', warehouse_id: 'w2', warehouse_name: '副倉', storage_location_id: 's3', qty_on_hand: '9', base_uom: '雙' },
    ]
    await openSaved(so)
    fireEvent.click(await within(dataRow()).findByRole('button', { name: '主倉 - A1' }))
    fireEvent.click(await within(await screen.findByRole('dialog')).findByRole('button', { name: /B1/ }))
    expect(await within(dataRow()).findByText('副倉 - B1')).toBeInTheDocument()
  })

  it('批號是為別的計畫採購時提出警告', async () => {
    responses['/inventory/ledger'] = [
      { batch_no: 'B9', qty_base: '5', direction: 'in', expiry_date: '2030-05-01', iacuc_no: 'PIG-999' },
    ]
    await openSaved({ ...so, warehouse_id: 'w1', lines: [{ ...savedLine, batch_no: '' }] })
    const trigger = await within(dataRow()).findByText('選擇批號')
    await pickOption(trigger.closest('button') as HTMLElement, /B9/)
    const dialog = await screen.findByRole('dialog')
    expect(dialog).toHaveTextContent('PIG-999')
    expect(dialog).toHaveTextContent('PIG-115001')
    fireEvent.click(within(dialog).getByRole('button', { name: '我了解，繼續使用' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
    expect(lastPayload(put)).toMatchObject({ lines: [{ batch_no: 'B9', expiry_date: '2030-05-01' }] })
  })
})

describe('新增單據', () => {
  const addProduct = async (name: string) => {
    press('新增明細')
    fireEvent.click(within(dataRow()).getByRole('button', { name: '選擇品項' }))
    fireEvent.click(await within(await screen.findByRole('dialog')).findByText(name))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  }

  it('從空白填完一張採購單', async () => {
    open('/documents/new?type=PO')
    await pickFromTree(fieldBy('倉庫 *'), '主倉')
    await waitFor(() => expect(api.get).toHaveBeenCalledWith('/partners'))
    fireEvent.keyDown(fieldBy('供應商 *'), { key: 'Enter' })
    expect(await screen.findByRole('option', { name: '供應商甲' })).toBeInTheDocument()
    expect(screen.queryByRole('option', { name: '客戶乙' })).not.toBeInTheDocument()
    fireEvent.keyDown(screen.getByRole('option', { name: '供應商甲' }), { key: 'Enter' })
    await addProduct('紗布')
    const [qty, price] = within(dataRow()).getAllByRole('spinbutton')
    fireEvent.change(qty, { target: { value: '4' } })
    fireEvent.change(price, { target: { value: '5' } })
    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(post.mock.calls[0][0]).toBe('/documents')
    expect(lastPayload(post)).toMatchObject({
      doc_type: 'PO',
      warehouse_id: 'w1',
      partner_id: 'pt1',
      lines: [{ product_id: 'p2', qty: 4, uom: '片', unit_price: 5, batch_no: null }],
    })
  })

  it('領用時從庫存挑品項，帶入批號、效期與儲位', async () => {
    responses['/inventory/on-hand'] = [
      { product_id: 'p2', product_sku: 'SKU-2', product_name: '紗布', base_uom: '片', alt_uoms: ['包'], warehouse_id: 'w2', warehouse_name: '副倉', storage_location_id: 's3', storage_location_name: 'B1', batch_no: 'B7', expiry_date: '2030-07-01', qty_on_hand: '9' },
    ]
    open('/documents/new?type=SO')
    await waitFor(() => expect(api.get).toHaveBeenCalledWith('/warehouses/with-shelves'))
    await pickOption(fieldBy('銷貨計畫 *'), 'PIG-115001 - 測試計畫')
    await addProduct('紗布')
    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(lastPayload(post)).toMatchObject({
      warehouse_id: null,
      protocol_id: 'pr1',
      lines: [{ product_id: 'p2', qty: 1, uom: '片', batch_no: 'B7', expiry_date: '2030-07-01', storage_location_id: 's3' }],
    })
  })

  it.each(['片', '包'])('入庫單從採購單挑品項，帶入單價、剩餘數量與採購單位（%s）', async (uom) => {
    responses['/documents'] = [
      { id: 'po1', doc_no: 'PO-1', doc_date: '2026-12-01', partner_id: 'pt1' },
      { id: 'po2', doc_no: 'PO-2', doc_date: '2026-12-01', partner_id: 'other' },
    ]
    responses['/documents/po1/receipt-status'] = {
      po_id: 'po1', po_no: 'PO-1', status: 'partial',
      items: [{ product_id: 'p2', product_sku: 'SKU-2', product_name: '紗布', base_uom: '片', uom, unit_price: 12, ordered_qty: 10, received_qty: 4, remaining_qty: 6 }],
    }
    open('/documents/new?type=GRN')
    await pickFromTree(fieldBy('倉庫 *'), '主倉')
    await waitFor(() => expect(api.get).toHaveBeenCalledWith('/partners'))
    await pickOption(fieldBy('供應商 *'), '供應商甲')
    fireEvent.keyDown(fieldBy('來源採購單 *'), { key: 'Enter' })
    const option = await screen.findByRole('option', { name: 'PO-1 (2026-12-01)' })
    expect(screen.queryByRole('option', { name: /PO-2/ })).not.toBeInTheDocument()
    fireEvent.keyDown(option, { key: 'Enter' })
    await addProduct('紗布')

    // 品項有管理批號與效期，沒填就擋下
    press('儲存草稿')
    await waitFor(() =>
      expect(toast).toHaveBeenLastCalledWith(
        expect.objectContaining({ description: '第 1 行：該品項有管理批號，批號為必填項' }),
      ),
    )
    expect(post).not.toHaveBeenCalled()
    fireEvent.change(within(dataRow()).getByLabelText('批號'), { target: { value: 'B1' } })
    fireEvent.change(within(dataRow()).getByPlaceholderText('YYYY/MM/DD'), { target: { value: '20300131' } })

    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(lastPayload(post)).toMatchObject({
      source_doc_id: 'po1',
      partner_id: 'pt1',
      lines: [{ product_id: 'p2', qty: 6, unit_price: 12, uom }],
    })
  })

  it('盤點單可以限定品類，不填明細', async () => {
    open('/documents/new?type=STK')
    await pickFromTree(fieldBy('倉庫 *'), '主倉')
    const categories = screen.getByText('盤點品類 (選填)').parentElement as HTMLElement
    fireEvent.click(await within(categories).findByText('全部品類（全盤）'))
    fireEvent.click(await screen.findByText('藥品（DRG）'))
    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(lastPayload(post)).toMatchObject({
      warehouse_id: 'w1',
      stocktake_scope: { scope_type: 'partial', category_codes: ['DRG'] },
      lines: [],
    })
  })

  it('品類載入失敗時不能建立盤點單，可以重試', async () => {
    const get = vi.mocked(api.get).getMockImplementation() as typeof api.get
    vi.mocked(api.get).mockImplementation(async (url: string) => {
      if (url.startsWith('/sku/categories')) throw new Error('down')
      return get(url)
    })
    open('/documents/new?type=STK')
    expect(await screen.findByText('品類清單載入失敗，暫時無法限定範圍。')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '儲存草稿' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '儲存並送審' })).toBeDisabled()
    vi.mocked(api.get).mockImplementation(get)
    press('重試')
    await waitFor(() => expect(screen.getByRole('button', { name: '儲存草稿' })).toBeEnabled())
  })

  it('複製的單據帶入內容，但要重新選來源與日期', async () => {
    sessionStorage.setItem('document_copy_data', JSON.stringify({
      doc_type: 'PO', warehouse_id: 'w1', partner_id: 'pt1', remark: '複製來的',
      lines: [{ product_id: 'p1', product_name: '手套', product_sku: 'SKU-1', base_uom: '雙', alt_uoms: ['盒'], qty: '2', uom: '盒', unit_price: '150', batch_no: '', expiry_date: '', remark: '' }],
    }))
    open('/documents/new?type=PO&copy=true')
    expect(await within(table()).findByText('手套')).toBeInTheDocument()
    expect(within(dataRow()).getByText('$300.00')).toBeInTheDocument()
    expect(sessionStorage.getItem('document_copy_data')).toBeNull()
    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1))
    expect(lastPayload(post)).toMatchObject({
      partner_id: 'pt1',
      source_doc_id: null,
      remark: '複製來的',
      lines: [{ product_id: 'p1', qty: 2, uom: '盒', unit_price: 150 }],
    })
  })
})

describe('離開提醒', () => {
  const po = { doc_type: 'PO', partner_id: 'pt1' }
  const leave = () => fireEvent.click(screen.getByText('去別頁'))
  const answer = async (name: string) =>
    fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name }))

  it('改過內容離開時提醒，可以留下或離開', async () => {
    await openSaved(po)
    fireEvent.change(within(dataRow()).getAllByRole('spinbutton')[0], { target: { value: '9' } })
    leave()
    await answer('繼續編輯')
    expect(screen.getByTestId('path')).toHaveTextContent('/documents/d1/edit')
    expect(within(dataRow()).getAllByRole('spinbutton')[0]).toHaveValue(9)
    leave()
    await answer('離開')
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/elsewhere'))
  })

  it('只點進欄位、沒有改值時不提醒', async () => {
    await openSaved(po)
    within(dataRow())
      .getAllByRole('spinbutton')
      .forEach((input) => {
        fireEvent.focus(input)
        fireEvent.blur(input)
      })
    leave()
    await waitFor(() => expect(screen.getByTestId('path')).toHaveTextContent('/elsewhere'))
  })

  it.each([
    ['儲存草稿', '/documents?type=PO'],
    ['儲存並送審', '/documents/d1'],
  ])('改過內容後按「%s」不提醒', async (button, target) => {
    await openSaved(po)
    fireEvent.change(within(dataRow()).getAllByRole('spinbutton')[0], { target: { value: '9' } })
    press(button)
    await waitFor(() => expect(screen.getByTestId('path').textContent).toBe(target))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
  })
})
