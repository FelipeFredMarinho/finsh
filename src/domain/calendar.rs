//! Brazilian national business-day calendar (ANBIMA-style national holidays).

use chrono::{Datelike, Days, NaiveDate, Weekday};

fn easter(year: i32) -> NaiveDate {
    // Anonymous Gregorian algorithm (Meeus/Jones/Butcher).
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    NaiveDate::from_ymd_opt(year, month as u32, day as u32).expect("valid easter date")
}

pub fn is_holiday(date: NaiveDate) -> bool {
    let fixed = matches!(
        (date.month(), date.day()),
        (1, 1) | (4, 21) | (5, 1) | (9, 7) | (10, 12) | (11, 2) | (11, 15) | (12, 25)
    ) || (date.month() == 11 && date.day() == 20 && date.year() >= 2024);
    if fixed {
        return true;
    }
    let e = easter(date.year());
    let offset = (date - e).num_days();
    // Carnival Monday/Tuesday, Good Friday, Corpus Christi.
    matches!(offset, -48 | -47 | -2 | 60)
}

pub fn is_business_day(date: NaiveDate) -> bool {
    !matches!(date.weekday(), Weekday::Sat | Weekday::Sun) && !is_holiday(date)
}

/// Business days in the half-open interval [from, to).
pub fn business_days(from: NaiveDate, to: NaiveDate) -> i64 {
    let mut n = 0;
    let mut d = from;
    while d < to {
        if is_business_day(d) {
            n += 1;
        }
        d = d + Days::new(1);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn easter_dates() {
        assert_eq!(easter(2024), d(2024, 3, 31));
        assert_eq!(easter(2025), d(2025, 4, 20));
        assert_eq!(easter(2026), d(2026, 4, 5));
    }

    #[test]
    fn movable_holidays() {
        assert!(is_holiday(d(2026, 2, 16))); // Carnival Monday
        assert!(is_holiday(d(2026, 2, 17))); // Carnival Tuesday
        assert!(is_holiday(d(2026, 4, 3))); // Good Friday
        assert!(is_holiday(d(2026, 6, 4))); // Corpus Christi
        assert!(!is_holiday(d(2026, 6, 5)));
    }

    #[test]
    fn counts_business_days() {
        // 2025: 261 weekdays minus 9 weekday holidays.
        assert_eq!(business_days(d(2025, 1, 1), d(2026, 1, 1)), 252);
        // Mon..Fri of a normal week.
        assert_eq!(business_days(d(2026, 3, 9), d(2026, 3, 16)), 5);
    }
}
