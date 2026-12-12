//! Venues, RSVPs and invitations outside one event's handle (the PHP `Accessors`).

use package_toolkit_for_rust_laravel::reference::ModelRef;
use qr_for_rust_laravel::{QrOptions, Svg};

use crate::actions::check_ins::RotateCheckInCode;
use crate::actions::invitations::RespondToInvitation;
use crate::actions::rsvps::{ConfirmPayment, ConfirmRsvp, ReleaseHold, RequestAdmissionPayment};
use crate::actions::venues::{CreateVenue, DeleteVenue, GeocodeVenue, RestoreVenue, UpdateVenue};
use crate::data::{PaymentRequest, UpdateVenueData, VenueData, Who};
use crate::enums::{EventOperation, RsvpResponse};
use crate::error::EventsError;
use crate::fake::{RecordedEventOperation, perform};
use crate::models::{Event, EventInvitation, Rsvp, Venue};
use crate::policy;

/// Venues (the PHP `Events::venues()`).
#[derive(Debug, Clone, Default)]
pub struct Venues {
    actor: Option<ModelRef>,
}

impl Venues {
    pub(crate) const fn new(actor: Option<ModelRef>) -> Self {
        Self { actor }
    }

    /// Acts as `actor`.
    #[must_use]
    pub fn by(mut self, actor: Option<&ModelRef>) -> Self {
        self.actor = actor.cloned();
        self
    }

    fn record(&self, operation: EventOperation) -> RecordedEventOperation {
        RecordedEventOperation::of(operation).actor(self.actor.as_ref())
    }

    /// Creates a venue; a [`by`](Self::by) actor is the data's actor.
    ///
    /// # Errors
    ///
    /// `forbidden` (also for a data actor other than `by`'s), `invalid_venue`.
    pub async fn create(&self, data: &VenueData) -> Result<Venue, EventsError> {
        crate::fake::running()?;
        let mut data = data.clone();
        if let Some(actor) = &self.actor {
            if data.actor.as_ref().is_some_and(|given| given != actor) {
                return Err(EventsError::forbidden());
            }
            data.actor = Some(actor.clone());
        }
        perform(
            RecordedEventOperation::of(EventOperation::CreateVenue).actor(data.actor.as_ref()),
            |venue: &Venue, record| record.venue(venue.id),
            CreateVenue.execute(&data),
        )
        .await
    }

    /// Changes a venue.
    ///
    /// # Errors
    ///
    /// `forbidden`, `invalid_venue`.
    pub async fn update(&self, venue: &Venue, data: &UpdateVenueData) -> Result<Venue, EventsError> {
        crate::fake::running()?;
        perform(
            self.record(EventOperation::UpdateVenue).venue(venue.id),
            |_: &Venue, record| record,
            UpdateVenue.execute(venue, data, self.actor.as_ref()),
        )
        .await
    }

    /// Trashes a venue.
    ///
    /// # Errors
    ///
    /// `forbidden`, `venue_in_use`.
    pub async fn delete(&self, venue: &Venue) -> Result<(), EventsError> {
        crate::fake::running()?;
        perform(
            self.record(EventOperation::DeleteVenue).venue(venue.id),
            |(): &(), record| record,
            DeleteVenue.execute(venue, self.actor.as_ref()),
        )
        .await
    }

