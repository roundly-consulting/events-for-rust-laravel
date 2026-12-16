//! The package's behaviour, as the PHP twin's feature tests pin it: RSVPs and capacity, the
//! waitlist, ticket types, check-in, the lifecycle, invitations, co-hosts, venues, calendars,
//! the fake, the commands and the JSON API. One binary keeps the link and the disk small.

// Integer host keys and event ids; `tests/string_keys.rs` covers the `uuid-keys` / `ulid-keys` /
// `uuid-ids` / `ulid-ids` builds.
#![cfg(not(any(
    feature = "uuid-keys",
    feature = "ulid-keys",
    feature = "uuid-ids",
    feature = "ulid-ids"
)))]
// Test bodies follow the PHP scenarios step by step, and `laravel::test` needs `async`.
#![allow(clippy::too_many_lines, clippy::unused_async, clippy::type_complexity)]

mod common;

#[path = "features/boot.rs"]
mod boot;
#[path = "features/calendar.rs"]
mod calendar;
#[path = "features/catalog.rs"]
mod catalog;
#[path = "features/check_in.rs"]
mod check_in;
#[path = "features/commands.rs"]
mod commands;
#[path = "features/config.rs"]
mod config;
#[path = "features/editing.rs"]
mod editing;
#[path = "features/expectations.rs"]
mod expectations;
#[path = "features/fake.rs"]
mod fake;
#[path = "features/hardening.rs"]
mod hardening;
#[path = "features/http.rs"]
mod http;
#[path = "features/http_writes.rs"]
mod http_writes;
#[path = "features/invitations.rs"]
mod invitations;
#[path = "features/lifecycle.rs"]
mod lifecycle;
#[path = "features/models.rs"]
mod models;
#[path = "features/notices.rs"]
mod notices;
#[path = "features/payments.rs"]
mod payments;
#[path = "features/rsvps.rs"]
mod rsvps;
#[path = "features/tiers.rs"]
mod tiers;
#[path = "features/trashed_hosts.rs"]
mod trashed_hosts;
#[path = "features/urls.rs"]
mod urls;
#[path = "features/venues.rs"]
mod venues;
