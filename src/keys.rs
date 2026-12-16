//! The two key axes of the PHP twin, each chosen at build time because a model's field types
//! can't follow runtime config:
//!
//! - `events.key_type` (`EVENTS_KEY_TYPE`): the host models the package points at, organizers,
//!   attendees, co-hosts, invitees, venue owners and actors (every `*_id` of a host morph pair).
//!   The `uuid-keys` / `ulid-keys` feature. Lifecycle's actors follow it
//!   (`lifecycle.actor_key_type`).
//! - `events.primary_key_type` (`EVENTS_PRIMARY_KEY_TYPE`): the events table's own key and every
//!   `event_id` pointing at it. The `uuid-ids` / `ulid-ids` feature. Lifecycle's subjects
//!   (`lifecycle.key_type`), tags' taggables (`tags.key_type`) and slug history
//!   (`sluggable.key_type`) follow it, as the PHP doctor demands.
//!
//! The other tables (venues, tiers, RSVPs, hosts, invitations, reminder deliveries) keep integer
//! ids in every build, as in PHP.

use package_toolkit_for_rust_laravel::reference::RefKey;

#[cfg(all(feature = "ulid-keys", feature = "uuid-keys"))]
compile_error!("enable one of the `ulid-keys` and `uuid-keys` features, not both");

#[cfg(all(feature = "ulid-ids", feature = "uuid-ids"))]
compile_error!("enable one of the `ulid-ids` and `uuid-ids` features, not both");

/// A host model's key as the `*_id` columns of its morph pairs store it: an integer, or a ULID /
/// UUID with the `ulid-keys` / `uuid-keys` feature (`EVENTS_KEY_TYPE`).
#[cfg(not(any(feature = "ulid-keys", feature = "uuid-keys")))]
pub type HostKey = i64;
/// A host model's key (the `ulid-keys` feature): bound, printed and serialized lower case, as
/// PHP's `HasUlids` stores it.
#[cfg(feature = "ulid-keys")]
pub type HostKey = package_toolkit_for_rust_laravel::ulid::LowerUlid;
/// A host model's key (the `uuid-keys` feature).
#[cfg(feature = "uuid-keys")]
pub type HostKey = laravel::str::Uuid;

/// An event's key (`events.id`, every `event_id`): an auto-incrementing integer, or a ULID /
/// version 7 UUID with the `ulid-ids` / `uuid-ids` feature (`EVENTS_PRIMARY_KEY_TYPE`).
#[cfg(not(any(feature = "ulid-ids", feature = "uuid-ids")))]
pub type EventId = i64;
/// An event's key (the `ulid-ids` feature): bound, printed and serialized lower case, as PHP's
/// `HasUlids` stores it.
#[cfg(feature = "ulid-ids")]
pub type EventId = package_toolkit_for_rust_laravel::ulid::LowerUlid;
/// An event's key (the `uuid-ids` feature).
#[cfg(feature = "uuid-ids")]
pub type EventId = laravel::str::Uuid;

/// The host key type this build stores (`bigint`, `ulid` or `uuid`): what `EVENTS_KEY_TYPE`
/// must say.
#[must_use]
pub const fn host_key_type() -> &'static str {
    if cfg!(feature = "ulid-keys") {
        "ulid"
    } else if cfg!(feature = "uuid-keys") {
        "uuid"
    } else {
        "bigint"
    }
}

/// The event key type this build stores (`bigint`, `ulid` or `uuid`): what
/// `EVENTS_PRIMARY_KEY_TYPE` must say.
#[must_use]
pub const fn primary_key_type() -> &'static str {
    if cfg!(feature = "ulid-ids") {
        "ulid"
    } else if cfg!(feature = "uuid-ids") {
        "uuid"
    } else {
        "bigint"
    }
}

/// A key type in an error message: `integer`, `ULID` or `UUID`.
pub(crate) const fn described(key_type: &str) -> &'static str {
    match key_type.as_bytes() {
        b"ulid" => "ULID",
        b"uuid" => "UUID",
        _ => "integer",
    }
}

