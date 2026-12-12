//! Who sees which events, and the listing filters (the PHP `EventVisibility::scope`,
//! `EventManagers::scope` and the `Event` query scopes). Laravel Rust has no local scopes, so
//! each is a function returning a [`Condition`] on `events` — and nothing is applied behind
//! the caller's back: every query here states visibility and the trash explicitly.

use laravel::db::{Condition, col};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use tags_for_rust_laravel::data::TagSelection;
use tags_for_rust_laravel::{HostColumns, TagFilter};

use crate::actions::events::{CATEGORY, LABEL};
use crate::config::EventsConfig;
use crate::enums::{AttendanceMode, EventPhase, InvitationStatus, RsvpStatus, Visibility};
use crate::error::EventsError;
use crate::hosts::{Hosts, host_key};
use crate::models::{AdmissionTier, Event, EventHost, EventInvitation, Rsvp, Venue};
use crate::{lifecycle, policy, time};

fn nothing() -> Condition {
    Condition::from(laravel::db::raw!("1 = 0"))
}

fn everything() -> Condition {
    Condition::from(laravel::db::raw!("1 = 1"))
}

fn any(conditions: Vec<Condition>) -> Condition {
    conditions
        .into_iter()
        .reduce(|left, right| left | right)
        .unwrap_or_else(nothing)
}

/// The events `user` manages: organizes or co-hosts, directly or through an organizer they
/// manage (the PHP `managedBy` scope). An admin manages all.
///
/// # Errors
///
/// A host model failure.
pub async fn managed_condition(user: &ModelRef) -> Result<Condition, EventsError> {
    if policy::is_admin(Some(user)).await {
        return Ok(everything());
    }
    let hosts = Hosts::current().await;
    let mut managed = Vec::new();
    let mut seen_user_type = false;
    for (morph, ids) in hosts.managed_by(user).await? {
        seen_user_type |= morph == user.kind;
        managed.push(scoped(&morph, ids));
    }
    if !seen_user_type && let Ok(id) = host_key(user) {
        managed.push(scoped(&user.kind, vec![id]));
    }
    Ok(any(managed))
}

fn scoped(morph: &str, ids: Vec<crate::keys::HostKey>) -> Condition {
    let hosting = EventHost::query()
        .filter(EventHost::host_type.eq(morph.to_owned()))
        .filter(EventHost::host_id.is_in(ids.clone()))
        .select_column(EventHost::event_id);
    (Event::organizer_type.eq(morph.to_owned()) & Event::organizer_id.is_in(ids)) | Event::id.is_in(hosting)
}

/// The events `viewer` may see (the PHP `visibleTo` scope): published public or unlisted ones,
/// published private ones they are invited to or attend, and the ones they manage. Trashed
/// events are not excluded here; add [`Event::live`].
///
/// # Errors
///
/// A lifecycle or host model failure.
pub async fn visible_condition(viewer: Option<&ModelRef>) -> Result<Condition, EventsError> {
    if policy::is_admin(viewer).await {
        return Ok(everything());
    }
    let published = published_statuses()?;
    let open =
        col("status").is_in(published.clone()) & Event::visibility.is_in([Visibility::Public, Visibility::Unlisted]);
    let Some(viewer) = viewer else {
        return Ok(open);
    };
    let Ok(id) = host_key(viewer) else {
        return Ok(open);
    };
    let invited = EventInvitation::query()
        .filter(EventInvitation::invitee_type.eq(viewer.kind.clone()))
        .filter(EventInvitation::invitee_id.eq(id))
        .filter(EventInvitation::status.is_in([InvitationStatus::Pending, InvitationStatus::Accepted]))
        .select_column(EventInvitation::event_id);
    let attending = Rsvp::query()
        .filter(Rsvp::attendee_type.eq(viewer.kind.clone()))
        .filter(Rsvp::attendee_id.eq(id))
        .filter(col("status").is_in(policy::active_rsvp_statuses()))
        .select_column(Rsvp::event_id);
    let private = col("status").is_in(published)
        & Event::visibility.eq(Visibility::Private)
        & (Event::id.is_in(invited) | Event::id.is_in(attending));
    Ok(open | private | managed_condition(viewer).await?)
}

