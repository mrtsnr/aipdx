//! Record times as Unix milliseconds.
//!
//! A record keeps its time as RFC 3339 text, which Claude Code writes as
//! `2026-01-02T16:00:01.000Z`; the index keeps milliseconds since the Unix epoch, UTC.

/// Digits of the year, and of every other field of a date, a time or an offset.
const YEAR_DIGITS: usize = 4;
const FIELD_DIGITS: usize = 2;
/// Most digits of a fraction of a second; those past the milliseconds are dropped.
const MAX_FRACTION_DIGITS: usize = 9;
const DATE_SEPARATOR: &[u8] = b"-";
const TIME_SEPARATOR: &[u8] = b":";
const FRACTION_START: &[u8] = b".";
/// Between the date and the time, in either case.
const DATE_TIME_SEPARATOR: &[u8] = b"Tt";
/// What may follow the time: UTC in either case, or the sign of an offset.
const ZONE_STARTS: &[u8] = b"Zz+-";
const RADIX: i64 = 10;

const MS_PER_SECOND: i64 = 1_000;
const MS_PER_MINUTE: i64 = 60 * MS_PER_SECOND;
const MS_PER_HOUR: i64 = 60 * MS_PER_MINUTE;
const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;
const LAST_HOUR: i64 = 23;
const LAST_MINUTE: i64 = 59;
/// A leap second is refused.
const LAST_SECOND: i64 = 59;

const MONTHS: i64 = 12;
const FEBRUARY: i64 = 2;
const MARCH: i64 = 3;
const DAYS_PER_YEAR: i64 = 365;
const YEARS_PER_LEAP_YEAR: i64 = 4;
const YEARS_PER_CENTURY: i64 = 100;
/// The Gregorian calendar repeats every 400 years (an era) of 146 097 days.
const YEARS_PER_ERA: i64 = 400;
const DAYS_PER_ERA: i64 = 146_097;
/// Days from 0000-03-01, the start of an era, to 1970-01-01.
const DAYS_BEFORE_EPOCH: i64 = 719_468;

/// The time of `text` in milliseconds since the Unix epoch.
///
/// Reads `YYYY-MM-DDTHH:MM:SS`, then optionally a dot and 1 to 9 digits of a second,
/// then `Z` or an offset `+HH:MM` or `-HH:MM`; `T` and `Z` may be lowercase. Digits past
/// the milliseconds are dropped, not rounded. `None` for any other text, and for a
/// day that its month does not have, an hour past 23, a minute or second past 59.
pub(super) fn unix_ms(text: &str) -> Option<i64> {
    let mut cursor = Cursor(text.as_bytes());
    let year = cursor.number(YEAR_DIGITS)?;
    cursor.skip(DATE_SEPARATOR)?;
    let month = cursor.number(FIELD_DIGITS)?;
    cursor.skip(DATE_SEPARATOR)?;
    let day = cursor.number(FIELD_DIGITS)?;
    cursor.skip(DATE_TIME_SEPARATOR)?;
    let hour = cursor.number(FIELD_DIGITS)?;
    cursor.skip(TIME_SEPARATOR)?;
    let minute = cursor.number(FIELD_DIGITS)?;
    cursor.skip(TIME_SEPARATOR)?;
    let second = cursor.number(FIELD_DIGITS)?;
    let millis = cursor.fraction()?;
    let offset = cursor.offset()?;
    let valid = cursor.0.is_empty()
        && (1..=days_in_month(year, month)?).contains(&day)
        && hour <= LAST_HOUR
        && minute <= LAST_MINUTE
        && second <= LAST_SECOND;
    valid.then(|| {
        days_from_civil(year, month, day) * MS_PER_DAY
            + hour * MS_PER_HOUR
            + minute * MS_PER_MINUTE
            + second * MS_PER_SECOND
            + millis
            - offset
    })
}

/// Days of the month, or `None` when `month` is not one.
fn days_in_month(year: i64, month: i64) -> Option<i64> {
    (1..=MONTHS)
        .contains(&month)
        .then(|| days_from_civil(year, month + 1, 1) - days_from_civil(year, month, 1))
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar, after Howard
/// Hinnant's `days_from_civil`: a year is counted from 1 March, so that its leap day
/// comes last. Month 13 is January of the next year.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= FEBRUARY { year - 1 } else { year };
    let era = year.div_euclid(YEARS_PER_ERA);
    let year_of_era = year.rem_euclid(YEARS_PER_ERA);
    let month_from_march = (month + MONTHS - MARCH) % MONTHS;
    // Days of the months from March up to this one: 31, 30, 31, 30, 31 repeating.
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * DAYS_PER_YEAR + year_of_era / YEARS_PER_LEAP_YEAR
        - year_of_era / YEARS_PER_CENTURY
        + day_of_year;
    era * DAYS_PER_ERA + day_of_era - DAYS_BEFORE_EPOCH
}

/// The bytes of a time that are not read yet.
struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    /// Reads a number of exactly `digits` ASCII digits.
    fn number(&mut self, digits: usize) -> Option<i64> {
        let (head, rest) = self.0.split_at_checked(digits)?;
        let value = head.iter().try_fold(0, |value, byte| {
            byte.is_ascii_digit()
                .then(|| value * RADIX + i64::from(byte - b'0'))
        })?;
        self.0 = rest;
        Some(value)
    }

    /// Reads one byte of `allowed`.
    fn skip(&mut self, allowed: &[u8]) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        allowed.contains(first).then(|| {
            self.0 = rest;
            *first
        })
    }

    /// Reads the fraction of a second, if any, as milliseconds.
    fn fraction(&mut self) -> Option<i64> {
        if self.skip(FRACTION_START).is_none() {
            return Some(0);
        }
        let digits = self
            .0
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if !(1..=MAX_FRACTION_DIGITS).contains(&digits) {
            return None;
        }
        let mut scale = MS_PER_SECOND;
        let mut millis = 0;
        for _ in 0..digits {
            scale /= RADIX;
            millis += self.number(1)? * scale;
        }
        Some(millis)
    }

    /// Reads the zone as an offset from UTC in milliseconds.
    fn offset(&mut self) -> Option<i64> {
        let sign = match self.skip(ZONE_STARTS)? {
            b'+' => 1,
            b'-' => -1,
            _ => return Some(0),
        };
        let hours = self.number(FIELD_DIGITS)?;
        self.skip(TIME_SEPARATOR)?;
        let minutes = self.number(FIELD_DIGITS)?;
        (hours <= LAST_HOUR && minutes <= LAST_MINUTE)
            .then_some(sign * (hours * MS_PER_HOUR + minutes * MS_PER_MINUTE))
    }
}

#[cfg(test)]
mod tests;
