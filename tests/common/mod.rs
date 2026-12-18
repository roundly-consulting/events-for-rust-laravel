//! Host fixtures: `User` (signs in, organizes and attends), `Team` (an organizer its members
//! manage) and `Guest` (an attendee without an account), the scenario helpers and the test
//! application, as the PHP twin's `TestCase` and `Scenarios`.

#![allow(dead_code, missing_docs, clippy::missing_panics_doc)]

use events_for_rust_laravel::data::{CreateEventData, VenueData};
use events_for_rust_laravel::models::{Event, Venue};
use events_for_rust_laravel::time::ScheduleInput;
use events_for_rust_laravel::{Attendee, EventsServiceProvider, Organizer, events};
use geolocation_for_rust_laravel::GeolocationServiceProvider;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{Model, create, model};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use lifecycle_for_rust_laravel::LifecycleServiceProvider;
use media_library_for_rust_laravel::MediaLibraryServiceProvider;
use money_for_rust_laravel::MoneyServiceProvider;
use package_toolkit_for_rust_laravel::database::SoftDeletable;
use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey};
use qr_for_rust_laravel::QrServiceProvider;
use query_builder_for_rust_laravel::QueryBuilderServiceProvider;
use sluggable_for_rust_laravel::SluggableServiceProvider;
use tags_for_rust_laravel::TagsServiceProvider;
use translatable_for_rust_laravel::TranslatableServiceProvider;

laravel::db::migrations!(pub fn fixture_migrations = "tests/migrations");

pub const DIR: &str = env!("CARGO_MANIFEST_DIR");

/// The PHP `Scenarios::NOW`: 2027-01-01 12:00 UTC.
pub const NOW: &str = "2027-01-01T12:00:00Z";

#[model(table = "users", morph = "User")]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    #[auth(username)]
    pub name: String,
    pub email: Option<String>,
    pub locale: Option<String>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
}

// Users soft-delete, as the PHP fixture (`SoftDeletes`).
impl SoftDeletable for User {
    const DELETED_AT: Option<&'static str> = Some("deleted_at");
}

// The PHP fixture's optional `eventOrganizerEmail()`: the calendar ORGANIZER line's address.
impl Organizer for User {
    fn event_organizer_email(&self) -> Option<String> {
        self.email.clone()
    }
}
impl Attendee for User {}

#[model(table = "teams", morph = "Team")]
pub struct Team {
    pub id: i64,
    pub name: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl SoftDeletable for Team {}

impl Organizer for Team {
    fn event_organizer_url(&self) -> Option<String> {
        Some(format!("https://example.com/teams/{}", self.id))
    }

    async fn allows_event_management_by(&self, user: &ModelRef) -> laravel::Result<bool> {
        Ok(Self::managing_events_for(user).await?.contains(&self.id))
    }

    async fn managing_events_for(user: &ModelRef) -> laravel::Result<Vec<i64>> {
        if user.kind != "User" {
            return Ok(Vec::new());
        }
        let RefKey::Int(id) = user.id else {
            return Ok(Vec::new());
        };
        let rows = laravel::db::table("team_members")
            .filter(laravel::db::col("user_id").eq(id))
            .pluck::<i64>("team_id")
            .await?;
        Ok(rows)
    }
}

#[model(table = "guests", morph = "Guest")]
pub struct Guest {
    pub id: i64,
    pub name: String,
    pub email: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl SoftDeletable for Guest {}

impl Attendee for Guest {
    fn event_attendee_signs_in(&self) -> bool {
        false
    }
}

pub fn on_sqlite() -> bool {
    std::env::var("DB_CONNECTION").map_or(true, |connection| connection == "sqlite")
}

pub fn on_mysql() -> bool {
    std::env::var("DB_CONNECTION").is_ok_and(|connection| connection == "mysql")
}

pub fn provider() -> EventsServiceProvider {
    EventsServiceProvider::new()
        .organizer::<User>("user")
        .organizer::<Team>("team")
        .attendee::<User>("user")
        .attendee::<Guest>("guest")
        .api::<User>()
}

/// The database (in-memory SQLite unless the CI leg says otherwise), the `sync` queue, the
/// scenario's locales (`en`, `sk`), the API on, and `envs`.
pub fn environment(envs: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all = vec![
        (
            "DB_CONNECTION".to_owned(),
            std::env::var("DB_CONNECTION").unwrap_or_else(|_| "sqlite".to_owned()),
        ),
        (
            "DATABASE_URL".to_owned(),
            std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".to_owned()),
        ),
        (
            "APP_KEY".to_owned(),
            format!("base64:{}", "a2tra2tra2tra2tra2tra2tra2tra2tra2tra2tra2s="),
        ),
        ("APP_URL".to_owned(), "https://example.com".to_owned()),
        ("QUEUE_CONNECTION".to_owned(), "sync".to_owned()),
        ("TRANSLATABLE_LOCALES".to_owned(), "en,sk".to_owned()),
        ("TRANSLATABLE_FALLBACK_LOCALE".to_owned(), "en".to_owned()),
        ("SLUGGABLE_SUPPORTED_LOCALES".to_owned(), "en,sk".to_owned()),
        ("SLUGGABLE_FALLBACK_LOCALE".to_owned(), "en".to_owned()),
        ("GEOLOCATION_IPINFO_RATELIMIT_ENABLED".to_owned(), "false".to_owned()),
        ("GEOLOCATION_GOOGLE_RATELIMIT_ENABLED".to_owned(), "false".to_owned()),
        (
            "GEOLOCATION_IP2LOCATION_RATELIMIT_ENABLED".to_owned(),
            "false".to_owned(),
        ),
        (
            "GEOLOCATION_MAXMIND_WEB_RATELIMIT_ENABLED".to_owned(),
            "false".to_owned(),
        ),
        ("EVENTS_ROUTES".to_owned(), "true".to_owned()),
        ("EVENTS_ROUTES_PREFIX".to_owned(), "api".to_owned()),
    ];
    all.extend(envs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())));
    all
}

