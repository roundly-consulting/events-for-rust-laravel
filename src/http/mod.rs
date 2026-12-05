//! The opt-in JSON API (`EVENTS_ROUTES=true`, the PHP twin's `routes/events.php` and
//! controllers), under `EVENTS_ROUTES_PREFIX`.
//!
//! Reads allow guests (the visibility rule applies: a hidden event is a `404`) and see the
//! signed-in user when there is one; writes answer `401` without one. A package error answers
//! `{message, code}` with its status (a refused transition adds `denials`, a refused check-in
//! its `reason`); invalid input answers `422 {message, code: validation_failed, errors}`.
//!
//! The provider mounts the routes once it knows the user type
//! ([`EventsServiceProvider::api`](crate::EventsServiceProvider::api)). To mount them yourself:
//!
//! ```ignore
//! route.prefix("/api").middleware(MyAuth).group(events_for_rust_laravel::http::routes::<User>);
//! ```

mod index;
pub(crate) mod input;
mod resources;

use std::sync::Arc;

use laravel::auth::{Authenticatable, Authenticate, RequestGuard};
use laravel::container::Registrar;
use laravel::http::middleware::Throttle;
use laravel::http::{Json, Middleware, Next, Request, Response};
use laravel::model::Model;
use laravel::routing::{Params, Router};
use media_library_for_rust_laravel::data::FileSource;
use money_for_rust_laravel::{Currency, Money};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use serde_json::{Map, Value, json};
use tags_for_rust_laravel::data::TagInput;

pub use resources::roles;

use crate::config::EventsConfig;
use crate::data::{
    CreateEventData, EventFeedQuery, TierData, TierRef, UpdateEventData, UpdateTierData, UpdateVenueData, VenueData,
    Who,
};
use crate::enums::{AttendanceMode, GuestList, RsvpResponse, RsvpStatus, Visibility};
use crate::error::{EventsError, Message};
use crate::hosts::Hosts;
use crate::input::{Address, Localized, PriceInput};
use crate::manager::EventHandle;
use crate::models::{AdmissionTier, Event, Rsvp, Venue};
use crate::time::{ScheduleInput, WallTime};
use crate::{policy, seats};
use input::{Input, Invalid, Rule, Validated};
use resources::Viewer;

/// A user type the API can serve: its key is a bigint, as the event tables store host keys.
pub trait ApiUser: Authenticatable + Model<Key = i64> + Clone + Send + Sync + 'static {}

impl<U: Authenticatable + Model<Key = i64> + Clone + Send + Sync + 'static> ApiUser for U {}

/// Marks that the provider mounted the API (resource links point at it).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mounted;

/// Whether the API is mounted in the running application.
pub(crate) async fn is_mounted() -> bool {
    laravel::context::Context::current().is_some() && laravel::resolve::<Mounted>().await.is_ok()
}

/// Every route: the reads and the writes, without authentication middleware (each write still
/// answers `401` without a signed-in user).
pub fn routes<U: ApiUser>(route: &mut Router) {
    read_routes::<U>(route);
    write_routes::<U>(route);
}

/// The reads: open to guests.
pub fn read_routes<U: ApiUser>(route: &mut Router) {
    route.get("/events", events_index::<U>);
    route.get("/events/feed.ics", feed).middleware(FeedThrottle);
    route.get("/events/{event}", events_show::<U>);
    route
        .get("/events/{event}/calendar.ics", events_calendar::<U>)
        .middleware(FeedThrottle);
    route.get("/events/{event}/tiers", tiers_index::<U>);
    route.get("/events/{event}/attendees", attendees_index::<U>);
    route.get("/events/{event}/hosts", hosts_index::<U>);
    route.get("/event-venues", venues_index::<U>);
    route.get("/event-venues/{venue}", venues_show::<U>);
    route
        .post("/event-invitations/accept", invitations_accept::<U>)
        .middleware(RsvpThrottle);
    route
        .post("/event-invitations/decline", invitations_decline::<U>)
        .middleware(RsvpThrottle);
}

/// The writes: never without a signed-in user.
pub fn write_routes<U: ApiUser>(route: &mut Router) {
    route.post("/events", events_store::<U>);
    route.patch("/events/{event}", events_update::<U>);
    route.delete("/events/{event}", events_destroy::<U>);
    route.post("/events/{event}/restore", events_restore::<U>);
    route.post("/events/{event}/publish", status_publish::<U>);
    route.post("/events/{event}/unpublish", status_unpublish::<U>);
    route.post("/events/{event}/postpone", status_postpone::<U>);
    route.post("/events/{event}/reschedule", status_reschedule::<U>);
    route.post("/events/{event}/cancel", status_cancel::<U>);
    route.post("/events/{event}/complete", status_complete::<U>);
    route.post("/events/{event}/move-online", status_move_online::<U>);
    route.put("/events/{event}/poster", poster_update::<U>);
    route.delete("/events/{event}/poster", poster_destroy::<U>);
    route.post("/events/{event}/tiers", tiers_store::<U>);
    route.post("/events/{event}/tiers/reorder", tiers_reorder::<U>);
    route.patch("/events/{event}/tiers/{tier}", tiers_update::<U>);
    route.delete("/events/{event}/tiers/{tier}", tiers_destroy::<U>);
    route.get("/events/{event}/rsvp", rsvp_show::<U>);
    route.get("/events/{event}/rsvp/qr.svg", rsvp_qr::<U>);
    route
        .put("/events/{event}/rsvp", rsvp_update::<U>)
        .middleware(RsvpThrottle);
    route
        .delete("/events/{event}/rsvp", rsvp_destroy::<U>)
        .middleware(RsvpThrottle);
    route.post("/events/{event}/attendees", attendees_store::<U>);
    route.patch("/events/{event}/attendees/{rsvp}", attendees_update::<U>);
    route.delete("/events/{event}/attendees/{rsvp}", attendees_destroy::<U>);
    route.post("/events/{event}/attendees/{rsvp}/check-in", attendees_check_in::<U>);
    route.delete(
        "/events/{event}/attendees/{rsvp}/check-in",
        attendees_undo_check_in::<U>,
    );
    route
        .post("/events/{event}/check-ins", check_ins_store::<U>)
        .middleware(CheckInThrottle);
    route.get("/events/{event}/waitlist", waitlist_index::<U>);
    route.post("/events/{event}/waitlist/promote", waitlist_promote::<U>);
    route.post("/events/{event}/hosts", hosts_store::<U>);
    route.delete("/events/{event}/hosts/{host}", hosts_destroy::<U>);
    route.get("/events/{event}/invitations", invitations_index::<U>);
    route.post("/events/{event}/invitations", invitations_store::<U>);
    route.delete("/events/{event}/invitations/{invitee}", invitations_destroy::<U>);
    route.post("/event-venues", venues_store::<U>);
    route.patch("/event-venues/{venue}", venues_update::<U>);
    route.delete("/event-venues/{venue}", venues_destroy::<U>);
    route.post("/event-venues/{venue}/geocode", venues_geocode::<U>);
}

fn per_minute(limit: i64) -> u32 {
    u32::try_from(limit.max(1)).unwrap_or(u32::MAX)
}

macro_rules! throttle {
    ($name:ident, $field:ident, $bucket:literal) => {
        /// A per-minute throttle read per request, so the routes mount before the config exists.
        #[derive(Debug, Clone, Copy)]
        struct $name;

        impl Middleware for $name {
            async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
                Throttle::per_minute(per_minute(EventsConfig::current().$field))
                    .bucket($bucket)
                    .handle(request, next)
                    .await
            }
        }
    };
}

throttle!(ApiThrottle, rate_limit_api, "events-api");
throttle!(RsvpThrottle, rate_limit_rsvp, "events-rsvp");
throttle!(CheckInThrottle, rate_limit_check_in, "events-check-in");
throttle!(FeedThrottle, rate_limit_feeds, "events-feeds");

/// Finds the user of a request the session doesn't know (the PHP `UseConfiguredGuard`): the
/// request guard `api_via` named, asked on the reads too, so guests still get through.
#[package_toolkit_for_rust_laravel::async_trait]
trait FindsUser: Send + Sync {
    async fn find(&self, request: &Request) -> laravel::Result<Option<ModelRef>>;
}

struct GuardUser<G>(std::marker::PhantomData<fn() -> G>);

#[package_toolkit_for_rust_laravel::async_trait]
impl<G: RequestGuard> FindsUser for GuardUser<G>
where
    G::User: ApiUser,
{
    async fn find(&self, request: &Request) -> laravel::Result<Option<ModelRef>> {
        let guard = laravel::resolve::<G>().await?;
        Ok(guard.user(request).await?.map(|user| ModelRef::of(&user)))
    }
}

fn prefix(config: &EventsConfig) -> String {
    format!("/{}", config.prefix())
}

/// Mounts the API in the `web` group (the session guard sees the user); with
/// `EVENTS_ROUTES_AUTH`, the writes run behind `Authenticate`.
pub(crate) fn register<U: ApiUser>(app: &mut Registrar, config: &EventsConfig) {
    app.instance(Mounted);
    let prefix = prefix(config);
    let auth = config.routes_auth;
    app.routing().web(move |route| {
        route.prefix(&prefix).middleware(ApiThrottle).group(|route| {
            read_routes::<U>(route);
            if auth {
                route.middleware(Authenticate).group(write_routes::<U>);
            } else {
                write_routes::<U>(route);
            }
        });
    });
}

