//! The seat book and the RSVP state machine (the PHP `SeatBook`, `LockedEvent`,
//! `EventTransaction`, `SeatErrors`, `RsvpRules`, `EventCounters` and the internal
//! `ApplySeatChanges`, `AutoPromote`, `ExpireHolds`, `CapHoldsAtStart` and `IssueCheckInCode`
//! actions).
//!
//! Every seat change runs in a transaction that first locks the event row, then its ticket
//! types (`SELECT … FOR UPDATE`), so two requests for the last seat serialize: the second sees
//! the first's counters and gets the waitlist or `event_full`. Counters move with atomic
//! `col = col + n` updates inside that lock.

use crate::keys::EventId;
use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::db::col;
use laravel::time::Timestamp;
use money_for_rust_laravel::{Money, MoneyColumns};
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::codes::{CheckInCodes, RandomCheckInCodes};
use crate::config::EventsConfig;
use crate::data::{CounterSnapshot, RsvpRequest, TierRef};
use crate::enums::{CheckInMethod, EventPhase, InvitationStatus, RsvpResponse, RsvpStatus, Visibility};
use crate::error::EventsError;
use crate::events::{
    AttendeeConfirmed, AttendeePromoted, AttendeeWaitlisted, RsvpCancelled, RsvpChanged, RsvpHoldExpired,
};
use crate::hosts::host_key;
use crate::models::{AdmissionTier, Event, EventInvitation, Rsvp};
use crate::time;

/// Deadlock retries of an event transaction (the PHP `EventTransaction::ATTEMPTS`).
pub(crate) const ATTEMPTS: u32 = 3;

/// Runs `work` in a transaction, retried on a deadlock.
pub(crate) async fn transaction<T, F>(work: F) -> Result<T, EventsError>
where
    F: AsyncFnOnce() -> Result<T, EventsError> + Clone,
{
    // Boxed: every write runs through here, and the work's future would otherwise make each
    // caller's future tens of kilobytes.
    let outcome = Box::pin(laravel::db::transaction_with_attempts(ATTEMPTS, async move |_| {
        Box::pin(work()).await.map_err(crate::error::framework)
    }))
    .await;
    outcome.map_err(EventsError::lift)
}

/// The event row, locked for the transaction (the PHP `LockedEvent::lock`).
///
/// # Errors
///
/// `event_not_found`, or `event_trashed` unless `allow_trashed`.
pub(crate) async fn lock_event(id: EventId, allow_trashed: bool) -> Result<Event, EventsError> {
    let event = Event::query()
        .filter(Event::id.eq(id))
        .lock_for_update()
        .first()
        .await?
        .ok_or_else(EventsError::not_found_event)?;
    if !allow_trashed && event.trashed() {
        return Err(EventsError::trashed());
    }
    Ok(event)
}

/// The locked event and its ticket types.
pub(crate) struct SeatBook {
    pub event: Event,
    tiers: BTreeMap<i64, AdmissionTier>,
}

impl SeatBook {
    /// Locks the event, then its live ticket types in key order (a deleted one sells nothing;
    /// its counters still move by id).
    pub(crate) async fn open(event: EventId, allow_trashed: bool) -> Result<Self, EventsError> {
        let event = lock_event(event, allow_trashed).await?;
        let tiers = AdmissionTier::query()
            .filter(AdmissionTier::event_id.eq(event.id))
            .filter(AdmissionTier::live())
            .order_by(AdmissionTier::id.asc())
            .lock_for_update()
            .get()
            .await?
            .into_iter()
            .map(|tier| (tier.id, tier))
            .collect();
        Ok(Self { event, tiers })
    }

    pub(crate) fn tier(&self, id: Option<i64>) -> Option<&AdmissionTier> {
        id.and_then(|id| self.tiers.get(&id))
    }

    pub(crate) fn has_tiers(&self) -> bool {
        !self.tiers.is_empty()
    }

    pub(crate) fn tiers(&self) -> impl Iterator<Item = &AdmissionTier> {
        self.tiers.values()
    }

    pub(crate) fn event_seats_left(&self) -> Option<i64> {
        self.event.seats_left()
    }

    pub(crate) fn seats_left(&self, tier: Option<i64>) -> Option<i64> {
        let event = self.event_seats_left();
        let tier = self.tier(tier).and_then(AdmissionTier::seats_left);
        match (event, tier) {
            (None, tier) => tier,
            (event, None) => event,
            (Some(event), Some(tier)) => Some(event.min(tier)),
        }
    }

    pub(crate) fn fits(&self, party: i64, tier: Option<i64>) -> bool {
        self.seats_left(tier).is_none_or(|left| party <= left)
    }

    pub(crate) fn fits_replacing(
        &self,
        party: i64,
        tier: Option<i64>,
        current_party: i64,
        current_tier: Option<i64>,
    ) -> bool {
        if let Some(event) = self.event_seats_left()
            && party > event + current_party
        {
            return false;
        }
        let returned = if tier == current_tier { current_party } else { 0 };
        self.tier(tier)
            .and_then(AdmissionTier::seats_left)
            .is_none_or(|left| party <= left + returned)
    }

