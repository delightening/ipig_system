/**
 * 計畫書編輯頁的行為基準：載入、存檔、送審、套用變更、離開提醒，以及各角色的試驗負責人欄位。
 *
 * 拆分頁面之前先把結果記下來；拆分的 PR 不得修改這裡的預期值。
 * 必填檢查的規則本身不在這裡測，只測「檢查沒過就不送出」。
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { createMemoryRouter, Link, Outlet, RouterProvider, useLocation } from 'react-router-dom'
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { toast } from '@/components/ui/use-toast'
import api from '@/lib/api'
import type { User } from '@/lib/api'
import i18n from '@/lib/i18n'
import { useAuthStore } from '@/stores/auth'
import { ProtocolEditPage } from '../ProtocolEditPage'
import { validateRequiredFields } from '../protocol-edit/validation'

vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))
vi.mock('../protocol-edit/validation', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../protocol-edit/validation')>()),
  validateRequiredFields: vi.fn(),
}))

const PI = { id: 'pi', roles: ['PI'], display_name: '主持人' }
const STAFF = { id: 'staff', roles: ['EXPERIMENT_STAFF'], display_name: '試驗人員甲' }
const SECRETARY = { id: 'sec', roles: ['IACUC_STAFF'], display_name: '執行秘書' }
const GUEST = { id: 'guest', roles: ['GUEST'], display_name: '訪客' }
type TestUser = typeof PI

const animals = (weightMin: number) => ({
  animals: [
    { species: 'pig', sex: 'male', number: 4, weight_unlimited: false, weight_min: weightMin, weight_max: 40 },
    { species: 'pig', sex: 'female', number: 2, weight_unlimited: false, weight_min: 25, weight_max: 40 },
  ],
})
const protocol = (extra: Record<string, unknown> = {}, basic: Record<string, unknown> = {}, weightMin = 25) => ({
  protocol: {
    id: 'p1',
    protocol_no: 'P-1',
    title: '原本的名稱',
    status: 'DRAFT',
    version: 7,
    start_date: '2027-01-01',
    end_date: '2027-12-31',
    working_content: { basic: { apply_study_number: 'S-1', ...basic }, animals: animals(weightMin) },
    ...extra,
  },
  sd_name: '現任負責人',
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
  vi.mocked(validateRequiredFields).mockReturnValue(null)
  responses = {
    '/hr/staff': [],
    '/protocols/assignable-users': [
      { id: 'sd1', display_name: '負責人甲', email: 'sd1@example.com', roles: ['EXPERIMENT_STAFF'] },
      { id: 'x1', display_name: '不是試驗人員', email: 'x1@example.com', roles: ['PI'] },
    ],
    '/protocols/p1': protocol(),
  }
  vi.spyOn(api, 'get').mockImplementation(async (url: string) => ({ data: responses[url.split('?')[0]] ?? null }))
  put = vi.spyOn(api, 'put').mockResolvedValue({ data: {} })
  post = vi.spyOn(api, 'post').mockImplementation(async (url: string) => ({
    data: url.endsWith('/validate') ? { errors: [], warnings: [], passed: [] } : { id: 'new1' },
  }))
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

function open(path: string, user: TestUser = PI) {
  useAuthStore.setState({ user: { permissions: [], ...user } as unknown as User, isAuthenticated: true })
  const router = createMemoryRouter(
    [
      {
        element: <Layout />,
        children: [
          { path: '/protocols/new', element: <ProtocolEditPage /> },
          { path: '/protocols/:id/edit', element: <ProtocolEditPage /> },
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
const openSaved = async (user?: TestUser, query = '') => {
  open(`/protocols/p1/edit${query}`, user)
  await waitFor(async () => expect(await titleInput()).toHaveValue('原本的名稱'))
}

const titleInput = () => screen.findByLabelText('研究名稱 *')
const typeTitle = async (value: string) => fireEvent.change(await titleInput(), { target: { value } })
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const confirmDialog = async (name: string) =>
  fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name }))
const path = () => screen.getByTestId('path')
type Payload = {
  title: string
  version?: number
  study_director_user_id?: string
  working_content: { basic: Record<string, unknown>; animals: Record<string, unknown> }
}
const payloadOf = (spy: ReturnType<typeof vi.spyOn>) => spy.mock.calls[0][1] as Payload
const calls = (spy: ReturnType<typeof vi.spyOn>) => spy.mock.calls.map((c: unknown[]) => c[0])

describe('新增計畫書', () => {
  it('沒填名稱不能存', async () => {
    open('/protocols/new')
    await titleInput()
    press('儲存草稿')
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ description: '請填寫研究名稱' }))
    expect(post).not.toHaveBeenCalled()
  })

  it('存檔時帶入機構等預設內容，然後開啟計畫書', async () => {
    open('/protocols/new')
    await typeTitle('新計畫')
    press('儲存草稿')
    await waitFor(() => expect(path()).toHaveTextContent('/protocols/new1'))
    expect(calls(post)).toEqual(['/protocols'])
    const payload = payloadOf(post)
    expect(payload).toMatchObject({
      title: '新計畫',
      working_content: {
        basic: {
          study_title: '新計畫',
          apply_study_number: '',
          facility: { title: '豬博士動物科技股份有限公司(豬博士畜牧場)' },
          housing_location: '苗栗縣後龍鎮外埔里2鄰外埔6-15號',
        },
      },
    })
    expect(payload.study_director_user_id).toBeUndefined()
    expect(payload).not.toHaveProperty('version')
  })

  it('新增頁沒有送審鍵', async () => {
    open('/protocols/new')
    await titleInput()
    expect(screen.queryByRole('button', { name: '送出審查' })).not.toBeInTheDocument()
  })

  it('訪客看得到範例內容，但不能存', async () => {
    open('/protocols/new', GUEST)
    expect(await titleInput()).toHaveValue('範例研究計畫：心血管藥物安全性評估')
    expect(await titleInput()).toBeDisabled()
    press('儲存草稿')
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ title: '示範模式' }))
    expect(post).not.toHaveBeenCalled()
  })
})

describe('試驗負責人', () => {
  it('試驗人員新增時自動帶入自己', async () => {
    open('/protocols/new', STAFF)
    expect(await screen.findByDisplayValue('試驗人員甲')).toBeDisabled()
    await typeTitle('新計畫')
    press('儲存草稿')
    await waitFor(() => expect(post).toHaveBeenCalled())
    expect(payloadOf(post).study_director_user_id).toBe('staff')
  })

  it('試驗人員編輯時只看得到現任負責人，存檔不更動', async () => {
    await openSaved(STAFF)
    expect(screen.getByDisplayValue('現任負責人')).toBeDisabled()
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(payloadOf(put).study_director_user_id).toBeUndefined()
  })

  it('執行秘書可以從試驗人員中指定', async () => {
    await openSaved(SECRETARY)
    const trigger = (await screen.findByText('選擇試驗負責人（限本公司試驗工作人員）')).closest('button') as HTMLElement
    fireEvent.keyDown(trigger, { key: 'Enter' })
    expect(screen.queryByRole('option', { name: /不是試驗人員/ })).not.toBeInTheDocument()
    fireEvent.keyDown(await screen.findByRole('option', { name: /負責人甲/ }), { key: 'Enter' })
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(payloadOf(put).study_director_user_id).toBe('sd1')
  })

  it('GLP 計畫已有負責人時不能再改', async () => {
    responses['/protocols/p1'] = protocol({ study_director_user_id: 'sd1' }, { is_glp: true })
    await openSaved(SECRETARY)
    expect(await screen.findByText('GLP 計畫的試驗負責人已鎖定，不可變更')).toBeInTheDocument()
  })

  it('計畫主持人看不到這個欄位', async () => {
    await openSaved(PI)
    expect(screen.queryByText('試驗負責人 (SD)')).not.toBeInTheDocument()
    expect(api.get).not.toHaveBeenCalledWith('/protocols/assignable-users')
  })
})

describe('編輯既有計畫書', () => {
  it('存檔帶版本號，動物總數由各組相加；留在原頁', async () => {
    await openSaved()
    await typeTitle('改過的名稱')
    press('儲存草稿')
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.objectContaining({ description: '草稿已儲存' })))
    expect(calls(put)).toEqual(['/protocols/p1'])
    expect(payloadOf(put)).toMatchObject({
      title: '改過的名稱',
      version: 7,
      start_date: '2027-01-01',
      end_date: '2027-12-31',
      working_content: { basic: { study_title: '改過的名稱' }, animals: { total_animals: 6 } },
    })
    expect(path()).toHaveTextContent('/protocols/p1/edit')
  })

  it.each([
    ['計畫主持人存檔會清空試驗編號', PI, ''],
    ['執行秘書存檔保留試驗編號', SECRETARY, 'S-1'],
  ])('%s', async (_name, user, expected) => {
    await openSaved(user)
    press('儲存草稿')
    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(payloadOf(put).working_content.basic.apply_study_number).toBe(expected)
  })

  it('匯入且已完成補登的計畫，研究資料不能改', async () => {
    responses['/protocols/p1'] = protocol({ imported_at: '2026-12-01T00:00:00Z', import_pending: false })
    await openSaved()
    expect(await titleInput()).toBeDisabled()
  })

  it('匯入後補登中的計畫可以改', async () => {
    responses['/protocols/p1'] = protocol({ imported_at: '2026-12-01T00:00:00Z', import_pending: true })
    await openSaved()
    expect(await titleInput()).toBeEnabled()
  })
})

describe('送出審查', () => {
  it('必填沒過就不存也不送', async () => {
    await openSaved()
    vi.mocked(validateRequiredFields).mockReturnValue('少填一格')
    press('送出審查')
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ description: '少填一格' }))
    expect(put).not.toHaveBeenCalled()
  })

  it('依序存檔、檢查、確認、送出，然後開啟計畫書', async () => {
    await openSaved()
    press('送出審查')
    await confirmDialog('確認送出')
    await waitFor(() => expect(path()).toHaveTextContent(/^\/protocols\/p1$/))
    expect(calls(put)).toEqual(['/protocols/p1'])
    expect(calls(post)).toEqual(['/protocols/p1/validate', '/protocols/p1/submit'])
  })

  it('確認時按取消，草稿已存但不送出', async () => {
    await openSaved()
    press('送出審查')
    await confirmDialog('取消')
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(calls(put)).toEqual(['/protocols/p1'])
    expect(calls(post)).toEqual(['/protocols/p1/validate'])
  })

  it('有體重低於 20 公斤的豬，存檔前先確認', async () => {
    responses['/protocols/p1'] = protocol({}, {}, 15)
    await openSaved()
    press('送出審查')
    expect(await screen.findByText('確認體重數值')).toBeInTheDocument()
    expect(put).not.toHaveBeenCalled()
    await confirmDialog('確認')
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
  })

  const issue = { code: 'C1', category: '動物', message: '數量說明不足', suggestion: '請補充' }
  const validateAs = (result: Record<string, unknown>) =>
    post.mockImplementation(async (url: string) => ({
      data: url.endsWith('/validate') ? { errors: [], warnings: [], passed: [], ...result } : {},
    }))

  it('檢查有錯誤時列出來，不能略過', async () => {
    validateAs({ errors: [issue] })
    await openSaved()
    press('送出審查')
    expect(await screen.findByText('[動物] 數量說明不足')).toBeInTheDocument()
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: i18n.t('protocolComponents.validation.ignoreAndSubmit') })).not.toBeInTheDocument()
    expect(calls(post)).toEqual(['/protocols/p1/validate'])
  })

  it('檢查只有建議時，可以略過並送出', async () => {
    validateAs({ warnings: [issue] })
    await openSaved()
    press('送出審查')
    expect(await screen.findByText('[動物] 數量說明不足')).toBeInTheDocument()
    press(i18n.t('protocolComponents.validation.ignoreAndSubmit'))
    await confirmDialog('確認送出')
    await waitFor(() => expect(calls(post)).toContain('/protocols/p1/submit'))
  })

  it('檢查服務故障時仍可送出', async () => {
    post.mockImplementation(async (url: string) => {
      if (url.endsWith('/validate')) throw new Error('down')
      return { data: {} }
    })
    await openSaved()
    press('送出審查')
    await confirmDialog('確認送出')
    await waitFor(() => expect(calls(post)).toContain('/protocols/p1/submit'))
  })
})

describe('套用變更', () => {
  beforeEach(() => {
    responses['/amendments/a1'] = { id: 'a1', amendment_no: 'A-1', title: '增加動物', protocol_id: 'p1' }
  })

  it('沒改內容也沒寫說明時不能套用；只寫說明則沿用原內容', async () => {
    await openSaved(SECRETARY, '?applyAmendment=a1')
    const remark = await screen.findByLabelText('套用說明')
    expect(screen.getByRole('button', { name: '套用並存成新版本' })).toBeDisabled()
    expect(screen.queryByRole('button', { name: '送出審查' })).not.toBeInTheDocument()
    fireEvent.change(remark, { target: { value: '不影響內容' } })
    press('套用並存成新版本')
    await waitFor(() => expect(path()).toHaveTextContent('/protocols/p1?tab=amendments'))
    expect(post).toHaveBeenCalledWith('/amendments/a1/apply', {
      working_content: protocol().protocol.working_content,
      version: 7,
      remark: '不影響內容',
    })
  })

  it('改過內容時送出整份內容', async () => {
    await openSaved(SECRETARY, '?applyAmendment=a1')
    await screen.findByLabelText('套用說明')
    await typeTitle('改過的名稱')
    press('套用並存成新版本')
    await waitFor(() => expect(post).toHaveBeenCalled())
    expect(payloadOf(post)).toMatchObject({
      title: '改過的名稱',
      version: 7,
      working_content: { animals: { total_animals: 6 } },
    })
    expect(put).not.toHaveBeenCalled()
  })
})

describe('章節與離開提醒', () => {
  it('切換章節只改網址參數，不會丟掉輸入的內容', async () => {
    await openSaved()
    await typeTitle('改過的名稱')
    press('2. 研究目的')
    await waitFor(() => expect(path()).toHaveTextContent('/protocols/p1/edit?section=purpose'))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    press('1. 研究資料')
    expect(await titleInput()).toHaveValue('改過的名稱')
  })

  it('有未儲存內容時離開會提醒', async () => {
    await openSaved()
    await typeTitle('改過的名稱')
    fireEvent.click(screen.getByText('去別頁'))
    await confirmDialog('繼續編輯')
    expect(path()).toHaveTextContent('/protocols/p1/edit')
    fireEvent.click(screen.getByText('去別頁'))
    await confirmDialog('離開')
    await waitFor(() => expect(path()).toHaveTextContent('/elsewhere'))
  })

  it('沒有改動或存檔後，離開不提醒', async () => {
    await openSaved()
    await typeTitle('改過的名稱')
    press('儲存草稿')
    await waitFor(() => expect(toast).toHaveBeenCalled())
    fireEvent.click(screen.getByText('去別頁'))
    await waitFor(() => expect(path()).toHaveTextContent('/elsewhere'))
  })
})
