//! Time: the package clock, ISO-8601 durations with PHP's arithmetic, the wall clock (local times
//! in IANA zones with the DST gap refused and an overlap read as its first occurrence), schedule
//! resolution and reminder due times. Every stored instant is UTC on whole seconds.

use std::fmt::Write as _;
use std::sync::LazyLock;

use laravel::time::civil::{Date, DateTime};
use laravel::time::tz::{AmbiguousOffset, TimeZone};
use laravel::time::{SignedDuration, Timestamp};
use regex::Regex;

use crate::error::EventsError;

static ISO: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^P(\d+Y)?(\d+M)?(\d+W)?(\d+D)?(?:T(\d+H)?(\d+M)?(\d+S)?)?$").ok());
static LENIENT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(\d+(?:\.\d+)?)\s*([a-z]+)\s*,?\s*").ok());
static WALL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(\d{4})-(\d{1,2})-(\d{1,2})(?:[T ](\d{1,2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?)?\s*(Z|UTC|GMT|[+-]\d{2}(?::?\d{2})?)?$",
    )
    .ok()
});
static DAY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").ok());

const DAY_SECONDS: i64 = 86_400;

/// The largest value of each duration part jiff can add (its `Span` limits, about 20,000 years
/// each): a part past it is no duration this package accepts.
const LIMITS: [i64; 6] = [19_998, 239_976, 7_304_484, 175_307_616, 10_518_456_960, 631_107_417_600];

/// Now, in UTC, truncated to the second (test time travel included): the package's only clock.
#[must_use]
pub fn now() -> Timestamp {
    second(laravel::now().timestamp())
}

/// `instant` truncated to the whole second.
#[must_use]
pub fn second(instant: Timestamp) -> Timestamp {
    Timestamp::from_second(instant.as_second()).unwrap_or(instant)
}

