//! The use cases, one struct per PHP action, grouped as the PHP `Actions/*` folders are. Reach
//! them through [`events()`](crate::events()) (the manager authorizes and records them); call one
//! directly to skip both.

pub mod check_ins;
pub mod events;
pub mod hosts;
pub mod invitations;
pub mod maintenance;
pub mod rsvps;
pub mod tags;
pub mod tiers;
pub mod venues;

use crate::keys::EventId;
use laravel::numeric::Decimal;
use money_for_rust_laravel::{Money, MoneyColumns};
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::data::TierRef;
use crate::error::EventsError;
use crate::hosts::host_key;
use crate::models::AdmissionTier;

/// The `{type, id}` columns of a reference.
pub(crate) fn split(
    reference: Option<&ModelRef>,
) -> Result<(Option<String>, Option<crate::keys::HostKey>), EventsError> {
    match reference {
        None => Ok((None, None)),
        Some(reference) => Ok((Some(reference.kind.clone()), Some(host_key(reference)?))),
    }
}

/// The `price` and `price_currency` columns of a price.
pub(crate) fn money_columns(
    key: &str,
    money: Option<&Money>,
) -> Result<(Option<Decimal>, Option<String>), EventsError> {
    match money {
        None => Ok((None, None)),
        Some(money) => {
            let (amount, currency) =
                MoneyColumns::write(key, money).map_err(|error| EventsError::usage(error.to_string()))?;
            Ok((Some(amount), Some(currency)))
        }
    }
}

/// The ticket type of `event` a reference names (the PHP `TierLookup::resolve`).
pub(crate) async fn tier_of(event: EventId, tier: &TierRef, with_trashed: bool) -> Result<AdmissionTier, EventsError> {
    let mut query = AdmissionTier::query().filter(AdmissionTier::event_id.eq(event));
    if !with_trashed {
        query = query.filter(AdmissionTier::live());
    }
    query = match tier {
        TierRef::Id(id) => query.filter(AdmissionTier::id.eq(*id)),
        TierRef::Key(key) => query.filter(AdmissionTier::key.eq(key.clone())),
    };
    query.first().await?.ok_or_else(EventsError::not_found_tier)
}
