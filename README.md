<!-- roundly-hero:start -->
<p align="center">
  <a href="https://roundly-consulting.com/open-source/docs/events-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=events-for-rust-laravel">
    <img src="https://raw.githubusercontent.com/roundly-consulting/events-for-rust-laravel/main/art/hero.png" alt="Events for Rust Laravel — Roundly open source" width="100%">
  </a>
</p>
<!-- roundly-hero:end -->

<!-- roundly-badges:start -->
<p align="center">
  <a href="https://crates.io/crates/events-for-rust-laravel"><img src="https://img.shields.io/crates/v/events-for-rust-laravel?style=flat-square&label=release" alt="Latest release"></a>
  <a href="https://docs.rs/events-for-rust-laravel"><img src="https://img.shields.io/docsrs/events-for-rust-laravel?style=flat-square&label=docs.rs" alt="docs.rs"></a>
  <a href="https://github.com/roundly-consulting/events-for-rust-laravel/actions/workflows/run-tests.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/events-for-rust-laravel/run-tests.yml?branch=main&style=flat-square&label=tests" alt="Tests"></a>
  <a href="https://github.com/roundly-consulting/events-for-rust-laravel/actions/workflows/lint.yml"><img src="https://img.shields.io/github/actions/workflow/status/roundly-consulting/events-for-rust-laravel/lint.yml?branch=main&style=flat-square&label=lint" alt="Lint"></a>
  <a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/donate-support%20our%20open%20source-F24E29?style=flat-square&logo=stripe&logoColor=white" alt="Donate"></a>
  <a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/patreon-become%20a%20patron-F96854?style=flat-square&logo=patreon&logoColor=white" alt="Patreon"></a>
  <a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=events-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=flat-square&logo=bitcoin&logoColor=white" alt="Crypto"></a>
</p>
<!-- roundly-badges:end -->

# Events for Rust Laravel

Real-world events for Laravel Rust: venues, schedules in any time zone, ticket types and prices,
RSVPs with capacity and a waitlist that can't oversell, invitations, check-in by QR code,
calendar feeds, JSON-LD and an optional JSON API. The Rust twin of
[events-for-laravel](https://github.com/roundly-consulting/events-for-laravel), on the same tables
and wire formats.

## Installation

Requires Rust 1.99 and Laravel Rust 0.4.

```bash
cargo add events-for-rust-laravel
cargo add lifecycle-for-rust-laravel
cargo add tags-for-rust-laravel
cargo add media-library-for-rust-laravel
cargo add translatable-for-rust-laravel
cargo add sluggable-for-rust-laravel
cargo add query-builder-for-rust-laravel
cargo add money-for-rust-laravel
cargo add geolocation-for-rust-laravel
cargo add qr-for-rust-laravel
```

Host models keyed by UUID or ULID take the `uuid-keys` / `ulid-keys` feature (`EVENTS_KEY_TYPE`);
events keyed by UUID or ULID take `uuid-ids` / `ulid-ids` (`EVENTS_PRIMARY_KEY_TYPE`):

```toml
events-for-rust-laravel = { version = "0.2", features = ["uuid-keys", "uuid-ids"] }
```

Your app adds those crates' providers too. The crate's `sqlite`, `postgres` and
`mysql` features are for its standalone builds, tests and docs.rs only: your app's own
`laravel-rust` driver feature (`database-postgres`, `database-mysql` or `database-sqlite`)
completes the build.

## Usage

Register your host models in their roles, with the event on the lifecycle, tags and media
providers:

```rust
use events_for_rust_laravel::models::Event;
use events_for_rust_laravel::{EventsServiceProvider, events};

providers.add(EventsServiceProvider::new().organizer::<User>("user").attendee::<User>("user"));
providers.add(LifecycleServiceProvider::new().subject::<Event>());
providers.add(TagsServiceProvider::new().taggable::<Event>("event"));
providers.add(MediaLibraryServiceProvider::default().model::<Event>());
```

Then create, publish and fill an event:

```rust
use events_for_rust_laravel::ModelRef;
use events_for_rust_laravel::data::CreateEventData;
use events_for_rust_laravel::time::ScheduleInput;

let organizer = ModelRef::of(&ada);
let mut data = CreateEventData::new(
    "Jazz Night",
    organizer.clone(),
    ScheduleInput::starting("2027-02-12 20:00").lasting("PT3H"),   // wall clock in the event's zone
);
data.capacity = Some(120);
let event = events().create(&data).await?;
events().of(&event).by(Some(&organizer)).publish().await?;

let guest = ModelRef::of(&bob);
let rsvp = events().of(&event).rsvp(&guest).by(Some(&guest)).going(None, 0, None).await?;
// RsvpStatus::Going, or Waitlisted once the 120 seats are taken
```

<!-- roundly-docs:start -->
## Documentation

The full documentation (configuration, every feature and its API, and testing) lives on our
website: **[roundly-consulting.com/open-source/docs/events-for-rust-laravel](https://roundly-consulting.com/open-source/docs/events-for-rust-laravel?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=events-for-rust-laravel)**

Release notes are in [CHANGELOG.md](CHANGELOG.md). To contribute, see the
[contributing guide](https://github.com/roundly-consulting/.github/blob/main/CONTRIBUTING.md).
<!-- roundly-docs:end -->

<!-- roundly-support:start -->
## Support our work

This crate is free and open source, built and maintained by
[Roundly Consulting](https://roundly-consulting.com/open-source?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=events-for-rust-laravel).
If it saves you time, please consider supporting our open-source work — a one-time donation, a
monthly pledge on Patreon or a crypto donation helps fund maintenance, new features and new
packages.

<a href="https://donate.stripe.com/dRmeVe8FX5PF1Qd9pXcEw00"><img src="https://img.shields.io/badge/Donate-Support%20Roundly%20open%20source-F24E29?style=for-the-badge&logo=stripe&logoColor=white" alt="Donate to Roundly open source"></a>
<a href="https://www.patreon.com/cw/roundly"><img src="https://img.shields.io/badge/Patreon-Become%20a%20patron-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Become a patron on Patreon"></a>
<a href="https://roundly-consulting.com/support-us?utm_source=github&utm_medium=readme&utm_campaign=open-source&utm_content=events-for-rust-laravel#crypto"><img src="https://img.shields.io/badge/Crypto-BTC%20%C2%B7%20ETH%20%C2%B7%20BNB%20%C2%B7%20SOL-F7931A?style=for-the-badge&logo=bitcoin&logoColor=white" alt="Donate crypto: BTC, ETH, BNB or SOL"></a>
<!-- roundly-support:end -->

## License

The MIT License (MIT). See [LICENSE.md](LICENSE.md).