    pub(crate) fn event_fits_replacing(&self, party: i64, current_party: i64) -> bool {
        self.event_seats_left().is_none_or(|left| party <= left + current_party)
    }

    /// Whether someone waitlisted for `tier` would fit the seats left (they go first).
    pub(crate) async fn waitlist_would_fit(&self, tier: Option<i64>, except: Option<i64>) -> Result<bool, EventsError> {
        let left = self.seats_left(tier);
        let mut query = Rsvp::query()
            .filter(Rsvp::event_id.eq(self.event.id))
            .filter(Rsvp::status.eq(RsvpStatus::Waitlisted));
        if let Some(except) = except {
            query = query.filter(Rsvp::id.ne(except));
        }
        query = match tier {
            None => query.filter(Rsvp::tier_id.is_null()),
            Some(tier) => query.filter(Rsvp::tier_id.eq(tier)),
        };
        if let Some(left) = left {
            query = query.filter(Rsvp::guests.le(left - 1));
        }
        Ok(query.exists().await?)
    }

    /// Moves the counters for an RSVP that went from `from` (status, party, tier) to its saved
    /// state (the PHP `SeatBook::move`, after the save).
    pub(crate) async fn count(
        &mut self,
        rsvp: &Rsvp,
        from: Option<RsvpStatus>,
        from_party: i64,
        from_tier: Option<i64>,
    ) -> Result<(), EventsError> {
        let to = rsvp.status;
        let to_party = rsvp.party_size();
        let before = if from.is_some_and(RsvpStatus::takes_seats) {
            from_party
        } else {
            0
        };
        let after = if to.takes_seats() { to_party } else { 0 };
        let flag =
            |status: Option<RsvpStatus>, wanted: RsvpStatus, value: i64| if status == Some(wanted) { value } else { 0 };
        let seats = after - before;
        let going = flag(Some(to), RsvpStatus::Going, to_party) - flag(from, RsvpStatus::Going, from_party);
        let interested = flag(Some(to), RsvpStatus::Interested, 1) - flag(from, RsvpStatus::Interested, 1);
        let waitlist =
            flag(Some(to), RsvpStatus::Waitlisted, to_party) - flag(from, RsvpStatus::Waitlisted, from_party);
        if seats != 0 || going != 0 || interested != 0 || waitlist != 0 {
            Event::query()
                .filter(Event::id.eq(self.event.id))
                .update_values(laravel::db::values! {
                    seats_taken: col("seats_taken") + seats,
                    going_count: col("going_count") + going,
                    interested_count: col("interested_count") + interested,
                    waitlist_count: col("waitlist_count") + waitlist,
                })
                .await?;
            self.event.seats_taken += seats;
            self.event.going_count += going;
            self.event.interested_count += interested;
            self.event.waitlist_count += waitlist;
        }
        let to_tier = rsvp.tier_id;
        if from_tier == to_tier {
            self.move_tier_seats(to_tier, after - before).await?;
        } else {
            self.move_tier_seats(from_tier, -before).await?;
            self.move_tier_seats(to_tier, after).await?;
        }
        Ok(())
    }

    async fn move_tier_seats(&mut self, tier: Option<i64>, seats: i64) -> Result<(), EventsError> {
        let Some(tier) = tier.filter(|_| seats != 0) else {
            return Ok(());
        };
        AdmissionTier::query()
            .filter(AdmissionTier::id.eq(tier))
            .update_values(laravel::db::values! { seats_taken: col("seats_taken") + seats })
            .await?;
        if let Some(loaded) = self.tiers.get_mut(&tier) {
            loaded.seats_taken += seats;
        }
        Ok(())
    }

    /// Releases an RSVP's seats and deletes it (the PHP `SeatBook::remove`).
    pub(crate) async fn remove(&mut self, rsvp: Rsvp) -> Result<Rsvp, EventsError> {
        let (from, party, tier) = (rsvp.status, rsvp.party_size(), rsvp.tier_id);
        let mut gone = rsvp.clone();
        gone.status = RsvpStatus::NotGoing;
        self.count(&gone, Some(from), party, tier).await?;
        rsvp.delete().await?;
        Ok(gone)
    }
}

/// The `event_full` / `tier_sold_out` error for a party that doesn't fit.
pub(crate) fn no_room(book: &SeatBook, party: i64, current_party: i64) -> EventsError {
    if book.event_fits_replacing(party, current_party) {
        EventsError::TierSoldOut(crate::error::Message::new("tier_sold_out"))
    } else {
        EventsError::EventFull(crate::error::Message::new("event_full"))
    }
}

/// The error when waitlisted people go first.
pub(crate) fn waitlist_first(tier: Option<i64>) -> EventsError {
    match tier {
        None => EventsError::EventFull(crate::error::Message::new("event_full")),
        Some(_) => EventsError::TierSoldOut(crate::error::Message::new("tier_sold_out")),
    }
}

