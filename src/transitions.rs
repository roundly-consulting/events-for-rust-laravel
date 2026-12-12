//! Moving an event through its lifecycle (the PHP `EventTransitions`, `OnEventTransitioning` and
//! `OnEventTransitioned`).

use crate::keys::EventId;
use std::sync::{Mutex, PoisonError};

use laravel::model::Model;
use laravel::time::Timestamp;
use lifecycle_for_rust_laravel::data::{Payload, TransitionResult};
use lifecycle_for_rust_laravel::events::{LifecycleTransitioned, LifecycleTransitioning};
use lifecycle_for_rust_laravel::models::LifecycleTransition;
use lifecycle_for_rust_laravel::{LifecycleError, LifecycleHandle, TransitionKind};
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::{EventPhase, RsvpStatus};
use crate::error::{EventsError, Message};
use crate::events::{
    EventCancelled, EventCompleted, EventPostponed, EventPublished, EventRescheduled, EventStatusChanged,
    EventUnpublished,
};
use crate::lifecycle::{self, TransitionNote};
use crate::models::{Event, Rsvp};
use crate::seats::{self, SeatBook};

/// How a transition is asked for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Ask {
    pub actor: Option<ModelRef>,
    pub system: bool,
    pub reason: Option<String>,
    pub payload: Payload,
    pub silent: bool,
}

/// What runs under the lock before the state moves (the PHP `$before` closure).
#[derive(Debug, Clone)]
pub(crate) enum Before {
    Nothing,
    /// The reschedule: the new start and end, already resolved.
    Move {
        starts_at: Timestamp,
        ends_at: Timestamp,
    },
}

/// Applies `transition` to the event, under its row lock, retried on a deadlock (the PHP
/// `EventTransitions::apply`).
pub(crate) async fn apply(
    event: EventId,
    transition: &str,
    ask: Ask,
    before: Before,
) -> Result<TransitionResult, EventsError> {
    lifecycle::compiled()?;
    let transition = transition.to_owned();
    // The history rows each attempt noted: a rolled-back attempt (a retried deadlock, a failed
    // commit) never reaches the transitioned listener that takes its note, so it's dropped here.
    let noted = std::sync::Arc::new(Mutex::new(Vec::new()));
    let attempts = std::sync::Arc::clone(&noted);
    let outcome = seats::transaction(async move || {
        let noted = std::sync::Arc::clone(&attempts);
        let mut locked = seats::lock_event(event, false).await?;
        let reschedule = matches!(before, Before::Move { .. });
        lifecycle::put(
            event,
            TransitionNote {
                silent: ask.silent,
                previous_starts_at: Some(locked.starts_at),
                reschedule,
                released_holds: Vec::new(),
            },
        )
        .await;
        let outcome = run(&mut locked, &transition, &ask, &before).await;
        if let Ok(result) = &outcome
            && !result.replayed
        {
            lifecycle::applied(event, result.record.id).await;
            noted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(result.record.id);
        }
        lifecycle::forget(event).await;
        outcome
    })
    .await;
    let kept = outcome.as_ref().ok().map(|result| result.record.id);
    let stale: Vec<i64> = std::mem::take(&mut *noted.lock().unwrap_or_else(PoisonError::into_inner))
        .into_iter()
        .filter(|history| Some(*history) != kept)
        .collect();
    lifecycle::discard(&stale).await;
    outcome
}

async fn run(
    locked: &mut Event,
    transition: &str,
    ask: &Ask,
    before: &Before,
) -> Result<TransitionResult, EventsError> {
    if let Before::Move { starts_at, ends_at } = before {
        move_dates(locked, *starts_at, *ends_at).await?;
        seats::cap_holds_at_start(&SeatBook::open(locked.id, false).await?).await?;
    }
    let mut handle = LifecycleHandle::new(locked.reference()).on("status");
    handle = if ask.system {
        handle.as_system()
    } else if let Some(actor) = &ask.actor {
        handle.by_ref(actor.clone())
    } else {
        handle
    };
    if let Some(reason) = &ask.reason {
        handle = handle.because(reason.clone());
    }
    if !ask.payload.is_empty() {
        handle = handle.with(ask.payload.clone());
    }
    handle
        .apply(transition)
        .await
        .map_err(|error| denied(error, transition))
}

/// Moves the dates (keeping the first planned start), dropping the doors time.
pub(crate) async fn move_dates(event: &mut Event, starts_at: Timestamp, ends_at: Timestamp) -> Result<(), EventsError> {
    let previous = event.previous_starts_at.unwrap_or(event.starts_at);
    event
        .update()
        .previous_starts_at(Some(previous))
        .starts_at(starts_at)
        .ends_at(ends_at)
        .doors_open_at(None::<Timestamp>)
        .await?;
    Ok(())
}

