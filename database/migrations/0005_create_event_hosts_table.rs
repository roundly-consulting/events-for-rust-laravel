//! The co-hosts of an event: people or teams who manage it with the organizer.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_hosts", |table| {
            table.id();
            crate::keys::event_column(table);
            table.string("host_type");
            crate::keys::host_column(table, "host_id");
            table.index(["host_type", "host_id"]).name("ev_hosts_host_idx");
            table.string("added_by_type").nullable();
            crate::keys::host_column(table, "added_by_id").nullable();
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
