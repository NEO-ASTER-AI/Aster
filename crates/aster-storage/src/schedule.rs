//! Five-mode local schedule computation (Once / Interval / Daily / Weekly / Cron).
//! Zero external crates: Howard Hinnant civil calendar math plus a caller-supplied
//! local UTC offset resolver (backed by SQLite `strftime(..., 'localtime')` in
//! production) so DST transitions are handled without linking libc.

use aster_protocol::ScheduleSpec;

const DAY_SECS: i64 = 86_400;
const MAX_SCAN_DAYS: i64 = 366 * 9; // cover 8-year non-leap century gaps (e.g. 2096..2104)

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 }.div_euclid(400);
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }).div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((if m <= 2 { y + 1 } else { y }), m as u32, d as u32)
}

/// 0 = Sunday .. 6 = Saturday (1970-01-01 was Thursday = 4).
pub fn weekday_from_days(days: i64) -> u8 {
    (days + 4).rem_euclid(7) as u8
}

/// Accepts `8:00`, `08:00`, `0800` and normalizes to canonical `HH:MM`.
pub fn normalize_hhmm(input: &str) -> Result<String, String> {
    let (h, m) = parse_hhmm(input)?;
    Ok(format!("{h:02}:{m:02}"))
}

pub fn parse_hhmm(input: &str) -> Result<(u32, u32), String> {
    let s = input.trim();
    let (hs, ms) = if let Some((a, b)) = s.split_once(':') {
        (a.to_owned(), b.to_owned())
    } else if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        (s[..2].to_owned(), s[2..].to_owned())
    } else {
        return Err(format!(
            "无效时间 `{input}`：请输入 24 小时制时间，例如 8:00、08:00 或 0800"
        ));
    };
    let valid_digits = |v: &str, max_len: usize| {
        !v.is_empty() && v.len() <= max_len && v.bytes().all(|b| b.is_ascii_digit())
    };
    if !valid_digits(&hs, 2) || !valid_digits(&ms, 2) || ms.len() != 2 {
        return Err(format!(
            "无效时间 `{input}`：请输入 24 小时制时间，例如 8:00、08:00 或 0800"
        ));
    }
    let h: u32 = hs.parse().map_err(|_| format!("无效小时 `{input}`"))?;
    let m: u32 = ms.parse().map_err(|_| format!("无效分钟 `{input}`"))?;
    if h > 23 || m > 59 {
        return Err(format!(
            "时间超出范围 `{input}`：小时须为 0-23，分钟须为 0-59"
        ));
    }
    Ok((h, m))
}

#[derive(Clone, Debug)]
struct CronField {
    values: Vec<u32>,
    // Vixie cron treats `*` specially for the day-of-month / day-of-week OR rule.
    wildcard: bool,
}

impl CronField {
    fn matches(&self, v: u32) -> bool {
        self.values.contains(&v)
    }
}

#[derive(Clone, Debug)]
pub struct CronExpr {
    minute: CronField,
    hour: CronField,
    dom: CronField,
    month: CronField,
    dow: CronField,
}

fn parse_field(spec: &str, min: u32, max: u32) -> Result<CronField, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("Cron 字段不能为空".into());
    }
    let wildcard = trimmed.split(',').any(|part| {
        let base = part.split('/').next().unwrap_or("");
        base == "*" || base == "?"
    });
    let mut set: Vec<u32> = Vec::new();
    for part in trimmed.split(',') {
        if part.is_empty() {
            return Err(format!("Cron 字段 `{trimmed}` 含空列表项"));
        }
        let mut slash = part.split('/');
        let range_str = slash.next().unwrap_or("");
        let step: u32 = match slash.next() {
            Some(s) if slash.next().is_none() => {
                s.parse().map_err(|_| format!("Cron 步长无效 `{part}`"))?
            }
            Some(_) => return Err(format!("Cron 字段 `{part}` 含多个 `/`")),
            None => 1,
        };
        if step == 0 {
            return Err(format!("Cron 步长不能为 0 `{part}`"));
        }
        let (lo, hi) = if range_str == "*" || range_str == "?" {
            (min, max)
        } else if let Some((a, b)) = range_str.split_once('-') {
            let a: u32 = a.parse().map_err(|_| format!("Cron 数值无效 `{a}`"))?;
            let b: u32 = b.parse().map_err(|_| format!("Cron 数值无效 `{b}`"))?;
            if a > b {
                return Err(format!("Cron 范围起点大于终点 `{range_str}`"));
            }
            (a, b)
        } else {
            let a: u32 = range_str
                .parse()
                .map_err(|_| format!("Cron 数值无效 `{range_str}`"))?;
            (a, a)
        };
        if lo < min || hi > max {
            return Err(format!(
                "Cron 数值超出范围 `{range_str}`（允许 {min}..={max}）"
            ));
        }
        let mut v = lo;
        while v <= hi {
            let normalized = if max == 7 && v == 7 { 0 } else { v };
            if !set.contains(&normalized) {
                set.push(normalized);
            }
            let Some(next_v) = v.checked_add(step) else {
                break;
            };
            v = next_v;
        }
    }
    set.sort_unstable();
    Ok(CronField {
        values: set,
        wildcard,
    })
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!(
                "Cron 表达式须为五字段（分 时 日 月 周），当前为 {} 个字段",
                fields.len()
            ));
        }
        Ok(Self {
            minute: parse_field(fields[0], 0, 59)?,
            hour: parse_field(fields[1], 0, 23)?,
            dom: parse_field(fields[2], 1, 31)?,
            month: parse_field(fields[3], 1, 12)?,
            dow: parse_field(fields[4], 0, 7)?,
        })
    }

    fn day_matches(&self, dom: u32, month: u32, dow: u32) -> bool {
        if !self.month.matches(month) {
            return false;
        }
        let dm = self.dom.matches(dom);
        let wm = self.dow.matches(dow);
        // Standard cron: when both day fields are restricted (neither is `*`), OR them.
        if !self.dom.wildcard && !self.dow.wildcard {
            dm || wm
        } else {
            dm && wm
        }
    }
}

