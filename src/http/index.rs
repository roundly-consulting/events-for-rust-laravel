//! `GET events` (the PHP `EventIndexQuery`): the allowed `filter[…]`s and sorts over the events a
//! viewer may list. Each filter's condition is worked out first (some need the database), then
//! the query builder applies the ones the request names and rejects unknown keys.

use std::fmt::Write as _;

use laravel::db::sqlx::AssertSqlSafe;
use laravel::db::{Builder, Condition};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use query_builder_for_rust_laravel::{
    AllowedFilter, AllowedSort, FilterInput, FilterValueShape, QueryBuilder, QueryBuilderRequest, ShapedValue, Sort,
    SortDirection,
};

use crate::config::EventsConfig;
use crate::enums::{AttendanceMode, EventPhase, RsvpStatus};
use crate::error::{EventsError, Message};
use crate::hosts::Hosts;
use crate::models::Event;
use crate::visibility::{self, Filters};
use crate::{time, visibility::venues_near};

const FILTERS: [&str; 15] = [
    "mine",
    "when",
    "from",
    "to",
    "date",
    "near",
    "category",
    "labels",
    "organizer",
    "venue",
    "mode",
    "free",
    "available",
    "search",
    "status",
];

fn invalid(filter: &str) -> EventsError {
    EventsError::InvalidQuery(Message::with("query_invalid_value", &[("filter", filter)]))
}

fn invalid_near() -> EventsError {
    EventsError::InvalidQuery(Message::new("query_invalid_near"))
}

/// The first value as text (the PHP `first()`).
fn first(value: &FilterInput, filter: &str) -> Result<String, EventsError> {
    value.texts().into_iter().next().ok_or_else(|| invalid(filter))
}

/// The values joined back with commas (the PHP `joined()`).
fn joined(value: &FilterInput) -> String {
    value.texts().join(",")
}

/// A boolean value (the PHP `truthy()` after the `booleans` conversion).
fn truthy(value: &FilterInput, filter: &str) -> Result<bool, EventsError> {
    let text = first(value, filter)?;
    if FilterValueShape::Boolean.matches(&text)
        && let ShapedValue::Bool(flag) = FilterValueShape::Boolean.cast(&text)
    {
        return Ok(flag);
    }
    Err(invalid(filter))
}

/// `filter[near]=lat,lng[,km]` (the PHP `near()`).
fn near(request: &QueryBuilderRequest) -> Result<Option<(f64, f64, f64)>, EventsError> {
    let Some(value) = request.filter("near") else {
        return Ok(None);
    };
    let parts = value.texts();
    if parts.iter().all(String::is_empty) {
        return Ok(None);
    }
    let numbers: Vec<f64> = parts
        .iter()
        .map(|part| crate::http::input::number(&serde_json::Value::String(part.clone())))
        .collect::<Option<Vec<f64>>>()
        .ok_or_else(invalid_near)?;
    if !(2..=3).contains(&numbers.len()) {
        return Err(invalid_near());
    }
    let config = EventsConfig::current();
    let (latitude, longitude) = (numbers[0], numbers[1]);
    let radius = numbers.get(2).copied().unwrap_or(config.default_radius_km);
    if !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
        || radius <= 0.0
        || radius > config.max_radius_km
    {
        return Err(invalid_near());
    }
    Ok(Some((latitude, longitude, radius)))
}

/// The organizer an `alias:key` names, without loading it (the PHP `organizerReference`).
fn organizer(value: &str, hosts: &Hosts) -> Result<ModelRef, EventsError> {
    let (alias, key) = value
        .split_once(':')
        .filter(|(alias, key)| !alias.is_empty() && !key.is_empty())
        .ok_or_else(EventsError::unknown_alias)?;
    if key.len() > 18 || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(EventsError::unknown_alias());
    }
    let id: i64 = key.parse().map_err(|_| EventsError::unknown_alias())?;
    hosts.organizer_ref(alias, id)
}

