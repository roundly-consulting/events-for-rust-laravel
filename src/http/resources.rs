//! The JSON shapes the API answers with (the PHP `Http\Resources`). No class name goes over the
//! wire: a host model renders through
//! [`reference::render`](package_toolkit_for_rust_laravel::reference::render) under its role
//! (`events.organizer`, `events.host`, `events.attendee`, `events.invitee`, `events.actor`,
//! `events.venue_owner`) as `{id, type}` with its registered alias, and the application swaps the
//! shape with its own `RenderReference`.

use std::collections::BTreeSet;

use laravel::time::Timestamp;
use money_for_rust_laravel::{Money, MoneyResource};
use package_toolkit_for_rust_laravel::reference::{self, ModelRef};
use serde_json::{Map, Value, json};

use crate::config::EventsConfig;
use crate::data::CheckInResult;
use crate::enums::{CheckInMethod, EventPhase, EventTagType, RsvpStatus};
use crate::error::EventsError;
use crate::hosts::Hosts;
use crate::models::{AdmissionTier, Event, EventHost, EventInvitation, Rsvp, Venue};
use crate::{lifecycle, policy, posters, time};

/// The roles a host model renders under.
pub mod roles {
    /// An event's organizer.
    pub const ORGANIZER: &str = "events.organizer";
    /// A co-host.
    pub const HOST: &str = "events.host";
    /// An attendee.
    pub const ATTENDEE: &str = "events.attendee";
    /// An invitee.
    pub const INVITEE: &str = "events.invitee";
    /// Who did something (invited, checked in).
    pub const ACTOR: &str = "events.actor";
    /// A venue's owner.
    pub const VENUE_OWNER: &str = "events.venue_owner";
}

fn local(instant: Option<Timestamp>, zone: &str) -> Value {
    instant.map_or(Value::Null, |instant| Value::String(time::iso_in(instant, zone)))
}

fn money(value: Option<&Money>) -> Value {
    match MoneyResource::from_option(value) {
        Ok(Some(resource)) => serde_json::to_value(resource).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// A host model under `role`, `null` when it is gone (a registered type whose row is missing).
pub(crate) async fn person(role: &str, model: Option<&ModelRef>, hosts: &Hosts) -> Result<Value, EventsError> {
    let Some(model) = model else {
        return Ok(Value::Null);
    };
    let (registered, alias) = if hosts.is_organizer_type(&model.kind) {
        (
            hosts.load_organizer(model).await?.is_some(),
            hosts.organizer_alias(&model.kind),
        )
    } else if hosts.is_attendee_type(&model.kind) {
        (
            hosts.load_attendee(model).await?.is_some(),
            hosts.attendee_alias(&model.kind),
        )
    } else {
        (true, model.kind.clone())
    };
    if !registered {
        return Ok(Value::Null);
    }
    let aliased = ModelRef::new(alias, model.id.clone());
    Ok(reference::render_one(role, &aliased).await?)
}

/// Who is looking (the PHP `Viewer`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Viewer {
    pub user: Option<ModelRef>,
    /// The events of a list the user manages (`None`: ask per event).
    managed: Option<BTreeSet<i64>>,
    /// The show route's extra fields (`hosts`, `viewer.can`).
    pub show: bool,
}

impl Viewer {
    pub(crate) const fn of(user: Option<ModelRef>, show: bool) -> Self {
        Self {
            user,
            managed: None,
            show,
        }
    }

    /// The viewer for a list: who manages which of `events`, in one query.
    pub(crate) async fn for_list(&self, events: &[Event]) -> Result<Self, EventsError> {
        let mut managed = BTreeSet::new();
        if let Some(user) = &self.user
            && !events.is_empty()
        {
            let ids: Vec<i64> = events.iter().map(|event| event.id).collect();
            managed = Event::query()
                .filter(crate::visibility::managed_condition(user).await?)
                .filter(Event::id.is_in(ids))
                .get()
                .await?
                .iter()
                .map(|event| event.id)
                .collect();
        }
        Ok(Self {
            user: self.user.clone(),
            managed: Some(managed),
            show: false,
        })
    }

    pub(crate) async fn manages(&self, event: &Event) -> Result<bool, EventsError> {
        match (&self.user, &self.managed) {
            (None, _) => Ok(false),
            (Some(_), Some(managed)) => Ok(managed.contains(&event.id)),
            (Some(user), None) => policy::manages(event, Some(user)).await,
        }
    }

    pub(crate) async fn rsvp(&self, event: &Event) -> Result<Option<Rsvp>, EventsError> {
        let Some(user) = &self.user else {
            return Ok(None);
        };
        let Ok(id) = crate::hosts::int_key(user) else {
            return Ok(None);
        };
        Ok(Rsvp::query()
            .filter(Rsvp::event_id.eq(event.id))
            .filter(Rsvp::attendee_type.eq(user.kind.clone()))
            .filter(Rsvp::attendee_id.eq(id))
            .first()
            .await?)
    }
}

/// The URLs of the mounted routes, `None` when the API isn't mounted.
pub(crate) async fn route_url(path: &str) -> Option<String> {
    if !super::is_mounted().await {
        return None;
    }
    let base = if laravel::context::Context::current().is_some() {
        laravel::config().app.url.clone()
    } else {
        String::new()
    };
    let prefix = EventsConfig::current().prefix();
    let prefix = if prefix.is_empty() {
        String::new()
    } else {
        format!("/{prefix}")
    };
    Some(format!("{}{prefix}{path}", base.trim_end_matches('/')))
}

fn tag(tag: &tags_for_rust_laravel::Tag) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("id".to_owned(), json!(tag.id));
    map.insert("slug".to_owned(), json!(tag.slug_text()));
    map.insert("name".to_owned(), json!(tag.name_text()));
    map.insert("color".to_owned(), json!(tag.color));
    map.insert("icon".to_owned(), json!(tag.icon));
    map
}

