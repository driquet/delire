//! A list as an Atom feed, for feed readers (the opposite direction is [`crate::sources`]). They cannot log in, so each member has a secret
//! address per list, made and removed on the list's page. It opens that feed and nothing else, as
//! long as they are an active member. Reading it changes no status.

use askama::Template;
use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect},
};
use sqlx::SqlitePool;

use crate::{
    account,
    admin::Instance,
    app::AppState,
    auth::{self, User},
    items::{Permission, access},
    lists::{self, CsrfForm, Sent, Tab},
    web::{Ctx, Result},
};

/// Where feeds are served, followed by the secret.
const PATH: &str = "/feeds/";
/// The newest items only: a feed reader keeps those it has already read.
const MAX_ENTRIES: i64 = 50;

/// A request's path for the logs, without the secret of a feed's address.
pub fn loggable(path: &str) -> String {
    let mut path = path.to_owned();
    if let Some(at) = path.find(PATH) {
        path.truncate(at + PATH.len());
        path.push('…');
    }
    path
}

/// When `user_id` made their address for list `list_id`, if they have one.
pub async fn created_at(
    db: &SqlitePool,
    list_id: &str,
    user_id: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT created_at FROM feed_addresses WHERE list_id = ? AND user_id = ?")
        .bind(list_id)
        .bind(user_id)
        .fetch_optional(db)
        .await
}

/// Makes my address for a list, in place of the one I had, and shows the list's page with it
/// rather than redirecting, so the secret is never stored anywhere.
pub async fn create_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    let secret = auth::random_token();
    sqlx::query(
        "INSERT INTO feed_addresses (list_id, user_id, hash, created_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT (list_id, user_id) \
         DO UPDATE SET hash = excluded.hash, created_at = excluded.created_at",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(auth::sha256_hex(&secret))
    .bind(state.clock.now().to_string())
    .execute(&state.db)
    .await?;
    tracing::info!(list = id, "feed address created");
    let origin = account::origin(&state, &headers).unwrap_or_default();
    let address = format!("{origin}{PATH}{secret}");
    let sent = Sent {
        tab: Tab::Follow,
        new_feed: Some(address),
        ..Sent::default()
    };
    lists::list_page(&state, &user, ctx, &id, sent).await
}

/// Removes my address for a list; it stops working at once.
pub async fn remove_form(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    sqlx::query("DELETE FROM feed_addresses WHERE list_id = ? AND user_id = ?")
        .bind(&id)
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    tracing::info!(list = id, "feed address removed");
    Ok(Redirect::to(&Tab::Follow.url(&id)).into_response())
}

#[derive(sqlx::FromRow)]
struct FeedList {
    id: String,
    name: String,
    created_at: String,
}

/// What a feed tells of an item: only what its adder and editors wrote or the page says, never
/// what a member did with it.
#[derive(sqlx::FromRow)]
struct Entry {
    id: String,
    url: String,
    title: String,
    source: Option<String>,
    why: Option<String>,
    summary: Option<String>,
    #[sqlx(json)]
    tags: Vec<String>,
    created_at: String,
    updated_at: String,
}

impl Entry {
    /// The URL as submitted, with what an address cannot hold, such as a space, encoded.
    fn link(&self) -> String {
        url::Url::parse(&self.url).map_or_else(|_| self.url.clone(), String::from)
    }

    fn text(&self) -> String {
        let parts = [self.why.as_deref(), self.summary.as_deref()];
        parts.into_iter().flatten().collect::<Vec<_>>().join("\n\n")
    }
}

#[derive(Template)]
#[template(path = "feed.xml")]
struct Feed {
    list: FeedList,
    instance: String,
    /// This instance's address, or empty if unknown.
    origin: String,
    updated: String,
    entries: Vec<Entry>,
}

/// Whether XML 1.0 can hold `c`; not even escaped can it hold the others.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// The feed at a secret address. Routed outside [`auth::middleware`]: it takes no session or
/// token. Every address that does not work gets the same answer, whatever the reason.
pub async fn feed(
    State(state): State<AppState>,
    Path(secret): Path<String>,
    headers: HeaderMap,
) -> Result {
    // Nothing on the way may keep a copy that would outlive the address.
    let no_store = (header::CACHE_CONTROL, "no-store");
    let list: Option<FeedList> = sqlx::query_as(
        "SELECT l.id, l.name, l.created_at FROM feed_addresses f \
         JOIN memberships m ON m.list_id = f.list_id AND m.user_id = f.user_id \
         JOIN users u ON u.id = f.user_id AND u.disabled_at IS NULL \
         JOIN lists l ON l.id = f.list_id WHERE f.hash = ?",
    )
    .bind(auth::sha256_hex(&secret))
    .fetch_optional(&state.db)
    .await?;
    let Some(list) = list else {
        return Ok((StatusCode::NOT_FOUND, [no_store]).into_response());
    };
    let entries: Vec<Entry> = sqlx::query_as(
        "SELECT id, url, title, source, why, summary, tags, created_at, updated_at FROM items \
         WHERE list_id = ? ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(&list.id)
    .bind(MAX_ENTRIES)
    .fetch_all(&state.db)
    .await?;
    let updated = entries.iter().map(|e| &e.updated_at).max();
    let mut xml = Feed {
        updated: updated.unwrap_or(&list.created_at).clone(),
        list,
        instance: Instance::load(&state.db).await?.name,
        origin: account::origin(&state, &headers).unwrap_or_default(),
        entries,
    }
    .render()?;
    xml.retain(xml_char);
    let content_type = (header::CONTENT_TYPE, "application/atom+xml; charset=utf-8");
    Ok(([content_type, no_store], xml).into_response())
}
