//! Events themselves (the PHP `Actions/Events`).

use laravel::db::col;
use laravel::time::Timestamp;
use lifecycle_for_rust_laravel::data::{Payload, TransitionResult};
use media_library_for_rust_laravel::data::{AddMedia, FileSource};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use tags_for_rust_laravel::data::TagSelection;
use translatable_for_rust_laravel::Translations;

use crate::config::EventsConfig;
use crate::data::{CreateEventData, UpdateEventData};
use crate::enums::{AttendanceMode, EventPhase, EventVerb, RsvpStatus};
use crate::error::EventsError;
use crate::events::{
    EventCreated, EventDeleted, EventMovedOnline, EventRestored, EventUpdated, OrganizerTransferred, PosterChanged,
};
use crate::hosts::host_key;
use crate::models::{Event, EventHost, Rsvp, Venue};
use crate::seats::{self, SeatBook};
use crate::time::{self, ResolvedSchedule, ScheduleInput, WallTime};
use crate::transitions::{self, Ask, Before};
use crate::{input, lifecycle, policy};

/// The label tag type (`events:label`).
pub const LABEL: &str = "events:label";
/// The category tag type (`events:category`).
pub const CATEGORY: &str = "events:category";

async fn live_venue(id: i64) -> Result<Venue, EventsError> {
    Venue::query()
        .filter(Venue::id.eq(id))
        .filter(Venue::live())
        .first()
        .await?
        .ok_or_else(EventsError::not_found_venue)
}

fn slug_taken(error: &laravel::Error, slugs: &str) -> Option<EventsError> {
    matches!(
        error.downcast_ref::<sluggable_for_rust_laravel::SluggableError>(),
        Some(sluggable_for_rust_laravel::SluggableError::AlreadyTaken { .. })
    )
    .then(|| EventsError::event_with("event_slug_taken", &[("slug", slugs)]))
}

/// Creates an event in its draft state, with its co-hosts, ticket types, poster, category and
/// labels (the PHP `CreateEventAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CreateEvent;

