//! The PHP twin's contract fixtures, byte for byte: the schema, schedule resolution, reminder due
//! times, the code / token / input normalisers, a scenario of JSON API calls, the calendar and
//! the JSON-LD.

// Integer host keys and event ids; `tests/string_keys.rs` covers the `uuid-keys` / `ulid-keys` /
// `uuid-ids` / `ulid-ids` builds.
#![cfg(not(any(
    feature = "uuid-keys",
    feature = "ulid-keys",
    feature = "uuid-ids",
    feature = "ulid-ids"
)))]
// Test bodies follow the PHP scenarios step by step, and `laravel::test` needs `async`.
#![allow(clippy::too_many_lines, clippy::unused_async, clippy::type_complexity)]

mod common;

use std::collections::BTreeMap;

use events_for_rust_laravel::codes::{CheckInCodes, RandomCheckInCodes, sha256, token_hash};
use events_for_rust_laravel::error::EventsError;
use events_for_rust_laravel::input::{self, Localized, PriceInput};
use events_for_rust_laravel::models::Event;
use events_for_rust_laravel::time::{self, IsoDuration, ScheduleInput, WallTime};
use events_for_rust_laravel::{EventsConfig, events};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};

/// `{value}`, or `{error, message}` as the PHP `eventsOutcome`.
fn outcome(result: Result<Value, EventsError>) -> Value {
    match result {
        Ok(value) => json!({ "value": value }),
        Err(error) => json!({ "error": error.error_code(), "message": error.to_string() }),
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn pretty(value: &Value) -> Vec<u8> {
    let mut out = serde_json::to_string_pretty(value).unwrap_or_default();
    // PHP's JSON_PRETTY_PRINT indents with four spaces, escapes nothing it needn't, and the
    // fixtures end with a newline.
    out = reindent(&out);
    out.push('\n');
    out.into_bytes()
}

fn reindent(two: &str) -> String {
    two.lines()
        .map(|line| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            format!("{}{}", " ".repeat(spaces * 2), &line[spaces..])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[laravel::test(app = common::create)]
async fn the_schema_matches_the_php_twin(app: Application) -> laravel::Result<()> {
    let _ = &app;
    // The golden is the PHP twin's SQLite schema; the other legs check behaviour only.
    if !common::on_sqlite() {
        return Ok(());
    }
    testing_for_rust_laravel::schema::assert_matches_golden(
        common::DIR,
        "contract/schema.sqlite.json",
        &[
            "event_venues",
            "events",
            "event_admission_tiers",
            "event_rsvps",
            "event_hosts",
            "event_invitations",
            "event_reminder_deliveries",
        ],
    )
    .await
}

#[laravel::test(app = common::create)]
async fn schedules_resolve_as_in_the_php_twin(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let golden = testing_for_rust_laravel::goldens::json(common::DIR, "contract/schedule.json");
    let rules = EventsConfig::current().schedule_rules();
    let mut cases = Vec::new();
    for case in golden["cases"].as_array().into_iter().flatten() {
        let input = &case["input"];
        let schedule = ScheduleInput {
            starts_at: text(input, "starts_at").map(WallTime::from),
            ends_at: text(input, "ends_at").map(WallTime::from),
            duration: text(input, "duration"),
            all_day_from: text(input, "all_day_from"),
            all_day_through: text(input, "all_day_through"),
            doors_open_at: text(input, "doors_open_at").map(WallTime::from),
            timezone: None,
        };
        let zone = text(input, "timezone").unwrap_or_default();
        let result = time::resolve_schedule(&schedule, &zone, rules).map(|resolved| {
            json!({
                "timezone": resolved.timezone,
                "starts_at": time::zulu(resolved.starts_at),
                "ends_at": time::zulu(resolved.ends_at),
                "all_day": resolved.all_day,
                "doors_open_at": resolved.doors_open_at.map(time::zulu),
            })
        });
        cases.push(json!({ "input": input, "result": outcome(result) }));
    }
    let durations: Vec<Value> = golden["iso_durations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let value = text(row, "input").unwrap_or_default();
            json!({ "input": value, "valid": IsoDuration::parse(&value).is_some() })
        })
        .collect();
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/schedule.json",
        &pretty(&json!({ "cases": cases, "iso_durations": durations })),
    );
    Ok(())
}

#[test]
fn reminders_fall_due_as_in_the_php_twin() {
    let golden = testing_for_rust_laravel::goldens::json(common::DIR, "contract/reminders.json");
    let offsets = ["PT1H", "PT15M", "P1D", "P1DT2H", "P2D", "P1W", "PT24H", "nonsense"];
    let mut rows = Vec::new();
    for row in golden["events"].as_array().into_iter().flatten() {
        let input = &row["input"];
        let zone = text(input, "timezone").unwrap_or_default();
        let stored = text(input, "starts_at").unwrap_or_default();
        let starts_at: Timestamp = format!("{}Z", stored.replace(' ', "T"))
            .parse()
            .unwrap_or_else(|error| panic!("{error}"));
        let starts_on = text(input, "starts_on").and_then(|day| day.parse().ok());
        let all_day = input["all_day"].as_bool().unwrap_or(false);
        let anchor = time::reminder_anchor(starts_at, all_day, starts_on, &zone, (9, 0));
        let mut due = Map::new();
        for offset in offsets {
            due.insert(
                offset.to_owned(),
                json!(time::reminder_due(anchor, &zone, offset).map(time::zulu)),
            );
        }
        rows.push(json!({
            "event": row["event"],
            "input": input,
            "anchor": time::zulu(anchor),
            "due": due,
        }));
    }
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/reminders.json",
        &pretty(&json!({ "all_day_at": "09:00", "events": rows })),
    );
}

#[laravel::test(app = common::create)]
async fn codes_and_inputs_normalise_as_in_the_php_twin(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let golden = testing_for_rust_laravel::goldens::json(common::DIR, "contract/codes.json");
    let codes = RandomCheckInCodes;
    let code = "EV1-ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let column = |key: &str| golden[key].as_array().cloned().unwrap_or_default();

    let extract: Vec<Value> = golden["check_in"]["extract"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let input = text(row, "input").unwrap_or_default();
            json!({ "input": input, "code": codes.extract(&input) })
        })
        .collect();
    let tokens: Vec<Value> = column("invitation_tokens")
        .iter()
        .map(|row| {
            let input = text(row, "input").unwrap_or_default();
            json!({ "input": input, "hash": token_hash(&input) })
        })
        .collect();
    let keys: Vec<Value> = column("tier_keys")
        .iter()
        .map(|row| {
            let names: BTreeMap<String, String> = serde_json::from_value(row["name"].clone()).unwrap_or_default();
            let key = input::tier_name(&Localized::Locales(names))
                .and_then(|name| input::tier_key(None, &name))
                .map(Value::String);
            json!({ "name": row["name"], "key": outcome(key) })
        })
        .collect();
    let prices: Vec<Value> = column("prices")
        .iter()
        .map(|row| {
            let given = text(row, "input").unwrap_or_default();
            let price = input::price(Some(&PriceInput::Major(given.clone())))
                .map(|money| money.map_or(Value::Null, |money| money.to_json()));
            json!({ "input": given, "price": outcome(price) })
        })
        .collect();
    let lines: Vec<Value> = column("text")
        .iter()
        .map(|row| {
            let given = text(row, "input").unwrap_or_default();
            json!({ "input": given, "line": input::line(&given), "block": input::block(&given) })
        })
        .collect();
    let urls: Vec<Value> = column("online_urls")
        .iter()
        .map(|row| {
            let given = text(row, "input").unwrap_or_default();
            let url = input::online_url(Some(&given)).map(|url| json!(url));
            json!({ "input": given, "url": outcome(url) })
        })
        .collect();
    let reminders: Vec<Value> = column("reminders")
        .iter()
        .map(|row| {
            let given: Vec<String> = serde_json::from_value(row["input"].clone()).unwrap_or_default();
            let offsets = input::reminders(Some(&given)).map(|offsets| json!(offsets));
            json!({ "input": given, "offsets": outcome(offsets) })
        })
        .collect();

    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/codes.json",
        &pretty(&json!({
            "check_in": { "hash": { "code": code, "sha256": sha256(code) }, "extract": extract },
            "invitation_tokens": tokens,
            "tier_keys": keys,
            "prices": prices,
            "text": lines,
            "online_urls": urls,
            "reminders": reminders,
        })),
    );
    Ok(())
}