    /// Restores a venue.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn restore(&self, venue: &Venue) -> Result<Venue, EventsError> {
        crate::fake::running()?;
        perform(
            self.record(EventOperation::RestoreVenue).venue(venue.id),
            |_: &Venue, record| record,
            RestoreVenue.execute(venue, self.actor.as_ref()),
        )
        .await
    }

    /// Geocodes a venue (again with `force`).
    ///
    /// # Errors
    ///
    /// `forbidden`, a geolocation failure.
    pub async fn geocode(&self, venue: &Venue, force: bool) -> Result<Venue, EventsError> {
        crate::fake::running()?;
        perform(
            self.record(EventOperation::GeocodeVenue).venue(venue.id),
            |_: &Venue, record| record,
            GeocodeVenue.execute(venue, force, self.actor.as_ref()),
        )
        .await
    }

    /// A live venue by id.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn find(&self, id: i64) -> Result<Option<Venue>, EventsError> {
        crate::fake::running()?;
        Ok(Venue::query()
            .filter(Venue::id.eq(id))
            .filter(Venue::live())
            .first()
            .await?)
    }

    /// The live venues `owner` owns.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn owned_by(&self, owner: &ModelRef) -> Result<Vec<Venue>, EventsError> {
        crate::fake::running()?;
        let id = crate::hosts::host_key(owner)?;
        Ok(Venue::query()
            .filter(Venue::live())
            .filter(Venue::owner_type.eq(owner.kind.clone()))
            .filter(Venue::owner_id.eq(id))
            .order_by(Venue::id.asc())
            .get()
            .await?)
    }

    /// The live venues within `km` of a point, nearest first.
    ///
    /// # Errors
    ///
    /// `invalid_venue` for a bad point, a database failure.
    pub async fn near(&self, latitude: f64, longitude: f64, km: f64) -> Result<Vec<Venue>, EventsError> {
        crate::fake::running()?;
        crate::visibility::venues_near(latitude, longitude, km).await
    }
}

/// RSVPs by id, code or payment reference (the PHP `Events::rsvps()`).
#[derive(Debug, Clone, Default)]
pub struct Rsvps {
    actor: Option<ModelRef>,
}

impl Rsvps {
    pub(crate) const fn new(actor: Option<ModelRef>) -> Self {
        Self { actor }
    }

    /// Acts as `actor`.
    #[must_use]
    pub fn by(mut self, actor: Option<&ModelRef>) -> Self {
        self.actor = actor.cloned();
        self
    }

    async fn event_of(rsvp: &Rsvp) -> Result<Event, EventsError> {
        Event::query()
            .find(rsvp.event_id)
            .await?
            .ok_or_else(EventsError::not_found_event)
    }

    fn record(&self, operation: EventOperation, rsvp: &Rsvp) -> RecordedEventOperation {
        RecordedEventOperation::of(operation)
            .event(rsvp.event_id)
            .actor(self.actor.as_ref())
            .subject(&rsvp.attendee())
    }

    /// Confirms the seat a payment reference paid for (the payment provider's webhook).
    ///
    /// # Errors
    ///
    /// See [`ConfirmPayment`].
    pub async fn confirm_payment(&self, reference: &str) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::ConfirmPayment).reference(Some(reference)),
            |rsvp: &Rsvp, record| {
                record
                    .event(rsvp.event_id)
                    .subject(&rsvp.attendee())
                    .status(rsvp.status)
            },
            ConfirmPayment.execute(reference),
        )
        .await
    }

    /// Confirms a held seat.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ConfirmRsvp`].
    pub async fn confirm(&self, rsvp: &Rsvp, reference: Option<&str>) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let event = Self::event_of(rsvp).await?;
        policy::authorize(self.actor.as_ref(), "manage_attendees", Some(&event)).await?;
        perform(
            self.record(EventOperation::ConfirmRsvp, rsvp).reference(reference),
            |rsvp: &Rsvp, record| record.status(rsvp.status),
            ConfirmRsvp.execute(&event, &Who::from(rsvp), reference, self.actor.as_ref()),
        )
        .await
    }

    /// Gives a held seat back.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`ReleaseHold`].
    pub async fn release(&self, rsvp: &Rsvp) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let event = Self::event_of(rsvp).await?;
        policy::authorize(self.actor.as_ref(), "manage_attendees", Some(&event)).await?;
        perform(
            self.record(EventOperation::ReleaseHold, rsvp),
            |rsvp: &Rsvp, record| record.status(rsvp.status),
            ReleaseHold.execute(&event, &Who::from(rsvp), self.actor.as_ref()),
        )
        .await
    }

    /// Issues a new check-in code.
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`RotateCheckInCode`].
    pub async fn rotate_code(&self, rsvp: &Rsvp) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        let event = Self::event_of(rsvp).await?;
        policy::authorize(self.actor.as_ref(), "manage_attendees", Some(&event)).await?;
        perform(
            self.record(EventOperation::RotateCode, rsvp),
            |_: &Rsvp, record| record,
            RotateCheckInCode.execute(rsvp),
        )
        .await
    }

    /// The ticket's QR code (SVG), `None` without a readable code.
    ///
    /// # Errors
    ///
    /// A QR failure.
    pub async fn qr(&self, rsvp: &Rsvp, options: Option<&QrOptions>) -> Result<Option<Svg>, EventsError> {
        crate::fake::running()?;
        crate::urls::check_in_qr(rsvp, options).await
    }

    /// The RSVP a code (or text holding one) belongs to.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn find_by_code(&self, code: &str) -> Result<Option<Rsvp>, EventsError> {
        crate::fake::running()?;
        let codes = crate::seats::codes().await;
        let Some(code) = codes.extract(code) else {
            return Ok(None);
        };
        Ok(Rsvp::query()
            .filter(Rsvp::check_in_code_hash.eq(codes.hash(&code)))
            .first()
            .await?)
    }

    /// Asks the payment collector again for a held seat's payment (the attendee may ask for their
    /// own).
    ///
    /// # Errors
    ///
    /// `forbidden`, see [`RequestAdmissionPayment`].
    pub async fn request_payment(&self, rsvp: &Rsvp) -> Result<Option<PaymentRequest>, EventsError> {
        crate::fake::running()?;
        if let Some(actor) = &self.actor
            && *actor != rsvp.attendee()
        {
            let event = Self::event_of(rsvp).await?;
            policy::authorize(Some(actor), "manage_attendees", Some(&event)).await?;
        }
        perform(
            self.record(EventOperation::RequestPayment, rsvp),
            |_: &Option<PaymentRequest>, record| record,
            RequestAdmissionPayment.execute(rsvp),
        )
        .await
    }
}