/// Mounts the API behind the request guard `G` (API tokens), stateless: reads see the user `G`
/// finds; with `EVENTS_ROUTES_AUTH`, the writes run behind `Authenticate::via::<G>()`.
pub(crate) fn register_via<U: ApiUser, G: RequestGuard<User = U>>(app: &mut Registrar, config: &EventsConfig) {
    app.instance(Mounted);
    let prefix = prefix(config);
    let auth = config.routes_auth;
    app.instance_as(Arc::new(GuardUser::<G>(std::marker::PhantomData)) as Arc<dyn FindsUser>);
    app.routing().routes(move |route| {
        route.prefix(&prefix).middleware(ApiThrottle).group(|route| {
            read_routes::<U>(route);
            if auth {
                route.middleware(Authenticate::via::<G>()).group(write_routes::<U>);
            } else {
                write_routes::<U>(route);
            }
        });
    });
}

/// Why a request failed.
pub(crate) enum Failure {
    /// A path segment the PHP route pattern refuses: Laravel's "route not found" `404`.
    NoRoute(String),
    Events(EventsError),
    Invalid(Invalid),
    Other(laravel::Error),
}

impl From<EventsError> for Failure {
    fn from(error: EventsError) -> Self {
        match error {
            EventsError::Framework(inner) => match inner.downcast_ref::<EventsError>() {
                Some(events) => Self::Events(events.clone()),
                None => Self::Other(inner),
            },
            other => Self::Events(other),
        }
    }
}

impl From<laravel::Error> for Failure {
    fn from(error: laravel::Error) -> Self {
        Self::from(EventsError::lift(error))
    }
}

impl From<Invalid> for Failure {
    fn from(invalid: Invalid) -> Self {
        Self::Invalid(invalid)
    }
}

type Outcome = Result<Response, Failure>;

fn json(status: u16, body: &Value) -> Response {
    Response::new(Json(body.clone())).with_status(status)
}

fn data(status: u16, body: Value) -> Response {
    let mut wrapped = Map::new();
    wrapped.insert("data".to_owned(), body);
    Response::new(Json(Value::Object(wrapped))).with_status(status)
}

fn no_content() -> Response {
    Response::new("").with_status(204)
}

/// The error's body (the PHP `ErrorResponse::from`).
pub(crate) fn error_response(error: &EventsError) -> Response {
    let (status, code, message) = match error {
        EventsError::Tags(_, code) => (422, *code, Message::new(code).text()),
        other => (other.status(), other.error_code(), other.to_string()),
    };
    let mut body = Map::new();
    body.insert("message".to_owned(), json!(message));
    body.insert("code".to_owned(), json!(code));
    if !error.denials().is_empty() || matches!(error, EventsError::TransitionDenied { .. }) {
        body.insert("denials".to_owned(), json!(error.denials()));
    }
    if let Some(reason) = error.check_in_refusal() {
        body.insert("reason".to_owned(), json!(reason.as_str()));
    }
    let response = json(status, &Value::Object(body));
    match error {
        EventsError::TransitionThrottled { retry_after, .. } if *retry_after > 0 => {
            response.with_header("Retry-After", retry_after.to_string())
        }
        _ => response,
    }
}

/// The handler's answer: a package error becomes `{message, code}`.
fn respond(outcome: Outcome) -> laravel::Result<Response> {
    match outcome {
        Ok(response) => Ok(response),
        Err(Failure::Events(error)) if error.is_client_error() => Ok(error_response(&error)),
        // A wrapped framework error keeps its own status (a media-library 404, a database 500).
        Err(Failure::Events(error)) => Err(crate::error::framework(error)),
        Err(Failure::Invalid(invalid)) => Ok(json(422, &invalid.body())),
        Err(Failure::Other(error)) => Err(error),
        Err(Failure::NoRoute(path)) => Ok(json(
            404,
            &json!({ "message": format!("The route {} could not be found.", path.trim_start_matches('/')) }),
        )),
    }
}

/// The query string as PHP reads it: `a[b]=c` and `a[]=c` nest.
///
/// Bounded as PHP bounds `$_GET`: at most [`MAX_QUERY_VARS`] parameters, and a key nested deeper
/// than [`MAX_QUERY_NESTING`] drops its whole parameter (`max_input_nesting_level`), so neither
/// the parse nor [`listify`] can recurse past that depth however long the key is.
fn query_values(request: &Request) -> Map<String, Value> {
    query_values_of(request.uri().query().unwrap_or_default())
}

fn query_values_of(raw: &str) -> Map<String, Value> {
    let mut values = Map::new();
    for (key, value) in form_urlencoded::parse(raw.as_bytes()).take(MAX_QUERY_VARS) {
        let value = Value::String(value.into_owned());
        let (name, rest) = match key.find('[') {
            Some(at) => (key[..at].to_owned(), key[at..].to_owned()),
            None => (key.into_owned(), String::new()),
        };
        if name.is_empty() {
            continue;
        }
        // One past the limit is enough to know the key is too deep: the rest isn't collected.
        let parts: Vec<String> = rest
            .split('[')
            .skip(1)
            .take(MAX_QUERY_NESTING + 1)
            .map(|part| part.trim_end_matches(']').to_owned())
            .collect();
        if parts.len() > MAX_QUERY_NESTING {
            values.remove(&name);
            continue;
        }
        insert(&mut values, &name, &parts, value);
    }
    values
}

fn insert(map: &mut Map<String, Value>, name: &str, parts: &[String], value: Value) {
    let Some((next, rest)) = parts.split_first() else {
        map.insert(name.to_owned(), value);
        return;
    };
    let entry = map.entry(name.to_owned()).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(child) = entry {
        let key = if next.is_empty() {
            child.len().to_string()
        } else {
            next.clone()
        };
        insert(child, &key, rest, value);
    }
}

/// How many query parameters a request may send (PHP's `max_input_vars`).
const MAX_QUERY_VARS: usize = 1000;

/// How deep a query key may nest (PHP's `max_input_nesting_level`).
const MAX_QUERY_NESTING: usize = 64;

/// A `{"0": a, "1": b}` map from the query string as the list PHP sees.
fn listify(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sequential = !map.is_empty() && map.keys().enumerate().all(|(index, key)| key == &index.to_string());
            if sequential {
                Value::Array(map.into_iter().map(|(_, value)| listify(value)).collect())
            } else {
                Value::Object(map.into_iter().map(|(key, value)| (key, listify(value))).collect())
            }
        }
        other => other,
    }
}

/// One API request: who asks, and the registered host types.
struct Call {
    user: Option<ModelRef>,
    hosts: Arc<Hosts>,
    path: String,
}

impl Call {
    async fn new<U: ApiUser>(request: &Request) -> Result<Self, Failure> {
        let mut user = request.user::<U>().await?.map(|user| ModelRef::of(&user));
        if user.is_none()
            && let Ok(finder) = laravel::resolve::<dyn FindsUser>().await
        {
            user = finder.find(request).await?;
        }
        Ok(Self {
            user,
            hosts: Hosts::current().await,
            path: request.uri().path().to_owned(),
        })
    }

    /// The signed-in user, else `401` (the PHP `RequireSignedInUser`).
    fn actor(&self) -> Result<ModelRef, Failure> {
        self.user
            .clone()
            .ok_or_else(|| Failure::Other(laravel::abort_with(401, "Unauthenticated.")))
    }

    /// The event a path names, visible to the user (the PHP `Controller::event`).
    async fn event(&self, uuid: &str, with_trashed: bool) -> Result<Event, Failure> {
        // The PHP route only matches a uuid (`whereUuid`); anything else is no route at all.
        let Ok(parsed) = uuid.parse::<laravel::str::Uuid>() else {
            return Err(Failure::NoRoute(self.path.clone()));
        };
        let mut query = Event::query().filter(Event::uuid.eq(parsed));
        if !with_trashed {
            query = query.filter(Event::live());
        }
        match query.first().await? {
            Some(event) if policy::can_view(&event, self.user.as_ref()).await? => Ok(event),
            _ => Err(EventsError::not_found_event().into()),
        }
    }

    /// The manager's handle on `event`, acting as the user.
    fn handle(&self, event: &Event) -> Result<EventHandle, Failure> {
        let actor = self.actor()?;
        Ok(crate::events().of(event).by(Some(&actor)))
    }

    async fn allows(&self, ability: &str, event: &Event) -> Result<bool, Failure> {
        Ok(policy::allows(ability, self.user.as_ref(), Some(event)).await?)
    }

    async fn show(&self, event: &Event, status: u16) -> Outcome {
        let fresh = Event::query().find(event.id).await?.unwrap_or_else(|| event.clone());
        let viewer = Viewer::of(self.user.clone(), true);
        Ok(data(status, resources::event(&fresh, &viewer, &self.hosts).await?))
    }

    /// A `{type, id}` body reference, loaded (the PHP `resolvePerson`).
    async fn person(&self, input: &Validated, field: &str, kind: Kind) -> Result<ModelRef, Failure> {
        let alias = input.text(&format!("{field}.type")).unwrap_or_default();
        let key = input
            .get(&format!("{field}.id"))
            .and_then(input::scalar_text)
            .unwrap_or_default();
        Ok(resolve(&self.hosts, kind, &alias, &key).await?)
    }
}

/// Which host types a reference may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Organizer,
    Attendee,
    Person,
}