/// The RSVP of `attendee` (or with the key `rsvp`), locked.
pub(crate) async fn rsvp_of(event: EventId, attendee: &ModelRef) -> Result<Option<Rsvp>, EventsError> {
    let Ok(id) = host_key(attendee) else {
        return Ok(None);
    };
    Ok(Rsvp::query()
        .filter(Rsvp::event_id.eq(event))
        .filter(Rsvp::attendee_type.eq(attendee.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .lock_for_update()
        .first()
        .await?)
}

/// The RSVP `who` names on the event, locked (the PHP `RsvpRules::rsvpOf`).
pub(crate) async fn rsvp_of_who(event: EventId, who: &crate::data::Who) -> Result<Option<Rsvp>, EventsError> {
    match who {
        crate::data::Who::Attendee(attendee) => rsvp_of(event, attendee).await,
        crate::data::Who::Rsvp(id) => rsvp_by_id(event, *id).await,
    }
}

/// The RSVP with the key `id` of the event, locked.
pub(crate) async fn rsvp_by_id(event: EventId, id: i64) -> Result<Option<Rsvp>, EventsError> {
    Ok(Rsvp::query()
        .filter(Rsvp::event_id.eq(event))
        .filter(Rsvp::id.eq(id))
        .lock_for_update()
        .first()
        .await?)
}

/// Refuses an answer the event doesn't take now (the PHP `RsvpRules::assertOpen`).
pub(crate) fn assert_open(event: &Event, response: RsvpResponse, manager: bool) -> Result<(), EventsError> {
    let phase = crate::lifecycle::phase_of(event.status.as_deref())?;
    if phase == EventPhase::Draft {
        return if manager {
            Ok(())
        } else {
            Err(EventsError::rsvp_closed("rsvp_closed"))
        };
    }
    if phase.is_terminal() {
        return Err(EventsError::rsvp_closed("rsvp_closed"));
    }
    if phase == EventPhase::Postponed {
        return if response == RsvpResponse::Going {
            Err(EventsError::rsvp_closed("rsvp_closed"))
        } else {
            Ok(())
        };
    }
    let now = time::now();
    if now >= event.starts_at {
        return Err(EventsError::rsvp_closed("rsvp_started"));
    }
    if response != RsvpResponse::Going {
        return Ok(());
    }
    if event.rsvp_opens_at.is_some_and(|opens| now < opens) {
        return Err(EventsError::rsvp_closed("rsvp_not_open_yet"));
    }
    if now >= event.rsvp_closes_at.unwrap_or(event.starts_at) {
        return Err(EventsError::rsvp_closed("rsvp_closed"));
    }
    Ok(())
}

/// The live invitation that admits `attendee` to a private event, locked (the PHP
/// `RsvpRules::assertInvited`).
pub(crate) async fn assert_invited(
    event: &Event,
    attendee: &ModelRef,
    response: RsvpResponse,
    manager: bool,
) -> Result<Option<EventInvitation>, EventsError> {
    if event.visibility != Visibility::Private || response == RsvpResponse::NotGoing {
        return Ok(None);
    }
    let invitation = match host_key(attendee) {
        Ok(id) => {
            EventInvitation::query()
                .filter(EventInvitation::event_id.eq(event.id))
                .filter(EventInvitation::invitee_type.eq(attendee.kind.clone()))
                .filter(EventInvitation::invitee_id.eq(id))
                .filter(col("status").is_in([InvitationStatus::Pending.as_str(), InvitationStatus::Accepted.as_str()]))
                .lock_for_update()
                .first()
                .await?
        }
        Err(_) => None,
    };
    if invitation.is_none() && !manager {
        return Err(EventsError::InvitationRequired(crate::error::Message::new(
            "invitation_required",
        )));
    }
    Ok(invitation)
}

/// The ticket type an answer names (the PHP `RsvpRules::tier`).
pub(crate) fn tier<'a>(
    book: &'a SeatBook,
    tier: Option<&TierRef>,
    manager: bool,
    keep_none: bool,
    holding: Option<i64>,
) -> Result<Option<&'a AdmissionTier>, EventsError> {
    if keep_none {
        return Ok(None);
    }
    if !book.has_tiers() {
        return match tier {
            Some(_) => Err(EventsError::not_found_tier()),
            None => Ok(None),
        };
    }
    let Some(tier) = tier else {
        let candidates: Vec<&AdmissionTier> = book
            .tiers()
            .filter(|candidate| !candidate.hidden && candidate.is_on_sale())
            .collect();
        return match candidates.as_slice() {
            [only] => Ok(Some(*only)),
            _ => Err(EventsError::TierRequired(crate::error::Message::new("tier_required"))),
        };
    };
    let found = match tier {
        TierRef::Id(id) => book.tier(Some(*id)),
        TierRef::Key(key) => book.tiers().find(|candidate| candidate.key == *key),
    };
    if let Some(found) = found
        && holding == Some(found.id)
    {
        return Ok(Some(found));
    }
    let found = found
        .filter(|found| !found.hidden || manager)
        .ok_or_else(EventsError::not_found_tier)?;
    if !manager && !found.is_on_sale() {
        return Err(EventsError::TierNotOnSale(crate::error::Message::new(
            "tier_not_on_sale",
        )));
    }
    Ok(Some(found))
}

