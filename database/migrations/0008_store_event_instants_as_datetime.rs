//! The PHP twin's `0008` turns MySQL `TIMESTAMP` instants into `DATETIME` (no 2038 limit, no
//! session-zone conversion). This crate creates `datetime` columns from the start, so the step
//! only keeps the twins' migration lists aligned.

use laravel::db::AnyTransaction;

// The migration runner calls every step as an async fn.
#[allow(clippy::unused_async)]
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let _ = tx;
    Ok(())
}
