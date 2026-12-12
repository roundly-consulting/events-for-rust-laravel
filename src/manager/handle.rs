//! One event's API (the PHP `EventHandle`, `EventTiers`, `EventAttendees`, `EventWaitlist`,
//! `EventHosts`, `EventInvitations`, `EventLabels` and `PendingRsvp`).

use crate::keys::EventId;
use lifecycle_for_rust_laravel::LifecycleHandle;
use lifecycle_for_rust_laravel::data::{Denial, Payload, TransitionResult};
use media_library_for_rust_laravel::data::FileSource;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use tags_for_rust_laravel::Tag;
use tags_for_rust_laravel::data::{TagChanges, TagInput};

use crate::actions::check_ins::{CheckInAttendee, CheckInByCode, UndoCheckIn};
use crate::actions::events::{
    CancelEvent, CompleteEvent, DeleteEvent, MoveEventOnline, PostponeEvent, PublishEvent, RescheduleEvent,
    RestoreEvent, SetPoster, TransferOrganizer, TransitionEvent, UnpublishEvent, UpdateEvent,
};
use crate::actions::hosts::{AddCoHost, RemoveCoHost};
use crate::actions::invitations::{RevokeInvitation, SendInvitation, SentInvitation};
use crate::actions::rsvps::{
    AddAttendee, ChangeGuests, ChangeTier, ConfirmRsvp, PromoteWaitlist, ReleaseHold, RemoveAttendee, RespondToEvent,
};
use crate::actions::tags::{AttachLabels, CategorizeEvent, DetachLabels, SyncLabels, names};
use crate::actions::tiers::{CreateTier, DeleteTier, ReorderTiers, RestoreTier, UpdateTier};
use crate::data::{CheckInResult, EventCounts, RsvpRequest, TierData, TierRef, UpdateEventData, UpdateTierData, Who};
use crate::enums::{EventOperation, EventPhase, InvitationStatus, RsvpResponse, RsvpStatus};
use crate::error::EventsError;
use crate::fake::{RecordedEventOperation, perform};
use crate::lifecycle::RescheduledThroughEvents;
use crate::models::{AdmissionTier, Event, EventHost, EventInvitation, Rsvp};
use crate::time::WallTime;
use crate::{lifecycle, policy};

/// One event, acted on by someone (the PHP `EventHandle`). Without [`by`](Self::by) or
/// [`as_system`](Self::as_system) nothing is authorized: trusted code.
#[derive(Debug, Clone)]
pub struct EventHandle {
    event: Event,
    actor: Option<ModelRef>,
    system: bool,
    silent: bool,
}

impl EventHandle {
    pub(crate) const fn new(event: Event) -> Self {
        Self {
            event,
            actor: None,
            system: false,
            silent: false,
        }
    }

    /// Acts as `actor`: each call checks the events policy for them.
    #[must_use]
    pub fn by(mut self, actor: Option<&ModelRef>) -> Self {
        self.actor = actor.cloned();
        self.system = false;
        self
    }

    /// Acts as the system: no policy, no lifecycle permissions, recorded as such.
    #[must_use]
    pub fn as_system(mut self) -> Self {
        self.actor = None;
        self.system = true;
        self
    }

    /// Tells no attendee (no notices for this change).
    #[must_use]
    pub const fn silently(mut self) -> Self {
        self.silent = true;
        self
    }

    /// The event as the handle holds it.
    #[must_use]
    pub const fn event(&self) -> &Event {
        &self.event
    }

    /// Who acts.
    #[must_use]
    pub const fn actor(&self) -> Option<&ModelRef> {
        self.actor.as_ref()
    }

    /// Whether the system acts.
    #[must_use]
    pub const fn is_system(&self) -> bool {
        self.system
    }

    /// Whether attendees aren't told.
    #[must_use]
    pub const fn is_silent(&self) -> bool {
        self.silent
    }

    /// Checks `ability` on the event for the actor (nothing for trusted code).
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn authorize(&self, ability: &str) -> Result<(), EventsError> {
        crate::fake::running()?;
        policy::authorize(self.actor.as_ref(), ability, Some(&self.current().await?)).await
    }

    /// The event as stored now: the handle holds a snapshot, and another handle (or request) may
    /// have published, moved or handed it over since. The PHP model is shared and mutated in
    /// place, so its policy always sees the current row; this keeps that.
    async fn current(&self) -> Result<Event, EventsError> {
        Ok(Event::query()
            .find(self.event.id)
            .await?
            .unwrap_or_else(|| self.event.clone()))
    }

    fn record(&self, operation: EventOperation) -> RecordedEventOperation {
        RecordedEventOperation::of(operation)
            .event(self.event.id)
            .actor(self.actor.as_ref())
    }

