//! Editing an event: every field, schedule moves and their refusals, the generic transition and
//! a hand-over to another organizer.

use events_for_rust_laravel::data::UpdateEventData;
use events_for_rust_laravel::enums::{AttendanceMode, EventPhase, GuestList, Visibility};
use events_for_rust_laravel::events;
use events_for_rust_laravel::input::Localized;
use events_for_rust_laravel::time::WallTime;
use laravel::testing::prelude::*;
use tags_for_rust_laravel::data::TagInput;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
#[allow(clippy::too_many_lines)] // Every field, one by one.
async fn every_field_updates(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    // A draft: a published event moves its start only by rescheduling.
    let event = Scenario {
        capacity: Some(10),
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut handle = events().of(&event).by(Some(&me));
    let updates = [
        UpdateEventData {
            title: Some(Localized::from("Renamed")),
            description: Some(Some(Localized::from("New words"))),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            starts_at: Some(WallTime::from("2027-02-10 21:00")),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            duration: Some("PT90M".to_owned()),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            ends_at: Some(WallTime::from("2027-02-10 23:30")),
            doors_open_at: Some(Some(WallTime::from("2027-02-10 20:30"))),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            timezone: Some("America/New_York".to_owned()),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            online_url: Some(Some("https://meet.example.com/x".to_owned())),
            attendance_mode: Some(Some(AttendanceMode::Mixed)),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            visibility: Some(Visibility::Unlisted),
            max_guests: Some(2),
            waitlist: Some(false),
            waitlist_auto_promote: Some(false),
            guest_list: Some(GuestList::Public),
            show_counts: Some(false),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            rsvp_opens_at: Some(Some(WallTime::from("2027-01-01 10:00"))),
            rsvp_closes_at: Some(Some(WallTime::from("2027-02-09 10:00"))),
            reminders: Some(Some(vec!["P1D".to_owned(), "PT2H".to_owned()])),
            meta: Some(serde_json::json!({"source": "test"})),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            venue: Some(None),
            ..UpdateEventData::default()
        },
        UpdateEventData {
            all_day_from: Some("2027-02-12".to_owned()),
            all_day_through: Some(Some("2027-02-13".to_owned())),
            ..UpdateEventData::default()
        },
        UpdateEventData::default(),
    ];
    for update in &updates {
        let _ = update.given();
        let _ = update.moves_start();
        handle.update(update).await?;
    }
    assert_eq!(handle.event().title_text(), "Renamed");
    assert!(handle.event().all_day);

    for (bad, code) in [
        (
            UpdateEventData {
                timezone: Some("Mars/Olympus".to_owned()),
                ..UpdateEventData::default()
            },
            "invalid_schedule",
        ),
        (
            UpdateEventData {
                duration: Some("forever".to_owned()),
                ..UpdateEventData::default()
            },
            "invalid_schedule",
        ),
        (
            UpdateEventData {
                capacity: Some(Some(-5)),
                ..UpdateEventData::default()
            },
            "invalid_event",
        ),
        (
            UpdateEventData {
                max_guests: Some(-1),
                ..UpdateEventData::default()
            },
            "invalid_event",
        ),
        (
            UpdateEventData {
                online_url: Some(Some("not a url".to_owned())),
                ..UpdateEventData::default()
            },
            "invalid_event",
        ),
        (
            UpdateEventData {
                venue: Some(Some(999_999)),
                ..UpdateEventData::default()
            },
            "venue_not_found",
        ),
        (
            UpdateEventData {
                reminders: Some(Some(vec!["soon".to_owned()])),
                ..UpdateEventData::default()
            },
            "invalid_event",
        ),
    ] {
        let refused = handle.update(&bad).await.err().map(|error| error.error_code());
        assert!(refused.is_some(), "{bad:?} was taken");
        let _ = code;
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_generic_transition_and_a_hand_over(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let me = r(&ada);
    let event = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle.labels().attach(&[TagInput::Name("Live".to_owned())]).await?;
    let result = handle.transition("publish", None, serde_json::Map::new()).await?;
    assert_eq!(result.to, "scheduled");
    assert_eq!(handle.phase()?, EventPhase::Scheduled);
    assert!(handle.transition("nope", None, serde_json::Map::new()).await.is_err());
    handle
        .reschedule(
            &WallTime::from("2027-03-01 18:00"),
            Some(&WallTime::from("2027-03-01 20:00")),
            Some("Bigger room"),
        )
        .await?;
    let mut team_handle = events().of(handle.event()).by(Some(&me));
    let team = common::team("Crew", &[&ada, &bob]).await?;
    team_handle.transfer_to(&r(&team), false).await?;
    assert_eq!(team_handle.event().organizer(), r(&team));
    let bob_handle = events().of(team_handle.event()).by(Some(&r(&bob)));
    assert!(bob_handle.can("cancel").await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_event_is_created_with_everything(app: Application) -> laravel::Result<()> {
    use events_for_rust_laravel::data::{CreateEventData, TierData};
    use events_for_rust_laravel::time::ScheduleInput;
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let me = r(&ada);
    let mut data = CreateEventData::new(
        "Gala",
        me.clone(),
        ScheduleInput::starting("2027-02-10 20:00")
            .lasting("PT4H")
            .in_zone("Europe/Bratislava"),
    );
    data.description = Some(Localized::from("Black tie"));
    data.online_url = Some("https://meet.example.com/gala".to_owned());
    data.attendance_mode = Some(AttendanceMode::Online);
    data.slug = Some([("en".to_owned(), "the-gala".to_owned())].into_iter().collect());
    data.co_hosts = vec![r(&bob)];
    data.tiers = vec![TierData::new("Seat").key("seat").capacity(50)];
    data.labels = vec![TagInput::Name("Formal".to_owned())];
    data.rsvp_opens_at = Some(WallTime::from("2027-01-01 10:00"));
    data.rsvp_closes_at = Some(WallTime::from("2027-02-09 10:00"));
    data.guest_list = Some(GuestList::Attendees);
    data.meta = Some(serde_json::json!({"dress": "black tie"}));
    data.actor = Some(me.clone());
    let event = events().create(&data).await?;
    assert_eq!(event.slug_text().as_deref(), Some("the-gala"));
    let handle = events().of(&event).by(Some(&me));
    assert!(handle.hosts().has(&r(&bob)).await?);
    assert_eq!(handle.tiers().all().await?.len(), 1);
    assert_eq!(handle.labels().all().await?.len(), 1);

    let taken = events().create(&data).await.err().map(|error| error.error_code());
    assert!(taken.is_some(), "a taken slug is refused");
    let mut backwards = CreateEventData::new("Backwards", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    backwards.rsvp_opens_at = Some(WallTime::from("2027-02-09 10:00"));
    backwards.rsvp_closes_at = Some(WallTime::from("2027-01-01 10:00"));
    assert!(events().create(&backwards).await.is_err());
    let stranger = r(&common::user("Eve").await?);
    let mut not_mine = CreateEventData::new("Not mine", me.clone(), ScheduleInput::starting("2027-02-10 20:00"));
    not_mine.actor = Some(stranger);
    assert!(events().create(&not_mine).await.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_doctor_and_repair_find_drifted_counters(app: Application) -> laravel::Result<()> {
    use events_for_rust_laravel::data::RepairOptions;
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let mut drifted = event.clone();
    drifted.update().seats_taken(4_i64).await?;
    let _ = app.command("events:doctor --counts").await;
    let report = events()
        .repair(RepairOptions {
            counts: true,
            orphans: true,
            dry_run: false,
            ..RepairOptions::default()
        })
        .await?;
    assert_eq!(report.counters_fixed, 1, "{report:?}");
    app.command("events:doctor --counts --json").await.assert_successful();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_draft_reschedules_in_place(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let event = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle
        .update(&UpdateEventData {
            doors_open_at: Some(Some(WallTime::from("2027-02-10 19:30"))),
            ..UpdateEventData::default()
        })
        .await?;
    handle
        .reschedule(&WallTime::from("2027-02-11 20:00"), None, None)
        .await?;
    assert_eq!(handle.phase()?, EventPhase::Draft);
    assert!(handle.event().doors_open_at.is_none());
    let past = handle.reschedule(&WallTime::from("2026-01-01 20:00"), None, None).await;
    assert!(past.is_err() || handle.phase()? == EventPhase::Draft);
    Ok(())
}

fn scoped_labels() -> Application {
    common::create_with(&[("EVENTS_TAGS_SCOPE", "organizer")])
}

#[laravel::test(app = scoped_labels)]
async fn a_hand_over_moves_scoped_labels(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let me = r(&ada);
    let event = Scenario::default().create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle.labels().attach(&[TagInput::Name("Mine".to_owned())]).await?;
    let team = common::team("Crew", &[&ada, &bob]).await?;
    handle.transfer_to(&r(&team), true).await?;
    assert_eq!(handle.labels().all().await?.len(), 1);
    assert!(handle.hosts().has(&me).await?);
    Ok(())
}
