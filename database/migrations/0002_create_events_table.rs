//! The events: identity (key, uuid, per-locale slugs), content, organizer, place, the
//! lifecycle-owned status, the schedule in UTC with the local days, the lifecycle stamps, the
//! RSVP settings and the seat counters. One unique index per supported locale binds a slug,
//! trashed events included; a later locale's index comes from `sluggable:indexes`.

use laravel::db::AnyTransaction;
use laravel::db::sqlx::AssertSqlSafe;
use sluggable_for_rust_laravel::{Engine, SlugIndexSpec, SlugStorage, plan};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("events", |table| {
            // `EVENTS_PRIMARY_KEY_TYPE`: the `uuid-ids` / `ulid-ids` feature picks the key.
            crate::keys::event_primary_key(table);
            table.uuid("uuid");
            table.unique(["uuid"]).name("ev_events_uuid_unique");
            table.json("slug").nullable();
            table.json("title");
            table.json("description").nullable();
            table.string("organizer_type");
            crate::keys::host_column(table, "organizer_id");
            table.big_integer("venue_id").unsigned().nullable();
            table.text("online_url").nullable();
            table.string("status").length(64).nullable();
            table.index(["status"]).name("ev_events_status_idx");
            table.string("visibility").length(16);
            table.string("attendance_mode").length(16);
            table.string("timezone").length(64);
            table.date_time("starts_at");
            table.date_time("ends_at");
            table.date_time("doors_open_at").nullable();
            table.date_time("previous_starts_at").nullable();
            table.date("starts_on").nullable();
            table.date("ends_on").nullable();
            table.boolean("all_day").default("0");
            table.date_time("published_at").nullable();
            table.date_time("postponed_at").nullable();
            table.date_time("rescheduled_at").nullable();
            table.date_time("cancelled_at").nullable();
            table.date_time("completed_at").nullable();
            table.date_time("moved_online_at").nullable();
            table.integer("capacity").unsigned().nullable();
            table.integer("max_guests").unsigned().default("0");
            table.boolean("waitlist").default("1");
            table.boolean("waitlist_auto_promote").default("1");
            table.date_time("rsvp_opens_at").nullable();
            table.date_time("rsvp_closes_at").nullable();
            table.string("guest_list").length(16).default("hidden");
            table.boolean("show_counts").default("1");
            table.json("reminders").nullable();
            table.integer("seats_taken").unsigned().default("0");
            table.integer("going_count").unsigned().default("0");
            table.integer("interested_count").unsigned().default("0");
            table.integer("waitlist_count").unsigned().default("0");
            table.integer("sequence").unsigned().default("0");
            table.json("meta").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table.index(["visibility", "status", "starts_at"]).name("ev_events_listing_idx");
            table.index(["starts_at"]).name("ev_events_starts_idx");
            table.index(["ends_at"]).name("ev_events_ends_idx");
            table.index(["starts_on", "ends_on"]).name("ev_events_days_idx");
            table.index(["venue_id", "starts_at"]).name("ev_events_venue_idx");
            table
                .index(["organizer_type", "organizer_id", "starts_at"])
                .name("ev_events_organizer_idx");
            table
                .foreign(["venue_id"])
                .references("event_venues", ["id"])
                .restrict_on_delete()
                .name("ev_events_venue_fk");
        })
        .await?;

    let spec = SlugIndexSpec {
        table: "events".to_owned(),
        column: "slug".to_owned(),
        storage: SlugStorage::LocaleMap,
        scope: Vec::new(),
        include_trashed: true,
        locales: crate::input::translatable_locales(),
        deleted_at: "deleted_at".to_owned(),
        max_length: crate::config::EventsConfig::current().slug_max(),
        connection: None,
    };
    let planned = plan(&spec, Engine::of(tx.driver())).map_err(laravel::Error::from)?;
    for index in planned {
        for statement in index.statements {
            tx.query(AssertSqlSafe(statement)).unprepared().await?;
        }
    }
    Ok(())
}