const UUID: &str = "<event>";

/// Every leaf where `actual` differs from `expected`, as `path: expected != actual`.
fn differences(path: &str, expected: &Value, actual: &Value, out: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            let left_keys: Vec<&String> = left.keys().collect();
            let right_keys: Vec<&String> = right.keys().collect();
            if left_keys != right_keys {
                out.push(format!("{path}: keys {left_keys:?} != {right_keys:?} in {actual}"));
            }
            for (key, value) in left {
                differences(
                    &format!("{path}.{key}"),
                    value,
                    right.get(key).unwrap_or(&Value::Null),
                    out,
                );
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            for (index, (value, other)) in left.iter().zip(right).enumerate() {
                differences(&format!("{path}.{index}"), value, other, out);
            }
        }
        _ if expected != actual => out.push(format!("{path}: {expected} != {actual}")),
        _ => {}
    }
}

/// Secret codes replaced, the event's uuid a placeholder (the PHP `eventsWireNormalise`).
fn normalise(value: Value, uuid: &str) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| {
                    let item = if key == "check_in_code" && item.is_string() {
                        json!("<code>")
                    } else {
                        normalise(item, uuid)
                    };
                    (key, item)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(|item| normalise(item, uuid)).collect()),
        Value::String(text) if !uuid.is_empty() => Value::String(text.replace(uuid, UUID)),
        other => other,
    }
}

