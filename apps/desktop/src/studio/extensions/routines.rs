use super::*;
use cpui::Rect;

pub(super) struct Template {
    pub name: &'static str,
    pub description: &'static str,
    pub prompt: &'static str,
    pub period: &'static str,
    pub seconds: u32,
}

/// Templates match what the host can actually schedule: a fixed interval in seconds and the
/// permissions of the chosen target session. Nothing here runs until the form is confirmed.
pub(super) static TEMPLATES: [Template; 6] = [
    Template {
        name: "早间整理",
        description: "总结目标会话最近进展、未提交改动和今日优先级。",
        prompt: "请总结目标会话最近的进展、未提交的改动，并列出今天的优先事项。",
        period: "每天",
        seconds: 86_400,
    },
    Template {
        name: "夜间测试",
        description: "运行当前项目测试套件，归纳失败项与可能原因。",
        prompt: "请运行当前项目的测试套件，归纳失败项和可能的原因。",
        period: "每天",
        seconds: 86_400,
    },
    Template {
        name: "依赖检查",
        description: "检查项目依赖清单与已知过期项，列出值得升级的关键依赖。",
        prompt: "请检查项目的依赖清单和已知的过期项，列出值得升级的关键依赖。",
        period: "每 12 小时",
        seconds: 43_200,
    },
    Template {
        name: "更新日志草稿",
        description: "汇总最近提交与文件变更，起草发布说明草稿。",
        prompt: "请汇总最近的提交和文件变更，起草一份发布说明草稿。",
        period: "每周",
        seconds: 604_800,
    },
    Template {
        name: "文档链接检查",
        description: "扫描项目文档中的链接与文件引用，列出失效项。",
        prompt: "请扫描项目文档中的链接和文件引用，列出失效的条目。",
        period: "每 6 小时",
        seconds: 21_600,
    },
    Template {
        name: "每周回顾",
        description: "回顾本周完成的工作、遗留问题与下一步建议。",
        prompt: "请回顾本周完成的工作、遗留的问题，并给出下一步建议。",
        period: "每周",
        seconds: 604_800,
    },
];

/// Fixed intervals the form offers; the server accepts `0` or `60..=31_536_000` seconds.
pub(super) const INTERVALS: [(u32, &str); 7] = [
    (0, "仅手动或 Webhook"),
    (900, "每 15 分钟"),
    (3600, "每小时"),
    (21_600, "每 6 小时"),
    (43_200, "每 12 小时"),
    (86_400, "每 24 小时"),
    (604_800, "每周"),
];

pub(super) fn valid_seconds(seconds: u32) -> bool {
    seconds == 0 || (60..=31_536_000).contains(&seconds)
}

pub(super) fn interval_index(seconds: u32) -> usize {
    INTERVALS
        .iter()
        .position(|(value, _)| *value == seconds)
        .unwrap_or(INTERVALS.len())
}

