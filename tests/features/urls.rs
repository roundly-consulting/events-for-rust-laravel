//! Page links from the `EVENTS_URL*` templates, and the time helpers' edges.

use events_for_rust_laravel::data::CreateEventData;
use events_for_rust_laravel::enums::Visibility;
use events_for_rust_laravel::time::{self, IsoDuration, ScheduleInput};
use events_for_rust_laravel::{EventUrls, TemplateEventUrls, events};
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

fn with_templates() -> Application {
    common::create_with(&[
        ("EVENTS_URL", "https://example.com/{locale}/events/{slug}"),
        ("EVENTS_LINK_URL", "https://example.com/e/{uuid}"),
        ("EVENTS_INVITATION_URL", "https://example.com/invitations/{token}"),
        ("EVENTS_RSVP_URL", "https://example.com/events/{uuid}/rsvps/{rsvp}"),
    ])
}

#[laravel::test(app = with_templates)]
async fn the_templates_fill_in(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let event = Scenario::default().create(&ada).await?;
    let urls = TemplateEventUrls;
    assert_eq!(
        urls.event(&event).as_deref(),
        Some("https://example.com/en/events/concert")
    );
    assert_eq!(
        urls.invitation("INV1-X").as_deref(),
        Some("https://example.com/invitations/INV1-X")
    );
    let bob = r(&common::user("Bob").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    assert!(
        urls.rsvp(&rsvp, &event)
            .is_some_and(|url| url.ends_with(&format!("/rsvps/{}", rsvp.id)))
    );
    assert!(events_for_rust_laravel::check_in_qr(&rsvp, None).await?.is_some());

    let mut data = CreateEventData::new("Hidden", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    data.visibility = Some(Visibility::Unlisted);
    let hidden = events().create(&data).await?;
    assert_eq!(
        urls.event(&hidden),
        Some(format!("https://example.com/e/{}", hidden.uuid))
    );
    Ok(())
}

#[test]
fn the_time_helpers_follow_php() {
    let instant: laravel::time::Timestamp = "2027-03-28T00:30:00Z".parse().unwrap_or_else(|_| panic!("a time"));
    assert_eq!(time::local_date(instant, "Europe/Bratislava"), "2027-03-28");
    assert_eq!(time::format_in(instant, "Europe/Bratislava", "%H:%M"), "01:30");
    assert!(time::iso_in(instant, "America/New_York").ends_with("-04:00"));
    assert_eq!(time::zulu(instant), "2027-03-28T00:30:00Z");
    assert_eq!(time::second(instant), instant);
    assert!(!time::is_valid_zone("Mars/Olympus"));
    // PHP's `Timezones::isValid`: `listIdentifiers(ALL_WITH_BC)`, spelled exactly, never the
    // host's time zone database (CI runners ship it without the links; macOS adds `posixrules`).
    for zone in [
        "Europe/Bratislava",
        "UTC",
        "Europe/Kiev",
        "US/Eastern",
        "GMT",
        "Factory",
    ] {
        assert!(time::is_valid_zone(zone), "{zone}");
    }
    for zone in ["posixrules", "localtime", "europe/bratislava", " UTC", "+01:00", ""] {
        assert!(!time::is_valid_zone(zone), "{zone}");
    }
    assert!(time::start_of_day("2027-03-28", "Europe/Bratislava").is_ok());
    assert!(time::start_of_day("not a day", "UTC").is_err());

    let day = IsoDuration::parse("P1DT2H").unwrap_or_else(|| panic!("a duration"));
    assert_eq!(day.total_seconds(), 26 * 3600);
    assert_eq!(day.spec(), "P1DT2H");
    let zone = time::zone("Europe/Bratislava");
    // Wall-clock arithmetic: across the spring-forward night the round trip loses the hour.
    let later = day.add_in(instant, &zone);
    assert_eq!(day.sub_in(later, &zone).to_string(), "2027-03-27T23:30:00Z");
    assert_eq!(day.sub_from(day.add_to(instant)), instant);
    assert!(IsoDuration::parse("P").is_none());
    assert!(IsoDuration::lenient("3 hours").is_some());
    assert!(IsoDuration::lenient("someday").is_none());
    let _ = ScheduleInput::starting("2027-02-10 20:00")
        .ending("2027-02-10 23:00")
        .doors("2027-02-10 19:00");
}