impl CreateEvent {
    /// Creates it. With an `actor`, they need the `create` ability and the organizer must let
    /// them manage its events.
    ///
    /// # Errors
    ///
    /// `invalid_event` / `invalid_schedule` for bad input, `invalid_organizer`, `forbidden`,
    /// `venue_not_found`.
    // One step per PHP `CreateEventAction` stage; splitting it would scatter the transaction.
    #[allow(clippy::too_many_lines)]
    pub async fn execute(&self, data: &CreateEventData) -> Result<Event, EventsError> {
        let organizer = data
            .organizer
            .clone()
            .ok_or_else(|| EventsError::event("event_organizer_required"))?;
        let organizer_id = host_key(&organizer)?;
        let actor = data.actor.clone();
        if let Some(actor) = &actor {
            policy::authorize(Some(actor), "create", None).await?;
            if !policy::model_allows(&organizer, actor).await? {
                return Err(EventsError::InvalidOrganizer(crate::error::Message::new(
                    "organizer_not_allowed",
                )));
            }
        }
        let title = input::title(&data.title)?;
        let description = input::description(data.description.as_ref())?;
        let venue = match data.venue {
            Some(id) => Some(live_venue(id).await?),
            None => None,
        };
        let online_url = input::online_url(data.online_url.as_deref())?;
        let config = EventsConfig::current();
        let zone = data
            .schedule
            .timezone
            .clone()
            .or_else(|| venue.as_ref().map(|venue| venue.timezone.clone()))
            .unwrap_or_else(|| config.timezone());
        let schedule = time::resolve_schedule(&data.schedule, &zone, config.schedule_rules())?;
        let rsvp_opens_at = data
            .rsvp_opens_at
            .as_ref()
            .map(|at| time::to_utc(at, &zone))
            .transpose()?;
        let rsvp_closes_at = data
            .rsvp_closes_at
            .as_ref()
            .map(|at| time::to_utc(at, &zone))
            .transpose()?;
        if let (Some(opens), Some(closes)) = (rsvp_opens_at, rsvp_closes_at)
            && opens >= closes
        {
            return Err(EventsError::schedule("schedule_invalid_rsvp_window"));
        }
        let mode = input::attendance_mode(data.attendance_mode, venue.is_some(), online_url.is_some())?;
        let capacity = input::non_negative(data.capacity, "capacity")?;
        let max_guests = input::non_negative(data.max_guests, "max_guests")?.unwrap_or(config.default_max_guests);
        let reminders = input::reminders(data.reminders.as_deref())?;
        for host in &data.co_hosts {
            host_key(host)?;
        }
        let slug = match &data.slug {
            Some(slugs) if !slugs.is_empty() => Some(
                Translations::from_pairs(slugs.iter())
                    .map_err(|error| EventsError::event_with("event_slug_taken", &[("slug", &error.to_string())]))?,
            ),
            _ => None,
        };
        let slugs = data.slug.as_ref().map_or_else(String::new, |slugs| {
            slugs.values().cloned().collect::<Vec<_>>().join(", ")
        });
        let data = data.clone();
        seats::transaction(async move || {
            let mut create = Event::create()
                .title(title.clone())
                .description(description.clone())
                .organizer_type(organizer.kind.clone())
                .organizer_id(organizer_id)
                .venue_id(venue.as_ref().map(|venue| venue.id))
                .attendance_mode(mode)
                .visibility(data.visibility.unwrap_or_else(|| config.visibility()))
                .timezone(schedule.timezone.clone())
                .starts_at(schedule.starts_at)
                .ends_at(schedule.ends_at)
                .doors_open_at(schedule.doors_open_at)
                .all_day(schedule.all_day)
                .capacity(capacity)
                .max_guests(max_guests)
                .waitlist(data.waitlist.unwrap_or(config.default_waitlist))
                .waitlist_auto_promote(data.waitlist_auto_promote.unwrap_or(true))
                .rsvp_opens_at(rsvp_opens_at)
                .rsvp_closes_at(rsvp_closes_at)
                .guest_list(data.guest_list.unwrap_or_else(|| config.guest_list()))
                .show_counts(data.show_counts.unwrap_or(config.default_show_counts))
                .reminders(reminders.clone().map(laravel::db::Json))
                .meta(data.meta.clone().filter(|meta| !is_empty_json(meta)));
            if let Some(url) = &online_url {
                create = create.online_url(Some(url.clone()));
            }
            if let Some(slug) = &slug {
                create = create.slug(Some(slug.clone()));
            }
            let event = create
                .await
                .map_err(|error| slug_taken(&error, &slugs).unwrap_or_else(|| EventsError::lift(error)))?;
            let actor = actor.as_ref();
            for host in &data.co_hosts {
                let added = super::hosts::write_co_host(&event, host, actor).await?;
                crate::fake::record_now(
                    crate::fake::RecordedEventOperation::of(crate::enums::EventOperation::AddCoHost)
                        .event(event.id)
                        .actor(actor)
                        .subject(host)
                        .changed(added),
                )
                .await?;
            }
            for tier in &data.tiers {
                let tier = super::tiers::CreateTier::create(&event, tier, actor).await?;
                crate::fake::record_now(
                    crate::fake::RecordedEventOperation::of(crate::enums::EventOperation::CreateTier)
                        .event(event.id)
                        .actor(actor)
                        .tier(tier.id),
                )
                .await?;
            }
            if data.poster.is_some() || data.poster_draft.is_some() {
                SetPoster::attach(&event, data.poster.clone(), data.poster_draft.as_deref(), actor).await?;
                crate::fake::record_now(
                    crate::fake::RecordedEventOperation::of(crate::enums::EventOperation::SetPoster)
                        .event(event.id)
                        .actor(actor)
                        .removed(false),
                )
                .await?;
            }
            if let Some(category) = &data.category {
                tags_for_rust_laravel::tags()
                    .await
                    .map_err(|error| EventsError::Tags(error.to_string(), "invalid_tag"))?
                    .sync(&event, TagSelection::from(category.clone()), Some(CATEGORY))
                    .await
                    .map_err(super::tags::tag_error)?;
                crate::fake::record_now(
                    crate::fake::RecordedEventOperation::of(crate::enums::EventOperation::Categorize)
                        .event(event.id)
                        .actor(actor)
                        .tags(super::tags::names(std::slice::from_ref(category))),
                )
                .await?;
            }
            if !data.labels.is_empty() {
                tags_for_rust_laravel::tags()
                    .await
                    .map_err(|error| EventsError::Tags(error.to_string(), "invalid_tag"))?
                    .attach(&event, TagSelection::of(data.labels.clone()), Some(LABEL))
                    .await
                    .map_err(super::tags::tag_error)?;
                crate::fake::record_now(
                    crate::fake::RecordedEventOperation::of(crate::enums::EventOperation::AttachLabels)
                        .event(event.id)
                        .actor(actor)
                        .tags(super::tags::names(&data.labels)),
                )
                .await?;
            }
            EventCreated {
                event: event.clone(),
                actor: actor.cloned(),
            }
            .dispatch()
            .await?;
            Ok(event)
        })
        .await
    }
}

