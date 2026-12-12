//! Ticket types (the PHP `Actions/Tiers`).

use crate::keys::EventId;
use laravel::db::col;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::{money_columns, tier_of};
use crate::data::{TierData, TierRef, UpdateTierData};
use crate::enums::RsvpStatus;
use crate::error::EventsError;
use crate::events::{TierCreated, TierDeleted, TierRestored, TierUpdated};
use crate::models::{AdmissionTier, Event, Rsvp};
use crate::seats::{self, SeatBook};
use crate::{input, time};

fn instant(value: Option<&crate::time::WallTime>, zone: &str) -> Result<Option<laravel::time::Timestamp>, EventsError> {
    value.map(|value| time::to_utc(value, zone)).transpose()
}

/// Refuses a key another ticket type of the event (live or trashed) holds.
async fn assert_key_free(event: EventId, key: &str, except: Option<i64>) -> Result<(), EventsError> {
    let mut query = AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event))
        .filter(AdmissionTier::key.eq(key.to_owned()));
    if let Some(except) = except {
        query = query.filter(AdmissionTier::id.ne(except));
    }
    match query.first().await? {
        Some(taken) if taken.trashed() => Err(EventsError::tier_key_taken("tier_key_taken_by_trashed", key)),
        Some(_) => Err(EventsError::tier_key_taken("tier_key_taken", key)),
        None => Ok(()),
    }
}

/// Adds a ticket type (the PHP `CreateTierAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CreateTier;

impl CreateTier {
    /// Adds `data` to the event.
    ///
    /// # Errors
    ///
    /// `invalid_tier` / `tier_key_taken` for bad input, `event_not_found` / `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        data: &TierData,
        actor: Option<&ModelRef>,
    ) -> Result<AdmissionTier, EventsError> {
        let (id, data, actor) = (event.id, data.clone(), actor.cloned());
        seats::transaction(async move || {
            let event = seats::lock_event(id, false).await?;
            Self::create(&event, &data, actor.as_ref()).await
        })
        .await
    }

    /// Inside a transaction that holds the event's lock.
    pub(crate) async fn create(
        event: &Event,
        data: &TierData,
        actor: Option<&ModelRef>,
    ) -> Result<AdmissionTier, EventsError> {
        let name = input::tier_name(&data.name)?;
        let key = input::tier_key(data.key.as_deref(), &name)?;
        assert_key_free(event.id, &key, None).await?;
        input::party_limits(data.min_party, data.max_party)?;
        let sale_starts_at = instant(data.sale_starts_at.as_ref(), &event.timezone)?;
        let sale_ends_at = instant(data.sale_ends_at.as_ref(), &event.timezone)?;
        input::sale_window(sale_starts_at, sale_ends_at)?;
        let price = input::price(data.price.as_ref())?;
        let (price, price_currency) = money_columns("price", price.as_ref())?;
        let position = match data.position {
            Some(position) => input::position(position)?,
            None => {
                AdmissionTier::query()
                    .filter(AdmissionTier::event_id.eq(event.id))
                    .get()
                    .await?
                    .iter()
                    .map(|tier| tier.position)
                    .max()
                    .unwrap_or(0)
                    + 1
            }
        };
        let tier = AdmissionTier::create()
            .event_id(event.id)
            .key(key.clone())
            .name(name)
            .description(input::tier_description(data.description.as_ref()))
            .price(price)
            .price_currency(price_currency)
            .capacity(input::tier_capacity(data.capacity)?)
            .sale_starts_at(sale_starts_at)
            .sale_ends_at(sale_ends_at)
            .min_party(data.min_party)
            .max_party(data.max_party)
            .hidden(data.hidden)
            .position(position)
            .await
            .map_err(|error| {
                if laravel::db::is_unique_violation(&error) {
                    EventsError::tier_key_taken("tier_key_taken", &key)
                } else {
                    EventsError::from(error)
                }
            })?;
        TierCreated {
            tier: tier.clone(),
            actor: actor.cloned(),
        }
        .dispatch()
        .await?;
        Ok(tier)
    }
}

/// Changes a ticket type (the PHP `UpdateTierAction`); more seats promote the waitlist.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateTier;

