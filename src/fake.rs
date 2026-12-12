//! The operation recorder and test fake (the PHP `EventsManager::perform` seam, `EventsFake` and
//! `RecordedEventOperation`).
//!
//! Every public operation runs through [`perform`]: the real behaviour runs, then, when an
//! [`EventsFake`] is installed, the operation is recorded once its transaction commits (right
//! away outside one, never after a rollback). The fake runs the real code; it only remembers.

use crate::keys::EventId;
use std::sync::{Arc, Mutex, PoisonError};

use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::{EventOperation, RsvpResponse, RsvpStatus};
use crate::error::EventsError;

/// What an operation was about (the PHP `context` array and result).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedEventOperation {
    /// The operation.
    pub operation: Option<EventOperation>,
    /// The event it concerned.
    pub event: Option<EventId>,
    /// Who acted.
    pub actor: Option<ModelRef>,
    /// The attendee, invitee, co-host or new organizer it concerned.
    pub subject: Option<ModelRef>,
    /// The transition (`transition`).
    pub transition: Option<String>,
    /// The fields an update set.
    pub keys: Vec<String>,
    /// Whether a poster change removed it.
    pub removed: Option<bool>,
    /// The tags a tagging named.
    pub tags: Vec<String>,
    /// The venue.
    pub venue: Option<i64>,
    /// The ticket type.
    pub tier: Option<i64>,
    /// The RSVP status it left.
    pub status: Option<RsvpStatus>,
    /// The invitation answer.
    pub response: Option<RsvpResponse>,
    /// A payment reference.
    pub reference: Option<String>,
    /// Whether it changed anything (an undo that found a check-in, a promotion that moved
    /// someone).
    pub changed: bool,
}

impl RecordedEventOperation {
    /// A record of `operation`.
    #[must_use]
    pub fn of(operation: EventOperation) -> Self {
        Self {
            operation: Some(operation),
            ..Self::default()
        }
    }

    /// About the event `id`.
    #[must_use]
    pub const fn event(mut self, id: EventId) -> Self {
        self.event = Some(id);
        self
    }

    /// By `actor`.
    #[must_use]
    pub fn actor(mut self, actor: Option<&ModelRef>) -> Self {
        self.actor = actor.cloned();
        self
    }

    /// About `subject`.
    #[must_use]
    pub fn subject(mut self, subject: &ModelRef) -> Self {
        self.subject = Some(subject.clone());
        self
    }

    /// Whether it changed anything.
    #[must_use]
    pub const fn changed(mut self, changed: bool) -> Self {
        self.changed = changed;
        self
    }

    /// About the ticket type `id`.
    #[must_use]
    pub const fn tier(mut self, id: i64) -> Self {
        self.tier = Some(id);
        self
    }

    /// About the venue `id`.
    #[must_use]
    pub const fn venue(mut self, id: i64) -> Self {
        self.venue = Some(id);
        self
    }

    /// Whether a poster change removed it.
    #[must_use]
    pub const fn removed(mut self, removed: bool) -> Self {
        self.removed = Some(removed);
        self
    }

    /// The tags it named.
    #[must_use]
    pub fn tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    /// The fields it set.
    #[must_use]
    pub fn keys(mut self, keys: Vec<String>) -> Self {
        self.keys = keys;
        self
    }

    /// The transition it applied.
    #[must_use]
    pub fn transition(mut self, transition: &str) -> Self {
        self.transition = Some(transition.to_owned());
        self
    }

    /// The RSVP status it left.
    #[must_use]
    pub const fn status(mut self, status: RsvpStatus) -> Self {
        self.status = Some(status);
        self
    }

    /// The invitation answer.
    #[must_use]
    pub const fn response(mut self, response: RsvpResponse) -> Self {
        self.response = Some(response);
        self
    }

    /// The payment reference.
    #[must_use]
    pub fn reference(mut self, reference: Option<&str>) -> Self {
        self.reference = reference.map(str::to_owned);
        self
    }

    /// Whether it concerns the event `id` (`None` matches any).
    #[must_use]
    pub fn concerns(&self, event: Option<EventId>) -> bool {
        event.is_none_or(|id| self.event == Some(id))
    }

