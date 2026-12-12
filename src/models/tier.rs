use laravel::db::{Condition, col};
use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::numeric::Decimal;
use laravel::time::Timestamp;
use money_for_rust_laravel::{Money, MoneyColumns};
use translatable_for_rust_laravel::{TranslatableApi, Translations};

use super::Event;
use crate::time;

/// A ticket type (`event_admission_tiers`): a key, a translated name, an optional price, a
/// capacity with its seat counter, a sale window, party limits and an order. Soft-deleted.
#[model(table = "event_admission_tiers", morph = "event_tier")]
pub struct AdmissionTier {
    /// The key.
    pub id: i64,
    /// The event.
    pub event_id: crate::keys::EventId,
    /// The key within the event (`general`, `vip`).
    pub key: String,
    /// The name per locale.
    pub name: Translations,
    /// The description per locale.
    pub description: Option<Translations>,
    /// The price in minor units (`None` is free).
    pub price: Option<Decimal>,
    /// The price's currency.
    pub price_currency: Option<String>,
    /// The most seats.
    pub capacity: Option<i64>,
    /// Seats taken.
    #[default]
    pub seats_taken: i64,
    /// When the sale starts.
    pub sale_starts_at: Option<Timestamp>,
    /// When the sale ends.
    pub sale_ends_at: Option<Timestamp>,
    /// The smallest party.
    #[default]
    pub min_party: i64,
    /// The largest party.
    pub max_party: Option<i64>,
    /// Hidden from guests (a link or an organizer assigns it).
    #[default]
    pub hidden: bool,
    /// The order.
    #[default]
    pub position: i64,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
    /// The event.
    #[belongs_to]
    #[serde(skip)]
    pub event: BelongsTo<Event>,
}

impl AdmissionTier {
    /// The live rows.
    #[must_use]
    pub fn live() -> Condition {
        col("event_admission_tiers.deleted_at").is_null()
    }

    /// Whether the ticket type is deleted.
    #[must_use]
    pub const fn trashed(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// The price, or `None` when free.
    #[must_use]
    pub fn price_money(&self) -> Option<Money> {
        MoneyColumns::read("price", self.price.as_ref(), self.price_currency.as_deref())
            .ok()
            .flatten()
    }

    /// Whether the ticket type is free.
    #[must_use]
    pub fn is_free(&self) -> bool {
        self.price_money().is_none_or(|price| price.is_zero())
    }

    /// Whether it is on sale now.
    #[must_use]
    pub fn is_on_sale(&self) -> bool {
        let now = time::now();
        self.sale_starts_at.is_none_or(|starts| starts <= now) && self.sale_ends_at.is_none_or(|ends| ends > now)
    }

    /// The seats left, or `None` without a capacity.
    #[must_use]
    pub fn seats_left(&self) -> Option<i64> {
        self.capacity.map(|capacity| (capacity - self.seats_taken).max(0))
    }

    /// The name in the current locale.
    #[must_use]
    pub fn name_text(&self) -> String {
        crate::input::translatable().translate(&self.name).unwrap_or_default()
    }

    /// The description in the current locale.
    #[must_use]
    pub fn description_text(&self) -> Option<String> {
        self.description
            .as_ref()
            .and_then(|description| crate::input::translatable().translate(description))
    }
}

/// The factory of [`AdmissionTier`]: a free ticket type of a new event.
#[factory(AdmissionTier)]
pub struct AdmissionTierFactory;

impl AdmissionTierFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<AdmissionTier> {
        let key: String = fake.unique().slug().chars().take(64).collect();
        let mut name = key.replace('-', " ");
        if let Some(first) = name.get(0..1) {
            name = format!("{}{}", first.to_uppercase(), &name[1..]);
        }
        create!(AdmissionTier {
            event: Event::factory(),
            key: key,
            name: Translations::from_pairs([("en", name)]).unwrap_or_default(),
        })
    }

    /// With the key `key`.
    #[must_use]
    pub fn key(self, key: &str) -> Self {
        let key = key.to_owned();
        self.state(move |tier, _| tier.key(&key))
    }

    /// With a price.
    #[must_use]
    pub fn price(self, price: &Money) -> Self {
        let columns = MoneyColumns::write("price", price).ok();
        self.state(move |tier, _| match &columns {
            Some((amount, currency)) => tier.price(Some(amount.clone())).price_currency(Some(currency.clone())),
            None => tier,
        })
    }

    /// With a capacity.
    #[must_use]
    pub fn capacity(self, capacity: Option<i64>) -> Self {
        self.state(move |tier, _| tier.capacity(capacity))
    }

    /// Hidden.
    #[must_use]
    pub fn hidden(self) -> Self {
        self.state(|tier, _| tier.hidden(true))
    }
}