/// `instant` as `2026-07-01T17:00:00Z`.
#[must_use]
pub fn zulu(instant: Timestamp) -> String {
    instant
        .to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// `instant` as `2026-07-01T17:00:00+00:00` (PHP's `toIso8601String()` in UTC).
#[must_use]
pub fn iso(instant: Timestamp) -> String {
    instant
        .to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y-%m-%dT%H:%M:%S+00:00")
        .to_string()
}

/// `instant` in `zone` as `2026-07-01T19:00:00+02:00`.
#[must_use]
pub fn iso_in(instant: Timestamp, zone: &str) -> String {
    let zoned = instant.to_zoned_datetime(self::zone(zone));
    zoned.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// The zone of an IANA name, or UTC. A name of PHP's `ALL_WITH_BC` list resolves on every host
/// (a link the host's tz database lacks comes from the bundled IANA copy), never as UTC.
#[must_use]
pub fn zone(name: &str) -> TimeZone {
    package_toolkit_for_rust_laravel::timezone::get_with_bc(name)
        .or_else(|| TimeZone::get(name).ok())
        .unwrap_or(TimeZone::UTC)
}

/// Whether `name` is an IANA timezone (the PHP `Timezones::isValid`): a name of PHP's
/// `DateTimeZone::listIdentifiers(ALL_WITH_BC)`, backward-compatible links such as `Europe/Kiev`
/// included, in its exact spelling, never an offset. It reads PHP's list, not the host's time zone
/// database, which may lack the links or hold extra files.
#[must_use]
pub fn is_valid_zone(name: &str) -> bool {
    package_toolkit_for_rust_laravel::timezone::is_valid_with_bc(name)
}

/// The local calendar date of `instant` in `zone` as `Y-m-d`.
#[must_use]
pub fn local_date(instant: Timestamp, zone: &str) -> String {
    instant
        .to_zoned_datetime(self::zone(zone))
        .strftime("%Y-%m-%d")
        .to_string()
}

/// `instant` formatted with a strftime pattern in `zone`.
#[must_use]
pub fn format_in(instant: Timestamp, zone: &str, pattern: &str) -> String {
    instant
        .to_zoned_datetime(self::zone(zone))
        .strftime(pattern)
        .to_string()
}

/// An ISO-8601 duration (`PT2H`, `P1DT2H`, `P1W`), with PHP's arithmetic: weeks count as days,
/// the calendar part (years, months, days) moves the wall clock in a zone (months overflow:
/// Jan 31 + `P1M` = Mar 3), the time part is elapsed time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct IsoDuration {
    /// Years.
    pub years: i64,
    /// Months.
    pub months: i64,
    /// Days, weeks included (`P1W` is 7 days).
    pub days: i64,
    /// Hours.
    pub hours: i64,
    /// Minutes.
    pub minutes: i64,
    /// Seconds.
    pub seconds: i64,
}

impl IsoDuration {
    /// A duration of `hours` hours.
    #[must_use]
    pub const fn hours(hours: i64) -> Self {
        Self {
            years: 0,
            months: 0,
            days: 0,
            hours,
            minutes: 0,
            seconds: 0,
        }
    }

    /// A duration of `minutes` minutes.
    #[must_use]
    pub const fn minutes(minutes: i64) -> Self {
        Self {
            years: 0,
            months: 0,
            days: 0,
            hours: 0,
            minutes,
            seconds: 0,
        }
    }

    /// A duration of `days` days.
    #[must_use]
    pub const fn days(days: i64) -> Self {
        Self {
            years: 0,
            months: 0,
            days,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }

    /// A strict ISO-8601 duration (the PHP `Durations::iso`), or `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let captures = ISO.as_ref()?.captures(text)?;
        if text == "P" || text.ends_with('T') {
            return None;
        }
        let number = |index: usize| -> Option<i64> {
            captures.get(index).map_or(Some(0), |found| {
                let digits = found.as_str();
                digits[..digits.len() - 1].parse::<i64>().ok()
            })
        };
        let parsed = Self {
            years: number(1)?,
            months: number(2)?,
            days: number(3)?.checked_mul(7)?.checked_add(number(4)?)?,
            hours: number(5)?,
            minutes: number(6)?,
            seconds: number(7)?,
        };
        parsed.in_range().then_some(parsed)
    }

    /// Whether every part is within what jiff can add: a longer one (`P7304485D`, `P20000Y`)
    /// would panic in its span arithmetic.
    #[must_use]
    pub fn in_range(&self) -> bool {
        [
            self.years,
            self.months,
            self.days,
            self.hours,
            self.minutes,
            self.seconds,
        ]
        .iter()
        .zip(LIMITS)
        .all(|(part, limit)| part.unsigned_abs() <= limit.unsigned_abs())
    }

    /// An ISO-8601 duration or a free-text one (`3 hours`, `90 minutes`, `1 day 2 hours`, `2h`),
    /// longer than zero (the PHP `Durations::lenient`), or `None`.
    #[must_use]
    pub fn lenient(text: &str) -> Option<Self> {
        let parsed = Self::parse(text).or_else(|| Self::free_text(text))?;
        (parsed.total_seconds() > 0).then_some(parsed)
    }

    fn free_text(text: &str) -> Option<Self> {
        let regex = LENIENT.as_ref()?;
        let mut rest = text.trim();
        if rest.is_empty() {
            return None;
        }
        let mut total = Self::default();
        while !rest.is_empty() {
            let captures = regex.captures(rest)?;
            let whole = captures.get(0)?.as_str().len();
            let amount: f64 = captures.get(1)?.as_str().parse().ok()?;
            let unit = captures.get(2)?.as_str().to_ascii_lowercase();
            let seconds_per: Option<i64> = match unit.as_str() {
                "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
                "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
                "h" | "hour" | "hours" => Some(3600),
                "d" | "day" | "days" => Some(DAY_SECONDS),
                "w" | "week" | "weeks" => Some(7 * DAY_SECONDS),
                _ => None,
            };
            match (seconds_per, unit.as_str()) {
                (Some(per), _) => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
                    let seconds = (amount * per as f64).round() as i64;
                    total.add_seconds(seconds, per >= DAY_SECONDS);
                }
                (None, "month" | "months" | "mo") if amount.fract() == 0.0 => {
                    #[allow(clippy::cast_possible_truncation)]
                    let months = amount as i64;
                    total.months = total.months.saturating_add(months);
                }
                (None, "year" | "years" | "y" | "yr" | "yrs") if amount.fract() == 0.0 => {
                    #[allow(clippy::cast_possible_truncation)]
                    let years = amount as i64;
                    total.years = total.years.saturating_add(years);
                }
                _ => return None,
            }
            rest = &rest[whole..];
        }
        total.in_range().then_some(total)
    }

    fn add_seconds(&mut self, seconds: i64, calendar: bool) {
        let mut seconds = seconds;
        if calendar {
            self.days = self.days.saturating_add(seconds / DAY_SECONDS);
            seconds %= DAY_SECONDS;
        }
        self.hours = self.hours.saturating_add(seconds / 3600);
        self.minutes = self.minutes.saturating_add((seconds % 3600) / 60);
        self.seconds = self.seconds.saturating_add(seconds % 60);
    }

    /// The length in seconds with Carbon's factors (a month is 4 weeks, a year 12 months),
    /// saturating rather than wrapping for parts past [`Self::in_range`].
    #[must_use]
    pub fn total_seconds(&self) -> i64 {
        let months = self.years.saturating_mul(12).saturating_add(self.months);
        let days = months.saturating_mul(28).saturating_add(self.days);
        days.saturating_mul(DAY_SECONDS).saturating_add(self.clock_seconds())
    }

    /// The canonical spec (Carbon's `spec()`): `P7D` for `P1W`, `PT0S` when empty.
    #[must_use]
    pub fn spec(&self) -> String {
        let mut spec = String::from("P");
        for (value, unit) in [(self.years, 'Y'), (self.months, 'M'), (self.days, 'D')] {
            if value != 0 {
                let _ = write!(spec, "{value}{unit}");
            }
        }
        if self.hours != 0 || self.minutes != 0 || self.seconds != 0 {
            spec.push('T');
            for (value, unit) in [(self.hours, 'H'), (self.minutes, 'M'), (self.seconds, 'S')] {
                if value != 0 {
                    let _ = write!(spec, "{value}{unit}");
                }
            }
        }
        if spec == "P" {
            spec.push_str("T0S");
        }
        spec
    }

    /// The calendar part only.
    #[must_use]
    pub const fn calendar(&self) -> Self {
        Self {
            years: self.years,
            months: self.months,
            days: self.days,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }

    /// The time part in seconds (saturating).
    #[must_use]
    pub const fn clock_seconds(&self) -> i64 {
        self.hours
            .saturating_mul(3600)
            .saturating_add(self.minutes.saturating_mul(60))
            .saturating_add(self.seconds)
    }

    fn calendar_months(&self) -> i64 {
        self.years.saturating_mul(12).saturating_add(self.months)
    }

    /// `instant` plus the duration on the wall clock of `zone` (PHP `DateTime::add`): the
    /// calendar part on the wall clock, the time part in elapsed time (as PHP 8.1+ adds it).
    /// Past the end of time the result is [`Timestamp::MAX`], so a bound compared with it holds.
    #[must_use]
    pub fn add_in(&self, instant: Timestamp, zone: &TimeZone) -> Timestamp {
        shift_calendar(instant, zone, self.calendar_months(), self.days)
            .and_then(|moved| moved.checked_add(SignedDuration::from_secs(self.clock_seconds())).ok())
            .unwrap_or(Timestamp::MAX)
    }

    /// `instant` plus the duration in UTC.
    #[must_use]
    pub fn add_to(&self, instant: Timestamp) -> Timestamp {
        self.add_in(instant, &TimeZone::UTC)
    }

    /// `instant` minus the duration on the wall clock of `zone` (calendar part first); before
    /// the start of time, [`Timestamp::MIN`].
    #[must_use]
    pub fn sub_in(&self, instant: Timestamp, zone: &TimeZone) -> Timestamp {
        shift_calendar(
            instant,
            zone,
            self.calendar_months().saturating_neg(),
            self.days.saturating_neg(),
        )
        .and_then(|moved| moved.checked_sub(SignedDuration::from_secs(self.clock_seconds())).ok())
        .unwrap_or(Timestamp::MIN)
    }

    /// `instant` minus the duration in UTC.
    #[must_use]
    pub fn sub_from(&self, instant: Timestamp) -> Timestamp {
        self.sub_in(instant, &TimeZone::UTC)
    }
}

impl std::fmt::Display for IsoDuration {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.spec())
    }
}