/// The existing host model an alias and key name (the PHP `MorphAliases::resolve`).
async fn resolve(hosts: &Hosts, kind: Kind, alias: &str, key: &str) -> Result<ModelRef, EventsError> {
    if key.is_empty() || key.len() > 18 || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(EventsError::unknown_alias());
    }
    let id: i64 = key.parse().map_err(|_| EventsError::unknown_alias())?;
    if matches!(kind, Kind::Organizer | Kind::Person)
        && let Ok(reference) = hosts.organizer_ref(alias, id)
    {
        return match hosts.load_organizer(&reference).await? {
            Some(_) => Ok(reference),
            None => Err(EventsError::unknown_alias()),
        };
    }
    if matches!(kind, Kind::Attendee | Kind::Person)
        && let Ok(reference) = hosts.attendee_ref(alias, id)
    {
        return match hosts.load_attendee(&reference).await? {
            Some(_) => Ok(reference),
            None => Err(EventsError::unknown_alias()),
        };
    }
    Err(EventsError::unknown_alias())
}

/// The `alias:key` a path segment names (the PHP `MorphAliases::split`).
fn split(reference: &str) -> Result<(&str, &str), EventsError> {
    reference
        .split_once(':')
        .filter(|(alias, key)| !alias.is_empty() && !key.is_empty())
        .ok_or_else(EventsError::unknown_alias)
}

/// The validated input: the body over the query string (PHP's `$request->input()`).
fn validate(request: &Request, rules: impl FnOnce(&mut Input)) -> Result<Validated, Failure> {
    let mut values = match listify(Value::Object(query_values(request))) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if !matches!(request.method().as_str(), "GET" | "HEAD") {
        let body: Map<String, Value> = request.parse().unwrap_or_default();
        values.extend(body);
    }
    let mut input = Input::new(values);
    rules(&mut input);
    Ok(input.finish()?)
}

/// `{type, id}`: a reference to a host model (the PHP `EventsRequest::reference`).
fn reference_rules(
    input: &mut Input,
    field: &'static str,
    required: bool,
    type_field: &'static str,
    id_field: &'static str,
) {
    input.rules(
        field,
        &[
            if required { Rule::Required } else { Rule::Sometimes },
            Rule::Keys(&["type", "id"]),
        ],
    );
    input.rules(type_field, &[Rule::RequiredWith(field), Rule::Str, Rule::Alias]);
    input.rules(id_field, &[Rule::RequiredWith(field), Rule::Max(255), Rule::Scalar]);
}

fn localized(value: Option<&Value>) -> Option<Localized> {
    match value? {
        Value::String(text) => Some(Localized::Text(text.clone())),
        Value::Object(map) => Some(Localized::Locales(
            map.iter()
                .filter_map(|(locale, text)| text.as_str().map(|text| (locale.clone(), text.to_owned())))
                .collect(),
        )),
        _ => None,
    }
}

fn wall(input: &Validated, field: &str) -> Option<WallTime> {
    input.text(field).map(WallTime::from)
}

/// A price and its currency (the PHP `EventsRequest::price`).
fn price(amount: Option<String>, currency: Option<String>) -> Result<Option<PriceInput>, EventsError> {
    let Some(amount) = amount else {
        return Ok(None);
    };
    let Some(currency) = currency else {
        return Ok(Some(PriceInput::Major(amount)));
    };
    let invalid = || EventsError::tier("tier_invalid_price");
    let currency = Currency::of(&currency).map_err(|_| invalid())?;
    Ok(Some(PriceInput::Money(
        Money::of_major(&amount, &currency).map_err(|_| invalid())?,
    )))
}

fn enum_value<T>(input: &Validated, field: &str, parse: fn(&str) -> Option<T>) -> Option<T> {
    input.text(field).as_deref().and_then(parse)
}

const RESPONSES: &[&str] = &["going", "interested", "not_going"];
const STATUSES: &[&str] = &["going", "held", "waitlisted", "interested", "not_going", "expired"];
const VISIBILITIES: &[&str] = &["public", "unlisted", "private"];
const MODES: &[&str] = &["offline", "online", "mixed"];
const GUEST_LISTS: &[&str] = &["hidden", "attendees", "public"];
const MINE: &[&str] = &["organizing", "attending", "interested"];

/// A segment that must be a positive key of at most 18 digits.
fn key_of(segment: &str) -> Option<i64> {
    (!segment.is_empty() && segment.len() <= 18 && segment.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| segment.parse().ok())
        .flatten()
}

// ---- events ----

async fn events_index<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(events_index_call::<U>(&request).await)
}

async fn events_index_call<U: ApiUser>(request: &Request) -> Outcome {
    let call = Call::new::<U>(request).await?;
    let max = usize::try_from(EventsConfig::current().max_per_page).unwrap_or(100);
    let input = validate(request, |input| {
        input.rules("filter", &[Rule::Nullable, Rule::Array]);
        input.rules("filter.mine", &[Rule::Nullable, Rule::Str, Rule::In(MINE)]);
        input.rules("tz", &[Rule::Nullable, Rule::Timezone]);
        input.rules(
            "per_page",
            &[Rule::Nullable, Rule::Integer, Rule::Min(1), Rule::Max(max)],
        );
    })?;
    let mine = input.text("filter.mine");
    let zone = input.text("tz").unwrap_or_else(|| EventsConfig::current().app_zone());
    let per_page = u64::try_from(input.int("per_page").unwrap_or(15)).unwrap_or(15);
    let page = index::query(request, call.user.as_ref(), mine.as_deref(), &zone, &call.hosts)
        .await?
        .paginate(per_page)
        .await?
        .with_query_string();
    let viewer = Viewer::of(call.user.clone(), false).for_list(page.items()).await?;
    let mut rendered = Vec::with_capacity(page.items().len());
    for event in page.items() {
        rendered.push(resources::event(event, &viewer, &call.hosts).await?);
    }
    let mut rendered = rendered.into_iter();
    let page = page.map(|_| rendered.next().unwrap_or(Value::Null));
    Ok(json(200, &serde_json::to_value(page).map_err(laravel::Error::from)?))
}

async fn events_store<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(events_store_call::<U>(&request).await)
}

