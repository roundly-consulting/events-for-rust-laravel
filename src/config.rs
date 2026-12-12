//! The package settings (`EVENTS_*`), the PHP twin's `config/events.php` and `EventsConfig`
//! readers. Settings the PHP twin keeps in the config file without an env variable read
//! `EVENTS_<SECTION>_<KEY>` here (`EVENTS_PAYMENTS_HOLD_FOR` for `events.payments.hold_for`).
//! Every value is checked when the application boots.

use std::collections::BTreeMap;

use laravel::config::Section;
use laravel::context::Context;
use package_toolkit_for_rust_laravel::config::{ConfigError, ensure_one_of};
use serde_json::Value;

use crate::enums::{GuestList, RsvpStatus, Visibility};
use crate::time::{IsoDuration, is_valid_zone, time_of_day};

/// The notice types (`events.notifications.types`).
pub const NOTICE_TYPES: [&str; 9] = [
    "invited",
    "confirmed",
    "waitlist_promoted",
    "reminder",
    "updated",
    "postponed",
    "rescheduled",
    "cancelled",
    "moved_online",
];

/// The default poster variants: name, width, height.
pub const POSTER_VARIANTS: &str =
    r#"{"thumb":[400,300],"card":[800,450],"square":[1200,1200],"landscape":[1200,900],"wide":[1920,1080]}"#;