    async fn refresh(&mut self) -> Result<(), EventsError> {
        if let Some(fresh) = Event::query().find(self.event.id).await? {
            self.event = fresh;
        }
        Ok(())
    }

    /// Changes the event's content, place, schedule and settings.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_event`, `invalid_schedule`, `capacity_below_taken`.
    pub async fn update(&mut self, data: &UpdateEventData) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("update").await?;
        let record = self
            .record(EventOperation::Update)
            .keys(data.given().into_iter().map(str::to_owned).collect());
        self.event = perform(
            record,
            |_: &Event, record| record,
            UpdateEvent.execute(&self.event, data, self.actor.as_ref(), self.silent),
        )
        .await?;
        Ok(self)
    }

    /// Sets the poster from `file`, or from a media-library draft upload `draft`; neither removes it.
    ///
    /// # Errors
    ///
    /// `forbidden`, a media failure.
    pub async fn poster(&mut self, file: Option<FileSource>, draft: Option<&str>) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("update").await?;
        let record = self
            .record(EventOperation::SetPoster)
            .removed(file.is_none() && draft.is_none());
        self.event = perform(
            record,
            |_: &Event, record| record,
            SetPoster.execute(&self.event, file, draft, self.actor.as_ref()),
        )
        .await?;
        Ok(self)
    }

    /// Puts the event in a category (`None` takes it out).
    ///
    /// # Errors
    ///
    /// `forbidden`, a tags failure.
    pub async fn categorize(&mut self, category: Option<TagInput>) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("update").await?;
        let record = self.record(EventOperation::Categorize).tags(names(category.as_slice()));
        perform(
            record,
            |_: &TagChanges, record| record,
            CategorizeEvent.execute(&self.event, category.as_ref(), self.actor.as_ref(), self.silent),
        )
        .await?;
        Ok(self)
    }

    /// The event's labels.
    #[must_use]
    pub const fn labels(&self) -> EventLabels<'_> {
        EventLabels { handle: self }
    }

    /// The event's ticket types.
    #[must_use]
    pub const fn tiers(&self) -> EventTiers<'_> {
        EventTiers { handle: self }
    }

    /// An attendee's answer.
    #[must_use]
    pub fn rsvp(&self, attendee: &ModelRef) -> PendingRsvp<'_> {
        PendingRsvp {
            handle: self,
            attendee: attendee.clone(),
            actor: self.actor.clone(),
        }
    }

    /// The guest list.
    #[must_use]
    pub const fn attendees(&self) -> EventAttendees<'_> {
        EventAttendees { handle: self }
    }

    /// The waitlist.
    #[must_use]
    pub const fn waitlist(&self) -> EventWaitlist<'_> {
        EventWaitlist { handle: self }
    }

    /// The co-hosts.
    #[must_use]
    pub const fn hosts(&self) -> EventHosts<'_> {
        EventHosts { handle: self }
    }

    /// The invitations.
    #[must_use]
    pub const fn invitations(&self) -> EventInvitations<'_> {
        EventInvitations { handle: self }
    }

    /// Checks in the ticket `code` at this event.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_code`, `check_in_refused`, `guest_count_out_of_range`.
    pub async fn check_in(
        &self,
        code: &str,
        guests: Option<i64>,
        ignore_window: bool,
    ) -> Result<CheckInResult, EventsError> {
        crate::fake::running()?;
        self.authorize("check_in").await?;
        perform(
            self.record(EventOperation::CheckIn),
            |result: &CheckInResult, record| record.subject(&result.attendee).changed(result.first_check_in),
            CheckInByCode.execute(code, Some(&self.event), self.actor.as_ref(), guests, ignore_window),
        )
        .await
    }

    /// Hands the event to another organizer; the old one may stay on as a co-host.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_organizer`.
    pub async fn transfer_to(&mut self, organizer: &ModelRef, keep_as_host: bool) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("transfer").await?;
        self.event = perform(
            self.record(EventOperation::TransferOrganizer).subject(organizer),
            |_: &Event, record| record,
            TransferOrganizer.execute(&self.event, organizer, keep_as_host, self.actor.as_ref()),
        )
        .await?;
        Ok(self)
    }

    /// The public counters.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn counts(&self) -> Result<EventCounts, EventsError> {
        crate::fake::running()?;
        self.authorize("view_counts").await?;
        let event = Event::query()
            .find(self.event.id)
            .await?
            .unwrap_or_else(|| self.event.clone());
        Ok(EventCounts {
            going: event.going_count,
            interested: event.interested_count,
            waitlisted: event.waitlist_count,
            seats_left: event.seats_left(),
        })
    }

    async fn moved(
        &mut self,
        operation: EventOperation,
        run: impl Future<Output = Result<TransitionResult, EventsError>>,
    ) -> Result<&mut Self, EventsError> {
        let result = perform(
            self.record(operation),
            |result: &TransitionResult, record| match &result.transition {
                Some(transition) => record.transition(transition),
                None => record,
            },
            run,
        )
        .await;
        self.refresh().await?;
        result.map(|_| self)
    }

    /// Publishes a draft (it goes on sale and pending invitations go out).
    ///
    /// # Errors
    ///
    /// `forbidden`, `transition_denied`.
    pub async fn publish(&mut self) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("publish").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let run = PublishEvent.execute(&event, actor.as_ref(), self.system, None, self.silent);
        self.moved(EventOperation::Publish, run).await
    }

    /// Takes a published event back to draft (only while nobody is attending).
    ///
    /// # Errors
    ///
    /// `forbidden`, `transition_denied`.
    pub async fn unpublish(&mut self) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("unpublish").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let run = UnpublishEvent.execute(&event, actor.as_ref(), self.system, None, self.silent);
        self.moved(EventOperation::Unpublish, run).await
    }

    /// Postpones the event without a new date yet.
    ///
    /// # Errors
    ///
    /// `forbidden`, `transition_denied`.
    pub async fn postpone(&mut self, reason: Option<&str>) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("postpone").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let run = PostponeEvent.execute(&event, actor.as_ref(), self.system, reason, self.silent);
        self.moved(EventOperation::Postpone, run).await
    }

    /// Moves the event to a new start (and end; the duration is kept when `None`), wall-clock
    /// in the event's zone.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_schedule`, `transition_denied`.
    pub async fn reschedule(
        &mut self,
        starts_at: &WallTime,
        ends_at: Option<&WallTime>,
        reason: Option<&str>,
    ) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("reschedule").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        self.event = perform(
            self.record(EventOperation::Reschedule),
            |_: &Event, record| record,
            RescheduleEvent.execute(
                &event,
                starts_at,
                ends_at,
                reason,
                actor.as_ref(),
                self.system,
                self.silent,
            ),
        )
        .await?;
        Ok(self)
    }

    /// Cancels the event; holds are released and attendees told.
    ///
    /// # Errors
    ///
    /// `forbidden`, `transition_denied`.
    pub async fn cancel(&mut self, reason: Option<&str>) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("cancel").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let run = CancelEvent.execute(&event, actor.as_ref(), self.system, reason, self.silent);
        self.moved(EventOperation::Cancel, run).await
    }

    /// Marks the event as held.
    ///
    /// # Errors
    ///
    /// `forbidden`, `transition_denied`.
    pub async fn complete(&mut self) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("complete").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let run = CompleteEvent.execute(&event, actor.as_ref(), self.system, None, self.silent);
        self.moved(EventOperation::Complete, run).await
    }

    /// Moves the event online at `url`, keeping the venue (hybrid) or dropping it.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_event`.
    pub async fn move_online(&mut self, url: &str, keep_venue: bool) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("move_online").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        self.event = perform(
            self.record(EventOperation::MoveOnline),
            |_: &Event, record| record,
            MoveEventOnline.execute(&event, url, keep_venue, actor.as_ref(), self.silent),
        )
        .await?;
        Ok(self)
    }

    /// Applies any lifecycle transition by name (a host's own, too).
    ///
    /// # Errors
    ///
    /// `forbidden`, `unknown_transition`, `transition_denied`, `transition_throttled`.
    pub async fn transition(
        &mut self,
        name: &str,
        reason: Option<&str>,
        payload: Payload,
    ) -> Result<TransitionResult, EventsError> {
        crate::fake::running()?;
        self.authorize("transition").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        let result = perform(
            self.record(EventOperation::Transition).transition(name),
            |_: &TransitionResult, record| record,
            TransitionEvent.execute(&event, name, actor.as_ref(), self.system, reason, payload, self.silent),
        )
        .await;
        self.refresh().await?;
        result
    }

    fn lifecycle(&self) -> LifecycleHandle {
        let handle = LifecycleHandle::new(self.event.reference()).on("status");
        if self.system {
            handle.as_system()
        } else if let Some(actor) = &self.actor {
            handle.by_ref(actor.clone())
        } else {
            handle
        }
    }

    fn only_needs_events_reschedule(denials: &[Denial]) -> bool {
        !denials.is_empty()
            && denials
                .iter()
                .all(|denial| denial.code == RescheduledThroughEvents::CODE)
    }

    /// Whether the actor may apply `transition` now (a reschedule counts: this API moves it).
    ///
    /// # Errors
    ///
    /// A lifecycle failure.
    pub async fn can(&self, transition: &str) -> Result<bool, EventsError> {
        crate::fake::running()?;
        if self.actor.is_some()
            && !policy::allows("transition", self.actor.as_ref(), Some(&self.current().await?)).await?
        {
            return Ok(false);
        }
        let decision = self.lifecycle().check(transition).await.map_err(lifecycle_error)?;
        Ok(decision.allowed || Self::only_needs_events_reschedule(&decision.denials))
    }

    /// The transitions the actor may apply now.
    ///
    /// # Errors
    ///
    /// A lifecycle failure.
    pub async fn allowed_transitions(&self) -> Result<Vec<String>, EventsError> {
        crate::fake::running()?;
        if self.actor.is_some()
            && !policy::allows("transition", self.actor.as_ref(), Some(&self.current().await?)).await?
        {
            return Ok(Vec::new());
        }
        Ok(self
            .lifecycle()
            .allowed_transitions(true)
            .await
            .map_err(lifecycle_error)?
            .into_iter()
            .filter(|transition| transition.allowed || Self::only_needs_events_reschedule(&transition.denials))
            .map(|transition| transition.name)
            .collect())
    }

    /// The event's phase.
    ///
    /// # Errors
    ///
    /// `invalid_event_lifecycle` for a state the lifecycle doesn't map.
    pub fn phase(&self) -> Result<EventPhase, EventsError> {
        lifecycle::phase_of(self.event.status.as_deref())
    }

    /// Moves the event to the trash, or deletes it for good with `force`.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn delete(&mut self, force: bool) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("delete").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        perform(
            self.record(EventOperation::Delete),
            |(): &(), record| record,
            DeleteEvent.execute(&event, actor.as_ref(), force),
        )
        .await?;
        if !force && let Some(fresh) = Event::query().find(self.event.id).await? {
            self.event = fresh;
        }
        Ok(self)
    }

    /// Takes the event out of the trash.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn restore(&mut self) -> Result<&mut Self, EventsError> {
        crate::fake::running()?;
        self.authorize("restore").await?;
        let (event, actor) = (self.event.clone(), self.actor.clone());
        self.event = perform(
            self.record(EventOperation::Restore),
            |_: &Event, record| record,
            RestoreEvent.execute(&event, actor.as_ref()),
        )
        .await?;
        Ok(self)
    }

    /// The event as an iCalendar file, for `viewer` (or the actor).
    ///
    /// # Errors
    ///
    /// `forbidden`, `event_not_found` when `viewer` may not see it.
    pub async fn ics(&self, viewer: Option<&ModelRef>) -> Result<crate::ics::IcsCalendar, EventsError> {
        crate::fake::running()?;
        self.authorize("view").await?;
        if viewer.is_some() && !policy::can_view(&self.event, viewer).await? {
            return Err(EventsError::not_found_event());
        }
        let name = match self.event.slug_text() {
            Some(slug) if self.event.visibility == crate::enums::Visibility::Public && !slug.is_empty() => slug,
            _ => self.event.uuid.to_string(),
        };
        Ok(crate::ics::IcsCalendar {
            content: crate::ics::write(std::slice::from_ref(&self.event), viewer.or(self.actor.as_ref())).await?,
            filename: format!("{name}.ics"),
            inline: false,
        })
    }

    /// The schema.org `Event`, `None` unless public and published.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn json_ld(&self) -> Result<Option<serde_json::Value>, EventsError> {
        crate::fake::running()?;
        crate::json_ld::for_event(&self.event).await
    }
}

