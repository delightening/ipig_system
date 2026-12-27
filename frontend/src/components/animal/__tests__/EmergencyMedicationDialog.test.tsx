import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

import { EmergencyMedicationDialog } from '@/components/animal/EmergencyMedicationDialog'

vi.mock('react-i18next', () => ({
    useTranslation: () => ({ t: (key: string) => key }),
    initReactI18next: { type: '3rdParty', init: () => {} },
}))

const post = vi.hoisted(() => vi.fn((_url: string, _payload: unknown) => Promise.resolve({ data: {} })))
vi.mock('@/lib/api', () => ({ default: { post } }))

vi.mock('@/components/animal/DrugCombobox', () => ({
    DrugCombobox: ({ onChange }: { onChange: (v: unknown) => void }) => (
        <button
            type="button"
            onClick={() => onChange({
                drug_option_id: 'drug-1', drug_name: 'Atropine', dosage_value: '0.5', dosage_unit: 'mg',
            })}
        >
            pick-drug
        </button>
    ),
}))

describe('EmergencyMedicationDialog', () => {
    beforeEach(() => vi.useFakeTimers())
    afterEach(() => vi.useRealTimers())

    // 後端會忽略不認得的欄位：名稱寫錯時照樣存檔成功，只是不會標成緊急
    it('以後端認得的欄位標示緊急，並帶上劑量單位', async () => {
        render(
            <QueryClientProvider client={new QueryClient()}>
                <EmergencyMedicationDialog open onOpenChange={() => {}} animalId="a-1" earTag="001" />
            </QueryClientProvider>,
        )
        const field = (name: string) =>
            screen.getByLabelText(`animalRecords.emergencyMedication.${name}`)
        fireEvent.change(field('reasonRequired'), { target: { value: '休克' } })
        fireEvent.change(field('contentRequired'), { target: { value: '給藥' } })
        fireEvent.click(screen.getByText('pick-drug'))
        fireEvent.click(screen.getByText('animalRecords.emergencyMedication.confirmButton'))
        for (let second = 0; second < 3; second++) {
            await act(() => vi.advanceTimersByTimeAsync(1000))
        }
        fireEvent.click(screen.getByText('animalRecords.emergencyMedication.executeButton'))
        await act(() => vi.advanceTimersByTimeAsync(0))

        const [url, payload] = post.mock.calls[0]
        expect(url).toBe('/animals/a-1/observations')
        expect(payload).toMatchObject({
            is_emergency: true,
            emergency_reason: '休克',
            treatments: [{ drug: 'Atropine', dosage: '0.5', dosage_unit: 'mg', drug_option_id: 'drug-1' }],
        })
    })
})