async fn category(event: &Event) -> Result<Value, EventsError> {
    let tags = crate::actions::tags::of_type(event, EventTagType::Category.as_str()).await?;
    let Some(first) = tags.first() else {
        return Ok(Value::Null);
    };
    let mut map = tag(first);
    let path: Vec<Value> = first
        .ancestors()
        .await
        .map_err(crate::actions::tags::tag_error)?
        .iter()
        .map(|ancestor| json!(ancestor.name_text().unwrap_or_default()))
        .collect();
    map.insert("path".to_owned(), Value::Array(path));
    Ok(Value::Object(map))
}

async fn poster(event: &Event) -> Result<Value, EventsError> {
    if posters::of(event).await.is_none() {
        return Ok(Value::Null);
    }
    let mut variants = Map::new();
    let sizes = EventsConfig::current()
        .poster_variant_sizes()
        .map_err(EventsError::InvalidConfiguration)?;
    for (name, _, _) in sizes {
        let url = posters::url(event, &name).await;
        variants.insert(name, json!(url));
    }
    Ok(json!({ "url": posters::url(event, "").await, "variants": variants }))
}

/// An event (the PHP `EventResource`).
#[allow(clippy::too_many_lines)]
pub(crate) async fn event(event: &Event, viewer: &Viewer, hosts: &Hosts) -> Result<Value, EventsError> {
    let manages = viewer.manages(event).await?;
    let rsvp = viewer.rsvp(event).await?;
    let going = rsvp.as_ref().is_some_and(|rsvp| rsvp.status == RsvpStatus::Going);
    let counts = manages || event.show_counts;
    let phase = lifecycle::phase_of(event.status.as_deref())?;
    let zone = event.timezone.as_str();
    let mut map = Map::new();
    map.insert("id".to_owned(), json!(event.uuid.to_string()));
    map.insert("slug".to_owned(), json!(event.slug_text()));
    map.insert("title".to_owned(), json!(event.title_text()));
    map.insert("description".to_owned(), json!(event.description_text()));
    map.insert("phase".to_owned(), json!(phase.as_str()));
    if manages {
        map.insert("status".to_owned(), json!(event.status.clone().unwrap_or_default()));
        map.insert("visibility".to_owned(), json!(event.visibility.as_str()));
    }
    map.insert("schema_status".to_owned(), json!(crate::json_ld::status(event, phase)));
    map.insert("attendance_mode".to_owned(), json!(event.attendance_mode.as_str()));
    map.insert("starts_at".to_owned(), local(Some(event.starts_at), zone));
    map.insert("ends_at".to_owned(), local(Some(event.ends_at), zone));
    map.insert("doors_open_at".to_owned(), local(event.doors_open_at, zone));
    map.insert("previous_starts_at".to_owned(), local(event.previous_starts_at, zone));
    map.insert("all_day".to_owned(), json!(event.all_day));
    map.insert("timezone".to_owned(), json!(event.timezone));
    map.insert(
        "starts_on".to_owned(),
        json!(event.starts_on.map(|day| day.to_string())),
    );
    map.insert("ends_on".to_owned(), json!(event.ends_on.map(|day| day.to_string())));
    let venue_value = match event.venue_id {
        Some(id) => match Venue::query().find(id).await? {
            Some(found) => venue(&found, None, hosts).await?,
            None => Value::Null,
        },
        None => Value::Null,
    };
    map.insert("venue".to_owned(), venue_value);
    map.insert(
        "online_url".to_owned(),
        if manages || going {
            json!(event.online_url_text())
        } else {
            Value::Null
        },
    );
    map.insert(
        "organizer".to_owned(),
        person(roles::ORGANIZER, Some(&event.organizer()), hosts).await?,
    );
    if viewer.show {
        let mut list = Vec::new();
        for host in EventHost::query()
            .filter(EventHost::event_id.eq(event.id))
            .order_by(EventHost::id.asc())
            .get()
            .await?
        {
            let rendered = person(roles::HOST, Some(&host.host()), hosts).await?;
            if !rendered.is_null() {
                list.push(rendered);
            }
        }
        map.insert("hosts".to_owned(), Value::Array(list));
    }
    map.insert("category".to_owned(), category(event).await?);
    let labels = crate::actions::tags::of_type(event, EventTagType::Label.as_str()).await?;
    map.insert(
        "labels".to_owned(),
        Value::Array(labels.iter().map(|label| Value::Object(tag(label))).collect()),
    );
    map.insert("poster".to_owned(), poster(event).await?);
    let mut tiers = Vec::new();
    for found in AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event.id))
        .filter(AdmissionTier::live())
        .order_by(AdmissionTier::position.asc())
        .order_by(AdmissionTier::id.asc())
        .get()
        .await?
    {
        if manages || !found.hidden {
            tiers.push(tier(&found, event, manages));
        }
    }
    map.insert("tiers".to_owned(), Value::Array(tiers));
    map.insert("capacity".to_owned(), json!(event.capacity));
    map.insert(
        "seats_left".to_owned(),
        if counts { json!(event.seats_left()) } else { Value::Null },
    );
    map.insert(
        "counts".to_owned(),
        if counts {
            let mut numbers = Map::new();
            numbers.insert("going".to_owned(), json!(event.going_count));
            numbers.insert("waitlisted".to_owned(), json!(event.waitlist_count));
            if manages {
                numbers.insert("interested".to_owned(), json!(event.interested_count));
            }
            Value::Object(numbers)
        } else {
            Value::Null
        },
    );
    let mut mine = Map::new();
    mine.insert(
        "rsvp".to_owned(),
        match &rsvp {
            Some(rsvp) => self::rsvp(rsvp, event, true, hosts).await?,
            None => Value::Null,
        },
    );
    if viewer.show {
        let can_rsvp = match &viewer.user {
            Some(user) => policy::allows("rsvp", Some(user), Some(event)).await?,
            None => false,
        };
        mine.insert(
            "can".to_owned(),
            json!({ "rsvp": can_rsvp, "manage": manages, "check_in": manages }),
        );
    }
    map.insert("viewer".to_owned(), Value::Object(mine));
    let uuid = event.uuid.to_string();
    let url = crate::urls::urls().await.event(event);
    map.insert(
        "links".to_owned(),
        json!({
            "self": route_url(&format!("/events/{uuid}")).await,
            "ics": route_url(&format!("/events/{uuid}/calendar.ics")).await,
            "url": url,
        }),
    );
    Ok(Value::Object(map))
}

