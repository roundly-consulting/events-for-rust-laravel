//! Hardening from the wave 6b bug hunt: hostile query strings and bodies, soft-deleted ticket
//! types and venues, durations past jiff's range, payment requests on every path, after-commit
//! failures, poster errors and the PHP reads the port had left out.

use std::sync::Arc;
use std::time::Instant;

use events_for_rust_laravel::data::{CreateEventData, PaymentRequest, TierData, TierRef, Who};
use events_for_rust_laravel::enums::{RsvpResponse, RsvpStatus, Visibility};
use events_for_rust_laravel::models::{Event, Rsvp};
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{CollectsAdmissionPayment, EventsError, EventsFake, events};
use laravel::testing::prelude::*;
use money_for_rust_laravel::Money;
use package_toolkit_for_rust_laravel::async_trait;
use serde_json::{Value, json};

use crate::common::{self, Scenario, User, r};

async fn call(app: &Application, user: Option<&User>, method: &str, uri: &str, body: Value) -> (u16, Value) {
    let request = match method {
        "GET" => app.get(uri),
        "POST" => app.post(uri),
        "PUT" => app.put(uri),
        "PATCH" => app.patch(uri),
        _ => app.delete(uri),
    }
    .header("accept", "application/json");
    let request = if body.is_null() { request } else { request.json(body) };
    let response = match user {
        Some(user) => request.acting_as(user).await,
        None => request.await,
    };
    (response.status().as_u16(), common::body(&response))
}

/// A collector that starts a checkout for every held seat and counts the calls.
#[derive(Default)]
struct Counting {
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl CollectsAdmissionPayment for Counting {
    async fn request(&self, rsvp: &Rsvp, _amount: &Money) -> Result<Option<PaymentRequest>, EventsError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(PaymentRequest {
            reference: format!("pay_{}", rsvp.id),
            url: Some(format!("https://pay.example.com/{}", rsvp.id)),
            expires_at: None,
        }))
    }
}

// ---- A1/B1: query nesting ----

#[laravel::test(app = common::create)]
async fn a_deeply_nested_query_key_is_dropped_instead_of_overflowing(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let deep = "[".repeat(30_000);
    let (status, _) = call(&app, None, "GET", &format!("/api/events?a{deep}=1"), Value::Null).await;
    assert_eq!(status, 200);
    let feed = app.get(format!("/api/events/feed.ics?a{deep}]=1")).await;
    assert_eq!(feed.status().as_u16(), 200);
    Ok(())
}

// ---- A2: a huge distinct list ----

#[laravel::test(app = common::create)]
async fn an_oversized_reorder_fails_fast(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let uri = format!("/api/events/{}/tiers/reorder", event.uuid);
    let order: Vec<i64> = (1..=50_000).collect();
    let started = Instant::now();
    let (status, body) = call(&app, Some(&ada), "POST", &uri, json!({ "order": order })).await;
    assert_eq!(status, 422, "{body}");
    assert!(body["errors"]["order"].is_array(), "{body}");
    assert!(started.elapsed().as_secs() < 5, "took {:?}", started.elapsed());
    // `distinct` still flags the repeats of a list within its size.
    let (status, body) = call(&app, Some(&ada), "POST", &uri, json!({ "order": [3, 3, 4] })).await;
    assert_eq!(status, 422);
    assert!(
        body["errors"]["order.0"].is_array() && body["errors"]["order.1"].is_array(),
        "{body}"
    );
    assert!(body["errors"]["order.2"].is_null(), "{body}");
    Ok(())
}

// ---- A3/B3, A16/B23: deleted ticket types ----

