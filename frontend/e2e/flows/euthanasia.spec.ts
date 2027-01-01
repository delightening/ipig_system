import { txt } from '../helpers/i18n'
import { expect, PASSWORD, test } from './people'
import { button, choose } from './screen'
import { animalInExperiment, approvedProtocol } from './setup'

test('安樂死：獸醫開單 → 主持人同意 → 獸醫執行並有第二人在場', async ({ people }) => {
    test.setTimeout(150_000)
    const vet = await people.get('vet')
    const witness = await people.get('vet2')
    const pi = await people.get('pi')
    const studyDirector = await people.get('studyDirector')
    const animal = await animalInExperiment(
        people,
        await approvedProtocol(people, pi, studyDirector),
    )
    const flow = 'animalActions.euthanasia'

    await test.step('獸醫師開立安樂死單', async () => {
        await vet.page.goto(`/animals/${animal.id}`)
        await button(vet.page, 'animalPages.detail.issueEuthanasiaOrder').click()
        const dialog = vet.page.getByRole('dialog')
        await dialog.locator('#reason').fill('達到人道終點')
        await dialog.getByLabel(txt(`${flow}.order.confirmCheckbox`)).check()
        await button(dialog, `${flow}.order.confirmCreate`).click()
        await expect(vet.page.getByText(txt(`${flow}.order.createdTitle`)).first()).toBeVisible()
        // 主持人還沒同意前，獸醫師不能執行
        await expect(button(vet.page, `${flow}.execute.action`)).toBeHidden()
    })

    await test.step('計畫主持人簽章同意', async () => {
        await pi.page.goto(`/animals/${animal.id}`)
        const approve = button(pi.page, `${flow}.pending.approveExecute`)
        await approve.click()
        const dialog = pi.page.getByRole('dialog')
        await dialog.locator('#euthanasia-sign-password').fill(PASSWORD)
        await dialog.locator('button[type="submit"]').click()
        await expect(dialog).toBeHidden()
        await expect(approve).toBeHidden()
    })

    await test.step('獸醫師執行，並登記在場的第二位合格人員', async () => {
        await vet.page.reload()
        await button(vet.page, `${flow}.execute.action`).click()
        const dialog = vet.page.getByRole('dialog')
        await dialog.locator('#euthanasia-sign-password').fill(PASSWORD)
        const confirm = button(dialog, `${flow}.execute.confirm`)
        await expect(confirm).toBeDisabled()
        await choose(dialog.locator('#euthanasia-witness'), witness.name)
        await confirm.click()
        await expect(dialog).toBeHidden()
    })

    await test.step('動物狀態變成安樂死', async () => {
        await expect
            .poll(async () => (await vet.get<{ status: string }>(`/animals/${animal.id}`)).status)
            .toBe('euthanized')
        await vet.page.reload()
        await expect(vet.page.getByText(txt('animals.statusLabels.euthanized')).first()).toBeVisible()
    })
})