impl UpdateTier {
    /// Applies the given fields.
    ///
    /// # Errors
    ///
    /// `tier_not_found`, `invalid_tier`, `tier_key_taken`.
    pub async fn execute(
        &self,
        event: &Event,
        tier: &TierRef,
        data: &UpdateTierData,
        actor: Option<&ModelRef>,
    ) -> Result<AdmissionTier, EventsError> {
        let (id, tier, data, actor) = (event.id, tier.clone(), data.clone(), actor.cloned());
        seats::transaction(async move || {
            let event = seats::lock_event(id, false).await?;
            let mut current = tier_of(id, &tier, false).await?;
            let before = current.clone();
            if let Some(name) = &data.name {
                current.name = input::tier_name(name)?;
            }
            if let Some(description) = &data.description {
                current.description = input::tier_description(description.as_ref());
            }
            if let Some(key) = data.key.as_deref().filter(|key| *key != current.key) {
                let key = input::tier_key(Some(key), &current.name)?;
                assert_key_free(id, &key, Some(current.id)).await?;
                current.key = key;
            }
            if let Some(price) = &data.price {
                let money = input::price(price.as_ref())?;
                let (amount, currency) = money_columns("price", money.as_ref())?;
                current.price = amount;
                current.price_currency = currency;
            }
            if let Some(capacity) = data.capacity {
                current.capacity = input::tier_capacity(capacity)?;
            }
            if let Some(starts) = &data.sale_starts_at {
                current.sale_starts_at = instant(starts.as_ref(), &event.timezone)?;
            }
            if let Some(ends) = &data.sale_ends_at {
                current.sale_ends_at = instant(ends.as_ref(), &event.timezone)?;
            }
            input::sale_window(current.sale_starts_at, current.sale_ends_at)?;
            if let Some(min) = data.min_party {
                current.min_party = min;
            }
            if let Some(max) = data.max_party {
                current.max_party = max;
            }
            input::party_limits(current.min_party, current.max_party)?;
            if let Some(hidden) = data.hidden {
                current.hidden = hidden;
            }
            if let Some(position) = data.position {
                current.position = input::position(position)?;
            }
            let mut changed = Vec::new();
            let mut note = |name: &str, differs: bool| {
                if differs {
                    changed.push(name.to_owned());
                }
            };
            note("key", current.key != before.key);
            note("name", current.name != before.name);
            note("description", current.description != before.description);
            note("price", current.price != before.price);
            note("price_currency", current.price_currency != before.price_currency);
            note("capacity", current.capacity != before.capacity);
            note("sale_starts_at", current.sale_starts_at != before.sale_starts_at);
            note("sale_ends_at", current.sale_ends_at != before.sale_ends_at);
            note("min_party", current.min_party != before.min_party);
            note("max_party", current.max_party != before.max_party);
            note("hidden", current.hidden != before.hidden);
            note("position", current.position != before.position);
            if changed.is_empty() {
                return Ok(current);
            }
            let mut saved = before.clone();
            saved
                .update()
                .key(current.key.clone())
                .name(current.name.clone())
                .description(current.description.clone())
                .price(current.price.clone())
                .price_currency(current.price_currency.clone())
                .capacity(current.capacity)
                .sale_starts_at(current.sale_starts_at)
                .sale_ends_at(current.sale_ends_at)
                .min_party(current.min_party)
                .max_party(current.max_party)
                .hidden(current.hidden)
                .position(current.position)
                .await?;
            if changed.iter().any(|field| field == "capacity") {
                let mut book = SeatBook::open(id, false).await?;
                seats::auto_promote(&mut book, None, false).await?;
            }
            TierUpdated {
                tier: saved.clone(),
                changed,
                actor: actor.clone(),
            }
            .dispatch()
            .await?;
            Ok(saved)
        })
        .await
    }
}

/// Moves a ticket type to the trash (the PHP `DeleteTierAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteTier;

impl DeleteTier {
    /// Trashes it.
    ///
    /// # Errors
    ///
    /// `tier_not_found`; `tier_in_use` while a seat or waitlist entry holds it.
    pub async fn execute(&self, event: &Event, tier: &TierRef, actor: Option<&ModelRef>) -> Result<(), EventsError> {
        let (id, tier, actor) = (event.id, tier.clone(), actor.cloned());
        seats::transaction(async move || {
            seats::lock_event(id, false).await?;
            let mut tier = tier_of(id, &tier, false).await?;
            let in_use = Rsvp::query()
                .filter(Rsvp::tier_id.eq(tier.id))
                .filter(col("status").is_in([
                    RsvpStatus::Going.as_str(),
                    RsvpStatus::Held.as_str(),
                    RsvpStatus::Waitlisted.as_str(),
                ]))
                .exists()
                .await?;
            if in_use {
                return Err(EventsError::TierInUse(crate::error::Message::new("tier_in_use")));
            }
            tier.update().deleted_at(Some(time::now())).await?;
            TierDeleted {
                tier,
                actor: actor.clone(),
            }
            .dispatch()
            .await?;
            Ok(())
        })
        .await
    }
}

/// Takes a ticket type out of the trash (the PHP `RestoreTierAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RestoreTier;

impl RestoreTier {
    /// Restores it.
    ///
    /// # Errors
    ///
    /// `tier_not_found`.
    pub async fn execute(
        &self,
        event: &Event,
        tier: &TierRef,
        actor: Option<&ModelRef>,
    ) -> Result<AdmissionTier, EventsError> {
        let (id, tier, actor) = (event.id, tier.clone(), actor.cloned());
        seats::transaction(async move || {
            seats::lock_event(id, false).await?;
            let mut tier = tier_of(id, &tier, true).await?;
            if tier.trashed() {
                tier.update().deleted_at(None::<laravel::time::Timestamp>).await?;
                TierRestored {
                    tier: tier.clone(),
                    actor: actor.clone(),
                }
                .dispatch()
                .await?;
            }
            Ok(tier)
        })
        .await
    }
}

/// Puts the live ticket types in an order (the PHP `ReorderTiersAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ReorderTiers;

impl ReorderTiers {
    /// `order` names every live ticket type once.
    ///
    /// # Errors
    ///
    /// `tier_not_found`; `invalid_tier` when the list isn't exactly the live types.
    pub async fn execute(&self, event: &Event, order: &[TierRef]) -> Result<(), EventsError> {
        let (id, order) = (event.id, order.to_vec());
        seats::transaction(async move || {
            seats::lock_event(id, false).await?;
            let mut ids = Vec::with_capacity(order.len());
            for tier in &order {
                ids.push(tier_of(id, tier, false).await?.id);
            }
            let mut live: Vec<i64> = AdmissionTier::query()
                .filter(AdmissionTier::event_id.eq(id))
                .filter(AdmissionTier::live())
                .get()
                .await?
                .into_iter()
                .map(|tier| tier.id)
                .collect();
            live.sort_unstable();
            let mut given = ids.clone();
            given.sort_unstable();
            if given != live {
                return Err(EventsError::tier("tier_reorder_mismatch"));
            }
            for (position, tier) in (1_i64..).zip(ids) {
                AdmissionTier::query()
                    .filter(AdmissionTier::id.eq(tier))
                    .update()
                    .position(position)
                    .await?;
            }
            Ok(())
        })
        .await
    }
}
