//! The venues: an optional owner (an organizer's private list), a translated name, a unique
//! slug, a postal address, coordinates (indexed for the bounding-box pre-filter), a timezone,
//! a capacity and when it was geocoded.

use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("event_venues", |table| {
            table.id();
            table.string("owner_type").nullable();
            crate::keys::host_column(table, "owner_id").nullable();
            table.index(["owner_type", "owner_id"]).name("ev_venues_owner_idx");
            table.json("name");
            table.string("slug").length(160);
            table.unique(["slug"]).name("event_venues_slug_slug_unique");
            table.string("street").length(191).nullable();
            table.string("city").length(120).nullable();
            table.string("region").length(120).nullable();
            table.string("postal_code").length(32).nullable();
            table.string("country_code").length(2).nullable();
            table.string("formatted_address").length(500).nullable();
            table.decimal("latitude", 10, 7).nullable();
            table.decimal("longitude", 10, 7).nullable();
            table.string("timezone").length(64);
            table.integer("capacity").unsigned().nullable();
            table.date_time("geocoded_at").nullable();
            table.json("meta").nullable();
            table.date_time("created_at").nullable();
            table.date_time("updated_at").nullable();
            table.date_time("deleted_at").nullable();
            table.index(["latitude", "longitude"]).name("ev_venues_coordinates_idx");
        })
        .await?;
    Ok(())
}
