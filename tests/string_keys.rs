//! The key-type builds: host models keyed by UUID or ULID (`EVENTS_KEY_TYPE`, the `uuid-keys` /
//! `ulid-keys` feature) and events keyed by UUID or ULID (`EVENTS_PRIMARY_KEY_TYPE`, the
//! `uuid-ids` / `ulid-ids` feature), each on its own or both:
//! `cargo test --features sqlite,uuid-keys,uuid-ids --test string_keys`. The PHP twin's
//! `events.key_type` and `events.primary_key_type`.

#![cfg(any(
    feature = "uuid-keys",
    feature = "ulid-keys",
    feature = "uuid-ids",
    feature = "ulid-ids"
))]
#![allow(clippy::too_many_lines)]

use events_for_rust_laravel::data::{CreateEventData, RepairOptions, VenueData};
use events_for_rust_laravel::enums::{EventPhase, RsvpResponse, RsvpStatus};
use events_for_rust_laravel::models::{Event, EventHost, Rsvp};
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{
    Attendee, EventId, EventsError, EventsServiceProvider, HostKey, ModelRef, Organizer, RefKey, events, host_key_type,
    primary_key_type,
};
use geolocation_for_rust_laravel::GeolocationServiceProvider;
use laravel::foundation::ApplicationBuilder;
use laravel::model::{create, model};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use lifecycle_for_rust_laravel::LifecycleServiceProvider;
use media_library_for_rust_laravel::MediaLibraryServiceProvider;
use money_for_rust_laravel::MoneyServiceProvider;
use qr_for_rust_laravel::QrServiceProvider;
use query_builder_for_rust_laravel::QueryBuilderServiceProvider;
use sluggable_for_rust_laravel::SluggableServiceProvider;
use tags_for_rust_laravel::TagsServiceProvider;
use tags_for_rust_laravel::data::TagInput;
use translatable_for_rust_laravel::TranslatableServiceProvider;

laravel::db::migrations!(fn string_migrations = "tests/string_migrations");

/// An organizer and attendee keyed by this build's host key type.
#[model(table = "members", morph = "member")]
pub struct Member {
    /// The key.
    pub id: HostKey,
    /// The name.
    #[default]
    pub name: String,
    /// The address notices go to.
    pub email: Option<String>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
}

impl package_toolkit_for_rust_laravel::database::SoftDeletable for Member {}
impl Organizer for Member {}
impl Attendee for Member {}

/// A key type other than `key_type`, for the mismatch checks.
fn other(key_type: &str) -> &'static str {
    if key_type == "bigint" { "uuid" } else { "bigint" }
}

