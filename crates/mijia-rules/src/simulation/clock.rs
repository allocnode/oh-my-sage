//! Civil time is provided by the scenario. No wall clock or network lookup.
use super::{Result, unsigned};
use crate::language::msg;
use serde_json::Value;

pub(super) const DAY: u64 = 86_400_000;
const HOUR: u64 = 3_600_000;
const MIN: u64 = 60_000;
const MONDAY: i64 = 19723; // 2024-01-01, number of days since 1970-01-01.

fn hms(h: u64, m: u64, s: u64) -> Option<u64> {
    (h < 24 && m < 60 && s < 60).then(|| h * HOUR + m * MIN + s * 1000)
}

fn parse_time(raw: &str) -> Option<u64> {
    let mut it = raw.split(':');
    let h = it.next()?.parse().ok()?;
    let m = it.next()?.parse().ok()?;
    let s = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    hms(h, m, s)
}

pub(super) fn instant(v: &Value) -> Option<u64> {
    hms(
        unsigned(&v["hour"])?,
        unsigned(&v["minute"])?,
        v.get("second").map_or(Some(0), unsigned)?,
    )
}

fn months(y: i64) -> [i64; 12] {
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    [
        31,
        28 + i64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
}

fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let y = parts.next()?.parse::<i64>().ok()?;
    let m = parts.next()?.parse::<usize>().ok()?;
    let d = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some()
        || !(1971..=2199).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=months(y)[m - 1]).contains(&d)
    {
        return None;
    }
    Some(
        (1970..y)
            .map(|i| months(i).iter().sum::<i64>())
            .sum::<i64>()
            + months(y)[..m - 1].iter().sum::<i64>()
            + d
            - 1,
    )
}

pub(super) fn ymd(mut day: i64) -> (i64, usize, i64) {
    let mut year = 1970;
    while day >= months(year).iter().sum::<i64>() {
        day -= months(year).iter().sum::<i64>();
        year += 1;
    }
    let mut month = 1;
    for length in months(year) {
        if day < length {
            break;
        }
        day -= length;
        month += 1;
    }
    (year, month, day + 1)
}
fn weekday(day: i64) -> u64 {
    (day + 4).rem_euclid(7) as u64
}

pub(super) struct Clock<'a> {
    pub start: u64,
    pub until: u64,
    calendar: Option<&'a Value>,
}

impl<'a> Clock<'a> {
    pub fn parse(s: &'a Value) -> Result<Self> {
        let weekday_hint = match s.get("weekday") {
            Some(v) => Some(
                unsigned(v)
                    .filter(|d| *d <= 6)
                    .ok_or(msg("星期必须为 0 至 6 的整数", "invalid weekday (0 to 6)"))?,
            ),
            None => None,
        };
        let day = match s.get("date") {
            Some(v) => parse_date(
                v.as_str()
                    .ok_or(msg("日期格式为 YYYY-MM-DD", "expected date YYYY-MM-DD"))?,
            )
            .ok_or(msg("日期无效", "invalid date"))?,
            None => MONDAY + (weekday_hint.unwrap_or(1) as i64 - 1).rem_euclid(7),
        };
        if weekday_hint.is_some_and(|w| w != weekday(day)) {
            return Err(msg("日期与星期不符", "date and weekday disagree").into());
        }
        let start = match s.get("start") {
            Some(v) => parse_time(v.as_str().ok_or(msg(
                "时间格式为 HH:MM 或 HH:MM:SS",
                "expected time HH:MM[:SS]",
            ))?)
            .ok_or(msg("起始时间无效", "invalid start time"))?,
            None => 0,
        };
        let until = s
            .get("untilMs")
            .map_or(Some(DAY - 1), unsigned)
            .filter(|n| *n <= 31 * DAY)
            .ok_or(msg("untilMs 必须在 0 到 31 天之间", "untilMs out of range"))?;
        let calendar = s.get("calendar");
        if calendar.is_some_and(|c| !c.is_object()) {
            return Err(msg(
                "calendar 必须是按日期索引的对象",
                "expected a calendar keyed by date",
            )
            .into());
        }
        Ok(Self {
            start: day as u64 * DAY
                + start
                + s.get("startMs")
                    .map_or(Some(0), unsigned)
                    .filter(|n| *n < 1000)
                    .ok_or(msg("起始时间的毫秒数无效", "invalid millisecond offset"))?,
            until,
            calendar,
        })
    }