/// Moves `instant`'s wall clock in `zone` by `months` (overflowing like PHP) and `days`; a time
/// the clocks skip moves forward. `None` past the range jiff can represent.
fn shift_calendar(instant: Timestamp, zone: &TimeZone, months: i64, days: i64) -> Option<Timestamp> {
    if months == 0 && days == 0 {
        return Some(instant);
    }
    let local = instant.to_zoned_datetime(zone.clone()).datetime();
    let total = (i64::from(local.year()) * 12 + i64::from(local.month()) - 1).checked_add(months)?;
    let (year, month) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let (year, month) = (i16::try_from(year).ok()?, i8::try_from(month).ok()?);
    let first = Date::new(year, month, 1).ok()?;
    let offset = (i64::from(local.day()) - 1).checked_add(days)?;
    let date = first
        .checked_add(laravel::time::Span::new().try_days(offset).ok()?)
        .ok()?;
    zone.to_ambiguous_timestamp(date.to_datetime(local.time()))
        .compatible()
        .ok()
}

/// A time the schedule reads: an instant, or text (`2026-07-01 19:00` on the event's wall clock,
/// `2026-07-01T17:00:00Z` with an offset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WallTime {
    /// An instant.
    At(Timestamp),
    /// Text, read in the event's zone unless it carries an offset.
    Text(String),
}

