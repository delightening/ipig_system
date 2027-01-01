/**
 * 流程測試的「人」：每個角色一個真的帳號、各自登入，照真實分工一關一關簽。
 *
 * 帳號由管理員透過 API 建立，再完成首次改密碼。每個 worker 各建一組，
 * 名稱帶亂數，重跑或重試不會撞到前一次的資料。
 */
import type { APIResponse, Browser, BrowserContext, Page } from '@playwright/test'
import { test as base, expect } from '@playwright/test'
import { randomBytes } from 'crypto'

import { getAdminCredentials } from '../auth-helpers'

const API = '/api/v1'
/** 一次性測試帳號的密碼，只存在於測試資料庫 */
const FIRST_PASSWORD = 'E2eFlow#First1'
export const PASSWORD = 'E2eFlow#Signed2'
const LOGIN_ATTEMPTS = 3
const ACTION_TIMEOUT_MS = 15_000

export const uid = () => randomBytes(4).toString('hex')

/** 台灣日期 YYYY-MM-DD，可加減天數（後端以台灣時間判斷隔離期與單據日） */
export const taiwanDate = (offsetDays = 0) =>
    new Date(Date.now() + 8 * 3_600_000 + offsetDays * 86_400_000).toISOString().slice(0, 10)

const ROLES = {
    pi: ['PI'],
    otherPi: ['PI'],
    studyDirector: ['EXPERIMENT_STAFF'],
    technician: ['EXPERIMENT_STAFF'],
    secretary: ['IACUC_STAFF'],
    chair: ['IACUC_CHAIR'],
    vet: ['VET'],
    vet2: ['VET'],
    reviewer1: ['REVIEWER'],
    reviewer2: ['REVIEWER'],
    reviewer3: ['REVIEWER'],
    storekeeper: ['WAREHOUSE_MANAGER'],
    storeManager: ['WAREHOUSE_MANAGER'],
} as const

export type RoleKey = keyof typeof ROLES

/** 一個已登入的人：page 操作畫面；get / send 用同一個登入身分打 API（準備資料、核對結果） */
export class Person {
    id = ''

    constructor(
        readonly name: string,
        readonly email: string,
        private readonly context: BrowserContext,
        readonly page: Page,
    ) {}

    async login(password: string) {
        for (let attempt = 1; ; attempt++) {
            const res = await this.context.request.post(`${API}/auth/login`, {
                data: { email: this.email, password },
            })
            if (res.status() === 429 && attempt < LOGIN_ATTEMPTS) {
                const seconds = Number(res.headers()['retry-after']) || 60
                await new Promise((resolve) => setTimeout(resolve, (seconds + 1) * 1000))
                continue
            }
            await parse(res, `${this.name} 登入`)
            return
        }
    }

    get<T>(path: string): Promise<T> {
        return this.context.request.get(API + path).then((res) => parse<T>(res, `GET ${path}`))
    }

    async send<T>(method: 'POST' | 'PUT', path: string, data: unknown = {}): Promise<T> {
        const cookies = await this.context.cookies()
        const csrf = cookies.find((c) => c.name === 'csrf_token')?.value ?? ''
        const res = await this.context.request.fetch(API + path, {
            method,
            data,
            headers: { 'X-CSRF-Token': csrf },
        })
        return parse<T>(res, `${method} ${path}`)
    }

    close() {
        return this.context.close()
    }
}

/** 失敗時把後端的說明帶進錯誤訊息，不用再翻伺服器日誌 */
async function parse<T>(res: APIResponse, what: string): Promise<T> {
    const body = await res.text()
    if (!res.ok()) throw new Error(`${what} 失敗（${res.status()}）：${body.slice(0, 500)}`)
    return (body ? JSON.parse(body) : undefined) as T
}

export class People {
    private readonly ready = new Map<RoleKey, Promise<Person>>()
    private adminPromise?: Promise<Person>
    private readonly tag = uid()

    constructor(private readonly browser: Browser) {}

    /** 系統管理員：只用來準備資料，不代替任何人走流程 */
    admin(): Promise<Person> {
        this.adminPromise ??= (async () => {
            const { email, password } = getAdminCredentials()
            const person = await this.open('系統管理員', email)
            await person.login(password)
            // 登入回應設定 session，下一個 GET 才拿得到對應的 csrf_token
            await person.get('/me')
            return person
        })()
        return this.adminPromise
    }

    get(key: RoleKey): Promise<Person> {
        let person = this.ready.get(key)
        if (!person) {
            person = this.create(key)
            this.ready.set(key, person)
        }
        return person
    }

    private async open(name: string, email: string) {
        const context = await this.browser.newContext({
            baseURL: process.env.E2E_BASE_URL || 'http://localhost:8080',
        })
        // 找不到按鈕時 15 秒就失敗，錯誤指向卡住的那一步，不要等到整個流程逾時
        context.setDefaultTimeout(ACTION_TIMEOUT_MS)
        // 新帳號第一次登入會有 Cookie 橫幅蓋住頁面底部的按鈕，先當作已經選過
        await context.addInitScript(() => localStorage.setItem('cookie-consent', 'essential'))
        return new Person(name, email, context, await context.newPage())
    }

    private async create(key: RoleKey): Promise<Person> {
        const admin = await this.admin()
        const roles = await admin.get<{ id: string; code: string }[]>('/roles')
        const roleIds = ROLES[key].map((code) => {
            const role = roles.find((r) => r.code === code)
            if (!role) throw new Error(`系統裡沒有角色 ${code}`)
            return role.id
        })
        const name = `E2E ${key} ${this.tag}`
        const person = await this.open(name, `e2e-${key.toLowerCase()}-${this.tag}@example.com`)
        const user = await admin.send<{ id: string }>('POST', '/users', {
            email: person.email,
            password: FIRST_PASSWORD,
            display_name: name,
            is_internal: true,
            role_ids: roleIds,
        })
        person.id = user.id
        await person.login(FIRST_PASSWORD)
        await person.get('/me')
        await person.send('PUT', '/me/password', {
            current_password: FIRST_PASSWORD,
            new_password: PASSWORD,
            new_password_confirmation: PASSWORD,
        })
        await person.get('/me')
        return person
    }

    async closeAll() {
        const all = [this.adminPromise, ...this.ready.values()].filter((p) => p !== undefined)
        for (const result of await Promise.allSettled(all)) {
            if (result.status === 'fulfilled') await result.value.close()
        }
    }
}

export const test = base.extend<object, { people: People }>({
    people: [
        async ({ browser }, use) => {
            const people = new People(browser)
            await use(people)
            await people.closeAll()
        },
        { scope: 'worker' },
    ],
})

export { expect }
