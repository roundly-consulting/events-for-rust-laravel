//! The RSVPs: one per attendee and event, with its status, ticket type and party, the waitlist
//! order, a payment hold, the encrypted check-in code with its lookup hash, and who checked in,
//! added or removed the attendee.

use laravel::db::AnyTransaction;
use money_for_rust_laravel::{MoneyBlueprint, MoneyConfig};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_rsvps", |table| {
            table.id();
            crate::keys::event_column(table);
            table.string("attendee_type");
            crate::keys::host_column(table, "attendee_id");
            table.big_integer("tier_id").unsigned().nullable();
            table.string("status").length(16);
            table.integer("guests").unsigned().default("0");
            table.text("note").nullable();
            table.date_time("waitlisted_at").nullable();
            table.date_time("held_until").nullable();
            table.string("hold_key").length(32).nullable();
            table.string("payment_reference").length(191).nullable();
            table.unique(["payment_reference"]).name("ev_rsvps_payment_unique");
            table.text("payment_url").nullable();
            // The amount first, then its currency, in the PHP `money` macro's order.
            table.decimal("amount", money_precision(), 0).nullable();
            table.currency_code("amount_currency", true);
            table.date_time("confirmed_at").nullable();
            table.date_time("responded_at").nullable();
            table.text("check_in_code").nullable();
            table.string("check_in_code_hash").length(64).nullable();
            table.unique(["check_in_code_hash"]).name("ev_rsvps_code_unique");
            table.date_time("checked_in_at").nullable();
            table.integer("checked_in_guests").unsigned().nullable();
            table.string("check_in_method").length(16).nullable();
            table.string("checked_in_by_type").nullable();
            crate::keys::host_column(table, "checked_in_by_id").nullable();
            table.string("added_by_type").nullable();
            crate::keys::host_column(table, "added_by_id").nullable();
            table.string("removed_by_type").nullable();
            crate::keys::host_column(table, "removed_by_id").nullable();
            table.json("meta").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table
                .unique(["event_id", "attendee_type", "attendee_id"])
                .name("ev_rsvps_attendee_unique");
            table
                .index(["event_id", "status", "waitlisted_at", "id"])
                .name("ev_rsvps_queue_idx");
            table
                .index(["attendee_type", "attendee_id", "status"])
                .name("ev_rsvps_attendee_status_idx");
            table.index(["status", "held_until"]).name("ev_rsvps_holds_idx");
            table
                .foreign(["event_id"])
                .references("events", ["id"])
                .cascade_on_delete()
                .name("ev_rsvps_event_fk");
            table
                .foreign(["tier_id"])
                .references("event_admission_tiers", ["id"])
                .restrict_on_delete()
                .name("ev_rsvps_tier_fk");
        })
        .await?;
    Ok(())
}

fn money_precision() -> u8 {
    u8::try_from(MoneyConfig::current().precision.get()).unwrap_or(38)
}
