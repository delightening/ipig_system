//! 犧牲補登的 I/O：讀 CSV、查候選、逐隻補登、輸出報告。
//!
//! 本檔沒有任何會改 animals / animal_sacrifices 的裸 SQL；寫入只經
//! `AnimalService::update`（補 IACUC）與 `AnimalMedicalService::upsert_sacrifice`。
//! 唯一的直接寫入是補登後對 `pens.current_count` 的重算（見 repository）。
//! 報告含耳號等營運資料：只印到 stdout，請勿存進 repo。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::str::FromStr;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use super::super::AnimalService;
use super::plan::{decide, mark_duplicate_animals, Decision, LegacySacRow};
use crate::{
    middleware::{ActorContext, CurrentUser},
    models::{CreateSacrificeRequest, UpdateAnimalRequest},
    repositories::sacrifice_backfill::SacrificeBackfillRepository,
    services::{
        access::{AnimalWrite, Scoped},
        AnimalMedicalService,
    },
    AppError, Result,
};

fn opt(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// 旗標欄只接受 `0`、`1` 或空白（空白視為 0）。其他寫法（TRUE、yes、1.0…）一律拒收：
/// 這兩欄會永久寫進犧牲紀錄，認錯格式比靜默當成 0 安全。
fn flag(s: &str, what: &str, line: usize) -> Result<bool> {
    match s.trim() {
        "" | "0" => Ok(false),
        "1" => Ok(true),
        other => Err(AppError::BadRequest(format!(
            "CSV 第 {line} 筆 {what} 只接受 0、1 或空白，收到「{other}」"
        ))),
    }
}

/// 解析輸入 CSV。欄位：ear, legacy_id, birth, iacuc, sac_date, zoletil, electro, bleed,
/// other, sampling, sampling_other, blood_ml（日期 YYYY-MM-DD；electro/bleed 為 0/1）。
pub fn read_legacy_csv<R: std::io::Read>(reader: R) -> Result<Vec<LegacySacRow>> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(reader);
    let headers = rdr
        .headers()
        .map_err(|e| AppError::BadRequest(format!("讀取 CSV 標頭失敗：{e}")))?
        .clone();
    let idx = |name: &str| {
        headers
            .iter()
            .position(|h| {
                h.trim_start_matches('\u{feff}')
                    .trim()
                    .eq_ignore_ascii_case(name)
            })
            .ok_or_else(|| AppError::BadRequest(format!("CSV 缺少 `{name}` 欄")))
    };
    let (i_ear, i_lid, i_birth, i_iacuc) =
        (idx("ear")?, idx("legacy_id")?, idx("birth")?, idx("iacuc")?);
    let (i_sac, i_zol, i_el, i_bl) = (
        idx("sac_date")?,
        idx("zoletil")?,
        idx("electro")?,
        idx("bleed")?,
    );
    let (i_oth, i_smp, i_smo, i_blood) = (
        idx("other")?,
        idx("sampling")?,
        idx("sampling_other")?,
        idx("blood_ml")?,
    );

    let date = |s: &str, what: &str, line: usize| -> Result<Option<NaiveDate>> {
        match opt(s) {
            None => Ok(None),
            Some(t) => NaiveDate::parse_from_str(&t, "%Y-%m-%d")
                .map(Some)
                .map_err(|e| {
                    AppError::BadRequest(format!("CSV 第 {line} 筆 {what} 日期無法解析：{e}"))
                }),
        }
    };

    let mut rows = Vec::new();
    for (n, rec) in rdr.records().enumerate() {
        let line = n + 1;
        let rec =
            rec.map_err(|e| AppError::BadRequest(format!("CSV 第 {line} 筆解析失敗：{e}")))?;
        let get = |i: usize| rec.get(i).unwrap_or_default();
        // 只略過「整列皆空」的列（試算表尾端常見）。不能只看耳號：有犧牲資料卻漏填耳號的列
        // 若被靜默丟掉，不會出現在報告的「待人工」，操作者會誤以為整份 CSV 都評估過。
        if rec.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        // 欄位數必須等於標頭：備註欄若有沒加引號的逗號會讓後面欄位整體位移，
        // 位移後的資料不一定被日期／數字檢查擋下，卻會永久寫進犧牲紀錄。
        if rec.len() != headers.len() {
            return Err(AppError::BadRequest(format!(
                "CSV 第 {line} 筆欄位數 {} 與標頭 {} 不符（含逗號的欄位需加引號）",
                rec.len(),
                headers.len()
            )));
        }
        if get(i_ear).trim().is_empty() {
            return Err(AppError::BadRequest(format!(
                "CSV 第 {line} 筆缺 ear（有資料但耳號為空）"
            )));
        }
        let birth = date(get(i_birth), "birth", line)?
            .ok_or_else(|| AppError::BadRequest(format!("CSV 第 {line} 筆缺 birth")))?;
        let blood_ml = match opt(get(i_blood)) {
            None => None,
            Some(t) => Some(Decimal::from_str(&t).map_err(|e| {
                AppError::BadRequest(format!("CSV 第 {line} 筆 blood_ml 不是數字：{e}"))
            })?),
        };
        rows.push(LegacySacRow {
            ear: get(i_ear).trim().to_string(),
            legacy_id: get(i_lid).trim().to_string(),
            birth,
            iacuc: opt(get(i_iacuc)),
            sac_date: date(get(i_sac), "sac_date", line)?,
            zoletil: opt(get(i_zol)),
            electro: flag(get(i_el), "electro", line)?,
            bleed: flag(get(i_bl), "bleed", line)?,
            other: opt(get(i_oth)),
            sampling: opt(get(i_smp)),
            sampling_other: opt(get(i_smo)),
            blood_ml,
        });
    }
    Ok(rows)
}