#[allow(clippy::too_many_lines)]
async fn events_store_call<U: ApiUser>(request: &Request) -> Outcome {
    let call = Call::new::<U>(request).await?;
    let user = call.actor()?;
    let input = validate(request, |input| {
        input.rules("title", &[Rule::Required, Rule::Text(200)]);
        input.rules("description", &[Rule::Nullable, Rule::Text(20_000)]);
        reference_rules(input, "organizer", false, "organizer.type", "organizer.id");
        input.rules(
            "venue_id",
            &[Rule::Nullable, Rule::Integer, Rule::Min(1), Rule::Prohibits("venue")],
        );
        input.rules("venue", &[Rule::Nullable, Rule::Array]);
        input.rules("venue.name", &[Rule::RequiredWith("venue"), Rule::Text(200)]);
        for (field, max) in [
            ("venue.street", 255),
            ("venue.city", 255),
            ("venue.region", 255),
            ("venue.postal_code", 32),
        ] {
            input.rules(field, &[Rule::Nullable, Rule::Str, Rule::Max(max)]);
        }
        input.rules("venue.country", &[Rule::Nullable, Rule::Str, Rule::Size(2)]);
        input.rules("venue.coordinates", &[Rule::Nullable, Rule::Coordinates]);
        input.rules("venue.timezone", &[Rule::Nullable, Rule::Timezone]);
        input.rules("online_url", &[Rule::Nullable, Rule::Str, Rule::Max(2048)]);
        input.rules("attendance_mode", &[Rule::Nullable, Rule::In(MODES)]);
        input.rules("visibility", &[Rule::Nullable, Rule::In(VISIBILITIES)]);
        input.rules("timezone", &[Rule::Nullable, Rule::Timezone]);
        input.rules(
            "starts_at",
            &[
                Rule::RequiredWithout("all_day_from"),
                Rule::Nullable,
                Rule::Str,
                Rule::Max(64),
            ],
        );
        input.rules("ends_at", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.rules("duration", &[Rule::Nullable, Rule::Str, Rule::Max(32)]);
        input.rules("all_day_from", &[Rule::Nullable, Rule::Date]);
        input.rules("all_day_through", &[Rule::Nullable, Rule::Date]);
        input.rules("doors_open_at", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.rules(
            "capacity",
            &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(10_000_000)],
        );
        input.rules(
            "max_guests",
            &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
        );
        input.rules("waitlist", &[Rule::Nullable, Rule::Boolean]);
        input.rules("waitlist_auto_promote", &[Rule::Nullable, Rule::Boolean]);
        input.rules("rsvp_opens_at", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.rules("rsvp_closes_at", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.rules("guest_list", &[Rule::Nullable, Rule::In(GUEST_LISTS)]);
        input.rules("show_counts", &[Rule::Nullable, Rule::Boolean]);
        for list in ["reminders", "labels", "tiers"] {
            input.listed(list);
        }
        input.rules("reminders", &[Rule::Nullable, Rule::Array, Rule::Max(5)]);
        input.each("reminders", None, &[Rule::Str, Rule::Max(32)]);
        input.rules("category", &[Rule::Nullable, Rule::Str, Rule::Max(255)]);
        input.rules("labels", &[Rule::Nullable, Rule::Array, Rule::Max(10)]);
        input.each("labels", None, &[Rule::Str, Rule::Max(255)]);
        input.rules("tiers", &[Rule::Nullable, Rule::Array, Rule::Max(50)]);
        input.each("tiers", Some("name"), &[Rule::Required, Rule::Text(200)]);
        input.each("tiers", Some("key"), &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.each("tiers", Some("price"), &[Rule::Nullable, Rule::Str, Rule::Amount]);
        input.each("tiers", Some("currency"), &[Rule::Nullable, Rule::Str, Rule::Currency]);
        input.each(
            "tiers",
            Some("capacity"),
            &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(10_000_000)],
        );
        input.each("tiers", Some("hidden"), &[Rule::Nullable, Rule::Boolean]);
        input.rules("poster_draft", &[Rule::Nullable, Rule::Str, Rule::Max(255)]);
        input.rules("publish", &[Rule::Nullable, Rule::Boolean]);
    })?;
    let organizer = if input.get("organizer").is_some_and(|value| !value.is_null()) {
        call.person(&input, "organizer", Kind::Organizer).await?
    } else {
        user.clone()
    };
    let tag_scope = EventsConfig::current()
        .tags_scoped_by_organizer()
        .then(|| organizer.clone());
    tag_rules(&input, tag_scope, None).await?;
    let schedule = ScheduleInput {
        starts_at: wall(&input, "starts_at"),
        ends_at: wall(&input, "ends_at"),
        duration: input.text("duration"),
        all_day_from: input.text("all_day_from"),
        all_day_through: input.text("all_day_through"),
        doors_open_at: wall(&input, "doors_open_at"),
        timezone: input.text("timezone"),
    };
    let mut tiers = Vec::new();
    if let Some(Value::Array(items)) = input.get("tiers") {
        for (index, _) in items.iter().enumerate() {
            let field = |name: &str| format!("tiers.{index}.{name}");
            let mut tier = TierData::new(localized(input.get(&field("name"))).unwrap_or_default());
            tier.key = input.text(&field("key"));
            tier.price = price(input.text(&field("price")), input.text(&field("currency")))?;
            tier.capacity = input.int(&field("capacity"));
            tier.hidden = input.flag(&field("hidden")).unwrap_or(false);
            tiers.push(tier);
        }
    }
    let publish = input.flag("publish").unwrap_or(false);
    let venue_data = match input.get("venue") {
        Some(Value::Object(_)) => Some(VenueData {
            name: localized(input.get("venue.name")).unwrap_or_default(),
            address: Address {
                street: input.text("venue.street"),
                city: input.text("venue.city"),
                region: input.text("venue.region"),
                postal_code: input.text("venue.postal_code"),
                country: input.text("venue.country"),
                formatted: None,
            },
            coordinates: input.get("venue.coordinates").and_then(input::coordinates),
            timezone: input.text("venue.timezone"),
            owner: Some(user.clone()),
            actor: Some(user.clone()),
            ..VenueData::default()
        }),
        _ => None,
    };
    let data = CreateEventData {
        title: localized(input.get("title")).unwrap_or_default(),
        organizer: Some(organizer),
        schedule,
        description: localized(input.get("description")),
        venue: input.int("venue_id"),
        online_url: input.text("online_url"),
        attendance_mode: enum_value(&input, "attendance_mode", AttendanceMode::from_value),
        visibility: enum_value(&input, "visibility", Visibility::from_value),
        capacity: input.int("capacity"),
        max_guests: input.int("max_guests"),
        waitlist: input.flag("waitlist"),
        waitlist_auto_promote: input.flag("waitlist_auto_promote"),
        rsvp_opens_at: wall(&input, "rsvp_opens_at"),
        rsvp_closes_at: wall(&input, "rsvp_closes_at"),
        guest_list: enum_value(&input, "guest_list", GuestList::from_value),
        show_counts: input.flag("show_counts"),
        reminders: input.texts("reminders"),
        tiers,
        poster_draft: input.text("poster_draft"),
        category: input.text("category").map(TagInput::Name),
        labels: input
            .texts("labels")
            .unwrap_or_default()
            .into_iter()
            .map(TagInput::Name)
            .collect(),
        actor: Some(user.clone()),
        ..CreateEventData::default()
    };
    // One transaction, as the PHP `EventTransaction::run`: a failed publish keeps nothing.
    let event = seats::transaction(async move || {
        let mut data = data.clone();
        if let Some(venue) = &venue_data {
            let created = crate::events().venues().by(Some(&user)).create(venue).await?;
            data.venue = Some(created.id);
        }
        let event = crate::events().create(&data).await?;
        if publish {
            crate::events().of(&event).by(Some(&user)).publish().await?;
        }
        Ok(event)
    })
    .await?;
    call.show(&event, 201).await
}

/// The `category` and `labels` tag rules (the PHP `TagsRule`).
async fn tag_rules(input: &Validated, scope: Option<ModelRef>, event: Option<&Event>) -> Result<(), Failure> {
    use crate::enums::EventTagType;
    for (field, tag_type) in [("category", EventTagType::Category), ("labels", EventTagType::Label)] {
        let Some(value) = input.get(field).filter(|value| !value.is_null()) else {
            continue;
        };
        let mut rule = tags_for_rust_laravel::TagsRule::of(tag_type.as_str());
        rule = match event {
            Some(event) => {
                rule.taggable(tags_for_rust_laravel::TaggableRef::of(event).map_err(crate::actions::tags::tag_error)?)
            }
            None => rule.within(scope.clone()),
        };
        if let Some(text) = rule.check(value).await.map_err(crate::actions::tags::tag_error)? {
            let name = input::message("attribute", field, &[]);
            let _ = name;
            let attribute = package_toolkit_for_rust_laravel::translation::trans(&format!(
                "{}::validation.attributes.{field}",
                crate::NAMESPACE
            ));
            return Err(Invalid::one(field, text.replace(":attribute", &attribute)).into());
        }
    }
    Ok(())
}

async fn events_show<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            call.show(&event, 200).await
        }
        .await,
    )
}

async fn events_update<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(events_update_call::<U>(&request, &uuid).await)
}

// One rule per PHP `UpdateEventRequest` field.
#[allow(clippy::too_many_lines)]
async fn events_update_call<U: ApiUser>(request: &Request, uuid: &str) -> Outcome {
    let call = Call::new::<U>(request).await?;
    let event = call.event(uuid, false).await?;
    let mut handle = call.handle(&event)?;
    let input = validate(request, |input| {
        input.rules("title", &[Rule::Sometimes, Rule::Required, Rule::Text(200)]);
        input.rules("description", &[Rule::Sometimes, Rule::Nullable, Rule::Text(20_000)]);
        input.rules(
            "venue_id",
            &[Rule::Sometimes, Rule::Nullable, Rule::Integer, Rule::Min(1)],
        );
        input.rules(
            "online_url",
            &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(2048)],
        );
        input.rules("attendance_mode", &[Rule::Sometimes, Rule::Nullable, Rule::In(MODES)]);
        input.rules("visibility", &[Rule::Sometimes, Rule::In(VISIBILITIES)]);
        input.rules("timezone", &[Rule::Sometimes, Rule::Timezone]);
        input.rules("starts_at", &[Rule::Sometimes, Rule::Str, Rule::Max(64)]);
        input.rules("ends_at", &[Rule::Sometimes, Rule::Str, Rule::Max(64)]);
        input.rules("duration", &[Rule::Sometimes, Rule::Str, Rule::Max(32)]);
        input.rules("all_day_from", &[Rule::Sometimes, Rule::Date]);
        input.rules("all_day_through", &[Rule::Sometimes, Rule::Nullable, Rule::Date]);
        input.rules(
            "doors_open_at",
            &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(64)],
        );
        input.rules(
            "capacity",
            &[
                Rule::Sometimes,
                Rule::Nullable,
                Rule::Integer,
                Rule::Min(0),
                Rule::Max(10_000_000),
            ],
        );
        input.rules(
            "max_guests",
            &[Rule::Sometimes, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
        );
        input.rules("waitlist", &[Rule::Sometimes, Rule::Boolean]);
        input.rules("waitlist_auto_promote", &[Rule::Sometimes, Rule::Boolean]);
        input.rules(
            "rsvp_opens_at",
            &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(64)],
        );
        input.rules(
            "rsvp_closes_at",
            &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(64)],
        );
        input.rules("guest_list", &[Rule::Sometimes, Rule::In(GUEST_LISTS)]);
        input.rules("show_counts", &[Rule::Sometimes, Rule::Boolean]);
        input.listed("reminders");
        input.listed("labels");
        input.rules(
            "reminders",
            &[Rule::Sometimes, Rule::Nullable, Rule::Array, Rule::Max(5)],
        );
        input.each("reminders", None, &[Rule::Str, Rule::Max(32)]);
        input.rules(
            "category",
            &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(255)],
        );
        input.rules("labels", &[Rule::Sometimes, Rule::Array, Rule::Max(10)]);
        input.each("labels", None, &[Rule::Str, Rule::Max(255)]);
        input.rules("notify", &[Rule::Sometimes, Rule::Boolean]);
    })?;
    tag_rules(&input, None, Some(&event)).await?;
    let given = |field: &str| input.has(field);
    let data = UpdateEventData {
        title: given("title").then(|| localized(input.get("title")).unwrap_or_default()),
        description: given("description").then(|| localized(input.get("description"))),
        starts_at: given("starts_at").then(|| wall(&input, "starts_at")).flatten(),
        ends_at: given("ends_at").then(|| wall(&input, "ends_at")).flatten(),
        duration: given("duration").then(|| input.text("duration")).flatten(),
        all_day_from: given("all_day_from").then(|| input.text("all_day_from")).flatten(),
        all_day_through: given("all_day_through").then(|| input.text("all_day_through")),
        doors_open_at: given("doors_open_at").then(|| wall(&input, "doors_open_at")),
        timezone: given("timezone").then(|| input.text("timezone")).flatten(),
        venue: given("venue_id").then(|| input.int("venue_id")),
        online_url: given("online_url").then(|| input.text("online_url")),
        attendance_mode: given("attendance_mode")
            .then(|| enum_value(&input, "attendance_mode", AttendanceMode::from_value)),
        visibility: enum_value(&input, "visibility", Visibility::from_value),
        capacity: given("capacity").then(|| input.int("capacity")),
        max_guests: input.int("max_guests"),
        waitlist: input.flag("waitlist"),
        waitlist_auto_promote: input.flag("waitlist_auto_promote"),
        rsvp_opens_at: given("rsvp_opens_at").then(|| wall(&input, "rsvp_opens_at")),
        rsvp_closes_at: given("rsvp_closes_at").then(|| wall(&input, "rsvp_closes_at")),
        guest_list: enum_value(&input, "guest_list", GuestList::from_value),
        show_counts: input.flag("show_counts"),
        reminders: given("reminders").then(|| input.texts("reminders")),
        meta: None,
    };
    if input.flag("notify") == Some(false) {
        handle = handle.silently();
    }
    let category = given("category").then(|| input.text("category"));
    let labels = given("labels").then(|| input.texts("labels").unwrap_or_default());
    let event_id = event.id;
    seats::transaction(async move || {
        let mut handle = handle.clone();
        handle.update(&data).await?;
        if let Some(category) = &category {
            handle.categorize(category.clone().map(TagInput::Name)).await?;
        }
        if let Some(labels) = &labels {
            let inputs: Vec<_> = labels.iter().cloned().map(TagInput::Name).collect();
            handle.labels().sync(&inputs).await?;
        }
        Ok(event_id)
    })
    .await?;
    call.show(&event, 200).await
}