/// Each requested filter's condition.
async fn conditions(
    request: &QueryBuilderRequest,
    zone: &str,
    hosts: &Hosts,
) -> Result<Vec<(String, Condition)>, EventsError> {
    let mut out = Vec::new();
    let mut push = |name: &str, condition: Condition| out.push((name.to_owned(), condition));
    for (name, value) in request.filters() {
        let mut filters = Filters::default();
        match name.as_str() {
            "when" => match first(&value, "when")?.as_str() {
                when @ ("upcoming" | "ongoing" | "past") => filters.when = Some(when.to_owned()),
                _ => return Err(invalid("when")),
            },
            "from" => filters.from = Some(time::to_utc(&joined(&value).into(), zone)?),
            "to" => filters.to = Some(time::to_utc(&joined(&value).into(), zone)?),
            "date" => {
                let date = first(&value, "date")?;
                let parsed = (date.len() == 10)
                    .then(|| date.parse::<laravel::time::civil::Date>().ok())
                    .flatten()
                    .ok_or_else(|| invalid("date"))?;
                filters.date = Some(parsed);
            }
            "category" => filters.category = Some(joined(&value)),
            "labels" => filters.labels = value.texts(),
            "organizer" => filters.organizer = Some(organizer(&joined(&value), hosts)?),
            "venue" => {
                for id in value.texts() {
                    match id.parse::<i64>() {
                        Ok(id) if id > 0 => filters.venues.push(id),
                        _ => return Err(invalid("venue")),
                    }
                }
            }
            "mode" => {
                for mode in value.texts() {
                    filters
                        .modes
                        .push(AttendanceMode::from_value(&mode).ok_or_else(|| invalid("mode"))?);
                }
            }
            "free" => filters.free = truthy(&value, "free")?,
            "available" => filters.available = truthy(&value, "available")?,
            "search" => filters.search = Some(joined(&value)),
            "status" => {
                for phase in value.texts() {
                    filters
                        .phases
                        .push(EventPhase::from_value(&phase).ok_or_else(|| invalid("status"))?);
                }
            }
            // `mine` is read by the request, `near` before the others; unknown keys are the
            // query builder's to refuse.
            _ => continue,
        }
        if name == "category" {
            filters.category = filters.category.filter(|category| !category.is_empty());
        }
        push(&name, visibility::filter_condition(&filters).await?);
    }
    Ok(out)
}

