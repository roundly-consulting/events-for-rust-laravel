//! Venues (the PHP `Actions/Venues`, `ResequenceVenueEventsAction` and `GeocodeVenueJob`).

use laravel::queue::{Attempt, Queueable, job};
use laravel::time::ToSpan;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use translatable_for_rust_laravel::Translations;

use super::split;
use crate::config::EventsConfig;
use crate::data::{UpdateVenueData, VenueData};
use crate::enums::EventPhase;
use crate::error::EventsError;
use crate::events::{VenueCreated, VenueDeleted, VenueGeocoded, VenueGeocodingFailed, VenueRestored, VenueUpdated};
use crate::models::{Event, Venue};
use crate::{input, lifecycle, policy, time};

/// The venue columns an event's calendar entry shows (the PHP
/// `ResequenceVenueEventsAction::CALENDAR`).
const CALENDAR: [&str; 9] = [
    "name",
    "street",
    "city",
    "region",
    "postal_code",
    "country_code",
    "formatted_address",
    "latitude",
    "longitude",
];

/// Bumps the calendar sequence of the live events at a venue whose calendar fields changed.
async fn resequence(venue: i64, changed: &[String]) -> Result<u64, EventsError> {
    if !changed.iter().any(|field| CALENDAR.contains(&field.as_str())) {
        return Ok(0);
    }
    let statuses = lifecycle::values_in(&[EventPhase::Scheduled, EventPhase::Postponed, EventPhase::Rescheduled])?;
    Ok(Event::query()
        .filter(Event::venue_id.eq(venue))
        .filter(laravel::db::col("status").is_in(statuses))
        .update_values(laravel::db::values! { sequence: laravel::db::col("sequence") + 1 })
        .await?)
}

fn coordinates(value: (f64, f64)) -> Result<(laravel::numeric::Decimal, laravel::numeric::Decimal), EventsError> {
    let (latitude, longitude) = value;
    geolocation_for_rust_laravel::Coordinates::new(latitude, longitude)
        .map_err(|_| EventsError::venue("venue_invalid_coordinates"))?;
    match (
        crate::models::venue_decimal(latitude),
        crate::models::venue_decimal(longitude),
    ) {
        (Some(latitude), Some(longitude)) => Ok((latitude, longitude)),
        _ => Err(EventsError::venue("venue_invalid_coordinates")),
    }
}

/// The venue fields a write sets.
#[derive(Debug, Clone, PartialEq)]
struct Fields {
    name: Translations,
    street: Option<String>,
    city: Option<String>,
    region: Option<String>,
    postal_code: Option<String>,
    country_code: Option<String>,
    formatted_address: Option<String>,
    latitude: Option<laravel::numeric::Decimal>,
    longitude: Option<laravel::numeric::Decimal>,
    timezone: String,
    capacity: Option<i64>,
    meta: Option<serde_json::Value>,
}

impl Fields {
    fn of(venue: &Venue) -> Self {
        Self {
            name: venue.name.clone(),
            street: venue.street.clone(),
            city: venue.city.clone(),
            region: venue.region.clone(),
            postal_code: venue.postal_code.clone(),
            country_code: venue.country_code.clone(),
            formatted_address: venue.formatted_address.clone(),
            latitude: venue.latitude.clone(),
            longitude: venue.longitude.clone(),
            timezone: venue.timezone.clone(),
            capacity: venue.capacity,
            meta: venue.meta.clone(),
        }
    }

    fn address(&mut self, address: &input::Address) -> Result<(), EventsError> {
        let address = input::address(address)?;
        self.street = address.street;
        self.city = address.city;
        self.region = address.region;
        self.postal_code = address.postal_code;
        self.country_code = address.country;
        self.formatted_address = address.formatted;
        Ok(())
    }

