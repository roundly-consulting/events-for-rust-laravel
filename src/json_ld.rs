//! schema.org structured data (the PHP `EventJsonLd`).

use serde_json::{Map, Value, json};
use translatable_for_rust_laravel::TranslatableApi;

use crate::actions::events::LABEL;
use crate::config::EventsConfig;
use crate::enums::{EventPhase, Visibility};
use crate::error::EventsError;
use crate::models::{AdmissionTier, Event, Venue};
use crate::{lifecycle, posters, text, time, urls};

const SCHEMA: &str = "https://schema.org/";

/// Inserts `value` unless it is null, an empty string or an empty list/object (the PHP
/// `array_filter`).
fn put(map: &mut Map<String, Value>, key: &str, value: Value) {
    let empty = match &value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    };
    if !empty {
        map.insert(key.to_owned(), value);
    }
}

fn text_or_null(value: Option<String>) -> Value {
    value.map_or(Value::Null, Value::String)
}

/// The `Event` of a published event that may show it (public; unlisted when configured), else
/// `None`.
///
/// # Errors
///
/// A database failure.
pub async fn for_event(event: &Event) -> Result<Option<Value>, EventsError> {
    let config = EventsConfig::current();
    let phase = lifecycle::phase_of(event.status.as_deref())?;
    let emits = phase != EventPhase::Draft
        && match event.visibility {
            Visibility::Public => true,
            Visibility::Unlisted => config.json_ld_unlisted,
            Visibility::Private => false,
        };
    if !emits {
        return Ok(None);
    }
    let url = urls::urls().await.event(event);
    let mut data = Map::new();
    put(&mut data, "@context", json!("https://schema.org"));
    put(&mut data, "@type", json!(config.json_ld_type));
    put(&mut data, "name", json!(event.title_text()));
    put(&mut data, "description", text_or_null(description(event)));
    put(&mut data, "startDate", json!(date(event, event.starts_at, true)));
    put(&mut data, "endDate", json!(date(event, event.ends_at, false)));
    let door = match (event.all_day, event.doors_open_at) {
        (false, Some(doors)) => Some(time::iso_in(doors, &event.timezone)),
        _ => None,
    };
    put(&mut data, "doorTime", text_or_null(door));
    put(
        &mut data,
        "eventStatus",
        json!(format!("{SCHEMA}{}", status(event, phase))),
    );
    let previous = match (phase, event.previous_starts_at) {
        (EventPhase::Rescheduled, Some(previous)) => Some(date(event, previous, true)),
        _ => None,
    };
    put(&mut data, "previousStartDate", text_or_null(previous));
    put(
        &mut data,
        "eventAttendanceMode",
        json!(event.attendance_mode.schema_org()),
    );
    put(&mut data, "location", location(event, url.as_deref(), &config).await?);
    put(&mut data, "image", images(event).await);
    put(&mut data, "offers", offers(event, url.as_deref()).await?);
    put(&mut data, "organizer", organizer(event, &config).await?);
    put(&mut data, "keywords", text_or_null(keywords(event).await));
    put(&mut data, "url", text_or_null(url));
    Ok(Some(Value::Object(data)))
}

fn description(event: &Event) -> Option<String> {
    let text = text::squish(&text::strip_tags(&event.description_text().unwrap_or_default()));
    (!text.is_empty()).then(|| text::trim_width(&text, 300))
}

fn date(event: &Event, moment: laravel::time::Timestamp, start: bool) -> String {
    if event.all_day {
        if start {
            return moment
                .to_zoned_datetime(time::zone(&event.timezone))
                .strftime("%Y-%m-%d")
                .to_string();
        }
        return event
            .ends_on
            .unwrap_or_else(|| crate::models::local_days(event.starts_at, event.ends_at, &event.timezone).1)
            .strftime("%Y-%m-%d")
            .to_string();
    }
    time::iso_in(moment, &event.timezone)
}

/// The schema.org status name (the PHP `EventJsonLd::status`).
#[must_use]
pub fn status(event: &Event, phase: EventPhase) -> &'static str {
    match phase {
        EventPhase::Postponed => "EventPostponed",
        EventPhase::Rescheduled => "EventRescheduled",
        EventPhase::Cancelled => "EventCancelled",
        _ if event.moved_online_at.is_some() => "EventMovedOnline",
        _ => "EventScheduled",
    }
}

