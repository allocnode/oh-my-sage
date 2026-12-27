//! Local calendar summaries over the complete retained window, before display limits.
use super::*;
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};

#[derive(Copy, Clone)]
pub(super) enum Bucket {
    Hour,
    Day,
    Month,
}
impl Bucket {
    pub(super) fn parse(args: &Value) -> Result<Option<Self>> {
        match args.get("bucket") {
            None => Ok(None),
            Some(v) => Ok(Some(match v.as_str() {
                Some("hour") => Self::Hour,
                Some("day") => Self::Day,
                Some("month") => Self::Month,
                _ => return Err(Error::Invalid("bucket")),
            })),
        }
    }
    pub(super) fn period(self, at: u64) -> Option<(String, u64, u64)> {
        let zone = TimeZone::fixed(Offset::constant(8));
        let local = zone.to_datetime(Timestamp::from_millisecond(at.try_into().ok()?).ok()?);
        let date = local.date();
        let mut start = at.saturating_add(8 * 60 * MINUTE);
        start -= start % DAY;
        let (name, end) = match self {
            Self::Hour => {
                start += local.hour() as u64 * 60 * MINUTE;
                (
                    format!("{date}T{:02}:00", local.hour()),
                    start + 60 * MINUTE,
                )
            }
            Self::Day => (date.to_string(), start + DAY),
            Self::Month => {
                start -= (date.day() as u64 - 1) * DAY;
                (
                    format!("{:04}-{:02}", date.year(), date.month()),
                    start + date.days_in_month() as u64 * DAY,
                )
            }
        };
        Some((
            name,
            start.saturating_sub(8 * 60 * MINUTE),
            end.saturating_sub(8 * 60 * MINUTE),
        ))
    }
}
pub(super) fn quality(points: &[Arc<Sample>], stat: &mut Value) {
    let Some(last) = points.last() else { return };
    let battery = matches!(last.name.as_deref(), Some("battery-level" | "battery"));
    let bounds = match last.name.as_deref() {
        Some("relative-humidity" | "battery-level" | "battery") => Some((0., 100.)),
        Some("temperature") if matches!(last.unit.as_deref(), Some("celsius" | "°C")) => {
            Some((-60., 100.))
        }
        _ => None,
    };
    let mut valid = vec![];
    let mut suspicious = 0;
    let mut unavailable = 0;
    for sample in points {
        if matches!(sample.value, Err("offline" | "timeout" | "unavailable")) {
            unavailable += 1;
        }
        if let Ok(v) = &sample.value
            && let Some(n) = v.as_f64()
            && sample.unit == last.unit
            && sample.name == last.name
        {
            if bounds.is_some_and(|(a, b)| n < a || n > b) {
                suspicious += 1;
                continue;
            }
            valid.push((sample.time(), n));
        }
    }
    stat["unavailableSamples"] = json!(unavailable);
    stat["suspectSamples"] = json!(suspicious);
    if battery && let (Some(&(at, a)), Some(&(end, b))) = (valid.first(), valid.last()) {
        let rises = valid.windows(2).filter(|p| p[1].1 - p[0].1 >= 10.).count();
        stat["batteryTrend"] = json!({"first":a,"latest":b,"lastValidAt":end,"lowAtLastSample":b<=20.,"deltaPoints":b-a,"possibleReplacements":rises,
            "dailyDrop":(rises==0 && end-at>=DAY && b<=a).then(||(a-b)*DAY as f64/(end-at) as f64)});
    }
}
pub(super) fn summarize(
    series: &BTreeMap<Port, Vec<Arc<Sample>>>,
    bucket: Bucket,
    since: u64,
    now: u64,
) -> Value {
    let mut items = vec![];
    let mut truncated = false;
    let mut budget = 180_000;
    'outer: for (port, rows) in series {
        // Newest first. A bucket only gets duration credit from pairs observed inside it.
        let mut end = rows.len();
        while end > 0 {
            let Some((label, lo, hi)) = bucket.period(rows[end - 1].time()) else {
                truncated = true;
                break;
            };
            let start = rows[..end].partition_point(|x| x.time() < lo);
            if start == end {
                truncated = true;
                break;
            }
            let mut row = statistics(
                port,
                &rows[start..end],
                hi.min(now).saturating_sub(lo.max(since)),
            );
            row["period"] = json!(label);
            row["partialWindow"] = json!(lo < since || hi > now);
            if !append(&mut items, &mut budget, row) {
                truncated = true;
                break 'outer;
            }
            end = start;
        }
    }
    json!({"timezone":"UTC+08:00","interval":match bucket{Bucket::Hour=>"hour",Bucket::Day=>"day",Bucket::Month=>"month"},
        "count":items.len(),"items":items,"truncated":truncated,"emptyPeriodsOmitted":true,"durationWithinPeriodOnly":true})
}
#[test]
fn shanghai_boundaries() {
    assert_eq!(
        Bucket::Day.period(16 * 60 * MINUTE).unwrap().0,
        "1970-01-02"
    );
    assert_eq!(Bucket::Hour.period(0).unwrap().0, "1970-01-01T08:00");
    let (_, a, b) = Bucket::Month.period(1708000000000).unwrap();
    assert_eq!(b - a, 29 * DAY);
}
#[test]
fn depleted_replaced_invalid() {
    let samples = [98, 10, 100, 110]
        .into_iter()
        .enumerate()
        .map(|(i, b)| {
            Arc::new(Sample::new(
                &json!({"name":"battery-level","value":b}),
                i as u64 * DAY,
            ))
        })
        .collect::<Vec<_>>();
    let mut stat = json!({});
    quality(&samples, &mut stat);
    assert_eq!(stat["suspectSamples"], 1);
    assert_eq!(stat["batteryTrend"]["possibleReplacements"], 1);
    assert!(stat["batteryTrend"]["dailyDrop"].is_null());
}
