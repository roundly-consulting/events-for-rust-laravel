//! Host tables for the suite: users (organizers and attendees, signed in), teams (organizers their
//! members manage) and guests (attendees without accounts), as the PHP twin's fixtures.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("users", |table| {
            table.id();
            table.string("name");
            table.string("email").nullable();
            table.string("locale").nullable();
            table.string("password").default("");
            table.string("remember_token").nullable();
            table.timestamps();
            table.soft_deletes();
        })
        .await?;
    tx.schema()
        .create("teams", |table| {
            table.id();
            table.string("name");
            table.timestamps();
        })
        .await?;
    tx.schema()
        .create("team_members", |table| {
            table.id();
            table.big_integer("team_id");
            table.big_integer("user_id");
            table.string("role").default("member");
        })
        .await?;
    tx.schema()
        .create("guests", |table| {
            table.id();
            table.string("name");
            table.string("email").nullable();
            table.timestamps();
        })
        .await
}