pub(super) fn interval_choices() -> Vec<(usize, &'static str)> {
    let mut out: Vec<(usize, &'static str)> = INTERVALS
        .iter()
        .enumerate()
        .map(|(i, (_, label))| (i, *label))
        .collect();
    out.push((INTERVALS.len(), "自定义间隔"));
    out
}

fn default_session(view: &View) -> String {
    view.active
        .as_ref()
        .filter(|s| !s.archived)
        .map(|s| s.id.clone())
        .or_else(|| {
            view.sessions
                .iter()
                .find(|s| !s.archived)
                .map(|s| s.id.clone())
        })
        .unwrap_or_default()
}

pub(super) fn new_routine_draft(view: &View) -> RoutineDraft {
    RoutineDraft {
        id: None,
        name: String::new(),
        session: default_session(view),
        prompt: String::new(),
        seconds: 86_400,
        seconds_input: 86_400.to_string(),
        ..RoutineDraft::default()
    }
}

pub(super) fn template_draft(template: &Template, view: &View) -> RoutineDraft {
    RoutineDraft {
        id: None,
        name: template.name.to_string(),
        session: default_session(view),
        prompt: template.prompt.to_string(),
        seconds: template.seconds,
        seconds_input: template.seconds.to_string(),
        ..RoutineDraft::default()
    }
}

/// Copy a routine into a fresh unsaved form with a unique name; saving creates a new routine.
pub(super) fn duplicate_draft(routine: &Routine, routines: &[Routine]) -> RoutineDraft {
    let mut name = format!("{} 副本", routine.name);
    let mut suffix = 2;
    while routine_name_problem(&name, routines, None).is_some() {
        name = format!("{} 副本 {suffix}", routine.name);
        suffix += 1;
    }
    let mut draft = RoutineDraft {
        id: None,
        name,
        session: routine.session.clone(),
        prompt: routine.prompt.clone(),
        seconds: routine.seconds,
        seconds_input: routine.seconds.to_string(),
        bot_id: routine.bot.clone(),
        ..RoutineDraft::default()
    };
    apply_schedule(&mut draft, routine.schedule.as_ref());
    draft
}

/// The action a confirmed form sends. A draft without a real target session never produces a
/// call, and opening a template never reaches this function on its own.
pub(super) fn save_action(draft: &RoutineDraft) -> Option<Op> {
    if draft.name.trim().is_empty()
        || draft.prompt.trim().is_empty()
        || draft.session.trim().is_empty()
        || !valid_seconds(draft.seconds)
    {
        return None;
    }
    Some(match &draft.id {
        Some(id) => Op::UpdateRoutine {
            id: id.clone(),
            name: draft.name.clone(),
            session: draft.session.clone(),
            prompt: draft.prompt.clone(),
            seconds: draft.seconds,
        },
        None => Op::Create {
            name: draft.name.clone(),
            session: draft.session.clone(),
            prompt: draft.prompt.clone(),
            seconds: draft.seconds,
        },
    })
}

pub(super) const MODES: [(u8, &str); 5] = [
    (0, "每隔"),
    (1, "一次"),
    (2, "每天"),
    (3, "每周"),
    (4, "Cron"),
];

pub(super) const WEEKDAY_LABELS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

pub(super) fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// Seed a draft from an existing routine's stored schedule.
pub(super) fn apply_schedule(draft: &mut RoutineDraft, schedule: Option<&ScheduleSpec>) {
    match schedule {
        Some(ScheduleSpec::Once { at }) => {
            draft.mode = 1;
            draft.once_input = local_time(*at);
        }
        Some(ScheduleSpec::Interval { seconds }) => {
            draft.mode = 0;
            draft.seconds = *seconds;
            draft.seconds_input = seconds.to_string();
        }
        Some(ScheduleSpec::Daily { time }) => {
            draft.mode = 2;
            draft.time_input = time.clone();
        }
        Some(ScheduleSpec::Weekly { days, time }) => {
            draft.mode = 3;
            draft.weekdays = vec![false; 7];
            for day in days {
                if let Some(slot) = draft.weekdays.get_mut(*day as usize) {
                    *slot = true;
                }
            }
            draft.time_input = time.clone();
        }
        Some(ScheduleSpec::Cron { expr }) => {
            draft.mode = 4;
            draft.cron_input = expr.clone();
        }
        None => {}
    }
}

pub(super) fn schedule_spec(draft: &RoutineDraft) -> Result<ScheduleSpec, String> {
    schedule_spec_at(draft, now_epoch())
}

pub(super) fn schedule_spec_at(draft: &RoutineDraft, now: i64) -> Result<ScheduleSpec, String> {
    match draft.mode {
        0 => {
            if draft.seconds == 0 {
                return Err("间隔至少为 60 秒；0 秒仅手动或 Webhook 触发。".into());
            }
            if !valid_seconds(draft.seconds) {
                return Err("间隔秒数须在 60 到 31536000 秒之间。".into());
            }
            Ok(ScheduleSpec::Interval {
                seconds: draft.seconds,
            })
        }
        1 => {
            let at = local_to_epoch(&draft.once_input)?;
            if at <= now {
                return Err("一次性执行时间必须晚于当前时间".into());
            }
            Ok(ScheduleSpec::Once { at })
        }
        2 => Ok(ScheduleSpec::Daily {
            time: normalize_time(&draft.time_input)?,
        }),
        3 => {
            let days: Vec<u8> = draft
                .weekdays
                .iter()
                .enumerate()
                .filter_map(|(index, selected)| (*selected).then_some(index as u8))
                .collect();
            if days.is_empty() {
                return Err("每周调度至少选择一个星期".into());
            }
            Ok(ScheduleSpec::Weekly {
                days,
                time: normalize_time(&draft.time_input)?,
            })
        }
        4 => {
            let expr = draft.cron_input.trim().to_owned();
            validate_cron(&expr)?;
            Ok(ScheduleSpec::Cron { expr })
        }
        _ => Err("未知调度模式".into()),
    }
}

/// The five-mode save action. Unlike `save_action`, this always produces `SaveRoutine`.
pub(super) fn save_schedule_action(draft: &RoutineDraft) -> Option<Op> {
    if draft.name.trim().is_empty()
        || draft.prompt.trim().is_empty()
        || draft.session.trim().is_empty()
    {
        return None;
    }
    let schedule = schedule_spec(draft).ok()?;
    let bot = draft.bot_id.clone().filter(|id| !id.trim().is_empty());
    Some(Op::SaveRoutine {
        id: draft.id.clone(),
        name: draft.name.clone(),
        session: draft.session.clone(),
        prompt: draft.prompt.clone(),
        schedule,
        bot,
    })
}

pub(super) fn normalize_time(input: &str) -> Result<String, String> {
    let (hour, minute) = parse_hhmm(input)?;
    Ok(format!("{hour:02}:{minute:02}"))
}

fn parse_hhmm(input: &str) -> Result<(u32, u32), String> {
    let trimmed = input.trim();
    let (hours, minutes) = if let Some((a, b)) = trimmed.split_once(':') {
        (a.to_owned(), b.to_owned())
    } else if trimmed.len() == 4 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        (trimmed[..2].to_owned(), trimmed[2..].to_owned())
    } else {
        return Err(format!(
            "时间：请输入 24 小时制时间，例如 8:00、08:00 或 0800（当前 `{input}`）"
        ));
    };
    let digits = |value: &str, max: usize| {
        !value.is_empty() && value.len() <= max && value.bytes().all(|b| b.is_ascii_digit())
    };
    if !digits(&hours, 2) || !digits(&minutes, 2) || minutes.len() != 2 {
        return Err(format!(
            "时间：请输入 24 小时制时间，例如 8:00、08:00 或 0800（当前 `{input}`）"
        ));
    }
    let hour: u32 = hours.parse().map_err(|_| format!("无效小时 `{input}`"))?;
    let minute: u32 = minutes.parse().map_err(|_| format!("无效分钟 `{input}`"))?;
    if hour > 23 || minute > 59 {
        return Err(format!(
            "时间超出范围 `{input}`：小时须为 0-23，分钟须为 0-59"
        ));
    }
    Ok((hour, minute))
}

