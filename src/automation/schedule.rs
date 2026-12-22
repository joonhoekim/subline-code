//! When an automation is due. All of it is a function of the times it is
//! given, so that a test or a late scheduler can ask about any moment.
use jiff::{
    Timestamp, ToSpan, ZonedDateTime,
    civil::{Date, DateTime},
    tz::{AmbiguousOffset, TimeZone},
};

/// A leap day can be eight years away.
const HORIZON: usize = 9 * 366;
const LONGEST: i64 = 366 * 24 * 60;

#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    Cron(Box<Cron>),
    /// Minutes between runs, counted from the moment the schedule was set.
    Every(i64),
    Once(DateTime),
}

#[derive(Clone, Debug)]
pub struct Schedule {
    pub rule: Rule,
    /// None follows the time zone of the computer.
    pub zone: Option<String>,
    tz: TimeZone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cron {
    text: String,
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// A day must match both day fields when one of them starts with `*`,
    /// and either of them otherwise.
    both_days: bool,
}

fn number(word: &str, names: &[&str], base: u32) -> Option<u32> {
    if word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok();
    }
    let i = names.iter().position(|n| n.eq_ignore_ascii_case(word))?;
    Some(i as u32 + base)
}

fn field(text: &str, low: u32, high: u32, names: &[&str]) -> Option<u64> {
    let mut bits = 0;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, Some(number(step, &[], 0).filter(|s| *s > 0)?)),
            None => (part, None),
        };
        let (from, to) = if range == "*" {
            (low, high)
        } else if let Some((from, to)) = range.split_once('-') {
            (number(from, names, low)?, number(to, names, low)?)
        } else {
            let from = number(range, names, low)?;
            (from, if step.is_some() { high } else { from })
        };
        if from < low || to > high || from > to {
            return None;
        }
        for i in (from..=to).step_by(step.unwrap_or(1) as usize) {
            bits |= 1 << i;
        }
    }
    Some(bits)
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Cron {
    pub fn parse(text: &str) -> Result<Self, String> {
        let words: Vec<_> = text.split_whitespace().collect();
        let long = match words[..] {
            ["@hourly"] => "0 * * * *",
            ["@daily"] => "0 0 * * *",
            ["@weekly"] => "0 0 * * 0",
            ["@monthly"] => "0 0 1 * *",
            ["@yearly"] => "0 0 1 1 *",
            _ => text,
        };
        let fields: Vec<_> = long.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(format!(
                "Expected five cron fields in {text:?}: minute, hour, day, month, weekday"
            ));
        };
        let read = |name: &str, value: &str, low, high, names: &[&str]| {
            field(value, low, high, names).ok_or_else(|| {
                format!("Cannot read the cron {name} {value:?}. Use {low} to {high}")
            })
        };
        let mut weekdays = read("weekday", weekday, 0, 7, &DAYS)?;
        // Sunday has two numbers.
        weekdays |= weekdays >> 7;
        Ok(Self {
            text: words.join(" "),
            minutes: read("minute", minute, 0, 59, &[])?,
            hours: read("hour", hour, 0, 23, &[])?,
            days: read("day", day, 1, 31, &[])?,
            months: read("month", month, 1, 12, &MONTHS)?,
            weekdays: weekdays & 0x7f,
            both_days: day.starts_with('*') || weekday.starts_with('*'),
        })
    }

    fn on(&self, date: Date) -> bool {
        let has = |bits: u64, i: i8| bits >> i & 1 == 1;
        let day = has(self.days, date.day());
        let weekday = has(self.weekdays, date.weekday().to_sunday_zero_offset());
        has(self.months, date.month())
            && if self.both_days {
                day && weekday
            } else {
                day || weekday
            }
    }

    /// The moments of one date. A schedule for every hour goes by elapsed
    /// time: it keeps running through a repeated hour and has nothing to do
    /// in one the clocks skip. A chosen hour runs once: at its first pass, or
    /// as soon as the skipped time is over.
    fn moments(&self, date: Date, tz: &TimeZone) -> Vec<Timestamp> {
        let every_hour = self.hours == (1 << 24) - 1;
        let mut found = vec![];
        for hour in (0..24).filter(|h| self.hours >> h & 1 == 1) {
            for minute in (0..60).filter(|m| self.minutes >> m & 1 == 1) {
                moments(date.at(hour, minute, 0, 0), tz, every_hour, &mut found);
            }
        }
        found
    }
}

