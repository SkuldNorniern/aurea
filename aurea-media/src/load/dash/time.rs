//! Lengths of time and dates, as XML writes them.

use core::time::Duration;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// A length such as `PT1H2M3.5S`.
pub(super) fn read_length(text: &str) -> Option<Duration> {
    let text = text.trim().strip_prefix('P')?;
    let (days, times) = text.split_once('T').unwrap_or((text, ""));
    let mut length = Duration::ZERO;
    // a year and a month are as long as they are on average
    let units = [('Y', 365 * DAY), ('M', 30 * DAY), ('D', DAY)];
    for (text, units) in [
        (days, units),
        (times, [('H', HOUR), ('M', MINUTE), ('S', 1)]),
    ] {
        let mut rest = text;
        for (unit, seconds) in units {
            if let Some((number, after)) = rest.split_once(unit) {
                let number = read_seconds(number)?;
                let part = number.checked_mul(u32::try_from(seconds).ok()?)?;
                length = length.checked_add(part)?;
                rest = after;
            }
        }
        if !rest.is_empty() {
            return None;
        }
    }
    Some(length)
}

/// A number with a fraction.
fn read_seconds(text: &str) -> Option<Duration> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = fraction.bytes().chain([b'0'; 9]).take(9);
    let nanoseconds = digits.into_iter().try_fold(0, |sum, digit| {
        digit
            .is_ascii_digit()
            .then(|| sum * 10 + u32::from(digit - b'0'))
    })?;
    let whole = if whole.is_empty() { "0" } else { whole };
    Some(Duration::new(whole.parse().ok()?, nanoseconds))
}

/// A date such as `2026-12-23T10:20:30Z`, from the start of 1970 on.
pub(super) fn read_date(text: &str) -> Option<Duration> {
    let (date, time) = text.trim().split_once('T')?;
    let zone = time.find(['Z', '+', '-']).unwrap_or(time.len());
    let (time, zone) = time.split_at(zone);
    let here = read_day(date)?.checked_add(read_clock(time)?)?;
    match zone.split_at_checked(1) {
        Some(("+", zone)) => here.checked_sub(read_clock(zone)?),
        Some(("-", zone)) => here.checked_add(read_clock(zone)?),
        _ => Some(here),
    }
}

/// When the day of `date` starts.
fn read_day(date: &str) -> Option<Duration> {
    let mut date = date.splitn(3, '-').map(|part| part.parse::<u64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let is_date =
        (1970..10_000).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    is_date.then(|| Duration::from_secs(days(year, month, day) * DAY))
}

/// The time since the start of a day, as in `10:20:30.5` or `10:20`.
fn read_clock(time: &str) -> Option<Duration> {
    let mut time = time.splitn(3, ':');
    let hours = time
        .next()?
        .parse::<u64>()
        .ok()
        .filter(|hours| *hours <= 24)?;
    let minutes = time
        .next()?
        .parse::<u64>()
        .ok()
        .filter(|minutes| *minutes < 60)?;
    let seconds = read_seconds(time.next().unwrap_or("0"))?;
    seconds.checked_add(Duration::from_secs(hours * HOUR + minutes * MINUTE))
}

/// The days from the start of 1970 to a date.
fn days(year: u64, month: u64, day: u64) -> u64 {
    // the leap day is the last of a year that starts in March
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let before = year * 365 + year / 4 - year / 100 + year / 400;
    // 719468 days are from the March of year 0 to 1970
    before + (month * 153 + 2) / 5 + day - 1 - 719_468
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::{read_date, read_length};

    #[test]
    fn lengths() {
        let cases = [
            ("PT0S", Some(0)),
            ("PT1H2M3.5S", Some(3_723_500)),
            ("P1DT.25S", Some(86_400_250)),
            ("PT", Some(0)),
            ("1S", None),
            ("PT5", None),
            ("PT-5S", None),
        ];
        for (text, length) in cases {
            assert_eq!(
                read_length(text),
                length.map(Duration::from_millis),
                "{text}"
            );
        }
    }

    #[test]
    fn dates() {
        let cases = [
            ("1970-01-01T00:00:00Z", Some(0)),
            ("2000-02-29T00:00:00Z", Some(951_782_400)),
            ("2000-03-01T00:00:00", Some(951_868_800)),
            ("2026-01-01T01:30:00+01:30", Some(1_767_225_600)),
            ("2025-12-31T23:00:00-01:00", Some(1_767_225_600)),
            ("2026-13-01T00:00:00Z", None),
            ("tomorrow", None),
        ];
        for (text, date) in cases {
            assert_eq!(read_date(text), date.map(Duration::from_secs), "{text}");
        }
    }
}
