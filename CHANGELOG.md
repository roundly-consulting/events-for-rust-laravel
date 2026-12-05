# Changelog

All notable changes to `events-for-rust-laravel` are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## Unreleased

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