pub fn validate_spec(spec: &ScheduleSpec, now: i64) -> Result<(), String> {
    match spec {
        ScheduleSpec::Once { at } => {
            if *at <= now {
                Err("一次性执行时间必须晚于当前时间".into())
            } else {
                Ok(())
            }
        }
        ScheduleSpec::Interval { seconds } => {
            if (60..=31_536_000).contains(seconds) {
                Ok(())
            } else {
                Err("间隔秒数须在 60..=31536000 之间".into())
            }
        }
        ScheduleSpec::Daily { time } => parse_hhmm(time).map(|_| ()),
        ScheduleSpec::Weekly { days, time } => {
            if days.is_empty() {
                return Err("每周调度至少选择一个星期".into());
            }
            if days.iter().any(|d| *d > 6) {
                return Err("星期取值须在 0..=6（0 为周日）".into());
            }
            parse_hhmm(time).map(|_| ())
        }
        ScheduleSpec::Cron { expr } => CronExpr::parse(expr).map(|_| ()),
    }
}

fn local_offset_at(offset_at: &dyn Fn(i64) -> i32, utc: i64) -> i64 {
    i64::from(offset_at(utc))
}

fn local_naive_to_utc(
    local_naive: i64,
    after: i64,
    offset_at: &dyn Fn(i64) -> i32,
    is_valid_local: &dyn Fn(i64, i64) -> bool,
) -> Option<i64> {
    // Fixed-point iteration converges in 2 steps for all real-world timezone offsets.
    let mut utc = local_naive - local_offset_at(offset_at, local_naive);
    for _ in 0..3 {
        utc = local_naive - local_offset_at(offset_at, utc);
    }
    let mut candidates = vec![utc];
    // Fall-back repeated hour: the alternative UTC one hour away may also map to this local time.
    candidates.push(utc - 3600);
    candidates.push(utc + 3600);
    candidates.sort_unstable();
    candidates
        .into_iter()
        .find(|c| *c > after && is_valid_local(*c, local_naive))
}

/// Compute the next run strictly after `after` (Unix epoch seconds).
///
/// `offset_at(utc_secs)` returns the local UTC offset in seconds at that instant;
/// `is_valid_local(utc_secs, local_naive_secs)` returns true iff `utc_secs` maps to
/// the given naive local wall-clock second in that timezone (rejects nonexistent DST times).
pub fn next_after_with(
    spec: &ScheduleSpec,
    after: i64,
    offset_at: &dyn Fn(i64) -> i32,
    is_valid_local: &dyn Fn(i64, i64) -> bool,
) -> Option<i64> {
    match spec {
        ScheduleSpec::Once { at } => return (*at > after).then_some(*at),
        ScheduleSpec::Interval { seconds } => return Some(after + i64::from(*seconds)),
        _ => {}
    }
    let cron = match spec {
        ScheduleSpec::Cron { expr } => Some(CronExpr::parse(expr).ok()?),
        _ => None,
    };
    let (daily_h, daily_m) = match spec {
        ScheduleSpec::Daily { time } => parse_hhmm(time).ok()?,
        ScheduleSpec::Weekly { time, .. } => parse_hhmm(time).ok()?,
        _ => (0, 0),
    };
    let weekly_days: Vec<u8> = match spec {
        ScheduleSpec::Weekly { days, .. } => {
            let mut d = days.clone();
            d.sort_unstable();
            d.dedup();
            d
        }
        _ => Vec::new(),
    };

    let local_now = after + local_offset_at(offset_at, after);
    let start_day = local_now.div_euclid(DAY_SECS);
    for day_offset in 0..MAX_SCAN_DAYS {
        let days = start_day + day_offset;
        let (_y, mo, d) = civil_from_days(days);
        let dom = d;
        let month = mo;
        let dow = u32::from(weekday_from_days(days));
        let day_hit = if let Some(c) = &cron {
            c.day_matches(dom, month, dow)
        } else {
            match spec {
                ScheduleSpec::Daily { .. } => true,
                ScheduleSpec::Weekly { .. } => weekly_days.contains(&(dow as u8)),
                _ => false,
            }
        };
        if !day_hit {
            continue;
        }
        if cron.is_none() {
            let local_naive = days * DAY_SECS + i64::from(daily_h) * 3600 + i64::from(daily_m) * 60;
            if let Some(utc) = local_naive_to_utc(local_naive, after, offset_at, is_valid_local) {
                return Some(utc);
            }
            continue;
        }
        let c = cron.as_ref().unwrap();
        for &h in &c.hour.values {
            for &m in &c.minute.values {
                let local_naive = days * DAY_SECS + i64::from(h) * 3600 + i64::from(m) * 60;
                if let Some(utc) = local_naive_to_utc(local_naive, after, offset_at, is_valid_local)
                {
                    return Some(utc);
                }
            }
        }
    }
    None
}

