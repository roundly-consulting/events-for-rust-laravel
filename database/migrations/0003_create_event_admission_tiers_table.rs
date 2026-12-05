//! The ticket types (admission tiers) of an event: a key, a translated name, an optional price,
//! a capacity with its seat counter, a sale window, party limits and an order.

use laravel::db::AnyTransaction;
use money_for_rust_laravel::{MoneyBlueprint, MoneyConfig};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_admission_tiers", |table| {
            table.id();
            table.big_integer("event_id").unsigned();
            table.string("key").length(64);
            table.json("name");
            table.json("description").nullable();
            // The amount first, then its currency, in the PHP `money` macro's order.
            table.decimal("price", money_precision(), 0).nullable();
            table.currency_code("price_currency", true);
            table.integer("capacity").unsigned().nullable();
            table.integer("seats_taken").unsigned().default("0");
            table.date_time("sale_starts_at").nullable();
            table.date_time("sale_ends_at").nullable();
            table.integer("min_party").unsigned().default("1");
            table.integer("max_party").unsigned().nullable();
            table.boolean("hidden").default("0");
            table.integer("position").unsigned().default("0");
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table.unique(["event_id", "key"]).name("ev_tiers_key_unique");
            table
                .foreign(["event_id"])
                .references("events", ["id"])
                .cascade_on_delete()
                .name("ev_tiers_event_fk");
        })
        .await?;
    Ok(())
}

fn money_precision() -> u8 {
    u8::try_from(MoneyConfig::current().precision.get()).unwrap_or(38)
}