fn is_empty_json(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::Array(items) => items.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// The columns an update may write, read off an event.
// The event's own boolean columns, one field each.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq)]
struct Editable {
    title: Translations,
    description: Option<Translations>,
    meta: Option<serde_json::Value>,
    venue_id: Option<i64>,
    online_url: Option<String>,
    attendance_mode: AttendanceMode,
    timezone: String,
    starts_at: Timestamp,
    ends_at: Timestamp,
    doors_open_at: Option<Timestamp>,
    all_day: bool,
    visibility: crate::enums::Visibility,
    capacity: Option<i64>,
    max_guests: i64,
    waitlist: bool,
    waitlist_auto_promote: bool,
    rsvp_opens_at: Option<Timestamp>,
    rsvp_closes_at: Option<Timestamp>,
    guest_list: crate::enums::GuestList,
    show_counts: bool,
    reminders: Option<Vec<String>>,
}

impl Editable {
    fn of(event: &Event) -> Self {
        Self {
            title: event.title.clone(),
            description: event.description.clone(),
            meta: event.meta.clone(),
            venue_id: event.venue_id,
            online_url: event.online_url_text(),
            attendance_mode: event.attendance_mode,
            timezone: event.timezone.clone(),
            starts_at: event.starts_at,
            ends_at: event.ends_at,
            doors_open_at: event.doors_open_at,
            all_day: event.all_day,
            visibility: event.visibility,
            capacity: event.capacity,
            max_guests: event.max_guests,
            waitlist: event.waitlist,
            waitlist_auto_promote: event.waitlist_auto_promote,
            rsvp_opens_at: event.rsvp_opens_at,
            rsvp_closes_at: event.rsvp_closes_at,
            guest_list: event.guest_list,
            show_counts: event.show_counts,
            reminders: event.own_reminders(),
        }
    }

    fn apply(&mut self, schedule: &ResolvedSchedule) {
        self.starts_at = schedule.starts_at;
        self.ends_at = schedule.ends_at;
        self.doors_open_at = schedule.doors_open_at;
        self.all_day = schedule.all_day;
    }

    /// The changed columns, in the PHP model's attribute order.
    fn changed(&self, before: &Self) -> Vec<String> {
        let pairs: [(&str, bool); 21] = [
            ("title", self.title != before.title),
            ("description", self.description != before.description),
            ("venue_id", self.venue_id != before.venue_id),
            ("online_url", self.online_url != before.online_url),
            ("visibility", self.visibility != before.visibility),
            ("attendance_mode", self.attendance_mode != before.attendance_mode),
            ("timezone", self.timezone != before.timezone),
            ("starts_at", self.starts_at != before.starts_at),
            ("ends_at", self.ends_at != before.ends_at),
            ("doors_open_at", self.doors_open_at != before.doors_open_at),
            ("all_day", self.all_day != before.all_day),
            ("capacity", self.capacity != before.capacity),
            ("max_guests", self.max_guests != before.max_guests),
            ("waitlist", self.waitlist != before.waitlist),
            (
                "waitlist_auto_promote",
                self.waitlist_auto_promote != before.waitlist_auto_promote,
            ),
            ("rsvp_opens_at", self.rsvp_opens_at != before.rsvp_opens_at),
            ("rsvp_closes_at", self.rsvp_closes_at != before.rsvp_closes_at),
            ("guest_list", self.guest_list != before.guest_list),
            ("show_counts", self.show_counts != before.show_counts),
            ("reminders", self.reminders != before.reminders),
            ("meta", self.meta != before.meta),
        ];
        pairs
            .into_iter()
            .filter(|(_, changed)| *changed)
            .map(|(name, _)| name.to_owned())
            .collect()
    }
}

const SEQUENCED: [&str; 7] = [
    "starts_at",
    "ends_at",
    "all_day",
    "venue_id",
    "online_url",
    "attendance_mode",
    "timezone",
];

/// Changes an event's content, place, schedule and settings (the PHP `UpdateEventAction`). A
/// published event gets a new start through [`RescheduleEvent`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateEvent;

impl UpdateEvent {
    /// Applies the given fields; returns the event as saved.
    ///
    /// # Errors
    ///
    /// `invalid_event` / `invalid_schedule`, `venue_not_found`, `event_not_found`,
    /// `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        data: &UpdateEventData,
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<Event, EventsError> {
        let (id, data, actor) = (event.id, data.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, false).await?;
            let draft = lifecycle::phase_of(event.status.as_deref())? == EventPhase::Draft;
            if !draft && moves_start(&event, &data)? {
                return Err(EventsError::event("event_use_reschedule"));
            }
            let before = Editable::of(&event);
            let mut next = before.clone();
            content(&mut next, &data)?;
            place(&mut next, &data).await?;
            schedule(&mut next, &event, &data)?;
            settings(&mut next, &data)?;
            let changed = next.changed(&before);
            if changed.is_empty() {
                return Ok(event);
            }
            let bump = !draft && changed.iter().any(|field| SEQUENCED.contains(&field.as_str()));
            let sequence = event.sequence;
            let mut update = event
                .update()
                .title(next.title.clone())
                .description(next.description.clone())
                .meta(next.meta.clone())
                .venue_id(next.venue_id)
                .attendance_mode(next.attendance_mode)
                .timezone(next.timezone.clone())
                .starts_at(next.starts_at)
                .ends_at(next.ends_at)
                .doors_open_at(next.doors_open_at)
                .all_day(next.all_day)
                .visibility(next.visibility)
                .capacity(next.capacity)
                .max_guests(next.max_guests)
                .waitlist(next.waitlist)
                .waitlist_auto_promote(next.waitlist_auto_promote)
                .rsvp_opens_at(next.rsvp_opens_at)
                .rsvp_closes_at(next.rsvp_closes_at)
                .guest_list(next.guest_list)
                .show_counts(next.show_counts)
                .reminders(next.reminders.clone().map(laravel::db::Json));
            if next.online_url != before.online_url {
                update = update.online_url(next.online_url.clone());
            }
            if bump {
                update = update.sequence(sequence + 1);
            }
            update.await?;
            if changed.iter().any(|field| field == "starts_at") {
                seats::cap_holds_at_start(&SeatBook::open(id, false).await?).await?;
            }
            if changed.iter().any(|field| field == "capacity")
                || (changed.iter().any(|field| field == "waitlist_auto_promote") && next.waitlist_auto_promote)
            {
                let mut book = SeatBook::open(id, false).await?;
                seats::auto_promote(&mut book, None, false).await?;
            }
            EventUpdated {
                event: event.clone(),
                changed,
                actor: actor.clone(),
                silent,
            }
            .dispatch()
            .await?;
            Ok(event)
        })
        .await
    }
}

