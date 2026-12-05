//! The fake records what ran, once the transaction commits.

use std::sync::Arc;

use events_for_rust_laravel::enums::{EventOperation, RsvpStatus};
use events_for_rust_laravel::{EventsFake, events};
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn the_fake_records_operations(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let fake: Arc<EventsFake> = app.swap(EventsFake::default());
    fake.assert_nothing_happened();
    let ada = common::user("Ada").await?;
    let bob = r(&common::user("Bob").await?);
    let event = Scenario::default().create(&ada).await?;
    events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(None, 0, None)
        .await?;

    fake.assert_created(Some(event.id));
    fake.assert_published(Some(event.id));
    fake.assert_venue_created();
    fake.assert_rsvped(Some(event.id), Some(&bob), Some(RsvpStatus::Going));
    fake.assert_nothing_cancelled();
    fake.assert_nothing_promoted();
    assert_eq!(fake.recorded(Some(EventOperation::Publish)).len(), 1);
    assert!(fake.recorded(None).iter().any(|record| record.about(Some(&bob))));
    Ok(())
}