fn lifecycle_error(error: lifecycle_for_rust_laravel::LifecycleError) -> EventsError {
    EventsError::lift(laravel::Error::from(error))
}

/// The event's labels (the PHP `EventLabels`).
#[derive(Debug, Clone, Copy)]
pub struct EventLabels<'a> {
    handle: &'a EventHandle,
}

impl EventLabels<'_> {
    async fn write<F>(&self, operation: EventOperation, labels: &[TagInput], run: F) -> Result<TagChanges, EventsError>
    where
        F: Future<Output = Result<TagChanges, EventsError>>,
    {
        self.handle.authorize("update").await?;
        perform(
            self.handle.record(operation).tags(names(labels)),
            |_: &TagChanges, record| record,
            run,
        )
        .await
    }

    /// Adds labels (made in the organizer's scope when new).
    ///
    /// # Errors
    ///
    /// `forbidden`, a tags failure.
    pub async fn attach(&self, labels: &[TagInput]) -> Result<TagChanges, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = AttachLabels.execute(&handle.event, labels, handle.actor.as_ref(), handle.silent);
        self.write(EventOperation::AttachLabels, labels, run).await
    }

    /// Removes labels.
    ///
    /// # Errors
    ///
    /// `forbidden`, a tags failure.
    pub async fn detach(&self, labels: &[TagInput]) -> Result<TagChanges, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = DetachLabels.execute(&handle.event, labels, handle.actor.as_ref(), handle.silent);
        self.write(EventOperation::DetachLabels, labels, run).await
    }

    /// Sets exactly these labels.
    ///
    /// # Errors
    ///
    /// `forbidden`, a tags failure.
    pub async fn sync(&self, labels: &[TagInput]) -> Result<TagChanges, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = SyncLabels.execute(&handle.event, labels, handle.actor.as_ref(), handle.silent);
        self.write(EventOperation::SyncLabels, labels, run).await
    }

    /// The labels.
    ///
    /// # Errors
    ///
    /// A tags failure.
    pub async fn all(&self) -> Result<Vec<Tag>, EventsError> {
        crate::fake::running()?;
        crate::actions::tags::of_type(&self.handle.event, crate::actions::events::LABEL).await
    }
}