fn localhost() -> Application {
    common::create_with(&[("APP_URL", "http://localhost")])
}

#[laravel::test(app = localhost)]
async fn the_api_answers_as_the_php_twin(app: Application) -> laravel::Result<()> {
    if !common::on_sqlite() {
        return Ok(());
    }
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let golden = testing_for_rust_laravel::goldens::json(common::DIR, "contract/api.json");
    let mut uuid = String::new();
    let mut code = String::new();
    let mut calls = Vec::new();
    let mut drift = Vec::new();
    for call in golden["calls"].as_array().into_iter().flatten() {
        let method = text(call, "method").unwrap_or_default();
        let uri = text(call, "uri").unwrap_or_default();
        let target = if uuid.is_empty() {
            uri.replace(UUID, "00000000-0000-0000-0000-000000000000")
        } else {
            uri.replace(UUID, &uuid)
        };
        let mut body = call["body"].clone();
        if body.get("code").and_then(Value::as_str) == Some("<code>") {
            body["code"] = json!(code);
        }
        let request = match method.as_str() {
            "GET" => app.get(&target),
            "POST" => app.post(&target),
            "PUT" => app.put(&target),
            "PATCH" => app.patch(&target),
            _ => app.delete(&target),
        }
        .header("accept", "application/json");
        let request = if body.is_null() { request } else { request.json(body) };
        let response = match call["actor"].as_str() {
            Some("ada") => request.acting_as(&ada).await,
            Some("bob") => request.acting_as(&bob).await,
            _ => request.await,
        };
        let status = response.status().as_u16();
        let answer = common::body(&response);
        if uuid.is_empty() && method == "POST" && status == 201 {
            uuid = answer["data"]["id"].as_str().unwrap_or_default().to_owned();
        }
        if let Some(issued) = answer["data"]["check_in_code"].as_str() {
            issued.clone_into(&mut code);
        }
        let replayed = json!({
            "method": method,
            "uri": uri,
            "actor": call["actor"],
            "body": call["body"],
            "status": status,
            "response": normalise(answer, &uuid),
        });
        differences(&format!("{method} {uri}"), call, &replayed, &mut drift);
        calls.push(replayed);
    }
    assert!(
        drift.is_empty(),
        "the API drifts from the PHP twin:\n{}",
        drift.join("\n")
    );
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/api.json",
        &pretty(&json!({ "calls": calls })),
    );

    let calendar = app.get(format!("/api/events/{uuid}/calendar.ics")).await;
    let header = |name: &str| {
        calendar
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let event = Event::query()
        .filter(Event::uuid.eq(uuid.parse::<laravel::str::Uuid>().unwrap_or_default()))
        .first()
        .await?
        .unwrap_or_else(|| panic!("the scenario's event"));
    let json_ld = events().json_ld(&event).await?;
    let lines: Vec<String> = calendar
        .text()
        .replace(&uuid, UUID)
        .split("\r\n")
        .map(str::to_owned)
        .collect();
    testing_for_rust_laravel::goldens::assert_bytes_match(
        common::DIR,
        "contract/calendar.json",
        &pretty(&json!({
            "status": calendar.status().as_u16(),
            "content_type": header("content-type"),
            "content_disposition": header("content-disposition"),
            "lines": lines,
            "json_ld": normalise(json_ld.unwrap_or(Value::Null), &uuid),
        })),
    );
    Ok(())
}
