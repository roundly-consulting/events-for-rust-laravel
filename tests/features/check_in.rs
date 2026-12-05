//! Check-in: codes (hashed, constant-time), the window, manual check-in, undo and the QR code.

use events_for_rust_laravel::enums::CheckInMethod;
use events_for_rust_laravel::events;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn a_code_checks_in_inside_the_window(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let code = rsvp.check_in_code_text().unwrap_or_default();
    assert!(code.starts_with("EV1-"));
    assert!(events().rsvps().find_by_code(&code.to_lowercase()).await?.is_some());

    let early = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&code, None, false)
        .await;
    assert_eq!(early.err().map(|error| error.error_code()), Some("check_in_refused"));

    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let first = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&format!("https://example.com/c?c={code}"), None, false)
        .await?;
    assert!(first.first_check_in);
    assert_eq!(first.method, CheckInMethod::Code);
    let again = events().check_in(&code, &r(&ada), None, false).await?;
    assert!(!again.first_check_in);

    let wrong = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in("EV1-NOPE", None, false)
        .await;
    assert!(wrong.is_err());

    let undone = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .attendees()
        .undo_check_in(&bob.clone().into())
        .await?;
    assert!(undone.checked_in_at.is_none());

    let manual = events()
        .of(&event)
        .by(Some(&r(&ada)))
        .attendees()
        .check_in(&bob.into(), Some(0))
        .await?;
    assert_eq!(manual.method, CheckInMethod::Manual);
    assert_eq!(events().of(&event).attendees().checked_in().await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_qr_code_carries_the_code(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::default().create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    let svg = events()
        .rsvps()
        .qr(&rsvp, None)
        .await?
        .map_or_else(String::new, |svg| svg.to_string());
    assert!(svg.starts_with("<svg") || svg.contains("<svg"), "{svg}");

    let rotated = events().rsvps().by(Some(&r(&ada))).rotate_code(&rsvp).await?;
    assert_ne!(rotated.check_in_code_text(), rsvp.check_in_code_text());
    let old = rsvp.check_in_code_text().unwrap_or_default();
    assert!(events().rsvps().find_by_code(&old).await?.is_none());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_fake_sees_check_ins_and_undos(app: Application) -> laravel::Result<()> {
    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let fake: std::sync::Arc<events_for_rust_laravel::EventsFake> =
        app.swap(events_for_rust_laravel::EventsFake::default());
    let ada = common::user("Ada").await?;
    common::freeze(&app, None);
    let event = Scenario::default().create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let rsvp = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;
    common::freeze(&app, Some("2027-02-10T18:30:00Z"));
    let code = rsvp.check_in_code_text().unwrap_or_default();
    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .check_in(&code, None, false)
        .await?;
    fake.assert_checked_in(Some(event.id), Some(&bob));
    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .attendees()
        .undo_check_in(&bob.clone().into())
        .await?;
    fake.assert_check_in_undone(Some(event.id));
    Ok(())
}