fn moments(at: DateTime, tz: &TimeZone, elapsed: bool, found: &mut Vec<Timestamp>) {
    match tz.to_ambiguous_timestamp(at).offset() {
        AmbiguousOffset::Unambiguous { offset } => found.extend(offset.to_timestamp(at)),
        AmbiguousOffset::Fold { before, after } => {
            found.extend(before.to_timestamp(at));
            if elapsed {
                found.extend(after.to_timestamp(at));
            }
        }
        AmbiguousOffset::Gap { after, .. } if !elapsed => {
            // With the later offset the skipped time lies before the change.
            if let Ok(before) = after.to_timestamp(at) {
                found.extend(tz.following(before).next().map(|t| t.timestamp()));
            }
        }
        AmbiguousOffset::Gap { .. } => {}
    }
}

/// `30m`, `6h` or a number of minutes, as minutes.
pub fn minutes(text: &str) -> Result<i64, String> {
    let text = text.trim();
    let (digits, unit) = match text.strip_suffix('h') {
        Some(digits) => (digits, 60),
        None => (text.strip_suffix('m').unwrap_or(text), 1),
    };
    let count = digits
        .parse::<i64>()
        .ok()
        .filter(|_| !digits.starts_with('+'));
    count
        .and_then(|n| n.checked_mul(unit))
        .filter(|n| (1..=LONGEST).contains(n))
        .ok_or_else(|| format!("Cannot read {text:?}. Use minutes or hours such as 30m or 6h"))
}

pub fn length(minutes: i64) -> String {
    if minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

fn once(text: &str) -> Result<DateTime, String> {
    let wrong = || format!("Cannot read the time {text:?}. Use one such as 2030-01-31 09:00");
    let (date, time) = text.trim().split_once([' ', 'T']).ok_or_else(wrong)?;
    if !(4..=5).contains(&time.len()) || !date.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(wrong());
    }
    format!("{date}T{time:0>5}:00").parse().map_err(|_| wrong())
}

impl Schedule {
    pub fn new(rule: Rule, zone: Option<String>) -> Result<Self, String> {
        let tz = match &zone {
            None => TimeZone::system(),
            Some(name) => TimeZone::get(name).map_err(|_| {
                format!("Unknown time zone {name:?}. Use a name such as Europe/Berlin")
            })?,
        };
        Ok(Self { rule, zone, tz })
    }

    pub fn cron(text: &str) -> Result<Rule, String> {
        Cron::parse(text).map(|c| Rule::Cron(Box::new(c)))
    }

    pub fn every(text: &str) -> Result<Rule, String> {
        minutes(text).map(Rule::Every)
    }

    pub fn once(text: &str) -> Result<Rule, String> {
        once(text).map(Rule::Once)
    }

    /// The first time after `after`. `since` is when the schedule was set.
    pub fn next(&self, after: Timestamp, since: Timestamp) -> Option<Timestamp> {
        match &self.rule {
            Rule::Every(minutes) => {
                let step = minutes * 60;
                let passed = (after.as_second() - since.as_second()).div_euclid(step);
                let count = (passed + 1).max(1);
                Timestamp::from_second(since.as_second() + count * step).ok()
            }
            Rule::Once(at) => self.at(*at).filter(|t| *t > after),
            Rule::Cron(cron) => {
                // One day more on each side, because a change of the clocks
                // can move a time over midnight.
                let start = self.date(after).yesterday().ok()?;
                let mut found: Option<Timestamp> = None;
                for date in start.series(1.day()).take(HORIZON) {
                    let last = found.is_some();
                    if cron.on(date) {
                        let times = cron.moments(date, &self.tz);
                        let first = times.into_iter().filter(|t| *t > after).min();
                        found = found.into_iter().chain(first).min();
                    }
                    if last {
                        break;
                    }
                }
                found
            }
        }
    }

