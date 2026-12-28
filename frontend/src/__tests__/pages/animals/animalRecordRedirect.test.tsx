import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render, screen } from '@testing-library/react'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import {
  AnimalTransferRedirectPage,
  EmergencyMedicationRedirectPage,
} from '@/pages/animals/AnimalRecordRedirectPages'

const get = vi.hoisted(() => vi.fn())
vi.mock('@/lib/api', () => ({ default: { get }, euthanasiaApi: { getOrder: vi.fn() } }))
vi.mock('@/lib/api/transfer', () => ({ transferApi: { get: (id: string) => get(`/transfers/${id}`) } }))

function Landing() {
  const { pathname, search } = useLocation()
  return <div>{pathname + search}</div>
}

function open(path: string) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/animals/transfers/:id" element={<AnimalTransferRedirectPage />} />
          <Route path="/animals/observations/:id" element={<EmergencyMedicationRedirectPage />} />
          <Route path="/animals/:id" element={<Landing />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

describe('待處理的動物紀錄落點', () => {
  beforeEach(() => {
    get.mockReset().mockResolvedValue({ data: { animal_id: 'a1' } })
  })

  it('轉讓開到該動物的轉讓分頁', async () => {
    open('/animals/transfers/t1')
    expect(await screen.findByText('/animals/a1?tab=transfer')).toBeInTheDocument()
    expect(get).toHaveBeenCalledWith('/transfers/t1')
  })

  it('緊急給藥開到該動物的觀察分頁', async () => {
    open('/animals/observations/b1')
    expect(await screen.findByText('/animals/a1?tab=observations')).toBeInTheDocument()
    expect(get).toHaveBeenCalledWith('/observations/b1')
  })

  it('查不到紀錄時留在原頁並提供返回按鈕', async () => {
    get.mockRejectedValue(new Error('404'))
    open('/animals/transfers/t1')
    expect(await screen.findByRole('button')).toBeInTheDocument()
  })
})