fn configure(key_type: &str, primary_key_type: &str, extra: &[(&str, &str)]) -> ApplicationBuilder {
    let mut envs = vec![
        (
            "DB_CONNECTION".to_owned(),
            std::env::var("DB_CONNECTION").unwrap_or_else(|_| "sqlite".to_owned()),
        ),
        (
            "DATABASE_URL".to_owned(),
            std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".to_owned()),
        ),
        (
            "APP_KEY".to_owned(),
            format!("base64:{}", "a2tra2tra2tra2tra2tra2tra2tra2tra2tra2tra2s="),
        ),
        ("APP_URL".to_owned(), "https://example.com".to_owned()),
        ("QUEUE_CONNECTION".to_owned(), "sync".to_owned()),
        ("TRANSLATABLE_LOCALES".to_owned(), "en,sk".to_owned()),
        ("SLUGGABLE_SUPPORTED_LOCALES".to_owned(), "en,sk".to_owned()),
        ("GEOLOCATION_IPINFO_RATELIMIT_ENABLED".to_owned(), "false".to_owned()),
        ("GEOLOCATION_GOOGLE_RATELIMIT_ENABLED".to_owned(), "false".to_owned()),
        (
            "GEOLOCATION_IP2LOCATION_RATELIMIT_ENABLED".to_owned(),
            "false".to_owned(),
        ),
        (
            "GEOLOCATION_MAXMIND_WEB_RATELIMIT_ENABLED".to_owned(),
            "false".to_owned(),
        ),
        ("EVENTS_KEY_TYPE".to_owned(), key_type.to_owned()),
        ("EVENTS_PRIMARY_KEY_TYPE".to_owned(), primary_key_type.to_owned()),
        // The forwarded features: the dependencies store what events stores.
        (
            "LIFECYCLE_KEY_TYPE".to_owned(),
            lifecycle_for_rust_laravel::subject_key_type().to_owned(),
        ),
        (
            "LIFECYCLE_ACTOR_KEY_TYPE".to_owned(),
            lifecycle_for_rust_laravel::actor_key_type().to_owned(),
        ),
        (
            "TAGS_KEY_TYPE".to_owned(),
            tags_for_rust_laravel::host_key_type().to_owned(),
        ),
        (
            "SLUGGABLE_KEY_TYPE".to_owned(),
            sluggable_for_rust_laravel::history_key_type().to_owned(),
        ),
    ];
    envs.extend(
        extra
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    testing_for_rust_laravel::app::configure(
        env!("CARGO_MANIFEST_DIR"),
        EventsServiceProvider::new()
            .organizer::<Member>("member")
            .attendee::<Member>("member"),
    )
    .with_providers(|providers| {
        providers.add(TranslatableServiceProvider);
        providers.add(SluggableServiceProvider);
        providers.add(QueryBuilderServiceProvider);
        providers.add(MoneyServiceProvider);
        providers.add(GeolocationServiceProvider);
        providers.add(QrServiceProvider);
        providers.add(LifecycleServiceProvider::new().subject::<Event>());
        providers.add(TagsServiceProvider::new().taggable::<Event>("event"));
        providers.add(MediaLibraryServiceProvider::default().model::<Event>());
    })
    .with_envs(envs)
    .with_migrations(string_migrations())
    .refresh_database()
}

fn keyed() -> Application {
    configure(host_key_type(), primary_key_type(), &[]).create()
}

async fn member(name: &str) -> laravel::Result<Member> {
    create!(Member {
        name: name,
        email: Some(format!("{}@example.com", name.to_lowercase())),
    })
    .await
}

fn r(member: &Member) -> ModelRef {
    ModelRef::of(member)
}

/// `id` spelled the way this build stores events' keys.
fn assert_event_id(id: EventId) {
    let text = id.to_string();
    match primary_key_type() {
        "uuid" => assert_eq!((text.len(), text.to_lowercase()), (36, text.clone()), "{text}"),
        "ulid" => assert_eq!((text.len(), text.to_lowercase()), (26, text.clone()), "{text}"),
        _ => assert!(text.parse::<i64>().is_ok_and(|id| id > 0), "{text}"),
    }
}

async fn concert(organizer: &Member) -> Result<Event, EventsError> {
    let mut venue = VenueData::new("Blue Note");
    venue.timezone = Some("Europe/Bratislava".to_owned());
    venue.owner = Some(r(organizer));
    let venue = events().venues().by(Some(&r(organizer))).create(&venue).await?;
    let mut data = CreateEventData::new(
        "Concert",
        r(organizer),
        ScheduleInput::starting("2027-02-10 20:00").lasting("2 hours"),
    );
    data.venue = Some(venue.id);
    data.actor = Some(r(organizer));
    let event = Box::pin(events().create(&data)).await?;
    let mut handle = events().of(&event).by(Some(&r(organizer)));
    handle.publish().await?;
    Ok(handle.event().clone())
}

#[laravel::test(app = keyed)]
async fn the_api_runs_on_the_build_key_types(app: Application) -> laravel::Result<()> {
    app.travel_to("2027-01-01T12:00:00Z".parse::<Timestamp>()?);
    let (ada, bob, cid) = (member("Ada").await?, member("Bob").await?, member("Cid").await?);
    assert_eq!(matches!(r(&ada).id, RefKey::String(_)), host_key_type() != "bigint");

    // The organizer, the venue owner and the lifecycle actor are host keys; the event and the
    // lifecycle subject are event keys.
    let event = Box::pin(concert(&ada)).await?;
    assert_event_id(event.id);
    assert_eq!(event.organizer(), r(&ada));
    // ULID keys are stored lower case, as PHP's `HasUlids` writes them.
    let stored = |column: &'static str| async move {
        laravel::db::table("events")
            .select([column])
            .pluck::<String>(column)
            .await
    };
    for (column, ulid) in [
        ("id", primary_key_type() == "ulid"),
        ("organizer_id", host_key_type() == "ulid"),
    ] {
        if ulid {
            let keys = stored(column).await?;
            assert!(
                keys.iter().all(|key| key.len() == 26 && *key == key.to_lowercase()),
                "{column}: {keys:?}"
            );
        }
    }
    assert_eq!(events().of(&event).phase()?, EventPhase::Scheduled);
    assert_eq!(Event::find(event.id).await?.map(|row| row.uuid), Some(event.uuid));
    let owned = events().venues().owned_by(&r(&ada)).await?;
    assert_eq!(
        owned
            .iter()
            .map(events_for_rust_laravel::models::Venue::owner)
            .collect::<Vec<_>>(),
        vec![Some(r(&ada))]
    );

    // RSVPs, check-in and the counters point at the event by its key.
    let rsvp = events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    assert_eq!(
        (rsvp.event_id, rsvp.attendee(), rsvp.status),
        (event.id, r(&bob), RsvpStatus::Going)
    );
    assert_eq!(
        events().of(&event).attendees().find(&r(&bob)).await?.map(|row| row.id),
        Some(rsvp.id)
    );
    app.travel_to("2027-02-10T18:30:00Z".parse::<Timestamp>()?);
    let code = rsvp.check_in_code_text().unwrap_or_default();
    let checked = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&code, None, false)
        .await?;
    assert!(checked.first_check_in);
    let stored = Rsvp::find(rsvp.id).await?.and_then(|row| row.checked_in_by());
    assert_eq!(stored, Some(r(&ada)));

    // Co-hosts and invitations.
    let handle = events().of(&event).by(Some(&r(&ada)));
    assert!(handle.hosts().add(&r(&cid)).await?);
    assert!(handle.hosts().has(&r(&cid)).await?);
    let hosts: Vec<EventHost> = handle.hosts().all().await?;
    assert_eq!(hosts.iter().map(EventHost::host).collect::<Vec<_>>(), vec![r(&cid)]);
    let dee = member("Dee").await?;
    let sent = handle.invitations().send(&r(&dee), None).await?;
    assert_eq!(
        (sent.invitation.event_id, sent.invitation.invitee()),
        (event.id, r(&dee))
    );
    let answered = events()
        .invitations()
        .accept(sent.token.expose(), RsvpResponse::Interested, Some(&r(&dee)))
        .await?;
    assert_eq!(answered.attendee(), r(&dee));

    // Tags take the event as a taggable by its key.
    handle.labels().attach(&[TagInput::Name("Live".to_owned())]).await?;
    assert_eq!(handle.labels().all().await?.len(), 1);

    // The keyset walks (repair, sweep) page by the event key.
    let report = events()
        .repair(RepairOptions {
            counts: true,
            orphans: true,
            chunk: 1,
            ..RepairOptions::default()
        })
        .await?;
    assert_eq!((report.events_checked, report.orphans_released), (1, 0));
    app.command("events:sweep").await.assert_successful();

    // Deleting an attendee row releases its RSVP: the orphan check loads members by key.
    let erased = events().forget_attendee(&r(&bob)).await?;
    assert_eq!(erased, 1);
    Ok(())
}

