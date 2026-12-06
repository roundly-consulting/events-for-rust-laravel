//! The public API (the PHP `EventsManager` + `Events` facade): one entry, [`events()`](crate::events()),
//! with handles for one event ([`EventHandle`]) and accessors for venues, RSVPs and invitations.
//!
//! Every operation authorizes like the PHP handle does, runs its action, and is recorded on an
//! installed [`EventsFake`](crate::EventsFake).

mod accessors;
mod handle;

pub use accessors::{Invitations, Rsvps, Venues};
pub use handle::{
    EventAttendees, EventHandle, EventHosts, EventInvitations, EventLabels, EventTiers, EventWaitlist, PendingRsvp,
};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use tags_for_rust_laravel::TypeTags;

use crate::actions::check_ins::CheckInByCode;
use crate::actions::events::CreateEvent;
use crate::actions::events::{CATEGORY, LABEL};
use crate::actions::maintenance::{RepairEvents, SweepEvents};
use crate::data::{CheckInResult, CreateEventData, RepairOptions, RepairReport, SweepOptions, SweepResult};
use crate::enums::EventOperation;
use crate::error::EventsError;
use crate::fake::{RecordedEventOperation, perform};
use crate::models::Event;

/// The events API. Get it with [`events()`](crate::events()); it holds no state, so copies are free.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventsManager;

/// The events API (the PHP `Events` facade).
#[must_use]
pub const fn events() -> EventsManager {
    EventsManager
}