fn validate_cron(expr: &str) -> Result<(), String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(format!(
            "Cron 表达式须为五字段（分 时 日 月 周），当前为 {} 个字段",
            fields.len()
        ));
    }
    for (field, (min, max)) in fields
        .iter()
        .zip([(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)])
    {
        validate_cron_field(field, min, max)?;
    }
    Ok(())
}

fn validate_cron_field(spec: &str, min: u32, max: u32) -> Result<(), String> {
    if spec.trim().is_empty() {
        return Err("Cron 字段不能为空".into());
    }
    for part in spec.split(',') {
        if part.is_empty() {
            return Err(format!("Cron 字段 `{spec}` 含空列表项"));
        }
        let mut slash = part.split('/');
        let range = slash.next().unwrap_or("");
        let step: u32 = match slash.next() {
            Some(value) if slash.next().is_none() => value
                .parse()
                .map_err(|_| format!("Cron 步长无效 `{part}`"))?,
            Some(_) => return Err(format!("Cron 字段 `{part}` 含多个 `/`")),
            None => 1,
        };
        if step == 0 {
            return Err(format!("Cron 步长不能为 0 `{part}`"));
        }
        let (lo, hi) = if range == "*" || range == "?" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let a: u32 = a.parse().map_err(|_| format!("Cron 数值无效 `{a}`"))?;
            let b: u32 = b.parse().map_err(|_| format!("Cron 数值无效 `{b}`"))?;
            if a > b {
                return Err(format!("Cron 范围起点大于终点 `{range}`"));
            }
            (a, b)
        } else {
            let a: u32 = range
                .parse()
                .map_err(|_| format!("Cron 数值无效 `{range}`"))?;
            (a, a)
        };
        if lo < min || hi > max {
            return Err(format!("Cron 数值超出范围 `{range}`（允许 {min}..={max}）"));
        }
    }
    Ok(())
}