/// The event's ticket types (the PHP `EventTiers`).
#[derive(Debug, Clone, Copy)]
pub struct EventTiers<'a> {
    handle: &'a EventHandle,
}

impl EventTiers<'_> {
    /// Adds a ticket type.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_tier`, `tier_key_taken`.
    pub async fn create(&self, data: &TierData) -> Result<AdmissionTier, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_tiers").await?;
        perform(
            handle.record(EventOperation::CreateTier),
            |tier: &AdmissionTier, record| record.tier(tier.id),
            CreateTier.execute(&handle.event, data, handle.actor.as_ref()),
        )
        .await
    }

    /// Changes a ticket type.
    ///
    /// # Errors
    ///
    /// `forbidden`, `tier_not_found`, `invalid_tier`, `tier_key_taken`.
    pub async fn update(&self, tier: impl Into<TierRef>, data: &UpdateTierData) -> Result<AdmissionTier, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_tiers").await?;
        perform(
            handle.record(EventOperation::UpdateTier),
            |tier: &AdmissionTier, record| record.tier(tier.id),
            UpdateTier.execute(&handle.event, &tier.into(), data, handle.actor.as_ref()),
        )
        .await
    }

    /// Moves a ticket type to the trash.
    ///
    /// # Errors
    ///
    /// `forbidden`, `tier_not_found`, `tier_in_use`.
    pub async fn remove(&self, tier: impl Into<TierRef>) -> Result<(), EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_tiers").await?;
        let tier = tier.into();
        let record = match &tier {
            TierRef::Id(id) => handle.record(EventOperation::DeleteTier).tier(*id),
            TierRef::Key(_) => handle.record(EventOperation::DeleteTier),
        };
        perform(
            record,
            |(): &(), record| record,
            DeleteTier.execute(&handle.event, &tier, handle.actor.as_ref()),
        )
        .await
    }

    /// Restores a trashed ticket type.
    ///
    /// # Errors
    ///
    /// `forbidden`, `tier_not_found`.
    pub async fn restore(&self, tier: impl Into<TierRef>) -> Result<AdmissionTier, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_tiers").await?;
        perform(
            handle.record(EventOperation::RestoreTier),
            |tier: &AdmissionTier, record| record.tier(tier.id),
            RestoreTier.execute(&handle.event, &tier.into(), handle.actor.as_ref()),
        )
        .await
    }

    /// Orders the live ticket types.
    ///
    /// # Errors
    ///
    /// `forbidden`, `tier_not_found`, `invalid_tier`.
    pub async fn reorder(&self, order: &[TierRef]) -> Result<(), EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_tiers").await?;
        perform(
            handle.record(EventOperation::ReorderTiers),
            |(): &(), record| record,
            ReorderTiers.execute(&handle.event, order),
        )
        .await
    }

    /// The ticket types in order; hidden ones only for those who manage them (and trusted code).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn all(&self) -> Result<Vec<AdmissionTier>, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let hidden = handle.actor.is_none()
            || policy::allows("manage_tiers", handle.actor.as_ref(), Some(&handle.event)).await?;
        let mut query = AdmissionTier::query()
            .filter(AdmissionTier::event_id.eq(handle.event.id))
            .filter(AdmissionTier::live());
        if !hidden {
            query = query.filter(AdmissionTier::hidden.eq(false));
        }
        Ok(query
            .order_by(AdmissionTier::position.asc())
            .order_by(AdmissionTier::id.asc())
            .get()
            .await?)
    }

    /// The ticket types someone can pick now: visible, on sale, with seats (or a waitlist).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn available(&self) -> Result<Vec<AdmissionTier>, EventsError> {
        crate::fake::running()?;
        let event = &self.handle.event;
        let event_has_seats = event.waitlist || !event.is_full();
        Ok(self
            .all()
            .await?
            .into_iter()
            .filter(|tier| {
                !tier.hidden
                    && tier.is_on_sale()
                    && event_has_seats
                    && (event.waitlist || tier.capacity.is_none_or(|capacity| tier.seats_taken < capacity))
            })
            .collect())
    }
}

