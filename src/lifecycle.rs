//! The event lifecycle: the default definition, the host's replacement, the two guards and the
//! notes that carry a transition's context to the listeners (the PHP `EventLifecycle`,
//! `LifecycleCheck`, `EventStates`, `NoAttendees`, `RescheduledThroughEvents`,
//! `TransitionNotes`).

use crate::keys::EventId;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use laravel::db::col;
use laravel::time::Timestamp;
use lifecycle_for_rust_laravel::context::{Guard, TransitionContext};
use lifecycle_for_rust_laravel::data::Denial;
use lifecycle_for_rust_laravel::definition::CompiledDefinition;
use lifecycle_for_rust_laravel::{Definition, LifecycleBuilder};
use package_toolkit_for_rust_laravel::async_trait;

use crate::enums::{EventPhase, EventStatus, EventVerb, RsvpStatus};
use crate::error::{EventsError, Message};
use crate::models::Rsvp;

/// A lifecycle that can run events (the PHP `EventLifecycle` + `EventState` contracts): each of
/// its states maps to an [`EventPhase`], and the domain verbs map to its transitions.
///
/// Replace the default with `EventsServiceProvider::new().lifecycle(MyLifecycle)`. Its initial
/// state must be in the draft phase, and every state needs a phase.
pub trait EventLifecycle: Definition {
    /// The transition a verb runs, or `None` when this lifecycle has none.
    fn transition_for(&self, verb: EventVerb) -> Option<String>;

    /// The phase of a state, or `None` for a state that isn't an event state.
    fn phase_of(&self, state: &str) -> Option<EventPhase>;
}

/// The default lifecycle: draft → scheduled → postponed / rescheduled → cancelled / completed.
///
/// Every transition allows the system: a call without an actor is trusted code (a seeder, a job,
/// a command). Authorization happens before the transition, in the policy, whenever a call names
/// an actor.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultEventLifecycle;

impl DefaultEventLifecycle {
    /// `publish`: draft → scheduled.
    pub const PUBLISH: &'static str = "publish";
    /// `unpublish`: scheduled → draft, while nobody has a seat.
    pub const UNPUBLISH: &'static str = "unpublish";
    /// `postpone`.
    pub const POSTPONE: &'static str = "postpone";
    /// `reschedule` (only through the events API, which moves the date).
    pub const RESCHEDULE: &'static str = "reschedule";
    /// `cancel`.
    pub const CANCEL: &'static str = "cancel";
    /// `complete` (also the expiry at `ends_at`).
    pub const COMPLETE: &'static str = "complete";
}

impl Definition for DefaultEventLifecycle {
    fn name(&self) -> String {
        "EventLifecycle".to_owned()
    }

    fn define(&self, lifecycle: &mut LifecycleBuilder) {
        use EventStatus::{Cancelled, Completed, Draft, Postponed, Rescheduled, Scheduled};

        lifecycle.label("Event");
        lifecycle
            .states(EventStatus::ALL.iter().copied())
            .initial(Draft)
            .terminal([Cancelled, Completed]);
        lifecycle
            .state(Scheduled)
            .stamps(["published_at"])
            .expires_at_attribute("ends_at")
            .expires_via(Self::COMPLETE);
        // A postponed event keeps its original date and never completes on its own.
        lifecycle.state(Postponed).stamps(["postponed_at"]);
        lifecycle
            .state(Rescheduled)
            .stamps(["rescheduled_at"])
            .expires_at_attribute("ends_at")
            .expires_via(Self::COMPLETE);
        lifecycle.state(Cancelled).stamps(["cancelled_at"]);
        lifecycle.state(Completed).stamps(["completed_at"]);

        lifecycle
            .transition(Self::PUBLISH)
            .from([Draft])
            .to(Scheduled)
            .allow_system()
            .not_after("ends_at", None);
        lifecycle
            .transition(Self::UNPUBLISH)
            .from([Scheduled])
            .to(Draft)
            .allow_system()
            .guard(NoAttendees);
        lifecycle
            .transition(Self::POSTPONE)
            .from([Scheduled, Rescheduled])
            .to(Postponed)
            .allow_system();
        lifecycle
            .transition(Self::RESCHEDULE)
            .from([Scheduled, Postponed, Rescheduled])
            .to(Rescheduled)
            .allow_self()
            .allow_system()
            // Only the events API's reschedule moves the date; every other path is refused.
            .guard(RescheduledThroughEvents);
        lifecycle
            .transition(Self::CANCEL)
            .from([Scheduled, Postponed, Rescheduled])
            .to(Cancelled)
            .allow_system();
        lifecycle
            .transition(Self::COMPLETE)
            .from([Scheduled, Rescheduled])
            .to(Completed)
            .allow_system()
            .not_before("starts_at", None);
    }
}

