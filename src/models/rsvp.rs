use laravel::crypt::Encrypted;
use laravel::db::col;
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::numeric::Decimal;
use laravel::time::Timestamp;
use money_for_rust_laravel::{Money, MoneyColumns};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;

use super::Event;
use crate::enums::{CheckInMethod, RsvpStatus};
use crate::time;

/// An RSVP (`event_rsvps`): one per attendee and event, with its status, ticket type and party,
/// the waitlist order, a payment hold, the encrypted check-in code and who checked in, added or
/// removed the attendee.
#[model(table = "event_rsvps", morph = "event_rsvp")]
pub struct Rsvp {
    /// The key.
    pub id: i64,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The attendee's morph alias.
    #[serde(skip)]
    pub attendee_type: String,
    /// The attendee's key.
    pub attendee_id: crate::keys::HostKey,
    /// The ticket type.
    pub tier_id: Option<i64>,
    /// The state.
    pub status: RsvpStatus,
    /// Guests beyond the attendee.
    #[default]
    pub guests: i64,
    /// A note for the organizer.
    pub note: Option<String>,
    /// When the attendee joined the waitlist (the queue order).
    pub waitlisted_at: Option<Timestamp>,
    /// Until when the seats are held for a payment.
    pub held_until: Option<Timestamp>,
    /// The hold's key (the payment idempotency key's base).
    pub hold_key: Option<String>,
    /// The payment reference the collector returned.
    pub payment_reference: Option<String>,
    /// The payment page.
    #[serde(skip)]
    pub payment_url: Option<String>,
    /// The amount due in minor units.
    pub amount: Option<Decimal>,
    /// The amount's currency.
    pub amount_currency: Option<String>,
    /// When the seat was confirmed.
    pub confirmed_at: Option<Timestamp>,
    /// When the attendee last answered.
    pub responded_at: Option<Timestamp>,
    /// The check-in code, encrypted at rest.
    #[serde(skip)]
    pub check_in_code: Option<Encrypted<String>>,
    /// The code's lookup hash.
    #[serde(skip)]
    pub check_in_code_hash: Option<String>,
    /// When the attendee checked in.
    pub checked_in_at: Option<Timestamp>,
    /// How many of the party checked in.
    pub checked_in_guests: Option<i64>,
    /// How.
    pub check_in_method: Option<CheckInMethod>,
    /// Who checked the attendee in (alias).
    #[serde(skip)]
    pub checked_in_by_type: Option<String>,
    /// Who checked the attendee in (key).
    pub checked_in_by_id: Option<crate::keys::HostKey>,
    /// Who added the attendee (alias).
    #[serde(skip)]
    pub added_by_type: Option<String>,
    /// Who added the attendee (key).
    pub added_by_id: Option<crate::keys::HostKey>,
    /// Who removed the attendee (alias).
    #[serde(skip)]
    pub removed_by_type: Option<String>,
    /// Who removed the attendee (key).
    pub removed_by_id: Option<crate::keys::HostKey>,
    /// Free host data.
    #[serde(skip)]
    pub meta: Option<Value>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// The event.
    #[belongs_to]
    #[serde(skip)]
    pub event: BelongsTo<Event>,
}

fn reference(kind: Option<&String>, id: Option<crate::keys::HostKey>) -> Option<ModelRef> {
    match (kind, id) {
        (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::keys::host_ref(&id))),
        _ => None,
    }
}

impl Rsvp {
    /// The attendee.
    #[must_use]
    pub fn attendee(&self) -> ModelRef {
        ModelRef::new(self.attendee_type.clone(), crate::keys::host_ref(&self.attendee_id))
    }

    /// Who checked the attendee in.
    #[must_use]
    pub fn checked_in_by(&self) -> Option<ModelRef> {
        reference(self.checked_in_by_type.as_ref(), self.checked_in_by_id)
    }

    /// Who added the attendee.
    #[must_use]
    pub fn added_by(&self) -> Option<ModelRef> {
        reference(self.added_by_type.as_ref(), self.added_by_id)
    }

    /// Who removed the attendee.
    #[must_use]
    pub fn removed_by(&self) -> Option<ModelRef> {
        reference(self.removed_by_type.as_ref(), self.removed_by_id)
    }

    /// Going.
    #[must_use]
    pub fn is_going(&self) -> bool {
        self.status == RsvpStatus::Going
    }

    /// Seats held for a payment.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.status == RsvpStatus::Held
    }

    /// On the waitlist.
    #[must_use]
    pub fn is_waitlisted(&self) -> bool {
        self.status == RsvpStatus::Waitlisted
    }

    /// Interested.
    #[must_use]
    pub fn is_interested(&self) -> bool {
        self.status == RsvpStatus::Interested
    }

    /// Checked in.
    #[must_use]
    pub const fn is_checked_in(&self) -> bool {
        self.checked_in_at.is_some()
    }

    /// The attendee and the guests.
    #[must_use]
    pub const fn party_size(&self) -> i64 {
        1 + self.guests
    }

    /// The amount due.
    #[must_use]
    pub fn amount_money(&self) -> Option<Money> {
        MoneyColumns::read("amount", self.amount.as_ref(), self.amount_currency.as_deref())
            .ok()
            .flatten()
    }

    /// The payment idempotency key of the current hold (`ev-hold-<key>`).
    #[must_use]
    pub fn payment_idempotency_key(&self) -> Option<String> {
        self.hold_key.as_ref().map(|key| format!("ev-hold-{key}"))
    }

    /// The check-in code (decrypted).
    #[must_use]
    pub fn check_in_code_text(&self) -> Option<String> {
        self.check_in_code.as_ref().map(|code| code.as_str().to_owned())
    }

    /// The position on the waitlist, from 1 (the PHP `waitlistPosition()`).
    ///
    /// # Errors
    ///
    /// On a database failure.
    pub async fn waitlist_position(&self) -> laravel::Result<Option<i64>> {
        let Some(waitlisted_at) = self.waitlisted_at.filter(|_| self.is_waitlisted()) else {
            return Ok(None);
        };
        let ahead = Rsvp::query()
            .filter(Rsvp::event_id.eq(self.event_id))
            .filter(Rsvp::status.eq(RsvpStatus::Waitlisted))
            .filter(
                col("waitlisted_at").lt(waitlisted_at)
                    | (col("waitlisted_at").eq(waitlisted_at) & col("id").lt(self.id)),
            )
            .count()
            .await?;
        Ok(Some(i64::try_from(ahead).unwrap_or(i64::MAX) + 1))
    }
}

/// The factory of [`Rsvp`]: an interested RSVP of a new event. Give it an attendee with
/// [`by`](RsvpFactory::by) (the default reference is `user` #0).
#[factory(Rsvp)]
pub struct RsvpFactory;

impl RsvpFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<Rsvp> {
        create!(Rsvp {
            event: Event::factory(),
            attendee_type: "user",
            attendee_id: crate::keys::placeholder_host(),
            status: RsvpStatus::Interested,
            responded_at: Some(time::now()),
        })
    }

    /// By `attendee`.
    #[must_use]
    pub fn by(self, attendee: &ModelRef) -> Self {
        let kind = attendee.kind.clone();
        let id = crate::keys::host(&attendee.id).unwrap_or_else(crate::keys::placeholder_host);
        self.state(move |rsvp, _| rsvp.attendee_type(&kind).attendee_id(id))
    }

    /// With the status `status`.
    #[must_use]
    pub fn status(self, status: RsvpStatus) -> Self {
        self.state(move |rsvp, _| rsvp.status(status))
    }
}
