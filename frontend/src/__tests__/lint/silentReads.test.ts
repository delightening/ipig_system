import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, relative, sep } from 'node:path'
import { describe, expect, it } from 'vitest'

import { countSilentReads, type SourceText } from './silentReads'

const SRC = join(process.cwd(), 'src')
const BASELINE = join(SRC, '__tests__/lint/silentReads.baseline.json')

const readSources = (): SourceText[] =>
  readdirSync(SRC, { recursive: true, encoding: 'utf8' })
    .map((p) => relative(SRC, join(SRC, p)).split(sep).join('/'))
    .filter((p) => /\.tsx?$/.test(p) && !/__tests__|\.test\.|\.stories\./.test(p))
    .sort()
    .map((path) => ({ path, text: readFileSync(join(SRC, path), 'utf8') }))

describe('讀取失敗不可顯示成空白', () => {
  /**
   * 每個檔案的處數必須等於清單：多了要處理讀取失敗，少了要更新清單，分數才不會退回去。
   * 更新清單：UPDATE_SILENT_READS=1 pnpm exec vitest run --project unit src/__tests__/lint/silentReads.test.ts
   */
  it('沒有處理讀取失敗的地方只能變少', { timeout: 60_000 }, () => {
    const counts = countSilentReads(readSources())
    if (process.env.UPDATE_SILENT_READS) {
      writeFileSync(BASELINE, `${JSON.stringify(counts, null, 2)}\n`)
    }
    expect(counts).toEqual(JSON.parse(readFileSync(BASELINE, 'utf8')))
  })

  it.each([
    ['只取 data', `const { data } = useQuery({})`, 1],
    ['取了 isLoadingError', `const { data, isLoadingError: failed } = useQuery({})`, 0],
    ['整個物件，有讀錯誤', `const q = useQuery({}); if (q.isError) fail()`, 0],
    ['整個物件，沒讀錯誤', `const q = useQuery({}); show(q.data)`, 1],
    ['包成 hook，使用處沒處理', `const useA = () => { return useQuery({}) }; const { data } = useA()`, 1],
    ['包成 hook，使用處有處理', `function useA() { return useQuery({}) } const { data, error } = useA()`, 0],
  ])('%s', (_name, text, expected) => {
    expect(countSilentReads([{ path: 'a.ts', text }])['a.ts'] ?? 0).toBe(expected)
  })
})
