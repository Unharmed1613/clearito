//! The server only knows the month in which an account was last used.

const SECONDS_PER_DAY: i64 = 86_400;

/// year * 12 + month - 1, in UTC.
pub fn month_of(unix: i64) -> u32 {
    let days = unix.div_euclid(SECONDS_PER_DAY);
    // Close to the right month, then corrected.
    let mut month = (days * 12).div_euclid(366) + 1970 * 12;
    while first_day(month + 1) <= days {
        month += 1;
    }
    u32::try_from(month).unwrap_or(0)
}

/// First second of the month after `month`.
pub fn month_end(month: u32) -> i64 {
    first_day(i64::from(month) + 1) * SECONDS_PER_DAY
}

/// First second at which an account last opened in `month` is deleted: after three full months.
pub fn deletion_time(month: u32) -> i64 {
    first_day(i64::from(month) + 4) * SECONDS_PER_DAY
}

/// Days from 1970-01-01 to the first day of the month.
fn first_day(month: i64) -> i64 {
    const BEFORE: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let (year, month) = (month.div_euclid(12), month.rem_euclid(12));
    let leap_years_before =
        |y: i64| (y - 1).div_euclid(4) - (y - 1).div_euclid(100) + (y - 1).div_euclid(400);
    let is_leap = leap_years_before(year + 1) > leap_years_before(year);
    (year - 1970) * 365 + leap_years_before(year) - leap_years_before(1970)
        + BEFORE[month as usize]
        + i64::from(is_leap && month >= 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_full_months() {
        const JAN_1: i64 = 1_798_761_600; // 2027-01-01 00:00 UTC
        const FEB_1: i64 = JAN_1 + 31 * 86_400;
        const MAY_1: i64 = 1_809_129_600; // 2027-05-01 00:00 UTC
        for opened in [JAN_1, JAN_1 + 1_234_567, FEB_1 - 1] {
            assert_eq!(month_of(opened), 2027 * 12, "{opened}");
            assert_eq!(deletion_time(month_of(opened)), MAY_1);
        }
        assert_eq!(month_of(JAN_1 - 1), 2026 * 12 + 11);
        assert_eq!(month_end(2027 * 12), FEB_1);
        assert_eq!(month_of(FEB_1), 2027 * 12 + 1);
        // November 2026 -> 2027-03-01
        assert_eq!(deletion_time(2026 * 12 + 10), FEB_1 + 28 * 86_400);
    }

    #[test]
    fn leap_day_belongs_to_february() {
        const FEB_29: i64 = 1_835_395_200; // 2028-02-29 00:00 UTC
        assert_eq!(month_of(FEB_29), 2028 * 12 + 1);
        assert_eq!(month_of(FEB_29 + 86_400), 2028 * 12 + 2);
        // Last used in November 2027 -> 2028-03-01
        assert_eq!(deletion_time(2027 * 12 + 10), FEB_29 + 86_400);
    }
}
