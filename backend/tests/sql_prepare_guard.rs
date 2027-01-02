//! 讓資料庫本身檢查每條 SQL：取出 `backend/src/` 的 SQL，對套完 migration 的資料庫逐條 PREPARE。
//!
//! 專案用執行期的 `sqlx::query*`，表名或欄位寫錯要等到執行才會失敗。這裡不執行查詢，
//! 只請 PostgreSQL 解析，所以不需要測試資料，欄位、型別與語法錯誤都會被擋下。
//! 另外檢查 `query_as::<_, T>` 的欄位有沒有涵蓋結構 `T` 要的欄位。
//!
//! 執行時才組出來的 SQL 取不到內容：在 `sql_runtime_smoke.rs` 實跑過的算已驗證，
//! 其餘記在 `sql_unverified_baseline.json`，每檔只能減少。
//! 補完後更新清單：`UPDATE_SQL_BASELINE=1 cargo test --test sql_prepare_guard`
//!
//! 限制：`query!` 系列由編譯器檢查，不在這裡；欄位型別與 Rust 型別是否相符沒有檢查。
//! 判斷不出參數型別時 PREPARE 會失敗，請在 SQL 寫明型別（例如 `$5::date`）。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use sqlx::{AssertSqlSafe, Column, Executor, SqlSafeStr, Statement};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, ExprCall, Lit, LitStr, Macro, Token};

#[path = "common/fs_scan.rs"]
mod fs_scan;
#[path = "common/test_db.rs"]
mod test_db;

type Strings = HashMap<String, Option<String>>;

#[derive(Debug)]
struct Site {
    file: String,
    line: usize,
    func: String,
    sql: Option<String>,
    /// `query_as::<_, T>` 的 `T`
    row: Option<String>,
}

fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.parse_args::<syn::Path>()
                .is_ok_and(|p| p.is_ident("test"))
    })
}

fn macro_args(mac: &Macro) -> Option<Vec<Expr>> {
    Punctuated::<Expr, Token![,]>::parse_terminated
        .parse2(mac.tokens.clone())
        .ok()
        .map(|args| args.into_iter().collect())
}

fn last_segment(path: &syn::Path) -> String {
    path.segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default()
}

/// 可確定內容的字串：字面值、常數、`concat!`、只插常數的 `format!`。
fn resolve(expr: &Expr, names: &Strings) -> Option<String> {
    match expr {
        Expr::Lit(l) => match &l.lit {
            Lit::Str(s) => Some(s.value()),
            Lit::Int(i) => Some(i.base10_digits().to_string()),
            _ => None,
        },
        Expr::Reference(r) => resolve(&r.expr, names),
        Expr::Paren(p) => resolve(&p.expr, names),
        Expr::Path(p) => names.get(&last_segment(&p.path)).cloned().flatten(),
        Expr::MethodCall(m) if m.method == "as_str" || m.method == "to_string" => {
            resolve(&m.receiver, names)
        }
        Expr::Call(c) if matches!(&*c.func, Expr::Path(p) if last_segment(&p.path) == "AssertSqlSafe") => {
            resolve(c.args.first()?, names)
        }
        Expr::Macro(m) => resolve_macro(&m.mac, names),
        _ => None,
    }
}

fn resolve_macro(mac: &Macro, names: &Strings) -> Option<String> {
    let name = last_segment(&mac.path);
    match name.as_str() {
        "concat" => macro_args(mac)?.iter().map(|e| resolve(e, names)).collect(),
        "format" => {
            let args = macro_args(mac)?;
            fill_format(&resolve(args.first()?, &Strings::new())?, &args[1..], names)
        }
        _ => {
            // 專案自己的字串巨集：`names` 存的是「參數 => 內容」，帶入參數後再解析
            let rule = names.get(&format!("{name}!")).cloned().flatten()?;
            let (params, body) = rule.split_once("=>")?;
            let mut body = body.to_string();
            let args = macro_args(mac)?;
            for (param, arg) in params.split(',').filter(|p| !p.is_empty()).zip(args) {
                let value = syn::LitStr::new(&resolve(&arg, names)?, mac.span());
                body = body.replace(&format!("${param}"), &quote_literal(&value));
            }
            resolve(&syn::parse_str::<Expr>(&body).ok()?, names)
        }
    }
}

