//! Input and output structs (the PHP DTOs). An update struct leaves a field `None` to keep it;
//! a nullable column takes `Some(None)` to clear it (the PHP `NotGiven` default).

use laravel::time::Timestamp;
use media_library_for_rust_laravel::data::FileSource;
use money_for_rust_laravel::Money;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde::Serialize;
use serde_json::Value;
use tags_for_rust_laravel::data::TagInput;

use crate::enums::{AttendanceMode, CheckInMethod, FindingSeverity, GuestList, RsvpResponse, Visibility};
use crate::input::{Address, Localized, PriceInput};
use crate::models::Rsvp;
use crate::time::{ScheduleInput, WallTime};

/// A new event (the PHP `CreateEventData`).
#[derive(Debug, Clone, Default)]
pub struct CreateEventData {
    /// The title (one text or per locale).
    pub title: Localized,
    /// The organizer.
    pub organizer: Option<ModelRef>,
    /// When.
    pub schedule: ScheduleInput,
    /// The description.
    pub description: Option<Localized>,
    /// The venue's key.
    pub venue: Option<i64>,
    /// The join link.
    pub online_url: Option<String>,
    /// How people attend (derived from the venue and link when `None`).
    pub attendance_mode: Option<AttendanceMode>,
    /// Who sees it (the configured default when `None`).
    pub visibility: Option<Visibility>,
    /// The most seats.
    pub capacity: Option<i64>,
    /// Guests per RSVP.
    pub max_guests: Option<i64>,
    /// Whether a full event keeps a waitlist.
    pub waitlist: Option<bool>,
    /// Whether freed seats go to the waitlist on their own.
    pub waitlist_auto_promote: Option<bool>,
    /// When RSVPs open.
    pub rsvp_opens_at: Option<WallTime>,
    /// When RSVPs close.
    pub rsvp_closes_at: Option<WallTime>,
    /// Who sees the guest list.
    pub guest_list: Option<GuestList>,
    /// Whether counts are public.
    pub show_counts: Option<bool>,
    /// Reminder offsets (ISO-8601).
    pub reminders: Option<Vec<String>>,
    /// Manual slugs per locale.
    pub slug: Option<std::collections::BTreeMap<String, String>>,
    /// Co-hosts.
    pub co_hosts: Vec<ModelRef>,
    /// Ticket types.
    pub tiers: Vec<TierData>,
    /// The poster file.
    pub poster: Option<FileSource>,
    /// A draft upload's token to bind as the poster.
    pub poster_draft: Option<String>,
    /// The category.
    pub category: Option<TagInput>,
    /// Labels.
    pub labels: Vec<TagInput>,
    /// Free host data.
    pub meta: Option<Value>,
    /// Who creates it (checked against the policy; `None` is trusted code).
    pub actor: Option<ModelRef>,
}

impl CreateEventData {
    /// An event titled `title`, organized by `organizer`, on `schedule`.
    #[must_use]
    pub fn new(title: impl Into<Localized>, organizer: ModelRef, schedule: ScheduleInput) -> Self {
        Self {
            title: title.into(),
            organizer: Some(organizer),
            schedule,
            ..Self::default()
        }
    }
}

/// A change to an event (the PHP `UpdateEventData`).
#[derive(Debug, Clone, Default)]
pub struct UpdateEventData {
    /// The title.
    pub title: Option<Localized>,
    /// The description (`Some(None)` clears it).
    pub description: Option<Option<Localized>>,
    /// The start.
    pub starts_at: Option<WallTime>,
    /// The end.
    pub ends_at: Option<WallTime>,
    /// The length instead of an end.
    pub duration: Option<String>,
    /// The first all-day date.
    pub all_day_from: Option<String>,
    /// The last all-day date.
    pub all_day_through: Option<Option<String>>,
    /// When doors open.
    pub doors_open_at: Option<Option<WallTime>>,
    /// The zone.
    pub timezone: Option<String>,
    /// The venue.
    pub venue: Option<Option<i64>>,
    /// The join link.
    pub online_url: Option<Option<String>>,
    /// The attendance mode (`Some(None)` derives it again).
    pub attendance_mode: Option<Option<AttendanceMode>>,
    /// Who sees it.
    pub visibility: Option<Visibility>,
    /// The most seats.
    pub capacity: Option<Option<i64>>,
    /// Guests per RSVP.
    pub max_guests: Option<i64>,
    /// Whether a full event keeps a waitlist.
    pub waitlist: Option<bool>,
    /// Whether freed seats go to the waitlist on their own.
    pub waitlist_auto_promote: Option<bool>,
    /// When RSVPs open.
    pub rsvp_opens_at: Option<Option<WallTime>>,
    /// When RSVPs close.
    pub rsvp_closes_at: Option<Option<WallTime>>,
    /// Who sees the guest list.
    pub guest_list: Option<GuestList>,
    /// Whether counts are public.
    pub show_counts: Option<bool>,
    /// Reminder offsets.
    pub reminders: Option<Option<Vec<String>>>,
    /// Free host data.
    pub meta: Option<Value>,
}