impl From<Timestamp> for WallTime {
    fn from(value: Timestamp) -> Self {
        Self::At(value)
    }
}

impl From<&str> for WallTime {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for WallTime {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&String> for WallTime {
    fn from(value: &String) -> Self {
        Self::Text(value.clone())
    }
}

/// The instant of `input` read on the wall clock of `zone` (the PHP `WallClock::toUtc`): text with
/// an offset (`Z`, `+02:00`) is that instant; naked text is local time, refused in a DST gap and
/// read as the first occurrence in an overlap.
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`] for unreadable text or a skipped local time.
pub fn to_utc(input: &WallTime, zone: &str) -> Result<Timestamp, EventsError> {
    let text = match input {
        WallTime::At(instant) => return Ok(second(*instant)),
        WallTime::Text(text) => text.trim(),
    };
    let invalid = || EventsError::schedule_with("schedule_invalid_datetime", &[("value", text)]);
    let captures = WALL
        .as_ref()
        .and_then(|regex| regex.captures(text))
        .ok_or_else(invalid)?;
    let part = |index: usize| -> i64 {
        captures
            .get(index)
            .and_then(|found| found.as_str().parse::<i64>().ok())
            .unwrap_or(0)
    };
    let (year, month, day, hour, minute, second) = (part(1), part(2), part(3), part(4), part(5), part(6));
    let Some(offset) = captures.get(7).map(|found| found.as_str().to_ascii_uppercase()) else {
        return local(year, month, day, hour, minute, second, zone);
    };
    let date = civil(year, month, day, hour, minute, second).ok_or_else(invalid)?;
    let seconds = match offset.as_str() {
        "Z" | "UTC" | "GMT" => 0,
        signed => {
            let sign = if signed.starts_with('-') { -1 } else { 1 };
            let digits: String = signed.chars().filter(char::is_ascii_digit).collect();
            let hours: i64 = digits.get(0..2).and_then(|value| value.parse().ok()).unwrap_or(0);
            let minutes: i64 = digits.get(2..4).and_then(|value| value.parse().ok()).unwrap_or(0);
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let utc = date
        .to_zoned_datetime(TimeZone::UTC)
        .map_err(|_| invalid())?
        .timestamp();
    utc.checked_sub(SignedDuration::from_secs(seconds))
        .map_err(|_| invalid())
}

fn civil(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> Option<DateTime> {
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let date = Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()?;
    Some(date.at(
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?,
        0,
    ))
}

/// The instant of a local wall-clock time in `zone` (the PHP `WallClock::local`).
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`] for an impossible date or a time the clocks skip.
pub fn local(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    zone: &str,
) -> Result<Timestamp, EventsError> {
    let wanted = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
    let datetime = civil(year, month, day, hour, minute, second)
        .ok_or_else(|| EventsError::schedule_with("schedule_invalid_datetime", &[("value", &wanted)]))?;
    let tz = self::zone(zone);
    let ambiguous = tz.to_ambiguous_timestamp(datetime);
    match ambiguous.offset() {
        AmbiguousOffset::Gap { .. } => Err(EventsError::schedule_with(
            "schedule_nonexistent_local_time",
            &[("time", &wanted[..16]), ("timezone", zone)],
        )),
        _ => ambiguous
            .earlier()
            .map_err(|_| EventsError::schedule_with("schedule_invalid_datetime", &[("value", &wanted)])),
    }
}

/// The instant `date` (`Y-m-d`, strict) starts in `zone` (the PHP `WallClock::startOfDay`).
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`] for anything but a real `Y-m-d` date.
pub fn start_of_day(date: &str, zone: &str) -> Result<Timestamp, EventsError> {
    let invalid = || EventsError::schedule_with("schedule_invalid_datetime", &[("value", date)]);
    let trimmed = date.trim();
    if !DAY.as_ref().is_some_and(|regex| regex.is_match(trimmed)) {
        return Err(invalid());
    }
    let day = Date::strptime("%Y-%m-%d", trimmed).map_err(|_| invalid())?;
    day_start(day, zone).ok_or_else(invalid)
}

/// The instant `day` starts in `zone` (midnight, or the first instant after a skipped midnight).
#[must_use]
pub fn day_start(day: Date, zone: &str) -> Option<Timestamp> {
    let tz = self::zone(zone);
    tz.to_ambiguous_zoned_datetime(day.to_datetime(laravel::time::civil::Time::midnight()))
        .compatible()
        .ok()
        .and_then(|zoned| zoned.start_of_day().ok())
        .map(|zoned| zoned.timestamp())
}

/// What a schedule is given (the PHP `ScheduleData`): a timed start with an end or a duration, or
/// an all-day range of local dates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleInput {
    /// The start.
    pub starts_at: Option<WallTime>,
    /// The end.
    pub ends_at: Option<WallTime>,
    /// The length, when no end is given: ISO-8601 or free text (`3 hours`).
    pub duration: Option<String>,
    /// The first day of an all-day event (`Y-m-d`).
    pub all_day_from: Option<String>,
    /// The last day of an all-day event (`Y-m-d`), the first by default.
    pub all_day_through: Option<String>,
    /// When the doors open.
    pub doors_open_at: Option<WallTime>,
    /// The event's IANA zone.
    pub timezone: Option<String>,
}

impl ScheduleInput {
    /// A timed schedule from `starts_at`.
    #[must_use]
    pub fn starting(starts_at: impl Into<WallTime>) -> Self {
        Self {
            starts_at: Some(starts_at.into()),
            ..Self::default()
        }
    }

    /// An all-day schedule over `from` (through `through`).
    #[must_use]
    pub fn all_day(from: impl Into<String>, through: Option<String>) -> Self {
        Self {
            all_day_from: Some(from.into()),
            all_day_through: through,
            ..Self::default()
        }
    }

    /// The end.
    #[must_use]
    pub fn ending(mut self, ends_at: impl Into<WallTime>) -> Self {
        self.ends_at = Some(ends_at.into());
        self
    }

    /// The length.
    #[must_use]
    pub fn lasting(mut self, duration: impl Into<String>) -> Self {
        self.duration = Some(duration.into());
        self
    }

    /// The doors time.
    #[must_use]
    pub fn doors(mut self, doors_open_at: impl Into<WallTime>) -> Self {
        self.doors_open_at = Some(doors_open_at.into());
        self
    }

    /// The zone.
    #[must_use]
    pub fn in_zone(mut self, timezone: impl Into<String>) -> Self {
        self.timezone = Some(timezone.into());
        self
    }

    /// Whether the schedule is all-day.
    #[must_use]
    pub const fn is_all_day(&self) -> bool {
        self.all_day_from.is_some()
    }
}

/// A resolved schedule (the PHP `ResolvedSchedule`): UTC instants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSchedule {
    /// The event's zone.
    pub timezone: String,
    /// The start.
    pub starts_at: Timestamp,
    /// The end.
    pub ends_at: Timestamp,
    /// Whether it is all-day.
    pub all_day: bool,
    /// When the doors open.
    pub doors_open_at: Option<Timestamp>,
}

/// The durations a schedule is checked against.
#[derive(Debug, Clone, Copy)]
pub struct ScheduleRules {
    /// The length of a timed event without an end or duration.
    pub default_duration: IsoDuration,
    /// The longest event.
    pub max_duration: IsoDuration,
}

/// Resolves a schedule in `zone` (the PHP `ResolveScheduleAction`).
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`] for every rule the PHP twin enforces.
pub fn resolve_schedule(
    schedule: &ScheduleInput,
    zone: &str,
    rules: ScheduleRules,
) -> Result<ResolvedSchedule, EventsError> {
    if !is_valid_zone(zone) {
        return Err(EventsError::schedule_with(
            "schedule_invalid_timezone",
            &[("timezone", zone)],
        ));
    }
    if schedule.is_all_day() {
        return all_day(schedule, zone, rules);
    }
    let Some(start) = &schedule.starts_at else {
        return Err(EventsError::schedule("schedule_start_required"));
    };
    let starts = to_utc(start, zone)?;
    let ends = match (&schedule.ends_at, &schedule.duration) {
        (Some(end), _) => to_utc(end, zone)?,
        (None, Some(duration)) => IsoDuration::lenient(duration)
            .ok_or_else(|| EventsError::schedule_with("schedule_invalid_duration", &[("value", duration)]))?
            .add_to(starts),
        (None, None) => rules.default_duration.add_to(starts),
    };
    let doors = schedule
        .doors_open_at
        .as_ref()
        .map(|doors| to_utc(doors, zone))
        .transpose()?;
    checked(
        ResolvedSchedule {
            timezone: zone.to_owned(),
            starts_at: starts,
            ends_at: ends,
            all_day: false,
            doors_open_at: doors,
        },
        rules,
    )
}