/// An attendee's answer about to be given (the PHP `PendingRsvp`).
#[derive(Debug, Clone)]
pub struct PendingRsvp<'a> {
    handle: &'a EventHandle,
    attendee: ModelRef,
    actor: Option<ModelRef>,
}

impl PendingRsvp<'_> {
    /// Answers as `actor` (the attendee themselves, or a manager).
    #[must_use]
    pub fn by(mut self, actor: Option<&ModelRef>) -> Self {
        self.actor = actor.cloned();
        self
    }

    /// Going, on `tier` with `guests`, leaving `note` for the organizer.
    ///
    /// # Errors
    ///
    /// See [`RespondToEvent`].
    pub async fn going(&self, tier: Option<TierRef>, guests: i64, note: Option<&str>) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let mut request = RsvpRequest::new(self.attendee.clone(), RsvpResponse::Going);
        request.tier = tier;
        request.guests = guests;
        request.note = note.map(str::to_owned);
        self.respond(request).await
    }

    /// Interested.
    ///
    /// # Errors
    ///
    /// See [`RespondToEvent`].
    pub async fn interested(&self) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        self.respond(RsvpRequest::new(self.attendee.clone(), RsvpResponse::Interested))
            .await
    }

    /// Not going.
    ///
    /// # Errors
    ///
    /// See [`RespondToEvent`].
    pub async fn not_going(&self) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        self.respond(RsvpRequest::new(self.attendee.clone(), RsvpResponse::NotGoing))
            .await
    }

    async fn respond(&self, mut request: RsvpRequest) -> Result<Rsvp, EventsError> {
        request.actor = self.actor.clone();
        if let Some(actor) = &self.actor {
            let ability = if *actor == self.attendee {
                "rsvp"
            } else {
                "manage_attendees"
            };
            policy::authorize(Some(actor), ability, Some(&self.handle.current().await?)).await?;
        }
        let response = request.response;
        perform(
            RecordedEventOperation::of(EventOperation::Rsvp)
                .event(self.handle.event.id)
                .actor(self.actor.as_ref())
                .subject(&self.attendee)
                .response(response),
            |rsvp: &Rsvp, record| record.status(rsvp.status),
            RespondToEvent.execute(&self.handle.event, &request),
        )
        .await
    }
}