/// The package's settings, read from the environment.
// One flag per PHP twin option.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Section)]
pub struct EventsConfig {
    /// Run the package migrations (`EVENTS_RUN_MIGRATIONS`); off when the host copies them.
    #[env("EVENTS_RUN_MIGRATIONS", default = true)]
    pub run_migrations: bool,
    /// The events' own key type (`EVENTS_PRIMARY_KEY_TYPE`): `bigint`, `uuid` or `ulid`. It must be
    /// the type this build stores ([`primary_key_type`](crate::primary_key_type)): `uuid` and
    /// `ulid` need the `uuid-ids` / `ulid-ids` feature.
    #[env("EVENTS_PRIMARY_KEY_TYPE", default = "bigint")]
    pub primary_key_type: String,
    /// The key type of the host reference columns (`EVENTS_KEY_TYPE`): `bigint`, `uuid` or `ulid`.
    /// It must be the type this build stores ([`host_key_type`](crate::host_key_type)): `uuid`
    /// and `ulid` need the `uuid-keys` / `ulid-keys` feature.
    #[env("EVENTS_KEY_TYPE", default = "bigint")]
    pub key_type: String,
    /// The default event zone (`EVENTS_TIMEZONE`); blank for the app's, then UTC.
    #[env("EVENTS_TIMEZONE", default = "")]
    pub default_timezone: String,
    /// The application's zone (`APP_TIMEZONE`, the PHP `app.timezone`): Laravel Rust keeps none.
    #[env("APP_TIMEZONE", default = "UTC")]
    pub app_timezone: String,
    /// A timed event's length without an end (`EVENTS_DEFAULTS_DURATION`).
    #[env("EVENTS_DEFAULTS_DURATION", default = "PT2H")]
    pub default_duration: String,
    /// The default visibility (`EVENTS_DEFAULTS_VISIBILITY`).
    #[env("EVENTS_DEFAULTS_VISIBILITY", default = "public")]
    pub default_visibility: String,
    /// The default guests per RSVP (`EVENTS_DEFAULTS_MAX_GUESTS`).
    #[env("EVENTS_DEFAULTS_MAX_GUESTS", default = 0)]
    pub default_max_guests: i64,
    /// The default guest list (`EVENTS_DEFAULTS_GUEST_LIST`).
    #[env("EVENTS_DEFAULTS_GUEST_LIST", default = "hidden")]
    pub default_guest_list: String,
    /// Show counts by default (`EVENTS_DEFAULTS_SHOW_COUNTS`).
    #[env("EVENTS_DEFAULTS_SHOW_COUNTS", default = true)]
    pub default_show_counts: bool,
    /// Keep a waitlist by default (`EVENTS_DEFAULTS_WAITLIST`).
    #[env("EVENTS_DEFAULTS_WAITLIST", default = true)]
    pub default_waitlist: bool,
    /// The longest event (`EVENTS_SCHEDULE_MAX_DURATION`).
    #[env("EVENTS_SCHEDULE_MAX_DURATION", default = "P31D")]
    pub max_duration: String,
    /// Geocode new venues (`EVENTS_GEOCODE_VENUES`).
    #[env("EVENTS_GEOCODE_VENUES", default = false)]
    pub geocode_on_create: bool,
    /// A venue's zone when none is given (`EVENTS_VENUES_DEFAULT_TIMEZONE`).
    #[env("EVENTS_VENUES_DEFAULT_TIMEZONE", default = "")]
    pub venue_default_timezone: String,
    /// The largest search radius (`EVENTS_GEO_MAX_RADIUS_KM`).
    #[env("EVENTS_GEO_MAX_RADIUS_KM", default = 500.0)]
    pub max_radius_km: f64,
    /// The search radius when none is given (`EVENTS_GEO_DEFAULT_RADIUS_KM`).
    #[env("EVENTS_GEO_DEFAULT_RADIUS_KM", default = 25.0)]
    pub default_radius_km: f64,
    /// `organizer` scopes the tag catalogue per organizer (`EVENTS_TAGS_SCOPE`); blank for one
    /// global catalogue.
    #[env("EVENTS_TAGS_SCOPE", default = "")]
    pub tags_scope: String,
    /// Prices' currency when a string price is given (`EVENTS_DEFAULT_CURRENCY`); blank for
    /// money's default.
    #[env("EVENTS_DEFAULT_CURRENCY", default = "")]
    pub default_currency: String,
    /// No automatic promotion this close to the start (`EVENTS_WAITLIST_STOP_PROMOTING_BEFORE`).
    #[env("EVENTS_WAITLIST_STOP_PROMOTING_BEFORE", default = "PT1H")]
    pub stop_promoting_before: String,
    /// How long seats are held for a payment (`EVENTS_PAYMENTS_HOLD_FOR`).
    #[env("EVENTS_PAYMENTS_HOLD_FOR", default = "PT30M")]
    pub hold_for: String,
    /// How long a promoted paid RSVP is held (`EVENTS_PAYMENTS_PROMOTION_HOLD`).
    #[env("EVENTS_PAYMENTS_PROMOTION_HOLD", default = "PT24H")]
    pub promotion_hold: String,
    /// Check-in opens this long before the start (`EVENTS_CHECK_IN_OPENS_BEFORE`).
    #[env("EVENTS_CHECK_IN_OPENS_BEFORE", default = "PT3H")]
    pub check_in_opens_before: String,
    /// Check-in closes this long after the end (`EVENTS_CHECK_IN_CLOSES_AFTER`).
    #[env("EVENTS_CHECK_IN_CLOSES_AFTER", default = "PT2H")]
    pub check_in_closes_after: String,
    /// The QR payload template with `{code}` (`EVENTS_CHECK_IN_URL`); blank for the bare code.
    #[env("EVENTS_CHECK_IN_URL", default = "")]
    pub check_in_url: String,
    /// The poster bucket (`EVENTS_POSTER_BUCKET`).
    #[env("EVENTS_POSTER_BUCKET", default = "poster")]
    pub poster_bucket: String,
    /// The poster disk (`EVENTS_POSTER_DISK`); blank for media-library's.
    #[env("EVENTS_POSTER_DISK", default = "")]
    pub poster_disk: String,
    /// The largest poster in kilobytes (`EVENTS_POSTER_MAX_KB`).
    #[env("EVENTS_POSTER_MAX_KB", default = 10240)]
    pub poster_max_kb: i64,
    /// The narrowest poster (`EVENTS_POSTER_MIN_WIDTH`).
    #[env("EVENTS_POSTER_MIN_WIDTH", default = 600)]
    pub poster_min_width: i64,
    /// The lowest poster (`EVENTS_POSTER_MIN_HEIGHT`).
    #[env("EVENTS_POSTER_MIN_HEIGHT", default = 315)]
    pub poster_min_height: i64,
    /// The URL shown without a poster (`EVENTS_POSTER_FALLBACK`).
    #[env("EVENTS_POSTER_FALLBACK", default = "")]
    pub poster_fallback_url: String,
    /// The poster variants (`EVENTS_POSTER_VARIANTS`, a JSON object of `name => [w, h]`).
    #[env("EVENTS_POSTER_VARIANTS", default = POSTER_VARIANTS.to_owned())]
    pub poster_variants: String,
    /// The event page template with `{uuid}`/`{slug}` (`EVENTS_URL`).
    #[env("EVENTS_URL", default = "")]
    pub event_url: String,
    /// The unlisted link template (`EVENTS_LINK_URL`).
    #[env("EVENTS_LINK_URL", default = "")]
    pub event_link_url: String,
    /// The invitation page template with `{token}` (`EVENTS_INVITATION_URL`).
    #[env("EVENTS_INVITATION_URL", default = "")]
    pub invitation_url: String,
    /// The payment / RSVP page template (`EVENTS_RSVP_URL`).
    #[env("EVENTS_RSVP_URL", default = "")]
    pub rsvp_url: String,
    /// The schema.org type (`EVENTS_SEO_JSON_LD_TYPE`).
    #[env("EVENTS_SEO_JSON_LD_TYPE", default = "Event")]
    pub json_ld_type: String,
    /// JSON-LD for unlisted events too (`EVENTS_SEO_JSON_LD_UNLISTED`).
    #[env("EVENTS_SEO_JSON_LD_UNLISTED", default = false)]
    pub json_ld_unlisted: bool,
    /// Put the online link into JSON-LD (`EVENTS_SEO_JSON_LD_EXPOSE_ONLINE_URL`).
    #[env("EVENTS_SEO_JSON_LD_EXPOSE_ONLINE_URL", default = false)]
    pub json_ld_expose_online_url: bool,
    /// The organizer's schema.org type (`EVENTS_SEO_JSON_LD_ORGANIZER_TYPE`).
    #[env("EVENTS_SEO_JSON_LD_ORGANIZER_TYPE", default = "Organization")]
    pub json_ld_organizer_type: String,
    /// How long a feed keeps cancelled events (`EVENTS_FEEDS_KEEP_CANCELLED_FOR`).
    #[env("EVENTS_FEEDS_KEEP_CANCELLED_FOR", default = "P30D")]
    pub feed_keep_cancelled_for: String,
    /// The most events in a feed (`EVENTS_FEEDS_MAX_EVENTS`).
    #[env("EVENTS_FEEDS_MAX_EVENTS", default = 500)]
    pub feed_max_events: i64,
    /// The feeds' calendar name (`APP_NAME`).
    #[env("APP_NAME", default = "Events")]
    pub feed_name: String,
    /// Mount the JSON API (`EVENTS_ROUTES`).
    #[env("EVENTS_ROUTES", default = false)]
    pub routes_enabled: bool,
    /// The API prefix (`EVENTS_ROUTES_PREFIX`).
    #[env("EVENTS_ROUTES_PREFIX", default = "api")]
    pub routes_prefix: String,
    /// Require a signed-in user on the API (`EVENTS_ROUTES_AUTH`); off leaves the reads open to
    /// guests (the PHP empty `auth_middleware`).
    #[env("EVENTS_ROUTES_AUTH", default = true)]
    pub routes_auth: bool,
    /// The largest page (`EVENTS_ROUTES_MAX_PER_PAGE`).
    #[env("EVENTS_ROUTES_MAX_PER_PAGE", default = 100)]
    pub max_per_page: i64,
    /// API requests per minute (`EVENTS_ROUTES_RATE_LIMITS_API`).
    #[env("EVENTS_ROUTES_RATE_LIMITS_API", default = 120)]
    pub rate_limit_api: i64,
    /// RSVP writes per minute (`EVENTS_ROUTES_RATE_LIMITS_RSVP`).
    #[env("EVENTS_ROUTES_RATE_LIMITS_RSVP", default = 20)]
    pub rate_limit_rsvp: i64,
    /// Check-ins per minute (`EVENTS_ROUTES_RATE_LIMITS_CHECK_IN`).
    #[env("EVENTS_ROUTES_RATE_LIMITS_CHECK_IN", default = 300)]
    pub rate_limit_check_in: i64,
    /// Feed reads per minute (`EVENTS_ROUTES_RATE_LIMITS_FEEDS`).
    #[env("EVENTS_ROUTES_RATE_LIMITS_FEEDS", default = 60)]
    pub rate_limit_feeds: i64,
    /// Send notices (`EVENTS_NOTIFICATIONS`).
    #[env("EVENTS_NOTIFICATIONS", default = true)]
    pub notifications_enabled: bool,
    /// The queue notices go to (`EVENTS_NOTIFICATIONS_QUEUE`); blank for the default.
    #[env("EVENTS_NOTIFICATIONS_QUEUE", default = "")]
    pub notifications_queue: String,
    /// Tell the person who acted too (`EVENTS_NOTIFICATIONS_NOTIFY_ACTOR`).
    #[env("EVENTS_NOTIFICATIONS_NOTIFY_ACTOR", default = false)]
    pub notify_actor: bool,
    /// Notice types turned off (`EVENTS_NOTIFICATIONS_DISABLED`, comma list; the PHP
    /// `types.<type> => false`).
    #[env("EVENTS_NOTIFICATIONS_DISABLED", default = "")]
    pub notifications_disabled: String,
    /// Audiences per type (`EVENTS_NOTIFICATIONS_AUDIENCES`, a JSON object of `type => [status]`).
    #[env("EVENTS_NOTIFICATIONS_AUDIENCES", default = "")]
    pub notifications_audiences: String,
    /// Default reminder offsets (`EVENTS_REMINDERS_OFFSETS`, comma list of ISO-8601 durations).
    #[env("EVENTS_REMINDERS_OFFSETS", default = "")]
    pub reminder_offsets: String,
    /// The latest a reminder still goes out (`EVENTS_REMINDERS_MAX_LATENESS`).
    #[env("EVENTS_REMINDERS_MAX_LATENESS", default = "PT1H")]
    pub reminder_max_lateness: String,
    /// The local time all-day reminders count back from (`EVENTS_REMINDERS_ALL_DAY_AT`).
    #[env("EVENTS_REMINDERS_ALL_DAY_AT", default = "09:00")]
    pub all_day_reminder_at: String,
    /// The ability that may create events (`EVENTS_ABILITY_CREATE`); blank lets any signed-in user.
    #[env("EVENTS_ABILITY_CREATE", default = "")]
    pub ability_create: String,
    /// The ability that manages every event (`EVENTS_ABILITY_ADMIN`); blank for none.
    #[env("EVENTS_ABILITY_ADMIN", default = "events.admin")]
    pub ability_admin: String,
    /// The ability that may create venues (`EVENTS_ABILITY_VENUES`); blank lets any signed-in user.
    #[env("EVENTS_ABILITY_VENUES", default = "")]
    pub ability_venues: String,
    /// The ability that manages shared (ownerless) venues (`EVENTS_ABILITY_SHARED_VENUES`); blank
    /// leaves them to admins.
    #[env("EVENTS_ABILITY_SHARED_VENUES", default = "")]
    pub ability_shared_venues: String,
    /// Keep slug history and redirect from it (`EVENTS_SLUG_HISTORY`).
    #[env("EVENTS_SLUG_HISTORY", default = false)]
    pub slug_history: bool,
    /// The longest slug (`EVENTS_SLUGS_MAX_LENGTH`, 16–255).
    #[env("EVENTS_SLUGS_MAX_LENGTH", default = 120)]
    pub slug_max_length: i64,
}