    fn changed(&self, before: &Self) -> Vec<String> {
        let pairs: [(&str, bool); 12] = [
            ("name", self.name != before.name),
            ("street", self.street != before.street),
            ("city", self.city != before.city),
            ("region", self.region != before.region),
            ("postal_code", self.postal_code != before.postal_code),
            ("country_code", self.country_code != before.country_code),
            ("formatted_address", self.formatted_address != before.formatted_address),
            ("latitude", self.latitude != before.latitude),
            ("longitude", self.longitude != before.longitude),
            ("timezone", self.timezone != before.timezone),
            ("capacity", self.capacity != before.capacity),
            ("meta", self.meta != before.meta),
        ];
        pairs
            .into_iter()
            .filter(|(_, changed)| *changed)
            .map(|(name, _)| name.to_owned())
            .collect()
    }
}

/// Creates a venue (the PHP `CreateVenueAction`): shared without an owner, else owned by an
/// organizer. Without coordinates it is geocoded now (`geocode`) or on a worker
/// (`EVENTS_VENUES_GEOCODE_ON_CREATE`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CreateVenue;

impl CreateVenue {
    /// Creates it.
    ///
    /// # Errors
    ///
    /// `invalid_venue`, `invalid_schedule` (a bad zone), `forbidden`.
    pub async fn execute(&self, data: &VenueData) -> Result<Venue, EventsError> {
        let (owner_type, owner_id) = split(data.owner.as_ref())?;
        let actor = data.actor.as_ref();
        policy::authorize_venue(actor, "create", None).await?;
        if let Some(actor) = actor {
            match &data.owner {
                None => policy::authorize_venue(Some(actor), "manage_shared", None).await?,
                Some(owner) => {
                    if !policy::is_admin(Some(actor)).await && !policy::model_allows(owner, actor).await? {
                        return Err(EventsError::forbidden());
                    }
                }
            }
        }
        let mut fields = Fields {
            name: input::venue_name(&data.name)?,
            street: None,
            city: None,
            region: None,
            postal_code: None,
            country_code: None,
            formatted_address: None,
            latitude: None,
            longitude: None,
            timezone: input::venue_timezone(data.timezone.as_deref())?,
            capacity: input::venue_capacity(data.capacity)?,
            meta: data
                .meta
                .clone()
                .filter(|meta| !meta.is_null() && meta != &serde_json::json!({}) && meta != &serde_json::json!([])),
        };
        fields.address(&data.address)?;
        if let Some(point) = data.coordinates {
            let (latitude, longitude) = coordinates(point)?;
            fields.latitude = Some(latitude);
            fields.longitude = Some(longitude);
        }
        let venue = Venue::create()
            .owner_type(owner_type)
            .owner_id(owner_id)
            .name(fields.name)
            .street(fields.street)
            .city(fields.city)
            .region(fields.region)
            .postal_code(fields.postal_code)
            .country_code(fields.country_code)
            .formatted_address(fields.formatted_address)
            .latitude(fields.latitude)
            .longitude(fields.longitude)
            .timezone(fields.timezone)
            .capacity(fields.capacity)
            .meta(fields.meta)
            .await?;
        VenueCreated {
            venue: venue.clone(),
            actor: data.actor.clone(),
        }
        .dispatch()
        .await?;
        if data.geocode {
            return GeocodeVenue.execute(&venue, false, None).await;
        }
        if venue.latitude.is_none() && EventsConfig::current().geocode_on_create {
            GeocodeVenueJob {
                venue_id: venue.id,
                force: false,
            }
            .dispatch()
            .await?;
        }
        Ok(venue)
    }
}

/// Changes a venue (the PHP `UpdateVenueAction`); calendar fields bump its live events'
/// sequence.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateVenue;