async fn events_destroy<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            call.handle(&event)?.delete(false).await?;
            Ok(no_content())
        }
        .await,
    )
}

async fn events_restore<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, true).await?;
            let actor = call.actor()?;
            if !policy::manages(&event, Some(&actor)).await? {
                return Err(EventsError::not_found_event().into());
            }
            call.handle(&event)?.restore().await?;
            call.show(&event, 200).await
        }
        .await,
    )
}

// ---- status ----

/// What a status route does.
#[derive(Debug, Clone, Copy)]
enum Verb {
    Publish,
    Unpublish,
    Postpone,
    Reschedule,
    Cancel,
    Complete,
    MoveOnline,
}

async fn status<U: ApiUser>(request: &Request, uuid: &str, verb: Verb) -> Outcome {
    let call = Call::new::<U>(request).await?;
    let event = call.event(uuid, false).await?;
    let mut handle = call.handle(&event)?;
    let input = validate(request, |input| match verb {
        Verb::Postpone | Verb::Cancel => input.rules("reason", &[Rule::Nullable, Rule::Str, Rule::Max(500)]),
        Verb::Reschedule => {
            input.rules("starts_at", &[Rule::Required, Rule::Str, Rule::Max(64)]);
            input.rules("ends_at", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
            input.rules("reason", &[Rule::Nullable, Rule::Str, Rule::Max(500)]);
        }
        Verb::MoveOnline => {
            input.rules("url", &[Rule::Required, Rule::Str, Rule::Max(2048)]);
            input.rules("keep_venue", &[Rule::Nullable, Rule::Boolean]);
        }
        _ => {}
    })?;
    let reason = input.text("reason");
    match verb {
        Verb::Publish => handle.publish().await?,
        Verb::Unpublish => handle.unpublish().await?,
        Verb::Postpone => handle.postpone(reason.as_deref()).await?,
        Verb::Reschedule => {
            let starts = wall(&input, "starts_at").unwrap_or_else(|| WallTime::from(""));
            let ends = wall(&input, "ends_at");
            handle.reschedule(&starts, ends.as_ref(), reason.as_deref()).await?
        }
        Verb::Cancel => handle.cancel(reason.as_deref()).await?,
        Verb::Complete => handle.complete().await?,
        Verb::MoveOnline => {
            let url = input.text("url").unwrap_or_default();
            handle
                .move_online(&url, input.flag("keep_venue").unwrap_or(false))
                .await?
        }
    };
    call.show(&event, 200).await
}

macro_rules! status_route {
    ($name:ident, $verb:expr) => {
        async fn $name<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
            respond(status::<U>(&request, &uuid, $verb).await)
        }
    };
}

status_route!(status_publish, Verb::Publish);
status_route!(status_unpublish, Verb::Unpublish);
status_route!(status_postpone, Verb::Postpone);
status_route!(status_reschedule, Verb::Reschedule);
status_route!(status_cancel, Verb::Cancel);
status_route!(status_complete, Verb::Complete);
status_route!(status_move_online, Verb::MoveOnline);

// ---- poster ----

#[derive(serde::Deserialize, laravel::validation::Validate)]
#[validate(anyone)]
struct PosterInput {
    #[validate(file)]
    poster: Option<laravel::http::UploadedFile>,
    #[validate(max_length(255))]
    draft: Option<String>,
}

async fn poster_update<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let mut handle = call.handle(&event)?;
            let input: PosterInput = request.validate().await.map_err(|error| match error {
                laravel::validation::ValidationError::Invalid(invalid) => {
                    Failure::Invalid(Invalid::of_framework(&invalid))
                }
                laravel::validation::ValidationError::Failed(error) => Failure::Other(error),
            })?;
            match (
                &input.poster,
                input.draft.as_deref().map(str::trim).filter(|draft| !draft.is_empty()),
            ) {
                (Some(_), Some(_)) => {
                    return Err(Invalid::one(
                        "poster",
                        input::message("prohibits", "poster", &[("other", &input::attribute("draft"))]),
                    )
                    .into());
                }
                (None, None) => {
                    return Err(Invalid::one(
                        "poster",
                        input::message("required_without", "poster", &[("values", &input::attribute("draft"))]),
                    )
                    .into());
                }
                (Some(file), None) => {
                    let source = FileSource::Path(file.path().to_path_buf());
                    handle.poster(Some(source), None).await?;
                }
                (None, Some(draft)) => {
                    handle.poster(None, Some(draft)).await?;
                }
            }
            call.show(&event, 200).await
        }
        .await,
    )
}

async fn poster_destroy<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            call.handle(&event)?.poster(None, None).await?;
            call.show(&event, 200).await
        }
        .await,
    )
}

// ---- ics ----

fn calendar(calendar: &crate::ics::IcsCalendar) -> Response {
    let filename: String = calendar
        .filename
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let mut collapsed = String::with_capacity(filename.len());
    for character in filename.chars() {
        if !(character == '-' && collapsed.ends_with('-')) {
            collapsed.push(character);
        }
    }
    Response::new(calendar.content.clone())
        .with_header("Content-Type", "text/calendar; charset=utf-8")
        .with_header(
            "Content-Disposition",
            format!(
                "{}; filename=\"{collapsed}\"",
                if calendar.inline { "inline" } else { "attachment" }
            ),
        )
}

async fn events_calendar<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let ics = crate::events().of(&event).ics(call.user.as_ref()).await?;
            Ok(calendar(&ics))
        }
        .await,
    )
}

async fn feed(request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let input = validate(&request, |input| {
                input.rules("category", &[Rule::Nullable, Rule::Str, Rule::Max(255)]);
                input.rules("label", &[Rule::Nullable, Rule::Str, Rule::Max(255)]);
                input.rules(
                    "organizer",
                    &[Rule::Nullable, Rule::Str, Rule::Max(300), Rule::Reference],
                );
                input.rules("venue", &[Rule::Nullable, Rule::Integer, Rule::Min(1)]);
            })?;
            let hosts = Hosts::current().await;
            let organizer = match input.text("organizer") {
                Some(reference) => {
                    let (alias, key) = split(&reference)?;
                    let id = key_of(key).ok_or_else(EventsError::unknown_alias)?;
                    Some(hosts.organizer_ref(alias, id)?)
                }
                None => None,
            };
            let query = EventFeedQuery {
                category: input.text("category"),
                label: input.text("label"),
                organizer,
                venue: input.int("venue"),
                name: None,
            };
            let ics = crate::events().feeds().public(&query).await?;
            Ok(calendar(&ics))
        }
        .await,
    )
}

// ---- tiers ----

async fn tiers_index<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let manager = policy::manages(&event, call.user.as_ref()).await?;
            let tiers: Vec<Value> = AdmissionTier::query()
                .filter(AdmissionTier::event_id.eq(event.id))
                .filter(AdmissionTier::live())
                .order_by(AdmissionTier::position.asc())
                .order_by(AdmissionTier::id.asc())
                .get()
                .await?
                .iter()
                .filter(|tier| manager || !tier.hidden)
                .map(|tier| resources::tier(tier, &event, manager))
                .collect();
            Ok(data(200, Value::Array(tiers)))
        }
        .await,
    )
}