/// Refuses a party the ticket type or event doesn't take (the PHP `RsvpRules::assertParty`).
pub(crate) fn assert_party(event: &Event, tier: Option<&AdmissionTier>, guests: i64) -> Result<(), EventsError> {
    let min = tier.map_or(1, |tier| tier.min_party);
    let max = tier.and_then(|tier| tier.max_party).unwrap_or(1 + event.max_guests);
    let party = 1 + guests;
    if guests < 0 || party < min || party > max {
        return Err(EventsError::guest_count(min, max));
    }
    Ok(())
}

/// The check-in codes binding (the host's, or random ones).
pub(crate) async fn codes() -> Arc<dyn CheckInCodes> {
    if laravel::context::Context::current().is_some()
        && let Ok(codes) = package_toolkit_for_rust_laravel::app::resolve::<dyn CheckInCodes>().await
    {
        return Arc::from(codes);
    }
    Arc::new(RandomCheckInCodes)
}

/// How a check-in code column changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CodeChange {
    Keep,
    Issue(String, String),
    Clear,
}

/// The writable state of an RSVP (an unsaved one has `id == 0`).
#[derive(Debug, Clone)]
pub(crate) struct RsvpDraft {
    pub id: i64,
    pub event_id: EventId,
    pub attendee: ModelRef,
    pub status: Option<RsvpStatus>,
    pub guests: i64,
    pub tier_id: Option<i64>,
    pub note: Option<String>,
    pub waitlisted_at: Option<Timestamp>,
    pub held_until: Option<Timestamp>,
    pub hold_key: Option<String>,
    pub payment_reference: Option<String>,
    pub payment_url: Option<String>,
    pub amount: Option<Money>,
    pub confirmed_at: Option<Timestamp>,
    pub responded_at: Option<Timestamp>,
    pub code: CodeChange,
    pub has_code: bool,
    pub checked_in_at: Option<Timestamp>,
    pub checked_in_guests: Option<i64>,
    pub check_in_method: Option<CheckInMethod>,
    pub checked_in_by: Option<ModelRef>,
    pub added_by: Option<ModelRef>,
    pub removed_by: Option<ModelRef>,
    pub loaded: Option<Rsvp>,
}

impl RsvpDraft {
    pub(crate) fn blank(event: EventId, attendee: &ModelRef) -> Self {
        Self {
            id: 0,
            event_id: event,
            attendee: attendee.clone(),
            status: None,
            guests: 0,
            tier_id: None,
            note: None,
            waitlisted_at: None,
            held_until: None,
            hold_key: None,
            payment_reference: None,
            payment_url: None,
            amount: None,
            confirmed_at: None,
            responded_at: None,
            code: CodeChange::Keep,
            has_code: false,
            checked_in_at: None,
            checked_in_guests: None,
            check_in_method: None,
            checked_in_by: None,
            added_by: None,
            removed_by: None,
            loaded: None,
        }
    }

    pub(crate) fn of(rsvp: Rsvp) -> Self {
        Self {
            id: rsvp.id,
            event_id: rsvp.event_id,
            attendee: rsvp.attendee(),
            status: Some(rsvp.status),
            guests: rsvp.guests,
            tier_id: rsvp.tier_id,
            note: rsvp.note.clone(),
            waitlisted_at: rsvp.waitlisted_at,
            held_until: rsvp.held_until,
            hold_key: rsvp.hold_key.clone(),
            payment_reference: rsvp.payment_reference.clone(),
            payment_url: rsvp.payment_url.clone(),
            amount: rsvp.amount_money(),
            confirmed_at: rsvp.confirmed_at,
            responded_at: rsvp.responded_at,
            code: CodeChange::Keep,
            has_code: rsvp.check_in_code_hash.is_some(),
            checked_in_at: rsvp.checked_in_at,
            checked_in_guests: rsvp.checked_in_guests,
            check_in_method: rsvp.check_in_method,
            checked_in_by: rsvp.checked_in_by(),
            added_by: rsvp.added_by(),
            removed_by: rsvp.removed_by(),
            loaded: Some(rsvp),
        }
    }

    pub(crate) const fn exists(&self) -> bool {
        self.id != 0
    }

    pub(crate) const fn party_size(&self) -> i64 {
        1 + self.guests
    }

    pub(crate) const fn is_checked_in(&self) -> bool {
        self.checked_in_at.is_some()
    }

    fn split(reference: Option<&ModelRef>) -> Result<(Option<String>, Option<crate::keys::HostKey>), EventsError> {
        match reference {
            None => Ok((None, None)),
            Some(reference) => Ok((Some(reference.kind.clone()), Some(host_key(reference)?))),
        }
    }