/// The guest list (the PHP `EventAttendees`).
#[derive(Debug, Clone, Copy)]
pub struct EventAttendees<'a> {
    handle: &'a EventHandle,
}

async fn who_ref(event: EventId, who: &Who) -> Option<ModelRef> {
    match who {
        Who::Attendee(attendee) => Some(attendee.clone()),
        Who::Rsvp(id) => crate::seats::rsvp_by_id(event, *id)
            .await
            .ok()
            .flatten()
            .map(|rsvp| rsvp.attendee()),
    }
}

impl EventAttendees<'_> {
    async fn rsvp_op<F>(&self, ability: &str, operation: EventOperation, who: &Who, run: F) -> Result<Rsvp, EventsError>
    where
        F: Future<Output = Result<Rsvp, EventsError>>,
    {
        let handle = self.handle;
        handle.authorize(ability).await?;
        let mut record = handle.record(operation);
        if let Some(subject) = who_ref(handle.event.id, who).await {
            record = record.subject(&subject);
        }
        perform(record, |rsvp: &Rsvp, record| record.status(rsvp.status), run).await
    }

    /// Seats `attendee` as a manager: any ticket type, optionally over capacity.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`AddAttendee`].
    pub async fn add(
        &self,
        attendee: &ModelRef,
        tier: Option<TierRef>,
        guests: i64,
        over_capacity: bool,
    ) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = AddAttendee.execute(
            &handle.event,
            attendee,
            tier.as_ref(),
            guests,
            over_capacity,
            handle.actor.as_ref(),
        );
        self.rsvp_op(
            "manage_attendees",
            EventOperation::AddAttendee,
            &Who::from(attendee),
            run,
        )
        .await
    }

    /// Takes `who` off the event.
    ///
    /// # Errors
    ///
    /// `forbidden`, `rsvp_not_found`.
    pub async fn remove(&self, who: &Who) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = RemoveAttendee.execute(&handle.event, who, handle.actor.as_ref());
        self.rsvp_op("manage_attendees", EventOperation::RemoveAttendee, who, run)
            .await
    }

    /// Moves `who` to another ticket type.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ChangeTier`].
    pub async fn change_tier(&self, who: &Who, tier: impl Into<TierRef>) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let tier = tier.into();
        let run = ChangeTier.execute(&handle.event, who, &tier, handle.actor.as_ref());
        self.rsvp_op("manage_attendees", EventOperation::ChangeTier, who, run)
            .await
    }

    /// Sets `who`'s guests.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ChangeGuests`].
    pub async fn change_guests(&self, who: &Who, guests: i64) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = ChangeGuests.execute(&handle.event, who, guests, handle.actor.as_ref());
        self.rsvp_op("manage_attendees", EventOperation::ChangeGuests, who, run)
            .await
    }

    /// Confirms `who`'s held seat, recording `reference` as paid.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ConfirmRsvp`].
    pub async fn confirm(&self, who: &Who, reference: Option<&str>) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = ConfirmRsvp.execute(&handle.event, who, reference, handle.actor.as_ref());
        self.rsvp_op("manage_attendees", EventOperation::ConfirmRsvp, who, run)
            .await
    }

    /// Gives `who`'s held seat back.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ReleaseHold`].
    pub async fn release(&self, who: &Who) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        let run = ReleaseHold.execute(&handle.event, who, handle.actor.as_ref());
        self.rsvp_op("manage_attendees", EventOperation::ReleaseHold, who, run)
            .await
    }

    /// Checks `who` in by hand.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`CheckInAttendee`].
    pub async fn check_in(&self, who: &Who, guests: Option<i64>) -> Result<CheckInResult, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("check_in").await?;
        perform(
            handle.record(EventOperation::ManualCheckIn),
            |result: &CheckInResult, record| record.subject(&result.attendee).changed(result.first_check_in),
            CheckInAttendee.execute(&handle.event, who, guests, handle.actor.as_ref()),
        )
        .await
    }

    /// Undoes `who`'s check-in.
    ///
    /// # Errors
    ///
    /// `forbidden`, `rsvp_not_found`.
    pub async fn undo_check_in(&self, who: &Who) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("check_in").await?;
        perform(
            handle.record(EventOperation::UndoCheckIn),
            |(rsvp, undone): &(Rsvp, bool), record| record.subject(&rsvp.attendee()).changed(*undone),
            UndoCheckIn.execute(&handle.event, who, handle.actor.as_ref()),
        )
        .await
        .map(|(rsvp, _)| rsvp)
    }

    /// Everyone checked in, in arrival order.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn checked_in(&self) -> Result<Vec<Rsvp>, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("check_in").await?;
        Ok(Rsvp::query()
            .filter(Rsvp::event_id.eq(handle.event.id))
            .filter(Rsvp::status.eq(RsvpStatus::Going))
            .filter(Rsvp::checked_in_at.is_not_null())
            .order_by(Rsvp::checked_in_at.asc())
            .get()
            .await?)
    }

    /// `attendee`'s RSVP (their own needs no permission).
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn find(&self, attendee: &ModelRef) -> Result<Option<Rsvp>, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        if handle.actor.as_ref() != Some(attendee) {
            handle.authorize("manage_attendees").await?;
        }
        crate::seats::rsvp_of(handle.event.id, attendee).await
    }

    async fn with_status(&self, status: RsvpStatus) -> Result<Vec<Rsvp>, EventsError> {
        Ok(Rsvp::query()
            .filter(Rsvp::event_id.eq(self.handle.event.id))
            .filter(Rsvp::status.eq(status))
            .order_by(Rsvp::id.asc())
            .get()
            .await?)
    }

    /// Who is going.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn going(&self) -> Result<Vec<Rsvp>, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("view_attendees").await?;
        self.with_status(RsvpStatus::Going).await
    }

    /// Who is interested.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn interested(&self) -> Result<Vec<Rsvp>, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("view_interested").await?;
        self.with_status(RsvpStatus::Interested).await
    }
}