impl UpdateEventData {
    /// Whether the change moves the start (the PHP `movesStart()`).
    #[must_use]
    pub const fn moves_start(&self) -> bool {
        self.starts_at.is_some() || self.all_day_from.is_some()
    }

    /// The keys of the fields it sets, in the PHP property names' snake case.
    #[must_use]
    pub fn given(&self) -> Vec<&'static str> {
        let fields: [(&'static str, bool); 23] = [
            ("title", self.title.is_some()),
            ("description", self.description.is_some()),
            ("starts_at", self.starts_at.is_some()),
            ("ends_at", self.ends_at.is_some()),
            ("duration", self.duration.is_some()),
            ("all_day_from", self.all_day_from.is_some()),
            ("all_day_through", self.all_day_through.is_some()),
            ("doors_open_at", self.doors_open_at.is_some()),
            ("timezone", self.timezone.is_some()),
            ("venue", self.venue.is_some()),
            ("online_url", self.online_url.is_some()),
            ("attendance_mode", self.attendance_mode.is_some()),
            ("visibility", self.visibility.is_some()),
            ("capacity", self.capacity.is_some()),
            ("max_guests", self.max_guests.is_some()),
            ("waitlist", self.waitlist.is_some()),
            ("waitlist_auto_promote", self.waitlist_auto_promote.is_some()),
            ("rsvp_opens_at", self.rsvp_opens_at.is_some()),
            ("rsvp_closes_at", self.rsvp_closes_at.is_some()),
            ("guest_list", self.guest_list.is_some()),
            ("show_counts", self.show_counts.is_some()),
            ("reminders", self.reminders.is_some()),
            ("meta", self.meta.is_some()),
        ];
        fields
            .into_iter()
            .filter(|(_, given)| *given)
            .map(|(key, _)| key)
            .collect()
    }
}

/// A new ticket type (the PHP `TierData`).
#[derive(Debug, Clone, Default)]
pub struct TierData {
    /// The name.
    pub name: Localized,
    /// The key (from the name when `None`).
    pub key: Option<String>,
    /// The price (free when `None` or zero).
    pub price: Option<PriceInput>,
    /// The most seats.
    pub capacity: Option<i64>,
    /// When the sale starts.
    pub sale_starts_at: Option<WallTime>,
    /// When the sale ends.
    pub sale_ends_at: Option<WallTime>,
    /// The smallest party.
    pub min_party: i64,
    /// The largest party.
    pub max_party: Option<i64>,
    /// Hidden from guests.
    pub hidden: bool,
    /// The order (after the last when `None`).
    pub position: Option<i64>,
    /// The description.
    pub description: Option<Localized>,
}

impl TierData {
    /// A free ticket type named `name`.
    #[must_use]
    pub fn new(name: impl Into<Localized>) -> Self {
        Self {
            name: name.into(),
            min_party: 1,
            ..Self::default()
        }
    }

    /// With a price.
    #[must_use]
    pub fn price(mut self, price: impl Into<PriceInput>) -> Self {
        self.price = Some(price.into());
        self
    }

    /// With a capacity.
    #[must_use]
    pub const fn capacity(mut self, capacity: i64) -> Self {
        self.capacity = Some(capacity);
        self
    }

    /// With a key.
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Hidden.
    #[must_use]
    pub const fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
}

