//! Door check-in (the PHP `Actions/CheckIns` and `CheckInWriter`).

use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::split;
use crate::config::EventsConfig;
use crate::data::{CheckInResult, Who};
use crate::enums::{CheckInMethod, EventPhase, RsvpStatus};
use crate::error::{CheckInRefusal, EventsError};
use crate::events::{AttendeeCheckedIn, CheckInUndone};
use crate::models::{Event, Rsvp};
use crate::seats::{self, RsvpDraft};
use crate::{lifecycle, time};

/// Refuses a check-in at an event that isn't on (trashed, draft, postponed or cancelled).
fn assert_active(event: &Event) -> Result<(), EventsError> {
    let phase = lifecycle::phase_of(event.status.as_deref())?;
    if event.trashed() || matches!(phase, EventPhase::Draft | EventPhase::Postponed | EventPhase::Cancelled) {
        return Err(EventsError::CheckInRefused(CheckInRefusal::EventNotActive));
    }
    Ok(())
}

/// Refuses a code check-in outside the door window.
fn assert_window(event: &Event) -> Result<(), EventsError> {
    let config = EventsConfig::current();
    let now = time::now();
    let opens = config.check_in_opens_before().sub_from(event.starts_at);
    let closes = config.check_in_closes_after().add_to(event.ends_at);
    if now < opens || now > closes {
        return Err(EventsError::CheckInRefused(CheckInRefusal::OutsideWindow));
    }
    Ok(())
}

/// Writes the check-in once (the first scan wins); a later scan may only raise the guests (the
/// PHP `CheckInWriter::write`).
async fn write(
    rsvp: &Rsvp,
    guests: Option<i64>,
    method: CheckInMethod,
    by: Option<&ModelRef>,
    code_hash: Option<&str>,
) -> Result<CheckInResult, EventsError> {
    // An attendee whose row is gone isn't let in; a soft-deleted one keeps its seat and is (the
    // PHP `CheckInWriter::attendee`).
    if crate::hosts::Hosts::current()
        .await
        .load_attendee_with_trashed(&rsvp.attendee())
        .await?
        .is_none()
    {
        return Err(EventsError::not_found_rsvp());
    }
    let guests = guests.unwrap_or(rsvp.guests);
    if guests < 0 || guests > rsvp.guests {
        return Err(EventsError::guest_count(0, rsvp.guests));
    }
    let (by_type, by_id) = split(by)?;
    let scoped = || {
        let mut query = Rsvp::query()
            .filter(Rsvp::id.eq(rsvp.id))
            .filter(Rsvp::status.eq(RsvpStatus::Going));
        if let Some(hash) = code_hash {
            query = query.filter(Rsvp::check_in_code_hash.eq(hash.to_owned()));
        }
        query
    };
    let first = scoped()
        .filter(Rsvp::checked_in_at.is_null())
        .update()
        .checked_in_at(Some(time::now()))
        .checked_in_guests(Some(guests))
        .check_in_method(Some(method))
        .checked_in_by_type(by_type)
        .checked_in_by_id(by_id)
        .await?
        == 1;
    if !first {
        let raised = scoped()
            .filter(Rsvp::checked_in_guests.lt(guests))
            .update()
            .checked_in_guests(Some(guests))
            .await?;
        if raised == 0 {
            assert_still_holds(rsvp.id, code_hash).await?;
        }
    }
    let fresh = Rsvp::query()
        .find(rsvp.id)
        .await?
        .ok_or_else(EventsError::not_found_rsvp)?;
    Ok(CheckInResult {
        attendee: fresh.attendee(),
        first_check_in: first,
        guests: fresh.checked_in_guests.unwrap_or(guests),
        checked_in_at: fresh.checked_in_at.unwrap_or_else(time::now),
        method: fresh.check_in_method.unwrap_or(method),
        rsvp: fresh,
    })
}

async fn assert_still_holds(id: i64, code_hash: Option<&str>) -> Result<(), EventsError> {
    let current = Rsvp::query().find(id).await?;
    let Some(current) = current.filter(|current| current.status == RsvpStatus::Going) else {
        return Err(EventsError::CheckInRefused(CheckInRefusal::NotGoing));
    };
    if let Some(hash) = code_hash
        && !crate::codes::same_hash(current.check_in_code_hash.as_deref().unwrap_or_default(), hash)
    {
        return Err(EventsError::invalid_code());
    }
    Ok(())
}

/// Checks an attendee in by hand at the door (the PHP `CheckInAttendeeAction`); no time
/// window applies.
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckInAttendee;

impl CheckInAttendee {
    /// Checks `who` in with `guests` (all of them when `None`).
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `invalid_rsvp_transition` (`rsvp_not_going`), `check_in_refused`,
    /// `guest_count_out_of_range`.
    pub async fn execute(
        &self,
        event: &Event,
        who: &Who,
        guests: Option<i64>,
        actor: Option<&ModelRef>,
    ) -> Result<CheckInResult, EventsError> {
        let (id, who, actor) = (event.id, who.clone(), actor.cloned());
        let result = seats::transaction(async move || {
            let event = Event::query()
                .find(id)
                .await?
                .ok_or_else(EventsError::not_found_event)?;
            let rsvp = seats::rsvp_of_who(id, &who)
                .await?
                .ok_or_else(EventsError::not_found_rsvp)?;
            if rsvp.status != RsvpStatus::Going {
                return Err(EventsError::rsvp_transition("rsvp_not_going"));
            }
            assert_active(&event)?;
            write(&rsvp, guests, CheckInMethod::Manual, actor.as_ref(), None).await
        })
        .await?;
        if result.first_check_in {
            AttendeeCheckedIn { result: result.clone() }.dispatch().await?;
        }
        Ok(result)
    }
}