async fn location(event: &Event, url: Option<&str>, config: &EventsConfig) -> Result<Value, EventsError> {
    let mut places = Vec::new();
    if let Some(id) = event.venue_id
        && let Some(venue) = Venue::query()
            .filter(Venue::id.eq(id))
            .filter(Venue::live())
            .first()
            .await?
    {
        places.push(place(&venue));
    }
    let online = event.online_url_text();
    let virtual_url = if config.json_ld_expose_online_url && online.is_some() {
        online.clone()
    } else {
        url.map(str::to_owned)
    };
    if online.is_some()
        && let Some(virtual_url) = virtual_url
    {
        places.push(json!({"@type": "VirtualLocation", "url": virtual_url}));
    }
    Ok(match places.len() {
        0 => Value::Null,
        1 => places.remove(0),
        _ => Value::Array(places),
    })
}

fn place(venue: &Venue) -> Value {
    let mut address = Map::new();
    address.insert("@type".to_owned(), json!("PostalAddress"));
    for (key, value) in [
        ("streetAddress", &venue.street),
        ("addressLocality", &venue.city),
        ("addressRegion", &venue.region),
        ("postalCode", &venue.postal_code),
        ("addressCountry", &venue.country_code),
    ] {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            address.insert(key.to_owned(), json!(value));
        }
    }
    let address = if address.len() > 1 {
        Value::Object(address)
    } else {
        json!(venue.address_line())
    };
    let mut place = Map::new();
    place.insert("@type".to_owned(), json!("Place"));
    place.insert("name".to_owned(), json!(venue.name_text()));
    place.insert("address".to_owned(), address);
    if let Some((latitude, longitude)) = venue.coordinates() {
        place.insert(
            "geo".to_owned(),
            json!({"@type": "GeoCoordinates", "latitude": latitude, "longitude": longitude}),
        );
    }
    Value::Object(place)
}

async fn images(event: &Event) -> Value {
    if posters::of(event).await.is_none() {
        return Value::Array(Vec::new());
    }
    let mut urls: Vec<String> = Vec::new();
    for variant in ["square", "landscape", "wide"] {
        if let Some(url) = posters::url(event, variant).await
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    json!(urls)
}

async fn offers(event: &Event, url: Option<&str>) -> Result<Value, EventsError> {
    let tiers: Vec<AdmissionTier> = AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event.id))
        .filter(AdmissionTier::live())
        .filter(AdmissionTier::hidden.eq(false))
        .order_by(AdmissionTier::position.asc())
        .order_by(AdmissionTier::id.asc())
        .get()
        .await?;
    let currency = crate::input::default_currency();
    if tiers.is_empty() {
        let mut offer = Map::new();
        offer.insert("@type".to_owned(), json!("Offer"));
        offer.insert("price".to_owned(), json!("0"));
        offer.insert("priceCurrency".to_owned(), json!(currency));
        let sold_out = event.is_full() && !event.waitlist;
        offer.insert(
            "availability".to_owned(),
            json!(format!("{SCHEMA}{}", if sold_out { "SoldOut" } else { "InStock" })),
        );
        if let Some(url) = url {
            offer.insert("url".to_owned(), json!(url));
        }
        return Ok(json!([Value::Object(offer)]));
    }
    let offers = tiers
        .iter()
        .map(|tier| {
            let price = tier.price_money();
            let mut offer = Map::new();
            offer.insert("@type".to_owned(), json!("Offer"));
            offer.insert("name".to_owned(), json!(tier.name_text()));
            offer.insert(
                "price".to_owned(),
                json!(match &price {
                    Some(price) if !price.is_zero() => price.to_decimal(),
                    _ => "0".to_owned(),
                }),
            );
            offer.insert(
                "priceCurrency".to_owned(),
                json!(
                    price
                        .as_ref()
                        .map_or_else(|| currency.clone(), |price| price.currency().code().to_owned())
                ),
            );
            offer.insert(
                "availability".to_owned(),
                json!(format!("{SCHEMA}{}", availability(event, tier))),
            );
            if let Some(from) = tier.sale_starts_at {
                offer.insert("validFrom".to_owned(), json!(time::iso_in(from, &event.timezone)));
            }
            if let Some(through) = tier.sale_ends_at {
                offer.insert("validThrough".to_owned(), json!(time::iso_in(through, &event.timezone)));
            }
            if let Some(url) = url {
                offer.insert("url".to_owned(), json!(url));
            }
            Value::Object(offer)
        })
        .collect();
    Ok(Value::Array(offers))
}

