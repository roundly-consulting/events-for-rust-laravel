//! The README's example, as written.

// Integer host keys and event ids; `tests/string_keys.rs` covers the `uuid-keys` / `ulid-keys` /
// `uuid-ids` / `ulid-ids` builds.
#![cfg(not(any(
    feature = "uuid-keys",
    feature = "ulid-keys",
    feature = "uuid-ids",
    feature = "ulid-ids"
)))]

mod common;

use common::User;
use events_for_rust_laravel::ModelRef;
use events_for_rust_laravel::data::CreateEventData;
use events_for_rust_laravel::enums::{EventPhase, RsvpStatus};
use events_for_rust_laravel::events;
use events_for_rust_laravel::time::ScheduleInput;
use laravel::testing::prelude::*;

#[laravel::test(app = common::create)]
async fn the_readme_example_runs(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada: User = common::user("Ada").await?;
    let bob: User = common::user("Bob").await?;

    let organizer = ModelRef::of(&ada);
    let mut data = CreateEventData::new(
        "Jazz Night",
        organizer.clone(),
        ScheduleInput::starting("2027-02-12 20:00").lasting("PT3H"),
    );
    data.capacity = Some(120);
    let event = events().create(&data).await?;
    events().of(&event).by(Some(&organizer)).publish().await?;

    let guest = ModelRef::of(&bob);
    let rsvp = events()
        .of(&event)
        .rsvp(&guest)
        .by(Some(&guest))
        .going(None, 0, None)
        .await?;

    assert_eq!(rsvp.status, RsvpStatus::Going);
    let fresh = events().find_or_fail(&event.uuid.to_string()).await?;
    assert_eq!(events().of(&fresh).phase()?, EventPhase::Scheduled);
    assert_eq!(fresh.seats_taken, 1);
    Ok(())
}

#[test]
fn the_readme_shows_the_tested_example() {
    let readme = std::fs::read_to_string(format!("{}/README.md", common::DIR)).unwrap_or_default();
    for line in [
        "ScheduleInput::starting(\"2027-02-12 20:00\").lasting(\"PT3H\"),",
        "data.capacity = Some(120);",
        "let event = events().create(&data).await?;",
        "events().of(&event).by(Some(&organizer)).publish().await?;",
        "let rsvp = events().of(&event).rsvp(&guest).by(Some(&guest)).going(None, 0, None).await?;",
        "providers.add(EventsServiceProvider::new().organizer::<User>(\"user\").attendee::<User>(\"user\"));",
    ] {
        assert!(readme.contains(line), "the README lost: {line}");
    }
}