/// The events error for a lifecycle refusal (the PHP `EventTransitionDeniedException::wrap`).
pub(crate) fn denied(error: LifecycleError, transition: &str) -> EventsError {
    match error {
        LifecycleError::TransitionDenied(decision) => {
            if decision
                .denials
                .iter()
                .any(|denial| denial.code == "unknown_transition")
            {
                return EventsError::UnknownTransition(Message::with(
                    "unknown_transition_named",
                    &[("transition", transition)],
                ));
            }
            let denials = decision.denials.iter().map(|denial| denial.code.clone()).collect();
            let retry = decision
                .denials
                .iter()
                .find_map(|denial| denial.retry_after)
                .or(decision.retry_after);
            match retry {
                Some(at) => EventsError::TransitionThrottled {
                    denials,
                    retry_after: (at.as_second() - crate::time::now().as_second()).max(0),
                },
                None => EventsError::TransitionDenied { denials },
            }
        }
        other => EventsError::lift(laravel::Error::from(other)),
    }
}

fn is_event(subject: &ModelRef, lifecycle: &str) -> Option<EventId> {
    if subject.kind != Event::META.morph || lifecycle != "status" {
        return None;
    }
    crate::keys::event(&subject.id)
}

/// Before the state is written, inside the transaction (the PHP `OnEventTransitioning`): bumps
/// the calendar sequence, and a cancellation expires every hold.
pub(crate) async fn transitioning(transitioning: &LifecycleTransitioning) -> Result<(), EventsError> {
    let Some(id) = is_event(&transitioning.subject, &transitioning.lifecycle) else {
        return Ok(());
    };
    Event::query()
        .filter(Event::id.eq(id))
        .update_values(laravel::db::values! { sequence: laravel::db::col("sequence") + 1 })
        .await?;
    if lifecycle::phase_of(Some(&transitioning.to))? == EventPhase::Cancelled {
        let mut book = SeatBook::open(id, false).await?;
        let held: Vec<i64> = Rsvp::query()
            .filter(Rsvp::event_id.eq(id))
            .filter(Rsvp::status.eq(RsvpStatus::Held))
            .order_by(Rsvp::id.asc())
            .lock_for_update()
            .get()
            .await?
            .into_iter()
            .map(|rsvp| rsvp.id)
            .collect();
        seats::expire_holds(&mut book, true).await?;
        lifecycle::released(id, &held).await;
    }
    Ok(())
}

/// After the state is written (the PHP `OnEventTransitioned`): `EventStatusChanged`, then the
/// phase's own event.
pub(crate) async fn transitioned(transitioned: &LifecycleTransitioned) -> Result<(), EventsError> {
    let Some(id) = is_event(&transitioned.subject, &transitioned.lifecycle) else {
        return Ok(());
    };
    if transitioned.kind == TransitionKind::Initial {
        return Ok(());
    }
    let Some(event) = Event::query().find(id).await? else {
        return Ok(());
    };
    let note = lifecycle::pull(id, Some(transitioned.history_id)).await;
    let actor = transitioned.actor.clone();
    EventStatusChanged {
        event: event.clone(),
        transition: transitioned.transition.clone(),
        from: transitioned.from.clone(),
        to: transitioned.to.clone(),
        actor: actor.clone(),
        silent: note.silent,
    }
    .dispatch()
    .await?;
    if !matches!(
        transitioned.kind,
        TransitionKind::Transition | TransitionKind::Expiry | TransitionKind::Scheduled
    ) {
        return Ok(());
    }
    let from = match transitioned.from.as_deref() {
        Some(from) => lifecycle::phase_of(Some(from)).ok(),
        None => None,
    };
    let Ok(to) = lifecycle::phase_of(Some(&transitioned.to)) else {
        return Ok(());
    };
    let reason = || async {
        LifecycleTransition::query()
            .find(transitioned.history_id)
            .await
            .ok()
            .flatten()
            .and_then(|row| row.reason)
            .filter(|reason| !reason.is_empty())
    };
    match to {
        EventPhase::Scheduled if from == Some(EventPhase::Draft) => {
            EventPublished { event, actor }.dispatch().await?;
        }
        EventPhase::Draft if from.is_some_and(|from| from != EventPhase::Draft) => {
            EventUnpublished { event, actor }.dispatch().await?;
        }
        EventPhase::Postponed => {
            EventPostponed {
                event,
                reason: reason().await,
                actor,
                silent: note.silent,
            }
            .dispatch()
            .await?;
        }
        EventPhase::Rescheduled => {
            let previous = note
                .previous_starts_at
                .or(event.previous_starts_at)
                .unwrap_or(event.starts_at);
            EventRescheduled {
                event,
                previous_starts_at: previous,
                reason: reason().await,
                actor,
                silent: note.silent,
            }
            .dispatch()
            .await?;
        }
        EventPhase::Cancelled => {
            EventCancelled {
                event,
                reason: reason().await,
                actor,
                silent: note.silent,
                released_holds: note.released_holds,
            }
            .dispatch()
            .await?;
        }
        EventPhase::Completed => {
            EventCompleted { event, actor }.dispatch().await?;
        }
        _ => {}
    }
    Ok(())
}