fn ranged(key: &str, value: i64, min: i64, max: i64) -> Result<(), ConfigError> {
    if value < min || value > max {
        return Err(ConfigError::invalid(key, value, format!("between {min} and {max}")));
    }
    Ok(())
}

fn duration(key: &str, value: &str) -> Result<IsoDuration, ConfigError> {
    IsoDuration::parse(value).ok_or_else(|| ConfigError::invalid(key, value, "an ISO-8601 duration such as PT2H"))
}

fn positive(key: &str, value: &str) -> Result<IsoDuration, ConfigError> {
    let parsed = duration(key, value)?;
    if parsed.total_seconds() <= 0 {
        return Err(ConfigError::invalid(key, value, "longer than zero"));
    }
    Ok(parsed)
}

fn zone(key: &str, value: &str) -> Result<Option<String>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    if !is_valid_zone(value) {
        return Err(ConfigError::invalid(
            key,
            value,
            "an IANA timezone such as Europe/Bratislava",
        ));
    }
    Ok(Some(value.to_owned()))
}

fn url_template(key: &str, value: &str, needs: Option<&str>) -> Result<Option<String>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let bare = value.replace(['{', '}'], "");
    let scheme = bare.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
    let fits = matches!(scheme.as_deref(), Some("http" | "https")) && needs.is_none_or(|part| value.contains(part));
    if !fits {
        return Err(ConfigError::invalid(key, value, "an http(s) URL template"));
    }
    Ok(Some(value.to_owned()))
}