#[laravel::test(app = common::create)]
async fn a_deleted_ticket_type_sells_no_seats(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    handle.tiers().create(&TierData::new("A").key("a")).await?;
    let b = handle.tiers().create(&TierData::new("B").key("b")).await?;
    handle.tiers().remove(TierRef::Key("a".into())).await?;
    let bob = r(&common::user("Bob").await?);
    let named = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(Some(TierRef::Key("a".into())), 0, None)
        .await;
    assert_eq!(named.err().map(|error| error.error_code()), Some("tier_not_found"));
    let picked = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    assert_eq!(picked.tier_id, Some(b.id));

    // With every ticket type deleted the event is free again.
    handle.tiers().remove(TierRef::Key("b".into())).await.ok();
    let free = Scenario::capacity(10).create(&ada).await?;
    let free_handle = events().of(&free).by(Some(&r(&ada)));
    free_handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("10"))
        .await?;
    free_handle.tiers().remove(TierRef::Key("paid".into())).await?;
    let cid = r(&common::user("Cid").await?);
    let going = events()
        .of(&free)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    assert_eq!((going.status, going.tier_id), (RsvpStatus::Going, None));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn deleted_ticket_types_leave_the_free_filter_the_path_key_and_the_doctor(
    app: Application,
) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    let paid = handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("10"))
        .await?;
    handle.tiers().remove(TierRef::Id(paid.id)).await?;
    let (_, body) = call(&app, None, "GET", "/api/events?filter[free]=1", Value::Null).await;
    assert_eq!(body["total"], json!(1), "{body}");
    let doctor = app.command("events:doctor --json").await;
    assert!(!doctor.output().contains("\"payments\""), "{}", doctor.output());

    // A deleted ticket type keyed like another one's id doesn't take the path.
    let other = Scenario::capacity(10).create(&ada).await?;
    let other_handle = events().of(&other).by(Some(&r(&ada)));
    let first = other_handle
        .tiers()
        .create(&TierData::new("First").key("first"))
        .await?;
    let keyed = other_handle
        .tiers()
        .create(&TierData::new("Numbered").key(first.id.to_string()))
        .await?;
    other_handle.tiers().remove(TierRef::Id(keyed.id)).await?;
    let uri = format!("/api/events/{}/tiers/{}", other.uuid, first.id);
    let (status, body) = call(&app, Some(&ada), "PATCH", &uri, json!({ "capacity": 4 })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["capacity"], json!(4), "{body}");
    Ok(())
}

// ---- A24 ----

#[laravel::test(app = common::create)]
async fn a_late_payment_for_a_deleted_ticket_type_is_refused(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    app.swap_as::<dyn CollectsAdmissionPayment>(Arc::new(Counting::default()));
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("10").capacity(1))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let held = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let reference = format!("pay_{}", held.id);
    common::freeze(&app, Some("2027-01-02T12:00:00Z"));
    events()
        .sweep(events_for_rust_laravel::data::SweepOptions::default())
        .await?;
    handle.tiers().remove(TierRef::Key("paid".into())).await?;
    let late = events().rsvps().confirm_payment(&reference).await;
    assert_eq!(late.err().map(|error| error.error_code()), Some("hold_expired"));
    let manual = handle.attendees().confirm(&Who::from(bob.clone()), None).await;
    assert_eq!(manual.err().map(|error| error.error_code()), Some("hold_expired"));
    Ok(())
}

// ---- A4, A25 (fake), docs: the payment request of an answer ----