    /// Whether it concerns `subject` (`None` matches any).
    #[must_use]
    pub fn about(&self, subject: Option<&ModelRef>) -> bool {
        subject.is_none_or(|subject| self.subject.as_ref() == Some(subject))
    }
}

/// Records the operations the package performs, for tests (the PHP `Events::fake()`).
///
/// ```ignore
/// let fake = app.swap(EventsFake::default());
/// events().publish(&event).await?;
/// fake.assert_published(Some(event.id));
/// ```
#[derive(Debug, Default)]
pub struct EventsFake {
    recorded: Mutex<Vec<RecordedEventOperation>>,
}

impl EventsFake {
    fn push(&self, record: RecordedEventOperation) {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(record);
    }

    /// The recorded operations, of one kind or all, in order.
    #[must_use]
    pub fn recorded(&self, operation: Option<EventOperation>) -> Vec<RecordedEventOperation> {
        self.recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|record| operation.is_none_or(|operation| record.operation == Some(operation)))
            .cloned()
            .collect()
    }

    /// Asserts an operation matching `matches` was recorded.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_performed(&self, operation: EventOperation, matches: impl Fn(&RecordedEventOperation) -> bool) {
        let candidates = self.recorded(Some(operation));
        assert!(
            !candidates.is_empty(),
            "Expected a [{}] event operation, but none was recorded.",
            operation.as_str()
        );
        assert!(
            candidates.iter().any(matches),
            "A [{}] event operation was recorded, but none matched.",
            operation.as_str()
        );
    }

    /// Asserts no `operation` was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_not_performed(&self, operation: EventOperation) {
        let count = self.recorded(Some(operation)).len();
        assert!(
            count == 0,
            "Expected no [{}] event operation, but {count} were recorded.",
            operation.as_str()
        );
    }

    /// Asserts nothing was recorded.
    ///
    /// # Panics
    ///
    /// When anything was.
    #[track_caller]
    pub fn assert_nothing_happened(&self) {
        let count = self.recorded(None).len();
        assert!(count == 0, "Expected no event operations, but {count} were recorded.");
    }

    /// Asserts an update set every key in `keys` (any update when `None`).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_updated(&self, event: Option<EventId>, keys: Option<&[&str]>) {
        self.assert_performed(EventOperation::Update, |record| {
            record.concerns(event)
                && keys.is_none_or(|keys| keys.iter().all(|key| record.keys.iter().any(|given| given == key)))
        });
    }

    /// Asserts a transition (named `name`, when given) ran.
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_transitioned(&self, event: Option<EventId>, name: Option<&str>) {
        self.assert_performed(EventOperation::Transition, |record| {
            record.concerns(event) && name.is_none_or(|name| record.transition.as_deref() == Some(name))
        });
    }

    /// Asserts a poster change (a removal or a set, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_poster_changed(&self, event: Option<EventId>, removed: Option<bool>) {
        self.assert_performed(EventOperation::SetPoster, |record| {
            record.concerns(event) && removed.is_none_or(|removed| record.removed == Some(removed))
        });
    }

    /// Asserts a categorization (with `category`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_categorized(&self, event: Option<EventId>, category: Option<&str>) {
        self.assert_performed(EventOperation::Categorize, |record| {
            record.concerns(event) && category.is_none_or(|category| record.tags.iter().any(|tag| tag == category))
        });
    }

    /// Asserts labels were attached (all of `labels`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_labelled(&self, event: Option<EventId>, labels: Option<&[&str]>) {
        self.assert_any(&[EventOperation::AttachLabels, EventOperation::SyncLabels], |record| {
            record.concerns(event)
                && labels.is_none_or(|labels| labels.iter().all(|label| record.tags.iter().any(|tag| tag == label)))
        });
    }

    /// Asserts labels were detached.
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_unlabelled(&self, event: Option<EventId>, labels: Option<&[&str]>) {
        self.assert_performed(EventOperation::DetachLabels, |record| {
            record.concerns(event)
                && labels.is_none_or(|labels| labels.iter().all(|label| record.tags.iter().any(|tag| tag == label)))
        });
    }

    /// Asserts an RSVP (by `attendee`, landing in `status`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_rsvped(&self, event: Option<EventId>, attendee: Option<&ModelRef>, status: Option<RsvpStatus>) {
        self.assert_performed(EventOperation::Rsvp, |record| {
            record.concerns(event)
                && record.about(attendee)
                && status.is_none_or(|status| record.status == Some(status))
        });
    }

    /// Asserts a payment was confirmed (by `reference`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_payment_confirmed(&self, reference: Option<&str>) {
        self.assert_performed(EventOperation::ConfirmPayment, |record| {
            reference.is_none_or(|reference| record.reference.as_deref() == Some(reference))
        });
    }

    /// Asserts someone was promoted from the waitlist.
    ///
    /// # Panics
    ///
    /// When no promotion moved anyone.
    #[track_caller]
    pub fn assert_promoted(&self, event: Option<EventId>) {
        self.assert_performed(EventOperation::PromoteWaitlist, |record| {
            record.concerns(event) && record.changed
        });
    }

    /// Asserts no promotion moved anyone.
    ///
    /// # Panics
    ///
    /// When one did.
    #[track_caller]
    pub fn assert_nothing_promoted(&self) {
        self.assert_none_changed(EventOperation::PromoteWaitlist);
    }

    /// Asserts a check-in (of `attendee`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_checked_in(&self, event: Option<EventId>, attendee: Option<&ModelRef>) {
        self.assert_any(&[EventOperation::CheckIn, EventOperation::ManualCheckIn], |record| {
            record.changed && record.concerns(event) && record.about(attendee)
        });
    }

    /// Asserts a check-in was undone.
    ///
    /// # Panics
    ///
    /// When no undo found a check-in.
    #[track_caller]
    pub fn assert_check_in_undone(&self, event: Option<EventId>) {
        self.assert_performed(EventOperation::UndoCheckIn, |record| {
            record.concerns(event) && record.changed
        });
    }

    /// Asserts no undo found a check-in.
    ///
    /// # Panics
    ///
    /// When one did.
    #[track_caller]
    pub fn assert_no_check_in_undone(&self) {
        self.assert_none_changed(EventOperation::UndoCheckIn);
    }

    /// Asserts an invitation answer (`response`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_invitation_answered(&self, event: Option<EventId>, response: Option<RsvpResponse>) {
        self.assert_performed(EventOperation::RespondToInvitation, |record| {
            record.concerns(event) && response.is_none_or(|response| record.response == Some(response))
        });
    }

    /// Asserts no invitation was answered.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_invitation_answered(&self) {
        self.assert_not_performed(EventOperation::RespondToInvitation);
    }

    /// Asserts an attendee was forgotten (`attendee`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_attendee_forgotten(&self, attendee: Option<&ModelRef>) {
        self.assert_performed(EventOperation::ForgetAttendee, |record| record.about(attendee));
    }

    #[track_caller]
    fn assert_any(&self, operations: &[EventOperation], matches: impl Fn(&RecordedEventOperation) -> bool) {
        let names = operations
            .iter()
            .map(|operation| operation.as_str())
            .collect::<Vec<_>>()
            .join("|");
        let candidates: Vec<_> = self
            .recorded(None)
            .into_iter()
            .filter(|record| {
                record
                    .operation
                    .is_some_and(|operation| operations.contains(&operation))
            })
            .collect();
        assert!(
            !candidates.is_empty(),
            "Expected a [{names}] event operation, but none was recorded."
        );
        assert!(
            candidates.iter().any(matches),
            "A [{names}] event operation was recorded, but none matched."
        );
    }

    #[track_caller]
    fn assert_none_changed(&self, operation: EventOperation) {
        let count = self
            .recorded(Some(operation))
            .iter()
            .filter(|record| record.changed)
            .count();
        assert!(
            count == 0,
            "Expected no [{}] event operation that changed something, but {count} did.",
            operation.as_str()
        );
    }
}

