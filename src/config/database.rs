use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};
use laravel::prelude::*;

#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);

    database
        .add_connection(
            "postgres",
            ConnectionConfig::new("postgres://postgres@127.0.0.1/laravel")
                .max_connections(50)
                .acquire_timeout(5.seconds()),
        )
        .apply_env(env);

    // Queued work gets connections of its own, so the buyers who won never wait behind the ones who lost...
    if let Some(primary) = database.connections.get("postgres").cloned() {
        database.add_connection("background", primary.max_connections(10));
    }

    database
}