/// 以 email 找啟用中的使用者，並載入其**真實**角色（授權檢查要用，不偽造）。
pub async fn load_actor(pool: &PgPool, email: &str) -> Result<ActorContext> {
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email) = lower($1) AND is_active = true LIMIT 1",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("找不到啟用中的 actor：{email}")))?;
    let roles = SacrificeBackfillRepository::user_role_codes(pool, id).await?;
    Ok(ActorContext::User(CurrentUser {
        id,
        email: email.to_string(),
        roles,
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    }))
}

pub struct Evaluated {
    pub row: LegacySacRow,
    pub decision: Decision,
}

/// 逐筆查候選並判斷（唯讀）。
pub async fn evaluate(pool: &PgPool, rows: Vec<LegacySacRow>) -> Result<Vec<Evaluated>> {
    let mut decisions = Vec::with_capacity(rows.len());
    for row in &rows {
        let cands = SacrificeBackfillRepository::find_candidates(pool, &row.ear, row.birth).await?;
        decisions.push(decide(row, &cands));
    }
    // 多列對到同一隻動物時，全部改交人工（預測與 apply 才不會把同一隻算兩次）
    mark_duplicate_animals(&mut decisions);
    Ok(rows
        .into_iter()
        .zip(decisions)
        .map(|(row, decision)| Evaluated { row, decision })
        .collect())
}

#[derive(Debug, Clone)]
pub enum RowOutcome {
    Done,
    Skipped,
    Failed(String),
}

fn sacrifice_request(row: &LegacySacRow) -> CreateSacrificeRequest {
    CreateSacrificeRequest {
        sacrifice_date: row.sac_date,
        zoletil_dose: row.zoletil.clone(),
        method_electrocution: row.electro,
        method_bloodletting: row.bleed,
        method_other: row.other.clone(),
        sampling: row.sampling.clone(),
        sampling_other: row.sampling_other.clone(),
        blood_volume_ml: row.blood_ml,
        confirmed_sacrifice: true,
        // 歷史補登不代簽；由當時負責人自行在畫面補簽
        signature: None,
    }
}

