//! Every operation the fake records, end to end (the PHP `FakeCatalogTest`): each one runs, the
//! fake sees it, and a fresh fake reports none of them.

use std::sync::Arc;

use events_for_rust_laravel::data::{
    RepairOptions, SweepOptions, TierData, TierRef, UpdateEventData, UpdateTierData, UpdateVenueData, VenueData, Who,
};
use events_for_rust_laravel::enums::{EventOperation, RsvpResponse};
use events_for_rust_laravel::time::WallTime;
use events_for_rust_laravel::{EventsFake, events};
use laravel::testing::prelude::*;
use tags_for_rust_laravel::data::TagInput;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
#[allow(clippy::too_many_lines)] // One scenario, every operation in order.
async fn every_operation_is_recorded(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let fake: Arc<EventsFake> = app.swap(EventsFake::default());
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let event = Scenario {
        capacity: Some(10),
        max_guests: 1,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let id = Some(event.id);
    let mut handle = events().of(&event).by(Some(&me));

    handle
        .update(&UpdateEventData {
            capacity: Some(Some(20)),
            ..UpdateEventData::default()
        })
        .await?;
    handle.categorize(Some(TagInput::Name("Music".to_owned()))).await.ok();
    handle
        .labels()
        .attach(&[TagInput::Name("Live".to_owned()), TagInput::Name("Jazz".to_owned())])
        .await?;
    handle.labels().detach(&[TagInput::Name("Jazz".to_owned())]).await?;
    handle.labels().sync(&[TagInput::Name("Live".to_owned())]).await?;
    assert_eq!(handle.labels().all().await?.len(), 1);

    let front = handle.tiers().create(&TierData::new("Front").key("front")).await?;
    handle.tiers().create(&TierData::new("Back").key("back")).await?;
    handle
        .tiers()
        .update(
            "front",
            &UpdateTierData {
                capacity: Some(Some(5)),
                ..UpdateTierData::default()
            },
        )
        .await?;
    handle
        .tiers()
        .reorder(&[TierRef::Key("back".into()), TierRef::Id(front.id)])
        .await?;
    handle.tiers().create(&TierData::new("Spare").key("spare")).await?;
    handle.tiers().remove("spare").await?;
    handle.tiers().restore("spare").await?;

    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(Some("front".into()), 0, None)
        .await?;
    handle.attendees().add(&cid, Some("back".into()), 0, false).await?;
    handle.attendees().change_tier(&Who::from(cid.clone()), "front").await?;
    handle.attendees().change_guests(&Who::from(cid.clone()), 1).await?;
    let rsvp = handle
        .attendees()
        .find(&bob)
        .await?
        .unwrap_or_else(|| panic!("bob's RSVP"));
    events().rsvps().by(Some(&me)).rotate_code(&rsvp).await?;
    handle.attendees().remove(&Who::from(cid.clone())).await?;
    handle.waitlist().promote(None).await?;
    assert_eq!(handle.waitlist().position(&bob).await?, None);

    assert!(handle.hosts().add(&cid).await?);
    assert_eq!(handle.hosts().all().await?.len(), 1);
    assert!(handle.hosts().remove(&cid).await?);
    let dee = r(&common::user("Dee").await?);
    let sent = handle.invitations().send(&dee, None).await?;
    events()
        .invitations()
        .accept(sent.token.expose(), RsvpResponse::Interested, Some(&dee))
        .await?;
    let eve = r(&common::user("Eve").await?);
    handle.invitations().send(&eve, None).await?;
    handle.invitations().revoke(&eve).await?;
    assert_eq!(handle.invitations().all().await?.len(), 2);

    handle.postpone(None).await?;
    handle
        .reschedule(&WallTime::from("2027-02-20 20:00"), None, Some("Rain"))
        .await?;
    handle.move_online("https://meet.example.com/a", true).await?;
    handle.unpublish().await.ok();
    handle.publish().await.ok();
    common::freeze(&app, Some("2027-02-14T12:00:00Z"));
    common::freeze(&app, None);
    let venues = events().venues().by(Some(&me));
    let venue = venues
        .create(&VenueData {
            owner: Some(me.clone()),
            ..VenueData::new("Annex")
        })
        .await?;
    let venue = venues
        .update(
            &venue,
            &UpdateVenueData {
                capacity: Some(Some(5)),
                ..UpdateVenueData::default()
            },
        )
        .await?;
    venues.delete(&venue).await?;
    venues.restore(&venue).await?;

    events().sweep(SweepOptions::default()).await?;
    events()
        .repair(RepairOptions {
            counts: true,
            ..RepairOptions::default()
        })
        .await?;
    let other = Scenario::default().create(&ada).await?;
    let mut doomed = events().of(&other).by(Some(&me));
    doomed.cancel(Some("Gone")).await?;
    doomed.delete(false).await?;
    doomed.restore().await?;
    events().forget_attendee(&dee).await?;

    fake.assert_created(id);
    fake.assert_published(id);
    fake.assert_updated(id, None);
    fake.assert_labelled(id, None);
    fake.assert_unlabelled(id, None);
    fake.assert_tier_created(id);
    fake.assert_tier_updated(id);
    fake.assert_tiers_reordered(id);
    fake.assert_tier_deleted(id);
    fake.assert_tier_restored(id);
    fake.assert_rsvped(id, Some(&bob), None);
    fake.assert_attendee_added(id);
    fake.assert_tier_changed(id);
    fake.assert_guests_changed(id);
    fake.assert_code_rotated(id);
    fake.assert_attendee_removed(id);
    fake.assert_co_host_added(id, Some(&cid));
    fake.assert_co_host_removed(id, Some(&cid));
    fake.assert_invited(id);
    fake.assert_invitation_answered(id, Some(RsvpResponse::Interested));
    fake.assert_invitation_revoked(id);
    fake.assert_postponed(id);
    fake.assert_rescheduled(id);
    fake.assert_moved_online(id);
    fake.assert_venue_created();
    fake.assert_venue_updated();
    fake.assert_venue_deleted();
    fake.assert_venue_restored();
    fake.assert_swept();
    fake.assert_repaired();
    fake.assert_cancelled(Some(other.id));
    fake.assert_deleted(Some(other.id));
    fake.assert_restored(Some(other.id));
    fake.assert_attendee_forgotten(Some(&dee));
    assert_ne!(fake.recorded(Some(EventOperation::Rsvp)).len(), 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_fresh_fake_reports_nothing(app: Application) -> laravel::Result<()> {
    let fake: Arc<EventsFake> = app.swap(EventsFake::default());
    fake.assert_nothing_happened();
    fake.assert_nothing_created();
    fake.assert_nothing_published();
    fake.assert_nothing_unpublished();
    fake.assert_nothing_postponed();
    fake.assert_nothing_rescheduled();
    fake.assert_nothing_cancelled();
    fake.assert_nothing_completed();
    fake.assert_nothing_deleted();
    fake.assert_nothing_restored();
    fake.assert_nothing_moved_online();
    fake.assert_nothing_transferred();
    fake.assert_no_tier_created();
    fake.assert_no_tier_updated();
    fake.assert_no_tier_deleted();
    fake.assert_no_tier_restored();
    fake.assert_no_tiers_reordered();
    fake.assert_no_attendee_added();
    fake.assert_no_attendee_removed();
    fake.assert_no_tier_changed();
    fake.assert_no_guests_changed();
    fake.assert_no_rsvp_confirmed();
    fake.assert_no_hold_released();
    fake.assert_no_payment_requested();
    fake.assert_no_code_rotated();
    fake.assert_nothing_invited();
    fake.assert_no_invitation_revoked();
    fake.assert_nothing_swept();
    fake.assert_nothing_repaired();
    fake.assert_no_venue_created();
    fake.assert_no_venue_updated();
    fake.assert_no_venue_deleted();
    fake.assert_no_venue_restored();
    fake.assert_no_venue_geocoded();
    fake.assert_no_co_host_added();
    fake.assert_no_co_host_removed();
    fake.assert_nothing_updated();
    fake.assert_nothing_transitioned();
    fake.assert_no_poster_changed();
    fake.assert_nothing_categorized();
    fake.assert_nothing_labelled();
    fake.assert_nothing_unlabelled();
    fake.assert_nothing_rsvped();
    fake.assert_no_payment_confirmed();
    fake.assert_nothing_checked_in();
    fake.assert_no_check_in_undone();
    fake.assert_no_invitation_answered();
    fake.assert_no_attendee_forgotten();
    fake.assert_nothing_promoted();
    let failed = std::panic::catch_unwind(|| fake.assert_created(None));
    assert!(failed.is_err(), "an assertion on nothing fails");
    Ok(())
}