#[laravel::test(app = keyed)]
async fn a_key_of_another_type_is_refused_with_the_package_error(app: Application) -> laravel::Result<()> {
    app.travel_to("2027-01-01T12:00:00Z".parse::<Timestamp>()?);
    let ada = member("Ada").await?;
    let event = Box::pin(concert(&ada)).await?;
    let stranger = if host_key_type() == "bigint" {
        ModelRef::new("member", "0193b6a2-6f1e-7c3a-9d2b-4c5e6f708192")
    } else {
        ModelRef::new("member", 5)
    };
    let refused = events()
        .of(&event)
        .rsvp(&stranger)
        .by(Some(&stranger))
        .going(None, 0, None)
        .await;
    let Err(error) = refused else {
        panic!("a {} key was accepted: {refused:?}", host_key_type());
    };
    assert_eq!(error.error_code(), "invalid_configuration", "{error}");
    assert!(error.to_string().contains("events.key_type"), "{error}");
    // A non-canonical spelling of a stored key is another key.
    if host_key_type() == "uuid" {
        let shouted = ModelRef::new("member", ada.id.to_string().to_uppercase());
        assert!(
            events()
                .of(&event)
                .by(Some(&r(&ada)))
                .hosts()
                .add(&shouted)
                .await
                .is_err()
        );
    }
    Ok(())
}