fn moves_start(event: &Event, data: &UpdateEventData) -> Result<bool, EventsError> {
    if !data.moves_start() {
        return Ok(false);
    }
    let zone = data.timezone.clone().unwrap_or_else(|| event.timezone.clone());
    if !time::is_valid_zone(&zone) {
        return Err(EventsError::schedule_with(
            "schedule_invalid_timezone",
            &[("timezone", &zone)],
        ));
    }
    if let Some(from) = &data.all_day_from {
        let starts_on = event.starts_on.map_or_else(String::new, |day| day.to_string());
        return Ok(!event.all_day || from.trim() != starts_on);
    }
    match &data.starts_at {
        Some(starts) => Ok(time::to_utc(starts, &zone)? != event.starts_at),
        None => Ok(false),
    }
}

fn content(next: &mut Editable, data: &UpdateEventData) -> Result<(), EventsError> {
    if let Some(title) = &data.title {
        next.title = input::title(title)?;
    }
    if let Some(description) = &data.description {
        next.description = input::description(description.as_ref())?;
    }
    if let Some(meta) = &data.meta {
        next.meta = Some(meta.clone()).filter(|meta| !is_empty_json(meta));
    }
    Ok(())
}

async fn place(next: &mut Editable, data: &UpdateEventData) -> Result<(), EventsError> {
    if let Some(venue) = data.venue {
        next.venue_id = match venue {
            Some(id) => Some(live_venue(id).await?.id),
            None => None,
        };
    }
    if let Some(url) = &data.online_url {
        next.online_url = input::online_url(url.as_deref())?;
    }
    if data.venue.is_some() || data.online_url.is_some() || data.attendance_mode.is_some() {
        let explicit = data.attendance_mode.flatten();
        next.attendance_mode = input::attendance_mode(explicit, next.venue_id.is_some(), next.online_url.is_some())?;
    }
    Ok(())
}

fn schedule(next: &mut Editable, event: &Event, data: &UpdateEventData) -> Result<(), EventsError> {
    let rules = EventsConfig::current().schedule_rules();
    let mut zone_changed = false;
    if let Some(zone) = &data.timezone {
        if !time::is_valid_zone(zone) {
            return Err(EventsError::schedule_with(
                "schedule_invalid_timezone",
                &[("timezone", zone)],
            ));
        }
        zone_changed = *zone != next.timezone;
        next.timezone.clone_from(zone);
    }
    let zone = next.timezone.clone();
    if let Some(from) = &data.all_day_from {
        let through = data.all_day_through.clone().flatten();
        let schedule = time::resolve_schedule(&ScheduleInput::all_day(from.clone(), through), &zone, rules)?;
        next.apply(&schedule);
        return Ok(());
    }
    let timed = data.starts_at.is_some() || data.ends_at.is_some() || data.duration.is_some();
    if next.all_day && !timed {
        if matches!(data.doors_open_at, Some(Some(_))) {
            return Err(EventsError::schedule("schedule_doors_on_all_day"));
        }
        if data.all_day_through.is_some() || zone_changed {
            let through = match &data.all_day_through {
                Some(through) => through.clone(),
                None => event.ends_on.map(|day| day.to_string()),
            };
            let from = event.starts_on.map_or_else(String::new, |day| day.to_string());
            let schedule = time::resolve_schedule(&ScheduleInput::all_day(from, through), &zone, rules)?;
            next.apply(&schedule);
        }
        return Ok(());
    }
    if data.all_day_through.is_some() {
        return Err(EventsError::schedule("schedule_not_all_day"));
    }
    if !timed && data.doors_open_at.is_none() {
        return Ok(());
    }
    let starts = match &data.starts_at {
        Some(starts) => time::to_utc(starts, &zone)?,
        None => next.starts_at,
    };
    let ends = if let Some(ends) = &data.ends_at {
        time::to_utc(ends, &zone)?
    } else if let Some(duration) = &data.duration {
        time::resolve_schedule(&ScheduleInput::starting(starts).lasting(duration.clone()), &zone, rules)?.ends_at
    } else if data.starts_at.is_some() {
        let length = next.ends_at.as_second() - next.starts_at.as_second();
        Timestamp::from_second(starts.as_second() + length).unwrap_or(starts)
    } else {
        next.ends_at
    };
    let doors = match &data.doors_open_at {
        Some(Some(doors)) => Some(time::to_utc(doors, &zone)?),
        Some(None) => None,
        None => next.doors_open_at,
    };
    let schedule = time::checked(
        ResolvedSchedule {
            timezone: zone,
            starts_at: starts,
            ends_at: ends,
            all_day: false,
            doors_open_at: doors,
        },
        rules,
    )?;
    next.apply(&schedule);
    Ok(())
}

