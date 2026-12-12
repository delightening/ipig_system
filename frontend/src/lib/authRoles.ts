/**
 * 管理員角色代碼單一來源，對齊後端 `backend/src/constants.rs`：
 * - `admin`：資料庫實際 seed 的管理員角色代碼（`ROLE_ADMIN_LEGACY`）
 * - `SYSTEM_ADMIN`：系統管理員常數（`ROLE_SYSTEM_ADMIN`）
 *
 * 元件請優先用 `useAuthIsAdmin()`（`@/stores/auth`）；非 hook 或持有人員角色陣列時用
 * `hasAdminRole(roles)`。禁止在業務碼自行寫 `hasRole('admin')`、`roles.includes('ADMIN')`
 * 或只比對 `'SYSTEM_ADMIN'`（由 `eslint.config.js` 的 `no-restricted-syntax` 強制）。
 */
export const ADMIN_ROLE_CODES = ['admin', 'SYSTEM_ADMIN'] as const

export function isAdminRole(role: string): boolean {
  return (ADMIN_ROLE_CODES as readonly string[]).includes(role)
}

export function hasAdminRole(roles: readonly string[] | undefined | null): boolean {
  return !!roles?.some(isAdminRole)
}
