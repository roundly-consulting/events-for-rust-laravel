# Changelog

All notable changes to `events-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## 0.2.0 - 2026-12-17

### Changed

- Builds on Laravel Rust 0.4 (`laravel-rust = "0.4"`) and the 0.2 roundly crates.
- **Breaking:** with `ulid-keys` / `ulid-ids`, `HostKey` / `EventId` are the framework's `laravel::str::Ulid`
  (lower case, as PHP's `HasUlids` stores it) instead of the toolkit's removed `LowerUlid`. Keys still read
  all lower or all upper case; mixed case is still refused.
- `api_via::<U, G>()` reads run `Authenticate::via::<G>().optional()` (Laravel Rust 0.4) instead of asking the
  guard from the handler, since 0.4's `RequestGuard::user` takes `&mut Request`. Reads still see the guard's
  user and let guests through; with `EVENTS_ROUTES_AUTH=false` the writes do the same.

## 0.1.0 - 2026-12-16

### Added

- Port of events-for-laravel 1.1: events with per-locale titles, slugs and descriptions,
  venues with addresses, coordinates and nearby search, schedules resolved in the event's time
  zone (DST gaps refused, overlaps take the earlier instant, all-day ranges), ticket types with
  prices, capacity, sale windows and party limits.
- RSVPs (going, interested, not going) with capacity, ticket type limits, guests, a waitlist
  with automatic promotion, payment holds and a row lock per event, so no seat is oversold.
- Check-in by hashed code or QR code (constant-time comparison, a check-in window), manual
  check-in and undo; invitations by token; co-hosts and team organizers.
- The event lifecycle (publish, postpone, reschedule, cancel, complete, move online) on
  lifecycle-for-rust-laravel, categories and labels on tags-for-rust-laravel, posters on
  media-library-for-rust-laravel.
- Calendar files and feeds (`.ics`), JSON-LD, notices and reminders, the `events:sweep`,
  `events:repair`, `events:geocode`, `events:doctor` and `events:install` commands.
- The opt-in JSON API (`EVENTS_ROUTES`) with the PHP twin's routes, validation, errors and
  resources, and `EventsFake` for tests.
- `Event::poster()`, `Event::poster_url()`, `Event::category()` and
  `EventInvitation::expires_at()`, the PHP model reads.
- The crate re-exports `ModelRef`, `RefKey`, `DefaultReference`, `RenderReference`,
  `async_trait` and `Helpers`, so hosts don't add the toolkit for them.
- The API outside a running application answers `NoApplication` instead of panicking.
- `testing::assert_going_to`, `assert_waitlisted_for` and `assert_checked_in_to`, the PHP twin's
  `EventExpectations`: they read the stored RSVP, with or without the fake.
- Query strings read through query-builder's shared `parse_str` parser (`a.b` and `a b` keys
  read as `a_b`, an unclosed `[` makes no array), and integer keys must be canonical (`"5"`, never
  `"05"`, `"+5"` or `" 5"`).
- UUID and ULID keys (`events.key_type`, `events.primary_key_type`): the `uuid-keys` / `ulid-keys`
  features type every host column and forward to lifecycle's actor keys; the `uuid-ids` / `ulid-ids`
  features type `events.id` and every `event_id` and forward to lifecycle's subject keys, tags and
  sluggable. The boot stops when `EVENTS_KEY_TYPE` / `EVENTS_PRIMARY_KEY_TYPE` names another type, or
  when an organizer tag scope meets two different key types.
- The keyset walks of `events:sweep` and `events:repair` stop with an error instead of repeating a
  page when the event keys don't move past the cursor (a table that mixes ULID cases).

### Changed

- Zone names from PHP's `ALL_WITH_BC` list resolve through the toolkit's `timezone::get_with_bc`:
  a link the host's tz database lacks (`US/Eastern` on Ubuntu without `tzdata-legacy`) comes from the
  IANA copy bundled into the binary instead of computing as UTC.
- Laravel Rust 0.3.
- ULID keys are the toolkit's `LowerUlid` (`HostKey` with `ulid-keys`, `EventId` with `ulid-ids`):
  bound, stored, printed and serialized lower case like PHP's `HasUlids`, so both twins share the
  tables and the keyset walks page through PHP-written keys. References still read either case
  (mixed refused). Breaking for hosts that named `laravel::str::Ulid`; rows an older build wrote upper
  case need a one-time `lower(...)`.
- `Organizer` and `Attendee` require the toolkit's `SoftDeletable` (re-exported): a host declares its
  soft-delete column once (`impl SoftDeletable for Team {}` when it has none). A trashed host is hidden
  where PHP's `morphTo` hides it: no calendar `ORGANIZER` or JSON-LD organizer, no management of its
  events, no notices or reminders, no invitation answers, `null` in API resources, an unknown alias in
  API input. A registered organizer whose row is gone or trashed no longer manages its events, and a
  venue whose owner is trashed is managed as a shared one. A trashed attendee keeps its seat: its
  ticket still checks in and `events:repair --orphans` leaves its RSVPs. Breaking for hosts.
- Zone names are checked against PHP's lists (the toolkit's `timezone`), never the host's time zone
  database: the builders, the config and `time::is_valid_zone` take `listIdentifiers(ALL_WITH_BC)`
  (links such as `US/Eastern` on every machine, `posixrules` refused), and the JSON API's `timezone`
  fields and `?tz=` take Laravel's `timezone:all` (`Europe/Kiev` is a 422 now, as in PHP).

### Fixed

- An invitee of an organizer type (a team) can answer its invitation: it no longer fails with `invalid_invitation` (it isn't an account, so it answers without signing in).
- Stripping markup from a description (calendar entries, structured data) no longer ends a tag at a `>` inside a quoted attribute value, or a comment at a `>` before `-->`, as PHP's `strip_tags`.
- Slovak notices write the hour with two digits (`09:00`), as Carbon's Slovak `LT`.