fn settings(next: &mut Editable, data: &UpdateEventData) -> Result<(), EventsError> {
    let zone = next.timezone.clone();
    if let Some(visibility) = data.visibility {
        next.visibility = visibility;
    }
    if let Some(capacity) = data.capacity {
        next.capacity = input::non_negative(capacity, "capacity")?;
    }
    if let Some(max) = data.max_guests {
        next.max_guests = input::non_negative(Some(max), "max_guests")?.unwrap_or(0);
    }
    if let Some(waitlist) = data.waitlist {
        next.waitlist = waitlist;
    }
    if let Some(promote) = data.waitlist_auto_promote {
        next.waitlist_auto_promote = promote;
    }
    if let Some(opens) = &data.rsvp_opens_at {
        next.rsvp_opens_at = opens.as_ref().map(|at| time::to_utc(at, &zone)).transpose()?;
    }
    if let Some(closes) = &data.rsvp_closes_at {
        next.rsvp_closes_at = closes.as_ref().map(|at| time::to_utc(at, &zone)).transpose()?;
    }
    if let (Some(opens), Some(closes)) = (next.rsvp_opens_at, next.rsvp_closes_at)
        && opens >= closes
    {
        return Err(EventsError::schedule("schedule_invalid_rsvp_window"));
    }
    if let Some(list) = data.guest_list {
        next.guest_list = list;
    }
    if let Some(show) = data.show_counts {
        next.show_counts = show;
    }
    if let Some(reminders) = &data.reminders {
        next.reminders = input::reminders(reminders.as_deref())?;
    }
    Ok(())
}

/// Deletes an event: to the trash, or for good with `force` (the PHP `DeleteEventAction`). A
/// published, unfinished event with seats taken can't go.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteEvent;

impl DeleteEvent {
    /// Deletes it.
    ///
    /// # Errors
    ///
    /// `invalid_event` (`event_has_attendees`), `event_not_found`, `event_trashed`.
    pub async fn execute(&self, event: &Event, actor: Option<&ModelRef>, force: bool) -> Result<(), EventsError> {
        let (id, actor) = (event.id, actor.cloned());
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, force).await?;
            let phase = lifecycle::phase_of(event.status.as_deref())?;
            if phase.is_published() && !phase.is_terminal() {
                let taken = Rsvp::query()
                    .filter(Rsvp::event_id.eq(id))
                    .filter(col("status").is_in([RsvpStatus::Going.as_str(), RsvpStatus::Held.as_str()]))
                    .exists()
                    .await?;
                if taken {
                    return Err(EventsError::event("event_has_attendees"));
                }
            }
            let snapshot = event.clone();
            let gone = if force {
                // media-library removes nothing when its owner goes: a force delete takes the
                // poster with it (a trash keeps it for a restore), as PHP's `forceDeleting` hook.
                let bucket = EventsConfig::current().poster_bucket;
                media_library_for_rust_laravel::ModelMedia::new(event.reference())
                    .clear(&bucket)
                    .await
                    .map_err(poster_error)?;
                event.delete().await?;
                snapshot
            } else {
                event.update().deleted_at(Some(time::now())).await?;
                event
            };
            EventDeleted {
                event: gone,
                actor: actor.clone(),
                force,
            }
            .dispatch()
            .await?;
            Ok(())
        })
        .await
    }
}

/// Takes an event out of the trash (the PHP `RestoreEventAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RestoreEvent;

impl RestoreEvent {
    /// Restores it.
    ///
    /// # Errors
    ///
    /// `event_not_found`.
    pub async fn execute(&self, event: &Event, actor: Option<&ModelRef>) -> Result<Event, EventsError> {
        let (id, actor) = (event.id, actor.cloned());
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, true).await?;
            if event.trashed() {
                event.update().deleted_at(None::<Timestamp>).await?;
                EventRestored {
                    event: event.clone(),
                    actor: actor.clone(),
                }
                .dispatch()
                .await?;
            }
            Ok(event)
        })
        .await
    }
}