async fn apply_one(
    pool: &PgPool,
    actor: &ActorContext,
    row: &LegacySacRow,
    animal_id: Uuid,
    version: i32,
    pen_id: Option<Uuid>,
    set_iacuc: Option<&String>,
) -> Result<()> {
    // 授權必須在任何寫入之前：`AnimalService::update` 本身只確認有登入者、不驗動物存取，
    // 若先補 IACUC 再授權，沒有權限的操作者會在 IACUC 已被改動之後才被拒絕。
    let user = actor.require_user()?;
    let scope = Scoped::<AnimalWrite>::authorize(pool, user, animal_id).await?;
    if let Some(iacuc) = set_iacuc {
        let req = UpdateAnimalRequest {
            iacuc_no: Some(iacuc.clone()),
            version: Some(version),
            ..Default::default()
        };
        AnimalService::update_from_history(pool, actor, animal_id, &req).await?;
    }
    AnimalMedicalService::upsert_sacrifice(pool, actor, scope, &sacrifice_request(row)).await?;
    if let Some(pid) = pen_id {
        SacrificeBackfillRepository::recount_pen(pool, pid).await?;
    }
    Ok(())
}

/// 已補登的列：授權後重算欄位的目前頭數。
///
/// 犧牲紀錄 commit 之後、`recount_pen` 之前若失敗，欄位快取會停在過期值，而該動物
/// 重跑時已是 euthanized、被判成 `AlreadyDone` 而略過，快取永遠不會被修。
/// 重算是整欄位的重新統計，重複執行不會累加（冪等）。
/// 授權仍在任何寫入之前（同 `apply_one`）：`recount_pen` 本身不驗操作者。
async fn recount_already_done(
    pool: &PgPool,
    actor: &ActorContext,
    animal_id: Uuid,
    pen_id: Uuid,
) -> Result<()> {
    let user = actor.require_user()?;
    let _scope = Scoped::<AnimalWrite>::authorize(pool, user, animal_id).await?;
    SacrificeBackfillRepository::recount_pen(pool, pen_id).await
}

/// 逐隻補登；單隻失敗不中止。IACUC 補寫與犧牲補登是兩個交易，
/// 若中途失敗，重跑即可（IACUC 已補上、判斷仍為 Ready，冪等）。
/// 已補登但欄位快取可能過期的列（`AlreadyDone` 帶 `pen_id`），重跑時會在授權後重算。
pub async fn apply(pool: &PgPool, actor: &ActorContext, items: &[Evaluated]) -> Vec<RowOutcome> {
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let r = match &it.decision {
            Decision::Ready {
                animal_id,
                version,
                pen_id,
                set_iacuc,
                ..
            } => {
                match apply_one(
                    pool,
                    actor,
                    &it.row,
                    *animal_id,
                    *version,
                    *pen_id,
                    set_iacuc.as_ref(),
                )
                .await
                {
                    Ok(()) => RowOutcome::Done,
                    Err(e) => RowOutcome::Failed(e.to_string()),
                }
            }
            Decision::AlreadyDone {
                animal_id,
                pen_id: Some(pid),
            } => match recount_already_done(pool, actor, *animal_id, *pid).await {
                Ok(()) => RowOutcome::Skipped,
                Err(e) => RowOutcome::Failed(e.to_string()),
            },
            Decision::AlreadyDone { pen_id: None, .. } | Decision::Manual(_) => RowOutcome::Skipped,
        };
        out.push(r);
    }
    out
}

/// 對帳報告要涵蓋的欄位：`apply` 會寫入或重算 `pens.current_count` 的那些欄（去重、排序）。
///
/// - `Ready`：補登後該動物離場，欄位頭數會變。
/// - `AlreadyDone`：重跑時會（授權後）重算欄位，修復上一輪在重算前失敗而過期的快取。
///   若不納入，這個修復在 dry-run 的預測與 apply 的改前／改後對帳都看不到，
///   操作者無從得知有欄位的快取被修正過。
///
/// 回傳排序過的清單，讓報告的欄位順序穩定、可比對。
pub fn affected_pen_ids(items: &[Evaluated]) -> Vec<Uuid> {
    let pens: BTreeSet<Uuid> = items
        .iter()
        .filter_map(|it| match &it.decision {
            Decision::Ready { pen_id, .. } | Decision::AlreadyDone { pen_id, .. } => *pen_id,
            Decision::Manual(_) => None,
        })
        .collect();
    pens.into_iter().collect()
}

