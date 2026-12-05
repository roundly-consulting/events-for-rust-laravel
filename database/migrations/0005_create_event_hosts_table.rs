//! The co-hosts of an event: people or teams who manage it with the organizer.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_hosts", |table| {
            table.id();
            table.big_integer("event_id").unsigned();
            table.string("host_type");
            table.big_integer("host_id").unsigned();
            table.index(["host_type", "host_id"]).name("ev_hosts_host_idx");
            table.string("added_by_type").nullable();
            table.big_integer("added_by_id").unsigned().nullable();
            table.date_time("created_at").nullable();
            table.unique(["event_id", "host_type", "host_id"]).name("ev_hosts_unique");
            table
                .foreign(["event_id"])
                .references("events", ["id"])
                .cascade_on_delete()
                .name("ev_hosts_event_fk");
        })
        .await?;
    Ok(())
}
