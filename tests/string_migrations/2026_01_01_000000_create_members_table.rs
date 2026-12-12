//! A host table keyed by this build's host key type (`EVENTS_KEY_TYPE`).

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("members", |table| {
            #[cfg(not(any(feature = "uuid-keys", feature = "ulid-keys")))]
            table.id();
            #[cfg(feature = "uuid-keys")]
            table.uuid("id").primary();
            #[cfg(feature = "ulid-keys")]
            table.ulid("id").primary();
            table.string("name");
            table.string("email").nullable();
            table.timestamps();
        })
        .await
}