macro_rules! verb_transition {
    ($(#[$doc:meta])* $name:ident, $verb:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $name;

        impl $name {
            /// Applies the transition.
            ///
            /// # Errors
            ///
            /// `transition_denied`, `unknown_transition`, `event_not_found`, `event_trashed`.
            pub async fn execute(
                &self,
                event: &Event,
                actor: Option<&ModelRef>,
                system: bool,
                reason: Option<&str>,
                silent: bool,
            ) -> Result<TransitionResult, EventsError> {
                let transition = lifecycle::transition_for(EventVerb::$verb)?;
                transitions::apply(
                    event.id,
                    &transition,
                    Ask {
                        actor: actor.cloned(),
                        system,
                        reason: reason.map(str::to_owned),
                        payload: Payload::new(),
                        silent,
                    },
                    Before::Nothing,
                )
                .await
            }
        }
    };
}

verb_transition!(
    /// Publishes a draft (the PHP `PublishEventAction`); pending invitations go out.
    PublishEvent,
    Publish
);
verb_transition!(
    /// Takes an event back to draft (the PHP `UnpublishEventAction`); refused while seats are
    /// taken.
    UnpublishEvent,
    Unpublish
);
verb_transition!(
    /// Postpones an event without a new date yet (the PHP `PostponeEventAction`).
    PostponeEvent,
    Postpone
);
verb_transition!(
    /// Cancels an event (the PHP `CancelEventAction`); every hold expires.
    CancelEvent,
    Cancel
);
verb_transition!(
    /// Marks an event done (the PHP `CompleteEventAction`).
    CompleteEvent,
    Complete
);

/// Applies any transition of the event lifecycle by name (the PHP `TransitionEventAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TransitionEvent;

impl TransitionEvent {
    /// Applies `transition`.
    ///
    /// # Errors
    ///
    /// `transition_denied`, `unknown_transition`, `event_not_found`, `event_trashed`.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        event: &Event,
        transition: &str,
        actor: Option<&ModelRef>,
        system: bool,
        reason: Option<&str>,
        payload: Payload,
        silent: bool,
    ) -> Result<TransitionResult, EventsError> {
        transitions::apply(
            event.id,
            transition,
            Ask {
                actor: actor.cloned(),
                system,
                reason: reason.map(str::to_owned),
                payload,
                silent,
            },
            Before::Nothing,
        )
        .await
    }
}

/// Gives an event a new date: a draft is simply edited, anything else moves through the
/// `reschedule` transition (the PHP `RescheduleEventAction`). The length is kept unless an end
/// is given; holds are capped at the new start; freed seats promote the waitlist.
#[derive(Debug, Clone, Copy, Default)]
pub struct RescheduleEvent;

impl RescheduleEvent {
    /// Moves it to `starts_at` (and `ends_at`).
    ///
    /// # Errors
    ///
    /// `invalid_schedule` (`schedule_in_the_past` for an end already over), `transition_denied`,
    /// `event_not_found`, `event_trashed`.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        event: &Event,
        starts_at: &WallTime,
        ends_at: Option<&WallTime>,
        reason: Option<&str>,
        actor: Option<&ModelRef>,
        system: bool,
        silent: bool,
    ) -> Result<Event, EventsError> {
        let id = event.id;
        let (starts_at, ends_at, reason, actor) = (
            starts_at.clone(),
            ends_at.cloned(),
            reason.map(str::to_owned),
            actor.cloned(),
        );
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, false).await?;
            let schedule = resolve(&event, &starts_at, ends_at.as_ref())?;
            if lifecycle::phase_of(event.status.as_deref())? == EventPhase::Draft {
                let had_doors = event.doors_open_at.is_some();
                event
                    .update()
                    .starts_at(schedule.starts_at)
                    .ends_at(schedule.ends_at)
                    .doors_open_at(None::<Timestamp>)
                    .await?;
                seats::cap_holds_at_start(&SeatBook::open(id, false).await?).await?;
                let mut changed = vec!["starts_at".to_owned(), "ends_at".to_owned()];
                if had_doors {
                    changed.push("doors_open_at".to_owned());
                }
                EventUpdated {
                    event: event.clone(),
                    changed,
                    actor: actor.clone(),
                    silent,
                }
                .dispatch()
                .await?;
                return Ok(event);
            }
            if schedule.ends_at <= time::now() {
                return Err(EventsError::schedule("schedule_in_the_past"));
            }
            let transition = lifecycle::transition_for(EventVerb::Reschedule)?;
            transitions::apply(
                id,
                &transition,
                Ask {
                    actor: actor.clone(),
                    system,
                    reason: reason.clone(),
                    payload: Payload::new(),
                    silent,
                },
                Before::Move {
                    starts_at: schedule.starts_at,
                    ends_at: schedule.ends_at,
                },
            )
            .await?;
            let mut book = SeatBook::open(id, false).await?;
            seats::auto_promote(&mut book, None, false).await?;
            Ok(book.event)
        })
        .await
    }
}

