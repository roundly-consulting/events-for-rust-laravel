//! Ticket types: keys, prices, capacity, sale windows, ordering and removal.

use events_for_rust_laravel::data::{TierData, TierRef, UpdateTierData};
use events_for_rust_laravel::enums::RsvpStatus;
use events_for_rust_laravel::events;
use laravel::testing::prelude::*;

use crate::common::{self, Scenario, r};

#[laravel::test(app = common::create)]
async fn tiers_get_keys_prices_and_an_order(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(50).create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    let free = handle.tiers().create(&TierData::new("General admission")).await?;
    let vip = handle
        .tiers()
        .create(&TierData::new("VIP & Friends").price("25.50").capacity(2))
        .await?;
    assert_eq!(
        (free.key.as_str(), vip.key.as_str()),
        ("general-admission", "vip-friends")
    );
    assert!(free.price_money().is_none());
    assert_eq!(
        vip.price_money().map(|money| money.to_decimal()),
        Some("25.50".to_owned())
    );

    let taken = handle.tiers().create(&TierData::new("VIP").key("vip-friends")).await;
    assert_eq!(taken.err().map(|error| error.error_code()), Some("tier_key_taken"));

    handle
        .tiers()
        .reorder(&[TierRef::Id(vip.id), TierRef::Id(free.id)])
        .await?;
    let keys: Vec<String> = handle.tiers().all().await?.into_iter().map(|tier| tier.key).collect();
    assert_eq!(keys, ["vip-friends", "general-admission"]);

    let updated = handle
        .tiers()
        .update(
            "vip-friends",
            &UpdateTierData {
                capacity: Some(Some(3)),
                hidden: Some(true),
                ..UpdateTierData::default()
            },
        )
        .await?;
    assert_eq!((updated.capacity, updated.hidden), (Some(3), true));
    assert_eq!(handle.tiers().available().await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_sold_out_tier_waitlists_and_a_used_one_stays(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = Scenario::capacity(50).create(&ada).await?;
    let handle = events().of(&event).by(Some(&r(&ada)));
    handle
        .tiers()
        .create(&TierData::new("Front").key("front").capacity(1))
        .await?;
    handle.tiers().create(&TierData::new("Back").key("back")).await?;
    let bob = r(&common::user("Bob").await?);
    let cid = r(&common::user("Cid").await?);
    let first = events()
        .of(&event)
        .rsvp(&bob)
        .by(Some(&bob))
        .going(Some("front".into()), 0, None)
        .await?;
    let second = events()
        .of(&event)
        .rsvp(&cid)
        .by(Some(&cid))
        .going(Some("front".into()), 0, None)
        .await?;
    assert_eq!(
        (first.status, second.status),
        (RsvpStatus::Going, RsvpStatus::Waitlisted)
    );

    let dee = r(&common::user("Dee").await?);
    let missing = events().of(&event).rsvp(&dee).by(Some(&dee)).going(None, 0, None).await;
    assert_eq!(missing.err().map(|error| error.error_code()), Some("tier_required"));

    let in_use = handle.tiers().remove("front").await;
    assert!(in_use.is_err());
    let moved = handle.attendees().change_tier(&bob.clone().into(), "back").await?;
    assert_eq!(moved.status, RsvpStatus::Going);
    Ok(())
}
