// 請假日數：週末與國定假日不算請假
//
// 勞工請假規則：請假期間內的例假、休息日、國定假日不計入請假；產假則依曆連續計算。

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate, Weekday};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{error::AppError, services::holiday, Result};

use super::HrService;

/// 一次最多查詢的天數（涵蓋跨年度的長假，同時避免無界區間）。
const MAX_RANGE_DAYS: i64 = 800;

const HOURS_PER_DAY: f64 = 8.0;

/// 普通傷病假連續超過此天數後，超過的部分併計例假日，故上限放寬為曆日。
const SICK_LEAVE_CALENDAR_THRESHOLD_DAYS: i64 = 30;

/// 查詢區間內不必上班的日子，供請假表單換算時數與結束日。
#[derive(Debug, Serialize, ToSchema)]
pub struct NonWorkingDaysResponse {
    pub dates: Vec<NaiveDate>,
    /// 區間內沒有國定假日資料的年份；這些年份目前只扣得掉週末。
    pub years_without_holidays: Vec<i32>,
}

fn is_weekend(date: NaiveDate) -> bool {
    matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

/// 區間內（含頭尾）須請假的日數。
fn working_days(start: NaiveDate, end: NaiveDate, holidays: &HashSet<NaiveDate>) -> i64 {
    start
        .iter_days()
        .take_while(|d| *d <= end)
        .filter(|d| !is_weekend(*d) && !holidays.contains(d))
        .count() as i64
}

/// 該假別在區間內最多可請的日數。
fn max_leave_days(
    leave_type: &str,
    start: NaiveDate,
    end: NaiveDate,
    holidays: &HashSet<NaiveDate>,
) -> i64 {
    let calendar_days = (end - start).num_days() + 1;
    let by_calendar = leave_type == "MATERNITY"
        || (leave_type == "SICK" && calendar_days > SICK_LEAVE_CALENDAR_THRESHOLD_DAYS);
    if by_calendar {
        calendar_days
    } else {
        working_days(start, end, holidays)
    }
}

fn check_leave_hours(
    leave_type: &str,
    start: NaiveDate,
    end: NaiveDate,
    hours: f64,
    holidays: &HashSet<NaiveDate>,
) -> Result<()> {
    let days = max_leave_days(leave_type, start, end, holidays);
    if days == 0 {
        return Err(AppError::Validation(
            "所選期間都是週末或國定假日，不需要請假".into(),
        ));
    }
    let max_hours = days as f64 * HOURS_PER_DAY;
    if hours > max_hours {
        return Err(AppError::Validation(format!(
            "請假時數超過期間內的上班時數：{start} 到 {end} 扣除週末與國定假日後為 {days} 天，最多 {max_hours} 小時"
        )));
    }
    Ok(())
}

fn validate_range(start: NaiveDate, end: NaiveDate) -> Result<()> {
    if end < start {
        return Err(AppError::Validation("結束日期不得早於開始日期".into()));
    }
    if (end - start).num_days() > MAX_RANGE_DAYS {
        return Err(AppError::Validation(format!(
            "日期區間不得超過 {MAX_RANGE_DAYS} 天"
        )));
    }
    Ok(())
}

impl HrService {
    /// 列出區間內的週末與國定假日。
    pub fn non_working_days(start: NaiveDate, end: NaiveDate) -> Result<NonWorkingDaysResponse> {
        validate_range(start, end)?;
        let service = holiday::global();
        let holidays = service
            .as_ref()
            .map(|s| s.collect_holidays(start, end))
            .unwrap_or_default();
        Ok(NonWorkingDaysResponse {
            dates: start
                .iter_days()
                .take_while(|d| *d <= end)
                .filter(|d| is_weekend(*d) || holidays.contains(d))
                .collect(),
            years_without_holidays: (start.year()..=end.year())
                .filter(|year| !service.as_ref().is_some_and(|s| s.has_year(*year)))
                .collect(),
        })
    }

    /// 請假時數不得超過期間內的上班時數。
    pub(super) fn validate_leave_hours(
        leave_type: &str,
        start: NaiveDate,
        end: NaiveDate,
        hours: f64,
    ) -> Result<()> {
        validate_range(start, end)?;
        let holidays = holiday::global()
            .map(|s| s.collect_holidays(start, end))
            .unwrap_or_default();
        check_leave_hours(leave_type, start, end, hours, &holidays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, day).expect("valid date")
    }

    #[test]
    fn weekends_and_holidays_are_not_leave() {
        // 2026-10-08（四）到 10-13（二）；10-09（五）為國慶補假
        let holidays = HashSet::from([d(10, 9), d(10, 10)]);
        assert_eq!(working_days(d(10, 8), d(10, 13), &holidays), 3);
        assert_eq!(working_days(d(10, 8), d(10, 13), &HashSet::new()), 4);

        assert!(check_leave_hours("ANNUAL", d(10, 8), d(10, 13), 24.0, &holidays).is_ok());
        assert!(check_leave_hours("ANNUAL", d(10, 8), d(10, 13), 24.5, &holidays).is_err());
    }

    #[test]
    fn range_without_working_day_is_rejected() {
        assert!(check_leave_hours("PERSONAL", d(12, 26), d(12, 27), 0.5, &HashSet::new()).is_err());
    }

    #[test]
    fn maternity_and_long_sick_leave_count_calendar_days() {
        let none = HashSet::new();
        assert_eq!(max_leave_days("MATERNITY", d(3, 2), d(4, 26), &none), 56);
        // 30 天內仍扣週末，超過才放寬
        assert_eq!(max_leave_days("SICK", d(6, 1), d(6, 30), &none), 22);
        assert_eq!(max_leave_days("SICK", d(6, 1), d(7, 1), &none), 31);
    }

    #[test]
    fn invalid_ranges_are_rejected() {
        assert!(validate_range(d(5, 2), d(5, 1)).is_err());
        assert!(validate_range(d(1, 1), NaiveDate::MAX).is_err());
        assert!(HrService::non_working_days(d(12, 25), d(12, 28))
            .is_ok_and(|r| r.dates.contains(&d(12, 26)) && r.dates.contains(&d(12, 27))));
    }
}
