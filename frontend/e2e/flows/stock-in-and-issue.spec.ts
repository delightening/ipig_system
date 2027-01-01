import { txt } from '../helpers/i18n'
import { expect, taiwanDate, test, uid, type Person } from './people'
import { button } from './screen'
import { approvedProtocol } from './setup'

test('庫存：採購入庫 → 核准 → 計畫領用 → 核准，數量對得起來', async ({ people }) => {
    test.setTimeout(150_000)
    const storekeeper = await people.get('storekeeper')
    const storeManager = await people.get('storeManager')
    const studyDirector = await people.get('studyDirector')
    const protocol = await approvedProtocol(people, await people.get('pi'), studyDirector)

    const admin = await people.admin()
    const tag = uid()
    const warehouse = await admin.send<{ id: string }>('POST', '/warehouses', {
        name: `E2E 倉庫 ${tag}`,
    })
    const shelf = await admin.send<{ id: string }>('POST', '/storage-locations', {
        warehouse_id: warehouse.id,
        name: `E2E 儲位 ${tag}`,
    })
    const productName = `E2E 耗材 ${tag}`
    const product = await admin.send<{ id: string }>('POST', '/products', {
        name: productName,
        base_uom: 'PCS',
    })
    const supplier = await admin.send<{ id: string }>('POST', '/partners', {
        partner_type: 'supplier',
        supplier_category: 'consumable',
        name: `E2E 供應商 ${tag}`,
    })

    const createDocument = (person: Person, fields: object, line: object) =>
        person.send<{ id: string }>('POST', '/documents', {
            warehouse_id: warehouse.id,
            doc_date: taiwanDate(),
            ...fields,
            lines: [
                { product_id: product.id, uom: 'PCS', storage_location_id: shelf.id, ...line },
            ],
        })
    const press = async (person: Person, documentId: string, action: 'submit' | 'approve') => {
        await person.page.goto(`/documents/${documentId}`)
        const actionButton = button(person.page, `erpDocs.documents.detail.${action}`)
        await actionButton.click()
        await expect(actionButton).toBeHidden()
    }
    const onHand = async () => {
        const rows = await storekeeper.get<{ qty_on_hand: string }[]>(
            `/inventory/on-hand?product_id=${product.id}&warehouse_id=${warehouse.id}`,
        )
        return rows.reduce((sum, row) => sum + Number(row.qty_on_hand), 0)
    }

    const receipt = await createDocument(
        storekeeper,
        { doc_type: 'GRN', partner_id: supplier.id },
        { qty: 10, unit_price: 100 },
    )

    await test.step('倉管送出入庫單，核准前庫存不變', async () => {
        await press(storekeeper, receipt.id, 'submit')
        expect(await onHand()).toBe(0)
    })

    await test.step('另一位倉管核准，庫存增加 10', async () => {
        await press(storeManager, receipt.id, 'approve')
        expect(await onHand()).toBe(10)
    })

    const issue = await createDocument(
        studyDirector,
        { doc_type: 'SO', protocol_id: protocol.id },
        { qty: 4 },
    )

    await test.step('計劃負責人送出領用單，核准前庫存不變', async () => {
        await press(studyDirector, issue.id, 'submit')
        expect(await onHand()).toBe(10)
    })

    await test.step('倉管核准領用，庫存剩 6', async () => {
        await press(storeManager, issue.id, 'approve')
        expect(await onHand()).toBe(6)
    })

    await test.step('庫存頁看得到剩下的數量', async () => {
        await storekeeper.page.goto('/inventory')
        await storekeeper.page
            .getByPlaceholder(txt('erpDocs.inventory.page.searchPlaceholder'))
            .fill(productName)
        const row = storekeeper.page.getByRole('row').filter({ hasText: productName })
        await expect(row.getByRole('cell', { name: '6', exact: true })).toBeVisible()
    })
})
