//! RSVPs, seats and payments (the PHP `Actions/Rsvps` and `ReleaseAttendeeRsvpsAction`).

use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::split;
use crate::data::{PaymentRequest, RsvpRequest, TierRef, Who};
use crate::enums::{EventPhase, RsvpStatus};
use crate::error::EventsError;
use crate::events::{RsvpCancelled, RsvpChanged};
use crate::hosts::host_key;
use crate::models::{Event, Rsvp};
use crate::seats::{self, RsvpDraft, SeatBook, SeatChange};
use crate::{lifecycle, payments, time};

fn rsvp_missing() -> EventsError {
    EventsError::not_found_rsvp()
}

fn hold_expired() -> EventsError {
    EventsError::HoldExpired(crate::error::Message::new("hold_expired"))
}

/// Whether a lapsed hold's ticket type was deleted since: its seat can't come back (the book
/// has no such ticket type, so its capacity couldn't be checked either); the host refunds.
fn lapsed_on_deleted_tier(book: &SeatBook, tier: Option<i64>) -> bool {
    tier.is_some() && book.tier(tier).is_none()
}

/// Asks for a new hold's payment once the transaction commits (the PHP `afterCommit` request),
/// through the manager with no actor, so the fake records it; returns the RSVP as it is then, so
/// the caller gets the checkout (`payment_reference`, `payment_url`). Inside a caller's own
/// transaction the request waits for its commit, and the RSVP comes back without it.
pub(crate) async fn request_payment_after_commit(rsvp: Rsvp, before_key: Option<&str>) -> Result<Rsvp, EventsError> {
    if rsvp.status != RsvpStatus::Held || rsvp.payment_reference.is_some() || rsvp.hold_key.as_deref() == before_key {
        return Ok(rsvp);
    }
    let held = rsvp.clone();
    laravel::db::after_commit(move || async move {
        crate::events()
            .rsvps()
            .request_payment(&held)
            .await
            .map(|_| ())
            .map_err(crate::error::framework)
    })
    .await?;
    Ok(Rsvp::query().find(rsvp.id).await?.unwrap_or(rsvp))
}

/// Answers for an attendee: going, interested or not going (the PHP `RespondToEventAction`). A
/// paid ticket type holds the seat until it is paid; a full event waitlists them.
#[derive(Debug, Clone, Copy, Default)]
pub struct RespondToEvent;

impl RespondToEvent {
    /// Applies `request`; returns the RSVP.
    ///
    /// # Errors
    ///
    /// `rsvp_closed`, `invitation_required`, `event_full`, `tier_sold_out`, `tier_required`,
    /// `tier_not_on_sale`, `guest_count_out_of_range`, `invalid_rsvp_transition`,
    /// `event_not_found`, `event_trashed`.
    pub async fn execute(&self, event: &Event, request: &RsvpRequest) -> Result<Rsvp, EventsError> {
        host_key(&request.attendee)?;
        split(request.actor.as_ref())?;
        let (id, request) = (event.id, request.clone());
        let (rsvp, before_key) = seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let before_key = seats::rsvp_of(id, &request.attendee)
                .await?
                .and_then(|rsvp| rsvp.hold_key);
            let rsvp = seats::respond(&mut book, &request).await?;
            Ok((rsvp, before_key))
        })
        .await?;
        request_payment_after_commit(rsvp, before_key.as_deref()).await
    }
}

/// Seats an attendee as a manager would: any ticket type (hidden or off sale), optionally over
/// capacity, recorded as added by the actor (the PHP `AddAttendeeAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct AddAttendee;