    /// The last time after `after` and not later than `until`.
    pub fn last(&self, after: Timestamp, until: Timestamp, since: Timestamp) -> Option<Timestamp> {
        match &self.rule {
            Rule::Every(minutes) => {
                let step = minutes * 60;
                let count = (until.as_second() - since.as_second()).div_euclid(step);
                let last = Timestamp::from_second(since.as_second() + count * step).ok()?;
                (count > 0 && last > after).then_some(last)
            }
            Rule::Once(at) => self.at(*at).filter(|t| *t > after && *t <= until),
            Rule::Cron(cron) => {
                let end = self.date(after).yesterday().ok()?;
                let start = self.date(until).tomorrow().ok()?;
                let mut found: Option<Timestamp> = None;
                for date in start.series(-1.day()).take_while(|d| *d >= end) {
                    let last = found.is_some();
                    if cron.on(date) {
                        let times = cron.moments(date, &self.tz);
                        let times = times.into_iter().filter(|t| *t > after && *t <= until);
                        found = found.into_iter().chain(times).max();
                    }
                    if last {
                        break;
                    }
                }
                found
            }
        }
    }

    fn at(&self, at: DateTime) -> Option<Timestamp> {
        let mut found = vec![];
        moments(at, &self.tz, false, &mut found);
        found.pop()
    }

    fn date(&self, at: Timestamp) -> Date {
        self.tz.to_datetime(at).date()
    }

    /// Changes when the times do. A run is never made up for times from
    /// before such a change.
    pub fn key(&self) -> String {
        let rule = match &self.rule {
            Rule::Cron(cron) => format!("cron {}", cron.text),
            Rule::Every(minutes) => format!("every {}", length(*minutes)),
            Rule::Once(at) => format!("at {}", at.strftime("%Y-%m-%d %H:%M")),
        };
        match &self.zone {
            Some(zone) if !matches!(self.rule, Rule::Every(_)) => format!("{rule} {zone}"),
            _ => rule,
        }
    }
}

impl PartialEq for Schedule {
    fn eq(&self, other: &Self) -> bool {
        self.rule == other.rule && self.zone == other.zone
    }
}

