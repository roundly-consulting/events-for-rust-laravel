//! Calendars and SEO: one event's `.ics`, a public feed, a person's feed and JSON-LD.

use events_for_rust_laravel::data::EventFeedQuery;
use events_for_rust_laravel::events;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn calendars_list_the_events_a_viewer_sees(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = r(&common::user("Bob").await?);
    let event = Scenario::default().create(&ada).await?;
    let draft = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;

    let one = events().of(&event).ics(Some(&bob)).await?;
    assert!(one.content.starts_with("BEGIN:VCALENDAR\r\n"));
    assert!(one.content.contains("SUMMARY:Concert"));
    assert_eq!(one.filename, "concert.ics");
    assert!(one.disposition().starts_with("attachment"));

    let both = events().ics(&[event.clone(), draft], Some(&bob)).await?;
    assert_eq!(both.content.matches("BEGIN:VEVENT").count(), 1);

    let feed = events().feeds().public(&EventFeedQuery::default()).await?;
    assert_eq!(feed.content.matches("BEGIN:VEVENT").count(), 1);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let mine = events().feeds().of(&bob, false).await?;
    assert_eq!(mine.content.matches("BEGIN:VEVENT").count(), 1);

    let json_ld = events().json_ld(&event).await?.unwrap_or_default();
    assert_eq!(json_ld["@type"], "Event");
    assert_eq!(json_ld["name"], "Concert");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn feeds_filter_and_calendars_cover_every_state(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let event = Scenario::default().create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle
        .labels()
        .attach(&[tags_for_rust_laravel::data::TagInput::Name("Live".to_owned())])
        .await?;
    for query in [
        EventFeedQuery {
            label: Some("live".to_owned()),
            ..EventFeedQuery::default()
        },
        EventFeedQuery {
            category: Some("music".to_owned()),
            ..EventFeedQuery::default()
        },
        EventFeedQuery {
            organizer: Some(me.clone()),
            venue: event.venue_id,
            name: Some("Ada's events".to_owned()),
            ..EventFeedQuery::default()
        },
    ] {
        let feed = events().feeds().public(&query).await?;
        assert!(feed.content.starts_with("BEGIN:VCALENDAR"));
    }

    handle.move_online("https://meet.example.com/live", true).await?;
    assert!(handle.ics(None).await?.content.contains("meet.example.com"));
    handle.postpone(Some("Storm; wind, rain")).await?;
    assert!(handle.ics(None).await?.content.contains("BEGIN:VEVENT"));
    handle.cancel(Some("Gone")).await?;
    assert!(handle.ics(None).await?.content.contains("STATUS:CANCELLED"));
    let json_ld = handle.json_ld().await?.unwrap_or_default();
    assert_eq!(json_ld["eventStatus"], "https://schema.org/EventCancelled");
    let tag = events_for_rust_laravel::json_ld::script_tag(&json_ld);
    assert!(tag.starts_with("<script type=\"application/ld+json\">"));
    assert_eq!(events_for_rust_laravel::json_ld::render(handle.event()).await?, tag);

    let mut data = events_for_rust_laravel::data::CreateEventData::new(
        "Festival",
        me.clone(),
        events_for_rust_laravel::time::ScheduleInput::all_day("2027-03-01", Some("2027-03-03".to_owned())),
    );
    data.actor = Some(me.clone());
    let festival = events().create(&data).await?;
    let mut festival_handle = events().of(&festival).by(Some(&me));
    festival_handle.publish().await?;
    assert!(
        festival_handle
            .ics(None)
            .await?
            .content
            .contains("DTSTART;VALUE=DATE:20270301")
    );
    Ok(())
}