fn quote_literal(value: &LitStr) -> String {
    format!("{:?}", value.value())
}

fn fill_format(template: &str, args: &[Expr], names: &Strings) -> Option<String> {
    let mut positional = args.iter().filter(|a| !matches!(a, Expr::Assign(_)));
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        let end = tail.find('}')?;
        let key = &tail[1..end];
        let value = if key.is_empty() {
            resolve(positional.next()?, names)
        } else {
            let named = args.iter().find_map(|a| match a {
                Expr::Assign(a) if matches!(&*a.left, Expr::Path(p) if p.path.is_ident(key)) => {
                    Some(resolve(&a.right, names))
                }
                _ => None,
            });
            named.unwrap_or_else(|| names.get(key).cloned().flatten())
        };
        out.push_str(&value?);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// 收集具名字串。同名而內容不同時不猜，記成 `None`。
struct Names<'a> {
    known: &'a mut Strings,
}

impl Names<'_> {
    fn add(&mut self, name: String, value: Option<String>) {
        self.known
            .entry(name)
            .and_modify(|old| {
                if *old != value {
                    *old = None;
                }
            })
            .or_insert(value);
    }
}

impl<'ast> Visit<'ast> for Names<'_> {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        let value = resolve(&item.expr, self.known);
        self.add(item.ident.to_string(), value);
    }
    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        let value = resolve(&item.expr, self.known);
        self.add(item.ident.to_string(), value);
    }
    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        let Some(ident) = &item.ident else { return };
        // 只認單一規則：`($a:literal) => { … }`
        let text = item.mac.tokens.to_string().replace("$ ", "$");
        let value = text
            .trim_end_matches([';', ' '])
            .split_once("=>")
            .and_then(|(head, body)| {
                let params: Vec<_> = head
                    .trim()
                    .trim_matches(['(', ')'])
                    .split(',')
                    .filter_map(|p| p.split(':').next())
                    .map(|p| p.trim().trim_start_matches('$'))
                    .filter(|p| !p.is_empty())
                    .collect();
                let body = body
                    .trim()
                    .strip_prefix(['{', '('])?
                    .strip_suffix(['}', ')'])?;
                Some(format!("{}=>{}", params.join(","), body.trim()))
            });
        self.add(format!("{ident}!"), value);
    }
}

/// `query_as::<_, T>` 的 `T`；tuple 等沒有欄位名稱的型別回 `None`。
fn row_type(path: &syn::Path) -> Option<String> {
    let syn::PathArguments::AngleBracketed(args) = &path.segments.last()?.arguments else {
        return None;
    };
    match args.args.last()? {
        syn::GenericArgument::Type(syn::Type::Path(t)) => Some(last_segment(&t.path)),
        _ => None,
    }
}

/// 衍生 `FromRow` 的結構一定要讀到的欄位。有 `default`／`skip`／`flatten` 等特殊標記的欄位不列入；
/// 同名結構不只一個時不猜。
struct Rows(HashMap<String, Option<Vec<String>>>);

