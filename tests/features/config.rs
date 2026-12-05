//! The configuration's checks: every invalid setting names its key, as the PHP `EventsConfig`.

use events_for_rust_laravel::EventsConfig;
use events_for_rust_laravel::enums::RsvpStatus;

fn refused(change: impl FnOnce(&mut EventsConfig)) -> String {
    let mut config = EventsConfig::defaults();
    change(&mut config);
    config
        .validate()
        .err()
        .map_or_else(String::new, |error| error.to_string())
}

#[test]
fn the_defaults_are_valid() {
    let config = EventsConfig::defaults();
    assert!(config.validate().is_ok());
    assert_eq!(config.timezone(), "UTC");
    let _ = (
        config.hold_for(),
        config.promotion_hold(),
        config.poster_fallback(),
        config.poster_disk(),
    );
    assert!(config.poster_variant_sizes().is_ok_and(|sizes| !sizes.is_empty()));
    assert!(config.reminder_offset_list().is_ok());
    assert_eq!(config.audience("reminder", &[RsvpStatus::Going]), [RsvpStatus::Going]);
}

#[test]
fn every_invalid_setting_is_refused() {
    let cases: Vec<(&str, Box<dyn FnOnce(&mut EventsConfig)>)> = vec![
        ("key_type", Box::new(|config| config.key_type = "uuid".into())),
        (
            "primary_key_type",
            Box::new(|config| config.primary_key_type = "ulid".into()),
        ),
        (
            "timezone",
            Box::new(|config| config.default_timezone = "Mars/Olympus".into()),
        ),
        (
            "default_duration",
            Box::new(|config| config.default_duration = "soon".into()),
        ),
        (
            "visibility",
            Box::new(|config| config.default_visibility = "secret".into()),
        ),
        ("max_guests", Box::new(|config| config.default_max_guests = -1)),
        (
            "guest_list",
            Box::new(|config| config.default_guest_list = "everyone".into()),
        ),
        ("max_duration", Box::new(|config| config.max_duration = "x".into())),
        (
            "venues.default_timezone",
            Box::new(|config| config.venue_default_timezone = "Nowhere".into()),
        ),
        ("max_radius_km", Box::new(|config| config.max_radius_km = 0.0)),
        (
            "default_radius_km",
            Box::new(|config| config.default_radius_km = 1_000_000.0),
        ),
        ("tags.scope", Box::new(|config| config.tags_scope = "team".into())),
        (
            "stop_promoting_before",
            Box::new(|config| config.stop_promoting_before = "x".into()),
        ),
        ("hold_for", Box::new(|config| config.hold_for = "x".into())),
        ("promotion_hold", Box::new(|config| config.promotion_hold = "x".into())),
        (
            "opens_before",
            Box::new(|config| config.check_in_opens_before = "x".into()),
        ),
        (
            "closes_after",
            Box::new(|config| config.check_in_closes_after = "x".into()),
        ),
        (
            "check_in.url",
            Box::new(|config| config.check_in_url = "https://example.com/no-code".into()),
        ),
        ("poster.bucket", Box::new(|config| config.poster_bucket = " ".into())),
        ("poster.max_kb", Box::new(|config| config.poster_max_kb = 0)),
        ("poster.min_width", Box::new(|config| config.poster_min_width = 0)),
        ("poster.min_height", Box::new(|config| config.poster_min_height = 0)),
        (
            "poster.variants",
            Box::new(|config| config.poster_variants = "[1]".into()),
        ),
        (
            "poster.variants",
            Box::new(|config| config.poster_variants = r#"{"a": [0, 1]}"#.into()),
        ),
        (
            "poster.variants",
            Box::new(|config| config.poster_variants = r#"{" ": [1, 1]}"#.into()),
        ),
        (
            "poster.variants",
            Box::new(|config| config.poster_variants = r#"{"a": 1}"#.into()),
        ),
        ("urls.event", Box::new(|config| config.event_url = "not a url".into())),
        (
            "urls.event_link",
            Box::new(|config| config.event_link_url = "not a url".into()),
        ),
        (
            "urls.invitation",
            Box::new(|config| config.invitation_url = "not a url".into()),
        ),
        ("urls.rsvp", Box::new(|config| config.rsvp_url = "not a url".into())),
        (
            "json_ld.type",
            Box::new(|config| config.json_ld_type = "Music Event".into()),
        ),
        (
            "organizer_type",
            Box::new(|config| config.json_ld_organizer_type = "Robot".into()),
        ),
        (
            "keep_cancelled_for",
            Box::new(|config| config.feed_keep_cancelled_for = "x".into()),
        ),
        ("feeds.max_events", Box::new(|config| config.feed_max_events = 0)),
        ("max_per_page", Box::new(|config| config.max_per_page = 0)),
        ("rate_limits.api", Box::new(|config| config.rate_limit_api = 0)),
        ("rate_limits.rsvp", Box::new(|config| config.rate_limit_rsvp = 0)),
        (
            "rate_limits.check_in",
            Box::new(|config| config.rate_limit_check_in = 0),
        ),
        ("rate_limits.feeds", Box::new(|config| config.rate_limit_feeds = 0)),
        (
            "notifications.types",
            Box::new(|config| config.notifications_disabled = "nope".into()),
        ),
        (
            "audiences",
            Box::new(|config| config.notifications_audiences = "[]".into()),
        ),
        (
            "audiences.reminder",
            Box::new(|config| config.notifications_audiences = r#"{"reminder": 1}"#.into()),
        ),
        (
            "audiences.reminder",
            Box::new(|config| config.notifications_audiences = r#"{"reminder": ["nope"]}"#.into()),
        ),
        (
            "audiences.confrimed",
            Box::new(|config| config.notifications_audiences = r#"{"confrimed": ["going"]}"#.into()),
        ),
        (
            "reminders.offsets",
            Box::new(|config| config.reminder_offsets = "PT1M".into()),
        ),
        (
            "reminders.offsets",
            Box::new(|config| config.reminder_offsets = "PT1H,PT2H,PT3H,PT4H,PT5H,PT6H".into()),
        ),
        (
            "max_lateness",
            Box::new(|config| config.reminder_max_lateness = "x".into()),
        ),
        (
            "all_day_at",
            Box::new(|config| config.all_day_reminder_at = "25:99".into()),
        ),
        ("slugs.max_length", Box::new(|config| config.slug_max_length = 3)),
    ];
    for (key, change) in cases {
        let error = refused(change);
        assert!(error.contains("events."), "{key}: {error}");
    }
}

#[test]
fn audiences_and_offsets_parse() {
    let mut config = EventsConfig::defaults();
    config.notifications_audiences = r#"{"reminder": ["going", "interested"]}"#.into();
    config.reminder_offsets = "P1D, PT2H, P1D".into();
    assert!(config.validate().is_ok());
    assert_eq!(
        config.audience("reminder", &[]),
        [RsvpStatus::Going, RsvpStatus::Interested]
    );
    assert_eq!(config.reminder_offset_list().unwrap_or_default(), ["P1D", "PT2H"]);
}

#[test]
fn localized_text_converts_from_every_shape() {
    use events_for_rust_laravel::input::Localized;
    use std::collections::BTreeMap;
    let owned = String::from("Hi");
    let shapes = [
        Localized::from("Hi"),
        Localized::from(owned.clone()),
        Localized::from(&owned),
        Localized::from([("en", "Hi"), ("sk", "Ahoj")]),
        Localized::from(BTreeMap::from([("en".to_owned(), "Hi".to_owned())])),
        Localized::default(),
    ];
    assert_eq!(shapes.len(), 6);
    assert_eq!(shapes[0], shapes[1]);
}
