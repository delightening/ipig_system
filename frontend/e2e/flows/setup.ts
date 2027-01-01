/** 流程的起點資料：直接用 API 準備，不是測試對象。 */
import { randomInt } from 'crypto'

import { taiwanDate, uid, type People, type Person } from './people'

export interface ApprovedProtocol {
    id: string
    iacuc_no: string
}

/** 送審檢查要求的長度：研究目的 100 字、3Rs 各 50 字 */
const LONG = '本計畫為端對端測試用的虛構內容，僅用來確認送審流程可以完整走完。'.repeat(5)

/** 一份通過前後端必填檢查的計畫內容 */
export function completeProtocolContent(title: string) {
    const [start_date, end_date] = [taiwanDate(), taiwanDate(300)]
    return {
        title,
        start_date,
        end_date,
        working_content: {
            basic: {
                study_title: title,
                start_date,
                end_date,
                project_type: ['1_basic_research'],
                project_category: ['1_medical'],
                pi: { name: '測試主持人', phone: '0212345678', email: 'pi@example.com', address: '測試地址' },
                sponsor: {
                    name: '測試委託單位',
                    contact_person: '測試聯絡人',
                    contact_phone: '0212345678',
                    contact_email: 'sponsor@example.com',
                },
                facility: { title: '測試機構', address: '測試地址' },
                housing_location: '測試畜舍',
            },
            purpose: {
                significance: LONG,
                replacement: {
                    rationale: LONG,
                    alt_search: { platforms: ['pubmed'], keywords: 'pig', conclusion: '無可替代方法' },
                },
                duplicate: { status: 'no' },
                reduction: { design: LONG },
                refinement_description: LONG,
            },
            items: { use_test_item: false, test_items: [], control_items: [] },
            design: {
                anesthesia: { is_under_anesthesia: false },
                procedures: LONG,
                pain: {
                    category: 'B',
                    category_items: ['b_observation'],
                    distress_signs: ['reduced_appetite'],
                    relief_measures: ['environmental_enrichment'],
                },
                restrictions: { is_restricted: false },
                endpoints: { experimental_endpoint: '試驗結束', humane_endpoint: '體重下降超過 20%' },
                non_pharma_grade: { used: false },
                hazards: { used: false, materials: [] },
                controlled_substances: { used: false, items: [] },
            },
            animals: {
                animals: [
                    {
                        species: 'pig',
                        strain: 'minipig',
                        sex: 'male',
                        number: 3,
                        age_unlimited: true,
                        weight_unlimited: true,
                    },
                ],
                total_animals: 3,
            },
            personnel: [],
        },
    }
}

/** 已核准的計畫：用「匯入已核准計畫」建立，讓動物與庫存流程不必每次重走審查 */
export async function approvedProtocol(
    people: People,
    pi: Person,
    studyDirector: Person,
): Promise<ApprovedProtocol> {
    const admin = await people.admin()
    const protocol = await admin.send<ApprovedProtocol>('POST', '/protocols/import-approved', {
        title: `E2E 已核准計畫 ${uid()}`,
        pi_user_id: pi.id,
        study_director_user_id: studyDirector.id,
        iacuc_no: `E2E-${uid()}`,
        start_date: taiwanDate(-30),
        end_date: taiwanDate(300),
    })
    await admin.send('POST', `/protocols/${protocol.id}/finalize-import`)
    return protocol
}

/** 已過隔離期、分配到計畫、正在實驗中的豬，住在自己專用的欄位 */
export async function animalInExperiment(
    people: People,
    protocol: ApprovedProtocol,
): Promise<{ id: string }> {
    const admin = await people.admin()
    const [{ zone_id }] = await admin.get<{ zone_id: string }[]>('/facilities/pens')
    const pen = await admin.send<{ id: string; code: string }>('POST', '/facilities/pens', {
        zone_id,
        code: `E${uid()}`,
        capacity: 1,
    })
    const animal = await admin.send<{ id: string }>('POST', '/animals', {
        ear_tag: String(randomInt(100, 1000)),
        breed: 'minipig',
        gender: 'male',
        birth_date: taiwanDate(-200),
        entry_date: taiwanDate(-30),
        entry_weight: 20,
        pen_location: pen.code,
        pen_id: pen.id,
        force_create: true,
    })
    await admin.send('POST', '/animals/batch/assign', {
        animal_ids: [animal.id],
        iacuc_no: protocol.iacuc_no,
    })
    return animal
}
