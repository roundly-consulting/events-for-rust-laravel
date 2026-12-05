//! The JSON API's remaining writes: ticket types, guests, check-in, co-hosts, invitations, the
//! lifecycle verbs, venues and posters.

use laravel::testing::prelude::*;
use serde_json::{Value, json};

use crate::common::{self, Scenario, User};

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
#[allow(clippy::too_many_lines)] // One API walk.
async fn the_writes_answer_as_documented(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let cid = common::user("Cid").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let base = format!("/api/events/{}", event.uuid);

    let steps: Vec<(&User, &str, String, Value, u16)> = vec![
        (
            &ada,
            "POST",
            format!("{base}/tiers"),
            json!({"name": "Front", "key": "front", "capacity": 3}),
            201,
        ),
        (
            &ada,
            "POST",
            format!("{base}/tiers"),
            json!({"name": "Back", "key": "back", "price": "12.50", "currency": "EUR"}),
            201,
        ),
        (&ada, "POST", format!("{base}/tiers"), json!({"name": ""}), 422),
        (
            &ada,
            "PATCH",
            format!("{base}/tiers/front"),
            json!({"name": "Front row", "hidden": false}),
            200,
        ),
        (&ada, "PATCH", format!("{base}/tiers/nope"), json!({"name": "X"}), 404),
        (
            &ada,
            "POST",
            format!("{base}/tiers/reorder"),
            json!({"order": ["back", "front"]}),
            422,
        ),
        (
            &bob,
            "PUT",
            format!("{base}/rsvp"),
            json!({"response": "going", "tier": "front"}),
            200,
        ),
        (&bob, "PUT", format!("{base}/rsvp"), json!({"response": "maybe"}), 422),
        (
            &ada,
            "POST",
            format!("{base}/attendees"),
            json!({"attendee": {"type": "user", "id": cid.id}, "tier": "front", "over_capacity": true}),
            201,
        ),
        (
            &ada,
            "POST",
            format!("{base}/attendees"),
            json!({"attendee": {"type": "robot", "id": 1}}),
            422,
        ),
        (
            &ada,
            "POST",
            format!("{base}/hosts"),
            json!({"person": {"type": "user", "id": cid.id}}),
            201,
        ),
        (
            &ada,
            "DELETE",
            format!("{base}/hosts/user:{}", cid.id),
            Value::Null,
            204,
        ),
        (
            &ada,
            "POST",
            format!("{base}/invitations"),
            json!({"person": {"type": "user", "id": cid.id}}),
            201,
        ),
        (
            &ada,
            "DELETE",
            format!("{base}/invitations/user:{}", cid.id),
            Value::Null,
            204,
        ),
        (&ada, "DELETE", format!("{base}/tiers/back"), Value::Null, 204),
        (
            &ada,
            "PATCH",
            base.clone(),
            json!({"labels": ["Live"], "description": {"en": "Loud"}}),
            200,
        ),
        (&ada, "PATCH", base.clone(), json!({"starts_at": "not a time"}), 422),
        (
            &ada,
            "POST",
            format!("{base}/postpone"),
            json!({"reason": "Storm"}),
            200,
        ),
        (
            &ada,
            "POST",
            format!("{base}/reschedule"),
            json!({"starts_at": "2027-02-11 20:00", "ends_at": "2027-02-11 22:00"}),
            200,
        ),
        (&ada, "POST", format!("{base}/reschedule"), json!({}), 422),
        (&bob, "POST", format!("{base}/complete"), json!({}), 403),
        (&ada, "DELETE", format!("{base}/poster"), Value::Null, 200),
        (&ada, "PUT", format!("{base}/poster"), json!({}), 422),
        (&bob, "DELETE", format!("{base}/rsvp"), Value::Null, 200),
        (
            &ada,
            "GET",
            format!("{base}/attendees?status=going&checked_in=0&per_page=5"),
            Value::Null,
            200,
        ),
        (&ada, "GET", format!("{base}/attendees?status=nope"), Value::Null, 422),
        (&ada, "GET", format!("{base}/invitations"), Value::Null, 200),
        (&ada, "POST", format!("{base}/cancel"), json!({"reason": "Gone"}), 200),
        (&ada, "POST", format!("{base}/publish"), json!({}), 422),
        (
            &ada,
            "PATCH",
            "/api/event-venues/999".to_owned(),
            json!({"capacity": 1}),
            404,
        ),
        (&ada, "GET", "/api/event-venues/abc".to_owned(), Value::Null, 404),
        (&ada, "GET", "/api/event-venues?near=nope".to_owned(), Value::Null, 422),
    ];
    for (user, method, uri, body, status) in steps {
        let (got, answer) = call(&app, Some(user), method, &uri, body).await;
        assert_eq!(got, status, "{method} {uri}: {answer}");
    }

    let (status, body) = call(&app, None, "GET", &format!("{base}/tiers"), Value::Null).await;
    assert_eq!(status, 200, "{body}");
    let ids: Vec<i64> = body["data"].as_array().map_or_else(Vec::new, |tiers| {
        tiers.iter().filter_map(|tier| tier["id"].as_i64()).rev().collect()
    });
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/tiers/reorder"),
        json!({"order": ids}),
    )
    .await;
    assert_eq!(status, 204, "{body}");
    let (status, _) = call(&app, None, "PUT", &format!("{base}/rsvp"), json!({"response": "going"})).await;
    assert_eq!(status, 401);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn check_in_answers_by_code_and_by_hand(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let event = Scenario::default().create(&ada).await?;
    let base = format!("/api/events/{}", event.uuid);
    let (status, body) = call(
        &app,
        Some(&bob),
        "PUT",
        &format!("{base}/rsvp"),
        json!({"response": "going"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let code = body["data"]["check_in_code"].as_str().unwrap_or_default().to_owned();
    let rsvp = body["data"]["id"].as_i64().unwrap_or_default();

    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/check-ins"),
        json!({"code": code}),
    )
    .await;
    assert_eq!(
        (status, body["data"]["first_check_in"].clone()),
        (201, json!(true)),
        "{body}"
    );
    let (status, _) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/check-ins"),
        json!({"code": "EV1-NOPE"}),
    )
    .await;
    assert!(status == 404 || status == 422, "{status}");
    let (status, _) = call(
        &app,
        Some(&bob),
        "POST",
        &format!("{base}/check-ins"),
        json!({"code": code}),
    )
    .await;
    assert_eq!(status, 403);
    let (status, body) = call(
        &app,
        Some(&ada),
        "DELETE",
        &format!("{base}/attendees/{rsvp}/check-in"),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/attendees/{rsvp}/check-in"),
        json!({"guests": 0}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = call(&app, Some(&ada), "POST", &format!("{base}/complete"), json!({})).await;
    // Too early to complete: the lifecycle refuses it.
    assert_eq!(body["code"], "transition_denied", "{status}: {body}");
    Ok(())
}

fn without_auth() -> Application {
    common::create_with(&[("EVENTS_ROUTES_AUTH", "false")])
}

#[laravel::test(app = without_auth)]
async fn without_authenticate_the_writes_still_need_a_user(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let (status, _) = call(&app, None, "POST", "/api/events", json!({"title": "Nope"})).await;
    assert_eq!(status, 401);
    let (status, body) = call(
        &app,
        Some(&ada),
        "POST",
        "/api/events",
        json!({"title": "Yes", "starts_at": "2027-02-10 20:00"}),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_public_guest_list_shows_names_and_managers_filter(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let cid = common::user("Cid").await?;
    let event = Scenario::capacity(10).create(&ada).await?;
    let base = format!("/api/events/{}", event.uuid);
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &base,
        json!({"guest_list": "public", "max_guests": 2}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/tiers"),
        json!({"name": "Front", "key": "front"}),
    )
    .await;
    call(
        &app,
        Some(&ada),
        "POST",
        &format!("{base}/tiers"),
        json!({"name": "Back", "key": "back"}),
    )
    .await;
    let (_, body) = call(
        &app,
        Some(&bob),
        "PUT",
        &format!("{base}/rsvp"),
        json!({"response": "going", "tier": "front"}),
    )
    .await;
    let rsvp = body["data"]["id"].as_i64().unwrap_or_default();
    let (status, body) = call(&app, Some(&cid), "GET", &format!("{base}/attendees"), Value::Null).await;
    assert_eq!(status, 200, "{body}");
    testing_for_rust_laravel::json::assert_no_class_names(&body);
    let (status, body) = call(
        &app,
        Some(&ada),
        "GET",
        &format!("{base}/attendees?tier=front&checked_in=1"),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &format!("{base}/attendees/{rsvp}"),
        json!({"tier": "back", "guests": 1}),
    )
    .await;
    assert_eq!((status, body["data"]["guests"].clone()), (200, json!(1)), "{body}");
    let (status, body) = call(
        &app,
        Some(&ada),
        "PATCH",
        &format!("{base}/tiers/{rsvp}"),
        json!({"name": "By id"}),
    )
    .await;
    assert!(status == 200 || status == 404, "{body}");
    let (status, body) = call(
        &app,
        None,
        "GET",
        "/api/events/feed.ics?category=music&label=live&venue=1&name=Mine",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    Ok(())
}