    /// Writes the draft: an insert for a new RSVP, else the changed columns.
    pub(crate) async fn save(&mut self) -> Result<Rsvp, EventsError> {
        let status = self.status.unwrap_or(RsvpStatus::NotGoing);
        let amount = match &self.amount {
            Some(money) => {
                let (amount, currency) =
                    MoneyColumns::write("amount", money).map_err(|error| EventsError::usage(error.to_string()))?;
                (Some(amount), Some(currency))
            }
            None => (None, None),
        };
        let (checked_in_by_type, checked_in_by_id) = Self::split(self.checked_in_by.as_ref())?;
        let (added_by_type, added_by_id) = Self::split(self.added_by.as_ref())?;
        let (removed_by_type, removed_by_id) = Self::split(self.removed_by.as_ref())?;
        let (code, hash) = match &self.code {
            CodeChange::Keep => (None, None),
            CodeChange::Issue(code, hash) => (Some(Some(code.clone())), Some(Some(hash.clone()))),
            CodeChange::Clear => (Some(None), Some(None)),
        };
        let saved = if let Some(mut rsvp) = self.loaded.take() {
            let mut update = rsvp
                .update()
                .status(status)
                .guests(self.guests)
                .tier_id(self.tier_id)
                .note(self.note.clone())
                .waitlisted_at(self.waitlisted_at)
                .held_until(self.held_until)
                .hold_key(self.hold_key.clone())
                .payment_reference(self.payment_reference.clone())
                .payment_url(self.payment_url.clone())
                .amount(amount.0)
                .amount_currency(amount.1)
                .confirmed_at(self.confirmed_at)
                .responded_at(self.responded_at)
                .checked_in_at(self.checked_in_at)
                .checked_in_guests(self.checked_in_guests)
                .check_in_method(self.check_in_method)
                .checked_in_by_type(checked_in_by_type)
                .checked_in_by_id(checked_in_by_id)
                .added_by_type(added_by_type)
                .added_by_id(added_by_id)
                .removed_by_type(removed_by_type)
                .removed_by_id(removed_by_id);
            if let (Some(code), Some(hash)) = (code, hash) {
                update = update.check_in_code(code).check_in_code_hash(hash);
            }
            update.await?;
            rsvp
        } else {
            let mut create = Rsvp::create()
                .event_id(self.event_id)
                .attendee_type(self.attendee.kind.clone())
                .attendee_id(host_key(&self.attendee)?)
                .status(status)
                .guests(self.guests)
                .tier_id(self.tier_id)
                .note(self.note.clone())
                .waitlisted_at(self.waitlisted_at)
                .held_until(self.held_until)
                .hold_key(self.hold_key.clone())
                .payment_reference(self.payment_reference.clone())
                .payment_url(self.payment_url.clone())
                .amount(amount.0)
                .amount_currency(amount.1)
                .confirmed_at(self.confirmed_at)
                .responded_at(self.responded_at)
                .checked_in_at(self.checked_in_at)
                .checked_in_guests(self.checked_in_guests)
                .check_in_method(self.check_in_method)
                .checked_in_by_type(checked_in_by_type)
                .checked_in_by_id(checked_in_by_id)
                .added_by_type(added_by_type)
                .added_by_id(added_by_id)
                .removed_by_type(removed_by_type)
                .removed_by_id(removed_by_id);
            if let (Some(code), Some(hash)) = (code, hash) {
                create = create.check_in_code(code).check_in_code_hash(hash);
            }
            create.await?
        };
        self.id = saved.id;
        self.has_code = saved.check_in_code_hash.is_some();
        self.code = CodeChange::Keep;
        self.loaded = Some(saved.clone());
        Ok(saved)
    }
}

/// The flags of a seat change (the PHP `ApplySeatChangesAction` named arguments).
// The PHP action's named flags.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SeatChange {
    pub promotion: bool,
    pub late: bool,
    pub answer: bool,
    pub paid: bool,
}