async fn boot_error(key_type: &str, primary_key_type: &str, extra: &[(&str, &str)]) -> String {
    configure(key_type, primary_key_type, extra)
        .create()
        .boot()
        .await
        .err()
        .map_or_default(|error| error.to_string())
}

#[laravel::test]
async fn the_boot_stops_on_a_key_type_this_build_does_not_store() {
    let error = boot_error(other(host_key_type()), primary_key_type(), &[]).await;
    assert!(error.contains("events.key_type"), "{error}");
    assert!(error.contains("uuid-keys"), "{error}");
    let error = boot_error(host_key_type(), other(primary_key_type()), &[]).await;
    assert!(error.contains("events.primary_key_type"), "{error}");
    assert!(error.contains("uuid-ids"), "{error}");
    let fine = boot_error(host_key_type(), primary_key_type(), &[]).await;
    assert!(fine.is_empty(), "{fine}");
}

#[laravel::test]
async fn an_organizer_tag_scope_needs_one_key_type() {
    let error = boot_error(
        host_key_type(),
        primary_key_type(),
        &[("EVENTS_TAGS_SCOPE", "organizer")],
    )
    .await;
    if host_key_type() == primary_key_type() {
        assert!(error.is_empty(), "{error}");
    } else {
        assert!(error.contains("events.tags.scope"), "{error}");
    }
}

#[cfg(feature = "ulid-ids")]
use events_for_rust_laravel::data::SweepOptions;

#[cfg(feature = "ulid-ids")]
fn keyed_with_reminders() -> Application {
    configure(
        host_key_type(),
        primary_key_type(),
        &[("EVENTS_REMINDERS_OFFSETS", "P1D")],
    )
    .create()
}

/// ULID keys are stored lower case, as PHP's `HasUlids` writes them, so a keyset walk's cursor
/// (bound lower case) moves past every page. The "did not move past" guard stays for a table an
/// older build filled with upper-case keys; `keys::advanced` pins it.
#[cfg(feature = "ulid-ids")]
#[laravel::test(app = keyed_with_reminders)]
async fn a_walk_over_lower_case_ulids_visits_every_event(app: Application) -> laravel::Result<()> {
    app.travel_to("2027-01-01T12:00:00Z".parse::<Timestamp>()?);
    let ada = member("Ada").await?;
    for _ in 0..3 {
        assert_event_id(Box::pin(concert(&ada)).await?.id);
    }
    // The reminder walk of a sweep pages every upcoming event by its key, one per page; each
    // event's day-before reminder is due.
    app.travel_to("2027-02-09T19:30:00Z".parse::<Timestamp>()?);
    let manager = events();
    let walk = manager.sweep(SweepOptions {
        chunk: 1,
        ..SweepOptions::default()
    });
    let walked = tokio::time::timeout(std::time::Duration::from_secs(30), walk).await;
    let Ok(Ok(swept)) = walked else {
        panic!("the walk must finish, got {walked:?}");
    };
    assert_eq!(swept.reminders, 3, "{swept:?}");
    Ok(())
}