fn tier_rules(input: &mut Input, create: bool) {
    let name: &[Rule] = if create {
        &[Rule::Required, Rule::Text(200)]
    } else {
        &[Rule::Sometimes, Rule::Required, Rule::Text(200)]
    };
    input.rules("name", name);
    input.rules("description", &[Rule::Sometimes, Rule::Nullable, Rule::Text(2000)]);
    let key: &[Rule] = if create {
        &[Rule::Nullable, Rule::Str, Rule::Max(64)]
    } else {
        &[Rule::Sometimes, Rule::Required, Rule::Str, Rule::Max(64)]
    };
    input.rules("key", key);
    input.rules("price", &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Amount]);
    input.rules(
        "currency",
        &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Currency],
    );
    input.rules(
        "capacity",
        &[
            Rule::Sometimes,
            Rule::Nullable,
            Rule::Integer,
            Rule::Min(0),
            Rule::Max(10_000_000),
        ],
    );
    input.rules(
        "sale_starts_at",
        &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(64)],
    );
    input.rules(
        "sale_ends_at",
        &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(64)],
    );
    input.rules(
        "min_party",
        &[Rule::Sometimes, Rule::Integer, Rule::Min(1), Rule::Max(1000)],
    );
    input.rules(
        "max_party",
        &[
            Rule::Sometimes,
            Rule::Nullable,
            Rule::Integer,
            Rule::Min(1),
            Rule::Max(1000),
        ],
    );
    input.rules("hidden", &[Rule::Sometimes, Rule::Boolean]);
    input.rules(
        "position",
        &[Rule::Sometimes, Rule::Integer, Rule::Min(0), Rule::Max(100_000)],
    );
}

/// A path's ticket type: a key, else a numeric id (the PHP `tierKey`).
async fn tier_key(event: &Event, segment: &str) -> Result<TierRef, Failure> {
    let Some(id) = key_of(segment) else {
        return Ok(TierRef::Key(segment.to_owned()));
    };
    let keyed = AdmissionTier::query()
        .filter(AdmissionTier::event_id.eq(event.id))
        .filter(AdmissionTier::live())
        .filter(AdmissionTier::key.eq(segment.to_owned()))
        .exists()
        .await?;
    Ok(if keyed {
        TierRef::Key(segment.to_owned())
    } else {
        TierRef::Id(id)
    })
}

async fn tiers_store<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| tier_rules(input, true))?;
            let mut tier = TierData::new(localized(input.get("name")).unwrap_or_default());
            tier.key = input.text("key");
            tier.price = price(input.text("price"), input.text("currency"))?;
            tier.capacity = input.int("capacity");
            tier.sale_starts_at = wall(&input, "sale_starts_at");
            tier.sale_ends_at = wall(&input, "sale_ends_at");
            tier.min_party = input.int("min_party").unwrap_or(1);
            tier.max_party = input.int("max_party");
            tier.hidden = input.flag("hidden").unwrap_or(false);
            tier.position = input.int("position");
            tier.description = localized(input.get("description"));
            let created = handle.tiers().create(&tier).await?;
            Ok(data(201, resources::tier(&created, &event, true)))
        }
        .await,
    )
}

async fn tiers_update<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| tier_rules(input, false))?;
            let given = |field: &str| input.has(field);
            let update = UpdateTierData {
                name: given("name").then(|| localized(input.get("name")).unwrap_or_default()),
                key: given("key").then(|| input.text("key").unwrap_or_default()),
                price: if given("price") {
                    Some(price(input.text("price"), input.text("currency"))?)
                } else {
                    None
                },
                capacity: given("capacity").then(|| input.int("capacity")),
                sale_starts_at: given("sale_starts_at").then(|| wall(&input, "sale_starts_at")),
                sale_ends_at: given("sale_ends_at").then(|| wall(&input, "sale_ends_at")),
                min_party: input.int("min_party"),
                max_party: given("max_party").then(|| input.int("max_party")),
                hidden: input.flag("hidden"),
                description: given("description").then(|| localized(input.get("description"))),
                position: input.int("position"),
            };
            let tier = tier_key(&event, &segment).await?;
            let updated = handle.tiers().update(tier, &update).await?;
            Ok(data(200, resources::tier(&updated, &event, true)))
        }
        .await,
    )
}

async fn tiers_destroy<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let tier = tier_key(&event, &segment).await?;
            handle.tiers().remove(tier).await?;
            Ok(no_content())
        }
        .await,
    )
}

async fn tiers_reorder<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| {
                input.rules("order", &[Rule::Required, Rule::Array, Rule::Min(1), Rule::Max(200)]);
                input.each("order", None, &[Rule::Integer, Rule::Min(1)]);
                input.distinct("order");
            })?;
            let order: Vec<TierRef> = match input.get("order") {
                Some(Value::Array(items)) => items.iter().filter_map(input::integer).map(TierRef::Id).collect(),
                _ => Vec::new(),
            };
            handle.tiers().reorder(&order).await?;
            Ok(no_content())
        }
        .await,
    )
}

// ---- my rsvp ----

async fn mine(call: &Call, event: &Event) -> Result<Option<Rsvp>, Failure> {
    let actor = call.actor()?;
    Ok(crate::events().of(event).attendees().find(&actor).await?)
}

async fn owner_view(call: &Call, event: &Event, rsvp: Option<&Rsvp>) -> Result<Value, Failure> {
    Ok(match rsvp {
        Some(rsvp) => resources::rsvp(rsvp, event, true, &call.hosts).await?,
        None => Value::Null,
    })
}

async fn rsvp_show<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let found = mine(&call, &event).await?;
            Ok(data(200, owner_view(&call, &event, found.as_ref()).await?))
        }
        .await,
    )
}

async fn rsvp_update<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let user = call.actor()?;
            let input = validate(&request, |input| {
                input.rules("response", &[Rule::Required, Rule::In(RESPONSES)]);
                input.rules(
                    "guests",
                    &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
                );
                input.rules("tier", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
                input.rules("note", &[Rule::Nullable, Rule::Str, Rule::Max(500)]);
            })?;
            let handle = crate::events().of(&event);
            let pending = handle.rsvp(&user).by(Some(&user));
            let rsvp = match enum_value(&input, "response", RsvpResponse::from_value) {
                Some(RsvpResponse::Interested) => pending.interested().await?,
                Some(RsvpResponse::NotGoing) => pending.not_going().await?,
                _ => {
                    pending
                        .going(
                            input.text("tier").map(TierRef::Key),
                            input.int("guests").unwrap_or(0),
                            input.text("note").as_deref(),
                        )
                        .await?
                }
            };
            Ok(data(200, owner_view(&call, &event, Some(&rsvp)).await?))
        }
        .await,
    )
}

async fn rsvp_destroy<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let user = call.actor()?;
            if mine(&call, &event).await?.is_none() {
                return Err(EventsError::not_found_rsvp().into());
            }
            let rsvp = crate::events()
                .of(&event)
                .rsvp(&user)
                .by(Some(&user))
                .not_going()
                .await?;
            Ok(data(200, owner_view(&call, &event, Some(&rsvp)).await?))
        }
        .await,
    )
}

async fn rsvp_qr<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let rsvp = mine(&call, &event).await?.ok_or_else(EventsError::not_found_rsvp)?;
            let svg = crate::events()
                .rsvps()
                .qr(&rsvp, None)
                .await?
                .ok_or_else(EventsError::not_found_rsvp)?;
            Ok(Response::new(svg.to_string())
                .with_header("Content-Type", "image/svg+xml")
                .with_header("Cache-Control", "no-store, private"))
        }
        .await,
    )
}

// ---- attendees ----

async fn attendees_index<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(attendees_index_call::<U>(&request, &uuid).await)
}

async fn attendees_index_call<U: ApiUser>(request: &Request, uuid: &str) -> Outcome {
    let call = Call::new::<U>(request).await?;
    let event = call.event(uuid, false).await?;
    let max = usize::try_from(EventsConfig::current().max_per_page).unwrap_or(100);
    let input = validate(request, |input| {
        input.rules("status", &[Rule::Nullable, Rule::In(STATUSES)]);
        input.rules("checked_in", &[Rule::Nullable, Rule::Boolean]);
        input.rules("tier", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
        input.rules(
            "per_page",
            &[Rule::Nullable, Rule::Integer, Rule::Min(1), Rule::Max(max)],
        );
    })?;
    if !call.allows("view_attendees", &event).await? {
        return Err(EventsError::forbidden().into());
    }
    let manager = policy::manages(&event, call.user.as_ref()).await?;
    let status = enum_value(&input, "status", RsvpStatus::from_value);
    if status == Some(RsvpStatus::Interested) && !manager {
        return Err(EventsError::forbidden().into());
    }
    let wanted = if manager {
        status.unwrap_or(RsvpStatus::Going)
    } else {
        RsvpStatus::Going
    };
    let mut query = Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::status.eq(wanted))
        .order_by(Rsvp::id.asc());
    if manager {
        match input.flag("checked_in") {
            Some(true) => query = query.filter(Rsvp::checked_in_at.is_not_null()),
            Some(false) => query = query.filter(Rsvp::checked_in_at.is_null()),
            None => {}
        }
        if let Some(key) = input.text("tier") {
            query = query.filter(
                Rsvp::tier_id.is_in(
                    AdmissionTier::query()
                        .filter(AdmissionTier::event_id.eq(event.id))
                        .filter(AdmissionTier::key.eq(key))
                        .select_column(AdmissionTier::id),
                ),
            );
        }
    }
    let per_page = u64::try_from(input.int("per_page").unwrap_or(25)).unwrap_or(25);
    let page = query.paginate(per_page).await?.with_query_string();
    let mut rendered = Vec::with_capacity(page.items().len());
    for rsvp in page.items() {
        rendered.push(if manager {
            resources::rsvp(rsvp, &event, false, &call.hosts).await?
        } else {
            json!({
                "attendee": resources::person(roles::ATTENDEE, Some(&rsvp.attendee()), &call.hosts).await?,
                "guests": rsvp.guests,
            })
        });
    }
    let mut rendered = rendered.into_iter();
    let page = page.map(|_| rendered.next().unwrap_or(Value::Null));
    Ok(json(200, &serde_json::to_value(page).map_err(laravel::Error::from)?))
}