macro_rules! event_assertions {
    ($($operation:ident => $yes:ident, $no:ident;)*) => {
        impl EventsFake {
            $(
                #[doc = concat!("Asserts a `", stringify!($operation), "` of the event (any when `None`).")]
                ///
                /// # Panics
                ///
                /// When none matched.
                #[track_caller]
                pub fn $yes(&self, event: Option<EventId>) {
                    self.assert_performed(EventOperation::$operation, |record| record.concerns(event));
                }

                #[doc = concat!("Asserts no `", stringify!($operation), "` was recorded.")]
                ///
                /// # Panics
                ///
                /// When one was.
                #[track_caller]
                pub fn $no(&self) {
                    self.assert_not_performed(EventOperation::$operation);
                }
            )*
        }
    };
}

event_assertions! {
    Create => assert_created, assert_nothing_created;
    Publish => assert_published, assert_nothing_published;
    Unpublish => assert_unpublished, assert_nothing_unpublished;
    Postpone => assert_postponed, assert_nothing_postponed;
    Reschedule => assert_rescheduled, assert_nothing_rescheduled;
    Cancel => assert_cancelled, assert_nothing_cancelled;
    Complete => assert_completed, assert_nothing_completed;
    Delete => assert_deleted, assert_nothing_deleted;
    Restore => assert_restored, assert_nothing_restored;
    MoveOnline => assert_moved_online, assert_nothing_moved_online;
    TransferOrganizer => assert_transferred, assert_nothing_transferred;
    CreateTier => assert_tier_created, assert_no_tier_created;
    UpdateTier => assert_tier_updated, assert_no_tier_updated;
    DeleteTier => assert_tier_deleted, assert_no_tier_deleted;
    RestoreTier => assert_tier_restored, assert_no_tier_restored;
    ReorderTiers => assert_tiers_reordered, assert_no_tiers_reordered;
    AddAttendee => assert_attendee_added, assert_no_attendee_added;
    RemoveAttendee => assert_attendee_removed, assert_no_attendee_removed;
    ChangeTier => assert_tier_changed, assert_no_tier_changed;
    ChangeGuests => assert_guests_changed, assert_no_guests_changed;
    ConfirmRsvp => assert_rsvp_confirmed, assert_no_rsvp_confirmed;
    ReleaseHold => assert_hold_released, assert_no_hold_released;
    RequestPayment => assert_payment_requested, assert_no_payment_requested;
    RotateCode => assert_code_rotated, assert_no_code_rotated;
    SendInvitation => assert_invited, assert_nothing_invited;
    RevokeInvitation => assert_invitation_revoked, assert_no_invitation_revoked;
}