/// A ticket type (the PHP `AdmissionTierResource`).
pub(crate) fn tier(tier: &AdmissionTier, event: &Event, manager: bool) -> Value {
    let zone = event.timezone.as_str();
    let mut map = Map::new();
    map.insert("id".to_owned(), json!(tier.id));
    map.insert("key".to_owned(), json!(tier.key));
    map.insert("name".to_owned(), json!(tier.name_text()));
    map.insert("description".to_owned(), json!(tier.description_text()));
    map.insert("price".to_owned(), money(tier.price_money().as_ref()));
    map.insert("free".to_owned(), json!(tier.is_free()));
    map.insert("capacity".to_owned(), json!(tier.capacity));
    map.insert(
        "seats_left".to_owned(),
        if manager || event.show_counts {
            json!(tier.seats_left())
        } else {
            Value::Null
        },
    );
    map.insert("on_sale".to_owned(), json!(tier.is_on_sale()));
    map.insert("sale_starts_at".to_owned(), local(tier.sale_starts_at, zone));
    map.insert("sale_ends_at".to_owned(), local(tier.sale_ends_at, zone));
    map.insert("min_party".to_owned(), json!(tier.min_party));
    map.insert("max_party".to_owned(), json!(tier.max_party));
    map.insert("position".to_owned(), json!(tier.position));
    if manager {
        map.insert("hidden".to_owned(), json!(tier.hidden));
    }
    Value::Object(map)
}