/// Invitations by token (the PHP `Events::invitations()`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Invitations {
    system: bool,
}

impl Invitations {
    pub(crate) const fn new(system: bool) -> Self {
        Self { system }
    }

    /// Answers for the invitee without a sign-in check (trusted code, an emailed link).
    #[must_use]
    pub const fn as_system(mut self) -> Self {
        self.system = true;
        self
    }

    /// Accepts the invitation `token` as `response`; `by` must be the invitee unless system.
    ///
    /// # Errors
    ///
    /// See [`RespondToInvitation`].
    pub async fn accept(
        &self,
        token: &str,
        response: RsvpResponse,
        by: Option<&ModelRef>,
    ) -> Result<Rsvp, EventsError> {
        crate::fake::running()?;
        perform(
            RecordedEventOperation::of(EventOperation::RespondToInvitation)
                .actor(by)
                .response(response),
            |rsvp: &Rsvp, record| {
                record
                    .event(rsvp.event_id)
                    .subject(&rsvp.attendee())
                    .status(rsvp.status)
            },
            RespondToInvitation.execute(token, response, by, self.system),
        )
        .await
    }

    /// Declines the invitation `token`.
    ///
    /// # Errors
    ///
    /// See [`RespondToInvitation`].
    pub async fn decline(&self, token: &str, by: Option<&ModelRef>) -> Result<EventInvitation, EventsError> {
        crate::fake::running()?;
        let (invitation, event) = crate::actions::invitations::by_token(token).await?;
        perform(
            RecordedEventOperation::of(EventOperation::RespondToInvitation)
                .event(event.id)
                .actor(by)
                .subject(&invitation.invitee())
                .response(RsvpResponse::NotGoing),
            |rsvp: &Rsvp, record| record.status(rsvp.status),
            RespondToInvitation.execute(token, RsvpResponse::NotGoing, by, self.system),
        )
        .await?;
        Ok(EventInvitation::query()
            .find(invitation.id)
            .await?
            .unwrap_or(invitation))
    }

    /// The invitation a token opens, `None` for an unknown one.
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn find(&self, token: &str) -> Result<Option<EventInvitation>, EventsError> {
        crate::fake::running()?;
        match crate::actions::invitations::by_token(token).await {
            Ok((invitation, _)) => Ok(Some(invitation)),
            Err(EventsError::Framework(error)) => Err(EventsError::Framework(error)),
            Err(_) => Ok(None),
        }
    }
}
