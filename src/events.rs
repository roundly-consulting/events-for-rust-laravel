//! The package's events, with the PHP twin's names and fields. Like the PHP twin's
//! `ShouldDispatchAfterCommit` events, their listeners run once the transaction commits, and
//! never when it rolls back. Host models are `{type, id}` references.

use laravel::event::Event as Dispatchable;
use laravel::time::Timestamp;
use media_library_for_rust_laravel::Media;
use money_for_rust_laravel::Money;
use package_toolkit_for_rust_laravel::config::Secret;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::enums::RsvpStatus;
use crate::models::{AdmissionTier, Event, EventInvitation, Rsvp, Venue};

/// An attendee checked in.
#[derive(Debug, Clone, Dispatchable)]
pub struct AttendeeCheckedIn {
    /// The check-in.
    pub result: crate::data::CheckInResult,
}

/// An attendee got a seat.
#[derive(Debug, Clone, Dispatchable)]
pub struct AttendeeConfirmed {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// Whether the seat came after the event started (a manager's late add).
    pub late: bool,
}

/// A waitlisted attendee was promoted.
#[derive(Debug, Clone, Dispatchable)]
pub struct AttendeePromoted {
    /// The RSVP.
    pub rsvp: Rsvp,
}

/// An attendee joined the waitlist.
#[derive(Debug, Clone, Dispatchable)]
pub struct AttendeeWaitlisted {
    /// The RSVP.
    pub rsvp: Rsvp,
}

/// A check-in was undone.
#[derive(Debug, Clone, Dispatchable)]
pub struct CheckInUndone {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// Who undid it.
    pub actor: Option<ModelRef>,
}

/// A co-host was added.
#[derive(Debug, Clone, Dispatchable)]
pub struct CoHostAdded {
    /// The event.
    pub event: Event,
    /// The co-host.
    pub host: ModelRef,
    /// Who added it.
    pub actor: Option<ModelRef>,
}

/// A co-host was removed.
#[derive(Debug, Clone, Dispatchable)]
pub struct CoHostRemoved {
    /// The event.
    pub event: Event,
    /// The co-host.
    pub host: ModelRef,
    /// Who removed it.
    pub actor: Option<ModelRef>,
}

/// An event was cancelled.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventCancelled {
    /// The event.
    pub event: Event,
    /// Why.
    pub reason: Option<String>,
    /// Who cancelled it.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
    /// The RSVPs whose payment holds the cancellation released.
    pub released_holds: Vec<i64>,
}

/// An event completed.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventCompleted {
    /// The event.
    pub event: Event,
    /// Who completed it (none: the expiry).
    pub actor: Option<ModelRef>,
}

/// An event was created.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventCreated {
    /// The event.
    pub event: Event,
    /// Who created it.
    pub actor: Option<ModelRef>,
}

/// An event was deleted.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventDeleted {
    /// The event.
    pub event: Event,
    /// Who deleted it.
    pub actor: Option<ModelRef>,
    /// Whether the row is gone.
    pub force: bool,
}

/// An event moved online.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventMovedOnline {
    /// The event.
    pub event: Event,
    /// Who moved it.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
}

/// An event was postponed.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventPostponed {
    /// The event.
    pub event: Event,
    /// Why.
    pub reason: Option<String>,
    /// Who postponed it.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
}

/// An event was published.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventPublished {
    /// The event.
    pub event: Event,
    /// Who published it.
    pub actor: Option<ModelRef>,
}

/// An event moved to a new date.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventRescheduled {
    /// The event.
    pub event: Event,
    /// The start before the move.
    pub previous_starts_at: Timestamp,
    /// Why.
    pub reason: Option<String>,
    /// Who moved it.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
}

/// A deleted event was restored.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventRestored {
    /// The event.
    pub event: Event,
    /// Who restored it.
    pub actor: Option<ModelRef>,
}

/// An event's lifecycle state changed (every transition, expiry and rollback).
#[derive(Debug, Clone, Dispatchable)]
pub struct EventStatusChanged {
    /// The event.
    pub event: Event,
    /// The transition (none for an expiry without one or a rollback).
    pub transition: Option<String>,
    /// The state before.
    pub from: Option<String>,
    /// The state after.
    pub to: String,
    /// Who.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
}

/// An event went back to draft.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventUnpublished {
    /// The event.
    pub event: Event,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// An event's details changed.