impl<'ast> Visit<'ast> for Rows {
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        let attrs = |attrs: &[Attribute], name: &str| {
            attrs
                .iter()
                .filter(|a| a.path().is_ident(name))
                .filter_map(|a| a.meta.require_list().ok().map(|l| l.tokens.to_string()))
                .collect::<Vec<_>>()
                .join(",")
        };
        let derives = attrs(&item.attrs, "derive").contains("FromRow");
        let plain = attrs(&item.attrs, "sqlx").is_empty();
        let fields = (derives && plain).then(|| {
            item.fields
                .iter()
                .filter_map(|f| {
                    let sqlx = attrs(&f.attrs, "sqlx");
                    let renamed = sqlx
                        .strip_prefix("rename = \"")
                        .and_then(|r| r.strip_suffix('"'));
                    match renamed {
                        Some(name) => Some(name.to_string()),
                        None if sqlx.is_empty() => f
                            .ident
                            .as_ref()
                            .map(|i| i.to_string().trim_start_matches("r#").to_string()),
                        None => None,
                    }
                })
                .collect()
        });
        self.0
            .entry(item.ident.to_string())
            .and_modify(|old| *old = None)
            .or_insert(fields);
    }
}

struct Sites<'a> {
    file: String,
    func: String,
    names: Strings,
    found: &'a mut Vec<Site>,
}

impl<'ast> Visit<'ast> for Sites<'_> {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !is_cfg_test(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.func = item.sig.ident.to_string();
        visit::visit_item_fn(self, item);
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.func = item.sig.ident.to_string();
        visit::visit_impl_item_fn(self, item);
    }
    fn visit_block(&mut self, block: &'ast syn::Block) {
        // 區塊內的 `let sql = "…"` 只在該區塊有效
        let outer = self.names.clone();
        for stmt in &block.stmts {
            if let syn::Stmt::Local(local) = stmt {
                let pat = match &local.pat {
                    syn::Pat::Type(t) => &*t.pat,
                    p => p,
                };
                if let syn::Pat::Ident(id) = pat {
                    let value = match (&local.init, id.mutability) {
                        (Some(init), None) => resolve(&init.expr, &self.names),
                        _ => None,
                    };
                    self.visit_local(local);
                    self.names.insert(id.ident.to_string(), value);
                    continue;
                }
            }
            self.visit_stmt(stmt);
        }
        self.names = outer;
    }
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(p) = &*call.func {
            let segs: Vec<_> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            let is_sqlx = segs.len() == 1 || segs[segs.len() - 2] == "sqlx";
            let f = segs.last().map(String::as_str).unwrap_or_default();
            if f == "new" && segs.len() > 1 && segs[segs.len() - 2] == "QueryBuilder" {
                self.found.push(Site {
                    file: self.file.clone(),
                    line: call.span().start().line,
                    func: self.func.clone(),
                    sql: None,
                    row: None,
                });
            }
            if is_sqlx && matches!(f, "query" | "query_as" | "query_scalar") && call.args.len() == 1
            {
                self.found.push(Site {
                    file: self.file.clone(),
                    line: call.span().start().line,
                    func: self.func.clone(),
                    sql: resolve(&call.args[0], &self.names),
                    row: row_type(&p.path),
                });
            }
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_macro(&mut self, mac: &'ast Macro) {
        // `tokio::try_join!(sqlx::query(…))` 這類巨集裡的呼叫也要算
        for arg in macro_args(mac).unwrap_or_default() {
            let arg: &Expr = Box::leak(Box::new(arg));
            self.visit_expr(arg);
        }
    }
}

fn production_files() -> Vec<(PathBuf, syn::File)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    fs_scan::collect_rust_files(&src, &mut paths).unwrap_or_else(|e| panic!("{e}"));
    paths.sort();
    paths
        .into_iter()
        .filter(|p| !p.ends_with("tests.rs") && !p.iter().any(|c| c == "tests"))
        .map(|p| {
            let text =
                std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let file = syn::parse_file(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (
                p.strip_prefix(&src).map(Path::to_path_buf).unwrap_or(p),
                file,
            )
        })
        .collect()
}

fn collect_sites(files: &[(PathBuf, syn::File)]) -> Vec<Site> {
    let mut global = Strings::new();
    for (_, file) in files {
        Names { known: &mut global }.visit_file(file);
    }
    let mut found = Vec::new();
    for (path, file) in files {
        // 同檔的常數優先於別檔的同名常數
        let mut local = global.clone();
        let mut own = Strings::new();
        Names { known: &mut own }.visit_file(file);
        local.extend(own.into_iter().filter(|(_, v)| v.is_some()));
        Sites {
            file: path.display().to_string(),
            func: String::new(),
            names: local,
            found: &mut found,
        }
        .visit_file(file);
    }
    found
}

