//! When to offer an update check by itself: pure rules on day numbers (days since 1970-01-01 UTC), so they are tested with any date.
//!
//! The program never checks on its own. When this version is older than [`STALE_AFTER_DAYS`] and the person has not turned the
//! reminder off, it ASKS whether it may make one request ([`should_ask`]). "Ask me later" waits [`ASK_AGAIN_AFTER_DAYS`], a check the
//! person allowed waits [`AFTER_CHECK_DAYS`] before the next question.
//!
//! A wrong clock does no harm: a day before the release means "not old" (no question), a remembered day in the future (the clock was
//! ahead, or went back) counts as "long ago", so the question comes once more and the new day is remembered. Every question is at most
//! once per run (the app keeps that flag) and every answer stores a day, so nothing can repeat in a loop.

/// A version older than this many days is offered a check.
pub const STALE_AFTER_DAYS: i64 = 60;
/// After "Ask me later" the question waits this many days.
pub const ASK_AGAIN_AFTER_DAYS: i64 = 7;
/// After a check the person allowed, the next question waits this many days.
pub const AFTER_CHECK_DAYS: i64 = 30;

/// Seconds since 1970 to a day number (negative before 1970).
pub fn day_of_unix(secs: i64) -> i64 {
    secs.div_euclid(86_400)
}

/// Today by the computer's clock (`None` when the clock is before 1970 or unreadable).
pub fn today() -> Option<i64> {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(day_of_unix(i64::try_from(d.as_secs()).ok()?))
}

/// The day number of a calendar date (proleptic Gregorian, UTC).
pub fn day_of_date(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The day this copy was built (`NVP_BUILD_DAY`, set by `build.rs`; `None` when unknown).
pub fn build_day() -> Option<i64> {
    parse_build_day(env!("NVP_BUILD_DAY"))
}

fn parse_build_day(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok().filter(|d| *d > 0)
}

/// The first day of the month a `YEAR.MONTH.N[-tag]` version names (`26.11.1-alpha` = 2026-11-01).
pub fn version_day(version: &str) -> Option<i64> {
    let mut parts = version.trim().trim_start_matches('v').split(['.', '-']);
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(0..=9999).contains(&year) {
        return None;
    }
    let year = if year < 100 { 2000 + year } else { year };
    Some(day_of_date(year, month, 1))
}

/// The day this release counts from: the build day, but never before the month the version names (a stale build folder cannot make
/// a new version look old). `None` when neither is known.
pub fn release_day(build: Option<i64>, version: &str) -> Option<i64> {
    match (build, version_day(version)) {
        (Some(b), Some(v)) => Some(b.max(v)),
        (b, v) => b.or(v),
    }
}

/// The release day of the running program.
pub fn running_release_day(version: &str) -> Option<i64> {
    release_day(build_day(), version)
}

/// How many days old the release is today (`None`: unknown, or the clock is before the release).
pub fn age_days(release: Option<i64>, today: Option<i64>) -> Option<i64> {
    let age = today?.checked_sub(release?)?;
    (age >= 0).then_some(age)
}

/// Whether the release is older than [`STALE_AFTER_DAYS`].
pub fn is_stale(release: Option<i64>, today: Option<i64>) -> bool {
    age_days(release, today).is_some_and(|a| a > STALE_AFTER_DAYS)
}

/// What the person chose, as the settings keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reminder {
    /// "Remind me to check for updates when this version is over 60 days old" (off = "Never check automatically").
    pub enabled: bool,
    /// The day the question was last shown (and answered "Ask me later").
    pub last_asked: Option<i64>,
    /// The day of the last check the person allowed from the question.
    pub last_checked: Option<i64>,
}

impl Default for Reminder {
    fn default() -> Self {
        Reminder {
            enabled: true,
            last_asked: None,
            last_checked: None,
        }
    }
}

/// `wait` days have passed since `last` (a day in the future counts as passed: the clock was wrong).
fn waited(last: Option<i64>, today: i64, wait: i64) -> bool {
    match last {
        None => true,
        Some(d) if d > today => true,
        Some(d) => today.saturating_sub(d) >= wait,
    }
}

