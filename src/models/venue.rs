use laravel::db::{Condition, col};
use laravel::model::{Changes, Draft, Faker, Hooks, IntoCreate, create, factory, model};
use laravel::numeric::Decimal;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;
use translatable_for_rust_laravel::{TranslatableApi, Translations};

/// A venue (`event_venues`): a translated name, a stable slug, a postal address, coordinates for
/// near-me search, its own zone and an optional owner. Soft-deleted: filter with
/// [`Venue::live`].
#[model(hooks, table = "event_venues", morph = "event_venue")]
pub struct Venue {
    /// The key.
    pub id: i64,
    /// The owner's morph alias (a shared venue has none).
    #[serde(skip)]
    pub owner_type: Option<String>,
    /// The owner's key.
    pub owner_id: Option<crate::keys::HostKey>,
    /// The name per locale.
    pub name: Translations,
    /// The slug (stable once set).
    #[default]
    pub slug: String,
    /// The street and number.
    pub street: Option<String>,
    /// The city.
    pub city: Option<String>,
    /// The region or state.
    pub region: Option<String>,
    /// The postal code.
    pub postal_code: Option<String>,
    /// The ISO 3166-1 alpha-2 country.
    pub country_code: Option<String>,
    /// The whole address as one line.
    pub formatted_address: Option<String>,
    /// The latitude.
    pub latitude: Option<Decimal>,
    /// The longitude.
    pub longitude: Option<Decimal>,
    /// The venue's IANA zone.
    pub timezone: String,
    /// The most people the venue holds.
    pub capacity: Option<i64>,
    /// When the coordinates came from the geocoder.
    pub geocoded_at: Option<Timestamp>,
    /// Free host data.
    #[serde(skip)]
    pub meta: Option<Value>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted.
    pub deleted_at: Option<Timestamp>,
}

impl Hooks for Venue {
    async fn creating(venue: &mut Draft<Self>) -> laravel::Result<()> {
        sluggable_for_rust_laravel::creating(venue).await
    }

    async fn updating(&mut self, changes: &Changes<Self>) -> laravel::Result<()> {
        sluggable_for_rust_laravel::updating(self, changes).await
    }
}

impl Venue {
    /// The live rows.
    #[must_use]
    pub fn live() -> Condition {
        col("event_venues.deleted_at").is_null()
    }

    /// The deleted rows only.
    #[must_use]
    pub fn only_trashed() -> Condition {
        col("event_venues.deleted_at").is_not_null()
    }

    /// Venues owned by `owner`.
    #[must_use]
    pub fn owned_by(owner: &ModelRef) -> Condition {
        // A key this build doesn't store owns nothing: `id IS NULL` never matches a row.
        crate::keys::host(&owner.id).map_or_else(
            || col("event_venues.id").is_null(),
            |id| col("event_venues.owner_type").eq(owner.kind.clone()) & col("event_venues.owner_id").eq(id),
        )
    }

    /// Whether the venue is deleted.
    #[must_use]
    pub const fn trashed(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// The owner, when the venue has one.
    #[must_use]
    pub fn owner(&self) -> Option<ModelRef> {
        match (&self.owner_type, self.owner_id) {
            (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::keys::host_ref(&id))),
            _ => None,
        }
    }

    /// The name in the current locale.
    #[must_use]
    pub fn name_text(&self) -> String {
        crate::input::translatable().translate(&self.name).unwrap_or_default()
    }

    /// The coordinates, when both are set.
    #[must_use]
    pub fn coordinates(&self) -> Option<(f64, f64)> {
        let latitude = self.latitude.as_ref()?.to_f64()?;
        let longitude = self.longitude.as_ref()?.to_f64()?;
        Some((latitude, longitude))
    }

    /// The address as one line: the formatted address, else street, postal code and city, region
    /// and country joined (the PHP `formattedAddress()`).
    #[must_use]
    pub fn address_line(&self) -> String {
        if let Some(formatted) = self.formatted_address.as_deref().filter(|text| !text.trim().is_empty()) {
            return formatted.to_owned();
        }
        let filled = |value: &Option<String>| value.clone().filter(|text| !text.trim().is_empty());
        let locality = [filled(&self.postal_code), filled(&self.city)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        [
            filled(&self.street),
            Some(locality.trim().to_owned()).filter(|text| !text.is_empty()),
            filled(&self.region),
            filled(&self.country_code),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// The factory of [`Venue`]: a venue in Bratislava with coordinates.
#[factory(Venue)]
pub struct VenueFactory;

impl VenueFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Venue> {
        let latitude = format!("48.1{:06}", fake.number(0_i64..=999_999))
            .parse::<Decimal>()
            .ok();
        let longitude = format!("17.{:07}", fake.number(500_000_i64..=1_999_999))
            .parse::<Decimal>()
            .ok();
        create!(Venue {
            name: Translations::from_pairs([("en", fake.unique().company())]).unwrap_or_default(),
            street: Some(fake.street_address()),
            city: Some("Bratislava".to_owned()),
            postal_code: Some("811 01".to_owned()),
            country_code: Some("SK".to_owned()),
            latitude: latitude,
            longitude: longitude,
            timezone: "Europe/Bratislava",
        })
    }

    /// Without coordinates.
    #[must_use]
    pub fn without_coordinates(self) -> Self {
        self.state(|venue, _| venue.latitude(None::<Decimal>).longitude(None::<Decimal>))
    }

    /// At the given coordinates.
    #[must_use]
    pub fn at(self, latitude: f64, longitude: f64) -> Self {
        let latitude = decimal(latitude);
        let longitude = decimal(longitude);
        self.state(move |venue, _| venue.latitude(latitude.clone()).longitude(longitude.clone()))
    }

    /// Owned by `owner`.
    #[must_use]
    pub fn owned_by(self, owner: &ModelRef) -> Self {
        let kind = owner.kind.clone();
        let id = crate::keys::host(&owner.id).unwrap_or_else(crate::keys::placeholder_host);
        self.state(move |venue, _| venue.owner_type(Some(kind.clone())).owner_id(Some(id)))
    }

    /// In the zone `timezone`.
    #[must_use]
    pub fn in_zone(self, timezone: &str) -> Self {
        let timezone = timezone.to_owned();
        self.state(move |venue, _| venue.timezone(&timezone))
    }
}

/// A coordinate as a 7-place decimal.
pub(crate) fn decimal(value: f64) -> Option<Decimal> {
    format!("{value:.7}").parse().ok()
}

impl package_toolkit_for_rust_laravel::database::SoftDeletable for Venue {
    const DELETED_AT: Option<&'static str> = Some("deleted_at");
}

impl sluggable_for_rust_laravel::Sluggable for Venue {
    fn slug_options() -> sluggable_for_rust_laravel::SlugOptions<Self> {
        use sluggable_for_rust_laravel::{SlugDefinition, SlugOptions, UpdatePolicy};

        let mut definition = SlugDefinition::new(Self::slug).from(Self::name);
        let fallback = crate::input::fallback_locale();
        if !fallback.is_empty() {
            definition = definition.source_locale(fallback);
        }
        SlugOptions::new([definition
            .soft_deletes(Self::deleted_at)
            .include_trashed(true)
            .max_length(160)
            .sequential_suffix(None)
            .on_update(UpdatePolicy::IfEmpty)])
    }
}