/// The waitlist (the PHP `EventWaitlist`).
#[derive(Debug, Clone, Copy)]
pub struct EventWaitlist<'a> {
    handle: &'a EventHandle,
}

impl EventWaitlist<'_> {
    /// The waitlist in order.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn all(&self) -> Result<Vec<Rsvp>, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("view_waitlist").await?;
        Ok(Rsvp::query()
            .filter(Rsvp::event_id.eq(self.handle.event.id))
            .filter(Rsvp::status.eq(RsvpStatus::Waitlisted))
            .order_by(Rsvp::waitlisted_at.asc())
            .order_by(Rsvp::id.asc())
            .get()
            .await?)
    }

    /// Promotes up to `limit` into free seats, even with auto-promotion off.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn promote(&self, limit: Option<usize>) -> Result<Vec<Rsvp>, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_attendees").await?;
        perform(
            handle.record(EventOperation::PromoteWaitlist),
            |promoted: &Vec<Rsvp>, record| record.changed(!promoted.is_empty()),
            PromoteWaitlist.execute(&handle.event, limit),
        )
        .await
    }

    /// `attendee`'s place on the waitlist (1-based; their own needs no permission).
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn position(&self, attendee: &ModelRef) -> Result<Option<i64>, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        if handle.actor.as_ref() != Some(attendee) {
            handle.authorize("view_waitlist").await?;
        }
        match crate::seats::rsvp_of(handle.event.id, attendee).await? {
            Some(rsvp) => Ok(rsvp.waitlist_position().await?),
            None => Ok(None),
        }
    }
}