/// Whether to ask now: the reminder is on, the release is old by today's date, and the waits after the last question and the last
/// check are over.
pub fn should_ask(release: Option<i64>, today: Option<i64>, r: &Reminder) -> bool {
    let Some(t) = today else { return false };
    r.enabled
        && is_stale(release, today)
        && waited(r.last_asked, t, ASK_AGAIN_AFTER_DAYS)
        && waited(r.last_checked, t, AFTER_CHECK_DAYS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_days() {
        assert_eq!(day_of_date(1970, 1, 1), 0);
        assert_eq!(day_of_date(2000, 3, 1), 11_017);
        assert_eq!(day_of_date(2026, 11, 1), 20_758);
        assert_eq!(day_of_date(2024, 2, 29) + 1, day_of_date(2024, 3, 1));
        assert_eq!(day_of_date(1969, 12, 31), -1);
        assert_eq!(day_of_unix(1_700_000_000), 19_675);
        assert_eq!(day_of_unix(-1), -1);
        assert_eq!(version_day("26.11.1-alpha"), Some(day_of_date(2026, 11, 1)));
        assert_eq!(version_day("v27.1.3"), Some(day_of_date(2027, 1, 1)));
        assert_eq!(version_day("2026.12.1"), Some(day_of_date(2026, 12, 1)));
        assert_eq!(version_day("26.13.1"), None);
        assert_eq!(version_day("dev"), None);
        assert_eq!(parse_build_day("20800"), Some(20_800));
        assert_eq!(parse_build_day("0"), None);
        assert_eq!(parse_build_day("x"), None);
        assert!(
            build_day().is_some(),
            "build.rs puts the build day into the program"
        );
    }

    #[test]
    fn the_release_day_is_never_before_the_version_month() {
        let nov = day_of_date(2026, 11, 1);
        assert_eq!(release_day(Some(nov + 20), "26.11.1"), Some(nov + 20));
        assert_eq!(release_day(Some(nov - 400), "26.11.1"), Some(nov));
        assert_eq!(release_day(None, "26.11.1"), Some(nov));
        assert_eq!(release_day(Some(5), "dev"), Some(5));
        assert_eq!(release_day(None, "dev"), None);
    }

    #[test]
    fn a_version_is_old_after_sixty_days_and_a_wrong_clock_is_not_old() {
        let r = Some(day_of_date(2026, 11, 20));
        let day = |n: i64| r.map(|d| d + n);
        assert!(!is_stale(r, day(0)));
        assert!(!is_stale(r, day(60)));
        assert!(is_stale(r, day(61)));
        assert!(!is_stale(r, day(-500)), "a clock before the release");
        assert!(!is_stale(None, day(500)));
        assert!(!is_stale(r, None));
        assert_eq!(age_days(r, day(61)), Some(61));
        assert_eq!(age_days(r, day(-1)), None);
        assert_eq!(age_days(Some(i64::MIN), Some(i64::MAX)), None);
    }

    #[test]
    fn the_question_waits_after_later_and_after_a_check() {
        let r0 = day_of_date(2026, 11, 20);
        let rel = Some(r0);
        let t = r0 + 100;
        let on = Reminder::default();
        assert!(should_ask(rel, Some(t), &on));
        assert!(!should_ask(rel, Some(r0 + 30), &on), "not old yet");
        assert!(!should_ask(rel, None, &on), "no clock");
        let off = Reminder {
            enabled: false,
            ..on
        };
        assert!(!should_ask(rel, Some(t), &off), "never check automatically");
        // Ask me later: 7 days.
        let later = Reminder {
            last_asked: Some(t),
            ..on
        };
        assert!(!should_ask(rel, Some(t), &later));
        assert!(!should_ask(rel, Some(t + 6), &later));
        assert!(should_ask(rel, Some(t + 7), &later));
        // After a check: 30 days.
        let checked = Reminder {
            last_checked: Some(t),
            last_asked: Some(t),
            ..on
        };
        assert!(!should_ask(rel, Some(t + 7), &checked));
        assert!(!should_ask(rel, Some(t + 29), &checked));
        assert!(should_ask(rel, Some(t + 30), &checked));
        // A remembered day in the future (the clock went back): asked once more, no panic.
        let ahead = Reminder {
            last_asked: Some(t + 10_000),
            last_checked: Some(i64::MAX),
            ..on
        };
        assert!(should_ask(rel, Some(t), &ahead));
        let ancient = Reminder {
            last_asked: Some(i64::MIN),
            ..on
        };
        assert!(should_ask(rel, Some(t), &ancient));
    }
}