impl EventLifecycle for DefaultEventLifecycle {
    fn transition_for(&self, verb: EventVerb) -> Option<String> {
        Some(
            match verb {
                EventVerb::Publish => Self::PUBLISH,
                EventVerb::Unpublish => Self::UNPUBLISH,
                EventVerb::Postpone => Self::POSTPONE,
                EventVerb::Reschedule => Self::RESCHEDULE,
                EventVerb::Cancel => Self::CANCEL,
                EventVerb::Complete => Self::COMPLETE,
            }
            .to_owned(),
        )
    }

    fn phase_of(&self, state: &str) -> Option<EventPhase> {
        EventStatus::from_value(state).map(EventStatus::phase)
    }
}

struct Installed {
    definition: Arc<dyn EventLifecycle>,
    compiled: Option<Result<Arc<CompiledDefinition>, String>>,
}

static INSTALLED: LazyLock<RwLock<Installed>> = LazyLock::new(|| {
    RwLock::new(Installed {
        definition: Arc::new(DefaultEventLifecycle),
        compiled: None,
    })
});

/// Installs `definition` as the event lifecycle (the PHP `events.lifecycle`). Process-wide: the
/// lifecycle package compiles it when its provider registers [`Event`](crate::models::Event).
pub(crate) fn install(definition: Arc<dyn EventLifecycle>) {
    let mut installed = INSTALLED.write().unwrap_or_else(PoisonError::into_inner);
    installed.definition = definition;
    installed.compiled = None;
}

/// The installed lifecycle.
#[must_use]
pub fn current() -> Arc<dyn EventLifecycle> {
    Arc::clone(&INSTALLED.read().unwrap_or_else(PoisonError::into_inner).definition)
}

/// The definition the event model attaches: the installed lifecycle, under its own name.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InstalledLifecycle;

impl Definition for InstalledLifecycle {
    fn name(&self) -> String {
        current().name()
    }

    fn define(&self, lifecycle: &mut LifecycleBuilder) {
        current().define(lifecycle);
    }
}

fn broken(definition: &dyn EventLifecycle, reason: &str) -> EventsError {
    EventsError::InvalidLifecycle {
        definition: definition.name(),
        reason: reason.to_owned(),
    }
}

/// The compiled installed lifecycle, after checking it can run events (the PHP
/// `LifecycleCheck::assertValid`).
///
/// # Errors
///
/// [`EventsError::InvalidLifecycle`] when it doesn't compile, a state has no phase, or its
/// initial state isn't a draft.
pub fn compiled() -> Result<Arc<CompiledDefinition>, EventsError> {
    if let Some(done) = &INSTALLED.read().unwrap_or_else(PoisonError::into_inner).compiled {
        let definition = current();
        return done.clone().map_err(|reason| broken(definition.as_ref(), &reason));
    }
    let definition = current();
    let outcome = check(definition.as_ref());
    let mut installed = INSTALLED.write().unwrap_or_else(PoisonError::into_inner);
    if Arc::ptr_eq(&installed.definition, &definition) {
        installed.compiled = Some(outcome.clone());
    }
    outcome.map_err(|reason| broken(definition.as_ref(), &reason))
}

fn check(definition: &dyn EventLifecycle) -> Result<Arc<CompiledDefinition>, String> {
    let mut builder = LifecycleBuilder::default();
    definition.define(&mut builder);
    let compiled = CompiledDefinition::compile(&definition.name(), &builder)
        .map_err(|error| format!("it does not compile ({error})."))?;
    if compiled
        .states
        .iter()
        .any(|state| definition.phase_of(&state.key).is_none())
    {
        return Err("its states must implement the EventState contract.".to_owned());
    }
    if definition.phase_of(&compiled.initial) != Some(EventPhase::Draft) {
        return Err("its initial state must be in the Draft phase.".to_owned());
    }
    Ok(Arc::new(compiled))
}

/// The phase of a stored status (`None` is a draft).
///
/// # Errors
///
/// [`EventsError::InvalidLifecycle`] for a state the lifecycle can't place.
pub fn phase_of(status: Option<&str>) -> Result<EventPhase, EventsError> {
    let Some(status) = status else {
        return Ok(EventPhase::Draft);
    };
    let definition = current();
    definition.phase_of(status).ok_or_else(|| {
        broken(
            definition.as_ref(),
            "its states must implement the EventState contract.",
        )
    })
}

/// The stored values of every state in `phases`, in declaration order.
///
/// # Errors
///
/// When the lifecycle is broken.
pub fn values_in(phases: &[EventPhase]) -> Result<Vec<String>, EventsError> {
    let compiled = compiled()?;
    let definition = current();
    Ok(compiled
        .states
        .iter()
        .filter(|state| {
            definition
                .phase_of(&state.key)
                .is_some_and(|phase| phases.contains(&phase))
        })
        .map(|state| state.key.clone())
        .collect())
}

/// The transition a verb runs.
///
/// # Errors
///
/// [`EventsError::UnknownTransition`] when the lifecycle has none; or a broken lifecycle.
pub fn transition_for(verb: EventVerb) -> Result<String, EventsError> {
    compiled()?;
    current().transition_for(verb).ok_or_else(|| {
        EventsError::UnknownTransition(Message::with("unknown_transition_verb", &[("verb", verb.as_str())]))
    })
}

