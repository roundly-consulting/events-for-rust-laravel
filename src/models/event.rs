use laravel::crypt::Encrypted;
use laravel::db::{Condition, Json, col};
use laravel::model::{Changes, Draft, Faker, Hooks, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::time::civil::Date;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::Value;
use translatable_for_rust_laravel::{TranslatableApi, Translations};

use crate::enums::{AttendanceMode, GuestList, Visibility};
use crate::time;

/// An event (`events`): a translated title and description, an organizer, a venue and/or an
/// online link, a schedule in UTC with its own zone, a lifecycle-owned `status`, RSVP settings
/// and seat counters.
///
/// Events are soft-deleted. `Event::query()` sees every row, trashed ones included; filter with
/// [`Event::live`] (the PHP default) or [`Event::only_trashed`]. Write events through the API
/// (`events().create(…).await?`): it resolves the schedule, keeps the counters and dispatches the
/// domain events. A direct `create!` still gets its uuid, local days and slugs.
// The PHP twin's boolean columns, one field each.
#[allow(clippy::struct_excessive_bools)]
#[model(hooks, table = "events", morph = "event")]
pub struct Event {
    /// The key.
    pub id: crate::keys::EventId,
    /// The public identifier: routes, feeds and the calendar `UID` use it.
    #[default]
    pub uuid: Uuid,
    /// The slug per locale (stable once set).
    pub slug: Option<Translations>,
    /// The title per locale.
    pub title: Translations,
    /// The description per locale.
    pub description: Option<Translations>,
    /// The organizer's morph alias.
    pub organizer_type: String,
    /// The organizer's key.
    pub organizer_id: crate::keys::HostKey,
    /// The venue.
    pub venue_id: Option<i64>,
    /// The join link, encrypted at rest.
    #[serde(skip)]
    pub online_url: Option<Encrypted<String>>,
    /// The lifecycle state.
    pub status: Option<String>,
    /// Who sees the event.
    pub visibility: Visibility,
    /// How people attend.
    pub attendance_mode: AttendanceMode,
    /// The event's IANA zone.
    pub timezone: String,
    /// The start (UTC).
    pub starts_at: Timestamp,
    /// The end (UTC).
    pub ends_at: Timestamp,
    /// When the doors open.
    pub doors_open_at: Option<Timestamp>,
    /// The start before the last reschedule.
    pub previous_starts_at: Option<Timestamp>,
    /// The first local day (derived).
    pub starts_on: Option<Date>,
    /// The last local day, inclusive (derived).
    pub ends_on: Option<Date>,
    /// Whether the event runs whole days.
    #[default]
    pub all_day: bool,
    /// When it was published.
    pub published_at: Option<Timestamp>,
    /// When it was postponed.
    pub postponed_at: Option<Timestamp>,
    /// When it was rescheduled.
    pub rescheduled_at: Option<Timestamp>,
    /// When it was cancelled.
    pub cancelled_at: Option<Timestamp>,
    /// When it was completed.
    pub completed_at: Option<Timestamp>,
    /// When it moved online.
    pub moved_online_at: Option<Timestamp>,
    /// The most seats, or `None` for no limit.
    pub capacity: Option<i64>,
    /// The most guests one RSVP may bring.
    #[default]
    pub max_guests: i64,
    /// Whether a full event keeps a waitlist.
    #[default]
    pub waitlist: bool,
    /// Whether freed seats go to the waitlist automatically.
    #[default]
    pub waitlist_auto_promote: bool,
    /// When RSVPs open.
    pub rsvp_opens_at: Option<Timestamp>,
    /// When RSVPs close.
    pub rsvp_closes_at: Option<Timestamp>,
    /// Who sees the guest list.
    #[default]
    pub guest_list: GuestList,
    /// Whether the counts are public.
    #[default]
    pub show_counts: bool,
    /// The event's own reminder offsets (ISO-8601), or `None` for the configured ones.
    pub reminders: Option<Json<Vec<String>>>,
    /// Seats taken by going and held RSVPs (party sizes).
    #[default]
    pub seats_taken: i64,
    /// Going RSVPs.
    #[default]
    pub going_count: i64,
    /// Interested RSVPs.
    #[default]
    pub interested_count: i64,
    /// Waitlisted RSVPs.
    #[default]
    pub waitlist_count: i64,
    /// Bumped on every change attendees see (the calendar `SEQUENCE`).
    #[default]
    pub sequence: i64,
    /// Free host data.
    #[serde(skip)]
    pub meta: Option<Value>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was deleted; `None` while it is live.
    pub deleted_at: Option<Timestamp>,
}

/// The local first and last day of a schedule: `ends_on` is the inclusive last day (the end
/// minus a second, never before the first day).
pub(crate) fn local_days(starts_at: Timestamp, ends_at: Timestamp, zone: &str) -> (Date, Date) {
    let tz = time::zone(zone);
    let first = starts_at.to_zoned_datetime(tz.clone()).date();
    let last_instant = ends_at
        .checked_sub(laravel::time::SignedDuration::from_secs(1))
        .unwrap_or(ends_at)
        .max(starts_at);
    (first, last_instant.to_zoned_datetime(tz).date().max(first))
}

impl Hooks for Event {
    async fn creating(event: &mut Draft<Self>) -> laravel::Result<()> {
        if event.get(Event::uuid).is_none_or(Uuid::is_nil) {
            event.set(Event::uuid, laravel::str::uuid7());
        }
        if let (Some(starts), Some(ends), Some(zone)) = (
            event.get(Event::starts_at).copied(),
            event.get(Event::ends_at).copied(),
            event.get(Event::timezone).cloned(),
        ) {
            let (first, last) = local_days(starts, ends, &zone);
            event.set(Event::starts_on, Some(first));
            event.set(Event::ends_on, Some(last));
        }
        sluggable_for_rust_laravel::creating(event).await
    }

    async fn updating(&mut self, changes: &Changes<Self>) -> laravel::Result<()> {
        lifecycle_for_rust_laravel::LifecycleSubject::guard_state_writes(self, changes).await?;
        if changes.has(Event::starts_at) || changes.has(Event::ends_at) || changes.has(Event::timezone) {
            let (first, last) = local_days(self.starts_at, self.ends_at, &self.timezone);
            self.starts_on = Some(first);
            self.ends_on = Some(last);
        }
        sluggable_for_rust_laravel::updating(self, changes).await
    }
}

impl Event {
    /// The live rows: `deleted_at IS NULL` (the PHP `SoftDeletes` scope).
    #[must_use]
    pub fn live() -> Condition {
        col("events.deleted_at").is_null()
    }

    /// The deleted rows only.
    #[must_use]
    pub fn only_trashed() -> Condition {
        col("events.deleted_at").is_not_null()
    }

    /// Whether the event is deleted.
    #[must_use]
    pub const fn trashed(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// The event as a reference (`{type: "event", id}`).
    #[must_use]
    pub fn reference(&self) -> ModelRef {
        ModelRef::new("event", crate::keys::event_ref(&self.id))
    }

    /// The organizer as a reference.
    #[must_use]
    pub fn organizer(&self) -> ModelRef {
        ModelRef::new(self.organizer_type.clone(), crate::keys::host_ref(&self.organizer_id))
    }

    /// The title in the current locale through translatable's fallback chain.
    #[must_use]
    pub fn title_text(&self) -> String {
        crate::input::translatable().translate(&self.title).unwrap_or_default()
    }

    /// The description in the current locale through the fallback chain.
    #[must_use]
    pub fn description_text(&self) -> Option<String> {
        self.description
            .as_ref()
            .and_then(|description| crate::input::translatable().translate(description))
    }

    /// The slug in the current locale through the fallback chain.
    #[must_use]
    pub fn slug_text(&self) -> Option<String> {
        self.slug
            .as_ref()
            .and_then(|slug| crate::input::translatable().translate(slug))
    }

    /// The join link (decrypted). Show it through the policy's `view_online_url` only.
    #[must_use]
    pub fn online_url_text(&self) -> Option<String> {
        self.online_url.as_ref().map(|url| url.as_str().to_owned())
    }

    /// The reminder offsets the event carries itself.
    #[must_use]
    pub fn own_reminders(&self) -> Option<Vec<String>> {
        self.reminders.as_ref().map(|reminders| reminders.0.clone())
    }

    /// The start in the event's zone, as `2026-07-01T19:00:00+02:00`.
    #[must_use]
    pub fn starts_at_local(&self) -> String {
        time::iso_in(self.starts_at, &self.timezone)
    }

    /// The end in the event's zone.
    #[must_use]
    pub fn ends_at_local(&self) -> String {
        time::iso_in(self.ends_at, &self.timezone)
    }

    /// Whether the event starts in the future.
    #[must_use]
    pub fn is_upcoming(&self) -> bool {
        self.starts_at > time::now()
    }

    /// Whether the event is running now.
    #[must_use]
    pub fn is_ongoing(&self) -> bool {
        let now = time::now();
        self.starts_at <= now && self.ends_at > now
    }

    /// Whether the event is over.
    #[must_use]
    pub fn is_past(&self) -> bool {
        self.ends_at <= time::now()
    }

    /// The seats left, or `None` without a capacity.
    #[must_use]
    pub fn seats_left(&self) -> Option<i64> {
        self.capacity.map(|capacity| (capacity - self.seats_taken).max(0))
    }

    /// Whether every seat is taken.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.capacity.is_some_and(|capacity| self.seats_taken >= capacity)
    }

    /// The poster (the PHP `$event->poster()`): the first media in the configured poster bucket.
    ///
    /// # Errors
    ///
    /// When media-library can't read the bucket.
    pub async fn poster(&self) -> Result<Option<media_library_for_rust_laravel::Media>, crate::EventsError> {
        let bucket = crate::EventsConfig::current().poster_bucket;
        media_library_for_rust_laravel::ModelMedia::new(self.reference())
            .first(&bucket)
            .await
            .map_err(|error| crate::EventsError::Framework(laravel::Error::from(error)))
    }

    /// The poster's URL in `variant` (the PHP `$event->posterUrl()`): `None` the original, a
    /// variant not generated yet falls back to it; without a poster, the configured fallback.
    ///
    /// # Errors
    ///
    /// None today; the `Result` keeps the read in step with [`Event::poster`].
    pub async fn poster_url(&self, variant: Option<&str>) -> Result<Option<String>, crate::EventsError> {
        Ok(crate::posters::url(self, variant.unwrap_or_default()).await)
    }

    /// The category (the PHP `$event->category()`): its one tag of the `events:category` type.
    ///
    /// # Errors
    ///
    /// When tags can't read the event's tags.
    pub async fn category(&self) -> Result<Option<tags_for_rust_laravel::Tag>, crate::EventsError> {
        let tags = crate::actions::tags::of_type(self, crate::enums::EventTagType::Category.as_str()).await?;
        Ok(tags.into_iter().next())
    }

    /// The event with `uuid`, live or trashed; a malformed uuid finds nothing without a query.
    ///
    /// # Errors
    ///
    /// On a database failure.
    pub async fn find_by_uuid(uuid: &str) -> laravel::Result<Option<Self>> {
        let Ok(parsed) = uuid.parse::<Uuid>() else {
            return Ok(None);
        };
        Event::query().filter(Event::uuid.eq(parsed)).first().await
    }
}

/// The factory of [`Event`]: a public in-person event two weeks ahead at 18:00 for two hours in
/// Europe/Bratislava, at a new venue. Give it an organizer with
/// [`organized_by`](EventFactory::organized_by) (Laravel Rust can't create a host model
/// generically; the default reference is `user` #0).
#[factory(Event)]
pub struct EventFactory;

impl EventFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Event> {
        let starts = start_in_two_weeks();
        let ends = starts
            .checked_add(laravel::time::SignedDuration::from_hours(2))
            .unwrap_or(starts);
        create!(Event {
            title: Translations::from_pairs([("en", fake.sentence().trim_end_matches('.').to_owned())])
                .unwrap_or_default(),
            description: Translations::from_pairs([("en", fake.paragraph())]).ok(),
            organizer_type: "user",
            organizer_id: crate::keys::placeholder_host(),
            venue_id: None::<i64>,
            visibility: Visibility::Public,
            attendance_mode: AttendanceMode::Offline,
            timezone: "Europe/Bratislava",
            starts_at: starts,
            ends_at: ends,
        })
    }

    /// Organized by `organizer`.
    #[must_use]
    pub fn organized_by(self, organizer: &ModelRef) -> Self {
        let kind = organizer.kind.clone();
        let id = crate::keys::host(&organizer.id).unwrap_or_else(crate::keys::placeholder_host);
        self.state(move |event, _| event.organizer_type(&kind).organizer_id(id))
    }

    /// At the venue `venue`, in its zone.
    #[must_use]
    pub fn at(self, venue: &super::Venue) -> Self {
        let (id, zone) = (venue.id, venue.timezone.clone());
        self.state(move |event, _| {
            event
                .venue_id(Some(id))
                .timezone(&zone)
                .attendance_mode(AttendanceMode::Offline)
        })
    }

    /// Online at `url`, without a venue.
    #[must_use]
    pub fn online(self, url: &str) -> Self {
        let url = url.to_owned();
        self.state(move |event, _| {
            event
                .venue_id(None::<i64>)
                .online_url(Some(url.clone()))
                .attendance_mode(AttendanceMode::Online)
        })
    }

    /// Starting at `start` for `hours` hours.
    #[must_use]
    pub fn starting_at(self, start: Timestamp, hours: i64) -> Self {
        let ends = start
            .checked_add(laravel::time::SignedDuration::from_hours(hours))
            .unwrap_or(start);
        self.state(move |event, _| event.starts_at(start).ends_at(ends))
    }

    /// With a capacity.
    #[must_use]
    pub fn capacity(self, capacity: Option<i64>) -> Self {
        self.state(move |event, _| event.capacity(capacity))
    }

    /// Guests per RSVP.
    #[must_use]
    pub fn max_guests(self, guests: i64) -> Self {
        self.state(move |event, _| event.max_guests(guests))
    }

    /// Unlisted.
    #[must_use]
    pub fn unlisted(self) -> Self {
        self.state(|event, _| event.visibility(Visibility::Unlisted))
    }

    /// Private.
    #[must_use]
    pub fn private(self) -> Self {
        self.state(|event, _| event.visibility(Visibility::Private))
    }

    /// Without a waitlist.
    #[must_use]
    pub fn without_waitlist(self) -> Self {
        self.state(|event, _| event.waitlist(false))
    }

    /// Published (`scheduled`).
    #[must_use]
    pub fn published(self) -> Self {
        self.state(|event, _| {
            event
                .status(Some("scheduled".to_owned()))
                .published_at(Some(time::now()))
        })
    }

    /// Postponed.
    #[must_use]
    pub fn postponed(self) -> Self {
        self.state(|event, _| {
            event
                .status(Some("postponed".to_owned()))
                .published_at(Some(time::now()))
                .postponed_at(Some(time::now()))
        })
    }

    /// Rescheduled.
    #[must_use]
    pub fn rescheduled(self) -> Self {
        self.state(|event, _| {
            event
                .status(Some("rescheduled".to_owned()))
                .published_at(Some(time::now()))
                .rescheduled_at(Some(time::now()))
        })
    }

    /// Cancelled.
    #[must_use]
    pub fn cancelled(self) -> Self {
        self.state(|event, _| {
            event
                .status(Some("cancelled".to_owned()))
                .published_at(Some(time::now()))
                .cancelled_at(Some(time::now()))
        })
    }

    /// Completed.
    #[must_use]
    pub fn completed(self) -> Self {
        self.state(|event, _| {
            event
                .status(Some("completed".to_owned()))
                .published_at(Some(time::now()))
                .completed_at(Some(time::now()))
        })
    }

    /// All-day on the local date `day` (`Y-m-d`).
    #[must_use]
    pub fn all_day(self, day: &str) -> Self {
        let zone = "Europe/Bratislava";
        let starts = time::start_of_day(day, zone).unwrap_or_else(|_| time::now());
        let ends = starts
            .checked_add(laravel::time::SignedDuration::from_hours(24))
            .unwrap_or(starts);
        self.state(move |event, _| event.all_day(true).starts_at(starts).ends_at(ends))
    }
}

