import { txt } from '../helpers/i18n'
import { expect, taiwanDate, test } from './people'
import { button, signWithPassword } from './screen'
import { animalInExperiment, approvedProtocol } from './setup'

test('犧牲：試驗人員填紀錄並簽名 → 動物結束實驗 → 紀錄鎖定', async ({ people }) => {
    test.setTimeout(120_000)
    const technician = await people.get('technician')
    const animal = await animalInExperiment(
        people,
        await approvedProtocol(people, await people.get('pi'), technician),
    )
    const { page } = technician

    await test.step('試驗人員填寫犧牲紀錄並簽名', async () => {
        await page.goto(`/animals/${animal.id}?tab=sacrifice`)
        await button(page, 'animalActions.sacrifice.tab.createRecord').click()
        const dialog = page.getByRole('dialog')
        await dialog.getByLabel(txt('animalActions.sacrifice.bloodletting')).check()
        await dialog.getByLabel(txt('animalActions.sacrifice.confirmedSacrifice')).check()
        await signWithPassword(dialog)
        await expect(dialog).toBeHidden()
    })

    await test.step('紀錄顯示已確認，動物狀態變成結束', async () => {
        await expect(page.getByText(txt('animalActions.sacrifice.tab.confirmed'))).toBeVisible()
        const { status } = await technician.get<{ status: string }>(`/animals/${animal.id}`)
        expect(status).toBe('euthanized')
    })

    await test.step('簽名後的紀錄不能再改', async () => {
        const rewrite = technician.send('POST', `/animals/${animal.id}/sacrifice`, {
            sacrifice_date: taiwanDate(-1),
            method_electrocution: true,
        })
        await expect(rewrite).rejects.toThrow(/鎖定/)
    })
})
