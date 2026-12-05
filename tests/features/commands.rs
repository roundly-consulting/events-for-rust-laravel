//! The console commands: sweep, repair, doctor, install and geocode.

use events_for_rust_laravel::events;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn the_commands_run(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(3).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;

    app.command("events:sweep").await.assert_successful();
    app.command("events:repair --dry-run").await.assert_successful();
    app.command("events:repair --counts").await.assert_successful();
    app.command("events:doctor --counts").await.assert_successful();
    app.command("events:doctor --json").await.assert_successful();
    app.command("events:install").await.assert_successful();
    app.command("events:geocode --missing").await.assert_successful();
    Ok(())
}

fn open_routes() -> Application {
    common::create_with(&[("EVENTS_ROUTES_AUTH", "false")])
}

#[laravel::test(app = open_routes)]
async fn the_doctor_warns_about_drift(app: Application) -> laravel::Result<()> {
    use events_for_rust_laravel::data::TierData;
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(3).create(&ada).await?;
    let mut handle = events().of(&event).by(Some(&r(&ada)));
    handle
        .tiers()
        .create(&TierData::new("Paid").key("paid").price("10"))
        .await?;
    handle.postpone(None).await?;
    let mut stale = event.clone();
    stale
        .update()
        .timezone("UTC")
        .postponed_at(laravel::time::Timestamp::from_second(1_700_000_000)?)
        .organizer_type("robot")
        .await?;
    let report = app.command("events:doctor --json").await;
    for check in ["payments", "urls", "routes", "timezones", "organizers", "postponed"] {
        report.assert_output_contains(check);
    }
    Ok(())
}