fn start_in_two_weeks() -> Timestamp {
    let now = time::now();
    let day = now
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .date()
        .checked_add(laravel::time::Span::new().days(14))
        .unwrap_or_else(|_| now.to_zoned_datetime(laravel::time::tz::TimeZone::UTC).date());
    day.at(18, 0, 0, 0)
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .map_or(now, |zoned| zoned.timestamp())
}

impl package_toolkit_for_rust_laravel::database::SoftDeletable for Event {
    const DELETED_AT: Option<&'static str> = Some("deleted_at");
}

impl lifecycle_for_rust_laravel::LifecycleSubject for Event {
    fn lifecycles(lifecycles: &mut lifecycle_for_rust_laravel::Lifecycles) {
        lifecycles.attach("status", &crate::lifecycle::InstalledLifecycle);
    }
}

impl sluggable_for_rust_laravel::Sluggable for Event {
    fn slug_options() -> sluggable_for_rust_laravel::SlugOptions<Self> {
        use sluggable_for_rust_laravel::{ManualSlugPolicy, SlugDefinition, SlugOptions, UpdatePolicy};

        let settings = crate::config::EventsConfig::current();
        let history = settings.slug_history;
        SlugOptions::new([SlugDefinition::new(Self::slug)
            .from(Self::title)
            .per_locale_uniqueness()
            .soft_deletes(Self::deleted_at)
            .include_trashed(true)
            .max_length(settings.slug_max())
            .sequential_suffix(None)
            .on_update(UpdatePolicy::IfEmpty)
            .manual(ManualSlugPolicy::Strict)
            .keep_history(history)
            .redirect_from_history(history)])
    }
}

