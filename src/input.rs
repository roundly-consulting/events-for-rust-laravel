//! Input normalisation (the PHP `Text`, `EventInput`, `TierInput` and `VenueInput`): control
//! characters out, translated maps from text or locale maps, bounds and formats checked with the
//! PHP twin's messages.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use laravel::context::Context;
use money_for_rust_laravel::{Currency, Money, MoneyConfig};
use regex::Regex;
use serde_json::Value;
use sluggable_for_rust_laravel::SlugFormat;
use translatable_for_rust_laravel::{TranslatableApi, TranslatableConfig, TranslatableManager, Translations};

use crate::config::EventsConfig;
use crate::enums::AttendanceMode;
use crate::error::EventsError;
use crate::time::IsoDuration;

/// The longest event title.
pub const TITLE_MAX: usize = 255;
/// The longest description per locale.
pub const DESCRIPTION_MAX: usize = 20_000;
/// The longest online link.
pub const URL_MAX: usize = 2048;
/// The most reminder offsets.
pub const REMINDERS_MAX: usize = 5;
/// The longest invitation message.
pub const MESSAGE_MAX: usize = 2000;

static LINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\x00-\x1F\x7F]+").ok());
static BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]+").ok());
static TIER_KEY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").ok());
static COUNTRY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[A-Z]{2}$").ok());

/// Text a person typed: one string (the current locale's) or a map of locale → text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Localized {
    /// The current locale's text.
    Text(String),
    /// Text per locale.
    Locales(BTreeMap<String, String>),
}

impl From<&str> for Localized {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Localized {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&String> for Localized {
    fn from(value: &String) -> Self {
        Self::Text(value.clone())
    }
}

impl<const N: usize> From<[(&str, &str); N]> for Localized {
    fn from(value: [(&str, &str); N]) -> Self {
        Self::Locales(
            value
                .into_iter()
                .map(|(locale, text)| (locale.to_owned(), text.to_owned()))
                .collect(),
        )
    }
}

impl From<BTreeMap<String, String>> for Localized {
    fn from(value: BTreeMap<String, String>) -> Self {
        Self::Locales(value)
    }
}

impl From<&Translations> for Localized {
    fn from(value: &Translations) -> Self {
        Self::Locales(
            value
                .iter()
                .map(|(locale, text)| (locale.to_owned(), text.to_owned()))
                .collect(),
        )
    }
}

impl Default for Localized {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

impl Localized {
    /// The JSON shape the translatable package reads.
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Locales(map) => Value::Object(
                map.iter()
                    .map(|(locale, text)| (locale.clone(), Value::String(text.clone())))
                    .collect(),
            ),
        }
    }

