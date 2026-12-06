import { describe, it, expect } from 'vitest'
import { Linter } from 'eslint'
import tsParser from '@typescript-eslint/parser'
import { ADMIN_ROLE_CODES, hasAdminRole, isAdminRole } from '@/lib/authRoles'
// eslint.config.js is an ESM module outside src/; keep the test coupled to the live rule config.
// @ts-expect-error JS config module has no .d.ts
import { adminRoleCheckRules } from '../../../eslint.config.js'

const linter = new Linter()

function lintSnippet(code: string, filename = 'src/pages/ExamplePage.tsx') {
  return linter.verify(
    code,
    [
      {
        files: ['**/*.{ts,tsx}'],
        languageOptions: {
          parser: tsParser,
          ecmaVersion: 2020,
          sourceType: 'module',
        },
        rules: {
          'no-restricted-syntax': ['error', ...adminRoleCheckRules],
        },
      },
    ],
    filename,
  )
}

describe('authRoles single source of truth', () => {
  it('recognizes both admin and SYSTEM_ADMIN and rejects uppercase ADMIN', () => {
    expect(ADMIN_ROLE_CODES).toEqual(['admin', 'SYSTEM_ADMIN'])
    expect(isAdminRole('admin')).toBe(true)
    expect(isAdminRole('SYSTEM_ADMIN')).toBe(true)
    expect(isAdminRole('ADMIN')).toBe(false)
    expect(isAdminRole('IACUC_STAFF')).toBe(false)

    expect(hasAdminRole(['admin'])).toBe(true)
    expect(hasAdminRole(['PI', 'SYSTEM_ADMIN'])).toBe(true)
    expect(hasAdminRole(['ADMIN'])).toBe(false)
    expect(hasAdminRole(['VET'])).toBe(false)
    expect(hasAdminRole([])).toBe(false)
    expect(hasAdminRole(undefined)).toBe(false)
    expect(hasAdminRole(null)).toBe(false)
  })
})

describe('eslint adminRoleCheckRules regression guard', () => {
  it.each([
    [
      'e992e1b~1 TransferTab.tsx: uppercase ADMIN in roles.includes',
      `const isAdmin = user?.roles?.includes('ADMIN') ?? false`,
    ],
    [
      'SYSTEM_ADMIN literal in an inline role array (snippet from pre-fix ProtocolDetailPage.tsx)',
      `const isStaffOrChair = authUser?.roles?.some(r => ['IACUC_STAFF', 'IACUC_CHAIR', 'SYSTEM_ADMIN'].includes(r))`,
    ],
    [
      'pre-fix ProtocolEditPage.tsx: SYSTEM_ADMIN without legacy admin',
      `const isIACUCStaff = user?.roles?.some((r) => ['IACUC_STAFF', 'SYSTEM_ADMIN'].includes(r)) ?? false`,
    ],
    [
      'pre-fix AdminRoute.tsx: hasRole("admin") excludes SYSTEM_ADMIN',
      `const hasRole = useAuthHasRole(); if (!hasRole('admin')) return null`,
    ],
    [
      'pre-fix ProtocolListTab.tsx: curried useAuthHasRole()("admin") excludes SYSTEM_ADMIN',
      `const isAdmin = useAuthHasRole()('admin')`,
    ],
    [
      'pre-fix ResearchBasicFields.tsx: store.hasRole("admin") || store.hasRole("SYSTEM_ADMIN")',
      `const ok = useAuthStore.getState().hasRole('admin') || useAuthStore.getState().hasRole('SYSTEM_ADMIN')`,
    ],
    [
      'pre-fix PartnerTable.tsx: user?.roles.includes("admin") excludes SYSTEM_ADMIN',
      `const isAdmin = useAuthStore.getState().user?.roles.includes('admin')`,
    ],
    [
      'inline role array with admin literal',
      `const ok = roles.some((r) => ['IACUC_STAFF', 'admin'].includes(r))`,
    ],
    [
      'direct equality comparison against admin or ADMIN',
      `const ok = roles.some((r) => r === 'admin' || r === 'ADMIN')`,
    ],
  ])('rejects buggy pattern: %s', (_label, snippet) => {
    const messages = lintSnippet(snippet)
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.every((m) => m.ruleId === 'no-restricted-syntax' && m.severity === 2)).toBe(true)
  })

  it.each([
    ['useAuthIsAdmin hook', `const isAdmin = useAuthIsAdmin()`],
    ['store isAdmin()', `const isAdmin = useAuthStore.getState().isAdmin()`],
    ['hasAdminRole helper', `const isAdmin = hasAdminRole(user?.roles)`],
    ['non-admin hasRole check', `const isChair = hasRole('IACUC_CHAIR')`],
    ['non-admin curried useAuthHasRole check', `const isChair = useAuthHasRole()('IACUC_CHAIR')`],
    ['non-admin roles.includes check', `const isVet = user?.roles?.includes('VET') ?? false`],
    ['audit category unquoted key ADMIN', `const CATEGORIES = { ADMIN: 'adminUsers.audit.category.admin' }`],
  ])('allows valid pattern: %s', (_label, snippet) => {
    const messages = lintSnippet(snippet)
    expect(messages).toEqual([])
  })
})
