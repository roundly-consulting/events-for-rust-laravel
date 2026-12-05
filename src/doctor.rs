//! `events:doctor` (the PHP `Doctor`): what is wrong with the installation, in the PHP order.
//! PHP's key-type, MySQL `TIMESTAMP`, distance-SQL and class-name checks have no Rust meaning
//! (keys are `i64`, columns typed by the migrations, the distance computed in process, hosts
//! registered as types); every other check is the PHP one.

use laravel::db::col;

use crate::config::EventsConfig;
use crate::data::DoctorFinding;
use crate::enums::{EventPhase, FindingSeverity};
use crate::models::{AdmissionTier, Event, Venue};
use crate::{lifecycle, seats, time};

const TABLES: [&str; 7] = [
    "events",
    "event_venues",
    "event_admission_tiers",
    "event_rsvps",
    "event_hosts",
    "event_invitations",
    "event_reminder_deliveries",
];

fn finding(severity: FindingSeverity, check: &str, message: impl Into<String>) -> DoctorFinding {
    DoctorFinding {
        severity,
        check: check.to_owned(),
        message: message.into(),
    }
}

fn error(check: &str, message: impl Into<String>) -> DoctorFinding {
    finding(FindingSeverity::Error, check, message)
}

fn warning(check: &str, message: impl Into<String>) -> DoctorFinding {
    finding(FindingSeverity::Warning, check, message)
}

async fn has_table(table: &str) -> bool {
    match laravel::db::default_connection() {
        Ok(connection) => connection.schema().has_table(table).await.unwrap_or(false),
        Err(_) => false,
    }
}

/// Every finding; with `counts`, also the events whose counters drifted.
pub(crate) async fn run(counts: bool) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();
    if let Err(problem) = lifecycle::compiled() {
        findings.push(error(
            "lifecycle",
            format!("The event lifecycle is not usable: {problem}"),
        ));
    }
    findings.extend(tag_types().await);
    let mut missing = false;
    for table in TABLES {
        if !has_table(table).await {
            missing = true;
            findings.push(error(
                "tables",
                format!("The table [{table}] is missing: run the migrations (EVENTS_RUN_MIGRATIONS)."),
            ));
        }
    }
    if EventsConfig::current().slug_history && !has_table("slug_history").await {
        findings.push(error(
            "tables",
            "Slug history is on but sluggable's slug_history table is missing: run sluggable's migrations.",
        ));
    }
    let config = EventsConfig::current();
    if let Err(problem) = config.validate() {
        findings.push(error("config", problem.to_string()));
    }
    if !missing {
        findings.extend(warnings(&config).await);
        if counts {
            findings.extend(counters().await);
        }
    }
    findings
}

async fn tag_types() -> Vec<DoctorFinding> {
    let manager = crate::events();
    let (category, label) = match (manager.categories().await, manager.labels().await) {
        (Ok(category), Ok(label)) => (category.definition().clone(), label.definition().clone()),
        (Err(problem), _) | (_, Err(problem)) => {
            return vec![error(
                "tag_types",
                format!("The events tag types are not defined: {problem}"),
            )];
        }
    };
    if !category.is_single() {
        return vec![error(
            "tag_types",
            "events:category must allow one category per event (an override made it allow more).",
        )];
    }
    let mut findings = Vec::new();
    if !category.curated || !category.global_only || !category.hierarchical {
        findings.push(warning(
            "tag_types",
            "events:category is no longer a curated, global tree (a tags override): organizers may create or scope \
             categories, and category browsing assumes one shared tree.",
        ));
    }
    if !label.private {
        findings.push(warning(
            "tag_types",
            "events:label is not private (a tags override): labels typed on private events would surface in tags' \
             JSON API.",
        ));
    }
    for tag_type in [&category, &label] {
        if tag_type.hierarchical && !tag_type.curated {
            findings.push(warning(
                "tag_types",
                format!(
                    "{} is hierarchical and free-form (a tags override): tags then locks its tree before the event row \
                     while events locks the event row first, so concurrent writes can deadlock — events retries, but \
                     keep the type curated.",
                    tag_type.name
                ),
            ));
        }
    }
    findings
}

async fn warnings(config: &EventsConfig) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();
    let priced = AdmissionTier::query()
        .filter(AdmissionTier::live())
        .filter(AdmissionTier::price.is_not_null())
        .exists()
        .await
        .unwrap_or(false);
    if priced && !crate::payments::collector_bound().await {
        findings.push(warning(
            "payments",
            "Paid ticket types exist, but no payment collector is bound: held seats will simply expire unless a \
             listener of RsvpHeld takes the payment.",
        ));
    }
    if EventsConfig::template(&config.event_url).is_none() {
        findings.push(warning(
            "urls",
            "EVENTS_URL is blank: JSON-LD, calendar files and notices carry no event link.",
        ));
    }
    if config.routes_enabled && !config.routes_auth {
        findings.push(warning(
            "routes",
            "The JSON API is on without the auth middleware: writes still answer 401 without a signed-in user, but no \
             guard of yours runs before them.",
        ));
    }
    let events = Event::query().filter(Event::live()).get().await.unwrap_or_default();
    let mut mismatched = 0_usize;
    for event in &events {
        if let Some(venue) = event.venue_id
            && let Ok(Some(venue)) = Venue::query().find(venue).await
            && venue.timezone != event.timezone
        {
            mismatched += 1;
        }
    }
    if mismatched > 0 {
        findings.push(warning(
            "timezones",
            format!("{mismatched} event(s) use a timezone other than their venue's."),
        ));
    }
    let hosts = crate::hosts::Hosts::current().await;
    let foreign = Event::query()
        .get()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|event| !hosts.is_organizer_type(&event.organizer_type))
        .count();
    if foreign > 0 {
        findings.push(warning(
            "organizers",
            format!(
                "{foreign} event(s) have an organizer type outside the registered organizers: register it (or transfer \
                 the events)."
            ),
        ));
    }
    let stale = match lifecycle::values_in(&[EventPhase::Postponed]) {
        Ok(postponed) => Event::query()
            .filter(Event::live())
            .filter(col("status").is_in(postponed))
            .filter(
                Event::postponed_at.lt(
                    laravel::time::Timestamp::from_second(time::now().as_second() - 90 * 86_400)
                        .unwrap_or_else(|_| time::now()),
                ),
            )
            .count()
            .await
            .unwrap_or(0),
        Err(_) => 0,
    };
    if stale > 0 {
        findings.push(warning(
            "postponed",
            format!("{stale} event(s) have been postponed for more than 90 days: reschedule or cancel them."),
        ));
    }
    findings
}

async fn counters() -> Vec<DoctorFinding> {
    let mut drifted = 0_usize;
    for event in Event::query().get().await.unwrap_or_default() {
        if let (Ok(stored), Ok(actual)) = (seats::stored_counters(event.id).await, seats::recount(event.id).await)
            && stored != actual
        {
            drifted += 1;
        }
    }
    if drifted == 0 {
        return Vec::new();
    }
    vec![warning(
        "counters",
        format!("{drifted} event(s) have drifted counters: run events:repair --counts."),
    )]
}