impl tags_for_rust_laravel::Taggable for Event {
    fn tag_scope(&self) -> Option<ModelRef> {
        crate::config::EventsConfig::current()
            .tags_scoped_by_organizer()
            .then(|| self.organizer())
    }
}

impl media_library_for_rust_laravel::HasMedia for Event {
    fn register_media_buckets_with(
        buckets: &mut media_library_for_rust_laravel::MediaBuckets,
        config: &laravel::config::Config,
    ) {
        use media_library_for_rust_laravel::{Fit, Format, MediaBucket, Variant};

        let settings = config
            .get::<crate::config::EventsConfig>()
            .cloned()
            .unwrap_or_else(crate::config::EventsConfig::defaults);
        let mut bucket = MediaBucket::new(settings.poster_bucket.clone())
            .single_file()
            .accepts_mime_types(["image/jpeg", "image/png", "image/webp", "image/avif"])
            .max_file_size(u64::try_from(settings.poster_max_kb).unwrap_or(0).saturating_mul(1024))
            .min_dimensions(
                u32::try_from(settings.poster_min_width).unwrap_or(0),
                u32::try_from(settings.poster_min_height).unwrap_or(0),
            )
            .public();
        if let Some(disk) = settings.poster_disk() {
            bucket = bucket.use_disk(disk);
        }
        // The sizes were checked when the application booted; a bad value registers none.
        let variants = settings.poster_variant_sizes().unwrap_or_default();
        if !variants.is_empty() {
            bucket = bucket.register_variants(move |registrar| {
                for (name, width, height) in variants {
                    registrar.add(
                        Variant::new(name)
                            .width(width)
                            .height(height)
                            .fit(Fit::Cover)
                            .format(Format::Webp)
                            .queued(),
                    );
                }
            });
        }
        buckets.add(bucket);
    }
}