/// Refuses `unpublish` while someone holds a seat.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAttendees;

impl NoAttendees {
    /// The denial code.
    pub const CODE: &'static str = "no_attendees";
}

#[async_trait]
impl Guard for NoAttendees {
    async fn check(&self, context: &TransitionContext) -> laravel::Result<Option<Denial>> {
        let Some(id) = context.subject.id() else {
            return Ok(None);
        };
        let taken = Rsvp::query()
            .filter(Rsvp::event_id.eq(id))
            .filter(col("status").is_in([RsvpStatus::Going.as_str(), RsvpStatus::Held.as_str()]))
            .exists()
            .await?;
        Ok(taken.then(|| denial(Self::CODE, "denial_no_attendees")))
    }
}

/// Refuses `reschedule` unless the events API runs it (it moves the date with the state).
#[derive(Debug, Clone, Copy, Default)]
pub struct RescheduledThroughEvents;

impl RescheduledThroughEvents {
    /// The denial code.
    pub const CODE: &'static str = "rescheduled_through_events";
}

#[async_trait]
impl Guard for RescheduledThroughEvents {
    async fn check(&self, context: &TransitionContext) -> laravel::Result<Option<Denial>> {
        let through = match context.subject.id() {
            Some(id) => peek(id).await.is_some_and(|note| note.reschedule),
            None => false,
        };
        Ok((!through).then(|| denial(Self::CODE, "denial_rescheduled_through_events")))
    }
}

fn denial(code: &str, key: &'static str) -> Denial {
    let mut denial = Denial::of(code, Vec::new()).with_message(Message::new(key).text());
    denial.source = Some("guard".to_owned());
    denial
}

/// What the events API knows about a transition it runs, for the listeners.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TransitionNote {
    /// Attendees aren't told.
    pub silent: bool,
    /// The start before the transition.
    pub previous_starts_at: Option<Timestamp>,
    /// The events API's reschedule runs it.
    pub reschedule: bool,
    /// The holds a cancellation released.
    pub released_holds: Vec<i64>,
}

/// The notes of the transitions running in one application (bound in the container, so two
/// applications in one process never share them).
#[derive(Debug, Default)]
pub(crate) struct TransitionNotes {
    notes: Mutex<Notes>,
}

#[derive(Debug, Default)]
struct Notes {
    current: HashMap<EventId, TransitionNote>,
    applied: HashMap<i64, TransitionNote>,
}

async fn with_notes<T>(work: impl FnOnce(&mut Notes) -> T) -> Option<T> {
    laravel::context::Context::current()?;
    let notes = package_toolkit_for_rust_laravel::app::resolve::<TransitionNotes>()
        .await
        .ok()?;
    let mut guard = notes.notes.lock().unwrap_or_else(PoisonError::into_inner);
    Some(work(&mut guard))
}

pub(crate) async fn put(event: EventId, note: TransitionNote) {
    with_notes(|notes| notes.current.insert(event, note)).await;
}

pub(crate) async fn peek(event: EventId) -> Option<TransitionNote> {
    with_notes(|notes| notes.current.get(&event).cloned()).await.flatten()
}

pub(crate) async fn applied(event: EventId, history: i64) {
    with_notes(|notes| {
        if let Some(note) = notes.current.remove(&event) {
            notes.applied.insert(
                history,
                TransitionNote {
                    reschedule: false,
                    ..note
                },
            );
        }
    })
    .await;
}

/// Drops the notes of transitions that were rolled back.
pub(crate) async fn discard(histories: &[i64]) {
    if histories.is_empty() {
        return;
    }
    with_notes(|notes| notes.discard(histories)).await;
}

impl Notes {
    fn discard(&mut self, histories: &[i64]) {
        for history in histories {
            self.applied.remove(history);
        }
    }
}

pub(crate) async fn forget(event: EventId) {
    with_notes(|notes| notes.current.remove(&event)).await;
}

pub(crate) async fn released(event: EventId, ids: &[i64]) {
    with_notes(|notes| {
        notes
            .current
            .entry(event)
            .or_default()
            .released_holds
            .extend_from_slice(ids);
    })
    .await;
}

pub(crate) async fn pull(event: EventId, history: Option<i64>) -> TransitionNote {
    with_notes(|notes| {
        if let Some(note) = history.and_then(|history| notes.applied.remove(&history)) {
            return note;
        }
        notes.current.remove(&event).unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
mod notes_tests {
    use super::{Notes, TransitionNote};

    #[test]
    fn a_rolled_back_transition_leaves_no_note_behind() {
        let mut notes = Notes::default();
        for history in [7, 8] {
            notes.applied.insert(
                history,
                TransitionNote {
                    silent: true,
                    ..TransitionNote::default()
                },
            );
        }
        notes.discard(&[7, 99]);
        assert!(!notes.applied.contains_key(&7));
        assert!(notes.applied.get(&8).is_some_and(|note| note.silent));
    }
}