impl UpdateVenue {
    /// Applies the given fields.
    ///
    /// # Errors
    ///
    /// `invalid_venue`, `invalid_schedule`, `forbidden`.
    pub async fn execute(
        &self,
        venue: &Venue,
        data: &UpdateVenueData,
        actor: Option<&ModelRef>,
    ) -> Result<Venue, EventsError> {
        policy::authorize_venue(actor, "update", Some(venue)).await?;
        let before = Fields::of(venue);
        let mut next = before.clone();
        if let Some(name) = &data.name {
            next.name = input::venue_name(name)?;
        }
        if let Some(address) = &data.address {
            next.address(address)?;
        }
        if let Some(point) = data.coordinates {
            if let Some(point) = point {
                let (latitude, longitude) = coordinates(point)?;
                next.latitude = Some(latitude);
                next.longitude = Some(longitude);
            } else {
                next.latitude = None;
                next.longitude = None;
            }
        }
        if let Some(zone) = &data.timezone {
            next.timezone = input::venue_timezone(Some(zone))?;
        }
        if let Some(capacity) = data.capacity {
            next.capacity = input::venue_capacity(capacity)?;
        }
        if let Some(meta) = &data.meta {
            next.meta = Some(meta.clone())
                .filter(|meta| !meta.is_null() && meta != &serde_json::json!({}) && meta != &serde_json::json!([]));
        }
        let mut venue = venue.clone();
        let changed = next.changed(&before);
        if changed.is_empty() {
            return Ok(venue);
        }
        venue
            .update()
            .name(next.name)
            .street(next.street)
            .city(next.city)
            .region(next.region)
            .postal_code(next.postal_code)
            .country_code(next.country_code)
            .formatted_address(next.formatted_address)
            .latitude(next.latitude)
            .longitude(next.longitude)
            .timezone(next.timezone)
            .capacity(next.capacity)
            .meta(next.meta)
            .await?;
        resequence(venue.id, &changed).await?;
        VenueUpdated {
            venue: venue.clone(),
            changed,
            actor: actor.cloned(),
        }
        .dispatch()
        .await?;
        Ok(venue)
    }
}

/// Moves a venue to the trash (the PHP `DeleteVenueAction`); refused while an event that isn't
/// finished takes place there.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteVenue;

impl DeleteVenue {
    /// Trashes it.
    ///
    /// # Errors
    ///
    /// `venue_in_use`, `forbidden`.
    pub async fn execute(&self, venue: &Venue, actor: Option<&ModelRef>) -> Result<(), EventsError> {
        policy::authorize_venue(actor, "delete", Some(venue)).await?;
        let statuses = lifecycle::values_in(&[
            EventPhase::Draft,
            EventPhase::Scheduled,
            EventPhase::Postponed,
            EventPhase::Rescheduled,
        ])?;
        let in_use = Event::query()
            .filter(Event::venue_id.eq(venue.id))
            .filter(Event::live())
            .filter(laravel::db::col("status").is_in(statuses))
            .exists()
            .await?;
        if in_use {
            return Err(EventsError::VenueInUse(crate::error::Message::new("venue_in_use")));
        }
        let mut venue = venue.clone();
        venue.update().deleted_at(Some(time::now())).await?;
        VenueDeleted {
            venue,
            actor: actor.cloned(),
        }
        .dispatch()
        .await?;
        Ok(())
    }
}

/// Takes a venue out of the trash (the PHP `RestoreVenueAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RestoreVenue;

impl RestoreVenue {
    /// Restores it.
    ///
    /// # Errors
    ///
    /// `forbidden`.
    pub async fn execute(&self, venue: &Venue, actor: Option<&ModelRef>) -> Result<Venue, EventsError> {
        policy::authorize_venue(actor, "restore", Some(venue)).await?;
        // The row as stored: a snapshot taken before the delete would read as live and restore
        // nothing (PHP's model is trashed in place).
        let mut venue = Venue::query().find(venue.id).await?.unwrap_or_else(|| venue.clone());
        if venue.trashed() {
            venue.update().deleted_at(None::<laravel::time::Timestamp>).await?;
            VenueRestored {
                venue: venue.clone(),
                actor: actor.cloned(),
            }
            .dispatch()
            .await?;
        }
        Ok(venue)
    }
}

