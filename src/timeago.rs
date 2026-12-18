/// How long ago `then` was, at most 4 characters wide: `42s`, `5m`, `3h`,
/// `6d`, `3w`, `11mo`, `2y`. Both are nanoseconds since the Unix epoch.
pub fn ago(now: i64, then: i64) -> String {
    let secs = (now.saturating_sub(then) / 1_000_000_000).max(0);
    let days = secs / 86_400;
    match secs {
        0..60 => format!("{secs}s"),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ if days < 14 => format!("{days}d"),
        _ if days < 60 => format!("{}w", days / 7),
        _ if days < 730 => format!("{}mo", days / 30),
        _ => format!("{}y", (days / 365).min(999)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: i64 = 1_000_000_000;
    const DAY: i64 = 86_400 * SEC;

    #[test]
    fn picks_the_largest_unit_that_fits() {
        let now = 10_000 * DAY;
        let cases = [
            (0, "0s"),
            (59 * SEC, "59s"),
            (60 * SEC, "1m"),
            (3_599 * SEC, "59m"),
            (3_600 * SEC, "1h"),
            (DAY - SEC, "23h"),
            (DAY, "1d"),
            (13 * DAY, "13d"),
            (14 * DAY, "2w"),
            (59 * DAY, "8w"),
            (60 * DAY, "2mo"),
            (729 * DAY, "24mo"),
            (730 * DAY, "2y"),
            (9_000 * DAY, "24y"),
        ];
        for (age, want) in cases {
            assert_eq!(ago(now, now - age), want, "{age} ns ago");
        }
    }

    #[test]
    fn a_time_in_the_future_reads_as_now() {
        assert_eq!(ago(0, 5 * SEC), "0s");
        assert_eq!(ago(i64::MIN, i64::MAX), "0s");
    }

    #[test]
    fn never_wider_than_four_characters() {
        for age in [0, 59 * SEC, 23 * 3_600 * SEC, 729 * DAY, i64::MAX] {
            assert!(ago(i64::MAX, i64::MAX - age).len() <= 4);
        }
    }
}
