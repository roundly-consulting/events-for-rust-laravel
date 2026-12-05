//! The models' factories (every state) and their reads.

use events_for_rust_laravel::enums::{InvitationStatus, RsvpStatus};
use events_for_rust_laravel::models::{
    AdmissionTier, Event, EventHost, EventInvitation, ReminderDelivery, Rsvp, Venue,
};
use laravel::testing::prelude::*;
use money_for_rust_laravel::Money;

use crate::common::{self, r};

#[laravel::test(app = common::create)]
async fn the_factories_build_every_state(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = r(&common::user("Ada").await?);
    let venue = Venue::factory()
        .owned_by(&ada)
        .at(48.14, 17.11)
        .in_zone("Europe/Bratislava")
        .create()
        .await?;
    assert_eq!(venue.coordinates(), Some((48.14, 17.11)));
    assert_eq!(venue.owner(), Some(ada.clone()));
    assert!(!venue.trashed() && !venue.name_text().is_empty());
    let _ = venue.address_line();
    let bare = Venue::factory().without_coordinates().create().await?;
    assert!(bare.coordinates().is_none());
    assert_eq!(Venue::query().filter(Venue::owned_by(&ada)).count().await?, 1);
    assert_eq!(Venue::query().filter(Venue::only_trashed()).count().await?, 0);

    let start = laravel::time::Timestamp::now();
    for event in [
        Event::factory().organized_by(&ada).at(&venue).create().await?,
        Event::factory().online("https://meet.example.com/x").create().await?,
        Event::factory()
            .starting_at(start, 3)
            .capacity(Some(10))
            .max_guests(2)
            .create()
            .await?,
        Event::factory().unlisted().create().await?,
        Event::factory().private().without_waitlist().create().await?,
        Event::factory().published().create().await?,
        Event::factory().postponed().create().await?,
        Event::factory().rescheduled().create().await?,
        Event::factory().cancelled().create().await?,
        Event::factory().completed().create().await?,
        Event::factory().all_day("2027-03-01").create().await?,
    ] {
        assert_ne!(event.title_text(), "");
        let _ = (
            event.description_text(),
            event.slug_text(),
            event.online_url_text(),
            event.own_reminders(),
        );
        let _ = (event.starts_at_local(), event.ends_at_local());
        let _ = (
            event.is_upcoming(),
            event.is_ongoing(),
            event.is_past(),
            event.seats_left(),
            event.is_full(),
        );
        assert!(!event.trashed());
        assert_eq!(event.reference().kind, "event");
        let found = Event::find_by_uuid(&event.uuid.to_string()).await?;
        assert_eq!(found.map(|found| found.id), Some(event.id));
    }
    assert!(Event::find_by_uuid("not-a-uuid").await?.is_none());
    assert_eq!(Event::query().filter(Event::only_trashed()).count().await?, 0);

    let event = Event::factory().organized_by(&ada).published().create().await?;
    let price = Money::of_major("12.50", "EUR")?;
    let tier = AdmissionTier::factory()
        .key("vip")
        .price(&price)
        .capacity(Some(3))
        .hidden()
        .state(move |tier, _| tier.event_id(event.id))
        .create()
        .await?;
    assert_eq!(tier.key, "vip");
    assert!(!tier.is_free() && tier.hidden && !tier.trashed());
    let _ = (
        tier.is_on_sale(),
        tier.seats_left(),
        tier.name_text(),
        tier.description_text(),
    );
    assert_eq!(AdmissionTier::query().filter(AdmissionTier::live()).count().await?, 1);

    let bob = r(&common::user("Bob").await?);
    let rsvp = Rsvp::factory().by(&bob).status(RsvpStatus::Going).create().await?;
    assert_eq!(rsvp.attendee(), bob);
    assert!(rsvp.is_going() && !rsvp.is_held() && !rsvp.is_waitlisted() && !rsvp.is_interested());
    assert!(!rsvp.is_checked_in());
    assert_eq!(rsvp.party_size(), 1);
    let _ = (
        rsvp.checked_in_by(),
        rsvp.added_by(),
        rsvp.removed_by(),
        rsvp.amount_money(),
    );
    let _ = rsvp.payment_idempotency_key();
    assert!(rsvp.waitlist_position().await?.is_none());

    let invitation = EventInvitation::factory()
        .invitee(&bob)
        .status(InvitationStatus::Accepted)
        .create()
        .await?;
    assert_eq!(invitation.invitee(), bob);
    assert!(!invitation.is_pending());
    let _ = (invitation.is_live(), invitation.invited_by());

    let host = EventHost::factory().host(&bob).create().await?;
    assert_eq!(host.host(), bob);
    assert!(host.added_by().is_none());

    let delivery = ReminderDelivery::factory().create().await?;
    assert_eq!(delivery.offset, "P1D");
    Ok(())
}