/// `sql_runtime_smoke.rs` 實跑過的函式，格式為「檔案::函式」。
fn run_by_smoke_test() -> HashSet<String> {
    include_str!("sql_runtime_smoke.rs")
        .split('"')
        .filter(|s| s.contains(".rs::"))
        .map(str::to_string)
        .collect()
}

/// 執行時才組出來、取不到內容，也沒有實跑過的 SQL：每檔處數必須等於清單。
#[test]
fn unverified_sql_only_decreases() {
    let mut counts = BTreeMap::<String, usize>::new();
    let ran = run_by_smoke_test();
    let mut unknown = ran.clone();
    for site in collect_sites(&production_files()) {
        let name = format!("{}::{}", site.file, site.func);
        if site.sql.is_none() {
            unknown.remove(&name);
        }
        if site.sql.is_none() && !ran.contains(&name) {
            *counts.entry(site.file).or_default() += 1;
        }
    }
    assert!(
        unknown.is_empty(),
        "sql_runtime_smoke.rs 寫的函式已不存在，或已改成固定字串：{unknown:?}"
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sql_unverified_baseline.json");
    if std::env::var_os("UPDATE_SQL_BASELINE").is_some() {
        let text = serde_json::to_string_pretty(&counts).expect("json") + "\n";
        std::fs::write(&path, text).expect("write baseline");
    }
    let text = std::fs::read_to_string(&path).expect("read baseline");
    let baseline: BTreeMap<String, usize> = serde_json::from_str(&text).expect("parse baseline");
    assert_eq!(
        counts, baseline,
        "沒有驗證過的 SQL 數量變了：變多請改成固定字串，變少請更新清單（見檔頭）"
    );
}

#[tokio::test]
async fn every_static_sql_is_accepted_by_postgres() {
    let files = production_files();
    let mut rows = Rows(HashMap::new());
    for (_, file) in &files {
        rows.visit_file(file);
    }
    let pool = test_db::connect_disposable(1).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrate");
    let mut conn = pool.acquire().await.expect("conn");

    let (mut checked, mut rows_checked) = (0, 0);
    let mut problems = Vec::new();
    for site in collect_sites(&files) {
        let Some(sql) = site.sql else { continue };
        let at = format!("{}:{}", site.file, site.line);
        let statement = match (&mut *conn)
            .prepare(AssertSqlSafe(sql).into_sql_str())
            .await
        {
            Ok(s) => s,
            Err(e) => {
                problems.push(format!("{at} {e}"));
                continue;
            }
        };
        checked += 1;
        let wanted = site
            .row
            .and_then(|t| rows.0.get(&t).cloned().flatten().map(|f| (t, f)));
        if let Some((row, fields)) = wanted {
            rows_checked += 1;
            let columns: HashSet<&str> = statement.columns().iter().map(|c| c.name()).collect();
            let missing: Vec<_> = fields
                .iter()
                .filter(|f| !columns.contains(f.as_str()))
                .collect();
            if !missing.is_empty() {
                problems.push(format!("{at} 查詢沒有回傳 {row} 需要的欄位 {missing:?}"));
            }
        }
    }
    println!("SQL {checked} 條，其中 {rows_checked} 條核對了結構欄位");
    // 取出規則若失效會變成什麼都沒檢查卻全綠
    assert!(checked > 1_500, "只檢查到 {checked} 條 SQL");
    assert!(rows_checked > 300, "只核對到 {rows_checked} 條的結構欄位");
    assert!(
        problems.is_empty(),
        "{} 條 SQL 有問題：\n{}",
        problems.len(),
        problems.join("\n")
    );
}