/// Moves an RSVP to `to` with its party and ticket type, writes it, moves the counters and
/// dispatches the RSVP events (the PHP `ApplySeatChangesAction`).
// Mirrors the PHP `ApplySeatChangesAction` step by step.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) async fn apply(
    book: &mut SeatBook,
    rsvp: &mut RsvpDraft,
    to: RsvpStatus,
    guests: i64,
    tier: Option<i64>,
    actor: Option<&ModelRef>,
    flags: SeatChange,
) -> Result<Rsvp, EventsError> {
    let from = if rsvp.exists() { rsvp.status } else { None };
    let from_party = if rsvp.exists() { rsvp.party_size() } else { 0 };
    let from_tier = if rsvp.exists() { rsvp.tier_id } else { None };
    let was_paid = from == Some(RsvpStatus::Going) && rsvp.payment_reference.is_some() && rsvp.amount.is_some();
    rsvp.status = Some(to);
    rsvp.guests = guests;
    rsvp.tier_id = tier;
    let now = time::now();
    if from == Some(RsvpStatus::Going) && to != RsvpStatus::Going {
        rsvp.checked_in_at = None;
        rsvp.checked_in_guests = None;
        rsvp.check_in_method = None;
        rsvp.checked_in_by = None;
    }
    match to {
        RsvpStatus::Going => {
            if from != Some(RsvpStatus::Going) {
                rsvp.confirmed_at = Some(now);
                if !flags.paid {
                    rsvp.payment_reference = None;
                    rsvp.payment_url = None;
                    rsvp.amount = None;
                }
            }
            rsvp.held_until = None;
            rsvp.waitlisted_at = None;
            if !rsvp.has_code || rsvp.code == CodeChange::Clear {
                issue_code(rsvp).await?;
            }
        }
        RsvpStatus::Held => {
            revoke_code(rsvp);
            rsvp.waitlisted_at = None;
            let refresh = from != Some(RsvpStatus::Held) || from_party != rsvp.party_size() || from_tier != tier;
            if refresh {
                let config = EventsConfig::current();
                let hold = if flags.promotion {
                    config.promotion_hold()
                } else {
                    config.hold_for()
                };
                let until = hold.add_to(now);
                rsvp.held_until = Some(until.min(book.event.starts_at));
                let price = book.tier(tier).and_then(AdmissionTier::price_money);
                rsvp.amount = match price {
                    Some(price) => Some(
                        price
                            .multiply(
                                rsvp.party_size(),
                                money_for_rust_laravel::RoundingMode::HalfAwayFromZero,
                            )
                            .map_err(|error| EventsError::usage(error.to_string()))?,
                    ),
                    None => None,
                };
                rsvp.payment_reference = None;
                rsvp.payment_url = None;
                rsvp.hold_key = Some(hold_key()?);
            }
        }
        RsvpStatus::Waitlisted => {
            revoke_code(rsvp);
            rsvp.held_until = None;
            if from != Some(RsvpStatus::Waitlisted) || from_tier != tier || rsvp.waitlisted_at.is_none() {
                rsvp.waitlisted_at = Some(now);
            }
        }
        _ => {
            revoke_code(rsvp);
            rsvp.held_until = None;
            rsvp.waitlisted_at = None;
        }
    }
    if flags.answer {
        rsvp.responded_at = Some(now);
    }
    let saved = rsvp.save().await?;
    book.count(&saved, from, from_party, from_tier).await?;
    if from != Some(to) {
        RsvpChanged {
            rsvp: saved.clone(),
            from,
            actor: actor.cloned(),
        }
        .dispatch()
        .await?;
    }
    if to == RsvpStatus::Going && from != Some(RsvpStatus::Going) {
        AttendeeConfirmed {
            rsvp: saved.clone(),
            late: flags.late,
        }
        .dispatch()
        .await?;
    }
    if to == RsvpStatus::Waitlisted && from != Some(RsvpStatus::Waitlisted) {
        AttendeeWaitlisted { rsvp: saved.clone() }.dispatch().await?;
    }
    if flags.promotion {
        AttendeePromoted { rsvp: saved.clone() }.dispatch().await?;
    }
    if to == RsvpStatus::Expired && from == Some(RsvpStatus::Held) {
        RsvpHoldExpired { rsvp: saved.clone() }.dispatch().await?;
    }
    if from.is_some_and(RsvpStatus::takes_seats) && matches!(to, RsvpStatus::Interested | RsvpStatus::NotGoing) {
        RsvpCancelled {
            rsvp: saved.clone(),
            was_paid,
        }
        .dispatch()
        .await?;
    }
    Ok(saved)
}

fn hold_key() -> Result<String, EventsError> {
    let bytes = crypto_for_rust_laravel::random::bytes(10)
        .map_err(|error| EventsError::usage(format!("The random source failed: {error}")))?;
    Ok(crypto_for_rust_laravel::codec::base32::encode(bytes))
}

/// Issues a fresh check-in code (the PHP `IssueCheckInCodeAction`).
pub(crate) async fn issue_code(rsvp: &mut RsvpDraft) -> Result<(), EventsError> {
    let codes = codes().await;
    let code = codes.issue()?;
    let hash = codes.hash(&code);
    rsvp.code = CodeChange::Issue(code, hash);
    rsvp.has_code = true;
    Ok(())
}

fn revoke_code(rsvp: &mut RsvpDraft) {
    if rsvp.has_code || matches!(rsvp.code, CodeChange::Issue(..)) {
        rsvp.code = CodeChange::Clear;
    }
    rsvp.has_code = false;
}

/// Expires the due holds (all of them with `all`) (the PHP `ExpireHoldsAction`).
pub(crate) async fn expire_holds(book: &mut SeatBook, all: bool) -> Result<Vec<i64>, EventsError> {
    let mut query = Rsvp::query()
        .filter(Rsvp::event_id.eq(book.event.id))
        .filter(Rsvp::status.eq(RsvpStatus::Held));
    if !all {
        query = query.filter(Rsvp::held_until.le(time::now()));
    }
    let holds = query.order_by(Rsvp::id.asc()).lock_for_update().get().await?;
    let mut expired = Vec::with_capacity(holds.len());
    for hold in holds {
        let (guests, tier, id) = (hold.guests, hold.tier_id, hold.id);
        let mut draft = RsvpDraft::of(hold);
        apply(
            book,
            &mut draft,
            RsvpStatus::Expired,
            guests,
            tier,
            None,
            SeatChange::default(),
        )
        .await?;
        expired.push(id);
    }
    Ok(expired)
}

/// Caps every hold at the event's start (the PHP `CapHoldsAtStartAction`).
pub(crate) async fn cap_holds_at_start(book: &SeatBook) -> Result<u64, EventsError> {
    let starts = book.event.starts_at;
    Ok(Rsvp::query()
        .filter(Rsvp::event_id.eq(book.event.id))
        .filter(Rsvp::status.eq(RsvpStatus::Held))
        .filter(Rsvp::held_until.gt(starts))
        .update()
        .held_until(Some(starts))
        .await?)
}