/// The co-hosts (the PHP `EventHosts`).
#[derive(Debug, Clone, Copy)]
pub struct EventHosts<'a> {
    handle: &'a EventHandle,
}

impl EventHosts<'_> {
    /// Adds a co-host.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_organizer`.
    pub async fn add(&self, host: &ModelRef) -> Result<bool, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_hosts").await?;
        perform(
            handle.record(EventOperation::AddCoHost).subject(host),
            |added: &bool, record| record.changed(*added),
            AddCoHost.execute(&handle.event, host, handle.actor.as_ref()),
        )
        .await
    }

    /// Removes a co-host.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn remove(&self, host: &ModelRef) -> Result<bool, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("manage_hosts").await?;
        perform(
            handle.record(EventOperation::RemoveCoHost).subject(host),
            |removed: &bool, record| record.changed(*removed),
            RemoveCoHost.execute(&handle.event, host, handle.actor.as_ref()),
        )
        .await
    }

    /// The co-hosts.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn all(&self) -> Result<Vec<EventHost>, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("view").await?;
        Ok(EventHost::query()
            .filter(EventHost::event_id.eq(self.handle.event.id))
            .order_by(EventHost::id.asc())
            .get()
            .await?)
    }

    /// Whether `host` co-hosts the event.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn has(&self, host: &ModelRef) -> Result<bool, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("view").await?;
        let Ok(id) = crate::hosts::host_key(host) else {
            return Ok(false);
        };
        Ok(EventHost::query()
            .filter(EventHost::event_id.eq(self.handle.event.id))
            .filter(EventHost::host_type.eq(host.kind.clone()))
            .filter(EventHost::host_id.eq(id))
            .exists()
            .await?)
    }
}

/// The invitations (the PHP `EventInvitations`).
#[derive(Debug, Clone, Copy)]
pub struct EventInvitations<'a> {
    handle: &'a EventHandle,
}

impl EventInvitations<'_> {
    /// Invites `invitee` (a draft's invitations go out when it is published).
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_invitation`.
    pub async fn send(&self, invitee: &ModelRef, message: Option<&str>) -> Result<SentInvitation, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("invite").await?;
        perform(
            handle.record(EventOperation::SendInvitation).subject(invitee),
            |_: &SentInvitation, record| record,
            SendInvitation.execute(&handle.event, invitee, message, handle.actor.as_ref()),
        )
        .await
    }

    /// Revokes `invitee`'s invitation.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invitation_not_found`.
    pub async fn revoke(&self, invitee: &ModelRef) -> Result<EventInvitation, EventsError> {
        crate::fake::running()?;
        let handle = self.handle;
        handle.authorize("invite").await?;
        perform(
            handle.record(EventOperation::RevokeInvitation).subject(invitee),
            |_: &EventInvitation, record| record,
            RevokeInvitation.execute(&handle.event, invitee, handle.actor.as_ref()),
        )
        .await
    }

    /// Every invitation.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn all(&self) -> Result<Vec<EventInvitation>, EventsError> {
        crate::fake::running()?;
        self.handle.authorize("invite").await?;
        Ok(EventInvitation::query()
            .filter(EventInvitation::event_id.eq(self.handle.event.id))
            .order_by(EventInvitation::id.asc())
            .get()
            .await?)
    }

    /// The unanswered ones.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn pending(&self) -> Result<Vec<EventInvitation>, EventsError> {
        crate::fake::running()?;
        Ok(self
            .all()
            .await?
            .into_iter()
            .filter(|invitation| invitation.status == InvitationStatus::Pending)
            .collect())
    }
}
