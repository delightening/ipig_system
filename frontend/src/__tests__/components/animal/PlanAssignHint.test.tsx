import { describe, expect, it, vi } from 'vitest'
import { render } from '@testing-library/react'

import { PlanAssignHint } from '@/components/animal/PlanAssignHint'
import type { Animal } from '@/types/animal'

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (key: string) => key }) }))

const text = (animal: Partial<Animal>, iacucNo?: string) =>
  render(<PlanAssignHint animal={animal as Animal} iacucNo={iacucNo} />).container.textContent

describe('PlanAssignHint', () => {
  it('未分配的動物選了計畫才提示，並區分新選與早已填好的計畫', () => {
    expect(text({ status: 'unassigned' })).toBe('')
    expect(text({ status: 'unassigned' }, 'P-1')).toContain('newPlan')
    expect(text({ status: 'unassigned', iacuc_no: 'P-1' }, 'P-1')).toContain('existingPlan')
    expect(text({ status: 'completed' }, 'P-1')).toBe('')
  })
})
