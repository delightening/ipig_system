// For more info, see https://github.com/storybookjs/eslint-plugin-storybook#configuration-flat-config-format
import storybook from "eslint-plugin-storybook";

import js from '@eslint/js'
import tsPlugin from '@typescript-eslint/eslint-plugin'
import tsParser from '@typescript-eslint/parser'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import globals from 'globals'

const dialogWidthRule = {
  selector:
    "JSXOpeningElement[name.name=/^(Dialog|AlertDialog)Content$/] JSXAttribute[name.name='className'] Literal[value=/max-w-|w-\\[/]",
  message:
    'Dialog/AlertDialogContent 寬度請用 size prop（sm/md/lg/xl/2xl，見 DESIGN.md），勿在 className 硬編 max-w-*。',
}

// 管理員角色代碼單一來源（src/lib/authRoles.ts）：後端 / DB 有 legacy 'admin' 與 'SYSTEM_ADMIN'
// 兩組有效代碼，大寫 'ADMIN' 不存在。禁止在業務碼自行比對管理員角色字串，改走 useAuthIsAdmin() /
// isAdmin() / hasAdminRole() / isAdminRole()，避免再次出現只判其一或誤寫 'ADMIN' 的權限漏洞。
export const adminRoleCheckRules = [
  {
    selector:
      "CallExpression:matches([callee.name='hasRole'], [callee.property.name='hasRole'], [callee.callee.name='useAuthHasRole']) > Literal[value=/^(admin|SYSTEM_ADMIN|ADMIN)$/]",
    message:
      "不要用 hasRole('admin' | 'SYSTEM_ADMIN' | 'ADMIN') 判斷管理員：hasRole 是精確比對，會漏掉 SYSTEM_ADMIN，且大寫 'ADMIN' 不存在。請改用 useAuthIsAdmin()、useAuthStore.getState().isAdmin() 或 hasAdminRole(roles)（@/lib/authRoles）。",
  },
  {
    selector:
      "CallExpression[callee.property.name='includes']:matches([callee.object.name=/[Rr]oles?$/], [callee.object.property.name=/[Rr]oles?$/]) > Literal[value=/^(admin|SYSTEM_ADMIN|ADMIN)$/]",
    message:
      "不要直接用 roles.includes('admin' | 'SYSTEM_ADMIN' | 'ADMIN') 判斷管理員（會漏掉另一個管理員代碼或誤用不存在的大寫 'ADMIN'）。請改用 useAuthIsAdmin()、useAuthStore.getState().isAdmin() 或 hasAdminRole(roles)（@/lib/authRoles）。",
  },
  {
    selector: "Literal[value='SYSTEM_ADMIN']",
    message:
      "不要在業務碼硬編 'SYSTEM_ADMIN'（容易漏掉 legacy 'admin'）。請改用 useAuthIsAdmin()、isAdmin()，或從 '@/lib/authRoles' 匯入 ADMIN_ROLE_CODES / hasAdminRole / isAdminRole。",
  },
  {
    selector:
      "ArrayExpression:has(Literal[value=/^(IACUC_STAFF|IACUC_CHAIR|VET|PI|REVIEWER|EXPERIMENT_STAFF|WAREHOUSE_MANAGER|STAFF|CLIENT|GUEST)$/]) > Literal[value=/^(admin|ADMIN)$/]",
    message:
      "不要把 'admin' 或不存在的大寫 'ADMIN' 硬編進角色陣列。請改用 useAuthIsAdmin() || ...、hasAdminRole(roles)，或展開 ADMIN_ROLE_CODES（@/lib/authRoles）。",
  },
  {
    selector:
      "BinaryExpression[operator=/^[!=]==?$/]:has(Identifier[name=/^(r|role|userRole|roleCode)$/]) > Literal[value=/^(admin|ADMIN)$/]",
    message:
      "不要直接比對角色字串 === 'admin' 或 'ADMIN'（會漏掉 SYSTEM_ADMIN 或誤用不存在的大寫 'ADMIN'）。請改用 isAdminRole(role) / hasAdminRole(roles)（@/lib/authRoles）或 useAuthIsAdmin()。",
  },
]

export default [{ ignores: ['dist', 'e2e', '*.config.ts', 'storybook-static'] }, {
  files: ['**/*.{ts,tsx}'],
  languageOptions: {
    parser: tsParser,
    ecmaVersion: 2020,
    globals: globals.browser,
  },
  plugins: {
    '@typescript-eslint': tsPlugin,
    'react-hooks': reactHooks,
    'react-refresh': reactRefresh,
  },
  rules: {
    ...js.configs.recommended.rules,
    ...tsPlugin.configs.recommended.rules,
    // Only use the classic two react-hooks rules (v4 behavior)
    'react-hooks/rules-of-hooks': 'error',
    // warn 模式：偵測缺少的 deps。注意：無法自動偵測「不穩定 deps」（如 custom hook 回傳的 plain object）
    // 規則：絕不將 custom hook 回傳的整個物件放入 deps，應解構取出 ref/setter/useCallback 值
    'react-hooks/exhaustive-deps': 'warn',
    // TypeScript handles undefined variable checks
    'no-undef': 'off',
    'react-refresh/only-export-components': [
      'warn',
      { allowConstantExport: true },
    ],
    // R54-4：warn → error。dead var 直接擋 CI，不再靠人工掃過警告。
    // `_` 前綴變數仍可（intentionally unused，例如 catch (_)）。
    '@typescript-eslint/no-unused-vars': ['error', { argsIgnorePattern: '^_', varsIgnorePattern: '^_' }],
    '@typescript-eslint/no-explicit-any': 'warn',
    '@typescript-eslint/no-empty-object-type': 'warn',
    'no-redeclare': 'off',
    'no-useless-assignment': 'warn',
    // Dialog 寬度標準化（DESIGN.md §Dialog 寬度標準）+ 管理員角色檢查守門
    'no-restricted-syntax': ['error', dialogWidthRule, ...adminRoleCheckRules],
  },
}, {
  // 管理員角色代碼單一來源定義與測試檔允許使用原始角色字串
  files: ['src/lib/authRoles.ts', '**/*.test.{ts,tsx}', '**/__tests__/**/*.{ts,tsx}'],
  rules: {
    'no-restricted-syntax': ['error', dialogWidthRule],
  },
}, {
  // shadcn/ui 元件同時 export 元件與 variants 函式，為常見模式
  files: ['src/components/ui/badge.tsx', 'src/components/ui/button.tsx'],
  rules: { 'react-refresh/only-export-components': 'off' },
}, ...storybook.configs["flat/recommended"]];
