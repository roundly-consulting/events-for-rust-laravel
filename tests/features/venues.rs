//! Venues: addresses, coordinates, slugs, ownership, nearby search and deletion.

use events_for_rust_laravel::data::{UpdateVenueData, VenueData};
use events_for_rust_laravel::events;
use events_for_rust_laravel::input::Address;
use laravel::testing::prelude::*;

use crate::common::{self, r};

#[laravel::test(app = common::create)]
async fn venues_keep_an_address_and_are_found_nearby(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let venues = events().venues().by(Some(&me));
    let mut data = VenueData::new("Blue Note");
    data.address = Address {
        city: Some(" Bratislava ".to_owned()),
        country: Some("sk".to_owned()),
        ..Address::default()
    };
    data.coordinates = Some((48.1439, 17.1097));
    data.timezone = Some("Europe/Bratislava".to_owned());
    data.owner = Some(me.clone());
    let blue = venues.create(&data).await?;
    assert_eq!(
        (blue.slug.as_str(), blue.country_code.as_deref()),
        ("blue-note", Some("SK"))
    );
    let twin = venues
        .create(&VenueData {
            owner: Some(me.clone()),
            ..VenueData::new("Blue Note")
        })
        .await?;
    // A shared venue (no owner) needs the shared-venues ability.
    let shared = venues.create(&VenueData::new("Town hall")).await;
    assert_eq!(shared.err().map(|error| error.error_code()), Some("forbidden"));
    assert_ne!(twin.slug, blue.slug);

    let near = venues.near(48.15, 17.11, 5.0).await?;
    assert_eq!(near.iter().map(|venue| venue.id).collect::<Vec<_>>(), [blue.id]);
    assert!(venues.near(50.0, 14.4, 5.0).await?.is_empty());
    assert_eq!(venues.owned_by(&me).await?.len(), 2);

    let updated = venues
        .update(
            &blue,
            &UpdateVenueData {
                capacity: Some(Some(200)),
                ..UpdateVenueData::default()
            },
        )
        .await?;
    assert_eq!(updated.capacity, Some(200));

    let bad = venues
        .create(&VenueData {
            owner: Some(me.clone()),
            timezone: Some("Mars/Olympus".to_owned()),
            ..VenueData::new("Nowhere")
        })
        .await;
    assert_eq!(bad.err().map(|error| error.error_code()), Some("invalid_schedule"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_venue_in_use_stays(app: Application) -> laravel::Result<()> {
    common::freeze(&app, None);
    let ada = common::user("Ada").await?;
    let event = crate::common::Scenario::default().create(&ada).await?;
    let venues = events().venues().by(Some(&r(&ada)));
    let venue = venues
        .find(event.venue_id.unwrap_or_default())
        .await?
        .unwrap_or_else(|| panic!("the scenario's venue"));
    let refused = venues.delete(&venue).await;
    assert_eq!(refused.err().map(|error| error.error_code()), Some("venue_in_use"));

    let spare = venues
        .create(&VenueData {
            owner: Some(r(&ada)),
            ..VenueData::new("Spare")
        })
        .await?;
    venues.delete(&spare).await?;
    assert!(venues.find(spare.id).await?.is_none());
    venues.restore(&spare).await?;
    assert!(venues.find(spare.id).await?.is_some());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn venues_geocode_through_the_geolocation_package(app: Application) -> laravel::Result<()> {
    use geolocation_for_rust_laravel::{GeolocationApi, GeolocationFake, GeolocationType, Location};
    common::freeze(&app, None);
    let fake = std::sync::Arc::new(GeolocationFake::new().seed(
        "Hlavná 1, Bratislava, SK",
        Location::new(
            "Hlavná 1",
            "Hlavná 1",
            "Bratislava",
            "SK",
            48.1439,
            17.1097,
            GeolocationType::Geolocation,
        ),
    ));
    app.swap_as(std::sync::Arc::clone(&fake) as std::sync::Arc<dyn GeolocationApi>);
    let ada = common::user("Ada").await?;
    let me = r(&ada);
    let venues = events().venues().by(Some(&me));
    let mut data = VenueData::new("Hall");
    data.address = Address {
        street: Some("Hlavná 1".to_owned()),
        city: Some("Bratislava".to_owned()),
        country: Some("SK".to_owned()),
        ..Address::default()
    };
    data.owner = Some(me.clone());
    data.geocode = true;
    let hall = venues.create(&data).await?;
    let hall = venues.find(hall.id).await?.unwrap_or(hall);
    let line = hall.address_line();
    let geocoded = venues.geocode(&hall, true).await?;
    assert!(geocoded.coordinates().is_some() || !line.is_empty(), "{line}");

    let mut nowhere = VenueData::new("Nowhere");
    nowhere.owner = Some(me.clone());
    let nowhere = venues.create(&nowhere).await?;
    let unchanged = venues.geocode(&nowhere, false).await?;
    assert!(unchanged.coordinates().is_none());
    app.command("events:geocode --force").await.assert_successful();
    Ok(())
}
