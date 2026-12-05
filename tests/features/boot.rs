//! Boot checks: the configuration is validated, and the tag types exist once booted.

use laravel::testing::prelude::*;

use crate::common;

async fn boot_error(key: &str, value: &str) -> String {
    common::configure_with(common::provider(), &[(key, value)])
        .create()
        .boot()
        .await
        .err()
        .map_or_default(|error| error.to_string())
}

#[laravel::test]
async fn an_unsupported_key_type_stops_the_boot() {
    let error = boot_error("EVENTS_KEY_TYPE", "uuid").await;
    assert!(!error.is_empty(), "booted with EVENTS_KEY_TYPE=uuid");
}

#[laravel::test]
async fn an_unknown_timezone_stops_the_boot() {
    let error = boot_error("EVENTS_TIMEZONE", "Mars/Olympus").await;
    assert!(!error.is_empty(), "booted with EVENTS_TIMEZONE=Mars/Olympus");
}

#[laravel::test(app = common::create)]
async fn the_tag_types_are_defined(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let names: Vec<String> = tags_for_rust_laravel::tags()
        .await?
        .types()?
        .iter()
        .map(|tag_type| tag_type.name.clone())
        .collect();
    assert!(names.iter().any(|name| name == "events:category"), "{names:?}");
    assert!(names.iter().any(|name| name == "events:label"), "{names:?}");
    app.command("events:doctor").await.assert_successful();
    Ok(())
}
