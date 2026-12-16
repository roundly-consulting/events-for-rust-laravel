//! Soft-deleted hosts (the PHP fixture's `User` uses `SoftDeletes`): hidden where PHP's `morphTo`
//! hides them (calendars, structured data, management, notices, invitations), kept where PHP reads
//! past the scope (check-in, the orphan repair).

use events_for_rust_laravel::data::{CreateEventData, RepairOptions, SweepOptions};
use events_for_rust_laravel::enums::RsvpResponse;
use events_for_rust_laravel::models::Venue;
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{events, policy};
use laravel::db::{col, values};
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, User, r};

/// Soft-deletes `user`, as `$user->delete()` does in PHP.
async fn trash(user: &User) -> laravel::Result<()> {
    laravel::db::table("users")
        .filter(col("id").eq(user.id))
        .update(values! { deleted_at: events_for_rust_laravel::time::now() })
        .await?;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trashed_organizer_is_gone_from_calendars_and_management(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let venue = Venue::find(event.venue_id.unwrap_or_default()).await?;
    assert!(events().of(&event).ics(None).await?.content.contains("ORGANIZER"));
    assert!(policy::manages(&event, Some(&r(&ada))).await?);
    assert!(policy::venue_policy("update", Some(&r(&ada)), venue.as_ref()).await?);

    // PHP's `$event->organizer` is `null` once the account is trashed.
    trash(&ada).await?;
    assert!(!events().of(&event).ics(None).await?.content.contains("ORGANIZER"));
    let json_ld = events().json_ld(&event).await?.unwrap_or_default();
    assert!(
        json_ld.get("organizer").is_none_or(serde_json::Value::is_null),
        "{json_ld}"
    );
    assert!(!policy::manages(&event, Some(&r(&ada))).await?);
    // A venue whose owner is trashed is a shared one (PHP's `$venue->owner` is `null`).
    assert!(!policy::venue_policy("update", Some(&r(&ada)), venue.as_ref()).await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trashed_attendee_gets_no_reminder(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let mut data = CreateEventData::new(
        "Reminded",
        me.clone(),
        ScheduleInput::starting("2027-01-02 20:00").lasting("PT2H"),
    );
    data.reminders = Some(vec!["P1D".to_owned()]);
    data.actor = Some(me.clone());
    let event = events().create(&data).await?;
    events().of(&event).by(Some(&me)).publish().await?;
    let (bob, cid) = (common::user("Bob").await?, common::user("Cid").await?);
    for attendee in [r(&bob), r(&cid)] {
        events()
            .of(&event)
            .rsvp(&attendee)
            .by(Some(&attendee))
            .going(None, 0, None)
            .await?;
    }
    trash(&cid).await?;

    common::freeze(&app, Some("2027-01-01T21:00:00Z"));
    let swept = events().sweep(SweepOptions::default()).await?;
    assert_eq!((swept.reminders, swept.notified), (1, 1), "{swept:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_trashed_invitee_cannot_answer(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let event = Scenario::default().create(&ada).await?;
    let sent = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .invitations()
        .send(&r(&bob), None)
        .await?;
    trash(&bob).await?;
    let answered = events()
        .invitations()
        .accept(sent.token.expose(), RsvpResponse::Going, Some(&r(&bob)))
        .await;
    assert_eq!(
        answered.err().map(|error| error.error_code()),
        Some("invalid_invitation")
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_soft_deleted_attendee_scan_is_all_or_nothing(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let (user, gone) = (common::user("Bob").await?, common::user("Gone").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&r(&user))
        .by(Some(&r(&user)))
        .going(None, 0, None)
        .await?;
    let orphan = events()
        .of(&event)
        .rsvp(&r(&gone))
        .by(Some(&r(&gone)))
        .going(None, 0, None)
        .await?;

    // The account is soft-deleted: its RSVP keeps its seat, so its ticket still checks in.
    trash(&user).await?;
    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let code = rsvp.check_in_code_text().unwrap_or_default();
    let result = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&code, None, false)
        .await?;
    assert!(result.first_check_in);

    // A row that is gone altogether: refused.
    laravel::db::table("users")
        .filter(col("id").eq(gone.id))
        .delete()
        .await?;
    let orphan_code = orphan.check_in_code_text().unwrap_or_default();
    let refused = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&orphan_code, None, false)
        .await;
    assert_eq!(refused.err().map(|error| error.error_code()), Some("rsvp_not_found"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_orphan_repair_keeps_a_soft_deleted_attendee(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let (bob, gone) = (common::user("Bob").await?, common::user("Gone").await?);
    for attendee in [r(&bob), r(&gone)] {
        events()
            .of(&event)
            .rsvp(&attendee)
            .by(Some(&attendee))
            .going(None, 0, None)
            .await?;
    }
    trash(&bob).await?;
    laravel::db::table("users")
        .filter(col("id").eq(gone.id))
        .delete()
        .await?;

    let report = events()
        .repair(RepairOptions {
            orphans: true,
            ..RepairOptions::default()
        })
        .await?;
    assert_eq!(report.orphans_released, 1);
    assert!(events().of(&event).attendees().find(&r(&bob)).await?.is_some());
    Ok(())
}
