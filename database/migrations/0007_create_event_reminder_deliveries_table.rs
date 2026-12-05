//! One row per reminder sent: the claim that keeps a reminder from going out twice.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_reminder_deliveries", |table| {
            table.id();
            table.big_integer("event_id").unsigned();
            table.string("offset").length(32);
            table.date_time("starts_at");
            table.date_time("dispatched_at").nullable();
            table.integer("recipients").unsigned().default("0");
            table.unique(["event_id", "offset", "starts_at"]).name("ev_reminders_unique");
            table
                .foreign(["event_id"])
                .references("events", ["id"])
                .cascade_on_delete()
                .name("ev_reminders_event_fk");
        })
        .await?;
    Ok(())
}