fn availability(event: &Event, tier: &AdmissionTier) -> &'static str {
    let now = time::now();
    if tier.sale_starts_at.is_some_and(|starts| starts > now) {
        return "PreOrder";
    }
    if tier.sale_ends_at.is_some_and(|ends| ends <= now) {
        return "SoldOut";
    }
    if tier.seats_left().is_some_and(|left| left <= 0) || event.is_full() {
        "SoldOut"
    } else {
        "InStock"
    }
}

async fn organizer(event: &Event, config: &EventsConfig) -> Result<Value, EventsError> {
    let hosts = crate::hosts::Hosts::current().await;
    let Some(organizer) = hosts.load_organizer(&event.organizer()).await? else {
        return Ok(Value::Null);
    };
    let mut data = Map::new();
    data.insert("@type".to_owned(), json!(config.json_ld_organizer_type));
    let name = organizer.name();
    if !name.is_empty() {
        data.insert("name".to_owned(), json!(name));
    }
    if let Some(url) = organizer.url().filter(|url| !url.is_empty()) {
        data.insert("url".to_owned(), json!(url));
    }
    Ok(Value::Object(data))
}

async fn keywords(event: &Event) -> Option<String> {
    let translatable = crate::input::translatable();
    let names: Vec<String> = crate::actions::tags::of_type(event, LABEL)
        .await
        .ok()?
        .iter()
        .filter_map(|tag| translatable.translate(&tag.name))
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The `<script type="application/ld+json">` tag of `data` (the PHP `events::json-ld` view and
/// `@eventJsonLd`): `json_encode` with `JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS |
/// JSON_HEX_QUOT`, unescaped slashes and unicode, so no title can close the script tag.
#[must_use]
pub fn script_tag(data: &Value) -> String {
    format!(
        "<script type=\"application/ld+json\">{}</script>",
        hex_escaped(&data.to_string())
    )
}

/// The event's script tag, or an empty string when it shows no structured data (the PHP
/// `Event::renderJsonLd`).
///
/// # Errors
///
/// A database failure.
pub async fn render(event: &Event) -> Result<String, EventsError> {
    Ok(for_event(event)
        .await?
        .map_or_else(String::new, |data| script_tag(&data)))
}

/// Rewrites compact JSON as PHP's hex flags print it: inside strings `<`, `>`, `&`, `'` and an
/// escaped `"` become `\u003C`, `\u003E`, `\u0026`, `\u0027` and `\u0022`; U+2028 and U+2029
/// are escaped as PHP does by default.
fn hex_escaped(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let (mut in_string, mut escaped) = (false, false);
    for character in json.chars() {
        if escaped {
            escaped = false;
            if character == '"' {
                out.pop();
                out.push_str("\\u0022");
            } else {
                out.push(character);
            }
            continue;
        }
        match character {
            '\\' if in_string => {
                escaped = true;
                out.push(character);
            }
            '"' => {
                in_string = !in_string;
                out.push(character);
            }
            '<' if in_string => out.push_str("\\u003C"),
            '>' if in_string => out.push_str("\\u003E"),
            '&' if in_string => out.push_str("\\u0026"),
            '\'' if in_string => out.push_str("\\u0027"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(character),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_tag_escapes_like_php_hex_flags() {
        let data = json!({"name": "</script><b>\"Rock\" & 'roll'</b>", "url": "https://example.com/a/b", "line": "a\u{2028}b"});
        assert_eq!(
            script_tag(&data),
            "<script type=\"application/ld+json\">{\"name\":\"\\u003C/script\\u003E\\u003Cb\\u003E\\u0022Rock\\u0022 \\u0026 \\u0027roll\\u0027\\u003C/b\\u003E\",\"url\":\"https://example.com/a/b\",\"line\":\"a\\u2028b\"}</script>"
        );
    }
}
