/** 畫面上反覆出現的動作：手寫簽名、選下拉、按對話框裡的按鈕。 */
import type { Locator, Page } from '@playwright/test'

import { txt } from '../helpers/i18n'
import { expect, PASSWORD, type Person } from './people'

export const button = (scope: Page | Locator, key: string) =>
    scope.getByRole('button', { name: txt(key) })

/** 在手寫板上畫一筆 */
export async function draw(scope: Page | Locator) {
    const canvas = scope.locator('canvas').first()
    await canvas.scrollIntoViewIfNeeded()
    const box = await canvas.boundingBox()
    if (!box) throw new Error('看不到手寫簽名板')
    const page = 'mouse' in scope ? scope : scope.page()
    await page.mouse.move(box.x + 30, box.y + 40)
    await page.mouse.down()
    await page.mouse.move(box.x + 90, box.y + 80, { steps: 5 })
    await page.mouse.move(box.x + 150, box.y + 40, { steps: 5 })
    await page.mouse.up()
}

/** 手寫簽名 + 登入密碼，送出簽章 */
export async function signWithPassword(scope: Page | Locator) {
    await draw(scope)
    await scope.getByLabel(txt('signature.password')).fill(PASSWORD)
    await button(scope, 'signature.confirmSign').click()
}

export async function choose(trigger: Locator, option: string | RegExp) {
    await trigger.click()
    await trigger.page().getByRole('option', { name: option }).click()
}

/** 二次確認視窗：按下確認 */
export const confirmAlert = (page: Page, key: string) =>
    button(page.getByRole('alertdialog'), key).click()

export async function openProtocol(person: Person, protocolId: string) {
    await person.page.goto(`/protocols/${protocolId}`)
}

/** 系統真的記下這個狀態，而且這個人的畫面上也看得到 */
export async function expectProtocolStatus(person: Person, protocolId: string, status: string) {
    await expect
        .poll(async () => {
            const { protocol } = await person.get<{ protocol: { status: string } }>(
                `/protocols/${protocolId}`,
            )
            return protocol.status
        })
        .toBe(status)
    await expect(
        person.page.getByText(txt(`protocols.status.${status}`)).first(),
    ).toBeVisible()
}