/// Production helper using a live SQLite connection for local timezone & DST rules.
pub fn next_after(
    spec: &ScheduleSpec,
    after: i64,
    db: &rusqlite::Connection,
) -> rusqlite::Result<Option<i64>> {
    let offset_at = |utc: i64| -> i32 {
        db.query_row(
            "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime') AS INTEGER) - ?1",
            [utc],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as i32
    };
    let is_valid_local = |utc: i64, local_naive: i64| -> bool {
        let local_from_utc: i64 = db
            .query_row(
                "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime') AS INTEGER)",
                [utc],
                |r| r.get(0),
            )
            .unwrap_or(i64::MIN);
        local_from_utc == local_naive
    };
    Ok(next_after_with(spec, after, &offset_at, &is_valid_local))
}

pub fn next_occurrences(
    spec: &ScheduleSpec,
    after: i64,
    count: usize,
    db: &rusqlite::Connection,
) -> rusqlite::Result<Vec<i64>> {
    validate_spec(spec, after).map_err(|e| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            e,
        )))
    })?;
    let mut out = Vec::new();
    let mut cursor = after;
    for _ in 0..count {
        match next_after(spec, cursor, db)? {
            Some(next) if next > cursor => {
                out.push(next);
                cursor = next;
            }
            _ => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Fixed +08:00 offset helpers for deterministic tests (no TZ mutation).
    fn fixed_plus8() -> impl Fn(i64) -> i32 {
        |_: i64| 8 * 3600
    }
    fn valid_for_offset(off: i32) -> impl Fn(i64, i64) -> bool {
        move |utc: i64, local_naive: i64| utc + i64::from(off) == local_naive
    }

    fn utc_ms(y: i64, m: i64, d: i64, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * DAY_SECS + h * 3600 + mi * 60
    }

    #[test]
    fn civil_roundtrip_and_weekday() {
        for &(y, m, d, w) in &[
            (1970, 1, 1, 4),
            (2024, 2, 29, 4),
            (2027, 1, 1, 5),
            (2099, 12, 31, 4),
        ] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m as u32, d as u32));
            assert_eq!(weekday_from_days(days), w);
        }
    }

    #[test]
    fn hhmm_accepts_kettu_formats() {
        assert_eq!(normalize_hhmm("8:00").unwrap(), "08:00");
        assert_eq!(normalize_hhmm("0800").unwrap(), "08:00");
        assert_eq!(normalize_hhmm("23:59").unwrap(), "23:59");
        assert!(parse_hhmm("24:00").is_err());
        assert!(parse_hhmm("12:60").is_err());
        assert!(parse_hhmm("abc").is_err());
    }

    #[test]
    fn daily_and_weekly_in_plus8_local_time() {
        // after = 2027-01-01 09:00 local (+08) == 2027-01-01 01:00 UTC
        let after = utc_ms(2027, 1, 1, 1, 0);
        let daily = ScheduleSpec::Daily {
            time: "8:00".into(),
        };
        let n =
            next_after_with(&daily, after, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        // Next 08:00 local is tomorrow 00:00 UTC.
        assert_eq!(n, utc_ms(2027, 1, 2, 0, 0));

        // Weekly Monday(1) and Friday(5) 08:30. Friday 09:00 local is past Friday 08:30 -> Monday.
        let weekly = ScheduleSpec::Weekly {
            days: vec![5, 1, 1],
            time: "08:30".into(),
        };
        let n =
            next_after_with(&weekly, after, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        assert_eq!(n, utc_ms(2027, 1, 4, 0, 30));
    }

    #[test]
    fn weekly_earlier_same_day_rolls_to_next_selected_day() {
        let after = utc_ms(2027, 1, 1, 1, 0); // Friday 09:00 local
        let weekly = ScheduleSpec::Weekly {
            days: vec![1, 5],
            time: "08:30".into(),
        };
        let n =
            next_after_with(&weekly, after, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        // Already past 08:30 on Friday -> Monday 2027-01-04 08:30 local = 00:30 UTC
        assert_eq!(n, utc_ms(2027, 1, 4, 0, 30));
    }

    #[test]
    fn cron_step_list_range_and_dow_7() {
        // `*/15 9-17 * * 1-5` after Friday 09:00 local (+08 = 01:00 UTC)
        let after = utc_ms(2027, 1, 1, 1, 0);
        let c = ScheduleSpec::Cron {
            expr: "*/15 9-17 * * 1-5".into(),
        };
        let n = next_after_with(&c, after, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        assert_eq!(n, utc_ms(2027, 1, 1, 1, 15)); // 09:15 local

        // `0 9 * * 7` Sunday 09:00 (7 normalized to 0). Next Sunday after Friday 2027-01-01 is 2027-01-03.
        let sun = ScheduleSpec::Cron {
            expr: "0 9 * * 7".into(),
        };
        let n = next_after_with(&sun, after, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        assert_eq!(n, utc_ms(2027, 1, 3, 1, 0));

        // Day-of-month OR day-of-week when both restricted: `0 0 13 * 1` matches 13th OR Monday.
        let or_rule = ScheduleSpec::Cron {
            expr: "0 0 13 * 1".into(),
        };
        let start = utc_ms(2027, 1, 2, 0, 0); // Saturday 2027-01-02 08:00 local
        let n =
            next_after_with(&or_rule, start, &fixed_plus8(), &valid_for_offset(8 * 3600)).unwrap();
        assert_eq!(n, utc_ms(2027, 1, 3, 16, 0)); // Monday Jan 4 00:00 local (+08) = Jan 3 16:00 UTC
    }

    #[test]
    fn cron_impossible_date_returns_none_fast() {
        let c = ScheduleSpec::Cron {
            expr: "0 0 30 2 *".into(),
        };
        assert!(
            next_after_with(
                &c,
                utc_ms(2027, 1, 1, 0, 0),
                &fixed_plus8(),
                &valid_for_offset(8 * 3600)
            )
            .is_none()
        );
        assert!(CronExpr::parse("0 0 * *").is_err());
        assert!(CronExpr::parse("*/0 * * * *").is_err());
        assert!(CronExpr::parse("*/4294967295 * * * *").is_ok());
        assert!(CronExpr::parse("61 * * * *").is_err());
    }

    #[test]
    fn leap_day_every_four_years() {
        let c = ScheduleSpec::Cron {
            expr: "0 12 29 2 *".into(),
        };
        let after = utc_ms(2096, 3, 1, 0, 0);
        let n = next_after_with(&c, after, &|_| 0, &|utc, local| utc == local).unwrap();
        // 2097..2099 not leap, 2100 not leap -> 2104-02-29 12:00 UTC
        assert_eq!(n, utc_ms(2104, 2, 29, 12, 0));
    }

    #[test]
    fn dst_spring_forward_nonexistent_time_skipped() {
        // Simulate timezone switching from +00:00 to +01:00 at 2027-03-28 01:00 UTC:
        // local wall clock 2027-03-28 01:00..01:59 does not exist.
        let switch_utc = utc_ms(2027, 3, 28, 1, 0);
        let off_at = move |utc: i64| if utc >= switch_utc { 3600 } else { 0 };
        let valid = move |utc: i64, local_naive: i64| utc + i64::from(off_at(utc)) == local_naive;
        let daily = ScheduleSpec::Daily {
            time: "01:30".into(),
        };
        let after = utc_ms(2027, 3, 27, 12, 0);
        let n = next_after_with(&daily, after, &off_at, &valid).unwrap();
        // Next valid 01:30 is the following day 2027-03-29 01:30 local = 00:30 UTC.
        assert_eq!(n, utc_ms(2027, 3, 29, 0, 30));
    }

    #[test]
    fn sqlite_production_helper_matches_local() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let now = 1_800_000_000;
        let s = ScheduleSpec::Daily {
            time: "09:30".into(),
        };
        let n = next_after(&s, now, &db).unwrap().unwrap();
        assert!(n > now);
        assert!(next_after(&s, now, &db).unwrap().is_some());
        let preview = next_occurrences(&s, now, 3, &db).unwrap();
        assert_eq!(preview.len(), 3);
        assert!(preview.windows(2).all(|w| w[1] > w[0]));
    }
}