/// `key` in its canonical spelling only, so one row never answers to many: an integer as `5` or
/// `"5"` (never `"05"`, `"+5"` or `" 5"`), a UUID lowercase and hyphenated, a ULID in one case
/// (read either way, as PHP's `Str::isUlid` does; stored and printed lower case like `HasUlids`).
fn parse<K: std::str::FromStr + ToString>(key: &RefKey, key_type: &str) -> Option<K> {
    let text = match key {
        _ if key_type == "bigint" => key.as_int()?.to_string(),
        RefKey::String(text) => text.clone(),
        RefKey::Int(_) => return None,
    };
    if key_type == "ulid" && text != text.to_ascii_uppercase() && text != text.to_ascii_lowercase() {
        return None;
    }
    let parsed: K = text.parse().ok()?;
    let printed = parsed.to_string();
    let canonical = if key_type == "ulid" {
        printed.eq_ignore_ascii_case(&text)
    } else {
        printed == text
    };
    canonical.then_some(parsed)
}

/// A host reference's key as this build stores it, canonical spellings only.
pub(crate) fn host(key: &RefKey) -> Option<HostKey> {
    parse(key, host_key_type())
}

/// A host key named in text (an API `alias:key`, a route segment), canonical spellings only.
pub(crate) fn host_text(key: &str) -> Option<HostKey> {
    host(&RefKey::String(key.to_owned()))
}

/// An event reference's key as this build stores it, canonical spellings only.
pub(crate) fn event(key: &RefKey) -> Option<EventId> {
    parse(key, primary_key_type())
}

fn to_ref<K: ToString>(id: &K, key_type: &str) -> RefKey {
    let text = id.to_string();
    match key_type {
        "bigint" => text.parse().map_or(RefKey::String(text), RefKey::Int),
        _ => RefKey::String(text),
    }
}

/// A stored host key as the reference key a model carries.
#[allow(clippy::trivially_copy_pass_by_ref)] // one signature for every key type
pub(crate) fn host_ref(id: &HostKey) -> RefKey {
    to_ref(id, host_key_type())
}

/// A stored event key as the reference key an event carries.
#[allow(clippy::trivially_copy_pass_by_ref)] // one signature for every key type
pub(crate) fn event_ref(id: &EventId) -> RefKey {
    to_ref(id, primary_key_type())
}

/// Fails when a keyset page holds a key at or before the walk's cursor `after`: the next page
/// would repeat this one forever. ULID keys bind lower case, as PHP's `HasUlids` stores them; a
/// table that still holds upper-case keys (written by an older build) sorts them below every
/// lower-case cursor, so the walk skips them, and a mixed table can stall it.
pub(crate) fn advanced<'a, K: PartialOrd + std::fmt::Display + 'a>(
    table: &str,
    after: Option<&K>,
    page: impl IntoIterator<Item = &'a K>,
) -> Result<(), crate::EventsError> {
    match after {
        Some(after) if page.into_iter().any(|key| key <= after) => Err(crate::EventsError::usage(format!(
            "Paging [{table}] stopped: the keys did not move past [{after}]. ULID keys must be stored lower case."
        ))),
        _ => Ok(()),
    }
}

/// The host key a factory row gets when none is named: `0`, or a fresh string key.
pub(crate) fn placeholder_host() -> HostKey {
    #[cfg(not(any(feature = "ulid-keys", feature = "uuid-keys")))]
    {
        0
    }
    #[cfg(feature = "ulid-keys")]
    {
        HostKey::generate()
    }
    #[cfg(feature = "uuid-keys")]
    {
        laravel::str::uuid7()
    }
}

/// A host morph pair's `{name}_id` column, typed as this build's [`HostKey`] (the PHP
/// `EventsSchema::morph` with `events.key_type`). The caller adds `nullable()` and the index.
pub(crate) fn host_column<'a>(
    table: &'a mut laravel::db::schema::Blueprint,
    name: &str,
) -> &'a mut laravel::db::schema::ColumnDefinition {
    #[cfg(not(any(feature = "ulid-keys", feature = "uuid-keys")))]
    return table.big_integer(name).unsigned();
    #[cfg(feature = "uuid-keys")]
    return table.uuid(name);
    #[cfg(feature = "ulid-keys")]
    return table.ulid(name);
}

/// The `events.id` column. A uuid or ulid key gets an explicit primary key (the PHP
/// `EventsSchema::primaryKey`).
pub(crate) fn event_primary_key(table: &mut laravel::db::schema::Blueprint) {
    #[cfg(not(any(feature = "ulid-ids", feature = "uuid-ids")))]
    table.id();
    #[cfg(feature = "uuid-ids")]
    {
        table.uuid("id");
        table.primary("id");
    }
    #[cfg(feature = "ulid-ids")]
    {
        table.ulid("id");
        table.primary("id");
    }
}