fn promotes_automatically(event: &Event) -> Result<bool, EventsError> {
    let phase = crate::lifecycle::phase_of(event.status.as_deref())?;
    let stop = EventsConfig::current()
        .stop_promoting_before()
        .sub_from(event.starts_at);
    Ok(event.waitlist_auto_promote && phase.is_active() && time::now() < stop)
}

/// Promotes waitlisted attendees into freed seats, oldest first (the PHP
/// `AutoPromoteAction`). A paid ticket type puts them on a hold and asks for the payment once
/// the transaction commits.
pub(crate) async fn auto_promote(
    book: &mut SeatBook,
    limit: Option<usize>,
    manual: bool,
) -> Result<Vec<Rsvp>, EventsError> {
    let phase = crate::lifecycle::phase_of(book.event.status.as_deref())?;
    let allowed = if manual {
        phase != EventPhase::Draft && !phase.is_terminal()
    } else {
        promotes_automatically(&book.event)?
    };
    if !allowed {
        return Ok(Vec::new());
    }
    let candidates = Rsvp::query()
        .filter(Rsvp::event_id.eq(book.event.id))
        .filter(Rsvp::status.eq(RsvpStatus::Waitlisted))
        .order_by(Rsvp::waitlisted_at.asc())
        .order_by(Rsvp::id.asc())
        .lock_for_update()
        .get()
        .await?;
    let mut promoted = Vec::new();
    for candidate in candidates {
        if limit.is_some_and(|limit| promoted.len() >= limit) || book.event_seats_left() == Some(0) {
            break;
        }
        let tier = candidate.tier_id;
        if !book.fits(candidate.party_size(), tier) {
            continue;
        }
        let paid = book.tier(tier).is_some_and(|tier| !tier.is_free());
        let to = if paid { RsvpStatus::Held } else { RsvpStatus::Going };
        if to == RsvpStatus::Held && time::now() >= book.event.starts_at {
            continue;
        }
        let guests = candidate.guests;
        let mut draft = RsvpDraft::of(candidate);
        let saved = apply(
            book,
            &mut draft,
            to,
            guests,
            tier,
            None,
            SeatChange {
                promotion: true,
                ..SeatChange::default()
            },
        )
        .await?;
        if to == RsvpStatus::Held {
            crate::payments::request_after_commit(saved.id, true).await?;
        }
        promoted.push(saved);
    }
    Ok(promoted)
}

/// The stored counters (the PHP `EventCounters::stored`).
pub(crate) async fn stored_counters(event: EventId) -> Result<CounterSnapshot, EventsError> {
    let fresh = Event::query()
        .filter(Event::id.eq(event))
        .first()
        .await?
        .ok_or_else(EventsError::not_found_event)?;
    let tiers = AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event))
        .order_by(AdmissionTier::id.asc())
        .get()
        .await?;
    Ok(CounterSnapshot {
        seats_taken: fresh.seats_taken,
        going_count: fresh.going_count,
        interested_count: fresh.interested_count,
        waitlist_count: fresh.waitlist_count,
        tier_seats: tiers.into_iter().map(|tier| (tier.id, tier.seats_taken)).collect(),
    })
}

/// The counters recounted from the RSVPs (the PHP `EventCounters::recount`).
pub(crate) async fn recount(event: EventId) -> Result<CounterSnapshot, EventsError> {
    let mut snapshot = CounterSnapshot::default();
    for tier in AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event))
        .order_by(AdmissionTier::id.asc())
        .get()
        .await?
    {
        snapshot.tier_seats.insert(tier.id, 0);
    }
    for rsvp in Rsvp::query().filter(Rsvp::event_id.eq(event)).get().await? {
        let party = rsvp.party_size();
        if rsvp.status.takes_seats() {
            snapshot.seats_taken += party;
            if let Some(tier) = rsvp.tier_id {
                *snapshot.tier_seats.entry(tier).or_insert(0) += party;
            }
        }
        match rsvp.status {
            RsvpStatus::Going => snapshot.going_count += party,
            RsvpStatus::Interested => snapshot.interested_count += 1,
            RsvpStatus::Waitlisted => snapshot.waitlist_count += party,
            _ => {}
        }
    }
    Ok(snapshot)
}

/// Answers an RSVP (the PHP `RespondToEventAction`, inside its transaction).
pub(crate) async fn respond(book: &mut SeatBook, request: &RsvpRequest) -> Result<Rsvp, EventsError> {
    let manager = crate::policy::manages(&book.event, request.actor.as_ref()).await?
        || crate::policy::manages(&book.event, Some(&request.attendee)).await?;
    assert_open(&book.event, request.response, manager)?;
    let invitation = assert_invited(&book.event, &request.attendee, request.response, manager).await?;
    expire_holds(book, false).await?;
    let mut rsvp = match rsvp_of(book.event.id, &request.attendee).await? {
        Some(rsvp) => RsvpDraft::of(rsvp),
        None => RsvpDraft::blank(book.event.id, &request.attendee),
    };
    if let Some(note) = &request.note {
        rsvp.note = Some(note.clone());
    }
    let saved = match request.response {
        RsvpResponse::Going => going(book, &mut rsvp, request, manager).await?,
        RsvpResponse::Interested => leave(book, &mut rsvp, RsvpStatus::Interested, request.actor.as_ref()).await?,
        RsvpResponse::NotGoing => leave(book, &mut rsvp, RsvpStatus::NotGoing, request.actor.as_ref()).await?,
    };
    if let Some(invitation) = invitation
        && request.response == RsvpResponse::Going
        && invitation.status == InvitationStatus::Pending
    {
        let mut invitation = invitation;
        invitation
            .update()
            .status(InvitationStatus::Accepted)
            .responded_at(Some(time::now()))
            .token_hash(None::<String>)
            .await?;
    }
    auto_promote(book, None, false).await?;
    Ok(saved)
}