fn attendee_rules(input: &mut Input, create: bool) {
    if create {
        reference_rules(input, "attendee", true, "attendee.type", "attendee.id");
    }
    input.rules("tier", &[Rule::Nullable, Rule::Str, Rule::Max(64)]);
    input.rules(
        "guests",
        &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
    );
    input.rules("over_capacity", &[Rule::Nullable, Rule::Boolean]);
}

/// The RSVP a path names on the event (the PHP `AttendeeController::rsvp`).
async fn rsvp_of(event: &Event, segment: &str) -> Result<Rsvp, Failure> {
    let id = key_of(segment).ok_or_else(EventsError::not_found_rsvp)?;
    Rsvp::query()
        .filter(Rsvp::event_id.eq(event.id))
        .filter(Rsvp::id.eq(id))
        .first()
        .await?
        .ok_or_else(|| EventsError::not_found_rsvp().into())
}

async fn attendees_store<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| attendee_rules(input, true))?;
            let attendee = call.person(&input, "attendee", Kind::Attendee).await?;
            let rsvp = handle
                .attendees()
                .add(
                    &attendee,
                    input.text("tier").map(TierRef::Key),
                    input.int("guests").unwrap_or(0),
                    input.flag("over_capacity").unwrap_or(false),
                )
                .await?;
            Ok(data(201, resources::rsvp(&rsvp, &event, false, &call.hosts).await?))
        }
        .await,
    )
}

async fn attendees_update<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let actor = call.actor()?;
            policy::authorize(Some(&actor), "manage_attendees", Some(&event)).await?;
            let input = validate(&request, |input| attendee_rules(input, false))?;
            let (tier, guests) = (input.text("tier"), input.int("guests"));
            if tier.is_none() && guests.is_none() {
                return Err(Invalid::one(
                    "tier",
                    input::message("required_without", "tier", &[("values", &attribute_name("guests"))]),
                )
                .into());
            }
            let record = rsvp_of(&event, &segment).await?;
            let handle = call.handle(&event)?;
            let id = record.id;
            let saved = seats::transaction(async move || {
                let attendees = handle.attendees();
                let mut saved = None;
                if let Some(tier) = &tier {
                    saved = Some(
                        attendees
                            .change_tier(&Who::Rsvp(id), TierRef::Key(tier.clone()))
                            .await?,
                    );
                }
                if let Some(guests) = guests {
                    saved = Some(attendees.change_guests(&Who::Rsvp(id), guests).await?);
                }
                Ok(saved)
            })
            .await?;
            let saved = saved.unwrap_or(record);
            Ok(data(200, resources::rsvp(&saved, &event, false, &call.hosts).await?))
        }
        .await,
    )
}

fn attribute_name(field: &str) -> String {
    let key = format!("{}::validation.attributes.{field}", crate::NAMESPACE);
    package_toolkit_for_rust_laravel::translation::trans(&key)
}

async fn attendees_destroy<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let record = rsvp_of(&event, &segment).await?;
            handle.attendees().remove(&Who::Rsvp(record.id)).await?;
            Ok(no_content())
        }
        .await,
    )
}

async fn attendees_check_in<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| {
                input.rules("code", &[Rule::Prohibited]);
                input.rules(
                    "guests",
                    &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
                );
            })?;
            let record = rsvp_of(&event, &segment).await?;
            let result = handle
                .attendees()
                .check_in(&Who::Rsvp(record.id), input.int("guests"))
                .await?;
            Ok(data(200, resources::check_in(&result, &event, &call.hosts).await?))
        }
        .await,
    )
}

async fn attendees_undo_check_in<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let record = rsvp_of(&event, &segment).await?;
            let saved = handle.attendees().undo_check_in(&Who::Rsvp(record.id)).await?;
            Ok(data(200, resources::rsvp(&saved, &event, false, &call.hosts).await?))
        }
        .await,
    )
}

async fn check_ins_store<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| {
                input.rules("code", &[Rule::Required, Rule::Str, Rule::Max(512)]);
                input.rules(
                    "guests",
                    &[Rule::Nullable, Rule::Integer, Rule::Min(0), Rule::Max(1000)],
                );
            })?;
            let code = input.text("code").unwrap_or_default();
            let result = handle.check_in(&code, input.int("guests"), false).await?;
            let status = if result.first_check_in { 201 } else { 200 };
            Ok(data(status, resources::check_in(&result, &event, &call.hosts).await?))
        }
        .await,
    )
}

// ---- waitlist ----

async fn waitlist_index<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            if !call.allows("view_waitlist", &event).await? {
                return Err(EventsError::forbidden().into());
            }
            let mut list = Vec::new();
            for rsvp in crate::events().of(&event).waitlist().all().await? {
                list.push(resources::rsvp(&rsvp, &event, false, &call.hosts).await?);
            }
            Ok(data(200, Value::Array(list)))
        }
        .await,
    )
}

async fn waitlist_promote<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, |input| {
                input.rules("limit", &[Rule::Nullable, Rule::Integer, Rule::Min(1), Rule::Max(1000)]);
            })?;
            let limit = input.int("limit").and_then(|limit| usize::try_from(limit).ok());
            let mut list = Vec::new();
            for rsvp in handle.waitlist().promote(limit).await? {
                list.push(resources::rsvp(&rsvp, &event, false, &call.hosts).await?);
            }
            Ok(data(200, Value::Array(list)))
        }
        .await,
    )
}

// ---- hosts ----

async fn hosts_index<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let mut list = Vec::new();
            for host in crate::events().of(&event).hosts().all().await? {
                let rendered = resources::person(roles::HOST, Some(&host.host()), &call.hosts).await?;
                if !rendered.is_null() {
                    list.push(rendered);
                }
            }
            Ok(data(200, Value::Array(list)))
        }
        .await,
    )
}

fn person_rules(input: &mut Input) {
    reference_rules(input, "person", true, "person.type", "person.id");
    input.rules("message", &[Rule::Nullable, Rule::Str, Rule::Max(1000)]);
}

async fn hosts_store<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, person_rules)?;
            let host = call.person(&input, "person", Kind::Person).await?;
            if !call.hosts.is_organizer(&host) {
                return Err(EventsError::unknown_alias().into());
            }
            handle.hosts().add(&host).await?;
            Ok(data(
                201,
                resources::person(roles::HOST, Some(&host), &call.hosts).await?,
            ))
        }
        .await,
    )
}

async fn path_person(call: &Call, segment: &str) -> Result<ModelRef, Failure> {
    let (alias, key) = split(segment)?;
    Ok(resolve(&call.hosts, Kind::Person, alias, key).await?)
}

async fn hosts_destroy<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let host = path_person(&call, &segment).await?;
            handle.hosts().remove(&host).await?;
            Ok(no_content())
        }
        .await,
    )
}

// ---- invitations ----

async fn invitations_index<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            if !call.allows("invite", &event).await? {
                return Err(EventsError::forbidden().into());
            }
            let mut list = Vec::new();
            for invitation in crate::events().of(&event).invitations().all().await? {
                list.push(resources::invitation(&invitation, &event, &call.hosts).await?);
            }
            Ok(data(200, Value::Array(list)))
        }
        .await,
    )
}

async fn invitations_store<U: ApiUser>(Params(uuid): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let input = validate(&request, person_rules)?;
            let invitee = call.person(&input, "person", Kind::Person).await?;
            let sent = handle
                .invitations()
                .send(&invitee, input.text("message").as_deref())
                .await?;
            Ok(data(
                201,
                resources::invitation(&sent.invitation, &event, &call.hosts).await?,
            ))
        }
        .await,
    )
}

async fn invitations_destroy<U: ApiUser>(
    Params((uuid, segment)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let event = call.event(&uuid, false).await?;
            let handle = call.handle(&event)?;
            let invitee = path_person(&call, &segment).await?;
            handle.invitations().revoke(&invitee).await?;
            Ok(no_content())
        }
        .await,
    )
}

fn invitation_response_rules(input: &mut Input) {
    input.rules("token", &[Rule::Required, Rule::Str, Rule::Max(255)]);
    input.rules("response", &[Rule::Nullable, Rule::In(RESPONSES)]);
}

async fn invitations_accept<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let input = validate(&request, invitation_response_rules)?;
            let response = enum_value(&input, "response", RsvpResponse::from_value).unwrap_or(RsvpResponse::Going);
            let token = input.text("token").unwrap_or_default();
            let rsvp = crate::events()
                .invitations()
                .accept(&token, response, call.user.as_ref())
                .await?;
            let event = Event::query()
                .find(rsvp.event_id)
                .await?
                .ok_or_else(EventsError::not_found_event)?;
            Ok(data(200, resources::rsvp(&rsvp, &event, true, &call.hosts).await?))
        }
        .await,
    )
}