/// The PHP `ResolveScheduleAction::checked`: end after start, at most the longest duration (on
/// the event's calendar or in elapsed time, whichever allows more), doors within 12 hours before
/// the start and never on an all-day event.
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`].
pub fn checked(schedule: ResolvedSchedule, rules: ScheduleRules) -> Result<ResolvedSchedule, EventsError> {
    if schedule.ends_at <= schedule.starts_at {
        return Err(EventsError::schedule("schedule_end_before_start"));
    }
    let max = rules.max_duration;
    let limit = max
        .add_in(schedule.starts_at, &zone(&schedule.timezone))
        .max(max.add_to(schedule.starts_at));
    if limit < schedule.ends_at {
        return Err(EventsError::schedule_with("schedule_too_long", &[("max", &max.spec())]));
    }
    if let Some(doors) = schedule.doors_open_at {
        if schedule.all_day {
            return Err(EventsError::schedule("schedule_doors_on_all_day"));
        }
        let earliest = schedule
            .starts_at
            .checked_sub(SignedDuration::from_hours(12))
            .unwrap_or(schedule.starts_at);
        if doors > schedule.starts_at || doors < earliest {
            return Err(EventsError::schedule("schedule_doors_out_of_range"));
        }
    }
    Ok(schedule)
}

fn all_day(schedule: &ScheduleInput, zone: &str, rules: ScheduleRules) -> Result<ResolvedSchedule, EventsError> {
    if schedule.doors_open_at.is_some() {
        return Err(EventsError::schedule("schedule_doors_on_all_day"));
    }
    let from = schedule.all_day_from.clone().unwrap_or_default();
    let through = schedule.all_day_through.clone().unwrap_or_else(|| from.clone());
    let starts = start_of_day(&from, zone)?;
    let last = start_of_day(&through, zone)?;
    if last < starts {
        return Err(EventsError::schedule("schedule_invalid_day_range"));
    }
    let invalid = || EventsError::schedule_with("schedule_invalid_datetime", &[("value", &through)]);
    let day = Date::strptime("%Y-%m-%d", through.trim()).map_err(|_| invalid())?;
    let after = day.tomorrow().map_err(|_| invalid())?;
    let ends = day_start(after, zone).ok_or_else(invalid)?;
    checked(
        ResolvedSchedule {
            timezone: zone.to_owned(),
            starts_at: starts,
            ends_at: ends,
            all_day: true,
            doors_open_at: None,
        },
        rules,
    )
}

/// What a reminder counts back from (the PHP `ReminderSchedule::anchor`): the start, or for an
/// all-day event `all_day_at` local time on its first day.
#[must_use]
pub fn reminder_anchor(
    starts_at: Timestamp,
    all_day: bool,
    starts_on: Option<Date>,
    timezone: &str,
    all_day_at: (i8, i8),
) -> Timestamp {
    if !all_day {
        return starts_at;
    }
    let day = starts_on.unwrap_or_else(|| starts_at.to_zoned_datetime(zone(timezone)).date());
    let datetime = day.at(all_day_at.0, all_day_at.1, 0, 0);
    zone(timezone)
        .to_ambiguous_timestamp(datetime)
        .compatible()
        .unwrap_or(starts_at)
}

/// When a reminder `offset` before `anchor` is due (the PHP `ReminderSchedule::dueAt`): the
/// calendar part on the event's wall clock, then the time part in elapsed time. `None` for an
/// offset that is no ISO-8601 duration.
#[must_use]
pub fn reminder_due(anchor: Timestamp, timezone: &str, offset: &str) -> Option<Timestamp> {
    let interval = IsoDuration::parse(offset)?;
    let base = interval.calendar().sub_in(anchor, &zone(timezone));
    base.checked_sub(SignedDuration::from_secs(interval.clock_seconds()))
        .ok()
}

/// A `HH:MM` time of day (`all_day_at`).
#[must_use]
pub fn time_of_day(value: &str) -> Option<(i8, i8)> {
    let (hour, minute) = value.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    let (hour, minute): (i8, i8) = (hour.parse().ok()?, minute.parse().ok()?);
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_jiff_cannot_add_is_no_duration() {
        assert!(IsoDuration::parse("P7304484D").is_some());
        for spec in ["P7304485D", "P20000Y", "PT999999999999H", "P99999999999999Y"] {
            assert!(IsoDuration::parse(spec).is_none(), "{spec}");
        }
        assert!(IsoDuration::lenient("99999999999 years").is_none());
        let huge = IsoDuration {
            years: i64::MAX,
            days: i64::MAX,
            hours: i64::MAX,
            ..IsoDuration::default()
        };
        assert_eq!(huge.total_seconds(), i64::MAX);
        let start = Timestamp::from_second(0).unwrap_or(Timestamp::UNIX_EPOCH);
        assert_eq!(huge.add_in(start, &TimeZone::UTC), Timestamp::MAX);
        assert_eq!(huge.sub_in(start, &TimeZone::UTC), Timestamp::MIN);
        assert!(reminder_due(start, "UTC", "P99999999D").is_none());
    }

    /// Carbon 3 (PHP 8.5), probed: `PT3H` across a DST change is elapsed time, `P1DT3H` moves the
    /// wall clock a day and then 3 elapsed hours, Jan 31 + `P1M` overflows to Mar 3, and a month
    /// is 4 weeks in `totalSeconds`. Not a deviation; pinned.
    #[test]
    fn durations_add_as_carbon_adds_them() {
        let zone = self::zone("Europe/Bratislava");
        let at = |text: &str| text.parse::<Timestamp>().unwrap_or(Timestamp::UNIX_EPOCH);
        let three = IsoDuration::parse("PT3H").unwrap_or_default();
        assert_eq!(
            three.add_in(at("2026-03-28T23:30:00Z"), &zone),
            at("2026-03-29T02:30:00Z")
        );
        let day_and_three = IsoDuration::parse("P1DT3H").unwrap_or_default();
        assert_eq!(
            day_and_three.add_in(at("2026-03-28T23:30:00Z"), &zone),
            at("2026-03-30T01:30:00Z")
        );
        let month = IsoDuration::parse("P1M").unwrap_or_default();
        assert_eq!(
            month.add_in(at("2026-01-31T12:00:00Z"), &TimeZone::UTC),
            at("2026-03-03T12:00:00Z")
        );
        assert_eq!(month.total_seconds(), 28 * DAY_SECONDS);
    }

    #[test]
    fn spec_and_seconds_follow_carbon() {
        let duration = IsoDuration::parse("P1W").unwrap();
        assert_eq!(duration.spec(), "P7D");
        assert_eq!(IsoDuration::parse("P1M").unwrap().total_seconds(), 2_419_200);
        assert_eq!(IsoDuration::parse("P1Y").unwrap().total_seconds(), 29_030_400);
        assert_eq!(IsoDuration::lenient("1.5 hours").unwrap().total_seconds(), 5400);
        assert_eq!(IsoDuration::lenient("3h30m").unwrap().total_seconds(), 12_600);
        assert!(IsoDuration::lenient("an hour").is_none());
        assert!(IsoDuration::lenient("-1 hour").is_none());
    }

    #[test]
    fn months_overflow_like_php() {
        let instant: Timestamp = "2026-01-31T10:00:00Z".parse().unwrap();
        let month = IsoDuration::parse("P1M").unwrap();
        assert_eq!(zulu(month.add_to(instant)), "2026-03-03T10:00:00Z");
        assert_eq!(zulu(month.sub_from(instant)), "2025-12-31T10:00:00Z");
    }

    #[test]
    fn time_of_day_is_strict() {
        assert_eq!(time_of_day("09:00"), Some((9, 0)));
        assert_eq!(time_of_day("9:00"), None);
        assert_eq!(time_of_day("24:00"), None);
    }
}
