/**
 * 更正誤登離場的申請對話框：必填條件、送出內容，以及後端拒絕時的顯示。
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { AxiosError, type AxiosResponse } from 'axios'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

const create = vi.fn()
vi.mock('@/lib/api/animalFieldCorrection', () => ({
  animalFieldCorrectionApi: { create: (...args: unknown[]) => create(...args) },
}))
vi.mock('@/lib/api/client', () => ({
  default: {
    get: vi.fn().mockResolvedValue({
      data: [{ id: 'obs-1', event_date: '2026-07-17', content: '長期未達實驗需求' }],
    }),
  },
}))
vi.mock('@/components/ui/use-toast', () => ({ toast: vi.fn() }))

import { CorrectExitDialog } from '@/components/animal/CorrectExitDialog'

const K = 'animalActions.exitCorrection'

function renderDialog(iacucNo?: string) {
  const onOpenChange = vi.fn()
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <CorrectExitDialog
        open
        onOpenChange={onOpenChange}
        animal={{ id: 'animal-1', ear_tag: '215', iacuc_no: iacucNo }}
      />
    </QueryClientProvider>,
  )
  return onOpenChange
}

const submit = () => screen.getByRole('button', { name: 'animalActions.correction.submit' })
const fill = (pen: string, reason: string) => {
  fireEvent.change(screen.getByLabelText(`${K}.pen`), { target: { value: pen } })
  fireEvent.change(screen.getByLabelText('animalActions.correction.reasonLabel'), {
    target: { value: reason },
  })
}

describe('CorrectExitDialog', () => {
  beforeEach(() => {
    create.mockReset()
  })

  it('欄位與原因都填了才能送出', () => {
    renderDialog('PIG-114004')
    fill('G02', '  ')
    expect(submit()).toBeDisabled()
    fill('', '現場確認')
    expect(submit()).toBeDisabled()
    fill('G02', '現場確認')
    expect(submit()).toBeEnabled()
  })

  it('送出狀態、欄位、原因與勾選的觀察紀錄，成功後關閉', async () => {
    create.mockResolvedValue({ data: { id: 'r1' } })
    const onOpenChange = renderDialog('PIG-114004')
    fill(' G02 ', ' 現場確認 ')
    fireEvent.click(await screen.findByLabelText('2026-07-17 長期未達實驗需求'))
    fireEvent.click(submit())

    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))
    expect(create).toHaveBeenCalledWith('animal-1', {
      field_name: 'exit_status',
      new_value: 'completed',
      reason: '現場確認',
      exit_status: { pen_location: 'G02', observation_ids: ['obs-1'] },
    })
  })

  it('沒有計畫的動物改回未分配；後端拒絕時顯示原因並保持開啟', async () => {
    const message = '欄位「G02」已滿'
    create.mockRejectedValue(
      new AxiosError('failed', 'ERR', undefined, undefined, {
        status: 400,
        data: { error: { message } },
      } as AxiosResponse),
    )
    const onOpenChange = renderDialog()
    fill('G02', '現場確認')
    fireEvent.click(submit())

    expect(await screen.findByText(message)).toBeInTheDocument()
    expect(create.mock.calls[0][1].new_value).toBe('unassigned')
    expect(onOpenChange).not.toHaveBeenCalled()
  })
})