#[laravel::test(app = common::create)]
async fn an_accepted_invitation_to_a_paid_tier_asks_for_payment(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let collector = Arc::new(Counting::default());
    app.swap_as::<dyn CollectsAdmissionPayment>(Arc::clone(&collector) as Arc<dyn CollectsAdmissionPayment>);
    let fake: Arc<EventsFake> = app.swap(EventsFake::default());
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let mut data = CreateEventData::new("Secret", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    data.visibility = Some(Visibility::Private);
    data.capacity = Some(10);
    data.actor = Some(me.clone());
    let event = events().create(&data).await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle.publish().await?;
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("20"))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let sent = handle.invitations().send(&bob, None).await?;
    let rsvp = events()
        .invitations()
        .accept(sent.token.expose(), RsvpResponse::Going, Some(&bob))
        .await?;
    assert_eq!(rsvp.status, RsvpStatus::Held);
    assert_eq!(collector.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(rsvp.payment_reference, Some(format!("pay_{}", rsvp.id)));
    assert_eq!(rsvp.payment_url, Some(format!("https://pay.example.com/{}", rsvp.id)));
    fake.assert_payment_requested(Some(event.id));

    // The attendee's own answer returns the checkout too, and the fake sees the request.
    let cid = r(&common::user("Cid").await?);
    let sent = handle.invitations().send(&cid, None).await?;
    events()
        .invitations()
        .accept(sent.token.expose(), RsvpResponse::Interested, Some(&cid))
        .await?;
    let held = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    assert_eq!(held.payment_url, Some(format!("https://pay.example.com/{}", held.id)));
    assert_eq!(collector.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        fake.recorded(Some(events_for_rust_laravel::enums::EventOperation::RequestPayment))
            .len(),
        2
    );
    Ok(())
}

// ---- A5/B4: durations past jiff's range ----

#[laravel::test(app = common::create)]
async fn a_duration_past_the_calendar_is_too_long_not_a_panic(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let uri = format!("/api/events/{}", event.uuid);
    for duration in ["P7304485D", "P7304484D", "P99999999D", "PT999999999999H", "P20000Y"] {
        let (status, body) = call(&app, Some(&ada), "PATCH", &uri, json!({ "duration": duration })).await;
        assert_eq!(status, 422, "{duration}: {body}");
        assert_eq!(body["code"], json!("invalid_schedule"), "{duration}: {body}");
    }
    for reminder in ["P99999999999999Y", "PT9223372036854775807S", "P1D"] {
        let (status, body) = call(&app, Some(&ada), "PATCH", &uri, json!({ "reminders": [reminder] })).await;
        let expected = if reminder == "P1D" { 200 } else { 422 };
        assert_eq!(status, expected, "{reminder}: {body}");
    }
    assert!(events_for_rust_laravel::time::IsoDuration::parse("P99999999999999Y").is_none());
    assert!(events_for_rust_laravel::time::reminder_due(event.starts_at, "UTC", "P99999999D").is_none());
    Ok(())
}

// ---- A9: poster errors ----

/// A 1×1 PNG.
/// A valid 1×1 RGB PNG.
const PIXEL: [u8; 69] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef,
    0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn tiny_posters() -> Application {
    common::create_with(&[("EVENTS_POSTER_MIN_WIDTH", "1"), ("EVENTS_POSTER_MIN_HEIGHT", "1")])
}

#[laravel::test(app = common::create)]
async fn a_refused_poster_answers_invalid_poster(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    laravel::storage::fake("public")?;
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    let text = media_library_for_rust_laravel::data::FileSource::Bytes {
        bytes: b"not an image".to_vec(),
        name: Some("notes.txt".to_owned()),
    };
    let refused = handle.poster(Some(text), None).await.err();
    assert_eq!(refused.as_ref().map(EventsError::error_code), Some("invalid_poster"));
    assert_eq!(refused.map(|error| error.status()), Some(422));

    let uri = format!("/api/events/{}/poster", event.uuid);
    let (status, body) = call(&app, Some(&ada), "PUT", &uri, json!({ "draft": "no-such-draft" })).await;
    assert_eq!((status, &body["code"]), (422, &json!("invalid_poster")), "{body}");
    let (status, body) = call(&app, Some(&ada), "PUT", &uri, json!({ "draft": "x".repeat(300) })).await;
    assert_eq!((status, &body["code"]), (422, &json!("validation_failed")), "{body}");
    let (status, body) = call(&app, Some(&ada), "PUT", &uri, json!({})).await;
    assert_eq!(status, 422);
    assert_eq!(
        body["message"],
        // PHP names `draft` "upload" (`events::validation.attributes.draft`).
        json!("The poster field is required when upload is not present."),
        "{body}"
    );
    Ok(())
}

// ---- A11 + the poster read ----

#[laravel::test(app = tiny_posters)]
async fn a_force_deleted_event_takes_its_poster_along(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    laravel::storage::fake("public")?;
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    let pixel = media_library_for_rust_laravel::data::FileSource::Bytes {
        bytes: PIXEL.to_vec(),
        name: Some("poster.png".to_owned()),
    };
    handle.poster(Some(pixel), None).await?;
    assert!(event.poster().await?.is_some());
    assert!(event.poster_url(None).await?.is_some_and(|url| !url.is_empty()));
    assert_eq!(laravel::db::table("media").count().await?, 1);

    let draft = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut draft_handle = events().of(&draft).by(Some(&r(&ada)));
    let pixel = media_library_for_rust_laravel::data::FileSource::Bytes {
        bytes: PIXEL.to_vec(),
        name: Some("poster.png".to_owned()),
    };
    draft_handle.poster(Some(pixel), None).await?;
    assert_eq!(laravel::db::table("media").count().await?, 2);
    draft_handle.delete(true).await?;
    assert!(Event::query().find(draft.id).await?.is_none());
    assert_eq!(
        laravel::db::table("media").count().await?,
        1,
        "only the kept event's poster is left"
    );
    Ok(())
}

// ---- A10: categories ----

#[laravel::test(app = common::create)]
async fn the_category_filter_matches_any_listed_category(app: Application) -> laravel::Result<()> {
    use tags_for_rust_laravel::data::TagInput;
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let categories = tags_for_rust_laravel::tags().await?.tag_type("events:category")?;
    for name in ["music", "jazz"] {
        categories.find_or_create(name).await?;
    }
    for name in ["music", "jazz"] {
        let event = Scenario::capacity(5).create(&ada).await?;
        let mut handle = events().of(&event).by(Some(&r(&ada)));
        handle.categorize(Some(TagInput::Name(name.to_owned()))).await?;
        let category = event.category().await?;
        assert_eq!(category.and_then(|tag| tag.name_text()), Some(name.to_owned()));
    }
    let (_, body) = call(
        &app,
        None,
        "GET",
        "/api/events?filter[category]=music,jazz",
        Value::Null,
    )
    .await;
    assert_eq!(body["total"], json!(2), "{body}");
    let (_, body) = call(&app, None, "GET", "/api/events?filter[category]=music", Value::Null).await;
    assert_eq!(body["total"], json!(1), "{body}");
    Ok(())
}

// ---- A14/B26: a failing after-commit listener ----

#[laravel::test(app = common::create)]
async fn a_failing_listener_after_the_commit_does_not_fail_the_write(app: Application) -> laravel::Result<()> {
    if !common::on_sqlite() {
        return Ok(());
    }
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    let bob = r(&common::user("Bob").await?);
    handle.invitations().send(&bob, None).await?;
    // Publishing sends the draft invitations after the commit, and that send fails.
    laravel::db::query!(
        "create trigger refuse_tokens before update on event_invitations begin select raise(abort, 'disk full'); end"
    )
    .statement()
    .await?;
    handle.publish().await?;
    assert!(handle.phase()?.is_published());
    Ok(())
}

// ---- A17: list fields sent as objects ----

#[laravel::test(app = common::create)]
async fn list_fields_sent_as_objects_are_read_as_lists(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let uri = format!("/api/events/{}", event.uuid);
    let body = json!({ "reminders": { "first": "P1D" }, "labels": { "0": "Jazzy" } });
    let (status, body) = call(&app, Some(&ada), "PATCH", &uri, body).await;
    assert_eq!(status, 200, "{body}");
    let fresh = Event::query().find(event.id).await?.unwrap_or(event);
    assert_eq!(fresh.own_reminders(), Some(vec!["P1D".to_owned()]));
    let labels = events().of(&fresh).labels().all().await?;
    assert_eq!(labels.len(), 1);
    Ok(())
}

// ---- A18 ----

#[laravel::test(app = common::create)]
async fn a_failed_ticket_type_insert_is_no_taken_key(app: Application) -> laravel::Result<()> {
    if !common::on_sqlite() {
        return Ok(());
    }
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    laravel::db::query!(
        "create trigger refuse_tiers before insert on event_admission_tiers begin select raise(abort, 'disk full'); end"
    )
    .statement()
    .await?;
    let failed = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .tiers()
        .create(&TierData::new("General"))
        .await;
    assert_eq!(failed.err().map(|error| error.error_code()), Some("server_error"));
    Ok(())
}

// ---- A19 + docs: events:geocode ----

#[laravel::test(app = common::create)]
async fn the_geocode_command_skips_trashed_venues_and_honours_its_options(app: Application) -> laravel::Result<()> {
    use events_for_rust_laravel::data::VenueData;
    use geolocation_for_rust_laravel::{GeolocationApi, GeolocationFake, GeolocationType, Location};
    common::freeze(&app, None);
    let place = |city: &str| Location::new("Main 1", "Main 1", city, "SK", 48.1, 17.1, GeolocationType::Geolocation);
    let fake = Arc::new(
        GeolocationFake::new()
            .seed("Main 1, Bratislava, SK", place("Bratislava"))
            .seed("Main 1, Kosice, SK", place("Kosice"))
            .seed("Main 1, Nitra, SK", place("Nitra")),
    );
    app.swap_as(Arc::clone(&fake) as Arc<dyn GeolocationApi>);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let venues = events().venues().by(Some(&me));
    let mut made = Vec::new();
    for city in ["Bratislava", "Kosice", "Nitra"] {
        let mut data = VenueData::new(city);
        data.address.street = Some("Main 1".to_owned());
        data.address.city = Some(city.to_owned());
        data.address.country = Some("SK".to_owned());
        data.owner = Some(me.clone());
        made.push(venues.create(&data).await?);
    }
    venues.delete(&made[2]).await?;
    app.command("events:geocode --chunk=1").await.assert_successful();
    let geocoded = |id: i64| async move {
        events_for_rust_laravel::models::Venue::query()
            .find(id)
            .await
            .map(|venue| venue.is_some_and(|venue| venue.geocoded_at.is_some()))
    };
    assert!(geocoded(made[0].id).await?);
    assert!(geocoded(made[1].id).await?, "the second chunk ran");
    assert!(!geocoded(made[2].id).await?, "a trashed venue isn't geocoded");

    // `--missing` keeps `--force` to the venues without coordinates.
    let mut bare = VenueData::new("Bare");
    bare.owner = Some(me.clone());
    let bare = venues.create(&bare).await?;
    let before = events_for_rust_laravel::models::Venue::query()
        .find(made[0].id)
        .await?
        .and_then(|venue| venue.geocoded_at);
    common::freeze(&app, Some("2027-01-05T12:00:00Z"));
    app.command("events:geocode --force --missing")
        .await
        .assert_successful();
    let after = events_for_rust_laravel::models::Venue::query()
        .find(made[0].id)
        .await?
        .and_then(|venue| venue.geocoded_at);
    assert_eq!(before, after, "a geocoded venue isn't redone with --missing");
    let _ = bare;
    Ok(())
}

// ---- A25: the index zone, trashed venues in calendars ----

fn tokyo() -> Application {
    common::create_with(&[("EVENTS_TIMEZONE", "Asia/Tokyo")])
}

#[laravel::test(app = tokyo)]
async fn the_events_zone_is_not_the_index_default(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let mut data = CreateEventData::new(
        "Concert",
        r(&ada),
        ScheduleInput::starting("2027-02-10 20:00").lasting("2 hours"),
    );
    data.schedule.timezone = Some("Europe/Bratislava".to_owned());
    data.actor = Some(r(&ada));
    let event = events().create(&data).await?;
    events().of(&event).by(Some(&r(&ada))).publish().await?;
    // The event runs 19:00-21:00 UTC. Read in the app's zone (UTC), 21:30 is past its end; read
    // in Tokyo (the events zone) it would be 12:30 UTC, before it.
    let (_, body) = call(
        &app,
        None,
        "GET",
        "/api/events?filter[from]=2027-02-10%2021:30",
        Value::Null,
    )
    .await;
    assert_eq!(body["total"], json!(0), "21:30 UTC is after the end: {body}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn calendars_leave_out_a_trashed_venue(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let venue_id = event.venue_id.unwrap_or_default();
    events_for_rust_laravel::models::Venue::query()
        .filter(events_for_rust_laravel::models::Venue::id.eq(venue_id))
        .update()
        .deleted_at(Some(events_for_rust_laravel::time::now()))
        .await?;
    let ics = events().of(&event).ics(None).await?.to_string();
    assert!(!ics.contains("Blue Note"), "{ics}");
    let ld = events().json_ld(&event).await?.unwrap_or_default().to_string();
    assert!(!ld.contains("Blue Note"), "{ld}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_doctor_names_the_event_url_variable(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let report = app.command("events:doctor --json").await;
    report.assert_output_contains("EVENTS_URL is blank");
    Ok(())
}

// ---- B28: check-in of a vanished attendee ----

#[laravel::test(app = common::create)]
async fn a_vanished_attendee_is_not_checked_in(app: Application) -> laravel::Result<()> {
    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let bob = common::user("Bob").await?;
    let rsvp = events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    let code = rsvp.check_in_code_text().unwrap_or_default();
    laravel::db::table("users")
        .filter(laravel::db::col("id").eq(bob.id))
        .delete()
        .await?;
    let refused = events().check_in(&code, &r(&ada), None, true).await;
    assert_eq!(refused.err().map(|error| error.error_code()), Some("rsvp_not_found"));
    let manual = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .attendees()
        .check_in(&Who::from(r(&bob)), None)
        .await;
    assert_eq!(manual.err().map(|error| error.error_code()), Some("rsvp_not_found"));
    let fresh = Rsvp::query().find(rsvp.id).await?.and_then(|rsvp| rsvp.checked_in_at);
    assert!(fresh.is_none());
    Ok(())
}

// ---- B25: a failed delivery is retried ----

struct Broken;

#[async_trait]
impl events_for_rust_laravel::DeliversEventNotices for Broken {
    async fn deliver(&self, _notice: &events_for_rust_laravel::EventNotice) -> Result<(), EventsError> {
        Err(EventsError::Framework(laravel::Error::msg("the mail server is down")))
    }
}

#[laravel::test(app = common::create)]
async fn a_failed_delivery_fails_the_job_so_it_retries(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    app.swap_as::<dyn events_for_rust_laravel::DeliversEventNotices>(Arc::new(Broken));
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let bob = common::user("Bob").await?;
    // The answer itself never fails on a notice.
    events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    let job = events_for_rust_laravel::notices::SendEventNoticeJob {
        kind: "confirmed".to_owned(),
        event_id: event.id,
        rsvp_id: None,
        recipient_type: "User".to_owned(),
        recipient_id: bob.id,
        data: events_for_rust_laravel::notices::NoticeData::default(),
    };
    assert!(job.dispatch().await.is_err());
    Ok(())
}

// ---- docs: the invitation's expiry ----

#[laravel::test(app = common::create)]
async fn an_invitation_expires_at_the_start_unless_postponed(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    let bob = r(&common::user("Bob").await?);
    let sent = handle.invitations().send(&bob, None).await?;
    assert_eq!(sent.invitation.expires_at().await?, Some(event.starts_at));
    handle.postpone(None).await?;
    assert_eq!(sent.invitation.expires_at().await?, None);
    Ok(())
}

// ---- B15: more venues in the radius than a driver binds ----

#[laravel::test(app = common::create)]
async fn a_radius_holding_more_venues_than_the_driver_binds_still_answers(app: Application) -> laravel::Result<()> {
    // Past each driver's parameter limit: SQLite 32,766, PostgreSQL and MySQL 65,535.
    let sql = if common::on_sqlite() {
        venues_sql(33_000, "'{\"en\":\"Hall\"}'")
    } else if common::on_mysql() {
        // MySQL caps recursive CTEs at 1,000 levels and reads `||` as OR: five digit tables instead.
        "insert into event_venues (name, slug, latitude, longitude, timezone) \
         with d(x) as (select 0 union all select 1 union all select 2 union all select 3 union all select 4 \
         union all select 5 union all select 6 union all select 7 union all select 8 union all select 9) \
         select cast('{\"en\":\"Hall\"}' as json), concat('hall-', n.i), 48.14, 17.10, 'UTC' \
         from (select a.x + 10 * b.x + 100 * c.x + 1000 * e.x + 10000 * f.x + 1 as i \
         from d a cross join d b cross join d c cross join d e cross join d f) n where n.i <= 66000"
            .to_owned()
    } else {
        venues_sql(66_000, "cast('{\"en\":\"Hall\"}' as json)")
    };
    laravel::db::default_connection()?
        .query(laravel::db::AssertSqlSafe(sql))
        .statement()
        .await?;
    let (status, body) = call(&app, None, "GET", "/api/events?filter[near]=48.14,17.10,1", Value::Null).await;
    assert_eq!((status, &body["total"]), (200, &json!(0)), "{body}");
    Ok(())
}

/// `count` venues named `name`, from a recursive CTE (SQLite and PostgreSQL).
fn venues_sql(count: u32, name: &str) -> String {
    format!(
        "with recursive n(i) as (select 1 union all select i + 1 from n where i < {count}) \
         insert into event_venues (name, slug, latitude, longitude, timezone) \
         select {name}, 'hall-' || i, 48.14, 17.10, 'UTC' from n"
    )
}