/// `starts_at` / `created_at`, then the key (the PHP `column()` sort).
struct ColumnSort(&'static str);

impl Sort<Event> for ColumnSort {
    fn apply(&self, query: Builder<Event>, direction: SortDirection, _property: &str) -> Builder<Event> {
        let (column, id) = (
            laravel::db::col(format!("events.{}", self.0)),
            laravel::db::col("events.id"),
        );
        match direction {
            SortDirection::Ascending => query.order_by(column.asc()).order_by(id.asc()),
            SortDirection::Descending => query.order_by(column.desc()).order_by(id.desc()),
        }
    }
}

/// Going counts: an organizer's own list sorts by the real count; the public list by the count
/// it may show.
struct PopularitySort {
    managed: bool,
}

impl Sort<Event> for PopularitySort {
    fn apply(&self, query: Builder<Event>, direction: SortDirection, _property: &str) -> Builder<Event> {
        let ascending = direction == SortDirection::Ascending;
        let query = match (self.managed, ascending) {
            (true, true) => query.order_by(laravel::db::col("events.going_count").asc()),
            (true, false) => query.order_by(laravel::db::col("events.going_count").desc()),
            (false, true) => {
                query.order_by(laravel::db::raw!("case when show_counts then going_count else 0 end").asc())
            }
            (false, false) => {
                query.order_by(laravel::db::raw!("case when show_counts then going_count else 0 end").desc())
            }
        };
        query.order_by(laravel::db::col("events.starts_at").asc())
    }
}

/// Nearest venue first: the venues' order, worked out beforehand.
struct DistanceSort {
    ranked: Vec<i64>,
}

impl Sort<Event> for DistanceSort {
    fn apply(&self, query: Builder<Event>, direction: SortDirection, _property: &str) -> Builder<Event> {
        // Keys from the database, printed as integers: nothing a request typed reaches the SQL.
        let mut cases = String::new();
        for (rank, id) in self.ranked.iter().enumerate() {
            let _ = write!(cases, " when {id} then {rank}");
        }
        let sql = if cases.is_empty() {
            "0".to_owned()
        } else {
            format!("case events.venue_id{cases} else {} end", self.ranked.len())
        };
        let order = laravel::db::raw!(AssertSqlSafe(sql));
        match direction {
            SortDirection::Ascending => query.order_by(order.asc()),
            SortDirection::Descending => query.order_by(order.desc()),
        }
    }
}

/// The base query: the viewer's own list (`mine`), or what is public and published.
async fn base(viewer: Option<&ModelRef>, mine: Option<&str>) -> Result<Builder<Event>, EventsError> {
    let query = Event::query().filter(Event::live());
    let Some(mine) = mine else {
        return Ok(query
            .filter(visibility::visible_condition(viewer).await?)
            .filter(Event::visibility.eq(crate::enums::Visibility::Public))
            .filter(visibility::published()?));
    };
    let Some(viewer) = viewer else {
        return Ok(query.filter(Event::id.lt(0_i64)));
    };
    let own = match mine {
        "organizing" => visibility::managed_condition(viewer).await?,
        "attending" => visibility::rsvp_of(viewer, RsvpStatus::Going)?,
        _ => visibility::rsvp_of(viewer, RsvpStatus::Interested)?,
    };
    Ok(query
        .filter(visibility::visible_condition(Some(viewer)).await?)
        .filter(own))
}

/// The query of `GET events` for `request`.
///
/// # Errors
///
/// `invalid_query` for a bad filter value, an unknown filter or sort, or a distance sort
/// without `filter[near]`.
pub(crate) async fn query(
    request: &laravel::http::Request,
    viewer: Option<&ModelRef>,
    mine: Option<&str>,
    zone: &str,
    hosts: &Hosts,
) -> Result<Builder<Event>, super::Failure> {
    let parsed = QueryBuilderRequest::from_request(request);
    let point = near(&parsed)?;
    let mut conditions = conditions(&parsed, zone, hosts).await?;
    let ranked = match point {
        Some((latitude, longitude, km)) => {
            let venues = venues_near(latitude, longitude, km).await?;
            let ids: Vec<i64> = venues.iter().map(|venue| venue.id).collect();
            conditions.push(("near".to_owned(), Event::venue_id.is_in(ids.clone())));
            Some(ids)
        }
        None => None,
    };
    let distance_asked = parsed.sorts().iter().any(|sort| sort.property == "distance");
    if distance_asked && ranked.is_none() {
        return Err(EventsError::BadQuery(Message::new("distance_needs_near")).into());
    }
    let filters: Vec<AllowedFilter<Event>> = FILTERS
        .iter()
        .map(|name| {
            let condition = conditions
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, condition)| condition.clone());
            AllowedFilter::scope(*name, move |_| condition.clone().unwrap_or_else(everything))
        })
        .collect();
    let sorts = vec![
        AllowedSort::custom("starts_at", ColumnSort("starts_at")),
        AllowedSort::custom("created_at", ColumnSort("created_at")),
        AllowedSort::custom(
            "popularity",
            PopularitySort {
                managed: mine == Some("organizing"),
            },
        ),
        AllowedSort::custom(
            "distance",
            DistanceSort {
                ranked: ranked.unwrap_or_default(),
            },
        ),
    ];
    QueryBuilder::new(base(viewer, mine).await?, request)
        .allowed_filters(filters)
        .allowed_sorts(sorts)
        .default_sort("starts_at")
        .build()
        .map_err(|error| super::Failure::Other(error.into()))
}

fn everything() -> Condition {
    Event::id.gt(i64::MIN)
}