fn date_of(value: &WallTime, zone: &str) -> String {
    match value {
        WallTime::At(at) => time::local_date(*at, zone),
        WallTime::Text(text) => text.trim().chars().take(10).collect(),
    }
}

/// The new schedule of a reschedule (the PHP `RescheduleEventAction::resolve`).
fn resolve(event: &Event, starts_at: &WallTime, ends_at: Option<&WallTime>) -> Result<ResolvedSchedule, EventsError> {
    let rules = EventsConfig::current().schedule_rules();
    let zone = event.timezone.clone();
    if event.all_day {
        let from = date_of(starts_at, &zone);
        let through = if let Some(ends) = ends_at {
            date_of(ends, &zone)
        } else {
            let days = if let (Some(first), Some(last)) = (event.starts_on, event.ends_on) {
                (last - first).get_days()
            } else {
                0
            };
            from.parse::<laravel::time::civil::Date>()
                .ok()
                .and_then(|first| first.checked_add(laravel::time::Span::new().days(days)).ok())
                .map_or_else(|| from.clone(), |day| day.to_string())
        };
        return time::resolve_schedule(&ScheduleInput::all_day(from, Some(through)), &zone, rules);
    }
    let input = if let Some(ends) = ends_at {
        ScheduleInput::starting(starts_at.clone()).ending(ends.clone())
    } else {
        let seconds = (event.ends_at.as_second() - event.starts_at.as_second()).abs();
        ScheduleInput::starting(starts_at.clone()).lasting(format!("PT{seconds}S"))
    };
    time::resolve_schedule(&input, &zone, rules)
}

/// Moves an event online, dropping the venue unless kept (the PHP `MoveEventOnlineAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct MoveEventOnline;

impl MoveEventOnline {
    /// Moves it to `url`.
    ///
    /// # Errors
    ///
    /// `invalid_event` (a bad URL, `event_finished`), `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        url: &str,
        keep_venue: bool,
        actor: Option<&ModelRef>,
        silent: bool,
    ) -> Result<Event, EventsError> {
        let url = input::online_url(Some(url))?.unwrap_or_default();
        let (id, actor) = (event.id, actor.cloned());
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, false).await?;
            let phase = lifecycle::phase_of(event.status.as_deref())?;
            if phase.is_terminal() {
                return Err(EventsError::event("event_finished"));
            }
            let venue = if keep_venue { event.venue_id } else { None };
            let mode = if venue.is_none() {
                AttendanceMode::Online
            } else {
                AttendanceMode::Mixed
            };
            if phase == EventPhase::Draft {
                let mut changed = Vec::new();
                if event.venue_id != venue {
                    changed.push("venue_id".to_owned());
                }
                if event.online_url_text().as_deref() != Some(url.as_str()) {
                    changed.push("online_url".to_owned());
                }
                if event.attendance_mode != mode {
                    changed.push("attendance_mode".to_owned());
                }
                event
                    .update()
                    .online_url(Some(url.clone()))
                    .venue_id(venue)
                    .attendance_mode(mode)
                    .await?;
                if !changed.is_empty() {
                    EventUpdated {
                        event: event.clone(),
                        changed,
                        actor: actor.clone(),
                        silent,
                    }
                    .dispatch()
                    .await?;
                }
                return Ok(event);
            }
            let sequence = event.sequence + 1;
            event
                .update()
                .online_url(Some(url.clone()))
                .venue_id(venue)
                .attendance_mode(mode)
                .moved_online_at(Some(time::now()))
                .sequence(sequence)
                .await?;
            EventMovedOnline {
                event: event.clone(),
                actor: actor.clone(),
                silent,
            }
            .dispatch()
            .await?;
            Ok(event)
        })
        .await
    }
}

/// Hands an event to another organizer (the PHP `TransferOrganizerAction`). With organizer-
/// scoped labels, the labels move to the new organizer's catalog; the old organizer may stay
/// as a co-host.
#[derive(Debug, Clone, Copy, Default)]
pub struct TransferOrganizer;

