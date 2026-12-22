//! Times as seconds since 1970, which is all that ages and cursors need.
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |d| d.as_secs())
}

/// Read a time such as `2026-01-31T10:00:00Z`, with a fraction or an offset.
pub fn parse(text: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        let digits = part.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| part.parse().ok())?
    };
    let bytes = text.as_bytes();
    if *bytes.get(4)? != b'-' || *bytes.get(7)? != b'-' || *bytes.get(13)? != b':' {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let rest = text.get(19..)?;
    let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes().first() {
        Some(sign @ (b'+' | b'-')) => {
            let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
            let hours: i64 = digits.get(..2)?.parse().ok()?;
            let minutes: i64 = digits.get(2..4)?.parse().ok()?;
            let seconds = hours * 3600 + minutes * 60;
            if *sign == b'+' { seconds } else { -seconds }
        }
        _ => 0,
    };
    // Days since 1970 in the proleptic Gregorian calendar, with years that
    // start in March so that the leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + day_of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

/// A short age such as `5m` or `3d`.
pub fn age(from: u64, now: u64) -> String {
    let seconds = now.saturating_sub(from);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        86_400..5_184_000 => format!("{}d", seconds / 86_400),
        5_184_000..31_536_000 => format!("{}mo", seconds / 2_592_000),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_with_fractions_and_offsets_are_the_same_moment() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("2000-02-29T12:00:00Z"), Some(951_825_600));
        for text in [
            "2026-12-22T09:19:21Z",
            "2026-12-22T09:19:21.123Z",
            "2026-12-22T18:19:21.000+09:00",
            "2026-12-22T04:49:21-0430",
        ] {
            assert_eq!(parse(text), Some(1_797_931_161), "{text}");
        }
        for text in ["", "yesterday", "2026-13-01T00:00:00Z", "2026-12-22"] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(age(100, 130), "now");
        assert_eq!(age(0, 7200), "2h");
        assert_eq!(age(50, 10), "now");
    }
}