fn published_statuses() -> Result<Vec<String>, EventsError> {
    lifecycle::values_in(&[
        EventPhase::Scheduled,
        EventPhase::Postponed,
        EventPhase::Rescheduled,
        EventPhase::Cancelled,
        EventPhase::Completed,
    ])
}

/// Events in one of `phases` (the PHP `inPhase` scope).
///
/// # Errors
///
/// A lifecycle failure.
pub fn in_phase(phases: &[EventPhase]) -> Result<Condition, EventsError> {
    Ok(col("status").is_in(lifecycle::values_in(phases)?))
}

/// Published events: past the draft (the PHP `published` scope).
///
/// # Errors
///
/// A lifecycle failure.
pub fn published() -> Result<Condition, EventsError> {
    Ok(col("status").is_in(published_statuses()?))
}

/// Events `attendee` answered `status` for (the PHP `attendedBy` / `interestedBy`).
///
/// # Errors
///
/// `invalid_reference` for a non-integer key.
pub fn rsvp_of(attendee: &ModelRef, status: RsvpStatus) -> Result<Condition, EventsError> {
    let id = host_key(attendee)?;
    Ok(Event::id.is_in(
        Rsvp::query()
            .filter(Rsvp::attendee_type.eq(attendee.kind.clone()))
            .filter(Rsvp::attendee_id.eq(id))
            .filter(Rsvp::status.eq(status))
            .select_column(Rsvp::event_id),
    ))
}

/// What a listing narrows to (the PHP API filters and the feed query).
#[derive(Debug, Clone, Default)]
pub struct Filters {
    /// `upcoming`, `ongoing` or `past`.
    pub when: Option<String>,
    /// Ends after this instant.
    pub from: Option<laravel::time::Timestamp>,
    /// Starts before this instant.
    pub to: Option<laravel::time::Timestamp>,
    /// Takes place on this local date (`Y-m-d`).
    pub date: Option<laravel::time::civil::Date>,
    /// Within a radius: latitude, longitude, km.
    pub near: Option<(f64, f64, f64)>,
    /// In this category (or one below it).
    pub category: Option<String>,
    /// In any of these categories (or one below them): the API's `filter[category]=a,b`.
    pub categories: Vec<String>,
    /// Carrying this label.
    pub label: Option<String>,
    /// Carrying all of these labels.
    pub labels: Vec<String>,
    /// Organized by.
    pub organizer: Option<ModelRef>,
    /// At this venue.
    pub venue: Option<i64>,
    /// At one of these venues.
    pub venues: Vec<i64>,
    /// With one of these attendance modes.
    pub modes: Vec<AttendanceMode>,
    /// Only events without a priced ticket type.
    pub free: bool,
    /// Only events with seats left.
    pub available: bool,
    /// Title or description contains this.
    pub search: Option<String>,
    /// In one of these phases.
    pub phases: Vec<EventPhase>,
}

async fn tagged(filter: TagFilter, all: bool) -> Result<Condition, EventsError> {
    let host = HostColumns::of::<Event>();
    let result = if all {
        tags_for_rust_laravel::scopes::all(&host, &filter).await
    } else {
        tags_for_rust_laravel::scopes::any(&host, &filter).await
    };
    result.map_err(crate::actions::tags::tag_error)
}

