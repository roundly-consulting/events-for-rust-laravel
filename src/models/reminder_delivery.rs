use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::{SignedDuration, Timestamp};

use super::Event;
use crate::time;

/// A sent reminder (`event_reminder_deliveries`): the claim that keeps a reminder of an offset
/// and start from going out twice.
#[model(table = "event_reminder_deliveries", morph = "event_reminder_delivery")]
pub struct ReminderDelivery {
    /// The key.
    pub id: i64,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The ISO-8601 offset.
    pub offset: String,
    /// The start the reminder was for.
    pub starts_at: Timestamp,
    /// When it went out.
    pub dispatched_at: Option<Timestamp>,
    /// How many people it reached.
    #[default]
    pub recipients: i64,
    /// The event.
    #[belongs_to]
    #[serde(skip)]
    pub event: BelongsTo<Event>,
}

/// The factory of [`ReminderDelivery`]: a `P1D` reminder sent now for a start tomorrow.
#[factory(ReminderDelivery)]
pub struct ReminderDeliveryFactory;

impl ReminderDeliveryFactory {
    fn definition(_fake: &mut Faker) -> impl IntoCreate<ReminderDelivery> {
        let now = time::now();
        create!(ReminderDelivery {
            event: Event::factory(),
            offset: "P1D",
            starts_at: now.checked_add(SignedDuration::from_hours(24)).unwrap_or(now),
            dispatched_at: Some(now),
        })
    }
}
