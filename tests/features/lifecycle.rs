//! The lifecycle: publish, postpone, reschedule, cancel, complete, move online, delete and restore.

use events_for_rust_laravel::enums::EventPhase;
use events_for_rust_laravel::events;
use events_for_rust_laravel::models::Event;
use events_for_rust_laravel::time::WallTime;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn an_event_walks_its_lifecycle(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario {
        publish: false,
        ..Scenario::default()
    }
    .create(&ada)
    .await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    assert_eq!(handle.phase()?, EventPhase::Draft);
    assert!(handle.can("publish").await?);
    handle.publish().await?;
    assert_eq!(handle.phase()?, EventPhase::Scheduled);
    handle.postpone(Some("Storm")).await?;
    assert_eq!(handle.phase()?, EventPhase::Postponed);
    handle
        .reschedule(&WallTime::from("2027-03-05 19:30"), None, None)
        .await?;
    assert_eq!(handle.phase()?, EventPhase::Rescheduled);
    assert!(handle.event().previous_starts_at.is_some());
    handle.move_online("https://meet.example.com/jazz", true).await?;
    assert_ne!(handle.allowed_transitions().await?.len(), 0);
    handle.cancel(Some("Gone")).await?;
    assert_eq!(handle.phase()?, EventPhase::Cancelled);
    let denied = handle.publish().await.err().map(|error| error.error_code());
    assert_eq!(denied, Some("transition_denied"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn strangers_may_not_transition(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let eve = r(&common::user("Eve").await?);
    let event = Scenario::default().create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&eve));
    let refused = handle.cancel(None).await.err().map(|error| error.error_code());
    assert_eq!(refused, Some("forbidden"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_deleted_event_hides_and_restores(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let uuid = event.uuid.to_string();
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    handle.delete(false).await?;
    assert!(events().find(&uuid).await?.is_none());
    handle.restore().await?;
    assert!(events().find(&uuid).await?.is_some());
    assert_eq!(events().browse(None).await?.len(), 1);
    assert!(events().find_by_slug("concert", None).await?.is_some());
    handle.delete(true).await?;
    assert!(Event::query().find(event.id).await?.is_none());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_event_completes_after_it_ends(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    common::freeze(&app, Some("2027-02-11T12:00:00Z"));
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    handle.complete().await?;
    assert_eq!(handle.phase()?, EventPhase::Completed);
    Ok(())
}