/// A change to a ticket type (the PHP `UpdateTierData`).
#[derive(Debug, Clone, Default)]
pub struct UpdateTierData {
    /// The name.
    pub name: Option<Localized>,
    /// The key.
    pub key: Option<String>,
    /// The price.
    pub price: Option<Option<PriceInput>>,
    /// The most seats.
    pub capacity: Option<Option<i64>>,
    /// When the sale starts.
    pub sale_starts_at: Option<Option<WallTime>>,
    /// When the sale ends.
    pub sale_ends_at: Option<Option<WallTime>>,
    /// The smallest party.
    pub min_party: Option<i64>,
    /// The largest party.
    pub max_party: Option<Option<i64>>,
    /// Hidden from guests.
    pub hidden: Option<bool>,
    /// The description.
    pub description: Option<Option<Localized>>,
    /// The order.
    pub position: Option<i64>,
}

/// A new venue (the PHP `VenueData`).
#[derive(Debug, Clone, Default)]
pub struct VenueData {
    /// The name.
    pub name: Localized,
    /// The address.
    pub address: Address,
    /// The coordinates (`latitude`, `longitude`).
    pub coordinates: Option<(f64, f64)>,
    /// The zone.
    pub timezone: Option<String>,
    /// The most people.
    pub capacity: Option<i64>,
    /// The owner (a shared venue has none).
    pub owner: Option<ModelRef>,
    /// Look the coordinates up from the address.
    pub geocode: bool,
    /// Free host data.
    pub meta: Option<Value>,
    /// Who creates it.
    pub actor: Option<ModelRef>,
}

impl VenueData {
    /// A venue named `name`.
    #[must_use]
    pub fn new(name: impl Into<Localized>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// A change to a venue (the PHP `UpdateVenueData`).
#[derive(Debug, Clone, Default)]
pub struct UpdateVenueData {
    /// The name.
    pub name: Option<Localized>,
    /// The address.
    pub address: Option<Address>,
    /// The coordinates.
    pub coordinates: Option<Option<(f64, f64)>>,
    /// The zone.
    pub timezone: Option<String>,
    /// The most people.
    pub capacity: Option<Option<i64>>,
    /// Free host data.
    pub meta: Option<Value>,
}

/// An RSVP answer (the PHP `RsvpRequest`).
#[derive(Debug, Clone)]
pub struct RsvpRequest {
    /// Who answers.
    pub attendee: ModelRef,
    /// The answer.
    pub response: RsvpResponse,
    /// The ticket type: its key or id.
    pub tier: Option<TierRef>,
    /// Guests beyond the attendee.
    pub guests: i64,
    /// A note for the organizer.
    pub note: Option<String>,
    /// Who acts (the attendee, a manager, or `None` for trusted code).
    pub actor: Option<ModelRef>,
}

impl RsvpRequest {
    /// `attendee` answers `response`.
    #[must_use]
    pub const fn new(attendee: ModelRef, response: RsvpResponse) -> Self {
        Self {
            attendee,
            response,
            tier: None,
            guests: 0,
            note: None,
            actor: None,
        }
    }
}

/// A ticket type by id or key (the PHP `AdmissionTier|int|string`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TierRef {
    /// By id.
    Id(i64),
    /// By key.
    Key(String),
}

impl From<i64> for TierRef {
    fn from(id: i64) -> Self {
        Self::Id(id)
    }
}

impl From<&str> for TierRef {
    fn from(key: &str) -> Self {
        Self::Key(key.to_owned())
    }
}

impl From<String> for TierRef {
    fn from(key: String) -> Self {
        Self::Key(key)
    }
}

impl From<&crate::models::AdmissionTier> for TierRef {
    fn from(tier: &crate::models::AdmissionTier) -> Self {
        Self::Id(tier.id)
    }
}

/// A check-in's outcome (the PHP `CheckInResult`).
#[derive(Debug, Clone)]
pub struct CheckInResult {
    /// The RSVP, as saved.
    pub rsvp: Rsvp,
    /// The attendee.
    pub attendee: ModelRef,
    /// Whether this was the first check-in (a repeat is idempotent).
    pub first_check_in: bool,
    /// How many of the party checked in.
    pub guests: i64,
    /// When.
    pub checked_in_at: Timestamp,
    /// How.
    pub method: CheckInMethod,
}

/// A payment the collector started (the PHP `PaymentRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentRequest {
    /// The collector's reference.
    pub reference: String,
    /// The payment page.
    pub url: Option<String>,
    /// When the payment expires.
    pub expires_at: Option<Timestamp>,
}