/// Human-readable schedule description for routine cards.
pub(super) fn schedule_label(routine: &Routine) -> String {
    match &routine.schedule {
        Some(ScheduleSpec::Once { at }) => format!("一次 {}", local_time(*at)),
        Some(ScheduleSpec::Interval { seconds }) => interval_label(*seconds),
        Some(ScheduleSpec::Daily { time }) => format!("每天 {}", time.trim()),
        Some(ScheduleSpec::Weekly { days, time }) => {
            format!("每周 {} {}", weekday_text(days), time.trim())
        }
        Some(ScheduleSpec::Cron { expr }) => format!("Cron {}", expr.trim()),
        None => interval_label(routine.seconds),
    }
}

fn interval_label(seconds: u32) -> String {
    if seconds == 0 {
        "手动".into()
    } else {
        format!("每 {} 秒", seconds)
    }
}

pub(super) fn weekday_text(days: &[u8]) -> String {
    let mut sorted: Vec<u8> = days.iter().copied().filter(|day| *day <= 6).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
        .iter()
        .map(|day| WEEKDAY_LABELS[*day as usize])
        .collect::<Vec<_>>()
        .join("")
}

pub(super) fn duration_text(seconds: i64) -> String {
    if seconds >= 60 {
        format!("{} 分 {:02} 秒", seconds / 60, seconds % 60)
    } else {
        format!("{seconds} 秒")
    }
}

/// Parse `YYYY-MM-DD HH:MM` in local time into Unix epoch seconds.
pub(super) fn local_to_epoch(input: &str) -> Result<i64, String> {
    let trimmed = input.trim();
    let (date, time) = trimmed
        .split_once(|c: char| c.is_whitespace() || c == 'T')
        .ok_or_else(|| "请输入本地时间，例如 2027-01-05 09:30".to_owned())?;
    let mut parts = date.split('-');
    let parse_date = || "日期格式应为 YYYY-MM-DD".to_owned();
    let year: i64 = parts
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(&parse_date)?;
    let month: u32 = parts
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(&parse_date)?;
    let day: u32 = parts
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(&parse_date)?;
    if parts.next().is_some()
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(1970..=9999).contains(&year)
    {
        return Err(parse_date());
    }
    let (hour, minute) = parse_hhmm(time)?;
    let epoch = local_to_epoch_parts(year, month, day, hour, minute)
        .ok_or_else(|| "无效的本地时间".to_owned())?;
    if local_date_parts(epoch) != Some((year, month, day, hour, minute)) {
        return Err("无效的本地日期".into());
    }
    Ok(epoch)
}

