//! No overselling under concurrency (the PHP `RealEngine` races): the event row lock makes every
//! seat decision serial, so capacity and ticket type limits stay exact and a code checks in once.
//! A row lock on PostgreSQL and MySQL; SQLite serialises writers (its busy refusals are retried
//! here, as a host would).

// Integer host keys and event ids; `tests/string_keys.rs` covers the `uuid-keys` / `ulid-keys` /
// `uuid-ids` / `ulid-ids` builds.
#![cfg(not(any(
    feature = "uuid-keys",
    feature = "ulid-keys",
    feature = "uuid-ids",
    feature = "ulid-ids"
)))]

mod common;

use std::future::Future;
use std::sync::LazyLock;

use common::{Scenario, User, r};
use events_for_rust_laravel::data::{RepairOptions, TierData, TierRef};
use events_for_rust_laravel::enums::RsvpStatus;
use events_for_rust_laravel::models::{AdmissionTier, Event};
use events_for_rust_laravel::{EventsError, events};
use laravel::testing::prelude::*;

/// A real database the tasks share (no per-test transaction): a file on SQLite, a database of
/// its own on PostgreSQL and MySQL.
fn create_shared(name: &str) -> Application {
    let connection = std::env::var("DB_CONNECTION").unwrap_or_else(|_| "sqlite".to_owned());
    let url = if connection == "sqlite" {
        let path = std::env::temp_dir().join(format!("events-{name}-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        format!("sqlite://{}?mode=rwc&busy_timeout=5000", path.display())
    } else {
        std::env::var("DATABASE_URL").unwrap_or_default()
    };
    let mut envs = common::environment(&[]);
    envs.retain(|(key, _)| key != "DB_CONNECTION" && key != "DATABASE_URL");
    envs.push(("DB_CONNECTION".to_owned(), connection));
    envs.push(("DATABASE_URL".to_owned(), url));
    common::bare(common::provider(), envs)
        .with_migrations(common::fixture_migrations())
        .create()
}

fn create_capacity() -> Application {
    create_shared("capacity")
}

fn create_tiers() -> Application {
    create_shared("tiers")
}

fn create_check_ins() -> Application {
    create_shared("check-ins")
}

/// The race tests share one PostgreSQL / MySQL database (each runs `migrate:fresh`): one at a time.
static SHARED: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// One write, retried while the database is too busy to take it (SQLite's busy refusal).
async fn retried<T, F, Fut>(write: F) -> Result<T, EventsError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T, EventsError>>,
{
    let mut attempts = 0;
    loop {
        attempts += 1;
        match write().await {
            Err(EventsError::Framework(_)) if attempts < 400 => tokio::task::yield_now().await,
            outcome => return outcome,
        }
    }
}

async fn users(count: usize) -> laravel::Result<Vec<User>> {
    let mut all = Vec::with_capacity(count);
    for index in 0..count {
        all.push(common::user(&format!("Racer{index}")).await?);
    }
    Ok(all)
}

/// Every user answers going at once; the statuses they got.
async fn race_going(event: &Event, users: &[User], tier: Option<&str>) -> laravel::Result<Vec<RsvpStatus>> {
    let tasks: Vec<_> = users
        .iter()
        .map(|user| {
            let (event, attendee, tier) = (event.clone(), r(user), tier.map(str::to_owned));
            laravel::task::spawn(async move {
                retried(|| {
                    let (event, attendee, tier) = (event.clone(), attendee.clone(), tier.clone());
                    async move {
                        events()
                            .of(&event)
                            .rsvp(&attendee)
                            .by(Some(&attendee))
                            .going(tier.map(TierRef::Key), 0, None)
                            .await
                    }
                })
                .await
                .map(|rsvp| rsvp.status)
            })
        })
        .collect();
    let mut statuses = Vec::with_capacity(tasks.len());
    for task in tasks {
        statuses.push(task.await??);
    }
    Ok(statuses)
}

fn count(statuses: &[RsvpStatus], status: RsvpStatus) -> usize {
    statuses.iter().filter(|found| **found == status).count()
}

async fn counters_hold() -> laravel::Result<()> {
    let report = events()
        .repair(RepairOptions {
            counts: true,
            orphans: false,
            dry_run: true,
            ..RepairOptions::default()
        })
        .await?;
    assert_eq!(report.counters_fixed, 0, "the stored counters drifted: {report:?}");
    Ok(())
}

#[laravel::test(app = create_capacity)]
async fn capacity_is_race_free(app: Application) -> laravel::Result<()> {
    let _one_at_a_time = SHARED.lock().await;
    app.command("migrate:fresh --force").await.assert_successful();
    common::freeze(&app, None);
    let organizer = common::user("Ada").await?;
    let event = Scenario::capacity(25).create(&organizer).await?;
    let racers = users(40).await?;

    let statuses = race_going(&event, &racers, None).await?;

    assert_eq!(count(&statuses, RsvpStatus::Going), 25);
    assert_eq!(count(&statuses, RsvpStatus::Waitlisted), 15);
    let fresh = Event::query().find(event.id).await?.unwrap_or(event);
    assert_eq!((fresh.seats_taken, fresh.waitlist_count), (25, 15));
    counters_hold().await
}

#[laravel::test(app = create_tiers)]
async fn tier_capacity_is_race_free(app: Application) -> laravel::Result<()> {
    let _one_at_a_time = SHARED.lock().await;
    app.command("migrate:fresh --force").await.assert_successful();
    common::freeze(&app, None);
    let organizer = common::user("Ada").await?;
    let event = Scenario::capacity(100).create(&organizer).await?;
    let handle = events().of(&event).by(Some(&r(&organizer)));
    let front = handle
        .tiers()
        .create(&TierData::new("Front row").key("front").capacity(5))
        .await?;
    handle.tiers().create(&TierData::new("Back").key("back")).await?;
    let racers = users(20).await?;

    let statuses = race_going(&event, &racers, Some("front")).await?;

    assert_eq!(count(&statuses, RsvpStatus::Going), 5);
    assert_eq!(count(&statuses, RsvpStatus::Waitlisted), 15);
    let tier = AdmissionTier::query().find(front.id).await?.unwrap_or(front);
    assert_eq!(tier.seats_taken, 5);
    let fresh = Event::query().find(event.id).await?.unwrap_or(event);
    assert_eq!(fresh.seats_taken, 5);
    counters_hold().await
}

#[laravel::test(app = create_check_ins)]
async fn a_code_checks_in_once_under_a_race(app: Application) -> laravel::Result<()> {
    let _one_at_a_time = SHARED.lock().await;
    app.command("migrate:fresh --force").await.assert_successful();
    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let organizer = common::user("Ada").await?;
    let bob = common::user("Bob").await?;
    let event = Scenario::default().create(&organizer).await?;
    let rsvp = events()
        .of(&event)
        .rsvp(&r(&bob))
        .by(Some(&r(&bob)))
        .going(None, 0, None)
        .await?;
    let code = rsvp.check_in_code_text().unwrap_or_default();

    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (event, actor, code) = (event.clone(), r(&organizer), code.clone());
            laravel::task::spawn(async move {
                retried(|| {
                    let (event, actor, code) = (event.clone(), actor.clone(), code.clone());
                    async move { events().of(&event).by(Some(&actor)).check_in(&code, None, false).await }
                })
                .await
                .map(|result| result.first_check_in)
            })
        })
        .collect();
    let mut firsts = 0;
    for task in tasks {
        if task.await?? {
            firsts += 1;
        }
    }
    assert_eq!(firsts, 1);
    Ok(())
}
