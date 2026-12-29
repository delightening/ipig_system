import { render, screen } from '@testing-library/react'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { describe, expect, it } from 'vitest'

import { TodoLinkRedirect } from '../TodoLinkRedirect'

function Where() {
  const { pathname, search } = useLocation()
  return <p>{pathname + search}</p>
}

function open(url: string) {
  render(
    <MemoryRouter initialEntries={[url]}>
      <Routes>
        <Route path="/todo-link" element={<TodoLinkRedirect />} />
        <Route path="*" element={<Where />} />
      </Routes>
    </MemoryRouter>,
  )
}

describe('TodoLinkRedirect', () => {
  it.each([
    ['/todo-link?type=leave_request&id=1', '/hr/leaves?tab=approvals'],
    ['/todo-link?type=overtime&id=1', '/hr/overtime?tab=approvals'],
    ['/todo-link?type=document&id=abc', '/documents/abc'],
    ['/todo-link?type=unknown', '/notifications'],
    ['/todo-link', '/notifications'],
  ])('%s 轉到 %s', (url, expected) => {
    open(url)
    expect(screen.getByText(expected)).toBeInTheDocument()
  })
})
