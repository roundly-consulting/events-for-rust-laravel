//! The host-test assertions (PHP `EventExpectations`): they read the stored RSVP, with or
//! without the fake.

use std::panic::AssertUnwindSafe;

use events_for_rust_laravel::events;
use events_for_rust_laravel::testing::{assert_checked_in_to, assert_going_to, assert_waitlisted_for};
use futures_util::FutureExt;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

/// The panic message of `future`, which must panic.
async fn failure(future: impl Future<Output = ()>) -> String {
    let Err(payload) = AssertUnwindSafe(future).catch_unwind().await else {
        panic!("the assertion passed");
    };
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default()
}

#[laravel::test(app = common::create)]
async fn the_assertions_read_the_stored_rsvp(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(1).create(&ada).await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let dee = r(&common::user("Dee").await?);
    for user in [&bob, &cid] {
        events()
            .of(&event)
            .rsvp(user)
            .by(Some(user))
            .going(None, 0, None)
            .await?;
    }

    assert_going_to(&bob, &event).await;
    assert_waitlisted_for(&cid, &event).await;
    assert_eq!(
        failure(assert_going_to(&cid, &event)).await,
        "Expected the attendee to be going to the event, but they are waitlisted."
    );
    assert_eq!(
        failure(assert_waitlisted_for(&dee, &event)).await,
        "Expected the attendee to be on the waitlist, but they are not on its list."
    );
    assert_eq!(
        failure(assert_checked_in_to(&bob, &event)).await,
        "Expected the attendee to be checked in to the event, but they are not."
    );

    events()
        .of(&event)
        .by(Some(&r(&ada)))
        .attendees()
        .check_in(&bob.clone().into(), Some(0))
        .await?;
    assert_checked_in_to(&bob, &event).await;
    Ok(())
}