    fn map_text(&self, clean: impl Fn(&str) -> String) -> Self {
        match self {
            Self::Text(text) => Self::Text(clean(text)),
            Self::Locales(map) => {
                Self::Locales(map.iter().map(|(locale, text)| (locale.clone(), clean(text))).collect())
            }
        }
    }
}

/// The translatable manager of the running application (or the defaults).
pub(crate) fn translatable() -> TranslatableManager {
    let config = Context::current()
        .and_then(|_| laravel::config().get::<TranslatableConfig>().cloned())
        .unwrap_or_else(TranslatableConfig::defaults);
    TranslatableManager::from_config(config)
}

/// The supported locales.
pub(crate) fn translatable_locales() -> Vec<String> {
    translatable().supported()
}

/// The fallback locale (the PHP `Translatable::fallbackLocale()`).
pub(crate) fn fallback_locale() -> String {
    translatable().fallback_locale().unwrap_or_else(|| "en".to_owned())
}

/// One line: every control character becomes a space, then trimmed (the PHP `Text::line`).
#[must_use]
pub fn line(value: &str) -> String {
    LINE.as_ref()
        .map_or_else(|| value.to_owned(), |regex| regex.replace_all(value, " ").into_owned())
        .trim()
        .to_owned()
}

/// A block: control characters but line breaks and tabs removed, then trimmed (the PHP
/// `Text::block`).
#[must_use]
pub fn block(value: &str) -> String {
    BLOCK
        .as_ref()
        .map_or_else(|| value.to_owned(), |regex| regex.replace_all(value, "").into_owned())
        .trim()
        .to_owned()
}

fn translations(input: &Localized) -> Translations {
    translatable().from_input(&input.to_value())
}

/// A required one-line translated text.
pub(crate) fn line_map(input: &Localized) -> Translations {
    translations(&input.map_text(line))
}

/// A translated block.
pub(crate) fn block_map(input: &Localized) -> Translations {
    translations(&input.map_text(block))
}

/// An event title (the PHP `EventInput::title`).
///
/// # Errors
///
/// [`EventsError::InvalidEvent`] when blank or too long.
pub fn title(input: &Localized) -> Result<Translations, EventsError> {
    let map = line_map(input);
    if map.is_empty() {
        return Err(EventsError::event("event_title_required"));
    }
    if map.iter().any(|(_, text)| text.chars().count() > TITLE_MAX) {
        return Err(EventsError::event_with(
            "event_title_too_long",
            &[("max", &TITLE_MAX.to_string())],
        ));
    }
    Ok(map)
}

/// An event description (the PHP `EventInput::description`).
///
/// # Errors
///
/// [`EventsError::InvalidEvent`] when too long.
pub fn description(input: Option<&Localized>) -> Result<Option<Translations>, EventsError> {
    let Some(input) = input else { return Ok(None) };
    let map = block_map(input);
    if map.iter().any(|(_, text)| text.chars().count() > DESCRIPTION_MAX) {
        return Err(EventsError::event_with(
            "event_description_too_long",
            &[("max", &DESCRIPTION_MAX.to_string())],
        ));
    }
    Ok((!map.is_empty()).then_some(map))
}

/// An online link: http(s) only, at most 2048 characters (the PHP `EventInput::onlineUrl`).
///
/// # Errors
///
/// [`EventsError::InvalidEvent`] for anything else.
pub fn online_url(url: Option<&str>) -> Result<Option<String>, EventsError> {
    let Some(url) = url.map(str::trim).filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    let invalid = || EventsError::event("event_invalid_online_url");
    if url.len() > URL_MAX {
        return Err(invalid());
    }
    let parsed = url::Url::parse(url).map_err(|_| invalid())?;
    let host = parsed.host_str().unwrap_or_default();
    if !matches!(parsed.scheme(), "http" | "https") || host.is_empty() || url.contains(char::is_whitespace) {
        return Err(invalid());
    }
    Ok(Some(url.to_owned()))
}

/// The attendance mode from the venue and link, refusing an explicit one that disagrees.
///
/// # Errors
///
/// [`EventsError::InvalidEvent`] on a mismatch.
pub fn attendance_mode(
    explicit: Option<AttendanceMode>,
    has_venue: bool,
    has_url: bool,
) -> Result<AttendanceMode, EventsError> {
    let derived = match (has_venue, has_url) {
        (true, true) => AttendanceMode::Mixed,
        (false, true) => AttendanceMode::Online,
        _ => AttendanceMode::Offline,
    };
    match explicit {
        None => Ok(derived),
        Some(mode) if mode == derived => Ok(derived),
        Some(mode) => Err(EventsError::event_with(
            "event_attendance_mode_mismatch",
            &[("mode", mode.as_str())],
        )),
    }
}

/// Reminder offsets: at most five ISO-8601 durations between `PT5M` and `P31D`, deduplicated.
///
/// # Errors
///
/// [`EventsError::InvalidEvent`].
pub fn reminders(offsets: Option<&[String]>) -> Result<Option<Vec<String>>, EventsError> {
    let Some(offsets) = offsets else { return Ok(None) };
    let invalid = || EventsError::event("event_invalid_reminders");
    if offsets.len() > REMINDERS_MAX {
        return Err(invalid());
    }
    let mut list: Vec<String> = Vec::new();
    for offset in offsets {
        let seconds = IsoDuration::parse(offset).ok_or_else(invalid)?.total_seconds();
        if !(300..=31 * 86_400).contains(&seconds) {
            return Err(invalid());
        }
        if !list.contains(offset) {
            list.push(offset.clone());
        }
    }
    Ok(Some(list))
}

/// A count that may not be negative.
///
/// # Errors
///
/// [`EventsError::InvalidEvent`] naming `field`.
pub fn non_negative(value: Option<i64>, field: &str) -> Result<Option<i64>, EventsError> {
    match value {
        Some(value) if value < 0 => Err(EventsError::event_with("event_negative", &[("field", field)])),
        other => Ok(other),
    }
}

/// A ticket type name.
///
/// # Errors
///
/// [`EventsError::InvalidTier`] when blank.
pub fn tier_name(input: &Localized) -> Result<Translations, EventsError> {
    let map = line_map(input);
    if map.is_empty() {
        return Err(EventsError::tier("tier_name_required"));
    }
    Ok(map)
}

/// A ticket type description.
#[must_use]
pub fn tier_description(input: Option<&Localized>) -> Option<Translations> {
    let map = block_map(input?);
    (!map.is_empty()).then_some(map)
}

/// A ticket type key: given, or the slug of the fallback-locale name cut to 64 characters.
///
/// # Errors
///
/// [`EventsError::InvalidTier`] for a key outside `[a-z0-9][a-z0-9-]{0,63}`.
pub fn tier_key(key: Option<&str>, name: &Translations) -> Result<String, EventsError> {
    let key = match key {
        Some(key) => key.to_owned(),
        None => {
            let fallback = fallback_locale();
            let source = name
                .get(&fallback)
                .map(str::to_owned)
                .or_else(|| name.iter().next().map(|(_, text)| text.to_owned()))
                .unwrap_or_default();
            let format = SlugFormat::default();
            let slug = sluggable_for_rust_laravel::slugify(&source, &format, Some("en"), None).unwrap_or_default();
            slug.chars().take(64).collect()
        }
    };
    if !TIER_KEY.as_ref().is_some_and(|regex| regex.is_match(&key)) {
        return Err(EventsError::tier_with("tier_invalid_key", &[("key", &key)]));
    }
    Ok(key)
}

/// The currency of string prices: `EVENTS_DEFAULT_CURRENCY`, else money's default.
#[must_use]
pub fn default_currency() -> String {
    let configured = EventsConfig::current().default_currency;
    if !configured.trim().is_empty() {
        return configured.trim().to_ascii_uppercase();
    }
    let money = MoneyConfig::current().default_currency;
    if money.trim().is_empty() {
        "EUR".to_owned()
    } else {
        money
    }
}

/// A price: a major-unit string in the default currency or a [`Money`]; zero is free (`None`).
///
/// # Errors
///
/// [`EventsError::InvalidTier`] for a negative or unreadable price.
pub fn price(price: Option<&PriceInput>) -> Result<Option<Money>, EventsError> {
    let invalid = || EventsError::tier("tier_invalid_price");
    let money = match price {
        None => return Ok(None),
        Some(PriceInput::Money(money)) => money.clone(),
        Some(PriceInput::Major(text)) => {
            let currency = Currency::of(&default_currency()).map_err(|_| invalid())?;
            Money::of_major(text.trim(), &currency).map_err(|_| invalid())?
        }
    };
    if money.is_negative() {
        return Err(invalid());
    }
    Ok((!money.is_zero()).then_some(money))
}

/// A price as given.
#[derive(Debug, Clone, PartialEq)]
pub enum PriceInput {
    /// A [`Money`].
    Money(Money),
    /// Major units in the default currency (`"25.50"`).
    Major(String),
}

impl From<Money> for PriceInput {
    fn from(value: Money) -> Self {
        Self::Money(value)
    }
}

impl From<&str> for PriceInput {
    fn from(value: &str) -> Self {
        Self::Major(value.to_owned())
    }
}

impl From<String> for PriceInput {
    fn from(value: String) -> Self {
        Self::Major(value)
    }
}

/// A position that may not be negative.
///
/// # Errors
///
/// [`EventsError::InvalidTier`].
pub fn position(position: i64) -> Result<i64, EventsError> {
    if position < 0 {
        return Err(EventsError::tier("tier_negative_position"));
    }
    Ok(position)
}

/// A ticket type capacity.
///
/// # Errors
///
/// [`EventsError::InvalidTier`] when negative.
pub fn tier_capacity(capacity: Option<i64>) -> Result<Option<i64>, EventsError> {
    if capacity.is_some_and(|capacity| capacity < 0) {
        return Err(EventsError::tier("tier_negative_capacity"));
    }
    Ok(capacity)
}

/// The party limits: at least 1, the minimum not above the maximum.
///
/// # Errors
///
/// [`EventsError::InvalidTier`].
pub fn party_limits(min: i64, max: Option<i64>) -> Result<(), EventsError> {
    if min < 1 || max.is_some_and(|max| max < min) {
        return Err(EventsError::tier("tier_invalid_party_limits"));
    }
    Ok(())
}

/// A sale window that starts before it ends.
///
/// # Errors
///
/// [`EventsError::InvalidTier`].
pub fn sale_window(
    starts: Option<laravel::time::Timestamp>,
    ends: Option<laravel::time::Timestamp>,
) -> Result<(), EventsError> {
    if let (Some(starts), Some(ends)) = (starts, ends)
        && starts >= ends
    {
        return Err(EventsError::tier("tier_invalid_sale_window"));
    }
    Ok(())
}

/// A venue name.
///
/// # Errors
///
/// [`EventsError::InvalidVenue`] when blank.
pub fn venue_name(input: &Localized) -> Result<Translations, EventsError> {
    let map = line_map(input);
    if map.is_empty() {
        return Err(EventsError::venue("venue_name_required"));
    }
    Ok(map)
}

/// A postal address (the PHP `AddressData`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Address {
    /// The street and number.
    pub street: Option<String>,
    /// The city.
    pub city: Option<String>,
    /// The region or state.
    pub region: Option<String>,
    /// The postal code.
    pub postal_code: Option<String>,
    /// The ISO 3166-1 alpha-2 country.
    pub country: Option<String>,
    /// The whole address as one line.
    pub formatted: Option<String>,
}