#[derive(Debug, Clone, Dispatchable)]
pub struct EventUpdated {
    /// The event.
    pub event: Event,
    /// The columns that changed.
    pub changed: Vec<String>,
    /// Who.
    pub actor: Option<ModelRef>,
    /// Attendees aren't told.
    pub silent: bool,
}

/// An invitation was accepted.
#[derive(Debug, Clone, Dispatchable)]
pub struct InvitationAccepted {
    /// The invitation.
    pub invitation: EventInvitation,
    /// The RSVP it made.
    pub rsvp: Rsvp,
}

/// An invitation was declined.
#[derive(Debug, Clone, Dispatchable)]
pub struct InvitationDeclined {
    /// The invitation.
    pub invitation: EventInvitation,
}

/// An invitation was revoked.
#[derive(Debug, Clone, Dispatchable)]
pub struct InvitationRevoked {
    /// The invitation.
    pub invitation: EventInvitation,
    /// Who revoked it.
    pub actor: Option<ModelRef>,
}

/// An event moved to another organizer.
#[derive(Debug, Clone, Dispatchable)]
pub struct OrganizerTransferred {
    /// The event.
    pub event: Event,
    /// The organizer before.
    pub from: ModelRef,
    /// The organizer now.
    pub to: ModelRef,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// An event's poster was set or removed.
#[derive(Debug, Clone, Dispatchable)]
pub struct PosterChanged {
    /// The event.
    pub event: Event,
    /// The poster now.
    pub poster: Option<Media>,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A reminder went out.
#[derive(Debug, Clone, Dispatchable)]
pub struct RemindersDispatched {
    /// The event.
    pub event: Event,
    /// The ISO-8601 offset.
    pub offset: String,
    /// How many people it reached.
    pub recipients: i64,
}

/// Someone with a seat gave it up.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpCancelled {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// Whether the seat was paid (a refund may be due).
    pub was_paid: bool,
}

/// An RSVP's status changed.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpChanged {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// The status before (none: new).
    pub from: Option<RsvpStatus>,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// Seats are held for a payment.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpHeld {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// The amount due.
    pub amount: Money,
    /// The collector's request, when it made one.
    pub payment_request: Option<crate::data::PaymentRequest>,
}

/// A payment hold expired.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpHoldExpired {
    /// The RSVP.
    pub rsvp: Rsvp,
}

/// A payment request came back for a hold that had already changed.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpPaymentRequestDiscarded {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// The request.
    pub payment_request: crate::data::PaymentRequest,
}

/// The payment collector failed.
#[derive(Debug, Clone, Dispatchable)]
pub struct RsvpPaymentRequestFailed {
    /// The RSVP.
    pub rsvp: Rsvp,
    /// The collector's error.
    pub error: String,
}

/// A ticket type was created.
#[derive(Debug, Clone, Dispatchable)]
pub struct TierCreated {
    /// The ticket type.
    pub tier: AdmissionTier,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A ticket type was deleted.
#[derive(Debug, Clone, Dispatchable)]
pub struct TierDeleted {
    /// The ticket type.
    pub tier: AdmissionTier,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A ticket type was restored.
#[derive(Debug, Clone, Dispatchable)]
pub struct TierRestored {
    /// The ticket type.
    pub tier: AdmissionTier,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A ticket type changed.
#[derive(Debug, Clone, Dispatchable)]
pub struct TierUpdated {
    /// The ticket type.
    pub tier: AdmissionTier,
    /// The columns that changed.
    pub changed: Vec<String>,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A venue was created.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueCreated {
    /// The venue.
    pub venue: Venue,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A venue was deleted.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueDeleted {
    /// The venue.
    pub venue: Venue,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A venue's coordinates came from the geocoder.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueGeocoded {
    /// The venue.
    pub venue: Venue,
}

/// The geocoder found no coordinates for a venue.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueGeocodingFailed {
    /// The venue.
    pub venue: Venue,
}

/// A venue was restored.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueRestored {
    /// The venue.
    pub venue: Venue,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// A venue changed.
#[derive(Debug, Clone, Dispatchable)]
pub struct VenueUpdated {
    /// The venue.
    pub venue: Venue,
    /// The columns that changed.
    pub changed: Vec<String>,
    /// Who.
    pub actor: Option<ModelRef>,
}

/// An invitation was sent.
#[derive(Debug, Clone, Dispatchable)]
pub struct InvitationSent {
    /// The invitation.
    pub invitation: EventInvitation,
    /// The bearer token (redacted in debug output).
    pub token: Secret,
    /// The organizer's message.
    pub message: Option<String>,
}
