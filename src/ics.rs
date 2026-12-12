//! iCalendar files and feeds (the PHP `IcsWriter`, `IcsCalendar` and `Feeds`).

use laravel::db::col;
use package_toolkit_for_rust_laravel::reference::ModelRef;
use package_toolkit_for_rust_laravel::translation;
use translatable_for_rust_laravel::TranslatableApi;

use crate::NAMESPACE;
use crate::actions::events::{CATEGORY, LABEL};
use crate::config::EventsConfig;
use crate::data::EventFeedQuery;
use crate::enums::{EventPhase, RsvpStatus, Visibility};
use crate::error::EventsError;
use crate::models::{Event, Rsvp, Venue};
use crate::{lifecycle, text, time, urls};

const CRLF: &str = "\r\n";
const PRODID: &str = "-//Roundly Consulting//Events for Laravel//EN";

/// An iCalendar file (the PHP `IcsCalendar`): its text, a file name, and whether a browser
/// shows it (`inline`, the feeds) or downloads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcsCalendar {
    /// The `text/calendar` body.
    pub content: String,
    /// The file name.
    pub filename: String,
    /// Shown in place (feeds) rather than downloaded.
    pub inline: bool,
}

impl IcsCalendar {
    /// The `Content-Disposition` header (the name made safe).
    #[must_use]
    pub fn disposition(&self) -> String {
        let mut safe = String::new();
        let mut dash = false;
        for char in self.filename.chars() {
            if char.is_ascii_alphanumeric() || matches!(char, '.' | '_' | '-') {
                safe.push(char);
                dash = false;
            } else if !dash {
                safe.push('-');
                dash = true;
            }
        }
        format!(
            "{}; filename=\"{safe}\"",
            if self.inline { "inline" } else { "attachment" }
        )
    }
}

impl std::fmt::Display for IcsCalendar {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.content)
    }
}

/// The iCalendar text of `events` (drafts left out), for `viewer` (whose join links show).
///
/// # Errors
///
/// A database failure.
pub async fn write(events: &[Event], viewer: Option<&ModelRef>) -> Result<String, EventsError> {
    write_with(events, viewer, &[]).await
}

async fn write_with(events: &[Event], viewer: Option<&ModelRef>, headers: &[String]) -> Result<String, EventsError> {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        format!("PRODID:{PRODID}"),
        "CALSCALE:GREGORIAN".to_owned(),
    ];
    lines.extend(headers.iter().cloned());
    for event in events {
        if lifecycle::phase_of(event.status.as_deref())? != EventPhase::Draft {
            lines.extend(vevent(event, viewer).await?);
        }
    }
    lines.push("END:VCALENDAR".to_owned());
    let mut out = lines.iter().map(|line| fold(line)).collect::<Vec<_>>().join(CRLF);
    out.push_str(CRLF);
    Ok(out)
}

/// Escapes calendar text (the PHP `IcsWriter::text`).
#[must_use]
pub fn text_value(value: &str) -> String {
    escape(value)
}