/// Public counts (the PHP `EventCounts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EventCounts {
    /// Going, guests included.
    pub going: i64,
    /// Interested.
    pub interested: i64,
    /// Waitlisted, guests included.
    pub waitlisted: i64,
    /// Seats left, or `None` without a capacity.
    pub seats_left: Option<i64>,
}

/// The stored counters, or a recount (the PHP `CounterSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CounterSnapshot {
    /// Seats taken.
    pub seats_taken: i64,
    /// Going.
    pub going_count: i64,
    /// Interested.
    pub interested_count: i64,
    /// Waitlisted.
    pub waitlist_count: i64,
    /// Seats per ticket type id.
    pub tier_seats: std::collections::BTreeMap<i64, i64>,
}

/// Options of a sweep (the PHP `SweepOptions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepOptions {
    /// The most events to sweep.
    pub limit: Option<usize>,
    /// Events per batch.
    pub chunk: usize,
}

impl Default for SweepOptions {
    fn default() -> Self {
        Self {
            limit: None,
            chunk: 100,
        }
    }
}

/// What a sweep did (the PHP `SweepResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct SweepResult {
    /// Events swept.
    pub events: u64,
    /// Holds expired.
    pub expired_holds: u64,
    /// Waitlisted attendees promoted.
    pub promoted: u64,
    /// Reminders sent.
    pub reminders: u64,
    /// People notified.
    pub notified: u64,
}

/// Options of a repair (the PHP `RepairOptions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepairOptions {
    /// Recount the counters.
    pub counts: bool,
    /// Release RSVPs of deleted attendees.
    pub orphans: bool,
    /// Report without writing.
    pub dry_run: bool,
    /// Events per batch.
    pub chunk: usize,
}

impl Default for RepairOptions {
    fn default() -> Self {
        Self {
            counts: true,
            orphans: true,
            dry_run: false,
            chunk: 100,
        }
    }
}

/// What a repair did (the PHP `RepairReport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct RepairReport {
    /// Events checked.
    pub events_checked: u64,
    /// Counters fixed (or that would be).
    pub counters_fixed: u64,
    /// Orphaned RSVPs released (or that would be).
    pub orphans_released: u64,
    /// Whether nothing was written.
    pub dry_run: bool,
}

/// A doctor finding (the PHP `DoctorFinding`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorFinding {
    /// How bad.
    pub severity: FindingSeverity,
    /// The check.
    pub check: String,
    /// What it found.
    pub message: String,
}

/// A feed filter (the PHP `EventFeedQuery`).
#[derive(Debug, Clone, Default)]
pub struct EventFeedQuery {
    /// Only this category (key or slug).
    pub category: Option<String>,
    /// Only this label.
    pub label: Option<String>,
    /// Only this organizer.
    pub organizer: Option<ModelRef>,
    /// Only this venue.
    pub venue: Option<i64>,
    /// The calendar's name.
    pub name: Option<String>,
}

/// A price as money (`Money` → `{minor, decimal, currency}`).
#[must_use]
pub fn money_json(money: &Money) -> Value {
    money.to_json()
}

/// Whose RSVP: an attendee's, or the RSVP with a key (the PHP `Rsvp|Model $who`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// The attendee's RSVP.
    Attendee(ModelRef),
    /// The RSVP with this key.
    Rsvp(i64),
}

impl From<ModelRef> for Who {
    fn from(attendee: ModelRef) -> Self {
        Self::Attendee(attendee)
    }
}

impl From<&ModelRef> for Who {
    fn from(attendee: &ModelRef) -> Self {
        Self::Attendee(attendee.clone())
    }
}

impl From<&Rsvp> for Who {
    fn from(rsvp: &Rsvp) -> Self {
        Self::Rsvp(rsvp.id)
    }
}
