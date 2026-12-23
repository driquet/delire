//! Alerts: one-time messages to a user, shown on their next page and then deleted.

use jiff::Timestamp;
use sqlx::{SqliteConnection, SqlitePool};
use ulid::Ulid;

/// One alert, its text already in the user's language.
#[derive(Debug, Clone)]
pub struct Alert {
    pub message: String,
    /// Where it leads, if anywhere.
    pub url: Option<String>,
}

/// Leaves `message` for `user_id`, linking to `url`.
pub async fn add(
    conn: &mut SqliteConnection,
    user_id: &str,
    message: &str,
    url: Option<&str>,
    now: Timestamp,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO alerts (id, user_id, message, url, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(Ulid::generate().to_string())
    .bind(user_id)
    .bind(message)
    .bind(url)
    .bind(now.to_string())
    .execute(conn)
    .await?;
    Ok(())
}

/// `user_id`'s alerts, oldest first, deleted as they are read.
pub async fn take(db: &SqlitePool, user_id: &str) -> sqlx::Result<Vec<Alert>> {
    sqlx::query_as("DELETE FROM alerts WHERE user_id = ? RETURNING message, url, id")
        .bind(user_id)
        .fetch_all(db)
        .await
        .map(|mut rows: Vec<(String, Option<String>, String)>| {
            // RETURNING gives no order; ULIDs sort by creation.
            rows.sort_by(|a, b| a.2.cmp(&b.2));
            rows.into_iter()
                .map(|(message, url, _)| Alert { message, url })
                .collect()
        })
}

/// Deletes the alerts leading to `url`: `user_id`'s, or everyone's.
pub async fn forget(
    conn: &mut SqliteConnection,
    user_id: Option<&str>,
    url: &str,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM alerts WHERE url = ?1 AND (?2 IS NULL OR user_id = ?2)")
        .bind(url)
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(())
}