/// Checks an attendee in by the code on their ticket (the PHP `CheckInByCodeAction`). Without
/// an event, the scanner must be allowed to check in at the code's event; a code is checked in
/// constant time and never says whose it is.
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckInByCode;

impl CheckInByCode {
    /// Checks in the RSVP `input` carries (a code, or a link or QR text holding one).
    ///
    /// # Errors
    ///
    /// `invalid_code`, `check_in_refused` (`wrong_event`, `not_going`, `event_not_active`,
    /// `outside_window` unless `ignore_window`), `guest_count_out_of_range`.
    pub async fn execute(
        &self,
        input: &str,
        event: Option<&Event>,
        by: Option<&ModelRef>,
        guests: Option<i64>,
        ignore_window: bool,
    ) -> Result<CheckInResult, EventsError> {
        let codes = seats::codes().await;
        let code = codes.extract(input).ok_or_else(EventsError::invalid_code)?;
        let hash = codes.hash(&code);
        let rsvp = Rsvp::query()
            .filter(Rsvp::check_in_code_hash.eq(hash.clone()))
            .first()
            .await?
            .ok_or_else(EventsError::invalid_code)?;
        let owner = Event::query()
            .find(rsvp.event_id)
            .await?
            .ok_or_else(EventsError::invalid_code)?;
        match event {
            None => {
                if by.is_none() || !crate::policy::allows("check_in", by, Some(&owner)).await? {
                    return Err(EventsError::invalid_code());
                }
            }
            Some(event) if event.id != owner.id => {
                return Err(EventsError::CheckInRefused(CheckInRefusal::WrongEvent));
            }
            Some(_) => {}
        }
        if rsvp.status != RsvpStatus::Going {
            return Err(EventsError::CheckInRefused(CheckInRefusal::NotGoing));
        }
        assert_active(&owner)?;
        if !ignore_window {
            assert_window(&owner)?;
        }
        let result = write(&rsvp, guests, CheckInMethod::Code, by, Some(&hash)).await?;
        if result.first_check_in {
            AttendeeCheckedIn { result: result.clone() }.dispatch().await?;
        }
        Ok(result)
    }
}

/// Issues a new check-in code, so the old ticket stops working (the PHP
/// `RotateCheckInCodeAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RotateCheckInCode;

impl RotateCheckInCode {
    /// Rotates `rsvp`'s code.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`, `invalid_rsvp_transition` (`rsvp_not_going`).
    pub async fn execute(&self, rsvp: &Rsvp) -> Result<Rsvp, EventsError> {
        let (event, id) = (rsvp.event_id, rsvp.id);
        seats::transaction(async move || {
            seats::lock_event(event, true).await?;
            let current = seats::rsvp_by_id(event, id)
                .await?
                .ok_or_else(EventsError::not_found_rsvp)?;
            if current.status != RsvpStatus::Going {
                return Err(EventsError::rsvp_transition("rsvp_not_going"));
            }
            let mut draft = RsvpDraft::of(current);
            seats::issue_code(&mut draft).await?;
            draft.save().await
        })
        .await
    }
}

/// Undoes a check-in (the PHP `UndoCheckInAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct UndoCheckIn;

impl UndoCheckIn {
    /// Clears `who`'s check-in; returns the RSVP and whether there was one.
    ///
    /// # Errors
    ///
    /// `rsvp_not_found`.
    pub async fn execute(
        &self,
        event: &Event,
        who: &Who,
        actor: Option<&ModelRef>,
    ) -> Result<(Rsvp, bool), EventsError> {
        let (id, who) = (event.id, who.clone());
        let (rsvp, undone) = seats::transaction(async move || {
            let rsvp = seats::rsvp_of_who(id, &who)
                .await?
                .ok_or_else(EventsError::not_found_rsvp)?;
            let undone = rsvp.checked_in_at.is_some()
                && Rsvp::query()
                    .filter(Rsvp::id.eq(rsvp.id))
                    .filter(Rsvp::checked_in_at.is_not_null())
                    .update()
                    .checked_in_at(None::<laravel::time::Timestamp>)
                    .checked_in_guests(None::<i64>)
                    .check_in_method(None::<CheckInMethod>)
                    .checked_in_by_type(None::<String>)
                    .checked_in_by_id(None::<crate::keys::HostKey>)
                    .await?
                    == 1;
            let rsvp = Rsvp::query()
                .find(rsvp.id)
                .await?
                .ok_or_else(EventsError::not_found_rsvp)?;
            Ok((rsvp, undone))
        })
        .await?;
        if undone {
            CheckInUndone {
                rsvp: rsvp.clone(),
                actor: actor.cloned(),
            }
            .dispatch()
            .await?;
        }
        Ok((rsvp, undone))
    }
}
