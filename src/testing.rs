//! Assertions for host tests, the PHP twin's `EventExpectations` (`toBeGoingTo`,
//! `toBeWaitlistedFor`, `toBeCheckedInTo`).
//!
//! Each reads the stored RSVP, so it works with or without [`EventsFake`](crate::EventsFake),
//! which runs every call for real.
//!
//! ```rust,ignore
//! use events_for_rust_laravel::testing::{assert_checked_in_to, assert_going_to};
//!
//! assert_going_to(&member, &event).await;
//! assert_checked_in_to(&member, &event).await;
//! ```

use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::RsvpStatus;
use crate::models::{Event, Rsvp};

/// Asserts that `attendee` is going to `event` (PHP `toBeGoingTo`).
///
/// # Panics
///
/// When their RSVP is missing or not `going`, or the query fails.
pub async fn assert_going_to(attendee: &ModelRef, event: &Event) {
    let rsvp = stored(attendee, event).await;
    assert!(
        rsvp.as_ref().is_some_and(|rsvp| rsvp.status == RsvpStatus::Going),
        "Expected the attendee to be going to the event, but they are {}.",
        status(rsvp.as_ref())
    );
}

/// Asserts that `attendee` is on `event`'s waitlist (PHP `toBeWaitlistedFor`).
///
/// # Panics
///
/// When their RSVP is missing or not `waitlisted`, or the query fails.
pub async fn assert_waitlisted_for(attendee: &ModelRef, event: &Event) {
    let rsvp = stored(attendee, event).await;
    assert!(
        rsvp.as_ref().is_some_and(|rsvp| rsvp.status == RsvpStatus::Waitlisted),
        "Expected the attendee to be on the waitlist, but they are {}.",
        status(rsvp.as_ref())
    );
}

/// Asserts that `attendee` is checked in to `event` (PHP `toBeCheckedInTo`).
///
/// # Panics
///
/// When their RSVP is missing or not checked in, or the query fails.
pub async fn assert_checked_in_to(attendee: &ModelRef, event: &Event) {
    let rsvp = stored(attendee, event).await;
    assert!(
        rsvp.as_ref().is_some_and(Rsvp::is_checked_in),
        "Expected the attendee to be checked in to the event, but they are not."
    );
}

/// The RSVP's state for a message, `not on its list` without one.
fn status(rsvp: Option<&Rsvp>) -> &'static str {
    rsvp.map_or("not on its list", |rsvp| rsvp.status.as_str())
}

/// The stored RSVP of `attendee` on `event`.
async fn stored(attendee: &ModelRef, event: &Event) -> Option<Rsvp> {
    let id = crate::keys::host(&attendee.id)?;
    Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::attendee_type.eq(attendee.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .first()
        .await
        .unwrap_or_else(|error| panic!("Could not read the attendee's RSVP: {error}"))
}