impl AddAttendee {
    /// Seats `attendee` with `guests` on `tier`.
    ///
    /// # Errors
    ///
    /// `rsvp_closed` for a finished event, `event_full` / `tier_sold_out` unless
    /// `over_capacity`, `tier_required`, `guest_count_out_of_range`.
    pub async fn execute(
        &self,
        event: &Event,
        attendee: &ModelRef,
        tier: Option<&TierRef>,
        guests: i64,
        over_capacity: bool,
        actor: Option<&ModelRef>,
    ) -> Result<Rsvp, EventsError> {
        host_key(attendee)?;
        split(actor)?;
        let (id, attendee, tier, actor) = (event.id, attendee.clone(), tier.cloned(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            if lifecycle::phase_of(book.event.status.as_deref())?.is_terminal() {
                return Err(EventsError::rsvp_closed("rsvp_closed"));
            }
            seats::expire_holds(&mut book, false).await?;
            let mut rsvp = match seats::rsvp_of(id, &attendee).await? {
                Some(rsvp) => RsvpDraft::of(rsvp),
                None => RsvpDraft::blank(id, &attendee),
            };
            let current = if rsvp.exists() { rsvp.status } else { None };
            let current_party = if rsvp.exists() { rsvp.party_size() } else { 0 };
            let current_tier = if rsvp.exists() { rsvp.tier_id } else { None };
            let named = tier.clone().or(current_tier.map(TierRef::Id));
            let chosen = seats::tier(&book, named.as_ref(), true, false, None)?;
            seats::assert_party(&book.event, chosen, guests)?;
            let tier_id = chosen.map(|tier| tier.id);
            let party = 1 + guests;
            let holds = current.is_some_and(RsvpStatus::takes_seats);
            let fits = if holds {
                book.fits_replacing(party, tier_id, current_party, current_tier)
            } else {
                book.fits(party, tier_id)
            };
            if !fits && !over_capacity {
                return Err(seats::no_room(&book, party, if holds { current_party } else { 0 }));
            }
            rsvp.added_by = actor.clone();
            let saved = seats::apply(
                &mut book,
                &mut rsvp,
                RsvpStatus::Going,
                guests,
                tier_id,
                actor.as_ref(),
                SeatChange::default(),
            )
            .await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Takes an attendee off the event, recorded as removed by the actor (the PHP
/// `RemoveAttendeeAction`); the freed seats promote the waitlist.
#[derive(Debug, Clone, Copy, Default)]
pub struct RemoveAttendee;

impl RemoveAttendee {
    /// Removes `who`.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `event_not_found`, `event_trashed`.
    pub async fn execute(&self, event: &Event, who: &Who, actor: Option<&ModelRef>) -> Result<Rsvp, EventsError> {
        split(actor)?;
        let (id, who, actor) = (event.id, who.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let rsvp = seats::rsvp_of_who(id, &who).await?.ok_or_else(rsvp_missing)?;
            if rsvp.status == RsvpStatus::NotGoing {
                return Ok(rsvp);
            }
            let (guests, tier) = (rsvp.guests, rsvp.tier_id);
            let mut draft = RsvpDraft::of(rsvp);
            draft.removed_by = actor.clone();
            let saved = seats::apply(
                &mut book,
                &mut draft,
                RsvpStatus::NotGoing,
                guests,
                tier,
                actor.as_ref(),
                SeatChange::default(),
            )
            .await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Moves an RSVP to another ticket type (the PHP `ChangeTierAction`); a paid one puts the seat
/// on hold and asks for the payment.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangeTier;

impl ChangeTier {
    /// Moves `who` to `tier`.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `tier_not_found`, `event_full` / `tier_sold_out`,
    /// `guest_count_out_of_range`.
    pub async fn execute(
        &self,
        event: &Event,
        who: &Who,
        tier: &TierRef,
        actor: Option<&ModelRef>,
    ) -> Result<Rsvp, EventsError> {
        let (id, who, tier, actor) = (event.id, who.clone(), tier.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let expired = seats::expire_holds(&mut book, false).await?;
            let rsvp = seats::rsvp_of_who(id, &who).await?.ok_or_else(rsvp_missing)?;
            let chosen = seats::tier(&book, Some(&tier), true, false, None)?;
            seats::assert_party(&book.event, chosen, rsvp.guests)?;
            let tier_id = chosen.map(|tier| tier.id);
            let free = chosen.is_none_or(crate::models::AdmissionTier::is_free);
            let current_tier = rsvp.tier_id;
            if tier_id == current_tier {
                if !expired.is_empty() {
                    seats::auto_promote(&mut book, None, false).await?;
                }
                return Ok(rsvp);
            }
            let mut to = rsvp.status;
            if to.takes_seats() {
                let party = rsvp.party_size();
                if !book.fits_replacing(party, tier_id, party, current_tier) {
                    return Err(seats::no_room(&book, party, party));
                }
                if to == RsvpStatus::Held && free {
                    to = RsvpStatus::Going;
                }
            }
            let guests = rsvp.guests;
            let mut draft = RsvpDraft::of(rsvp);
            let saved = seats::apply(
                &mut book,
                &mut draft,
                to,
                guests,
                tier_id,
                actor.as_ref(),
                SeatChange::default(),
            )
            .await?;
            if saved.status == RsvpStatus::Held {
                payments::request_after_commit(saved.id, false).await?;
            }
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Changes how many guests an attendee brings (the PHP `ChangeGuestsAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangeGuests;

impl ChangeGuests {
    /// Sets `who`'s guests to `guests`.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `guest_count_out_of_range`, `event_full` / `tier_sold_out`.
    pub async fn execute(
        &self,
        event: &Event,
        who: &Who,
        guests: i64,
        actor: Option<&ModelRef>,
    ) -> Result<Rsvp, EventsError> {
        let (id, who, actor) = (event.id, who.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let expired = seats::expire_holds(&mut book, false).await?;
            let rsvp = seats::rsvp_of_who(id, &who).await?.ok_or_else(rsvp_missing)?;
            let tier_id = rsvp.tier_id;
            seats::assert_party(&book.event, book.tier(tier_id), guests)?;
            if guests == rsvp.guests {
                if !expired.is_empty() {
                    seats::auto_promote(&mut book, None, false).await?;
                }
                return Ok(rsvp);
            }
            if rsvp.status.takes_seats() && !book.fits_replacing(1 + guests, tier_id, rsvp.party_size(), tier_id) {
                return Err(seats::no_room(&book, 1 + guests, rsvp.party_size()));
            }
            let status = rsvp.status;
            let mut draft = RsvpDraft::of(rsvp);
            let saved = seats::apply(
                &mut book,
                &mut draft,
                status,
                guests,
                tier_id,
                actor.as_ref(),
                SeatChange::default(),
            )
            .await?;
            if saved.status == RsvpStatus::Held {
                payments::request_after_commit(saved.id, false).await?;
            }
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Confirms a held (or lapsed) seat, e.g. once paid outside the collector (the PHP
/// `ConfirmRsvpAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfirmRsvp;

impl ConfirmRsvp {
    /// Confirms `who`'s seat, recording `reference` as its payment.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `rsvp_closed` for a cancelled event, `invalid_rsvp_transition`
    /// (`rsvp_not_held`), `event_full` / `tier_sold_out` for a lapsed hold that no longer fits.
    pub async fn execute(
        &self,
        event: &Event,
        who: &Who,
        reference: Option<&str>,
        actor: Option<&ModelRef>,
    ) -> Result<Rsvp, EventsError> {
        let (id, who, reference, actor) = (event.id, who.clone(), reference.map(str::to_owned), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            if lifecycle::phase_of(book.event.status.as_deref())? == EventPhase::Cancelled {
                return Err(EventsError::rsvp_closed("rsvp_closed"));
            }
            let expired = seats::expire_holds(&mut book, false).await?;
            let rsvp = seats::rsvp_of_who(id, &who).await?.ok_or_else(rsvp_missing)?;
            let tier_id = rsvp.tier_id;
            if rsvp.status == RsvpStatus::Going {
                if !expired.is_empty() {
                    seats::auto_promote(&mut book, None, false).await?;
                }
                return Ok(rsvp);
            }
            if rsvp.status == RsvpStatus::Expired && lapsed_on_deleted_tier(&book, tier_id) {
                return Err(hold_expired());
            }
            if rsvp.status == RsvpStatus::Expired && !book.fits(rsvp.party_size(), tier_id) {
                return Err(seats::no_room(&book, rsvp.party_size(), 0));
            }
            if !matches!(rsvp.status, RsvpStatus::Held | RsvpStatus::Expired) {
                return Err(EventsError::rsvp_transition("rsvp_not_held"));
            }
            let late = rsvp.status == RsvpStatus::Expired;
            let guests = rsvp.guests;
            let mut draft = RsvpDraft::of(rsvp);
            if let Some(reference) = &reference {
                draft.payment_reference = Some(reference.clone());
            }
            let saved = seats::apply(
                &mut book,
                &mut draft,
                RsvpStatus::Going,
                guests,
                tier_id,
                actor.as_ref(),
                SeatChange {
                    late,
                    paid: reference.is_some(),
                    ..SeatChange::default()
                },
            )
            .await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Confirms the seat a payment reference belongs to, from the payment provider's webhook (the
/// PHP `ConfirmPaymentAction`). Repeats are harmless; a lapsed hold is confirmed late while it
/// still fits and the event hasn't started.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfirmPayment;

impl ConfirmPayment {
    /// Confirms the seat paid with `reference`.
    ///
    /// # Errors
    ///
    /// `rsvp_reference_not_found`, `rsvp_closed` / `rsvp_started`, `hold_expired`.
    pub async fn execute(&self, reference: &str) -> Result<Rsvp, EventsError> {
        let found = Rsvp::query()
            .filter(Rsvp::payment_reference.eq(reference.to_owned()))
            .first()
            .await?
            .ok_or_else(EventsError::unknown_reference)?;
        let (id, rsvp_id, reference) = (found.event_id, found.id, reference.to_owned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, true).await?;
            let rsvp = seats::rsvp_by_id(id, rsvp_id)
                .await?
                .filter(|rsvp| rsvp.payment_reference.as_deref() == Some(reference.as_str()))
                .ok_or_else(EventsError::unknown_reference)?;
            let phase = lifecycle::phase_of(book.event.status.as_deref())?;
            if book.event.trashed() || phase == EventPhase::Cancelled {
                return Err(EventsError::rsvp_closed("rsvp_closed"));
            }
            if rsvp.status == RsvpStatus::Going {
                return Ok(rsvp);
            }
            seats::expire_holds(&mut book, false).await?;
            let rsvp = seats::rsvp_by_id(id, rsvp_id)
                .await?
                .ok_or_else(EventsError::unknown_reference)?;
            let tier_id = rsvp.tier_id;
            if phase == EventPhase::Completed
                || (rsvp.status == RsvpStatus::Expired && time::now() >= book.event.starts_at)
            {
                return Err(EventsError::rsvp_closed("rsvp_started"));
            }
            let late = match rsvp.status {
                RsvpStatus::Held => false,
                RsvpStatus::Expired
                    if !lapsed_on_deleted_tier(&book, tier_id) && book.fits(rsvp.party_size(), tier_id) =>
                {
                    true
                }
                _ => return Err(hold_expired()),
            };
            let guests = rsvp.guests;
            let mut draft = RsvpDraft::of(rsvp);
            let saved = seats::apply(
                &mut book,
                &mut draft,
                RsvpStatus::Going,
                guests,
                tier_id,
                None,
                SeatChange {
                    late,
                    paid: true,
                    ..SeatChange::default()
                },
            )
            .await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Gives a held seat back (the PHP `ReleaseHoldAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ReleaseHold;

impl ReleaseHold {
    /// Expires `who`'s hold.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `invalid_rsvp_transition` (`rsvp_not_held`).
    pub async fn execute(&self, event: &Event, who: &Who, actor: Option<&ModelRef>) -> Result<Rsvp, EventsError> {
        let (id, who, actor) = (event.id, who.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            let rsvp = seats::rsvp_of_who(id, &who).await?.ok_or_else(rsvp_missing)?;
            if rsvp.status != RsvpStatus::Held {
                return Err(EventsError::rsvp_transition("rsvp_not_held"));
            }
            let (guests, tier) = (rsvp.guests, rsvp.tier_id);
            let mut draft = RsvpDraft::of(rsvp);
            let saved = seats::apply(
                &mut book,
                &mut draft,
                RsvpStatus::Expired,
                guests,
                tier,
                actor.as_ref(),
                SeatChange::default(),
            )
            .await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(saved)
        })
        .await
    }
}

/// Asks the bound payment collector for a held seat's payment (the PHP
/// `RequestAdmissionPaymentAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestAdmissionPayment;

impl RequestAdmissionPayment {
    /// The payment request, `None` when the collector takes payments another way.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `invalid_rsvp_transition` (`rsvp_not_held`), the collector's error.
    pub async fn execute(&self, rsvp: &Rsvp) -> Result<Option<PaymentRequest>, EventsError> {
        payments::request(rsvp.id).await
    }
}

/// Promotes waitlisted attendees into free seats by hand, even with auto-promotion off (the
/// PHP `PromoteWaitlistAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PromoteWaitlist;

impl PromoteWaitlist {
    /// Promotes up to `limit` (all that fit when `None`).
    ///
    /// # Errors
    ///
    /// `event_not_found`, `event_trashed`.
    pub async fn execute(&self, event: &Event, limit: Option<usize>) -> Result<Vec<Rsvp>, EventsError> {
        let id = event.id;
        seats::transaction(async move || {
            let mut book = SeatBook::open(id, false).await?;
            seats::expire_holds(&mut book, false).await?;
            seats::auto_promote(&mut book, limit, true).await
        })
        .await
    }
}

/// Releases every RSVP of an attendee that is going away (the PHP
/// `ReleaseAttendeeRsvpsAction`, run when a host attendee is deleted). Returns how many.
pub(crate) async fn release_attendee(attendee: &ModelRef) -> Result<usize, EventsError> {
    let Ok(attendee_id) = host_key(attendee) else {
        return Ok(0);
    };
    let found = Rsvp::query()
        .filter(Rsvp::attendee_type.eq(attendee.kind.clone()))
        .filter(Rsvp::attendee_id.eq(attendee_id))
        .get()
        .await?;
    let count = found.len();
    for rsvp in found {
        let (event, id) = (rsvp.event_id, rsvp.id);
        seats::transaction(async move || {
            let mut book = SeatBook::open(event, true).await?;
            if let Some(rsvp) = seats::rsvp_by_id(event, id).await? {
                let from = rsvp.status;
                let was_paid = from == RsvpStatus::Going && rsvp.payment_reference.is_some() && rsvp.amount.is_some();
                let gone = book.remove(rsvp.clone()).await?;
                if from != RsvpStatus::NotGoing {
                    RsvpChanged {
                        rsvp: gone.clone(),
                        from: Some(from),
                        actor: None,
                    }
                    .dispatch()
                    .await?;
                }
                if from.takes_seats() {
                    RsvpCancelled { rsvp: gone, was_paid }.dispatch().await?;
                }
                seats::auto_promote(&mut book, None, false).await?;
            }
            Ok(())
        })
        .await?;
    }
    Ok(count)
}
