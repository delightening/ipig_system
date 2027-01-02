import ts from 'typescript'

const QUERY_HOOKS = ['useQuery', 'useGuestQuery']
const ERROR_FIELDS = ['isError', 'isLoadingError', 'isRefetchError', 'error', 'status']

export interface SourceText {
  path: string
  text: string
}

const parse = ({ path, text }: SourceText) =>
  ts.createSourceFile(
    path,
    text,
    ts.ScriptTarget.Latest,
    true,
    path.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  )

const isCallTo = (node: ts.Node, names: ReadonlySet<string>): node is ts.CallExpression =>
  ts.isCallExpression(node) &&
  ts.isIdentifier(node.expression) &&
  names.has(node.expression.text)

/** 直接回傳查詢結果的自訂 hook：錯誤要由使用它的畫面處理，所以改數它的使用處。 */
function wrapperHookName(call: ts.CallExpression): string | undefined {
  let node: ts.Node = call.parent
  const returned = ts.isReturnStatement(node) || ts.isArrowFunction(node)
  if (!returned) return undefined
  while (node && !ts.isFunctionLike(node)) node = node.parent
  if (!node) return undefined
  if (ts.isFunctionDeclaration(node)) return node.name?.text
  if (ts.isVariableDeclaration(node.parent) && ts.isIdentifier(node.parent.name)) {
    return node.parent.name.text
  }
  return undefined
}

function handlesError(call: ts.CallExpression, file: ts.SourceFile): boolean {
  const target = call.parent
  if (!ts.isVariableDeclaration(target)) return false
  if (ts.isObjectBindingPattern(target.name)) {
    return target.name.elements.some(
      (e) => !!e.dotDotDotToken || ERROR_FIELDS.includes((e.propertyName ?? e.name).getText(file)),
    )
  }
  const name = target.name.getText(file)
  return new RegExp(`\\b${name}\\.(${ERROR_FIELDS.join('|')})\\b`).test(file.text)
}

/**
 * 每個檔案裡「取了查詢結果，卻沒有取錯誤狀態」的處數。
 *
 * 只看有沒有取用錯誤狀態，看不出畫面有沒有真的顯示；取了不用由 ESLint 的
 * no-unused-vars 擋。`useQueries` 不在計算範圍。
 */
export function countSilentReads(sources: SourceText[]): Record<string, number> {
  const files = sources.map(parse)
  const base = new Set(QUERY_HOOKS)
  const names = new Set(QUERY_HOOKS)
  const visit = (node: ts.Node, each: (n: ts.Node) => void) => {
    each(node)
    ts.forEachChild(node, (child) => visit(child, each))
  }

  for (const file of files) {
    visit(file, (node) => {
      if (!isCallTo(node, base)) return
      const wrapper = wrapperHookName(node)
      if (wrapper) names.add(wrapper)
    })
  }

  const counts: Record<string, number> = {}
  for (const file of files) {
    visit(file, (node) => {
      if (!isCallTo(node, names) || wrapperHookName(node) || handlesError(node, file)) return
      counts[file.fileName] = (counts[file.fileName] ?? 0) + 1
    })
  }
  return counts
}