fn blank(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

impl EventsConfig {
    /// The settings of the running application, or the defaults outside one.
    #[must_use]
    pub fn current() -> Self {
        Context::current()
            .and_then(|_| laravel::config().get::<Self>().cloned())
            .unwrap_or_else(Self::defaults)
    }

    /// The defaults (`config/events.php` with no environment).
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            run_migrations: true,
            primary_key_type: "bigint".to_owned(),
            key_type: "bigint".to_owned(),
            default_timezone: String::new(),
            app_timezone: "UTC".to_owned(),
            default_duration: "PT2H".to_owned(),
            default_visibility: "public".to_owned(),
            default_max_guests: 0,
            default_guest_list: "hidden".to_owned(),
            default_show_counts: true,
            default_waitlist: true,
            max_duration: "P31D".to_owned(),
            geocode_on_create: false,
            venue_default_timezone: String::new(),
            max_radius_km: 500.0,
            default_radius_km: 25.0,
            tags_scope: String::new(),
            default_currency: String::new(),
            stop_promoting_before: "PT1H".to_owned(),
            hold_for: "PT30M".to_owned(),
            promotion_hold: "PT24H".to_owned(),
            check_in_opens_before: "PT3H".to_owned(),
            check_in_closes_after: "PT2H".to_owned(),
            check_in_url: String::new(),
            poster_bucket: "poster".to_owned(),
            poster_disk: String::new(),
            poster_max_kb: 10240,
            poster_min_width: 600,
            poster_min_height: 315,
            poster_fallback_url: String::new(),
            poster_variants: POSTER_VARIANTS.to_owned(),
            event_url: String::new(),
            event_link_url: String::new(),
            invitation_url: String::new(),
            rsvp_url: String::new(),
            json_ld_type: "Event".to_owned(),
            json_ld_unlisted: false,
            json_ld_expose_online_url: false,
            json_ld_organizer_type: "Organization".to_owned(),
            feed_keep_cancelled_for: "P30D".to_owned(),
            feed_max_events: 500,
            feed_name: "Events".to_owned(),
            routes_enabled: false,
            routes_prefix: "api".to_owned(),
            routes_auth: true,
            max_per_page: 100,
            rate_limit_api: 120,
            rate_limit_rsvp: 20,
            rate_limit_check_in: 300,
            rate_limit_feeds: 60,
            notifications_enabled: true,
            notifications_queue: String::new(),
            notify_actor: false,
            notifications_disabled: String::new(),
            notifications_audiences: String::new(),
            reminder_offsets: String::new(),
            reminder_max_lateness: "PT1H".to_owned(),
            all_day_reminder_at: "09:00".to_owned(),
            ability_create: String::new(),
            ability_admin: "events.admin".to_owned(),
            ability_venues: String::new(),
            ability_shared_venues: String::new(),
            slug_history: false,
            slug_max_length: 120,
        }
    }

    /// The key types name this build's (the `uuid-*` / `ulid-*` features), and an organizer tag
    /// scope has one key type to store.
    fn validate_key_types(&self) -> Result<(), ConfigError> {
        compiled_key_type(
            "events.primary_key_type",
            &self.primary_key_type,
            crate::keys::primary_key_type(),
            "uuid-ids` or `ulid-ids",
        )?;
        compiled_key_type(
            "events.key_type",
            &self.key_type,
            crate::keys::host_key_type(),
            "uuid-keys` or `ulid-keys",
        )?;
        // Tags keeps taggables (events) and scope owners (organizers) in one key type
        // (`tags.key_type`), which this build sets to the events' own: organizers must match.
        if let Some(scope) = blank(&self.tags_scope)
            && crate::keys::host_key_type() != crate::keys::primary_key_type()
        {
            return Err(ConfigError::invalid(
                "events.tags.scope",
                scope,
                format!(
                    "blank: an organizer scope needs events.key_type ({}) equal to events.primary_key_type ({}), as tags.key_type covers both",
                    crate::keys::host_key_type(),
                    crate::keys::primary_key_type()
                ),
            ));
        }
        Ok(())
    }

    /// Checks every value (the PHP twin's strict readers, at boot).
    ///
    /// # Errors
    ///
    /// The first invalid value.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_key_types()?;
        zone("events.defaults.timezone", &self.default_timezone)?;
        duration("events.defaults.duration", &self.default_duration)?;
        ensure_one_of(
            "events.defaults.visibility",
            &self.default_visibility,
            &["public", "unlisted", "private"],
        )?;
        ranged("events.defaults.max_guests", self.default_max_guests, 0, i64::MAX)?;
        ensure_one_of(
            "events.defaults.guest_list",
            &self.default_guest_list,
            &["hidden", "attendees", "public"],
        )?;
        duration("events.schedule.max_duration", &self.max_duration)?;
        zone("events.venues.default_timezone", &self.venue_default_timezone)?;
        if !(0.001..=20_038.0).contains(&self.max_radius_km) {
            return Err(ConfigError::invalid(
                "events.geo.max_radius_km",
                self.max_radius_km,
                "between 0.001 and 20038",
            ));
        }
        if !(0.001..=self.max_radius_km).contains(&self.default_radius_km) {
            return Err(ConfigError::invalid(
                "events.geo.default_radius_km",
                self.default_radius_km,
                format!("between 0.001 and {}", self.max_radius_km),
            ));
        }
        if let Some(scope) = blank(&self.tags_scope) {
            ensure_one_of("events.tags.scope", scope, &["organizer"])?;
        }
        duration("events.waitlist.stop_promoting_before", &self.stop_promoting_before)?;
        positive("events.payments.hold_for", &self.hold_for)?;
        positive("events.payments.promotion_hold", &self.promotion_hold)?;
        duration("events.check_in.opens_before", &self.check_in_opens_before)?;
        duration("events.check_in.closes_after", &self.check_in_closes_after)?;
        url_template("events.check_in.url", &self.check_in_url, Some("{code}"))?;
        if self.poster_bucket.trim().is_empty() {
            return Err(ConfigError::invalid("events.poster.bucket", "", "a bucket name"));
        }
        ranged("events.poster.max_kb", self.poster_max_kb, 1, i64::MAX)?;
        ranged("events.poster.min_width", self.poster_min_width, 1, i64::MAX)?;
        ranged("events.poster.min_height", self.poster_min_height, 1, i64::MAX)?;
        self.poster_variant_sizes()?;
        url_template("events.urls.event", &self.event_url, None)?;
        url_template("events.urls.event_link", &self.event_link_url, None)?;
        url_template("events.urls.invitation", &self.invitation_url, None)?;
        url_template("events.urls.rsvp", &self.rsvp_url, None)?;
        if self.json_ld_type.is_empty() || !self.json_ld_type.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(ConfigError::invalid(
                "events.seo.json_ld.type",
                &self.json_ld_type,
                "a schema.org type such as Event or MusicEvent",
            ));
        }
        ensure_one_of(
            "events.seo.json_ld.organizer_type",
            &self.json_ld_organizer_type,
            &["Organization", "Person"],
        )?;
        duration("events.feeds.keep_cancelled_for", &self.feed_keep_cancelled_for)?;
        ranged("events.feeds.max_events", self.feed_max_events, 1, 10_000)?;
        ranged("events.routes.max_per_page", self.max_per_page, 1, 1000)?;
        ranged("events.routes.rate_limits.api", self.rate_limit_api, 1, i64::MAX)?;
        ranged("events.routes.rate_limits.rsvp", self.rate_limit_rsvp, 1, i64::MAX)?;
        ranged(
            "events.routes.rate_limits.check_in",
            self.rate_limit_check_in,
            1,
            i64::MAX,
        )?;
        ranged("events.routes.rate_limits.feeds", self.rate_limit_feeds, 1, i64::MAX)?;
        for kind in self.disabled_notices() {
            ensure_one_of("events.notifications.types", &kind, &NOTICE_TYPES)?;
        }
        self.audiences()?;
        self.reminder_offset_list()?;
        duration("events.reminders.max_lateness", &self.reminder_max_lateness)?;
        if time_of_day(&self.all_day_reminder_at).is_none() {
            return Err(ConfigError::invalid(
                "events.reminders.all_day_at",
                &self.all_day_reminder_at,
                "a time of day such as 09:00",
            ));
        }
        ranged("events.slugs.max_length", self.slug_max_length, 16, 255)?;
        Ok(())
    }

    /// The default event zone: `EVENTS_TIMEZONE`, the app's zone, then UTC.
    #[must_use]
    pub fn timezone(&self) -> String {
        if let Ok(Some(zone)) = zone("events.defaults.timezone", &self.default_timezone) {
            return zone;
        }
        Some(self.app_timezone.clone())
            .filter(|zone| is_valid_zone(zone))
            .unwrap_or_else(|| "UTC".to_owned())
    }

    /// The app's zone (`APP_TIMEZONE`), UTC when unset or unknown: the index reads a filter date
    /// without `tz` in it, as PHP reads it in `app.timezone`.
    #[must_use]
    pub fn app_zone(&self) -> String {
        Some(self.app_timezone.clone())
            .filter(|zone| is_valid_zone(zone))
            .unwrap_or_else(|| "UTC".to_owned())
    }

    /// A venue's zone when none is given.
    #[must_use]
    pub fn venue_timezone(&self) -> Option<String> {
        zone("events.venues.default_timezone", &self.venue_default_timezone)
            .ok()
            .flatten()
    }

    fn duration_or(value: &str, fallback: IsoDuration) -> IsoDuration {
        IsoDuration::parse(value).unwrap_or(fallback)
    }

    /// The default event length.
    #[must_use]
    pub fn default_duration(&self) -> IsoDuration {
        Self::duration_or(&self.default_duration, IsoDuration::hours(2))
    }

    /// The longest event.
    #[must_use]
    pub fn max_duration(&self) -> IsoDuration {
        Self::duration_or(&self.max_duration, IsoDuration::days(31))
    }

    /// The schedule rules.
    #[must_use]
    pub fn schedule_rules(&self) -> crate::time::ScheduleRules {
        crate::time::ScheduleRules {
            default_duration: self.default_duration(),
            max_duration: self.max_duration(),
        }
    }

    /// The default visibility.
    #[must_use]
    pub fn visibility(&self) -> Visibility {
        Visibility::from_value(&self.default_visibility).unwrap_or(Visibility::Public)
    }

    /// The default guest list.
    #[must_use]
    pub fn guest_list(&self) -> GuestList {
        GuestList::from_value(&self.default_guest_list).unwrap_or(GuestList::Hidden)
    }

    /// Whether tags are scoped per organizer.
    #[must_use]
    pub fn tags_scoped_by_organizer(&self) -> bool {
        blank(&self.tags_scope) == Some("organizer")
    }

    /// No promotion this close to the start.
    #[must_use]
    pub fn stop_promoting_before(&self) -> IsoDuration {
        Self::duration_or(&self.stop_promoting_before, IsoDuration::hours(1))
    }

    /// How long a payment hold lasts.
    #[must_use]
    pub fn hold_for(&self) -> IsoDuration {
        Self::duration_or(&self.hold_for, IsoDuration::minutes(30))
    }

    /// How long a promoted paid RSVP is held.
    #[must_use]
    pub fn promotion_hold(&self) -> IsoDuration {
        Self::duration_or(&self.promotion_hold, IsoDuration::hours(24))
    }

    /// Check-in opens this long before the start.
    #[must_use]
    pub fn check_in_opens_before(&self) -> IsoDuration {
        Self::duration_or(&self.check_in_opens_before, IsoDuration::hours(3))
    }

    /// Check-in closes this long after the end.
    #[must_use]
    pub fn check_in_closes_after(&self) -> IsoDuration {
        Self::duration_or(&self.check_in_closes_after, IsoDuration::hours(2))
    }

    /// The QR payload template.
    #[must_use]
    pub fn check_in_url(&self) -> Option<String> {
        url_template("events.check_in.url", &self.check_in_url, Some("{code}"))
            .ok()
            .flatten()
    }

    /// The poster variant sizes, by name.
    ///
    /// # Errors
    ///
    /// When `EVENTS_POSTER_VARIANTS` is no object of `[width, height]` pairs.
    pub fn poster_variant_sizes(&self) -> Result<Vec<(String, u32, u32)>, ConfigError> {
        let invalid = || {
            ConfigError::invalid(
                "events.poster.variants",
                &self.poster_variants,
                "a JSON object of name => [width, height]",
            )
        };
        if self.poster_variants.trim().is_empty() {
            return Ok(Vec::new());
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&self.poster_variants) else {
            return Err(invalid());
        };
        let mut sizes = Vec::new();
        for (name, size) in map {
            let pair = size.as_array().filter(|pair| pair.len() == 2).ok_or_else(invalid)?;
            let width = pair[0]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0);
            let height = pair[1]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0);
            let (Some(width), Some(height)) = (width, height) else {
                return Err(invalid());
            };
            if name.trim().is_empty() {
                return Err(invalid());
            }
            sizes.push((name, width, height));
        }
        Ok(sizes)
    }

    /// The poster fallback URL.
    #[must_use]
    pub fn poster_fallback(&self) -> Option<String> {
        blank(&self.poster_fallback_url).map(str::to_owned)
    }

    /// The poster disk.
    #[must_use]
    pub fn poster_disk(&self) -> Option<String> {
        blank(&self.poster_disk).map(str::to_owned)
    }

    /// A URL template, when set.
    #[must_use]
    pub fn template(value: &str) -> Option<String> {
        blank(value).map(str::to_owned)
    }

    /// How long a feed keeps cancelled events.
    #[must_use]
    pub fn feed_keep_cancelled_for(&self) -> IsoDuration {
        Self::duration_or(&self.feed_keep_cancelled_for, IsoDuration::days(30))
    }

    /// The feeds' calendar name.
    #[must_use]
    pub fn feed_name(&self) -> String {
        blank(&self.feed_name).unwrap_or("Events").to_owned()
    }

    /// The API prefix without slashes.
    #[must_use]
    pub fn prefix(&self) -> String {
        self.routes_prefix.trim_matches('/').to_owned()
    }

    /// The notice types turned off.
    #[must_use]
    pub fn disabled_notices(&self) -> Vec<String> {
        self.notifications_disabled
            .split(',')
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Whether the notice type `kind` is on.
    #[must_use]
    pub fn notice_enabled(&self, kind: &str) -> bool {
        self.notifications_enabled && !self.disabled_notices().iter().any(|off| off == kind)
    }

    /// The configured audiences per notice type.
    ///
    /// # Errors
    ///
    /// When the value is no JSON object of status lists, or names a notice type that doesn't exist.
    pub fn audiences(&self) -> Result<BTreeMap<String, Vec<RsvpStatus>>, ConfigError> {
        let mut audiences = BTreeMap::new();
        if self.notifications_audiences.trim().is_empty() {
            return Ok(audiences);
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&self.notifications_audiences) else {
            return Err(ConfigError::invalid(
                "events.notifications.audiences",
                &self.notifications_audiences,
                "a JSON object of type => [statuses]",
            ));
        };
        for (kind, statuses) in map {
            let key = format!("events.notifications.audiences.{kind}");
            // A misspelt type would silently keep its default audience.
            if !crate::notices::NOTICE_TYPES.contains(&kind.as_str()) {
                return Err(ConfigError::invalid(
                    &key,
                    &kind,
                    crate::notices::NOTICE_TYPES.join(", "),
                ));
            }
            let list = statuses
                .as_array()
                .ok_or_else(|| ConfigError::invalid(&key, &statuses, "a list of RSVP statuses"))?;
            let mut parsed = Vec::new();
            for status in list {
                let found = status
                    .as_str()
                    .and_then(RsvpStatus::from_value)
                    .ok_or_else(|| ConfigError::invalid(&key, status, "going, held, waitlisted, interested"))?;
                parsed.push(found);
            }
            audiences.insert(kind, parsed);
        }
        Ok(audiences)
    }

    /// The audience of a notice type, or `default`.
    #[must_use]
    pub fn audience(&self, kind: &str, default: &[RsvpStatus]) -> Vec<RsvpStatus> {
        self.audiences()
            .ok()
            .and_then(|mut map| map.remove(kind))
            .unwrap_or_else(|| default.to_vec())
    }

    /// The default reminder offsets.
    ///
    /// # Errors
    ///
    /// When an offset is no duration between `PT5M` and `P31D`, or more than five are listed.
    pub fn reminder_offset_list(&self) -> Result<Vec<String>, ConfigError> {
        let key = "events.reminders.offsets";
        let mut list: Vec<String> = Vec::new();
        for offset in self
            .reminder_offsets
            .split(',')
            .map(str::trim)
            .filter(|offset| !offset.is_empty())
        {
            let seconds = duration(key, offset)?.total_seconds();
            if !(300..=31 * 86_400).contains(&seconds) {
                return Err(ConfigError::invalid(key, offset, "between PT5M and P31D"));
            }
            if !list.iter().any(|known| known == offset) {
                list.push(offset.to_owned());
            }
        }
        if list.len() > crate::input::REMINDERS_MAX {
            return Err(ConfigError::invalid(
                key,
                &self.reminder_offsets,
                format!("at most {} entries", crate::input::REMINDERS_MAX),
            ));
        }
        Ok(list)
    }

    /// The latest a reminder still goes out.
    #[must_use]
    pub fn reminder_max_lateness(&self) -> IsoDuration {
        Self::duration_or(&self.reminder_max_lateness, IsoDuration::hours(1))
    }

    /// The local time all-day reminders count back from.
    #[must_use]
    pub fn all_day_at(&self) -> (i8, i8) {
        time_of_day(&self.all_day_reminder_at).unwrap_or((9, 0))
    }

    /// The longest slug.
    #[must_use]
    pub fn slug_max(&self) -> usize {
        usize::try_from(self.slug_max_length.clamp(16, 255)).unwrap_or(120)
    }

    /// An ability name, when set.
    #[must_use]
    pub fn ability(value: &str) -> Option<&str> {
        blank(value)
    }
}

/// `value` (blank: `bigint`) is a key type, and the one this build stores.
fn compiled_key_type(key: &str, value: &str, compiled: &str, features: &str) -> Result<(), ConfigError> {
    let given = blank(value).unwrap_or("bigint").to_ascii_lowercase();
    ensure_one_of(key, &given, &["bigint", "uuid", "ulid"])?;
    if given != compiled {
        return Err(ConfigError::invalid(
            key,
            value,
            format!("{compiled}, the type this build stores (enable the `{features}` feature for another)"),
        ));
    }
    Ok(())
}