/// An `event_id` column typed like `events.id`, not indexed (the PHP `ownerKey('event_id', …)`).
pub(crate) fn event_column(table: &mut laravel::db::schema::Blueprint) -> &mut laravel::db::schema::ColumnDefinition {
    #[cfg(not(any(feature = "ulid-ids", feature = "uuid-ids")))]
    return table.big_integer("event_id").unsigned();
    #[cfg(feature = "uuid-ids")]
    return table.uuid("event_id");
    #[cfg(feature = "ulid-ids")]
    return table.ulid("event_id");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(any(feature = "ulid-keys", feature = "uuid-keys")))]
    #[test]
    fn integer_host_keys_are_canonical() {
        assert_eq!(host(&RefKey::Int(7)), Some(7));
        assert_eq!(host_text("7"), Some(7));
        for spelling in ["05", "+5", " 5", "abc", "9223372036854775808"] {
            assert_eq!(host_text(spelling), None, "{spelling}");
        }
        assert_eq!(host_ref(&9), RefKey::Int(9));
        assert_eq!(placeholder_host(), 0);
        assert_eq!(described(host_key_type()), "integer");
    }

    #[cfg(feature = "uuid-keys")]
    #[test]
    fn uuid_host_keys_are_canonical() {
        let spelled = "0193b6a2-6f1e-7c3a-9d2b-4c5e6f708192";
        let parsed = host_text(spelled);
        assert_eq!(parsed.map(|id| id.to_string()).as_deref(), Some(spelled));
        assert_eq!(host_text(&spelled.to_uppercase()), None);
        assert_eq!(host_text(&spelled.replace('-', "")), None);
        assert_eq!(host(&RefKey::Int(5)), None);
        assert_eq!(parsed.map(|id| host_ref(&id)), Some(RefKey::String(spelled.into())));
        assert_ne!(placeholder_host(), placeholder_host());
        assert_eq!(described(host_key_type()), "UUID");
    }

    #[cfg(feature = "ulid-keys")]
    #[test]
    fn ulid_host_keys_take_one_case() {
        let spelled = "01hzy3m5q8v2n4k6r9t0w1x2y3";
        assert_eq!(host_text(spelled).map(|id| id.to_string()).as_deref(), Some(spelled));
        assert_eq!(host_text(&spelled.to_uppercase()), host_text(spelled));
        assert_eq!(host_text("01HZY3M5Q8V2N4K6R9T0w1x2y3"), None);
        assert_eq!(host(&RefKey::Int(5)), None);
        assert_ne!(placeholder_host(), placeholder_host());
        assert_eq!(described(host_key_type()), "ULID");
    }

    #[cfg(not(any(feature = "ulid-ids", feature = "uuid-ids")))]
    #[test]
    fn integer_event_keys_are_canonical() {
        assert_eq!(event(&RefKey::String("12".into())), Some(12));
        assert_eq!(event(&RefKey::String("012".into())), None);
        assert_eq!(event_ref(&12), RefKey::Int(12));
    }

    #[cfg(any(feature = "ulid-ids", feature = "uuid-ids"))]
    #[test]
    fn string_event_keys_round_trip() {
        let spelled = if cfg!(feature = "ulid-ids") {
            "01hzy3m5q8v2n4k6r9t0w1x2y3"
        } else {
            "0193b6a2-6f1e-7c3a-9d2b-4c5e6f708192"
        };
        let id: Option<EventId> = spelled.parse().ok();
        assert_eq!(id.map(|id| id.to_string()).as_deref(), Some(spelled));
        assert_eq!(id.and_then(|id| event(&event_ref(&id))), id);
        assert_eq!(event(&RefKey::Int(5)), None);
    }

    #[test]
    fn a_page_that_does_not_move_past_the_cursor_stops_the_walk() {
        assert!(advanced("events", None, [&5_i64]).is_ok());
        assert!(advanced("events", Some(&5_i64), [&6_i64, &7]).is_ok());
        let stuck = advanced("events", Some(&5_i64), [&6_i64, &5])
            .err()
            .map(|error| error.to_string());
        assert!(stuck.is_some_and(|message| message.contains("did not move past [5]")));
    }

    #[test]
    fn the_key_types_name_the_build() {
        assert!(matches!(primary_key_type(), "bigint" | "uuid" | "ulid"));
        assert!(matches!(host_key_type(), "bigint" | "uuid" | "ulid"));
    }
}