async fn save_note(rsvp: &mut RsvpDraft) -> Result<Rsvp, EventsError> {
    if rsvp.exists() {
        return rsvp.save().await;
    }
    rsvp.save().await
}

async fn going(
    book: &mut SeatBook,
    rsvp: &mut RsvpDraft,
    request: &RsvpRequest,
    manager: bool,
) -> Result<Rsvp, EventsError> {
    let current = if rsvp.exists() { rsvp.status } else { None };
    let current_tier = if rsvp.exists() { rsvp.tier_id } else { None };
    let current_party = if rsvp.exists() { rsvp.party_size() } else { 0 };
    let holds = matches!(
        current,
        Some(RsvpStatus::Going | RsvpStatus::Held | RsvpStatus::Waitlisted)
    );
    let keeps_tier = request.tier.is_none() && holds;
    let named = if keeps_tier {
        current_tier.map(TierRef::Id)
    } else {
        request.tier.clone()
    };
    let chosen = tier(
        book,
        named.as_ref(),
        manager,
        keeps_tier && current_tier.is_none(),
        if holds { current_tier } else { None },
    )?;
    assert_party(&book.event, chosen, request.guests)?;
    let tier_id = chosen.map(|tier| tier.id);
    let target = if chosen.is_some_and(|tier| !tier.is_free()) {
        RsvpStatus::Held
    } else {
        RsvpStatus::Going
    };
    let party = 1 + request.guests;
    let flags = SeatChange {
        answer: true,
        ..SeatChange::default()
    };
    if matches!(current, Some(RsvpStatus::Going | RsvpStatus::Held)) {
        if tier_id == current_tier && party == current_party {
            return save_note(rsvp).await;
        }
        let paid_seat = book.tier(current_tier).is_some_and(|tier| !tier.is_free());
        let going = current == Some(RsvpStatus::Going);
        if going && tier_id != current_tier && (target == RsvpStatus::Held || paid_seat) {
            return Err(EventsError::rsvp_transition("rsvp_paid_tier_change"));
        }
        if going && paid_seat && party != current_party {
            return Err(EventsError::rsvp_transition("rsvp_paid_party_change"));
        }
        if going && rsvp.is_checked_in() && request.guests < rsvp.checked_in_guests.unwrap_or(0) {
            return Err(EventsError::rsvp_transition("rsvp_checked_in_party"));
        }
        if !book.fits_replacing(party, tier_id, current_party, current_tier) {
            return Err(no_room(book, party, current_party));
        }
        if party > current_party && book.waitlist_would_fit(tier_id, Some(rsvp.id)).await? {
            return Err(waitlist_first(tier_id));
        }
        let to = if going { RsvpStatus::Going } else { target };
        return apply(book, rsvp, to, request.guests, tier_id, request.actor.as_ref(), flags).await;
    }
    if current == Some(RsvpStatus::Waitlisted) && tier_id == current_tier {
        return if party == current_party {
            save_note(rsvp).await
        } else {
            apply(
                book,
                rsvp,
                RsvpStatus::Waitlisted,
                request.guests,
                tier_id,
                request.actor.as_ref(),
                flags,
            )
            .await
        };
    }
    let except = rsvp.exists().then_some(rsvp.id);
    if book.fits(party, tier_id) && !book.waitlist_would_fit(tier_id, except).await? {
        return apply(
            book,
            rsvp,
            target,
            request.guests,
            tier_id,
            request.actor.as_ref(),
            flags,
        )
        .await;
    }
    if !book.event.waitlist {
        return Err(no_room(book, party, 0));
    }
    apply(
        book,
        rsvp,
        RsvpStatus::Waitlisted,
        request.guests,
        tier_id,
        request.actor.as_ref(),
        flags,
    )
    .await
}

async fn leave(
    book: &mut SeatBook,
    rsvp: &mut RsvpDraft,
    to: RsvpStatus,
    actor: Option<&ModelRef>,
) -> Result<Rsvp, EventsError> {
    let current = if rsvp.exists() { rsvp.status } else { None };
    if current == Some(to) {
        return save_note(rsvp).await;
    }
    if current == Some(RsvpStatus::Going) && rsvp.is_checked_in() {
        return Err(EventsError::rsvp_transition("rsvp_checked_in"));
    }
    let guests = if rsvp.exists() { rsvp.guests } else { 0 };
    let tier = rsvp.tier_id;
    apply(
        book,
        rsvp,
        to,
        guests,
        tier,
        actor,
        SeatChange {
            answer: true,
            ..SeatChange::default()
        },
    )
    .await
}