macro_rules! global_assertions {
    ($($operation:ident => $yes:ident, $no:ident;)*) => {
        impl EventsFake {
            $(
                #[doc = concat!("Asserts a `", stringify!($operation), "` was recorded.")]
                ///
                /// # Panics
                ///
                /// When none was.
                #[track_caller]
                pub fn $yes(&self) {
                    self.assert_performed(EventOperation::$operation, |_| true);
                }

                #[doc = concat!("Asserts no `", stringify!($operation), "` was recorded.")]
                ///
                /// # Panics
                ///
                /// When one was.
                #[track_caller]
                pub fn $no(&self) {
                    self.assert_not_performed(EventOperation::$operation);
                }
            )*
        }
    };
}

global_assertions! {
    Sweep => assert_swept, assert_nothing_swept;
    Repair => assert_repaired, assert_nothing_repaired;
    CreateVenue => assert_venue_created, assert_no_venue_created;
    UpdateVenue => assert_venue_updated, assert_no_venue_updated;
    DeleteVenue => assert_venue_deleted, assert_no_venue_deleted;
    RestoreVenue => assert_venue_restored, assert_no_venue_restored;
    GeocodeVenue => assert_venue_geocoded, assert_no_venue_geocoded;
}

impl EventsFake {
    /// Asserts a co-host was added (`host`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_co_host_added(&self, event: Option<EventId>, host: Option<&ModelRef>) {
        self.assert_performed(EventOperation::AddCoHost, |record| {
            record.changed && record.concerns(event) && record.about(host)
        });
    }

    /// Asserts no co-host was added.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_co_host_added(&self) {
        self.assert_none_changed(EventOperation::AddCoHost);
    }

    /// Asserts a co-host was removed (`host`, when given).
    ///
    /// # Panics
    ///
    /// When none matched.
    #[track_caller]
    pub fn assert_co_host_removed(&self, event: Option<EventId>, host: Option<&ModelRef>) {
        self.assert_performed(EventOperation::RemoveCoHost, |record| {
            record.changed && record.concerns(event) && record.about(host)
        });
    }

    /// Asserts no co-host was removed.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_co_host_removed(&self) {
        self.assert_none_changed(EventOperation::RemoveCoHost);
    }

    /// Asserts no update was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_nothing_updated(&self) {
        self.assert_not_performed(EventOperation::Update);
    }

    /// Asserts no transition was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_nothing_transitioned(&self) {
        self.assert_not_performed(EventOperation::Transition);
    }

    /// Asserts no poster change was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_poster_changed(&self) {
        self.assert_not_performed(EventOperation::SetPoster);
    }

    /// Asserts no categorization was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_nothing_categorized(&self) {
        self.assert_not_performed(EventOperation::Categorize);
    }

    /// Asserts no labels were attached.
    ///
    /// # Panics
    ///
    /// When some were.
    #[track_caller]
    pub fn assert_nothing_labelled(&self) {
        self.assert_not_performed(EventOperation::AttachLabels);
        self.assert_not_performed(EventOperation::SyncLabels);
    }

    /// Asserts no labels were detached.
    ///
    /// # Panics
    ///
    /// When some were.
    #[track_caller]
    pub fn assert_nothing_unlabelled(&self) {
        self.assert_not_performed(EventOperation::DetachLabels);
    }

    /// Asserts no RSVP was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_nothing_rsvped(&self) {
        self.assert_not_performed(EventOperation::Rsvp);
    }

    /// Asserts no payment was confirmed.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_payment_confirmed(&self) {
        self.assert_not_performed(EventOperation::ConfirmPayment);
    }

    /// Asserts nothing was checked in.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_checked_in(&self) {
        self.assert_none_changed(EventOperation::CheckIn);
        self.assert_none_changed(EventOperation::ManualCheckIn);
    }

    /// Asserts no attendee was forgotten.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_no_attendee_forgotten(&self) {
        self.assert_not_performed(EventOperation::ForgetAttendee);
    }
}

