//! Paid ticket types: a held seat, its payment, confirmation, release and expiry by the sweep;
//! the sweep's reminders.

use events_for_rust_laravel::data::{CreateEventData, SweepOptions, TierData, Who};
use events_for_rust_laravel::enums::RsvpStatus;
use events_for_rust_laravel::events;
use events_for_rust_laravel::time::ScheduleInput;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn a_paid_seat_is_held_until_confirmed(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let event = Scenario::capacity(5).create(&ada).await?;
    let handle = events().of(&event).by(Some(&me));
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("20").capacity(2))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);

    let held = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    assert_eq!(held.status, RsvpStatus::Held);
    assert!(
        events().rsvps().request_payment(&held).await?.is_none(),
        "no collector bound"
    );
    let confirmed = events().rsvps().by(Some(&me)).confirm(&held, Some("pay_1")).await?;
    assert_eq!(confirmed.status, RsvpStatus::Going);
    assert!(events().rsvps().confirm_payment("pay_unknown").await.is_err());

    let other = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    assert_eq!(other.status, RsvpStatus::Held);
    let released = handle.attendees().release(&Who::from(cid.clone())).await?;
    assert_ne!(released.status, RsvpStatus::Held);

    let dee = r(&common::user("Dee").await?);
    events()
        .of(&event)
        .rsvp(&dee)
        .by(Some(&dee))
        .going(None, 0, None)
        .await?;
    common::freeze(&app, Some("2027-01-02T12:00:00Z"));
    let swept = events().sweep(SweepOptions::default()).await?;
    assert_eq!(swept.expired_holds, 1, "{swept:?}");
    let expired = handle.attendees().find(&dee).await?.map(|rsvp| rsvp.status);
    assert_eq!(expired, Some(RsvpStatus::Expired));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_sweep_sends_due_reminders_once(app: Application) -> laravel::Result<()> {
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
    let mut handle = events().of(&event).by(Some(&me));
    handle.publish().await?;
    let bob = r(&common::user("Bob").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;

    common::freeze(&app, Some("2027-01-01T21:00:00Z"));
    let first = events().sweep(SweepOptions::default()).await?;
    assert!(first.reminders >= 1, "{first:?}");
    let again = events().sweep(SweepOptions::default()).await?;
    assert_eq!(again.reminders, 0, "{again:?}");

    common::freeze(&app, Some("2027-01-03T12:00:00Z"));
    events().sweep(SweepOptions::default()).await?;
    Ok(())
}

/// A collector that starts a checkout for every held seat (`pay_<rsvp>`), or fails.
struct Checkout {
    fail: bool,
}

#[package_toolkit_for_rust_laravel::async_trait]
impl events_for_rust_laravel::CollectsAdmissionPayment for Checkout {
    async fn request(
        &self,
        rsvp: &events_for_rust_laravel::models::Rsvp,
        _amount: &money_for_rust_laravel::Money,
    ) -> Result<Option<events_for_rust_laravel::data::PaymentRequest>, events_for_rust_laravel::EventsError> {
        if self.fail {
            return Err(events_for_rust_laravel::EventsError::Framework(laravel::Error::msg(
                "the payment provider is down",
            )));
        }
        Ok(Some(events_for_rust_laravel::data::PaymentRequest {
            reference: format!("pay_{}", rsvp.id),
            url: Some("https://pay.example.com/checkout".to_owned()),
            expires_at: None,
        }))
    }
}

#[laravel::test(app = common::create)]
async fn a_collector_starts_the_payment_and_its_reference_confirms(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    app.swap_as::<dyn events_for_rust_laravel::CollectsAdmissionPayment>(std::sync::Arc::new(Checkout { fail: false }));
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("20"))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let held = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    assert_eq!(held.status, RsvpStatus::Held);
    let reference = format!("pay_{}", held.id);
    let again = events().rsvps().request_payment(&held).await?;
    assert_eq!(again.map(|request| request.reference), Some(reference.clone()));
    let going = events().rsvps().confirm_payment(&reference).await?;
    assert_eq!(going.status, RsvpStatus::Going);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_failing_collector_leaves_the_hold(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    app.swap_as::<dyn events_for_rust_laravel::CollectsAdmissionPayment>(std::sync::Arc::new(Checkout { fail: true }));
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(5).create(&ada).await?;
    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("20"))
        .await?;
    let bob = r(&common::user("Bob").await?);
    // As PHP's `afterCommit` request: the seat is held (committed), the collector's failure
    // reaches the caller.
    let failed = events().of(&event).rsvp(&bob).by(Some(&bob)).going(None, 0, None).await;
    assert!(failed.is_err());
    let held = events()
        .of(&event)
        .attendees()
        .find(&bob)
        .await?
        .unwrap_or_else(|| panic!("the held RSVP"));
    assert_eq!(held.status, RsvpStatus::Held);
    assert!(events().rsvps().request_payment(&held).await.is_err());
    Ok(())
}

#[laravel::test(app = common::create)]
#[allow(clippy::too_many_lines)] // One promotion story, with the fake watching.
async fn a_promotion_into_a_paid_ticket_holds_and_asks_for_payment(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    app.swap_as::<dyn events_for_rust_laravel::CollectsAdmissionPayment>(std::sync::Arc::new(Checkout { fail: false }));
    let fake: std::sync::Arc<events_for_rust_laravel::EventsFake> =
        app.swap(events_for_rust_laravel::EventsFake::default());
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let event = Scenario::capacity(5).create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&me));
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("20").capacity(1))
        .await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let held = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    events().rsvps().confirm_payment(&format!("pay_{}", held.id)).await?;
    let waiting = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(None, 0, None)
        .await?;
    assert_eq!(waiting.status, RsvpStatus::Waitlisted);
    events().of(&event).rsvp(&bob).by(Some(&bob)).not_going().await?;
    let promoted = handle
        .attendees()
        .find(&cid)
        .await?
        .unwrap_or_else(|| panic!("Cid's RSVP"));
    assert_eq!(promoted.status, RsvpStatus::Held);
    assert!(promoted.payment_reference.is_some());
    fake.assert_payment_confirmed(None);

    handle.transition("postpone", None, serde_json::Map::new()).await?;
    fake.assert_transitioned(Some(event.id), Some("postpone"));
    handle.poster(None, None).await.ok();
    Ok(())
}
