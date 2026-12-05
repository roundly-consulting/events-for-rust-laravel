//! Real-world events for Laravel Rust.
#![cfg_attr(not(test), allow(dead_code))]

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
pub mod ics;
pub mod input;
pub mod json_ld;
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
mod text;
pub mod time;
mod transitions;
mod urls;
pub mod visibility;

pub use config::EventsConfig;
pub use error::EventsError;
pub use fake::{EventsFake, RecordedEventOperation};
pub use hosts::{Attendee, Organizer};
pub use ics::{Feeds, IcsCalendar};
pub use lifecycle::{DefaultEventLifecycle, EventLifecycle};
pub use manager::{
    EventAttendees, EventHandle, EventHosts, EventInvitations, EventLabels, EventTiers, EventWaitlist, EventsManager,
    Invitations, PendingRsvp, Rsvps, Venues, events,
};
pub use notices::{DeliversEventNotices, EventNotice, MailNotices};
pub use payments::{CollectsAdmissionPayment, NoPaymentCollector, RequestAdmissionPaymentJob};
pub use policy::{EventsGate, PolicyGate};
pub use provider::EventsServiceProvider;
pub use urls::{EventUrls, TemplateEventUrls, check_in_qr};

/// The translation namespace: `events::messages.event_not_found`.
pub const NAMESPACE: &str = "events";