/// The condition `filters` add.
///
/// # Errors
///
/// `invalid_event` / `invalid_venue` for a bad radius, a tags or translatable failure.
pub async fn filter_condition(filters: &Filters) -> Result<Condition, EventsError> {
    let now = time::now();
    let mut parts: Vec<Condition> = Vec::new();
    match filters.when.as_deref() {
        Some("upcoming") => parts.push(Event::starts_at.gt(now)),
        Some("ongoing") => parts.push(Event::starts_at.le(now) & Event::ends_at.gt(now)),
        Some("past") => parts.push(Event::ends_at.le(now)),
        _ => {}
    }
    if let Some(from) = filters.from {
        parts.push(Event::ends_at.gt(from));
    }
    if let Some(to) = filters.to {
        parts.push(Event::starts_at.lt(to));
    }
    if let Some(date) = filters.date {
        parts.push(Event::starts_on.le(date) & Event::ends_on.ge(date));
    }
    if let Some((latitude, longitude, km)) = filters.near {
        let ids: Vec<i64> = venues_near(latitude, longitude, km)
            .await?
            .iter()
            .map(|venue| venue.id)
            .collect();
        parts.push(at_venues(&ids));
    }
    let categories: Vec<String> = filters
        .category
        .iter()
        .chain(&filters.categories)
        .filter(|category| !category.trim().is_empty())
        .cloned()
        .collect();
    if !categories.is_empty() {
        parts.push(
            tagged(
                TagFilter::new(TagSelection::of(categories))
                    .of_type(CATEGORY)
                    .with_descendants(),
                false,
            )
            .await?,
        );
    }
    if let Some(label) = &filters.label {
        parts.push(tagged(TagFilter::new(TagSelection::of([label.clone()])).of_type(LABEL), false).await?);
    }
    if !filters.labels.is_empty() {
        parts.push(
            tagged(
                TagFilter::new(TagSelection::of(filters.labels.clone())).of_type(LABEL),
                true,
            )
            .await?,
        );
    }
    if let Some(organizer) = &filters.organizer {
        let id = host_key(organizer)?;
        parts.push(Event::organizer_type.eq(organizer.kind.clone()) & Event::organizer_id.eq(id));
    }
    let mut venues = filters.venues.clone();
    venues.extend(filters.venue);
    if !venues.is_empty() {
        parts.push(Event::venue_id.is_in(venues));
    }
    if !filters.modes.is_empty() {
        parts.push(Event::attendance_mode.is_in(filters.modes.clone()));
    }
    if filters.free {
        let priced = AdmissionTier::query()
            .filter(AdmissionTier::live())
            .filter(AdmissionTier::price.is_not_null())
            .select_column(AdmissionTier::event_id);
        parts.push(Event::id.is_not_in(priced));
    }
    if filters.available {
        parts.push(
            Event::capacity.is_null() | Condition::from(laravel::db::raw!("events.seats_taken < events.capacity")),
        );
    }
    if let Some(term) = filters.search.as_deref().map(str::trim).filter(|term| !term.is_empty()) {
        let search = translatable_for_rust_laravel::data::TranslationSearch::new(["title", "description"], term);
        let condition = translatable_for_rust_laravel::translatable()
            .await?
            .search_in::<Event>(&search)
            .map_err(|error| EventsError::usage(error.to_string()))?;
        parts.push(condition);
    }
    if !filters.phases.is_empty() {
        parts.push(in_phase(&filters.phases)?);
    }
    Ok(parts
        .into_iter()
        .reduce(|left, right| left & right)
        .unwrap_or_else(everything))
}

/// The listing a viewer browses: visible to them, listed, published, upcoming first.
///
/// # Errors
///
/// A database failure.
pub async fn browse(viewer: Option<&ModelRef>, filters: &Filters) -> Result<Vec<Event>, EventsError> {
    Ok(Event::query()
        .filter(Event::live())
        .filter(visible_condition(viewer).await?)
        .filter(Event::visibility.eq(Visibility::Public))
        .filter(published()?)
        .filter(filter_condition(filters).await?)
        .order_by(Event::starts_at.asc())
        .order_by(Event::id.asc())
        .get()
        .await?)
}

