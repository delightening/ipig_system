import { txt } from '../helpers/i18n'
import { expect, test, type Person } from './people'
import { button, choose, confirmAlert, signWithPassword } from './screen'
import { animalInExperiment, approvedProtocol } from './setup'

test('動物轉讓：發起 → 獸醫評估 → 指定新計畫 → 雙方主持人同意 → 完成', async ({ people }) => {
    test.setTimeout(180_000)
    const secretary = await people.get('secretary')
    const vet = await people.get('vet')
    const pi = await people.get('pi')
    const otherPi = await people.get('otherPi')
    const studyDirector = await people.get('studyDirector')

    const from = await approvedProtocol(people, pi, studyDirector)
    const to = await approvedProtocol(people, otherPi, studyDirector)
    const animal = await animalInExperiment(people, from)

    // 只有「存活完成」的動物可以轉讓
    const admin = await people.admin()
    const { version } = await admin.get<{ version: number }>(`/animals/${animal.id}`)
    await admin.send('PUT', `/animals/${animal.id}`, { status: 'completed', version })

    const tab = 'animalActions.transfer'
    const openTransfer = (person: Person) =>
        person.page.goto(`/animals/${animal.id}?tab=transfer`)
    const expectStage = (person: Person, status: string) =>
        expect(person.page.getByText(txt(`${tab}.status.${status}`)).first()).toBeVisible()

    await test.step('執行秘書發起轉讓', async () => {
        await openTransfer(secretary)
        await button(secretary.page, `${tab}.tab.initiate`).click()
        await secretary.page.locator('#transfer-reason').fill('原計畫結束，轉至另一計畫')
        await button(secretary.page, `${tab}.initiate.confirm`).click()
        await expectStage(secretary, 'pending')
    })

    await test.step('獸醫師評估動物適合轉讓', async () => {
        await openTransfer(vet)
        await vet.page
            .getByPlaceholder(txt(`${tab}.vetEvaluate.healthStatusHint`))
            .fill('健康狀況良好')
        await choose(
            vet.page.getByRole('combobox', { name: txt(`${tab}.vetEvaluate.fitLabel`) }),
            txt(`${tab}.vetEvaluate.fit`),
        )
        await button(vet.page, `${tab}.vetEvaluate.submit`).click()
        await expectStage(vet, 'vet_evaluated')
    })

    await test.step('執行秘書指定轉入計畫', async () => {
        await openTransfer(secretary)
        await choose(
            secretary.page
                .getByRole('combobox')
                .filter({ hasText: txt(`${tab}.assignPlan.targetHint`) }),
            new RegExp(to.iacuc_no),
        )
        await button(secretary.page, `${tab}.assignPlan.confirm`).click()
        await expectStage(secretary, 'plan_assigned')
    })

    const agree = async (person: Person) => {
        await openTransfer(person)
        await button(person.page, `${tab}.approve.button`).click()
        await signWithPassword(person.page)
        await expect(person.page.getByText(txt(`${tab}.approve.approved`)).first()).toBeVisible()
        await expect(button(person.page, `${tab}.approve.button`)).toBeHidden()
    }

    await test.step('轉出計畫的主持人簽名同意，還要等另一方', async () => {
        await agree(pi)
        await expectStage(pi, 'plan_assigned')
        await openTransfer(secretary)
        await expectStage(secretary, 'plan_assigned')
        await expect(button(secretary.page, `${tab}.complete.button`)).toBeHidden()
    })

    await test.step('轉入計畫的主持人打開動物頁，簽名同意', async () => {
        await agree(otherPi)
        await expectStage(otherPi, 'pi_approved')
    })

    await test.step('執行秘書完成轉讓，動物改掛在新計畫', async () => {
        await openTransfer(secretary)
        await button(secretary.page, `${tab}.complete.button`).click()
        await confirmAlert(secretary.page, `${tab}.complete.button`)
        await expect(
            secretary.page.getByText(txt(`${tab}.complete.completed`)).first(),
        ).toBeVisible()

        const moved = await secretary.get<{ iacuc_no: string }>(`/animals/${animal.id}`)
        expect(moved.iacuc_no).toBe(to.iacuc_no)
    })
})