impl EventsManager {
    /// Creates an event as a draft (the PHP `Events::create`), with its co-hosts, ticket types,
    /// poster, category and labels.
    ///
    /// # Errors
    ///
    /// `invalid_schedule`, `invalid_event`, `invalid_tier`, `forbidden`, a tags or media failure.
    pub async fn create(&self, data: &CreateEventData) -> Result<Event, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::Create).actor(data.actor.as_ref()),
            |event: &Event, record| record.event(event.id),
            CreateEvent.execute(data),
        )
        .await
    }

    /// The event with `uuid` (trashed ones excluded), `None` for anything that isn't a UUID.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn find(&self, uuid: &str) -> Result<Option<Event>, EventsError> {
        crate::fake::running()?;
        if !crate::input::is_uuid(uuid) {
            return Ok(None);
        }
        Ok(Event::query()
            .filter(
                Event::uuid.eq(uuid
                    .parse::<laravel::str::Uuid>()
                    .map_err(|_| EventsError::not_found_event())?),
            )
            .filter(Event::live())
            .first()
            .await?)
    }

    /// The event with `uuid`.
    ///
    /// # Errors
    ///
    /// `event_not_found`.
    pub async fn find_or_fail(&self, uuid: &str) -> Result<Event, EventsError> {
        crate::fake::running()?;
        self.find(uuid).await?.ok_or_else(EventsError::not_found_event)
    }

    /// The event with `slug` in any locale, when `viewer` may find it without a link (public,
    /// published; or theirs).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn find_by_slug(&self, slug: &str, viewer: Option<&ModelRef>) -> Result<Option<Event>, EventsError> {
        crate::fake::running()?;
        let Some(event) = crate::visibility::find_by_slug(slug).await? else {
            return Ok(None);
        };
        Ok(crate::policy::can_view_without_link(&event, viewer)
            .await?
            .then_some(event))
    }

    /// A handle on `event` (the PHP `Events::for`).
    #[must_use]
    pub fn of(&self, event: &Event) -> EventHandle {
        EventHandle::new(event.clone())
    }

    /// A handle on the event with `uuid`.
    ///
    /// # Errors
    ///
    /// `event_not_found`.
    pub async fn of_uuid(&self, uuid: &str) -> Result<EventHandle, EventsError> {
        crate::fake::running()?;
        Ok(EventHandle::new(self.find_or_fail(uuid).await?))
    }

    /// The listing a viewer browses: visible to them, listed, published, upcoming first (the PHP
    /// `Events::browse()`).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn browse(&self, viewer: Option<&ModelRef>) -> Result<Vec<Event>, EventsError> {
        crate::fake::running()?;
        crate::visibility::browse(viewer, &crate::visibility::Filters::default()).await
    }

    /// Every event `viewer` may see (the PHP `Events::visibleTo()`).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn visible_to(&self, viewer: Option<&ModelRef>) -> Result<Vec<Event>, EventsError> {
        crate::fake::running()?;
        crate::visibility::visible_to(viewer).await
    }

    /// Venues.
    #[must_use]
    pub const fn venues(&self) -> Venues {
        Venues::new(None)
    }

    /// The `events:category` tag type.
    ///
    /// # Errors
    ///
    /// A tags failure.
    pub async fn categories(&self) -> Result<TypeTags, EventsError> {
        crate::fake::running()?;
        type_tags(CATEGORY).await
    }

    /// The `events:label` tag type.
    ///
    /// # Errors
    ///
    /// A tags failure.
    pub async fn labels(&self) -> Result<TypeTags, EventsError> {
        crate::fake::running()?;
        type_tags(LABEL).await
    }

    /// RSVPs by id, code or payment reference.
    #[must_use]
    pub const fn rsvps(&self) -> Rsvps {
        Rsvps::new(None)
    }

    /// Invitations by token.
    #[must_use]
    pub const fn invitations(&self) -> Invitations {
        Invitations::new(false)
    }

    /// Checks in a ticket at whichever event it belongs to; `by` must be allowed to check in
    /// there. A code it may not see reads as unknown.
    ///
    /// # Errors
    ///
    /// `invalid_code`, `check_in_refused`, `guest_count_out_of_range`.
    pub async fn check_in(
        &self,
        code: &str,
        by: &ModelRef,
        guests: Option<i64>,
        ignore_window: bool,
    ) -> Result<CheckInResult, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::CheckIn).actor(Some(by)),
            |result: &CheckInResult, record| {
                record
                    .event(result.rsvp.event_id)
                    .subject(&result.attendee)
                    .changed(result.first_check_in)
            },
            CheckInByCode.execute(code, None, Some(by), guests, ignore_window),
        )
        .await
    }

    /// An iCalendar file of the events `viewer` may see.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn ics(
        &self,
        events: &[Event],
        viewer: Option<&ModelRef>,
    ) -> Result<crate::ics::IcsCalendar, EventsError> {
        crate::fake::running()?;
        let mut visible = Vec::new();
        for event in events {
            if crate::policy::can_view(event, viewer).await? {
                visible.push(event.clone());
            }
        }
        Ok(crate::ics::IcsCalendar {
            content: crate::ics::write(&visible, viewer).await?,
            filename: "events.ics".to_owned(),
            inline: false,
        })
    }

    /// The public calendar feeds.
    #[must_use]
    pub const fn feeds(&self) -> crate::ics::Feeds {
        crate::ics::Feeds
    }

    /// The schema.org `Event` of a public, published event; `None` otherwise.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn json_ld(&self, event: &Event) -> Result<Option<serde_json::Value>, EventsError> {
        crate::fake::running()?;
        crate::json_ld::for_event(event).await
    }

    /// Expires lapsed holds, promotes the waitlist and sends due reminders (`events:sweep`).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn sweep(&self, options: SweepOptions) -> Result<SweepResult, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::Sweep),
            |result: &SweepResult, record| record.changed(*result != SweepResult::default()),
            SweepEvents.execute(options),
        )
        .await
    }

    /// Recounts the counters and releases deleted attendees' RSVPs (`events:repair`).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn repair(&self, options: RepairOptions) -> Result<RepairReport, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::Repair),
            |report: &RepairReport, record| record.changed(report.counters_fixed > 0 || report.orphans_released > 0),
            RepairEvents.execute(options),
        )
        .await
    }

    /// Releases every RSVP of an attendee that is going away (run when a registered attendee
    /// model is deleted). Returns how many.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn forget_attendee(&self, attendee: &ModelRef) -> Result<usize, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::ForgetAttendee).subject(attendee),
            |count: &usize, record| record.changed(*count > 0),
            crate::actions::rsvps::release_attendee(attendee),
        )
        .await
    }
}

async fn type_tags(name: &str) -> Result<TypeTags, EventsError> {
    tags_for_rust_laravel::tags()
        .await
        .map_err(crate::actions::tags::tag_error)?
        .tag_type(name)
        .map_err(crate::actions::tags::tag_error)
}