/// Format epoch seconds as local `YYYY-MM-DD HH:MM`.
pub(super) fn local_time(timestamp: i64) -> String {
    let (year, month, day, hour, minute) = local_date_parts(timestamp).unwrap_or_else(|| {
        let days = timestamp.div_euclid(86_400);
        let seconds = timestamp.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        (
            year,
            month,
            day,
            (seconds / 3_600) as u32,
            ((seconds % 3_600) / 60) as u32,
        )
    });
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

#[cfg(not(target_os = "linux"))]
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 }.div_euclid(400);
    let yoe = year - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(not(target_os = "linux"))]
fn local_to_epoch_parts(year: i64, month: u32, day: u32, hour: u32, minute: u32) -> Option<i64> {
    Some(
        days_from_civil(year, i64::from(month), i64::from(day)) * 86_400
            + i64::from(hour) * 3_600
            + i64::from(minute) * 60,
    )
}

#[cfg(not(target_os = "linux"))]
fn local_date_parts(timestamp: i64) -> Option<(i64, u32, u32, u32, u32)> {
    let days = timestamp.div_euclid(86_400);
    let seconds = timestamp.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Some((
        year,
        month,
        day,
        (seconds / 3_600) as u32,
        ((seconds % 3_600) / 60) as u32,
    ))
}

#[cfg(unix)]
mod local_ffi {
    use std::ffi::{c_char, c_int, c_long};

    #[repr(C)]
    pub(super) struct Tm {
        pub(super) tm_sec: c_int,
        pub(super) tm_min: c_int,
        pub(super) tm_hour: c_int,
        pub(super) tm_mday: c_int,
        pub(super) tm_mon: c_int,
        pub(super) tm_year: c_int,
        pub(super) tm_wday: c_int,
        pub(super) tm_yday: c_int,
        pub(super) tm_isdst: c_int,
        pub(super) tm_gmtoff: c_long,
        pub(super) tm_zone: *mut c_char,
    }

    unsafe extern "C" {
        pub(super) fn mktime(tm: *mut Tm) -> i64;
        pub(super) fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }
}

#[cfg(unix)]
fn local_to_epoch_parts(year: i64, month: u32, day: u32, hour: u32, minute: u32) -> Option<i64> {
    let mut tm = local_ffi::Tm {
        tm_sec: 0,
        tm_min: minute as std::ffi::c_int,
        tm_hour: hour as std::ffi::c_int,
        tm_mday: day as std::ffi::c_int,
        tm_mon: month as std::ffi::c_int - 1,
        tm_year: (year - 1900) as std::ffi::c_int,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: -1,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null_mut(),
    };
    let epoch = unsafe { local_ffi::mktime(&mut tm) };
    (epoch != -1).then_some(epoch)
}

#[cfg(unix)]
fn local_date_parts(timestamp: i64) -> Option<(i64, u32, u32, u32, u32)> {
    let mut tm = std::mem::MaybeUninit::<local_ffi::Tm>::zeroed();
    let result = unsafe { local_ffi::localtime_r(&timestamp, tm.as_mut_ptr()) };
    if result.is_null() {
        return None;
    }
    let tm = unsafe { tm.assume_init() };
    Some((
        i64::from(tm.tm_year) + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
    ))
}

/// A quiet 5×3 dot matrix above the hero copy, echoing the schedule motif without borrowing art.
pub(super) fn paint_dots(ui: &mut Ui<'_>) {
    let t = ui.theme();
    let on = t.foreground;
    let off = t.border_strong;
    ui.canvas(70, 22).pointer_events_none().paint(|p| {
        let (w, _) = p.size();
        let pattern = [1u8, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let cols = 5;
        let step_x = (w - 8.0) / (cols - 1) as f32;
        let step_y = 9.0;
        for (i, filled) in pattern.into_iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let cx = 4.0 + col as f32 * step_x;
            let cy = 4.0 + row as f32 * step_y;
            let color = if filled == 1 { on } else { off };
            p.rounded(Rect::new(cx - 3.0, cy - 3.0, 6.0, 6.0), 3.0, color);
        }
    });
}