/// `Ok` inside a running application; outside one, the API answers
/// [`NoApplication`](package_toolkit_for_rust_laravel::app::NoApplication) instead of panicking.
pub(crate) fn running() -> Result<(), EventsError> {
    Ok(package_toolkit_for_rust_laravel::app::ensure_running("events()")?)
}

/// The installed fake, if any.
async fn installed() -> Option<Arc<EventsFake>> {
    laravel::context::Context::current()?;
    let fake = package_toolkit_for_rust_laravel::app::resolve::<EventsFake>()
        .await
        .ok()?;
    Some(Arc::from(fake))
}

/// Runs an operation and records it on an installed fake once its transaction commits (the PHP
/// `EventsManager::perform`).
pub(crate) async fn perform<T, F>(
    record: RecordedEventOperation,
    describe: impl FnOnce(&T, RecordedEventOperation) -> RecordedEventOperation,
    operation: F,
) -> Result<T, EventsError>
where
    F: Future<Output = Result<T, EventsError>>,
{
    running()?;
    let result = operation.await?;
    if let Some(fake) = installed().await {
        let record = describe(&result, record);
        laravel::db::after_commit(move || async move {
            fake.push(record);
            Ok(())
        })
        .await?;
    }
    Ok(result)
}

/// Records an operation that ran as part of another (a create's co-hosts and tiers), once the
/// transaction commits.
pub(crate) async fn record_now(record: RecordedEventOperation) -> Result<(), EventsError> {
    if let Some(fake) = installed().await {
        laravel::db::after_commit(move || async move {
            fake.push(record);
            Ok(())
        })
        .await?;
    }
    Ok(())
}
