// 個資（PII）掃描器 — 阻擋含疑似個資的 git commit/push。
//
// 偵測類別：台灣身分證/居留證字號（含檢查碼驗證）、手機/市話號碼、Email、
// 具體門牌地址（路/街+號）、**系統內真實人名**（字典比對，見 loadNameDictionary）。
// regex + heuristic，會有誤判，遇到誤判用
// `git commit --no-verify` / `git push --no-verify` 略過（git 內建機制）。
//
// 用法：
//   node scripts/pii-scan.mjs --staged          掃 staged 內容新增的行（pre-commit 用）
//   node scripts/pii-scan.mjs --commit-msg <檔>  掃即將寫入的 commit message（commit-msg 用）
//   node scripts/pii-scan.mjs --push <remote> <url>  掃這次 push 真的會新增到該 remote 的
//                                               commit（pre-push 用，refs 從 stdin 讀）
//                                               **含每個 commit 的 message**；已經在該
//                                               remote 上的 commit 不重掃（見 pushRevArgs）
//   node scripts/pii-scan.mjs --full            掃整個目前 tracked 檔案（一次性歷史稽核用，不阻擋）
//
// Exit code：--staged / --commit-msg / --push 有命中 → 1（阻擋）；--full 永遠 0（只回報）。
//
// ⚠️ 2026-08-25 補上「commit message」與「人名」兩個維度，事故驅動：
//   當日一則 commit message 列出 6 位同仁姓名與各自負責的計畫份數，
//   連續三次 push 全部回報「未發現疑似個資，通過」。事後查出兩個獨立缺口，
//   缺一都擋不住：
//     (1) 掃描來源只有 `git diff` 的新增行——**commit message 從來沒被掃過**。
//         就算補了人名偵測也沒用，因為那段文字根本不在掃描範圍內。
//     (2) 沒有任何人名類的樣式。
//   force-push 收不回已推上去的 commit（物件仍可用 SHA 直接存取，要請 GitHub
//   Support 執行 GC），所以推之前擋下來是唯一有效的防線。

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'

const EXCLUDE_PATH_RE = /(^|\/)(node_modules|dist|target|__pycache__|\.git|scripts\/trivy_bin|coverage|\.venv|venv)(\/|$)/
const EXCLUDE_FILENAMES = new Set(['pnpm-lock.yaml', 'package-lock.json', 'Cargo.lock'])
const BINARY_EXT_RE = /\.(png|jpe?g|gif|ico|bmp|webp|svg|pdf|docx?|xlsx?|pptx?|zip|7z|tar|gz|rar|exe|dll|so|dylib|wasm|woff2?|eot|ttf|otf|pyc|db|sqlite3?|lock|ipynb|mp[34]|mov|avi|class|jar)$/i
const MAX_FULL_SCAN_BYTES = 2 * 1024 * 1024
const MAX_LINE_SCAN_CHARS = 200_000
const OID_RE = /^[0-9a-f]{40}$/i

function shouldSkipPath(relPath) {
  const normalized = relPath.replace(/\\/g, '/')
  if (EXCLUDE_PATH_RE.test(normalized)) return true
  if (EXCLUDE_FILENAMES.has(path.basename(normalized))) return true
  if (BINARY_EXT_RE.test(normalized)) return true
  return false
}

// 台灣身分證/居留證字號檢查碼（標準演算法：字母轉兩位數代碼 + 加權總和 mod 10）
const LETTER_CODES = {
  A: 10, B: 11, C: 12, D: 13, E: 14, F: 15, G: 16, H: 17, I: 34, J: 18,
  K: 19, L: 20, M: 21, N: 22, O: 35, P: 23, Q: 24, R: 25, S: 26, T: 27,
  U: 28, V: 29, W: 32, X: 30, Y: 31, Z: 33,
}
function isValidTwId(id) {
  const code = LETTER_CODES[id[0]]
  if (code === undefined) return false
  const y1 = Math.floor(code / 10)
  const y2 = code % 10
  const d = id.slice(1).split('').map(Number)
  if (d.length !== 9 || d.some(Number.isNaN)) return false
  const weights = [8, 7, 6, 5, 4, 3, 2, 1, 1]
  const sum = y1 * 1 + y2 * 9 + d.reduce((acc, digit, i) => acc + digit * weights[i], 0)
  return sum % 10 === 0
}

