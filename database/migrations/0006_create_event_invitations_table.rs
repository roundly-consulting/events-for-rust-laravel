//! The invitations of an event: one per invitee, with a hashed bearer token for people without
//! an account.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_invitations", |table| {
            table.id();
            table.big_integer("event_id").unsigned();
            table.string("invitee_type");
            table.big_integer("invitee_id").unsigned();
            table.index(["invitee_type", "invitee_id"]).name("ev_invitations_invitee_idx");
            table.string("invited_by_type").nullable();
            table.big_integer("invited_by_id").unsigned().nullable();
            table.string("status").length(16);
            table.text("message").nullable();
            table.string("token_hash").length(64).nullable();
            table.unique(["token_hash"]).name("ev_invitations_token_unique");
            table.date_time("responded_at").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table
                .unique(["event_id", "invitee_type", "invitee_id"])
                .name("ev_invitations_unique");
            table
                .foreign(["event_id"])
                .references("events", ["id"])
                .cascade_on_delete()
                .name("ev_invitations_event_fk");
        })
        .await?;
    Ok(())
}