/// The test application with another events provider and extra environment.
pub fn configure_with(events: EventsServiceProvider, envs: &[(&str, &str)]) -> ApplicationBuilder {
    bare(events, environment(envs))
        .with_migrations(fixture_migrations())
        .refresh_database()
}

/// The providers and `envs`, without the fixtures or a fresh database.
pub fn bare(events: EventsServiceProvider, envs: Vec<(String, String)>) -> ApplicationBuilder {
    testing_for_rust_laravel::app::configure(DIR, events)
        .with_providers(|providers| {
            providers.add(TranslatableServiceProvider);
            providers.add(SluggableServiceProvider);
            providers.add(QueryBuilderServiceProvider);
            providers.add(MoneyServiceProvider);
            providers.add(GeolocationServiceProvider);
            providers.add(QrServiceProvider);
            providers.add(LifecycleServiceProvider::new().subject::<Event>());
            providers.add(TagsServiceProvider::new().taggable::<Event>("event"));
            providers.add(MediaLibraryServiceProvider::default().model::<Event>());
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<User>>();
        })
        .with_envs(envs)
}

pub fn configure() -> ApplicationBuilder {
    configure_with(provider(), &[])
}

pub fn create() -> Application {
    configure().create()
}

pub fn create_with(envs: &[(&str, &str)]) -> Application {
    configure_with(provider(), envs).create()
}

pub fn r<M: Model<Key = i64>>(model: &M) -> ModelRef {
    ModelRef::new(M::META.morph, *M::META.key.get(model))
}

/// Stops the clock on the scenario's `NOW` (or `at`), a whole second.
pub fn freeze(app: &Application, at: Option<&str>) {
    let instant: Timestamp = at.unwrap_or(NOW).parse().unwrap_or_else(|error| panic!("{error}"));
    app.travel_to(instant);
}

pub async fn user(name: &str) -> laravel::Result<User> {
    let email = format!("{}@example.com", name.to_lowercase());
    create!(User {
        name: name.to_owned(),
        email: Some(email),
        password: "secret",
    })
    .await
}

pub async fn team(name: &str, members: &[&User]) -> laravel::Result<Team> {
    let team = create!(Team { name: name.to_owned() }).await?;
    for member in members {
        laravel::db::table("team_members")
            .insert(
                laravel::db::Values::new()
                    .set("team_id", team.id)
                    .set("user_id", member.id)
                    .set("role", "member"),
            )
            .await?;
    }
    Ok(team)
}

pub async fn guest(name: &str) -> laravel::Result<Guest> {
    create!(Guest {
        name: name.to_owned(),
        email: Some(format!("{}@guests.test", name.to_lowercase())),
    })
    .await
}

pub async fn venue(owner: &User) -> laravel::Result<Venue> {
    let mut data = VenueData::new("Blue Note");
    data.timezone = Some("Europe/Bratislava".to_owned());
    data.owner = Some(r(owner));
    data.actor = Some(r(owner));
    Ok(events().venues().by(Some(&r(owner))).create(&data).await?)
}

/// A scenario event: 2027-02-10 20:00 Bratislava, two hours, at a venue (the PHP `Scenarios::event`).
pub struct Scenario {
    pub capacity: Option<i64>,
    pub waitlist: bool,
    pub max_guests: i64,
    pub publish: bool,
}

impl Default for Scenario {
    fn default() -> Self {
        Self {
            capacity: None,
            waitlist: true,
            max_guests: 0,
            publish: true,
        }
    }
}

impl Scenario {
    pub fn capacity(capacity: i64) -> Self {
        Self {
            capacity: Some(capacity),
            ..Self::default()
        }
    }

    /// Boxed: the create future is large.
    pub async fn create(self, organizer: &User) -> laravel::Result<Event> {
        Box::pin(self.build(organizer)).await
    }

    async fn build(self, organizer: &User) -> laravel::Result<Event> {
        let venue = venue(organizer).await?;
        let mut data = CreateEventData::new(
            "Concert",
            r(organizer),
            ScheduleInput::starting("2027-02-10 20:00").lasting("2 hours"),
        );
        data.venue = Some(venue.id);
        data.capacity = self.capacity;
        data.max_guests = Some(self.max_guests);
        data.waitlist = Some(self.waitlist);
        data.actor = Some(r(organizer));
        let event = events().create(&data).await?;
        if !self.publish {
            return Ok(event);
        }
        let mut handle = events().of(&event).by(Some(&r(organizer)));
        handle.publish().await?;
        Ok(handle.event().clone())
    }
}

/// The JSON a response carries.
pub fn body(response: &laravel::testing::TestResponse) -> serde_json::Value {
    serde_json::from_str(&response.text()).unwrap_or(serde_json::Value::Null)
}