async fn invitations_decline<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let input = validate(&request, invitation_response_rules)?;
            let token = input.text("token").unwrap_or_default();
            let invitation = crate::events()
                .invitations()
                .decline(&token, call.user.as_ref())
                .await?;
            Ok(data(200, json!({ "status": invitation.status.as_str() })))
        }
        .await,
    )
}

// ---- venues ----

/// The venue a path names (the PHP route takes digits only: `whereNumber`).
async fn venue_of(segment: &str, path: &str) -> Result<Venue, Failure> {
    if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Failure::NoRoute(path.to_owned()));
    }
    let id = key_of(segment).ok_or_else(EventsError::not_found_venue)?;
    Venue::query()
        .filter(Venue::live())
        .filter(Venue::id.eq(id))
        .first()
        .await?
        .ok_or_else(|| EventsError::not_found_venue().into())
}

async fn venues_index<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let config = EventsConfig::current();
            let max = usize::try_from(config.max_per_page).unwrap_or(100);
            let max_radius = config.max_radius_km;
            let input = validate(&request, |input| {
                input.rules("mine", &[Rule::Nullable, Rule::Boolean]);
                input.rules("near", &[Rule::Nullable, Rule::Str, Rule::Coordinates]);
                input.rules(
                    "radius",
                    &[
                        Rule::Nullable,
                        Rule::Numeric,
                        Rule::Positive,
                        Rule::MaxNumber(max_radius),
                    ],
                );
                input.rules(
                    "per_page",
                    &[Rule::Nullable, Rule::Integer, Rule::Min(1), Rule::Max(max)],
                );
            })?;
            let mut query = Venue::query().filter(Venue::live()).order_by(Venue::id.asc());
            if input.flag("mine") == Some(true) {
                query = match &call.user {
                    Some(user) => query.filter(Venue::owned_by(user)),
                    None => query.filter(Venue::id.lt(0_i64)),
                };
            }
            let mut distances = std::collections::BTreeMap::new();
            if let Some((latitude, longitude)) = input.get("near").and_then(input::coordinates) {
                let radius = input.number("radius").unwrap_or(config.default_radius_km);
                let near = crate::visibility::venues_near(latitude, longitude, radius).await?;
                for venue in &near {
                    if let Some((lat, lng)) = venue.coordinates() {
                        distances.insert(venue.id, crate::visibility::distance_km(latitude, longitude, lat, lng));
                    }
                }
                query = query.filter(Venue::id.is_in(near.iter().map(|venue| venue.id).collect::<Vec<_>>()));
            }
            let per_page = u64::try_from(input.int("per_page").unwrap_or(25)).unwrap_or(25);
            let page = query.paginate(per_page).await?.with_query_string();
            let mut rendered = Vec::with_capacity(page.items().len());
            for venue in page.items() {
                rendered.push(resources::venue(venue, distances.get(&venue.id).copied(), &call.hosts).await?);
            }
            let mut rendered = rendered.into_iter();
            let page = page.map(|_| rendered.next().unwrap_or(Value::Null));
            Ok(json(200, &serde_json::to_value(page).map_err(laravel::Error::from)?))
        }
        .await,
    )
}

async fn venues_show<U: ApiUser>(Params(segment): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let venue = venue_of(&segment, &call.path).await?;
            Ok(data(200, resources::venue(&venue, None, &call.hosts).await?))
        }
        .await,
    )
}

const ADDRESS: [&str; 6] = [
    "street",
    "city",
    "region",
    "postal_code",
    "country",
    "formatted_address",
];

fn venue_rules(input: &mut Input, create: bool) {
    let name: &[Rule] = if create {
        &[Rule::Required, Rule::Text(200)]
    } else {
        &[Rule::Sometimes, Rule::Required, Rule::Text(200)]
    };
    input.rules("name", name);
    for (field, max) in [("street", 255), ("city", 255), ("region", 255), ("postal_code", 32)] {
        input.rules(field, &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(max)]);
    }
    input.rules("country", &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Size(2)]);
    input.rules(
        "formatted_address",
        &[Rule::Sometimes, Rule::Nullable, Rule::Str, Rule::Max(500)],
    );
    input.rules("coordinates", &[Rule::Sometimes, Rule::Nullable, Rule::Coordinates]);
    input.rules("timezone", &[Rule::Sometimes, Rule::Timezone]);
    input.rules(
        "capacity",
        &[
            Rule::Sometimes,
            Rule::Nullable,
            Rule::Integer,
            Rule::Min(0),
            Rule::Max(10_000_000),
        ],
    );
    if create {
        reference_rules(input, "owner", false, "owner.type", "owner.id");
        input.rules("shared", &[Rule::Sometimes, Rule::Boolean, Rule::Prohibits("owner")]);
        input.rules("geocode", &[Rule::Sometimes, Rule::Boolean]);
    } else {
        input.rules("owner", &[Rule::Prohibited]);
        input.rules("shared", &[Rule::Prohibited]);
        input.rules(
            "geocode",
            &[Rule::Sometimes, Rule::Boolean, Rule::Prohibits("coordinates")],
        );
    }
}

fn address(input: &Validated, stored: Option<&Venue>) -> Address {
    let pick = |field: &str, current: Option<&Option<String>>| {
        if input.has(field) {
            input.text(field)
        } else {
            current.cloned().flatten()
        }
    };
    Address {
        street: pick("street", stored.map(|venue| &venue.street)),
        city: pick("city", stored.map(|venue| &venue.city)),
        region: pick("region", stored.map(|venue| &venue.region)),
        postal_code: pick("postal_code", stored.map(|venue| &venue.postal_code)),
        country: pick("country", stored.map(|venue| &venue.country_code)),
        formatted: pick("formatted_address", stored.map(|venue| &venue.formatted_address)),
    }
}

async fn venues_store<U: ApiUser>(request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let user = call.actor()?;
            let input = validate(&request, |input| venue_rules(input, true))?;
            let owner = if input.get("owner").is_some_and(|value| !value.is_null()) {
                Some(call.person(&input, "owner", Kind::Organizer).await?)
            } else if input.flag("shared").unwrap_or(false) {
                None
            } else {
                Some(user.clone())
            };
            let data = VenueData {
                name: localized(input.get("name")).unwrap_or_default(),
                address: address(&input, None),
                coordinates: input.get("coordinates").and_then(input::coordinates),
                timezone: input.text("timezone"),
                capacity: input.int("capacity"),
                owner,
                geocode: input.flag("geocode").unwrap_or(false),
                meta: None,
                actor: Some(user.clone()),
            };
            let venue = crate::events().venues().by(Some(&user)).create(&data).await?;
            data_venue(201, &venue, &call).await
        }
        .await,
    )
}

async fn data_venue(status: u16, venue: &Venue, call: &Call) -> Outcome {
    Ok(data(status, resources::venue(venue, None, &call.hosts).await?))
}

async fn venues_update<U: ApiUser>(Params(segment): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let user = call.actor()?;
            let venues = crate::events().venues().by(Some(&user));
            let venue = venue_of(&segment, &call.path).await?;
            let input = validate(&request, |input| venue_rules(input, false))?;
            let given = |field: &str| input.has(field);
            let update = UpdateVenueData {
                name: given("name").then(|| localized(input.get("name")).unwrap_or_default()),
                address: ADDRESS
                    .iter()
                    .any(|field| given(field))
                    .then(|| address(&input, Some(&venue))),
                coordinates: given("coordinates").then(|| input.get("coordinates").and_then(input::coordinates)),
                timezone: given("timezone").then(|| input.text("timezone").unwrap_or_default()),
                capacity: given("capacity").then(|| input.int("capacity")),
                meta: None,
            };
            let mut updated = venues.update(&venue, &update).await?;
            if input.flag("geocode") == Some(true) {
                updated = venues.geocode(&updated, true).await?;
            }
            data_venue(200, &updated, &call).await
        }
        .await,
    )
}

async fn venues_destroy<U: ApiUser>(Params(segment): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let user = call.actor()?;
            let venue = venue_of(&segment, &call.path).await?;
            crate::events().venues().by(Some(&user)).delete(&venue).await?;
            Ok(no_content())
        }
        .await,
    )
}

async fn venues_geocode<U: ApiUser>(Params(segment): Params<String>, request: Request) -> laravel::Result<Response> {
    respond(
        async {
            let call = Call::new::<U>(&request).await?;
            let user = call.actor()?;
            let venue = venue_of(&segment, &call.path).await?;
            let geocoded = crate::events().venues().by(Some(&user)).geocode(&venue, true).await?;
            data_venue(200, &geocoded, &call).await
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_key_nests_to_php_s_limit_and_no_deeper() {
        let at_limit = format!("a{}=1&b=2", "[x]".repeat(MAX_QUERY_NESTING));
        let parsed = query_values_of(&at_limit);
        assert!(parsed.contains_key("a") && parsed.contains_key("b"));
        let too_deep = format!("a=0&a{}=1&b=2", "[x]".repeat(MAX_QUERY_NESTING + 1));
        let parsed = query_values_of(&too_deep);
        assert!(!parsed.contains_key("a") && parsed.contains_key("b"));
        // A key far past the limit costs no recursion, even on a small stack.
        let hostile = format!("a{}=1", "[".repeat(200_000));
        let parsed = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || query_values_of(&hostile).len())
            .ok()
            .and_then(|thread| thread.join().ok());
        assert_eq!(parsed, Some(0));
    }
}