/// Kept times are seconds since 1970.
pub fn second(at: i64) -> Timestamp {
    Timestamp::from_second(at).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// A moment on the clock of the computer.
pub fn local(at: Timestamp) -> ZonedDateTime {
    at.to_zoned_datetime(TimeZone::system())
}

/// For a person, in local time.
pub fn show(at: Timestamp) -> String {
    local(at).strftime("%a %Y-%m-%d %H:%M").to_string()
}

/// Short, for a column: up to twelve characters.
pub fn brief(at: Timestamp, now: Timestamp) -> String {
    let (at, now) = (local(at), local(now));
    let days = (at.timestamp().as_second() - now.timestamp().as_second()).abs() / 86_400;
    let form = if at.date() == now.date() {
        "%H:%M"
    } else if days < 6 {
        "%a %H:%M"
    } else if at.year() == now.year() {
        "%b %d %H:%M"
    } else {
        "%Y-%m-%d"
    };
    at.strftime(form).to_string()
}

/// For a program: local time with its offset.
pub fn stamp(at: Timestamp) -> String {
    local(at).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn cron(text: &str, zone: &str) -> Schedule {
        Schedule::new(Schedule::cron(text).unwrap(), Some(zone.into())).unwrap()
    }

    /// The next `n` times, checked against looking back at each of them.
    fn times(s: &Schedule, from: &str, n: usize) -> Vec<String> {
        let since = at(from);
        let mut now = since;
        let mut found = vec![];
        for _ in 0..n {
            let next = s.next(now, since).unwrap();
            assert_eq!(s.last(now, next, since), Some(next));
            assert_eq!(s.last(now, next - 1.second(), since), None);
            found.push(next.to_string());
            now = next;
        }
        assert_eq!(s.last(since, now, since), Some(now));
        found
    }

    #[test]
    fn fields_take_names_ranges_steps_and_either_day() {
        let utc = |text: &str, from: &str, n| times(&cron(text, "UTC"), from, n);
        assert_eq!(
            utc("*/20 9-10 * * *", "2026-01-01T09:30:00Z", 4),
            [
                "2026-01-01T09:40:00Z",
                "2026-01-01T10:00:00Z",
                "2026-01-01T10:20:00Z",
                "2026-01-01T10:40:00Z"
            ]
        );
        // 2026-01-02 is a Friday.
        assert_eq!(
            utc("0 9 * JAN mon-fri", "2026-01-02T09:00:00Z", 1),
            ["2026-01-05T09:00:00Z"]
        );
        for sunday in ["0", "7", "sun"] {
            let text = format!("0 0 * * {sunday}");
            let next = utc(&text, "2026-01-01T00:00:00Z", 1);
            assert_eq!(next, ["2026-01-04T00:00:00Z"]);
        }
        // The 10th, or a Monday.
        assert_eq!(
            utc("0 0 10 * 1", "2026-01-05T00:00:00Z", 2),
            ["2026-01-10T00:00:00Z", "2026-01-12T00:00:00Z"]
        );
        // An odd day that is also a Monday.
        assert_eq!(
            utc("0 0 */2 * 1", "2026-01-05T00:00:00Z", 1),
            ["2026-01-19T00:00:00Z"]
        );
        assert_eq!(
            utc("0 0 29 2 *", "2096-03-01T00:00:00Z", 1),
            ["2104-02-29T00:00:00Z"]
        );
        assert_eq!(
            utc("@weekly", "2026-01-01T00:00:00Z", 1),
            ["2026-01-04T00:00:00Z"]
        );
        let never = cron("0 0 31 2 *", "UTC");
        assert_eq!(
            never.next(at("2026-01-01T00:00:00Z"), at("2026-01-01T00:00:00Z")),
            None
        );
        for wrong in [
            "",
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "5-1 * * * *",
            "*/0 * * * *",
            "a * * * *",
            "1,,2 * * * *",
            "-1 * * * *",
            "@reboot",
        ] {
            assert!(Cron::parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_short_time_says_the_day_only_where_it_is_another() {
        let noon = local(second(1_800_000_000))
            .date()
            .to_datetime(jiff::civil::time(12, 0, 0, 0));
        let noon = TimeZone::system().to_timestamp(noon).unwrap();
        let show = |hours: i64| brief(noon + jiff::SignedDuration::from_hours(hours), noon);
        assert_eq!(show(0), "12:00");
        assert_eq!(show(24).split(' ').count(), 2);
        assert_eq!(show(24 * 9).split(' ').count(), 3);
        assert_eq!(show(24 * 400).split('-').count(), 3);
        assert!(
            [0, 24, 24 * 9, 24 * 400]
                .iter()
                .all(|h| show(*h).len() <= 12)
        );
    }

    #[test]
    fn a_chosen_hour_runs_once_when_the_clocks_change() {
        // Berlin skips 02:00 to 03:00 on 29 March 2026.
        assert_eq!(
            times(
                &cron("30 2 * * *", "Europe/Berlin"),
                "2026-03-28T00:00:00Z",
                3
            ),
            [
                "2026-03-28T01:30:00Z",
                "2026-03-29T01:00:00Z",
                "2026-03-30T00:30:00Z"
            ]
        );
        // It has 02:00 to 03:00 twice on 25 October 2026.
        assert_eq!(
            times(
                &cron("30 2 * * *", "Europe/Berlin"),
                "2026-10-24T12:00:00Z",
                2
            ),
            ["2026-10-25T00:30:00Z", "2026-10-26T01:30:00Z"]
        );
        // Several skipped times are one run.
        assert_eq!(
            times(
                &cron("*/10 2 * * *", "Europe/Berlin"),
                "2026-03-28T01:50:00Z",
                2
            ),
            ["2026-03-29T01:00:00Z", "2026-03-30T00:00:00Z"]
        );
        let once = Schedule::once("2026-03-29 02:30").unwrap();
        let once = Schedule::new(once, Some("Europe/Berlin".into())).unwrap();
        assert_eq!(
            once.next(at("2026-03-01T00:00:00Z"), at("2026-03-01T00:00:00Z")),
            Some(at("2026-03-29T01:00:00Z"))
        );
    }

    #[test]
    fn every_hour_follows_elapsed_time_when_the_clocks_change() {
        assert_eq!(
            times(
                &cron("30 * * * *", "Europe/Berlin"),
                "2026-03-29T00:00:00Z",
                3
            ),
            [
                "2026-03-29T00:30:00Z",
                "2026-03-29T01:30:00Z",
                "2026-03-29T02:30:00Z"
            ]
        );
        assert_eq!(
            times(
                &cron("30 * * * *", "Europe/Berlin"),
                "2026-10-24T23:40:00Z",
                3
            ),
            [
                "2026-10-25T00:30:00Z",
                "2026-10-25T01:30:00Z",
                "2026-10-25T02:30:00Z"
            ]
        );
        // Half an hour, and a change at midnight.
        assert_eq!(
            times(
                &cron("0 2 * * *", "Australia/Lord_Howe"),
                "2026-10-03T00:00:00Z",
                2
            ),
            ["2026-10-03T15:30:00Z", "2026-10-04T15:00:00Z"]
        );
        assert_eq!(
            times(
                &cron("0 0 * * *", "America/Havana"),
                "2026-03-07T12:00:00Z",
                2
            ),
            ["2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z"]
        );
    }

    #[test]
    fn intervals_count_from_the_moment_they_were_set() {
        let every = Schedule::new(Schedule::every("90m").unwrap(), None).unwrap();
        assert_eq!(
            times(&every, "2026-03-29T00:10:00Z", 2),
            ["2026-03-29T01:40:00Z", "2026-03-29T03:10:00Z"]
        );
        let since = at("2026-01-01T00:00:00Z");
        let late = at("2026-01-10T00:29:00Z");
        assert_eq!(
            every.last(since, late, since),
            Some(at("2026-01-10T00:00:00Z"))
        );
        // The clock was set back.
        assert_eq!(
            every.next(at("2025-12-01T00:00:00Z"), since),
            Some(at("2026-01-01T01:30:00Z"))
        );
        assert_eq!(minutes("6h"), Ok(360));
        assert_eq!(minutes(" 45 "), Ok(45));
        for wrong in ["", "0", "-5m", "+5", "1.5h", "2d", "h", "9999999h", "５m"] {
            assert!(minutes(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_single_time_is_checked_and_comes_once() {
        let rule = Schedule::once("2026-05-01 9:05").unwrap();
        let once = Schedule::new(rule, Some("Asia/Seoul".into())).unwrap();
        let start = at("2026-04-01T00:00:00Z");
        let due = at("2026-05-01T00:05:00Z");
        assert_eq!(once.next(start, start), Some(due));
        assert_eq!(once.next(due, start), None);
        assert_eq!(once.key(), "at 2026-05-01 09:05 Asia/Seoul");
        for wrong in [
            "",
            "tomorrow",
            "2026-05-01",
            "2026-02-30 09:00",
            "2026-05-01 25:00",
            "2026-05-01 09:00 +09:00",
        ] {
            assert!(Schedule::once(wrong).is_err(), "{wrong:?}");
        }
        let unknown = Schedule::new(Rule::Every(1), Some("Mars/Base".into()));
        assert!(unknown.unwrap_err().contains("Mars/Base"));
    }
}