const SAFE_EMAIL_DOMAINS = [
  'anthropic.com', 'github.com', 'githubusercontent.com',
  'example.com', 'example.org', 'example.net', 'test.com', 'localhost',
  'sentry.io', 'w3.org', 'w3c.org',
]
// 連線字串的 IP host 會被上面的 email regex 誤判：
// `postgres://user:password@127.0.0.1:5432/db` 會被吃成「userinfo 的密碼段 + IP host」
// （`:` 不在字元類內，比對停在最後一段數字），導致每次備份含 DSN 的文件都被擋，
// 逼人用 --no-verify 繞過整個掃描器。
//
// 豁免條件是「合法 IPv4」**且**「出現在 URL 的 userinfo 位置」，兩者缺一不可：
//   postgres://user:password@127.0.0.1/db  → 豁免
//   同樣形狀但前面沒有 scheme://（獨立出現）→ 照樣回報
// （本註解刻意不寫出獨立形式的實例——寫了會被這支掃描器自己抓到，
//   每次修改本檔都要 --no-verify，那正是本次要消除的行為。）
//
// 沿革（PR #148，三輪收窄，每輪的洞都是 bot review 抓出來的）：
//   一版 /^\d+(\.\d+)*$/ —— 任何點分隔數字串都放行（CodeAnt Major + pr-agent）
//   二版 嚴格 IPv4       —— 合法 IPv4 仍無條件放行、與出現位置無關，屬 repo 範圍的
//                           false negative（CodeAnt [security] + Qodo Rule 2611600
//                           兩家獨立指出，且 Qodo 兩輪結論一致）
//   三版 IPv4 + URL 上下文（本版）
//
// IPv6 不需處理——URL 裡是 `[::1]` 形式，方括號與冒號都不在 email regex 的字元類內。
function isIpLikeHost(domain) {
  const parts = domain.split('.')
  if (parts.length !== 4) return false
  return parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255)
}
// match 是否位於 URL 的 authority 段（scheme://user:pass@host）。往前找最近的 `://`，
// 要求它與 match 起點之間不含任何「已經離開 authority」的字元：
//   空白／括號／引號 → 那個 `://` 屬於同一行稍早的另一段文字，不是同一個 URL
//   `/` `?` `#`      → authority 已結束，後面是 path／query／fragment。少了這三個，
//                      出現在 path 或 query 裡的 `<user>@<ipv4>` 會被誤判成 userinfo
//                      （CodeAnt + Qodo 於 PR #148 第四輪各自獨立指出）。
//                      此處刻意用佔位符：寫出實例會被本掃描器自己抓到——
//                      同一支 PR 內已經因此絆倒四次。
// 刻意不限制往前看的距離：加上 `/` 邊界後，再遠的 `://` 也不會誤判（中間必然先撞到 `/`），
// 而固定回看長度反而會讓「username 很長的合法 DSN」找不到 scheme 被誤擋
// （Qodo 同輪的 correctness finding：原本寫死 200 字元）。
function isUrlUserinfo(text, index) {
  const before = text.slice(0, index)
  const schemePos = before.lastIndexOf('://')
  if (schemePos === -1) return false
  return !/[\s"'`<>()[\]{},;\/?#]/.test(before.slice(schemePos + 3))
}
function isSafeEmail(addr) {
  const domain = addr.split('@')[1]?.toLowerCase()
  if (!domain) return false
  return SAFE_EMAIL_DOMAINS.some((d) => domain === d || domain.endsWith('.' + d))
}
// 兩個條件同時成立才算連線字串片段，缺一即照常回報。
function isDsnCredential(addr, ctx) {
  const domain = addr.split('@')[1]?.toLowerCase()
  if (!domain || !isIpLikeHost(domain)) return false
  return isUrlUserinfo(ctx.text, ctx.index)
}

// 系統內真實人名字典。
//
// 為什麼用字典而不是「中文姓名 regex」：中文姓名沒有可靠的字面特徵，
// 用「百家姓 + 2~3 字」去猜，會把「王道」「李代桃僵」「陳述」這類一般詞彙
// 全部擋下來，於是每次 commit 都得 --no-verify——那等於把整個掃描器關掉。
// 字典比對零誤判，代價是要維護名單。
//
// ⚠️ **名單本身是個資，不進版控**。放在 scripts/pii-names.local.txt（已 gitignore），
// 一行一個名字，`#` 開頭為註解。用 `pnpm run pii:names` 從資料庫重新產生。
//
// 找不到名單檔時**不擋、只提醒**：CI 與新 clone 沒有這個檔案是正常的，
// 為此擋下所有 commit 會逼人用 --no-verify 繞過全部檢查，反而更糟。
// 這條防線的定位是「在有名單的機器上（＝真正會接觸到真名的開發機）擋住」。
const NAME_DICT_FILE = 'scripts/pii-names.local.txt'
let nameDictCache = null

/**
 * 依 git 的 `i18n.commitEncoding` 解碼 commit message 位元組。
 *
 * - 未設定 → UTF-8（git 的預設）
 * - 設定了但 TextDecoder 不支援 → 丟出，由呼叫端擋下 commit
 * - 位元組不符該編碼 → `fatal: true` 會丟出，同樣擋下
 *
 * ⚠️ 三種情況一律**擋下而非放行**：掃不到內容時放行等於掃描器不存在，
 * 而使用者會以為它掃過了。
 */
function decodeCommitMessage(buf) {
  let enc = 'utf-8'
  try {
    const v = execFileSync('git', ['config', '--get', 'i18n.commitEncoding'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim()
    if (v) enc = v
  } catch {
    // 未設定時 `git config --get` 以非零狀態結束——那是「沒設定」不是錯誤，
    // 照 git 的預設用 UTF-8。
  }
  let decoder
  try {
    decoder = new TextDecoder(enc, { fatal: true })
  } catch {
    throw new Error(`不支援的 i18n.commitEncoding：${enc}`)
  }
  return decoder.decode(buf)
}

function loadNameDictionary() {
  if (nameDictCache !== null) return nameDictCache
  const repoRoot = (() => {
    try {
      return execFileSync('git', ['rev-parse', '--show-toplevel'], { encoding: 'utf8' }).trim()
    } catch {
      return process.cwd()
    }
  })()
  // PII_NAMES_FILE 讓測試指定假名單，不必動開發機上的真名單。
  const file = process.env.PII_NAMES_FILE || path.join(repoRoot, NAME_DICT_FILE)
  if (!existsSync(file)) {
    nameDictCache = { names: [], available: false }
    return nameDictCache
  }
  const names = readFileSync(file, 'utf8')
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith('#'))
    // 一個字的「名字」比對起來必然滿地誤判，直接不收
    .filter((l) => l.length >= 2)
  nameDictCache = { names: [...new Set(names)], available: true }
  return nameDictCache
}

// 字典命中：直接找子字串。中文沒有詞邊界，\b 在這裡無效。
function findNameHits(text) {
  const { names } = loadNameDictionary()
  const hits = []
  for (const name of names) {
    if (text.includes(name)) hits.push(name)
  }
  return hits
}

const PATTERNS = [
  {
    key: 'tw_id',
    label: '台灣身分證/居留證字號',
    regex: /\b[A-Z][1289]\d{8}\b/g,
    validate: (m) => isValidTwId(m),
  },
  {
    key: 'phone_mobile',
    label: '手機號碼',
    regex: /\b09\d{2}[-\s]\d{3}[-\s]?\d{3}\b|\b09\d{8}\b/g,
  },
  {
    key: 'phone_landline',
    label: '市話（含區碼）',
    regex: /\(0[2-9]\)[-\s]?\d{3,4}[-\s]?\d{3,4}\b|\b0[2-9][-\s]\d{3,4}[-\s]\d{3,4}\b/g,
  },
  {
    key: 'email',
    label: 'Email',
    regex: /\b[\w.+-]+@[\w-]+\.[\w.-]+\b/g,
    exclude: (m, ctx) => isSafeEmail(m) || isDsnCredential(m, ctx),
  },
  {
    key: 'address',
    label: '具體門牌地址',
    regex: /[一-龥]{2,6}(?:路|街|大道|巷|弄)[一-龥0-9]{0,12}\d+號/g,
  },
]

function mask(s) {
  if (s.length <= 4) return '*'.repeat(s.length)
  return s.slice(0, 2) + '*'.repeat(s.length - 4) + s.slice(-2)
}

// 人名要單獨處理：中文姓名多為 2~3 字，走 mask() 會整個變成 `***`，
// 使用者看不出命中的是哪一個，也就無從判斷該改哪一句。
// 留首字（姓）足以定位，又不完整揭露。
function maskName(s) {
  return s.slice(0, 1) + '*'.repeat(Math.max(s.length - 1, 1))
}

function scanLine(text) {
  const hits = []
  for (const p of PATTERNS) {
    p.regex.lastIndex = 0
    let m
    while ((m = p.regex.exec(text))) {
      const matched = m[0]
      if (p.validate && !p.validate(matched)) continue
      // 傳入整行與 match 起點：exclude 需要上下文才能分辨「URL 裡的 host」與
      // 「獨立出現的 user@ip」——只看 matched 字串兩者長得一模一樣。
      if (p.exclude && p.exclude(matched, { text, index: m.index })) continue
      hits.push({ key: p.key, label: p.label, matched })
    }
  }
  for (const name of findNameHits(text)) {
    hits.push({ key: 'person_name', label: '系統內真實人名', matched: name })
  }
  return hits
}

function git(argv) {
  return execFileSync('git', argv, { encoding: 'utf8', maxBuffer: 1024 * 1024 * 200 })
}

// 解析 `git diff -U0` 輸出，只取新增（+）的行，附帶新檔行號。
// 只在緊接在 `--- ` 之後才把 `+++ ` 視為檔案標頭——否則新增內容若本身以
// `++ ` 開頭（diff 呈現為 `+++ ...`）會被誤判成標頭而跳過掃描，等於留了個繞過口。
function parseAddedLines(diffText) {
  const results = []
  let currentFile = null
  let newLineNum = null
  let sawOldHeader = false
  for (const line of diffText.split('\n')) {
    if (line.startsWith('--- ')) {
      sawOldHeader = true
      continue
    }
    if (sawOldHeader && line.startsWith('+++ ')) {
      sawOldHeader = false
      const p = line.slice(4).trim()
      currentFile = p === '/dev/null' ? null : p.replace(/^b\//, '')
      newLineNum = null
      continue
    }
    sawOldHeader = false
    if (line.startsWith('@@')) {
      const m = /\+(\d+)/.exec(line)
      newLineNum = m ? parseInt(m[1], 10) : null
      continue
    }
    if (!currentFile || newLineNum === null) continue
    if (line.startsWith('+')) {
      results.push({ file: currentFile, line: newLineNum, text: line.slice(1) })
      newLineNum++
    }
    // '-' 開頭的移除行不佔新檔行號，其餘（-U0 下理論上不會有 context 行）忽略
  }
  return results
}

// 掃一行，超過 `MAX_LINE_SCAN_CHARS` 時的處理分兩種。
//
// 🔴 **阻擋模式（--commit-msg / --push）不得默默截斷**（CodeRabbit #24 指出）。
// 原本一律 `slice(0, MAX_LINE_SCAN_CHARS)`，於是第 200,000 個字元之後的個資
// 一律看不見，而檢查照樣印「通過」——這是最糟的失敗方式：
// 有一道閘、閘說沒事、其實根本沒看。
//
// 但也不能改成「掃完整行」就算了：這個上限存在的理由是把 regex 的執行時間
// 綁住（`PATTERNS` 裡有多條 regex，遇到病態長行可能極慢）。拿掉上限＝
// 把「漏掉個資」換成「hook 掛住不動」，同樣是壞的。
//
// 折衷：**阻擋模式下，超長行本身就是一條 finding**（fail closed）。
// 正常的 commit message 與程式碼不會有 20 萬字的單行；真的遇到，
// 讓人自己看一眼比賭它乾淨好。`--full`（僅稽核、不阻擋）維持截斷，
// 因為那裡的目的是掃全庫、不該被單一怪檔卡住。
function scanLineBounded(text, { blocking }) {
  if (text.length <= MAX_LINE_SCAN_CHARS) return scanLine(text)
  if (!blocking) return scanLine(text.slice(0, MAX_LINE_SCAN_CHARS))
  return [
    {
      key: 'oversized_line',
      // ⚠️ 長度要放在 label，不能放 matched：report() 會遮蔽 matched（那是為了
      // 不把個資回顯到終端機／CI log），放進去會被打成一整排星號，
      // 看的人得不到「這行到底多長」這個唯一有用的資訊。
      label: `單行 ${text.length} 字元，超過 ${MAX_LINE_SCAN_CHARS} 上限，無法完整掃描`,
      // matched 只放一個不含內容的佔位——這一行的實際內容不該回顯，
      // 它超長的原因很可能正是塞了一大坨東西進去。
      matched: `<${text.length} chars>`,
    },
    // 前段仍照掃——超長本身要擋，但前段若有具體命中，一併報出來比較好處理
    ...scanLine(text.slice(0, MAX_LINE_SCAN_CHARS)),
  ]
}

function findingsFromAddedLines(addedLines) {
  const findings = []
  for (const { file, line, text } of addedLines) {
    if (shouldSkipPath(file)) continue
    const hits = scanLineBounded(text, { blocking: true })
    if (hits.length) findings.push({ file, line, hits })
  }
  return findings
}

// 掃一段 commit message。回傳與 findingsFromAddedLines 相同形狀的 findings，
// 讓 report() 不必分辨來源。
//
// ⚠️ **每一行都掃，包括 `#` 開頭的行。**
//
// 直覺會想跳過 `#`——「那是 git 自動加的說明，不會進最終 message」。這個假設錯兩次：
//
//   1. 對 `--push` 掃的**已提交** commit，`#` 開頭的行就是訊息的真實內容，
//      跳過等於開一個後門：`git commit -m $'fix: x\n\n# <個資>'` 直接繞過。
//   2. 對 commit-msg hook，拿到的是 **git cleanup 之前**的緩衝內容，
//      而 cleanup mode 為 `whitespace` / `scissors` / `verbatim` 時
//      `#` 行會原封不動留在最終 message 裡。hook 無從得知會用哪個 mode。
//
// 代價是 commit-msg 階段會掃到 git 自己寫的說明行（"On branch ..."、
// "Changes to be committed:" 那些）。那些行只含分支名與檔名，命中個資樣式的
// 機會極低，遠低於漏掉真個資的代價。
//（2026-08-25 CodeRabbit 於 PR #24 指出第 2 點，第 1 點是連帶。）
function findingsFromMessage(message, label) {
  const findings = []
  const lines = message.split('\n')
  for (let i = 0; i < lines.length; i++) {
    const hits = scanLineBounded(lines[i], { blocking: true })
    if (hits.length) findings.push({ file: label, line: i + 1, hits })
  }
  return findings
}

function report(findings, { blocking }) {
  if (!findings.length) {
    if (blocking) {
      const { available } = loadNameDictionary()
      console.log(
        available
          ? '[pii-scan] 未發現疑似個資，通過。'
          : `[pii-scan] 未發現疑似個資，通過。（⚠️ 找不到 ${NAME_DICT_FILE}，人名比對未啟用）`
      )
    }
    return
  }
  const hitCount = findings.reduce((n, f) => n + f.hits.length, 0)
  console.error(`\n[pii-scan] 發現 ${hitCount} 處疑似個資（分佈在 ${findings.length} 行）：\n`)
  for (const f of findings) {
    for (const h of f.hits) {
      const shown = h.key === 'person_name' ? maskName(h.matched) : mask(h.matched)
      console.error(`  ${f.file}:${f.line}  [${h.label}]  ${shown}`)
    }
  }
  if (blocking) {
    console.error(`
這些內容符合台灣個資格式（身分證字號／電話／Email／門牌地址／系統內真實人名），
已阻擋本次操作。
- 若確實是真實個資 → 從變更中移除該內容（改用去識別化的假資料）再重新 commit/push。
- 命中「系統內真實人名」時，**不要只是改寫這一句**：想清楚為什麼需要寫出誰是誰。
  多數情況只要描述性質就夠（「多數現任 SD 沒有結案權限」勝過逐一列名冊），
  真的需要對照到人的細節請放私有 docs repo。
- 若確定是誤判（測試假資料、範例字串等）→ 可用 \`--no-verify\` 略過這次檢查
  （git commit --no-verify / git push --no-verify），但請先確認真的是誤判。

⚠️ commit message 一旦推出去就收不回來：force-push 只移動 branch ref，
   commit 物件仍可用 SHA 直接存取，要清除得請 GitHub Support 執行 GC。
`)
  }
}

function cmdStaged() {
  // --no-renames：rename+改內容時強制拆成 delete+add，內容一定會落在可掃的一側
  // --diff-filter=ACMR：R 是防禦性保留（例如未來拿掉 --no-renames），非主要防線
  let diff
  try {
    diff = git(['diff', '--cached', '-U0', '--no-color', '--no-renames', '--diff-filter=ACMR'])
  } catch (err) {
    console.error(`[pii-scan] 無法取得 staged diff，為安全起見擋下：${err.message}`)
    process.exit(1)
  }
  const findings = findingsFromAddedLines(parseAddedLines(diff))
  report(findings, { blocking: true })
  process.exit(findings.length ? 1 : 0)
}

// commit-msg hook：git 把訊息寫在一個暫存檔，路徑當參數傳進來。
// 這一關擋的是「訊息還沒進 commit 物件」的最後時機——過了就只能 rewrite 歷史。
function cmdCommitMsg() {
  const file = process.argv[3]
  if (!file) {
    console.error('[pii-scan] --commit-msg 需要訊息檔路徑，為安全起見擋下。')
    process.exit(1)
  }
  let message
  try {
    // ⚠️ **先讀成 Buffer，再依 `i18n.commitEncoding` 解碼**
    // （CodeRabbit #24 第 5 輪指出，2026-08-27）。
    //
    // 原本寫 `readFileSync(file, 'utf8')`。git 允許 commit message 用
    // `i18n.commitEncoding` 指定的編碼（本專案是 zh-TW，Big5 完全可能被設）。
    // 用 UTF-8 硬讀非 UTF-8 的位元組，Node 會**靜默**把它們換成 U+FFFD，
    // 於是人名在比對之前就已經不見了——掃描器回報「乾淨」，而它根本沒讀到內容。
    //
    // 這是「工具回報通過，但它檢查的不是你以為的東西」那一類，
    // 而且方向最糟：**資安掃描器的假陰性**。
    message = decodeCommitMessage(readFileSync(file))
  } catch (err) {
    console.error(`[pii-scan] 讀不到 commit message 檔（${file}），為安全起見擋下：${err.message}`)
    process.exit(1)
  }
  const findings = findingsFromMessage(message, 'COMMIT_MSG')
  report(findings, { blocking: true })
  process.exit(findings.length ? 1 : 0)
}

async function readStdin() {
  const chunks = []
  for await (const chunk of process.stdin) chunks.push(chunk)
  return Buffer.concat(chunks).toString('utf8')
}

// 這次 push 要掃的 commit 集合，以 rev-list／log 的 revision 參數表示。
//
// 🔴 2026-12：原本直接用 `base..localOid`，而 base 是「目的 ref 的現值」。
// 把遠端 main 合進 PR 分支之後，整批 main 的 commit 都落在這個範圍裡被重掃，
// 於是 GitHub squash merge 自動加的 `Co-authored-by:` trailer（帶公司網域
// email）每次合 main 都把 push 擋下來。那些 commit 早就在遠端上
// （物件可用 SHA 直接存取），擋下這次 push 阻止不了任何外洩，
// 只會逼人用 --no-verify 把整個掃描器關掉——與本檔其他取捨同一條判準。
//
// 修的是「範圍」而不是「樣式」：排除任何已可從該 remote 的 remote-tracking ref
// 到達的 commit。**刻意不把專案網域加進 SAFE_EMAIL_DOMAINS**，那會讓真正寫在
// 新內容裡的同仁 email 一起被放過，是放寬偵測；這裡只是不再重掃已推上去的東西。
//
// `^base` 仍然保留：remote-tracking ref 可能是舊的（別人剛推了新 commit），
// 而 base 是 git 這次給的目的 ref 現值，兩者取聯集才完整。
//
// remote 參數可能是 URL（匿名 push，例如 `git push https://... HEAD:main`），
// 那時 `--remotes=<url>` 比對不到任何 ref，等於不排除、退回修正前的行為
// ——偏嚴，不會漏掃。
function pushRevArgs(localOid, base, remote) {
  return [localOid, `^${base}`, '--not', `--remotes=${remote}`]
}

// 找不到可信 base 回傳 null，交由呼叫端 fail-closed（不可靜默放行 push）
function resolveBase(localOid, remoteOid, remote) {
  const ZERO = '0'.repeat(40)
  if (remoteOid && remoteOid !== ZERO) return remoteOid
  try {
    const ref = git(['symbolic-ref', '-q', `refs/remotes/${remote}/HEAD`]).trim()
    if (ref) {
      const base = git(['merge-base', localOid, ref]).trim()
      if (base) return base
    }
  } catch {
    // remote 沒有已知的預設分支（例如剛加的 remote 還沒 fetch 過）
  }
  return null
}

async function cmdPush() {
  const remote = process.argv[3] || 'origin'
  const stdin = await readStdin()
  const ZERO = '0'.repeat(40)
  let allFindings = []
  const blockers = []
  for (const line of stdin.split('\n')) {
    const parts = line.trim().split(/\s+/)
    if (parts.length < 4) continue
    const [, localOid, , remoteOid] = parts
    if (localOid === ZERO) continue // 刪除 ref，不需掃描
    if (!OID_RE.test(localOid) || (remoteOid !== ZERO && !OID_RE.test(remoteOid))) {
      blockers.push(`ref 資訊格式異常，無法安全解析，為安全起見擋下：${line}`)
      continue
    }
    const base = resolveBase(localOid, remoteOid, remote)
    if (base === null) {
      blockers.push(`${localOid.slice(0, 8)} 無法推導掃描起點（remote "${remote}" 沒有已知的預設分支），為安全起見擋下。確認乾淨後可用 --no-verify 略過，或先跑 \`pnpm run scan:pii\` 全庫確認。`)
      continue
    }
    const revArgs = pushRevArgs(localOid, base, remote)
    let commitCount
    try {
      commitCount = parseInt(git(['rev-list', '--count', ...revArgs]).trim(), 10)
    } catch {
      blockers.push(`${base.slice(0, 8)}..${localOid.slice(0, 8)} 無法計算 commit range，為安全起見擋下。`)
      continue
    }
    if (commitCount > 500) {
      blockers.push(`${base.slice(0, 8)}..${localOid.slice(0, 8)} 共 ${commitCount} 個 commit，範圍過大無法即時全掃，為安全起見擋下。確認乾淨後可用 --no-verify 略過，或先跑 \`pnpm run scan:pii\` 全庫確認。`)
      continue
    }
    let diff
    try {
      // 逐個 commit 取 patch，而不是 `base..localOid` 的整段 tree diff：
      // 整段 diff 沒辦法表達「扣掉已經在遠端的 commit」——合入 main 之後，
      // main 的檔案內容會整批以新增行的形式重新出現在裡面。
      //
      // `--format=`：只要 patch 不要 message（message 由下面單獨取）。混在一起
      //   會讓 parseAddedLines 把訊息行當成 diff 標頭解析。
      // `--cc`：merge commit 預設不輸出 patch，加上它才看得到「合併當下才出現、
      //   兩個 parent 都沒有」的內容（evil merge）。那一塊原本整段 diff 有涵蓋，
      //   縮範圍時不能弄丟。組合 diff 裡這種行以 `++` 開頭，照樣被當新增行掃到；
      //   只來自某一個 parent 的行是 ` +`，不以 `+` 起頭，正好不重複掃。
      diff = git([
        'log', '--format=', '-p', '-U0', '--no-color', '--no-renames', '--diff-filter=ACMR', '--cc',
        ...revArgs,
      ])
    } catch {
      blockers.push(`${base.slice(0, 8)}..${localOid.slice(0, 8)} 無法取得 diff，為安全起見擋下。`)
      continue
    }
    allFindings = allFindings.concat(findingsFromAddedLines(parseAddedLines(diff)))

    // ⚠️ commit message 也要掃，而且**不能只靠 commit-msg hook**：
    // amend / rebase / cherry-pick / `commit --no-verify` 產生的訊息都可能沒經過那一關，
    // 從別處 fetch 進來再 push 的更是完全沒經過。push 是離開本機的最後一道關卡。
    let messages
    try {
      // %x00 當分隔符：commit message 本身可能含任何可見字元，用不可見的 NUL 才安全
      //
      // 🔴 `--encoding=UTF-8` 不可省（CodeRabbit #24 指出，2026-08-26 實測重現）。
      // git 會把 commit message 重新編碼成 `i18n.logOutputEncoding` 指定的編碼，
      // 而 `git()` 一律以 UTF-8 解碼 stdout。兩者不一致時整段訊息變亂碼，
      // 人名比對一個都對不上，掃描器照樣印「通過」。
      //
      // 實測（同一則含中文姓名的 commit）：
      //   logOutputEncoding=Big5   → 掃不到（"chore: ï¿½ï¿½..."）
      //   logOutputEncoding=GBK    → 掃不到
      //   logOutputEncoding=UTF-16 → 掃不到
      //   三者加上 --encoding=UTF-8 → 都掃得到
      //
      // ⚠️ 用 ISO-8859-1 測**測不出這個 bug**：中文轉不過去、iconv 失敗，
      // 而 git 在 iconv 失敗時原封不動輸出原始位元組，於是恰好是安全的。
      // 會出事的是「轉得過去」的編碼——對台灣的專案來說 Big5 正是最可能被設的那個。
      messages = git(['log', '--encoding=UTF-8', '--format=%H%x00%B%x00', ...revArgs])
    } catch {
      blockers.push(`${base.slice(0, 8)}..${localOid.slice(0, 8)} 無法取得 commit message，為安全起見擋下。`)
      continue
    }
    const msgParts = messages.split('\0')
    for (let i = 0; i + 1 < msgParts.length; i += 2) {
      const sha = msgParts[i].trim()
      if (!sha) continue
      allFindings = allFindings.concat(
        findingsFromMessage(msgParts[i + 1], `commit ${sha.slice(0, 8)} 的 message`)
      )
    }
  }
  report(allFindings, { blocking: true })
  for (const b of blockers) console.error(`[pii-scan] ${b}`)
  process.exit(allFindings.length || blockers.length ? 1 : 0)
}

function cmdFull() {
  const files = git(['ls-files']).split('\n').filter(Boolean)
  const findings = []
  for (const file of files) {
    if (shouldSkipPath(file)) continue
    let stat
    try {
      stat = readFileSync(file)
    } catch {
      continue
    }
    if (stat.length > MAX_FULL_SCAN_BYTES) continue
    if (stat.includes(0)) continue // 二進位檔（含 null byte）跳過
    const text = stat.toString('utf8')
    const lines = text.split('\n')
    for (let i = 0; i < lines.length; i++) {
      // --full 是全庫稽核、不阻擋，超長行維持截斷（見 scanLineBounded 的說明）
      const hits = scanLineBounded(lines[i], { blocking: false })
      if (hits.length) findings.push({ file, line: i + 1, hits })
    }
  }
  report(findings, { blocking: false })
  console.log(`\n[pii-scan --full] 掃描 ${files.length} 個 tracked 檔案，命中 ${findings.length} 處（此模式僅回報，不阻擋）。`)
  // ⚠️ --full 是拿來做全庫稽核的，「掃完 0 命中」很容易被讀成「全庫乾淨」。
  // 少了名單檔時人名那個維度根本沒跑，不講的話稽核結論就是錯的。
  // report() 的提示只在 blocking 模式印（那裡是給 commit/push 看的），
  // 所以這裡要自己補一次。（CodeRabbit 於 PR #24 指出。）
  if (!loadNameDictionary().available) {
    console.log(
      `⚠️ 找不到 ${NAME_DICT_FILE} — **人名比對未啟用**，本次結果不涵蓋該維度。\n` +
        `   要納入請先跑 \`pnpm run pii:names\` 產生名單後重掃。`
    )
  }
  process.exit(0)
}

const mode = process.argv[2]
if (mode === '--staged') cmdStaged()
else if (mode === '--commit-msg') cmdCommitMsg()
else if (mode === '--push') cmdPush()
else if (mode === '--full') cmdFull()
else {
  console.error(
    '用法：node scripts/pii-scan.mjs --staged | --commit-msg <檔> | --push <remote> <url> | --full'
  )
  process.exit(2)
}