    fn field(&self, day: i64, key: &str) -> Option<&Value> {
        let (y, m, d) = ymd(day);
        self.calendar?
            .get(format!("{y:04}-{m:02}-{d:02}"))?
            .get(key)
    }

    pub fn function(&self, at: u64, name: &str) -> Option<f64> {
        let local = self.start + at;
        let day = (local / DAY) as i64;
        let result = match name {
            "now" => local - 8 * HOUR,
            "day" => weekday(day),
            "hours" => (local % DAY) / HOUR,
            "minutes" => (local % HOUR) / MIN,
            "seconds" => (local % MIN) / 1000,
            "year" => ymd(day).0 as u64,
            "month" => ymd(day).1 as u64,
            "date" => ymd(day).2 as u64,
            _ => return None,
        };
        Some(result as f64)
    }
    pub fn label(&self, at: u64) -> String {
        let time = self.start + at;
        format!(
            "D+{} {:02}:{:02}:{:02}.{:03}",
            time / DAY - self.start / DAY,
            time % DAY / HOUR,
            time % HOUR / MIN,
            time % MIN / 1000,
            time % 1000
        )
    }

    fn allowed(&self, p: &Value, day: i64) -> Option<bool> {
        let Some(filter) = p.get("filter") else {
            return Some(true);
        };
        if filter
            .as_object()?
            .keys()
            .any(|k| k != "day" && k != "inHoliday")
        {
            return None;
        }
        if filter.get("day").is_some() && filter.get("inHoliday").is_some() {
            return None;
        }
        if let Some(week) = filter.get("day") {
            let list = week.as_array()?;
            if list.is_empty() || list.iter().any(|i| unsigned(i).is_none_or(|n| n > 6)) {
                return None;
            }
            if !list.iter().any(|i| unsigned(i) == Some(weekday(day))) {
                return Some(false);
            }
        }
        if let Some(holiday) = filter.get("inHoliday") {
            return Some(holiday.as_bool()? == self.field(day, "holiday")?.as_bool()?);
        }
        Some(true)
    }

    pub fn range(&self, p: &Value, at: u64) -> Option<bool> {
        let t = self.start + at;
        let now = t % DAY;
        let a = instant(&p["start"])?;
        let b = instant(&p["end"])?;
        if a == b {
            return None;
        }
        let overnight = a > b;
        let inside = if overnight {
            now >= a || now < b
        } else {
            (a..b).contains(&now)
        };
        if !inside {
            return Some(false);
        }
        // The weekday of an overnight interval is that of its opening.
        self.allowed(p, (t / DAY) as i64 - i64::from(overnight && now < b))
    }

    pub fn boundaries(&self, p: &Value) -> Option<Vec<u64>> {
        let start = instant(&p["start"])?;
        let end = instant(&p["end"])?;
        if start == end {
            return None;
        }
        let mut result = Vec::new();
        for day in self.start / DAY..=(self.start + self.until) / DAY {
            for i in [start, end] {
                let t = day * DAY + i;
                if t > self.start && t <= self.start + self.until {
                    result.push(t - self.start);
                }
            }
        }
        Some(result)
    }
    pub fn alarms(&self, p: &Value) -> (Vec<u64>, bool) {
        let mut times = Vec::new();
        let mut complete = true;
        let offset = match p["type"].as_str() {
            Some("periodicAlarm") => 0,
            Some("sunset" | "sunrise") => match p.get("offset").map_or(Some(0), Value::as_i64) {
                Some(n @ -1440..=1440) => n * MIN as i64,
                _ => return (times, false),
            },
            _ => return (times, false),
        };
        // Solar offsets can carry a firing into the previous or following day.
        let first = (self.start as i64 - offset).div_euclid(DAY as i64);
        let last = ((self.start + self.until) as i64 - offset).div_euclid(DAY as i64);
        for day in first..=last {
            match self.allowed(p, day) {
                Some(true) => {}
                Some(false) => continue,
                None => {
                    complete = false;
                    continue;
                }
            }
            let t = if p["type"] == "periodicAlarm" {
                instant(p)
            } else {
                let key = if p["type"] == "sunrise" || p["isSunset"] == false {
                    "sunrise"
                } else {
                    "sunset"
                };
                self.field(day, key)
                    .and_then(Value::as_str)
                    .and_then(parse_time)
            };
            if let Some(t) = t {
                let at = day * DAY as i64 + t as i64 + offset - self.start as i64;
                if at >= 0 && at <= self.until as i64 {
                    times.push(at as u64)
                }
            } else {
                complete = false
            }
        }
        (times, complete)
    }
}