impl TransferOrganizer {
    /// Transfers it.
    ///
    /// # Errors
    ///
    /// `invalid_organizer` when the actor may not manage the new organizer's events,
    /// `event_not_found`, `event_trashed`.
    pub async fn execute(
        &self,
        event: &Event,
        organizer: &ModelRef,
        keep_as_host: bool,
        actor: Option<&ModelRef>,
    ) -> Result<Event, EventsError> {
        let organizer_id = host_key(organizer)?;
        if let Some(actor) = actor
            && !policy::model_allows(organizer, actor).await?
            && !policy::is_admin(Some(actor)).await
        {
            return Err(EventsError::InvalidOrganizer(crate::error::Message::new(
                "organizer_not_allowed",
            )));
        }
        let (id, organizer, actor) = (event.id, organizer.clone(), actor.cloned());
        seats::transaction(async move || {
            let mut event = seats::lock_event(id, false).await?;
            let previous = event.organizer();
            if previous == organizer {
                return Ok(event);
            }
            let tags = tags_for_rust_laravel::tags().await.map_err(super::tags::tag_error)?;
            let labels = if EventsConfig::current().tags_scoped_by_organizer() {
                Some(
                    tags.for_model(&event)
                        .map_err(super::tags::tag_error)?
                        .of(LABEL)
                        .await
                        .map_err(super::tags::tag_error)?,
                )
            } else {
                None
            };
            EventHost::query()
                .filter(EventHost::event_id.eq(id))
                .filter(EventHost::host_type.eq(organizer.kind.clone()))
                .filter(EventHost::host_id.eq(organizer_id))
                .delete()
                .await?;
            event
                .update()
                .organizer_type(organizer.kind.clone())
                .organizer_id(organizer_id)
                .await?;
            if let Some(labels) = labels.filter(|labels| !labels.is_empty()) {
                let catalog = tags
                    .tag_type(LABEL)
                    .map_err(super::tags::tag_error)?
                    .within(Some(&organizer), true);
                let mut moved = Vec::with_capacity(labels.len());
                for label in &labels {
                    let tag = catalog
                        .find_or_create(tags_for_rust_laravel::data::Localized::from(&label.name))
                        .await
                        .map_err(super::tags::tag_error)?;
                    moved.push(tags_for_rust_laravel::data::TagInput::Tag(Box::new(tag)));
                }
                tags.sync(&event, TagSelection::of(moved), Some(LABEL))
                    .await
                    .map_err(super::tags::tag_error)?;
            }
            if keep_as_host {
                super::hosts::write_co_host(&event, &previous, actor.as_ref()).await?;
            }
            OrganizerTransferred {
                event: event.clone(),
                from: previous,
                to: organizer.clone(),
                actor: actor.clone(),
            }
            .dispatch()
            .await?;
            Ok(event)
        })
        .await
    }
}

/// A poster refusal the client caused (the PHP `ErrorResponse` mapping of
/// `FileUnacceptableForBucket`, `DraftMediaNotFound` and `DraftMediaExpired`) is `invalid_poster`
/// with the fixed message; anything else, a disk or write failure above all, stays media-library's
/// own error, so it keeps its status and a server failure is reported.
fn poster_error(error: media_library_for_rust_laravel::MediaError) -> EventsError {
    use media_library_for_rust_laravel::MediaError;
    match error {
        MediaError::FileUnacceptableForBucket { .. }
        | MediaError::DraftMediaNotFound { .. }
        | MediaError::DraftMediaExpired { .. } => {
            EventsError::InvalidPoster(crate::error::Message::new("invalid_poster"))
        }
        other => EventsError::Framework(laravel::Error::from(other)),
    }
}

/// Sets, replaces or removes the event's poster (the PHP `SetPosterAction`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SetPoster;

impl SetPoster {
    /// A file, or a draft upload's token; neither removes the poster.
    ///
    /// # Errors
    ///
    /// `invalid_poster` when media-library refuses the file or the draft, `event_not_found`,
    /// `event_trashed`; a storage failure as it is (a server error, reported).
    pub async fn execute(
        &self,
        event: &Event,
        file: Option<FileSource>,
        draft: Option<&str>,
        actor: Option<&ModelRef>,
    ) -> Result<Event, EventsError> {
        let (id, draft, actor) = (event.id, draft.map(str::to_owned), actor.cloned());
        seats::transaction(async move || {
            let event = seats::lock_event(id, false).await?;
            Self::attach(&event, file.clone(), draft.as_deref(), actor.as_ref()).await?;
            Ok(event)
        })
        .await
    }

    pub(crate) async fn attach(
        event: &Event,
        file: Option<FileSource>,
        draft: Option<&str>,
        actor: Option<&ModelRef>,
    ) -> Result<(), EventsError> {
        let bucket = EventsConfig::current().poster_bucket.clone();
        let media = media_library_for_rust_laravel::ModelMedia::new(event.reference());
        if let Some(token) = draft {
            media.bind_draft(token, &bucket).await.map_err(poster_error)?;
        } else if let Some(file) = file {
            let add = match file {
                FileSource::Path(path) => AddMedia::from_path(path),
                FileSource::Bytes { bytes, name } => {
                    AddMedia::from_bytes(bytes, name.unwrap_or_else(|| "poster".to_owned()))
                }
                FileSource::Base64(data) => AddMedia::from_base64(data),
                FileSource::Disk { disk, path } => AddMedia::from_disk(disk, path),
                FileSource::Url(url) => AddMedia::from_url(url),
            };
            media.add(add.to_bucket(bucket.clone())).await.map_err(poster_error)?;
        } else {
            media.clear(&bucket).await.map_err(poster_error)?;
        }
        let poster = media.first(&bucket).await.map_err(poster_error)?;
        PosterChanged {
            event: event.clone(),
            poster,
            actor: actor.cloned(),
        }
        .dispatch()
        .await?;
        Ok(())
    }
}