/// 報告：每隻一行 + 彙總。`outcomes` 為 `None` 表示 dry-run。
pub fn render_report(items: &[Evaluated], outcomes: Option<&[RowOutcome]>) -> String {
    let mut s = String::new();
    let (mut ready, mut done, mut manual) = (0, 0, 0);
    let _ = writeln!(s, "耳號 | 舊#id | 結論 | 說明");
    for (i, it) in items.iter().enumerate() {
        let (verdict, note) = match &it.decision {
            Decision::Ready {
                from_status,
                set_iacuc,
                ..
            } => {
                ready += 1;
                let iacuc = set_iacuc
                    .as_deref()
                    .map_or("IACUC 不動".to_string(), |v| format!("先補 IACUC={v}"));
                (
                    "可補登".to_string(),
                    format!(
                        "{from_status}→euthanized；犧牲日 {}；{iacuc}",
                        it.row.sac_date.map_or("-".to_string(), |d| d.to_string())
                    ),
                )
            }
            Decision::AlreadyDone { .. } => {
                done += 1;
                (
                    "已完成".to_string(),
                    "已有犧牲紀錄且為 euthanized".to_string(),
                )
            }
            Decision::Manual(why) => {
                manual += 1;
                ("待人工".to_string(), why.clone())
            }
        };
        let result = match outcomes.and_then(|o| o.get(i)) {
            Some(RowOutcome::Done) => "；執行：成功".to_string(),
            Some(RowOutcome::Failed(e)) => format!("；執行：失敗 {e}"),
            _ => String::new(),
        };
        let _ = writeln!(
            s,
            "{} | {} | {} | {}{}",
            it.row.ear, it.row.legacy_id, verdict, note, result
        );
    }
    let _ = writeln!(
        s,
        "\n彙總：可補登 {ready}／已完成 {done}／待人工 {manual}／共 {}",
        items.len()
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parses_quoted_commas_blanks_and_bom() {
        let data = "\u{feff}ear,legacy_id,birth,iacuc,sac_date,zoletil,electro,bleed,other,sampling,sampling_other,blood_ml\n\
                    AAA,10,2025-01-01,PIG-1,2026-01-02,4,0,1,KCl,\"心, 脾\",,\n\
                    BBB,11,2025-02-02,,,,0,0,,,,12.5\n";
        let rows = read_legacy_csv(data.as_bytes()).expect("parse");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].sampling.as_deref(), Some("心, 脾"));
        assert!(rows[0].bleed && !rows[0].electro);
        assert_eq!(rows[1].iacuc, None);
        assert_eq!(rows[1].sac_date, None);
        assert_eq!(rows[1].blood_ml, Some(Decimal::new(125, 1)));
    }

    #[test]
    fn csv_row_with_wrong_field_count_is_rejected_but_blank_rows_skip() {
        let head = "ear,legacy_id,birth,iacuc,sac_date,zoletil,electro,bleed,other,sampling,sampling_other,blood_ml\n";
        // 備註欄逗號沒加引號 → 多出一欄
        let extra = format!("{head}AAA,1,2025-01-01,P,2026-01-02,4,0,1,KCl,心, 脾,,\n");
        assert!(read_legacy_csv(extra.as_bytes()).is_err());
        // 短列
        let short = format!("{head}AAA,1,2025-01-01,P,2026-01-02\n");
        assert!(read_legacy_csv(short.as_bytes()).is_err());
        // 整列皆空的尾端空列照舊略過
        let blank = format!("{head},,,,,,,,,,,\n,\n");
        assert!(read_legacy_csv(blank.as_bytes())
            .expect("blank rows")
            .is_empty());
    }

    #[test]
    fn csv_row_with_data_but_empty_ear_is_rejected_not_dropped() {
        let head = "ear,legacy_id,birth,iacuc,sac_date,zoletil,electro,bleed,other,sampling,sampling_other,blood_ml\n";
        // 有犧牲資料、漏填耳號 → 必須報錯，不能靜默略過
        let no_ear = format!("{head},9,2025-01-01,P,2026-01-02,4,0,1,KCl,,,\n");
        let err = read_legacy_csv(no_ear.as_bytes()).expect_err("empty ear with data");
        assert!(err.to_string().contains("ear"), "{err}");
        assert!(err.to_string().contains("第 1 筆"), "{err}");
        // 僅空白的耳號同樣算空
        let blank_ear = format!("{head}  ,9,2025-01-01,P,2026-01-02,4,0,1,KCl,,,\n");
        assert!(read_legacy_csv(blank_ear.as_bytes()).is_err());
        // 好列在前、壞列在後：整份拒收並指出壞列的行號
        let mixed = format!(
            "{head}AAA,1,2025-01-01,P,2026-01-02,4,0,1,KCl,,,\n,9,2025-01-01,P,2026-01-02,4,0,1,KCl,,,\n"
        );
        let err = read_legacy_csv(mixed.as_bytes()).expect_err("second row bad");
        assert!(err.to_string().contains("第 2 筆"), "{err}");
    }

    fn sample_row() -> LegacySacRow {
        LegacySacRow {
            ear: "A1".into(),
            legacy_id: "1".into(),
            birth: NaiveDate::from_ymd_opt(2025, 1, 1).expect("date"),
            iacuc: None,
            sac_date: None,
            zoletil: None,
            electro: false,
            bleed: false,
            other: None,
            sampling: None,
            sampling_other: None,
            blood_ml: None,
        }
    }

    fn item(decision: Decision) -> Evaluated {
        Evaluated {
            row: sample_row(),
            decision,
        }
    }

    fn ready(pen_id: Option<Uuid>) -> Decision {
        Decision::Ready {
            animal_id: Uuid::nil(),
            version: 1,
            pen_id,
            set_iacuc: None,
            from_status: "in_experiment".into(),
        }
    }

    fn done(pen_id: Option<Uuid>) -> Decision {
        Decision::AlreadyDone {
            animal_id: Uuid::nil(),
            pen_id,
        }
    }

    #[test]
    fn reconciliation_pens_cover_ready_and_already_done_deduped_and_sorted() {
        let (p1, p2, p3) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let items = vec![
            item(ready(Some(p3))),
            item(done(Some(p1))),
            item(done(Some(p3))), // 與 Ready 同一欄：只算一次
            item(ready(None)),    // 沒有欄位：略過
            item(done(None)),
            item(Decision::Manual("人工".into())), // 不寫入：不算
            item(ready(Some(p2))),
        ];
        assert_eq!(affected_pen_ids(&items), vec![p1, p2, p3]);
    }

    /// 回歸：只有 AlreadyDone 指向的欄位，過去不會出現在對帳集合，修復快取的動作就看不見。
    #[test]
    fn pen_referenced_only_by_already_done_is_still_reconciled() {
        let pen = Uuid::from_u128(7);
        assert_eq!(affected_pen_ids(&[item(done(Some(pen)))]), vec![pen]);
        assert!(affected_pen_ids(&[item(Decision::Manual("x".into()))]).is_empty());
    }

    #[test]
    fn csv_non_binary_method_flags_are_rejected() {
        let head = "ear,legacy_id,birth,iacuc,sac_date,zoletil,electro,bleed,other,sampling,sampling_other,blood_ml\n";
        for bad in ["TRUE", "yes", "1.0", "Y"] {
            let data = format!("{head}AAA,1,2025-01-01,,,,{bad},0,,,,\n");
            assert!(read_legacy_csv(data.as_bytes()).is_err(), "electro={bad}");
            let data = format!("{head}AAA,1,2025-01-01,,,,0,{bad},,,,\n");
            assert!(read_legacy_csv(data.as_bytes()).is_err(), "bleed={bad}");
        }
        let ok = format!("{head}AAA,1,2025-01-01,,,, ,1,,,,\n");
        let rows = read_legacy_csv(ok.as_bytes()).expect("blank is false");
        assert!(!rows[0].electro && rows[0].bleed);
    }

    #[test]
    fn csv_bad_date_is_rejected() {
        let data = "ear,legacy_id,birth,iacuc,sac_date,zoletil,electro,bleed,other,sampling,sampling_other,blood_ml\nAAA,1,2025/01/01,,,,0,0,,,,\n";
        assert!(read_legacy_csv(data.as_bytes()).is_err());
    }
}
