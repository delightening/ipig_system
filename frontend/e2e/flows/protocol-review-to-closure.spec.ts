import { txt } from '../helpers/i18n'
import { expect, test, uid, type Person } from './people'
import {
    button,
    choose,
    confirmAlert,
    expectProtocolStatus,
    openProtocol,
    signWithPassword,
} from './screen'
import { completeProtocolContent } from './setup'

test('計畫：送審 → 三關審查 → 核准 → 雙方簽署結案', async ({ people }) => {
    test.setTimeout(240_000)
    const pi = await people.get('pi')
    const studyDirector = await people.get('studyDirector')
    const secretary = await people.get('secretary')
    const vet = await people.get('vet')
    const chair = await people.get('chair')
    const reviewers = [
        await people.get('reviewer1'),
        await people.get('reviewer2'),
        await people.get('reviewer3'),
    ]
    const { id } = await pi.send<{ id: string }>(
        'POST',
        '/protocols',
        completeProtocolContent(`E2E 完整審查 ${uid()}`),
    )

    /** 在「變更狀態」對話框選下一關 */
    const pickNextStatus = async (person: Person, status: string) => {
        await openProtocol(person, id)
        await button(person.page, 'protocols.detail.changeStatus').click()
        const dialog = person.page.getByRole('dialog')
        await choose(dialog.getByRole('combobox'), txt(`protocols.status.${status}`))
        return dialog
    }
    const confirmStatus = 'protocols.detail.dialogs.status.confirm'

    /** 審查者在「審查意見」送出「無意見」 */
    const noObjection = async (person: Person) => {
        const panel = 'protocols.detail.dialogs.comment.panel'
        await person.page.goto(`/protocols/${id}?tab=comments`)
        await button(person.page, 'protocols.detail.dialogs.comment.title').click()
        await person.page.getByLabel(txt(`${panel}.noObjectionLabel`, { exact: false })).check()
        await button(person.page, `${panel}.noObjectionSubmit`).click()
        await expect(
            person.page.getByText(txt('protocols.detail.dialogs.comment.success')).first(),
        ).toBeVisible()
    }

    await test.step('計畫主持人送審', async () => {
        await openProtocol(pi, id)
        await button(pi.page, 'protocols.detail.submit').click()
        await confirmAlert(pi.page, 'protocolPages.shared.submitConfirmLabel')
        await expectProtocolStatus(pi, id, 'SUBMITTED')
    })

    await test.step('執行秘書指派計劃負責人，開始行政預審', async () => {
        await openProtocol(secretary, id)
        await button(secretary.page, 'protocols.assignSd.placeholder').click()
        await secretary.page.getByText(studyDirector.name).click()
        await button(secretary.page, 'protocols.assignSd.assign').click()
        await expect(
            secretary.page.getByText(txt('protocols.assignSd.success')).first(),
        ).toBeVisible()

        const dialog = await pickNextStatus(secretary, 'PRE_REVIEW')
        await button(dialog, confirmStatus).click()
        await expectProtocolStatus(secretary, id, 'PRE_REVIEW')
    })

    /** 執行秘書選三位委員送出 */
    const sendToReviewers = async () => {
        const dialog = await pickNextStatus(secretary, 'UNDER_REVIEW')
        const confirm = button(dialog, confirmStatus)
        for (const reviewer of reviewers) {
            await expect(confirm).toBeDisabled()
            await dialog.getByLabel(reviewer.name).check()
        }
        await confirm.click()
    }

    await test.step('執行秘書轉給獸醫師；獸醫師表示意見前，不能送委員', async () => {
        const dialog = await pickNextStatus(secretary, 'VET_REVIEW')
        await button(dialog, confirmStatus).click()
        await expectProtocolStatus(secretary, id, 'VET_REVIEW')

        await sendToReviewers()
        await expect(secretary.page.getByText('獸醫師尚未送出審查意見').first()).toBeVisible()
        await expectProtocolStatus(secretary, id, 'VET_REVIEW')
    })

    await test.step('獸醫師送出意見，但不能自己變更計畫狀態', async () => {
        await openProtocol(vet, id)
        await expectProtocolStatus(vet, id, 'VET_REVIEW')
        await expect(button(vet.page, 'protocols.detail.changeStatus')).toBeHidden()
        await noObjection(vet)
    })

    await test.step('執行秘書指派三位委員', async () => {
        await sendToReviewers()
        await expectProtocolStatus(secretary, id, 'UNDER_REVIEW')
    })

    await test.step('三位委員各自送出審查意見', async () => {
        for (const reviewer of reviewers) await noObjection(reviewer)
    })

    await test.step('主席簽名後才能核准，計畫取得核准編號', async () => {
        const dialog = await pickNextStatus(chair, 'APPROVED')
        const confirm = button(dialog, confirmStatus)
        await expect(confirm).toBeDisabled()
        await signWithPassword(dialog)
        await confirm.click()
        await confirmAlert(chair.page, 'protocolPages.detail.approveConfirmLabel')
        await expectProtocolStatus(chair, id, 'APPROVED')

        const { protocol } = await pi.get<{ protocol: { iacuc_no: string } }>(`/protocols/${id}`)
        expect(protocol.iacuc_no).toMatch(/^PIG-/)
    })

    await test.step('主持人與計劃負責人都簽署後，計畫自動結案', async () => {
        const signClosure = async (person: Person) => {
            await openProtocol(person, id)
            const card = person.page.locator('#protocol-closure')
            await button(card, 'protocols.closure.sign').click()
            await signWithPassword(card)
        }
        await signClosure(pi)
        await expect(pi.page.getByText(txt('protocols.closure.signed')).first()).toBeVisible()
        await expectProtocolStatus(pi, id, 'APPROVED')

        await signClosure(studyDirector)
        await expectProtocolStatus(studyDirector, id, 'CLOSED')
    })
})