/// Finds a venue's coordinates from its address through the geolocation package (the PHP
/// `GeocodeVenueAction`); a venue that has them is left alone unless `force`.
#[derive(Debug, Clone, Copy, Default)]
pub struct GeocodeVenue;

impl GeocodeVenue {
    /// Geocodes it; `VenueGeocodingFailed` when nothing is found.
    ///
    /// # Errors
    ///
    /// `forbidden`, a geolocation failure (a rate limit among them).
    pub async fn execute(&self, venue: &Venue, force: bool, actor: Option<&ModelRef>) -> Result<Venue, EventsError> {
        policy::authorize_venue(actor, "geocode", Some(venue)).await?;
        let mut venue = venue.clone();
        if venue.latitude.is_some() && venue.longitude.is_some() && !force {
            return Ok(venue);
        }
        let address = venue.address_line();
        let location = if address.is_empty() {
            None
        } else {
            geolocation_for_rust_laravel::geolocation()
                .await?
                .locate_address(&address)
                .await
                .map_err(geolocation_error)?
        };
        let Some(location) =
            location.filter(|location| location.kind != geolocation_for_rust_laravel::GeolocationType::Default)
        else {
            VenueGeocodingFailed { venue: venue.clone() }.dispatch().await?;
            return Ok(venue);
        };
        let before = Fields::of(&venue);
        let (latitude, longitude) = coordinates((location.latitude, location.longitude))?;
        let mut next = before.clone();
        next.latitude = Some(latitude.clone());
        next.longitude = Some(longitude.clone());
        let mut changed = next.changed(&before);
        changed.push("geocoded_at".to_owned());
        venue
            .update()
            .latitude(Some(latitude))
            .longitude(Some(longitude))
            .geocoded_at(Some(time::now()))
            .await?;
        resequence(venue.id, &changed).await?;
        VenueGeocoded { venue: venue.clone() }.dispatch().await?;
        Ok(venue)
    }
}

/// How long a rate-limited geocode waits: what the provider asked, at least a second and at most
/// a day (an absurd `retry_after` would overflow the delay).
fn retry_delay(seconds: u64) -> i64 {
    i64::try_from(seconds).unwrap_or(i64::MAX).clamp(1, 86_400)
}

fn geolocation_error(error: geolocation_for_rust_laravel::GeolocationError) -> EventsError {
    EventsError::lift(laravel::Error::from(error))
}

/// Geocodes a venue on a worker (the PHP `GeocodeVenueJob`); a provider rate limit puts it back
/// on the queue for as long as the limit asks.
#[derive(Debug, Clone, Queueable)]
pub(crate) struct GeocodeVenueJob {
    /// The venue.
    pub(crate) venue_id: i64,
    /// Geocode even with coordinates.
    pub(crate) force: bool,
}

#[job]
impl GeocodeVenueJob {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        let Some(venue) = Venue::query()
            .filter(Venue::id.eq(self.venue_id))
            .filter(Venue::live())
            .first()
            .await?
        else {
            return Ok(());
        };
        match GeocodeVenue.execute(&venue, self.force, None).await {
            Ok(_) => Ok(()),
            Err(EventsError::Framework(error)) => {
                if let Some(geolocation_for_rust_laravel::GeolocationError::RateLimitExceeded {
                    retry_after_seconds,
                    ..
                }) = error.downcast_ref::<geolocation_for_rust_laravel::GeolocationError>()
                {
                    attempt.release(retry_delay(*retry_after_seconds).seconds());
                    return Ok(());
                }
                Err(error)
            }
            Err(error) => Err(crate::error::framework(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::retry_delay;

    #[test]
    fn a_rate_limit_waits_between_a_second_and_a_day() {
        assert_eq!(retry_delay(0), 1);
        assert_eq!(retry_delay(90), 90);
        assert_eq!(retry_delay(u64::MAX), 86_400);
    }
}