async fn vevent(event: &Event, viewer: Option<&ModelRef>) -> Result<Vec<String>, EventsError> {
    let online = urls::online_url_for(event, viewer).await?;
    let page = urls::urls().await.event(event);
    let phase = lifecycle::phase_of(event.status.as_deref())?;
    let mut lines = vec![
        "BEGIN:VEVENT".to_owned(),
        format!("UID:{}", uid(event)),
        format!("DTSTAMP:{}", stamp(time::now())),
        format!("SEQUENCE:{}", event.sequence),
    ];
    if event.all_day {
        let (start, end) = match (event.starts_on, event.ends_on) {
            (Some(start), Some(end)) => (start, end),
            _ => crate::models::local_days(event.starts_at, event.ends_at, &event.timezone),
        };
        let end = end.tomorrow().unwrap_or(end);
        lines.push(format!("DTSTART;VALUE=DATE:{}", start.strftime("%Y%m%d")));
        lines.push(format!("DTEND;VALUE=DATE:{}", end.strftime("%Y%m%d")));
    } else {
        lines.push(format!("DTSTART:{}", stamp(event.starts_at)));
        lines.push(format!("DTEND:{}", stamp(event.ends_at)));
    }
    lines.push(format!("SUMMARY:{}", escape(&event.title_text())));
    lines.push(format!(
        "STATUS:{}",
        match phase {
            EventPhase::Postponed => "TENTATIVE",
            EventPhase::Cancelled => "CANCELLED",
            _ => "CONFIRMED",
        }
    ));
    if let Some(updated) = event.updated_at {
        lines.push(format!("LAST-MODIFIED:{}", stamp(updated)));
    }
    let mut description = text::strip_tags(&event.description_text().unwrap_or_default())
        .trim()
        .to_owned();
    if let Some(url) = &online
        && event.venue_id.is_some()
    {
        let join = translation::trans_with(&format!("{NAMESPACE}::feeds.join_online"), &[("url", url.as_str())]);
        format!("{description}\n\n{join}").trim().clone_into(&mut description);
    }
    if !description.is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape(&description)));
    }
    let venue = match event.venue_id {
        Some(id) => {
            Venue::query()
                .filter(Venue::id.eq(id))
                .filter(Venue::live())
                .first()
                .await?
        }
        None => None,
    };
    let location = match &venue {
        Some(venue) => Some(
            [venue.name_text(), venue.address_line()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        None => online.clone(),
    };
    if let Some(location) = location.filter(|location| !location.is_empty()) {
        lines.push(format!("LOCATION:{}", escape(&location)));
    }
    if let Some((latitude, longitude)) = venue.as_ref().and_then(Venue::coordinates) {
        lines.push(format!("GEO:{};{}", coordinate(latitude), coordinate(longitude)));
    }
    let url = page.or_else(|| if venue.is_none() { online.clone() } else { None });
    if let Some(url) = url {
        lines.push(format!("URL:{}", without_controls(&url)));
    }
    let categories = categories(event).await;
    if !categories.is_empty() {
        lines.push(format!(
            "CATEGORIES:{}",
            categories.iter().map(|name| escape(name)).collect::<Vec<_>>().join(",")
        ));
    }
    if let Some(organizer) = organizer(event).await? {
        lines.push(organizer);
    }
    lines.push("END:VEVENT".to_owned());
    Ok(lines)
}

fn uid(event: &Event) -> String {
    let host = app_url()
        .and_then(|url| url::Url::parse(&url).ok())
        .and_then(|url| url.host_str().map(str::to_owned))
        .filter(|host| !host.is_empty());
    format!("{}@{}", event.uuid, host.as_deref().unwrap_or("events-for-laravel"))
}

fn app_url() -> Option<String> {
    laravel::context::Context::current()?;
    Some(laravel::config().app.url.clone())
}

fn stamp(instant: laravel::time::Timestamp) -> String {
    instant
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string()
}

async fn categories(event: &Event) -> Vec<String> {
    let translatable = crate::input::translatable();
    let mut names: Vec<String> = Vec::new();
    for tag_type in [CATEGORY, LABEL] {
        let Ok(tags) = crate::actions::tags::of_type(event, tag_type).await else {
            continue;
        };
        let tags = if tag_type == CATEGORY {
            tags.into_iter().take(1).collect()
        } else {
            tags
        };
        for tag in tags {
            if let Some(name) = translatable.translate(&tag.name).filter(|name| !name.is_empty())
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }
    names
}

async fn organizer(event: &Event) -> Result<Option<String>, EventsError> {
    let hosts = crate::hosts::Hosts::current().await;
    let Some(organizer) = hosts.load_organizer(&event.organizer()).await? else {
        return Ok(None);
    };
    let Some(email) = organizer.email().filter(|email| text::is_email(email)) else {
        return Ok(None);
    };
    let name = organizer.name();
    let params = if name.is_empty() {
        String::new()
    } else {
        format!(";CN={}", param(&name, true))
    };
    Ok(Some(format!("ORGANIZER{params}:mailto:{}", param(&email, false))))
}

fn param(value: &str, quote: bool) -> String {
    let clean = without_controls(value).replace('"', "");
    if quote && (clean.contains(':') || clean.contains(';') || clean.contains(',')) {
        return format!("\"{clean}\"");
    }
    clean
}

fn coordinate(value: f64) -> String {
    let fixed = format!("{value:.6}");
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        fixed
    }
}

fn escape(value: &str) -> String {
    let value = value.replace("\r\n", "\n").replace('\r', "\n");
    let value: String = value
        .chars()
        .filter(|char| !matches!(*char as u32, 0x00..=0x08 | 0x0B..=0x1F | 0x7F))
        .collect();
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

fn without_controls(value: &str) -> String {
    value
        .chars()
        .filter(|char| !matches!(*char as u32, 0x00..=0x08 | 0x0A..=0x1F | 0x7F))
        .collect()
}

/// Folds a content line at 75 octets, never inside a character (RFC 5545 §3.1).
fn fold(line: &str) -> String {
    if line.len() <= 75 {
        return line.to_owned();
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut limit = 75;
    for char in line.chars() {
        if current.len() + char.len_utf8() > limit {
            chunks.push(std::mem::take(&mut current));
            limit = 74;
        }
        current.push(char);
    }
    chunks.push(current);
    chunks.join(&format!("{CRLF} "))
}

/// The public calendar feeds (the PHP `Feeds`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Feeds;

impl Feeds {
    fn headers(name: &str) -> Vec<String> {
        vec![
            "METHOD:PUBLISH".to_owned(),
            format!("X-WR-CALNAME:{}", escape(name)),
            "REFRESH-INTERVAL;VALUE=DURATION:PT1H".to_owned(),
            "X-PUBLISHED-TTL:PT1H".to_owned(),
        ]
    }

    /// The public feed: listed, published events not over yet, and recently cancelled ones,
    /// filtered by `query`.
    ///
    /// # Errors
    ///
    /// A database or tags failure.
    pub async fn public(&self, query: &EventFeedQuery) -> Result<IcsCalendar, EventsError> {
        let config = EventsConfig::current();
        let now = time::now();
        let live = lifecycle::values_in(&[EventPhase::Scheduled, EventPhase::Postponed, EventPhase::Rescheduled])?;
        let cancelled = lifecycle::values_in(&[EventPhase::Cancelled])?;
        let since = config.feed_keep_cancelled_for().sub_from(now);
        let mut filters = crate::visibility::Filters::default();
        filters.category.clone_from(&query.category);
        filters.label.clone_from(&query.label);
        filters.organizer.clone_from(&query.organizer);
        filters.venue = query.venue;
        let mut condition = crate::visibility::visible_condition(None).await?
            & Event::visibility.eq(Visibility::Public)
            & ((col("status").is_in(live) & Event::ends_at.gt(now))
                | (col("status").is_in(cancelled) & Event::cancelled_at.ge(since)));
        condition &= crate::visibility::filter_condition(&filters).await?;
        let events = Event::query()
            .filter(Event::live())
            .filter(condition)
            .order_by(Event::starts_at.asc())
            .limit(u64::try_from(config.feed_max_events.max(1)).unwrap_or(1))
            .get()
            .await?;
        let name = query.name.clone().unwrap_or_else(|| config.feed_name());
        Ok(IcsCalendar {
            content: write_with(&events, None, &Self::headers(&name)).await?,
            filename: "events.ics".to_owned(),
            inline: true,
        })
    }

    /// An attendee's own feed: the events they go to (private ones with `include_private`).
    ///
    /// # Errors
    ///
    /// A database failure.
    pub async fn of(&self, attendee: &ModelRef, include_private: bool) -> Result<IcsCalendar, EventsError> {
        let config = EventsConfig::current();
        let id = crate::hosts::host_key(attendee)?;
        let going = Rsvp::query()
            .filter(Rsvp::attendee_type.eq(attendee.kind.clone()))
            .filter(Rsvp::attendee_id.eq(id))
            .filter(Rsvp::status.eq(RsvpStatus::Going))
            .select_column(Rsvp::event_id);
        let statuses = lifecycle::values_in(&[
            EventPhase::Scheduled,
            EventPhase::Postponed,
            EventPhase::Rescheduled,
            EventPhase::Cancelled,
            EventPhase::Completed,
        ])?;
        let mut query = Event::query()
            .filter(Event::live())
            .filter(Event::id.is_in(going))
            .filter(col("status").is_in(statuses))
            .filter(Event::ends_at.gt(config.feed_keep_cancelled_for().sub_from(time::now())));
        if !include_private {
            query = query.filter(Event::visibility.ne(Visibility::Private));
        }
        let events = query
            .order_by(Event::starts_at.asc())
            .limit(u64::try_from(config.feed_max_events.max(1)).unwrap_or(1))
            .get()
            .await?;
        let name = translation::trans_with(
            &format!("{NAMESPACE}::feeds.personal_name"),
            &[("app", config.feed_name().as_str())],
        );
        Ok(IcsCalendar {
            content: write_with(&events, Some(attendee), &Self::headers(&name)).await?,
            filename: "my-events.ics".to_owned(),
            inline: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_folds_like_php() {
        assert_eq!(escape("a,b;c\\d\r\ne"), "a\\,b\\;c\\\\d\\ne");
        let line = format!("SUMMARY:{}", "é".repeat(60));
        let folded = fold(&line);
        assert!(folded.split("\r\n ").all(|part| part.len() <= 75));
        assert_eq!(folded.replace("\r\n ", ""), line);
        assert_eq!(coordinate(48.1), "48.1");
        assert_eq!(coordinate(17.0), "17");
    }
}
