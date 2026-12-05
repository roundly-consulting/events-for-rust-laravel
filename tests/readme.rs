//! The README's usage example, run as written.

use std::sync::Arc;

use events_for_rust_laravel::{EventsApi, EventsFake, EventsServiceProvider, events};
use laravel::testing::prelude::*;
use package_toolkit_for_rust_laravel::locale;

fn create() -> Application {
    testing_for_rust_laravel::app::configure(env!("CARGO_MANIFEST_DIR"), EventsServiceProvider).create()
}

fn create_repeating() -> Application {
    testing_for_rust_laravel::app::configure(env!("CARGO_MANIFEST_DIR"), EventsServiceProvider)
        .with_envs([("EVENTS_REPEAT", "2")])
        .create()
}

#[laravel::test(app = create)]
async fn the_readme_example_works(app: Application) -> laravel::Result<()> {
    let _ = &app;
    assert_eq!(events().await?.greet("Ada").await?, "Hello, Ada!");

    locale::set("sk");
    assert_eq!(events().await?.greet("Ada").await?, "Ahoj, Ada!");
    Ok(())
}

#[laravel::test(app = create_repeating)]
async fn the_greeting_repeats_as_configured(app: Application) -> laravel::Result<()> {
    let _ = &app;
    assert_eq!(events().await?.greet("Ada").await?, "Hello, Ada! Hello, Ada!");
    Ok(())
}

#[laravel::test(app = create)]
async fn the_fake_records_calls(app: Application) -> laravel::Result<()> {
    let fake = Arc::new(EventsFake::default());
    app.swap_as(fake.clone() as Arc<dyn EventsApi>);
    fake.assert_nothing_greeted();

    assert_eq!(events().await?.greet("Ada").await?, "greeted Ada");
    fake.assert_greeted("Ada");
    assert_eq!(fake.greeted(), vec!["Ada".to_owned()]);
    Ok(())
}

#[test]
#[should_panic(expected = "wasn't greeted")]
fn the_fake_fails_on_a_missing_call() {
    EventsFake::default().assert_greeted("Ada");
}

#[test]
#[should_panic(expected = "EVENTS_REPEAT")]
fn an_out_of_range_setting_stops_the_app() {
    let _ = testing_for_rust_laravel::app::configure(env!("CARGO_MANIFEST_DIR"), EventsServiceProvider)
        .with_envs([("EVENTS_REPEAT", "9")])
        .create();
}
