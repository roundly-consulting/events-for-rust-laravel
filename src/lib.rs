//! Real-world events for Laravel Rust: venues, schedules in any time zone, ticket types and
//! prices, RSVPs with capacity and a waitlist that can't oversell, invitations, check-in with
//! QR codes, calendar feeds, JSON-LD and an optional JSON API. The Rust twin of
//! `events-for-laravel`, on the same tables and wire formats.
//!
//! Everything goes through [`events()`]: create an event, then work on it through its handle.
//!
//! ```ignore
//! let event = events().create(&CreateEventData::new("Jazz Night", organizer.clone(),
//!     ScheduleInput::starting("2027-02-12 20:00").lasting("PT3H"))).await?;
//! events().of(&event).by(Some(&organizer)).publish().await?;
//! events().of(&event).rsvp(&guest).by(Some(&guest)).going(None, 0, None).await?;
//! ```
//!
//! Soft deletes and visibility are explicit, never global scopes: filter with
//! [`Event::live`](models::Event::live) and [`visibility`] when you query the models yourself.

pub mod actions;
pub mod codes;
mod commands;
mod config;
pub mod data;
mod doctor;
pub mod enums;
pub mod error;
pub mod events;
mod fake;
mod hosts;
pub mod http;
pub mod ics;
pub mod input;
pub mod json_ld;
mod keys;
pub mod lifecycle;
mod listeners;
mod manager;
pub mod models;
pub mod notices;
mod payments;
pub mod policy;
mod posters;
mod provider;
mod seats;
pub mod testing;
mod text;
pub mod time;
mod transitions;
mod urls;
pub mod visibility;

pub use config::EventsConfig;
/// `label()`, `color()` and `to_options()` on the package's enums.
pub use enums_for_rust_laravel::Helpers;
pub use error::EventsError;
pub use fake::{EventsFake, RecordedEventOperation};
pub use hosts::{Attendee, Organizer};
pub use ics::{Feeds, IcsCalendar};
pub use keys::{EventId, HostKey, host_key_type, primary_key_type};
pub use lifecycle::{DefaultEventLifecycle, EventLifecycle};
pub use manager::{
    EventAttendees, EventHandle, EventHosts, EventInvitations, EventLabels, EventTiers, EventWaitlist, EventsManager,
    Invitations, PendingRsvp, Rsvps, Venues, events,
};
pub use notices::{DeliversEventNotices, EventNotice, MailNotices};
/// For hosts implementing the package's contracts (`Organizer`, `Attendee`, `EventsGate`, …).
pub use package_toolkit_for_rust_laravel::async_trait;
/// The soft-delete declaration every `Organizer` and `Attendee` makes (`impl SoftDeletable for Team {}`).
pub use package_toolkit_for_rust_laravel::database::SoftDeletable;
/// Host references, as the API takes them, and their swappable JSON rendering.
pub use package_toolkit_for_rust_laravel::reference::{DefaultReference, ModelRef, RefKey, RenderReference};
pub use payments::{CollectsAdmissionPayment, NoPaymentCollector, RequestAdmissionPaymentJob};
pub use policy::{EventsGate, PolicyGate};
pub use provider::EventsServiceProvider;
pub use urls::{EventUrls, TemplateEventUrls, check_in_qr};

/// The translation namespace: `events::messages.event_not_found`.
pub const NAMESPACE: &str = "events";
