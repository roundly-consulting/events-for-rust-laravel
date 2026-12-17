//! The JSON API beyond the replayed contract: index filters and sorts, people, invitations by
//! token, venues, the QR code, feeds, throttles, guests on writes and no class names.

use events_for_rust_laravel::events;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

use crate::common::{self, Scenario, User, r};

async fn call(app: &Application, user: Option<&User>, method: &str, uri: &str, body: Value) -> (u16, Value) {
    let request = match method {
        "GET" => app.get(uri),
        "POST" => app.post(uri),
        "PUT" => app.put(uri),
        "PATCH" => app.patch(uri),
        _ => app.delete(uri),
    }
    .header("accept", "application/json");
    let request = if body.is_null() { request } else { request.json(body) };
    let response = match user {
        Some(user) => request.acting_as(user).await,
        None => request.await,
    };
    (response.status().as_u16(), common::body(&response))
}

#[laravel::test(app = common::create)]
async fn the_index_filters_and_sorts(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let uuid = event.uuid.to_string();
    events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .labels()
        .attach(&[tags_for_rust_laravel::data::TagInput::Name("Live".to_owned())])
        .await?;

    let by_venue = format!("/api/events?filter[venue]={}", event.venue_id.unwrap_or_default());
    let by_organizer = format!("/api/events?filter[organizer]=user:{}", ada.id);
    for (uri, total) in [
        (by_venue.as_str(), 1),
        (by_organizer.as_str(), 1),
        ("/api/events?filter[labels]=live,late", 0),
        ("/api/events?filter[labels]=live", 1),
        ("/api/events?filter[category]=music", 0),
        ("/api/events?filter[to]=2027-02-09%2000:00", 0),
        ("/api/events?filter[when]=ongoing", 0),
        ("/api/events?filter[free]=false", 1),
        ("/api/events?sort=starts_at&tz=Europe/Bratislava", 1),
        ("/api/events", 1),
        ("/api/events?filter[when]=past", 0),
        ("/api/events?filter[date]=2027-02-10", 1),
        ("/api/events?filter[from]=2027-02-11%2000:00", 0),
        ("/api/events?filter[search]=conc", 1),
        ("/api/events?filter[mode]=online", 0),
        ("/api/events?filter[free]=true", 1),
        ("/api/events?filter[available]=1", 1),
        ("/api/events?filter[status]=scheduled", 1),
        ("/api/events?filter[near]=48.14,17.10,10", 0),
        ("/api/events?sort=-popularity", 1),
        ("/api/events?sort=-created_at&per_page=5", 1),
    ] {
        let (status, body) = call(&app, None, "GET", uri, Value::Null).await;
        assert_eq!(status, 200, "{uri}: {body}");
        assert_eq!(body["total"], total, "{uri}: {body}");
    }
    let (status, body) = call(
        &app,
        Some(&bob),
        "GET",
        "/api/events?filter[mine]=attending",
        Value::Null,
    )
    .await;
    assert_eq!((status, body["total"].clone()), (200, json!(1)), "{body}");
    let (status, _) = call(&app, None, "GET", "/api/events?filter[when]=soon", Value::Null).await;
    assert_eq!(status, 422);
    let (status, _) = call(&app, None, "GET", "/api/events?per_page=1000", Value::Null).await;
    assert_eq!(status, 422);

    let (status, body) = call(
        &app,
        Some(&bob),
        "GET",
        &format!("/api/events/{uuid}/rsvp"),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    testing_for_rust_laravel::json::assert_no_class_names(&body);
    // No class names anywhere a client reads: the event, its attendees and its venue.
    for uri in [
        format!("/api/events/{uuid}"),
        format!("/api/events/{uuid}/attendees"),
        "/api/event-venues".to_owned(),
    ] {
        let (status, body) = call(&app, Some(&ada), "GET", &uri, Value::Null).await;
        assert_eq!(status, 200, "{uri}: {body}");
        testing_for_rust_laravel::json::assert_no_class_names(&body);
    }
    let qr = app.get(format!("/api/events/{uuid}/rsvp/qr.svg")).acting_as(&bob).await;
    assert_eq!(qr.status().as_u16(), 200);
    assert!(qr.text().contains("<svg"));

    let feed = app.get(format!("/api/events/feed.ics?organizer=user:{}", ada.id)).await;
    assert_eq!(feed.status().as_u16(), 200);
    assert!(feed.text().contains("BEGIN:VEVENT"));
    let (status, _) = call(&app, None, "GET", "/api/events/feed.ics?organizer=robot:1", Value::Null).await;
    assert_eq!(status, 422);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn people_and_waitlists_answer_managers(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let cid = common::user("Cid").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let uuid = event.uuid.to_string();
    let base = format!("/api/events/{uuid}");

    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/attendees"),
        json!({"attendee": {"type": "user", "id": bob.id}}),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let rsvp = body["data"]["id"].as_i64().unwrap_or_default();
    let (status, body) = call(
        &app,
        Some(&cid),
        "PUT",
        &format!("{base}/rsvp"),
        json!({"response": "going"}),
    )
    .await;
    assert_eq!(
        (status, body["data"]["status"].clone()),
        (200, json!("waitlisted")),
        "{body}"
    );

    let (status, body) = call(&app, Some(&ada), "GET", &format!("{base}/waitlist"), Value::Null).await;
    assert_eq!(
        (status, body["data"].as_array().map(Vec::len)),
        (200, Some(1)),
        "{body}"
    );
    let (status, _) = call(&app, Some(&cid), "GET", &format!("{base}/waitlist"), Value::Null).await;
    assert_eq!(status, 403);
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &format!("{base}/attendees/{rsvp}"),
        json!({}),
    )
    .await;
    assert_eq!(status, 422, "{body}");
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &format!("{base}/attendees/{rsvp}"),
        json!({"guests": 0}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = call(
        &app,
        Some(&ada),
        "DELETE",
        &format!("{base}/attendees/{rsvp}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, 204);
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/waitlist/promote"),
        json!({"limit": 1}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = call(&app, Some(&ada), "GET", &format!("{base}/attendees/abc"), Value::Null).await;
    assert!(status == 404 || status == 405);

    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/tiers/reorder"),
        json!({"order": [1, 1]}),
    )
    .await;
    assert_eq!(status, 422, "{body}");
    let (status, _) = call(
        &app,
        Some(&ada),
        "DELETE",
        &format!("{base}/invitations/user:{}", bob.id),
        Value::Null,
    )
    .await;
    assert_eq!(status, 404);
    let (status, _) = call(&app, Some(&ada), "DELETE", &format!("{base}/hosts/nope"), Value::Null).await;
    assert_eq!(status, 422);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn invitations_answer_by_token(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let event = Scenario::default().create(&ada).await?;
    let sent = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .invitations()
        .send(&r(&bob), None)
        .await?;
    let token = sent.token.expose().to_owned();
    let (status, body) = call(
        &app,
        Some(&bob),
        "POST",
        "/api/event-invitations/accept",
        json!({"token": token, "response": "interested"}),
    )
    .await;
    assert_eq!(
        (status, body["data"]["status"].clone()),
        (200, json!("interested")),
        "{body}"
    );
    let (status, body) = call(
        &app,
        None,
        "POST",
        "/api/event-invitations/decline",
        json!({"token": "INV1-NOPE"}),
    )
    .await;
    assert_eq!(status, 404, "{body}");
    Ok(())
}

/// The API's `timezone:all` rule takes PHP's `listIdentifiers(ALL)`: no backward-compatible links,
/// whatever the host's time zone database holds. The builders take `ALL_WITH_BC`.
#[laravel::test(app = common::create)]
async fn the_api_takes_php_canonical_zone_names_only(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    for (zone, status) in [
        ("Europe/Bratislava", 201),
        ("UTC", 201),
        ("Europe/Kyiv", 201),
        ("Europe/Kiev", 422),
        ("US/Eastern", 422),
        ("GMT", 422),
        ("posixrules", 422),
        ("europe/bratislava", 422),
    ] {
        let (answer, body) = call(
            &app,
            Some(&ada),
            "POST",
            "/api/event-venues",
            json!({"name": "Hall", "timezone": zone}),
        )
        .await;
        assert_eq!(answer, status, "{zone}: {body}");
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn venues_and_events_write_through_the_api(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        "/api/event-venues",
        json!({"name": "Hall", "coordinates": "48.1,17.1", "timezone": "Europe/Bratislava"}),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let venue = body["data"]["id"].as_i64().unwrap_or_default();
    let (status, body) = call(
        &app,
        None,
        "GET",
        "/api/event-venues?near=48.1,17.1&radius=5",
        Value::Null,
    )
    .await;
    assert_eq!((status, body["total"].clone()), (200, json!(1)), "{body}");
    let (status, body) = call(&app, Some(&ada), "GET", "/api/event-venues?mine=1", Value::Null).await;
    assert_eq!((status, body["total"].clone()), (200, json!(1)), "{body}");
    let (status, _) = call(&app, None, "GET", &format!("/api/event-venues/{venue}"), Value::Null).await;
    assert_eq!(status, 200);

    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        "/api/events",
        json!({
            "title": "Talk",
            "venue_id": venue,
            "all_day_from": "2027-02-10",
            "visibility": "unlisted",
            "reminders": ["PT1H"],
        }),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let uuid = body["data"]["id"].as_str().unwrap_or_default().to_owned();
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &format!("/api/events/{uuid}"),
        json!({"title": "Better talk", "notify": false, "capacity": 10}),
    )
    .await;
    assert_eq!(
        (status, body["data"]["title"].clone()),
        (200, json!("Better talk")),
        "{body}"
    );
    for verb in ["publish", "unpublish"] {
        let (status, body) = call(
            &app,
            Some(&ada),
            "POST",
            &format!("/api/events/{uuid}/{verb}"),
            json!({}),
        )
        .await;
        assert_eq!(status, 200, "{verb}: {body}");
    }
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("/api/events/{uuid}/move-online"),
        json!({"url": "https://meet.example.com/x"}),
    )
    .await;
    assert!(status == 200 || status == 422, "{body}");
    let (status, _) = call(&app, Some(&ada), "DELETE", &format!("/api/events/{uuid}"), Value::Null).await;
    assert_eq!(status, 204);
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("/api/events/{uuid}/restore"),
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = call(
        &app,
        Some(&ada),
        "DELETE",
        &format!("/api/event-venues/{venue}"),
        Value::Null,
    )
    .await;
    // Moved online without keeping the venue: nothing uses it any more.
    assert_eq!(status, 204);
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("/api/event-venues/{venue}/geocode"),
        json!({}),
    )
    .await;
    assert!(status >= 200, "{body}");
    let (status, _) = call(&app, None, "DELETE", &format!("/api/events/{uuid}/poster"), Value::Null).await;
    assert_eq!(status, 401);
    Ok(())
}

fn throttled() -> Application {
    common::create_with(&[("EVENTS_ROUTES_RATE_LIMITS_FEEDS", "2")])
}

#[laravel::test(app = throttled)]
async fn feeds_are_throttled(app: Application) -> laravel::Result<()> {
    let statuses = [
        app.get("/api/events/feed.ics").await.status().as_u16(),
        app.get("/api/events/feed.ics").await.status().as_u16(),
        app.get("/api/events/feed.ics").await.status().as_u16(),
    ];
    assert_eq!(statuses, [200, 200, 429]);
    Ok(())
}

/// A stateless guard: the `x-user` header names the user.
struct HeaderKeys;

impl laravel::auth::RequestGuard for HeaderKeys {
    type User = User;

    async fn user(&self, request: &mut laravel::http::Request) -> laravel::Result<Option<User>> {
        let Some(id) = request.header("x-user").and_then(|id| id.parse::<i64>().ok()) else {
            return Ok(None);
        };
        User::query().filter(User::id.eq(id)).first().await
    }
}

fn behind_a_request_guard() -> Application {
    common::configure_with(common::provider().api_via::<User, HeaderKeys>(), &[])
        .with_services(|app| {
            app.instance(HeaderKeys);
        })
        .create()
}

// `api_via`: the reads see the user the guard finds and let guests through (PHP's
// `UseConfiguredGuard`); the writes need the guard's user.
#[laravel::test(app = behind_a_request_guard)]
async fn a_request_guard_finds_the_user_on_reads_and_writes(app: Application) -> laravel::Result<()> {
    let ada = common::user("Ada").await?;
    let venue = common::venue(&ada).await?;
    let mine = |user: Option<&User>| {
        let request = app.get("/api/event-venues?mine=1").header("accept", "application/json");
        match user {
            Some(user) => request.header("x-user", user.id.to_string()),
            None => request,
        }
    };
    let response = mine(Some(&ada)).await;
    assert_eq!(response.status().as_u16(), 200, "{}", common::body(&response));
    let ids: Vec<Value> = common::body(&response)["data"]
        .as_array()
        .map_or_else(Vec::new, |rows| rows.iter().map(|row| row["id"].clone()).collect());
    assert_eq!(ids, [json!(venue.id)]);
    let guest = mine(None).await;
    assert_eq!(guest.status().as_u16(), 200);
    assert_eq!(common::body(&guest)["data"], json!([]));

    let path = format!("/api/event-venues/{}", venue.id);
    let refused = app.delete(&path).header("accept", "application/json").await;
    assert_eq!(refused.status().as_u16(), 401);
    let deleted = app
        .delete(&path)
        .header("accept", "application/json")
        .header("x-user", ada.id.to_string())
        .await;
    assert_eq!(deleted.status().as_u16(), 204);
    Ok(())
}
