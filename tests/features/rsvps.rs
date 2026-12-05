//! RSVPs: capacity, the waitlist and its promotion, parties, interest and leaving.

use events_for_rust_laravel::data::{CreateEventData, UpdateEventData};
use events_for_rust_laravel::enums::RsvpStatus;
use events_for_rust_laravel::models::Event;
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{EventsError, events};
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn capacity_fills_then_waitlists(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(2).create(&ada).await?;
    let mut statuses = Vec::new();
    for name in ["Bob", "Cid", "Dee"] {
        let user = r(&common::user(name).await?);
        let rsvp = events()
            .of(&event)
            .rsvp(&user)
            .by(Some(&user))
            .going(None, 0, None)
            .await?;
        statuses.push(rsvp.status);
    }
    assert_eq!(statuses, [RsvpStatus::Going, RsvpStatus::Going, RsvpStatus::Waitlisted]);
    let counts = events().of(&event).counts().await?;
    assert_eq!((counts.going, counts.waitlisted, counts.seats_left), (2, 1, Some(0)));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_leaving_attendee_promotes_the_waitlist(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let waiting = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    assert_eq!(waiting.status, RsvpStatus::Waitlisted);
    assert_eq!(events().of(&event).waitlist().position(&cid).await?, Some(1));

    let left = events().of(&event).rsvp(&bob).by(Some(&bob)).not_going().await?;
    assert_eq!(left.status, RsvpStatus::NotGoing);
    let promoted = events()
        .of(&event)
        .attendees()
        .find(&cid)
        .await?
        .map(|rsvp| rsvp.status);
    assert_eq!(promoted, Some(RsvpStatus::Going));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn without_a_waitlist_a_full_event_refuses(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        capacity: Some(1),
        waitlist: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let refused = events().of(&event).rsvp(&cid).by(Some(&cid)).going(None, 0, None).await;
    let error = refused
        .err()
        .unwrap_or_else(|| panic!("a full event without a waitlist refuses"));
    assert_eq!(error.error_code(), "event_full");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn guests_count_against_capacity_within_the_limit(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        capacity: Some(10),
        max_guests: 2,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let bob = r(&common::user("Bob").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 2, Some("  Two friends "))
        .await?;
    // Kept as given: only the HTTP layer trims input (Laravel's TrimStrings).
    assert_eq!((rsvp.guests, rsvp.note.as_deref()), (2, Some("  Two friends ")));
    let fresh = Event::query().find(event.id).await?.unwrap_or(event.clone());
    assert_eq!(fresh.seats_taken, 3);

    let too_many = events().of(&event).rsvp(&bob).by(Some(&bob)).going(None, 3, None).await;
    assert_eq!(
        too_many.err().map(|error| error.error_code()),
        Some("invalid_guest_count")
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn interest_takes_no_seat(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let rsvp = events().of(&event).rsvp(&bob).by(Some(&bob)).interested().await?;
    assert_eq!(rsvp.status, RsvpStatus::Interested);
    let counts = events().of(&event).counts().await?;
    assert_eq!((counts.going, counts.interested, counts.seats_left), (0, 1, Some(1)));
    assert_eq!(events().of(&event).attendees().interested().await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_draft_takes_no_rsvp(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let bob = r(&common::user("Bob").await?);
    let refused = events().of(&event).rsvp(&bob).by(Some(&bob)).going(None, 0, None).await;
    assert!(refused.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_closed_rsvp_window_refuses(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let organizer = r(&ada);
    let mut data = CreateEventData::new(
        "Closed",
        organizer.clone(),
        ScheduleInput::starting("2027-02-10 20:00")
            .lasting("PT2H")
            .in_zone("Europe/Bratislava"),
    );
    data.rsvp_closes_at = Some("2026-12-31 12:00".into());
    data.actor = Some(organizer.clone());
    let event = events().create(&data).await?;
    let mut handle = events().of(&event).by(Some(&organizer));
    handle.publish().await?;
    let event = handle.event().clone();
    let bob = r(&common::user("Bob").await?);
    let refused = events().of(&event).rsvp(&bob).by(Some(&bob)).going(None, 0, None).await;
    assert_eq!(refused.err().map(|error| error.error_code()), Some("rsvp_closed"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn raising_capacity_promotes(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    handle
        .update(&UpdateEventData {
            capacity: Some(Some(5)),
            ..UpdateEventData::default()
        })
        .await?;
    let status = events()
        .of(&event)
        .attendees()
        .find(&cid)
        .await?
        .map(|rsvp| rsvp.status);
    assert_eq!(status, Some(RsvpStatus::Going));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn organizers_add_and_remove_attendees(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let guest = common::guest("Gil").await?;
    let bob = r(&common::user("Bob").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    let added = handle.attendees().add(&r(&guest), None, 0, true).await?;
    assert_eq!(added.status, RsvpStatus::Going);
    let removed = handle.attendees().remove(&r(&guest).into()).await?;
    assert_eq!(removed.status, RsvpStatus::NotGoing);

    let stranger = r(&common::user("Eve").await?);
    let refused = events()
        .of(&event)
        .by(Some(&stranger))
        .attendees()
        .add(&bob, None, 0, false)
        .await;
    assert!(matches!(refused, Err(EventsError::Forbidden(_))));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn deleting_an_attendee_releases_their_rsvps(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    let bob = common::user("Bob").await?;
    events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    let released = events().forget_attendee(&r(&bob)).await?;
    assert_eq!(released, 1);
    let fresh = Event::query().find(event.id).await?.unwrap_or(event);
    assert_eq!(fresh.seats_taken, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn answering_again_changes_the_party_and_ticket(app: Application) -> laravel::Result<()> {
    use events_for_rust_laravel::data::TierData;
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        capacity: Some(3),
        max_guests: 3,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    handle.tiers().create(&TierData::new("Free").key("free")).await?;
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("10"))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let handle_bob = events().of(&event);
    let me = handle_bob.rsvp(&bob).by(Some(&bob));
    me.going(Some("free".into()), 1, Some("a")).await?;
    let same = me.going(Some("free".into()), 1, Some("b")).await?;
    assert_eq!(same.note.as_deref(), Some("b"));
    let more = me.going(Some("free".into()), 2, None).await?;
    assert_eq!(more.guests, 2);
    let paid = me.going(Some("paid".into()), 2, None).await;
    assert!(paid.is_err(), "a going seat doesn't move onto a paid ticket");
    let waiting = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(Some("free".into()), 1, None)
        .await?;
    assert_eq!(waiting.status, RsvpStatus::Waitlisted);
    let still = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(Some("free".into()), 0, None)
        .await?;
    assert_eq!(still.status, RsvpStatus::Waitlisted, "Bob still holds every seat");
    let fewer = me.going(Some("free".into()), 0, None).await?;
    assert_eq!(fewer.guests, 0);
    let promoted = handle_bob.attendees().find(&cid).await?.map(|rsvp| rsvp.status);
    assert_eq!(promoted, Some(RsvpStatus::Going), "the freed seats promote Cid");
    Ok(())
}