/// An address with trimmed parts, blanks as `None` and an upper-cased country.
///
/// # Errors
///
/// [`EventsError::InvalidVenue`] for a country that isn't two letters.
pub fn address(address: &Address) -> Result<Address, EventsError> {
    let text = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let country = text(&address.country).map(|country| country.to_ascii_uppercase());
    if let Some(country) = &country
        && !COUNTRY.as_ref().is_some_and(|regex| regex.is_match(country))
    {
        return Err(EventsError::venue_with(
            "venue_invalid_country",
            &[("country", country)],
        ));
    }
    Ok(Address {
        street: text(&address.street),
        city: text(&address.city),
        region: text(&address.region),
        postal_code: text(&address.postal_code),
        country,
        formatted: text(&address.formatted),
    })
}

/// A venue's zone: given, else the venues' default, else the events' default.
///
/// # Errors
///
/// [`EventsError::InvalidSchedule`] for an unknown zone.
pub fn venue_timezone(timezone: Option<&str>) -> Result<String, EventsError> {
    let config = EventsConfig::current();
    let zone = timezone
        .map(str::to_owned)
        .or_else(|| config.venue_timezone())
        .unwrap_or_else(|| config.timezone());
    if !crate::time::is_valid_zone(&zone) {
        return Err(EventsError::schedule_with(
            "schedule_invalid_timezone",
            &[("timezone", &zone)],
        ));
    }
    Ok(zone)
}

/// A venue capacity.
///
/// # Errors
///
/// [`EventsError::InvalidVenue`] when negative.
pub fn venue_capacity(capacity: Option<i64>) -> Result<Option<i64>, EventsError> {
    if capacity.is_some_and(|capacity| capacity < 0) {
        return Err(EventsError::venue("venue_negative_capacity"));
    }
    Ok(capacity)
}

/// Whether `value` is a UUID (any version, hyphenated; the PHP `Str::isUuid`).
#[must_use]
pub fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}