/// An RSVP (the PHP `RsvpResource`); `owner` is the attendee's own view.
pub(crate) async fn rsvp(rsvp: &Rsvp, event: &Event, owner: bool, hosts: &Hosts) -> Result<Value, EventsError> {
    let zone = event.timezone.as_str();
    let tier = match rsvp.tier_id {
        Some(id) => AdmissionTier::query().find(id).await?,
        None => None,
    };
    let mut map = Map::new();
    map.insert("id".to_owned(), json!(rsvp.id));
    map.insert("status".to_owned(), json!(rsvp.status.as_str()));
    map.insert("guests".to_owned(), json!(rsvp.guests));
    map.insert("party_size".to_owned(), json!(rsvp.party_size()));
    map.insert(
        "tier".to_owned(),
        tier.as_ref().map_or(
            Value::Null,
            |tier| json!({ "id": tier.id, "key": tier.key, "name": tier.name_text() }),
        ),
    );
    map.insert("note".to_owned(), json!(rsvp.note));
    map.insert(
        "waitlist_position".to_owned(),
        if rsvp.is_waitlisted() {
            json!(rsvp.waitlist_position().await?)
        } else {
            Value::Null
        },
    );
    map.insert("held_until".to_owned(), local(rsvp.held_until, zone));
    map.insert("amount".to_owned(), money(rsvp.amount_money().as_ref()));
    map.insert("checked_in_at".to_owned(), local(rsvp.checked_in_at, zone));
    map.insert("checked_in_guests".to_owned(), json!(rsvp.checked_in_guests));
    map.insert("responded_at".to_owned(), local(rsvp.responded_at, zone));
    if owner {
        let code = rsvp.check_in_code_text();
        map.insert(
            "payment_url".to_owned(),
            if rsvp.is_held() {
                json!(rsvp.payment_url)
            } else {
                Value::Null
            },
        );
        let qr = match &code {
            Some(_) => route_url(&format!("/events/{}/rsvp/qr.svg", event.uuid)).await,
            None => None,
        };
        map.insert("check_in_code".to_owned(), json!(code));
        map.insert("qr_url".to_owned(), json!(qr));
        return Ok(Value::Object(map));
    }
    map.insert(
        "attendee".to_owned(),
        person(roles::ATTENDEE, Some(&rsvp.attendee()), hosts).await?,
    );
    map.insert(
        "check_in_method".to_owned(),
        json!(rsvp.check_in_method.map(CheckInMethod::as_str)),
    );
    map.insert(
        "checked_in_by".to_owned(),
        person(roles::ACTOR, rsvp.checked_in_by().as_ref(), hosts).await?,
    );
    Ok(Value::Object(map))
}

/// A venue (the PHP `VenueResource`); `distance` is the near-me distance in km.
pub(crate) async fn venue(venue: &Venue, distance: Option<f64>, hosts: &Hosts) -> Result<Value, EventsError> {
    Ok(json!({
        "id": venue.id,
        "name": venue.name_text(),
        "slug": venue.slug,
        "address": {
            "street": venue.street,
            "city": venue.city,
            "region": venue.region,
            "postal_code": venue.postal_code,
            "country": venue.country_code,
            "formatted": venue.address_line(),
        },
        "coordinates": venue.coordinates().map(|(latitude, longitude)| json!({ "latitude": latitude, "longitude": longitude })),
        "timezone": venue.timezone,
        "capacity": venue.capacity,
        "owner": person(roles::VENUE_OWNER, venue.owner().as_ref(), hosts).await?,
        "distance_km": distance.map(|km| (km * 1000.0).round() / 1000.0),
        "deleted": venue.trashed(),
    }))
}

/// An invitation (the PHP `InvitationResource`).
pub(crate) async fn invitation(
    invitation: &EventInvitation,
    event: &Event,
    hosts: &Hosts,
) -> Result<Value, EventsError> {
    let zone = event.timezone.as_str();
    let phase = lifecycle::phase_of(event.status.as_deref())?;
    let expires = (phase != EventPhase::Postponed).then_some(event.starts_at);
    Ok(json!({
        "id": invitation.id,
        "status": invitation.status.as_str(),
        "invitee": person(roles::INVITEE, Some(&invitation.invitee()), hosts).await?,
        "invited_by": person(roles::ACTOR, invitation.invited_by().as_ref(), hosts).await?,
        "message": invitation.message,
        "expires_at": local(expires, zone),
        "responded_at": local(invitation.responded_at, zone),
        "sent_at": local(invitation.created_at, zone),
    }))
}

/// A check-in (the PHP `CheckInResultResource`).
pub(crate) async fn check_in(result: &CheckInResult, event: &Event, hosts: &Hosts) -> Result<Value, EventsError> {
    Ok(json!({
        "first_check_in": result.first_check_in,
        "guests": result.guests,
        "checked_in_at": time::iso_in(result.checked_in_at, &event.timezone),
        "method": result.method.as_str(),
        "attendee": person(roles::ATTENDEE, Some(&result.attendee), hosts).await?,
        "rsvp": rsvp(&result.rsvp, event, false, hosts).await?,
    }))
}