/// Every live event `viewer` may see.
///
/// # Errors
///
/// A database failure.
pub async fn visible_to(viewer: Option<&ModelRef>) -> Result<Vec<Event>, EventsError> {
    Ok(Event::query()
        .filter(Event::live())
        .filter(visible_condition(viewer).await?)
        .order_by(Event::starts_at.asc())
        .order_by(Event::id.asc())
        .get()
        .await?)
}

/// The live event with `slug` in any locale (or an old one from the history).
///
/// # Errors
///
/// A database failure.
pub async fn find_by_slug(slug: &str) -> Result<Option<Event>, EventsError> {
    use sluggable_for_rust_laravel::Sluggable;
    match Event::find_by_slug(slug).await {
        Ok(event) => Ok(event.filter(|event| !event.trashed())),
        Err(error) => Err(EventsError::usage(error.to_string())),
    }
}

/// The live venues within `km` of a point, nearest first (the PHP `Venue::near`): a bounding
/// box on the coordinates index narrows, the great-circle distance decides.
///
/// # Errors
///
/// `invalid_venue` (`venue_invalid_radius`) outside `(0, max_radius_km]` or for a bad point.
pub async fn venues_near(latitude: f64, longitude: f64, km: f64) -> Result<Vec<Venue>, EventsError> {
    let max = EventsConfig::current().max_radius_km;
    if km <= 0.0 || km > max || !km.is_finite() {
        return Err(EventsError::venue_with(
            "venue_invalid_radius",
            &[("max", &format_km(max))],
        ));
    }
    let center = geolocation_for_rust_laravel::Coordinates::new(latitude, longitude)
        .map_err(|_| EventsError::venue("venue_invalid_coordinates"))?;
    let boxed =
        geolocation_for_rust_laravel::within_radius("event_venues.latitude", "event_venues.longitude", &center, km)
            .map_err(|_| EventsError::venue("venue_invalid_coordinates"))?;
    let mut found: Vec<(f64, Venue)> = Venue::query()
        .filter(Venue::live())
        .filter(boxed)
        .get()
        .await?
        .into_iter()
        .filter_map(|venue| {
            let (lat, lng) = venue.coordinates()?;
            let distance = distance_km(latitude, longitude, lat, lng);
            (distance <= km).then_some((distance, venue))
        })
        .collect();
    found.sort_by(|left, right| left.0.total_cmp(&right.0).then(left.1.id.cmp(&right.1.id)));
    Ok(found.into_iter().map(|(_, venue)| venue).collect())
}

/// Events at one of `venues`. The keys come from the database and are printed as integers, never
/// bound: a radius can hold more venues than a driver takes parameters (65,535 on PostgreSQL and
/// MySQL, 32,766 on SQLite), and nothing a request typed reaches the SQL.
pub(crate) fn at_venues(venues: &[i64]) -> Condition {
    if venues.is_empty() {
        return Condition::from(laravel::db::raw!("1 = 0"));
    }
    let mut list = String::with_capacity(venues.len() * 8);
    for (index, id) in venues.iter().enumerate() {
        if index > 0 {
            list.push(',');
        }
        list.push_str(&id.to_string());
    }
    let sql = format!("events.venue_id in ({list})");
    Condition::from(laravel::db::raw!(laravel::db::sqlx::AssertSqlSafe(sql)))
}

/// The great-circle distance in km (the PHP `DistanceExpression`, earth radius 6371 km).
#[must_use]
pub fn distance_km(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    let half_lat = (lat2 - lat1).to_radians() / 2.0;
    let half_lng = (lng2 - lng1).to_radians() / 2.0;
    let a = half_lat.sin().powi(2) + lat1.to_radians().cos() * lat2.to_radians().cos() * half_lng.sin().powi(2);
    2.0 * 6371.0 * a.sqrt().min(1.0).asin()
}

fn format_km(value: f64) -> String {
    let text = format!("{value}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}
