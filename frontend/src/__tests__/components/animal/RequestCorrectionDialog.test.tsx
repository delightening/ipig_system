/**
 * 欄位修正申請對話框：後端拒絕時要顯示原因並保留已填內容，成功才關閉。
 */
import { describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { AxiosError, type AxiosResponse } from 'axios'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: '3rdParty', init: () => {} },
}))

import { RequestCorrectionDialog } from '@/components/animal/RequestCorrectionDialog'
import type { Animal } from '@/lib/api'

const animal = { id: 'animal-1', ear_tag: '814', entry_date: '2025-06-29' } as Animal

function renderAndSubmit(onSubmit: () => Promise<void>) {
  const onOpenChange = vi.fn()
  render(
    <RequestCorrectionDialog open onOpenChange={onOpenChange} animal={animal} onSubmit={onSubmit} />,
  )
  fireEvent.change(screen.getByPlaceholderText('animalActions.correction.earTagHint'), {
    target: { value: '815' },
  })
  fireEvent.change(screen.getByPlaceholderText('animalActions.correction.reasonHint'), {
    target: { value: '建檔時誤植' },
  })
  fireEvent.click(screen.getByRole('button', { name: 'animalActions.correction.submit' }))
  return onOpenChange
}

describe('RequestCorrectionDialog', () => {
  it('後端拒絕時顯示原因、保持開啟並保留已填內容', async () => {
    const message = '進場日期不可晚於該動物已有紀錄的最早日期'
    const onOpenChange = renderAndSubmit(
      vi.fn().mockRejectedValue(
        new AxiosError('failed', 'ERR', undefined, undefined, {
          status: 400,
          data: { error: { message } },
        } as AxiosResponse),
      ),
    )

    expect(await screen.findByRole('alert')).toHaveTextContent(message)
    expect(onOpenChange).not.toHaveBeenCalled()
    expect(screen.getByDisplayValue('建檔時誤植')).toBeInTheDocument()
  })

  it('成功後關閉，不顯示錯誤', async () => {
    const onOpenChange = renderAndSubmit(vi.fn().mockResolvedValue(undefined))
    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})
