import { useState } from 'react'
import { fireEvent, render, screen } from '@testing-library/react'

import i18n from '@/lib/i18n'
import { sumAnimals } from '@/lib/protocolAnimals'
import type { ProtocolFormData } from '@/types/protocol'
import { SectionAnimals } from '../SectionAnimals'
import { defaultFormData } from '../constants'

let previousLanguage: string

beforeAll(async () => {
  previousLanguage = i18n.language
  await i18n.changeLanguage('zh-TW')
})

afterAll(async () => {
  await i18n.changeLanguage(previousLanguage)
})

function Harness() {
  const [formData, setFormData] = useState<ProtocolFormData>(() => structuredClone(defaultFormData))
  return (
    <SectionAnimals
      formData={formData}
      updateWorkingContent={(section, path, value) =>
        setFormData((prev) => ({
          ...prev,
          working_content: {
            ...prev.working_content,
            [section]: { ...(prev.working_content[section] as object), [path]: value },
          },
        }))
      }
      setFormData={setFormData}
      t={i18n.t}
      formVersion="F"
    />
  )
}

/** 模擬逐字輸入：每個字元都接在欄位目前顯示的值後面 */
function typeInto(input: HTMLInputElement, text: string) {
  for (const char of text) fireEvent.change(input, { target: { value: input.value + char } })
}

describe('SectionAnimals 月齡輸入', () => {
  it('逐字輸入兩位數時保留使用者輸入的數字', () => {
    render(<Harness />)
    const min = screen.getByPlaceholderText<HTMLInputElement>(i18n.t('aup.animals.placeholders.minAge'))
    const max = screen.getByPlaceholderText<HTMLInputElement>(i18n.t('aup.animals.placeholders.maxAge'))

    typeInto(min, '6')
    typeInto(max, '12')
    expect(min).toHaveValue(6)
    expect(max).toHaveValue(12)

    fireEvent.change(min, { target: { value: '' } })
    typeInto(min, '10')
    expect(min).toHaveValue(10)
    expect(max).toHaveValue(12)
  })
})

describe('sumAnimals', () => {
  it('加總各列數量，未填的列視為 0', () => {
    expect(sumAnimals([{ number: 4 }, { number: 0 }, {}, { number: 2 }])).toBe(6)
    expect(sumAnimals(undefined)).toBe(0)
  })
})
