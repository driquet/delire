//! Sources: the remote RSS, Atom and JSON feeds délire reads into a list, over REST and on the
//! list's page. The opposite direction, a list read as a feed, is [`crate::atom`].
//!
//! A check only records a feed's new entries, in one transaction; each then becomes an item in a
//! transaction of its own. Stopping anywhere in between neither loses an entry nor adds it twice.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use axum::{
    Form, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use feed_rs::model::{self, FeedType};
use jiff::{SignedDuration, Timestamp};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool, types::Json as SqlJson};
use tokio::{sync::Semaphore, task::JoinSet};
use ulid::Ulid;
use url::Url;
use utoipa::ToSchema;

use crate::{
    account::ApiError,
    app::AppState,
    auth::{self, User},
    export::ExportedSource,
    fetch::{Download, Fault, Validators, cut, squash},
    i18n::Lang,
    items::{
        self, Importance, ItemType, MemberState, NewItem, Permission, Reason, access, api_error,
        canonical_url,
    },
    lists::{self, CsrfForm, Refused, Tab},
    web::{Ctx, Result},
};

/// How many of a source's items its [`Outcomes`] count: the last that left the queue.
const COUNTED: usize = 30;
/// From how many of those délire says that nobody reads them.
const SETTLED: usize = 10;
/// How many entries the first check adds.
const FIRST: usize = 5;
/// How many entries a later check adds at most.
const MOST: usize = 20;
const EVERY: SignedDuration = SignedDuration::from_hours(1);
/// Rows kept per source, one or two per entry. Those of entries its feed still has always stay.
const REMEMBERED: i64 = 10_000;
const PER_LIST: i64 = 100;
/// Pages and feeds read at once.
const AT_ONCE: usize = 8;

impl Fault {
    /// As stored, and in the API.
    fn code(self) -> String {
        match self {
            Fault::Unreachable => "unreachable".into(),
            Fault::Http(status) => format!("http_{status}"),
            Fault::TooLarge => "too_large".into(),
            Fault::NotAFeed => "not_a_feed".into(),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Fault::Unreachable => "source-unreachable",
            Fault::Http(_) => "source-http",
            Fault::TooLarge => "source-too-large",
            Fault::NotAFeed => "source-not-a-feed",
        }
    }
}

/// A feed délire reads into a list.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct SourceView {
    pub id: String,
    /// The feed itself, even if the address of its site was given.
    pub url: String,
    /// The feed's title when it was added; its items have it as their `source`.
    pub name: String,
    /// Given to its next items.
    pub importance: Importance,
    /// Given to its next items.
    #[sqlx(json)]
    pub tags: Vec<String>,
    /// The user who added it; null once that user is deleted.
    pub added_by: Option<String>,
    pub checked_at: String,
    /// Why the last check failed: `unreachable`, `too_large`, `not_a_feed`, or `http_` and the
    /// status answered, such as `http_404`; null if it went well.
    pub error: Option<String>,
    /// Entries found that are about to become items.
    pub waiting: i64,
    pub created_at: String,
}

impl SourceView {
    /// Why the last check failed, for its owners.
    pub fn problem(&self, lang: &Lang) -> Option<String> {
        let code = self.error.as_deref()?;
        Some(match code.strip_prefix("http_") {
            Some(status) => {
                let text = lang.t("source-http");
                format!("{} ({status}).", text.trim_end_matches('.'))
            }
            None => lang.t(&format!("source-{}", code.replace('_', "-"))),
        })
    }
}

macro_rules! select_sources {
    ($rest:literal) => {
        concat!(
            "SELECT s.id, s.url, s.name, s.importance, s.tags, s.added_by, s.checked_at, s.error, \
             s.created_at, (SELECT COUNT(*) FROM source_entries e \
             WHERE e.source_id = s.id AND e.url IS NOT NULL) AS waiting FROM sources s ",
            $rest
        )
    };
}

/// The sources of list `list_id`, in the order they were added.
pub async fn of_list(db: &SqlitePool, list_id: &str) -> sqlx::Result<Vec<SourceView>> {
    sqlx::query_as(select_sources!("WHERE s.list_id = ? ORDER BY s.id"))
        .bind(list_id)
        .fetch_all(db)
        .await
}

/// The sources of every list `user_id` owns, by list id: only owners see them.
pub async fn of_owner(
    db: &SqlitePool,
    user_id: &str,
) -> sqlx::Result<HashMap<String, Vec<SourceView>>> {
    let lists: Vec<String> = sqlx::query_scalar(
        "SELECT list_id FROM memberships WHERE user_id = ? AND permission = 'owner'",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;
    let mut sources = HashMap::new();
    for list in lists {
        let of_list = of_list(db, &list).await?;
        sources.insert(list, of_list);
    }
    Ok(sources)
}

/// What became of the items a source brought that left the queue last, each counted once whatever
/// the number of members, but for the favourites, which are counted apart.
#[derive(Default)]
pub struct Outcomes {
    /// The title and the outcome of each, the last to leave first, [`COUNTED`] at most.
    pub items: Vec<(String, Reason)>,
    pub favourite: i64,
}

impl Outcomes {
    pub fn total(&self) -> i64 {
        self.items.len() as i64
    }

    fn count(&self, reason: Reason) -> i64 {
        self.items.iter().filter(|(_, r)| *r == reason).count() as i64
    }

    /// How many have each outcome, but for those that none has, with its translation key.
    pub fn counts(&self) -> impl Iterator<Item = (Reason, &'static str, i64)> {
        [
            (Reason::Read, "source-read"),
            (Reason::NotInteresting, "source-not-interesting"),
            (Reason::Expired, "source-expired"),
        ]
        .into_iter()
        .map(|(reason, key)| (reason, key, self.count(reason)))
        .filter(|(_, _, n)| *n > 0)
    }

    /// Whether there are enough items to say that nobody reads them.
    pub fn ignored(&self) -> bool {
        self.count(Reason::Read) == 0 && self.favourite == 0 && self.items.len() >= SETTLED
    }
}

/// An item's outcome for the whole list: read if anyone read it, else not interesting if anyone
/// said so, else expired once it is for everyone. None while it is unread.
fn outcome(states: &[MemberState]) -> Option<Reason> {
    let any = |reason| states.iter().any(|s| s.reason == Some(reason));
    [Reason::Read, Reason::NotInteresting]
        .into_iter()
        .find(|reason| any(*reason))
        .or_else(|| {
            states
                .iter()
                .all(|s| s.reason.is_some())
                .then_some(Reason::Expired)
        })
}

/// What became of the items of each source of list `list_id`, by source id. A source none of whose
/// items left the queue is absent. Items moved to another list do not count: its members are not
/// this list's.
// Reads every member's state on the whole list, as the API does: expiry is not stored.
pub async fn outcomes(
    db: &SqlitePool,
    list_id: &str,
    now: Timestamp,
) -> sqlx::Result<HashMap<String, Outcomes>> {
    let items: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, title, source_id FROM items WHERE list_id = ?1 \
         AND source_id IN (SELECT id FROM sources WHERE list_id = ?1)",
    )
    .bind(list_id)
    .fetch_all(db)
    .await?;
    let states = items::states(&mut *db.acquire().await?, list_id, None, now).await?;
    let mut left: Vec<_> = items
        .into_iter()
        .filter_map(|(id, title, source)| {
            // None if it was deleted or moved meanwhile.
            let states = states.get(&id)?;
            let at = states.iter().filter_map(|s| s.archived_at).max();
            let favourite = states.iter().any(|s| s.favourite);
            Some((at, id, title, source, outcome(states)?, favourite))
        })
        .collect();
    // The last to leave first.
    left.sort_unstable_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
    let mut outcomes: HashMap<String, Outcomes> = HashMap::new();
    for (_, _, title, source, outcome, favourite) in left {
        let of_source = outcomes.entry(source).or_default();
        if of_source.items.len() < COUNTED {
            of_source.items.push((title, outcome));
            of_source.favourite += i64::from(favourite);
        }
    }
    Ok(outcomes)
}

async fn one(db: &SqlitePool, list_id: &str, id: &str) -> sqlx::Result<Option<SourceView>> {
    sqlx::query_as(select_sources!("WHERE s.list_id = ? AND s.id = ?"))
        .bind(list_id)
        .bind(id)
        .fetch_optional(db)
        .await
}

/// A feed as délire uses it.
#[derive(Debug, PartialEq)]
struct Feed {
    name: String,
    /// Newest first.
    entries: Vec<Entry>,
}

#[derive(Debug, PartialEq)]
struct Entry {
    /// None if the feed gives none, or gives it to several entries.
    id: Option<String>,
    url: String,
    canonical_url: String,
    title: Option<String>,
}

impl Entry {
    /// What the entry is known by: its URL, and its id for when the URL changes.
    fn keys(&self) -> impl Iterator<Item = String> {
        let url = format!("url:{}", self.canonical_url);
        let id = self.id.as_ref().map(|id| format!("id:{id}"));
        [Some(url), id]
            .into_iter()
            .flatten()
            .map(|key| auth::sha256_hex(&key))
    }
}

/// A title on one line, without its markup if it may have some; None if nothing is left.
fn plain(text: &model::Text, markup: bool, max: usize) -> Option<String> {
    let mut plain = text.content.clone();
    if markup || text.content_type.as_str() != "text/plain" {
        plain = Html::parse_fragment(&plain).root_element().text().collect();
    }
    let mut plain = squash(&plain);
    plain.retain(|c| !c.is_control());
    Some(cut(plain, max)).filter(|t| !t.is_empty())
}

/// The feed in `body`, fetched from `base`; None if it is not one. Entries without an http or
/// https link are left out: they cannot be items.
fn parse(body: &[u8], base: &Url, now: Timestamp) -> Option<Feed> {
    let parser = feed_rs::parser::Builder::new()
        .base_uri(Some(base))
        // Rather than an id made from the title, which changes with it.
        .id_generator(|_, _, _| String::new())
        .build();
    let feed = parser.parse(body).ok()?;
    // RSS does not say whether a title has markup; many have some.
    let markup = matches!(
        feed.feed_type,
        FeedType::RSS0 | FeedType::RSS1 | FeedType::RSS2
    );
    let name = feed.title.as_ref().and_then(|t| plain(t, markup, 200));
    let mut uses: HashMap<String, usize> = HashMap::new();
    for entry in &feed.entries {
        *uses.entry(entry.id.clone()).or_default() += 1;
    }
    let mut date = now;
    let mut entries: Vec<(Timestamp, Entry)> = Vec::new();
    for entry in feed.entries {
        // A date to come is one of now; an entry without one goes with the one above it.
        if let Some(at) = entry.published.or(entry.updated) {
            date = at.timestamp().min(now);
        }
        let link = entry
            .links
            .iter()
            .find(|l| l.target.is_none() && l.rel.as_deref().is_none_or(|r| r == "alternate"));
        // An RSS entry may have its address as its id alone.
        let url = match link {
            Some(link) => base.join(&link.href),
            None => Url::parse(&entry.id),
        };
        let Some(url) = url.ok().map(String::from).filter(|u| u.len() <= 2000) else {
            continue;
        };
        let Some(canonical_url) = canonical_url(&url) else {
            continue;
        };
        let title = entry.title.as_ref().and_then(|t| plain(t, markup, 500));
        let id = Some(entry.id).filter(|id| !id.is_empty() && uses[id] == 1);
        let entry = Entry {
            id,
            url,
            canonical_url,
            title,
        };
        entries.push((date, entry));
    }
    // Stable: entries of one date keep the feed's order.
    entries.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
    let mut seen = HashSet::new();
    Some(Feed {
        name: name.unwrap_or_else(|| base.host_str().unwrap_or_default().to_owned()),
        entries: entries
            .into_iter()
            .map(|(_, entry)| entry)
            .filter(|entry| seen.insert(entry.canonical_url.clone()))
            .collect(),
    })
}

/// The feed a site's page names first.
fn feed_link(html: &str, url: &Url) -> Option<String> {
    let links = Selector::parse(
        r#"link[rel~="alternate"][type="application/rss+xml"],
           link[rel~="alternate"][type="application/atom+xml"],
           link[rel~="alternate"][type="application/feed+json"]"#,
    )
    .expect("valid selector");
    Html::parse_document(html)
        .select(&links)
        .filter_map(|link| url.join(link.value().attr("href")?).ok())
        .find_map(|link| address(link.as_str()))
}

/// A feed's address as stored; None if it is not http or https, or too long.
fn address(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw.trim()).ok()?;
    url.set_fragment(None);
    let ok = matches!(url.scheme(), "http" | "https") && url.as_str().len() <= 2000;
    ok.then(|| url.into())
}

/// Parses `page` off the async threads: it can hold a megabyte. A panic there is only a page that
/// cannot be read.
async fn parsed(
    page: Download,
    now: Timestamp,
) -> std::result::Result<(Feed, Validators), (Fault, Option<String>)> {
    let fault = match page.too_large() {
        true => Fault::TooLarge,
        false => Fault::NotAFeed,
    };
    tokio::task::spawn_blocking(move || {
        let feed = (!page.too_large()).then(|| parse(&page.body, &page.url, now));
        match feed.flatten() {
            Some(feed) => Ok((feed, page.validators)),
            None => {
                let html = String::from_utf8_lossy(&page.body);
                Err((fault, feed_link(&html, &page.url)))
            }
        }
    })
    .await
    .unwrap_or(Err((fault, None)))
}

/// The feed at `url`, or the one the page there names, with its address.
async fn discover(
    state: &AppState,
    url: String,
) -> std::result::Result<(String, Feed, Validators), Fault> {
    let now = state.clock.now();
    let get = async |url: &str| {
        let page = state.fetcher.download(url, &Validators::default()).await?;
        // "Not modified", though nothing was said to be known.
        page.ok_or(Fault::NotAFeed)
    };
    let (url, found) = match parsed(get(&url).await?, now).await {
        Err((_, Some(link))) => {
            let found = parsed(get(&link).await?, now).await;
            (link, found)
        }
        found => (url, found),
    };
    let (feed, validators) = found.map_err(|(fault, _)| fault)?;
    Ok((url, feed, validators))
}

/// A row of `source_entries` to be.
#[derive(Serialize)]
struct Row {
    key: String,
    url: Option<String>,
    title: Option<String>,
}

/// Records what a feed holds: the `most` newest entries not seen before are to be added, and the
/// other new ones are skipped for good.
async fn remember(
    conn: &mut SqliteConnection,
    source_id: &str,
    entries: Vec<Entry>,
    most: usize,
    now: Timestamp,
) -> sqlx::Result<()> {
    let keys: Vec<String> = entries.iter().flat_map(Entry::keys).collect();
    let known: Vec<String> = sqlx::query_scalar(
        "SELECT key FROM source_entries \
         WHERE source_id = ? AND key IN (SELECT value FROM json_each(?))",
    )
    .bind(source_id)
    .bind(SqlJson(&keys))
    .fetch_all(&mut *conn)
    .await?;
    let known: HashSet<String> = known.into_iter().collect();
    let mut left = most;
    let mut rows = Vec::new();
    for entry in entries {
        let mut keys = entry.keys();
        let new = !entry.keys().any(|key| known.contains(&key));
        let add = new && left > 0;
        left -= usize::from(add);
        rows.extend(keys.next().map(|key| Row {
            key,
            url: add.then_some(entry.url.clone()),
            title: entry.title.clone().filter(|_| add),
        }));
        rows.extend(keys.map(|key| Row {
            key,
            url: None,
            title: None,
        }));
    }
    // Oldest first, the order they are added in: the newest ends on top of the list.
    rows.reverse();
    sqlx::query(
        "INSERT INTO source_entries (source_id, key, url, title, last_seen_at) \
         SELECT ?1, value ->> 'key', value ->> 'url', value ->> 'title', ?2 FROM json_each(?3) \
         WHERE true ON CONFLICT DO UPDATE SET last_seen_at = excluded.last_seen_at",
    )
    .bind(source_id)
    .bind(now.to_string())
    .bind(SqlJson(&rows))
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM source_entries WHERE source_id = ?1 AND url IS NULL AND last_seen_at < ?2 \
         AND key NOT IN (SELECT key FROM source_entries WHERE source_id = ?1 \
         ORDER BY last_seen_at DESC LIMIT ?3)",
    )
    .bind(source_id)
    .bind(now.to_string())
    .bind(REMEMBERED)
    .execute(conn)
    .await?;
    Ok(())
}

/// Adds a source to list `list_id` for `user_id`, one of its owners, and records its newest
/// entries; [`check_hourly`] then adds them. Gives the source's id.
async fn add(
    state: &AppState,
    list_id: &str,
    user_id: &str,
    new: NewSource,
) -> anyhow::Result<std::result::Result<String, Refused>> {
    let refused = |key| Ok(Err((StatusCode::UNPROCESSABLE_ENTITY, key)));
    let Some(url) = address(&new.url) else {
        return refused("error-url");
    };
    let tags = match items::tags(new.tags.unwrap_or_default()) {
        Ok(tags) => tags,
        Err(key) => return refused(key),
    };
    let sources = of_list(&state.db, list_id).await?;
    if sources.iter().any(|s| s.url == url) {
        return Ok(Err((StatusCode::CONFLICT, "error-source-known")));
    }
    if sources.len() as i64 >= PER_LIST {
        return refused("error-source-many");
    }
    let (url, feed, validators) = match discover(state, url).await {
        Ok(found) => found,
        Err(fault) => return refused(fault.key()),
    };
    // Reading takes seconds, in which they may lose the list.
    if let Err(status) = access(&state.db, list_id, user_id, Permission::Owner).await? {
        return Ok(Err((status, "error-source-gone")));
    }
    let id = Ulid::generate().to_string();
    let now = state.clock.now();
    let mut tx = state.db.begin().await?;
    let added = sqlx::query(
        "INSERT INTO sources (id, list_id, url, name, importance, tags, added_by, etag, \
         last_modified, checked_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (list_id, url) DO NOTHING",
    )
    .bind(&id)
    .bind(list_id)
    .bind(&url)
    .bind(&feed.name)
    .bind(new.importance.unwrap_or(Importance::Low))
    .bind(SqlJson(&tags))
    .bind(user_id)
    .bind(&validators.etag)
    .bind(&validators.last_modified)
    .bind(now.to_string())
    .bind(now.to_string())
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() == 0 {
        return Ok(Err((StatusCode::CONFLICT, "error-source-known")));
    }
    remember(&mut tx, &id, feed.entries, FIRST, now).await?;
    tx.commit().await?;
    tracing::info!(source = id, list = list_id, "source added");
    state.source_added.notify_one();
    Ok(Ok(id))
}

/// How [`restore`] went.
#[derive(Debug, PartialEq)]
pub(crate) enum Restored {
    Added,
    /// The list has it already: left as it is.
    Known,
    Refused,
}

/// Adds a source of an export to list `list_id`, which `user_id` owns, without reading it: the
/// next check does, as its first.
pub(crate) async fn restore(
    conn: &mut SqliteConnection,
    list_id: &str,
    user_id: &str,
    source: ExportedSource,
    now: Timestamp,
) -> sqlx::Result<Restored> {
    let (Some(url), Ok(tags)) = (address(&source.url), items::tags(source.tags)) else {
        return Ok(Restored::Refused);
    };
    let name = cut(squash(&source.name), 200);
    if name.is_empty() {
        return Ok(Restored::Refused);
    }
    let (known, count): (bool, i64) =
        sqlx::query_as("SELECT COALESCE(MAX(url = ?), 0), COUNT(*) FROM sources WHERE list_id = ?")
            .bind(&url)
            .bind(list_id)
            .fetch_one(&mut *conn)
            .await?;
    if known {
        return Ok(Restored::Known);
    }
    if count >= PER_LIST {
        return Ok(Restored::Refused);
    }
    sqlx::query(
        "INSERT INTO sources (id, list_id, url, name, importance, tags, added_by, checked_at, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Ulid::generate().to_string())
    .bind(list_id)
    .bind(url)
    .bind(name)
    .bind(source.importance)
    .bind(SqlJson(&tags))
    .bind(user_id)
    .bind((now - EVERY).to_string())
    .bind(now.to_string())
    .execute(conn)
    .await?;
    Ok(Restored::Added)
}

/// Changes what the next items of a source get. False if the list has no such source.
async fn update(
    db: &SqlitePool,
    list_id: &str,
    id: &str,
    patch: SourcePatch,
) -> sqlx::Result<std::result::Result<bool, &'static str>> {
    let tags = match patch.tags.map(items::tags).transpose() {
        Ok(tags) => tags,
        Err(key) => return Ok(Err(key)),
    };
    let done = sqlx::query(
        "UPDATE sources SET importance = COALESCE(?, importance), tags = COALESCE(?, tags) \
         WHERE list_id = ? AND id = ?",
    )
    .bind(patch.importance)
    .bind(tags.map(SqlJson))
    .bind(list_id)
    .bind(id)
    .execute(db)
    .await?;
    let changed = done.rows_affected() > 0;
    if changed {
        tracing::info!(source = id, list = list_id, "source changed");
    }
    Ok(Ok(changed))
}

/// Removes a source, and the entries not added yet; its items stay.
async fn remove(db: &SqlitePool, list_id: &str, id: &str) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM sources WHERE list_id = ? AND id = ?")
        .bind(list_id)
        .bind(id)
        .execute(db)
        .await?;
    let removed = done.rows_affected() > 0;
    if removed {
        tracing::info!(source = id, list = list_id, "source removed");
    }
    Ok(removed)
}

/// Checks each source every hour, for as long as the server runs. It looks every minute, so
/// sources added at different times are not all read at once, and at once when one is added.
pub async fn check_hourly(state: AppState) {
    loop {
        if let Err(err) = check_due(&state).await {
            tracing::error!(%err, "source checks failed");
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
            () = state.source_added.notified() => {}
        }
    }
}

/// Reads the feeds not checked for an hour and adds the entries waiting, each source on its own.
/// Sources of lists where every account is disabled wait.
// Returns once the slowest source is done, a few minutes at worst, and a source added
// meanwhile waits for that; keep the tasks between rounds if it ever shows.
pub async fn check_due(state: &AppState) -> sqlx::Result<()> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT s.id FROM sources s WHERE (s.checked_at <= ? OR EXISTS \
         (SELECT 1 FROM source_entries e WHERE e.source_id = s.id AND e.url IS NOT NULL)) \
         AND EXISTS (SELECT 1 FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.list_id = s.list_id AND u.disabled_at IS NULL) ORDER BY s.checked_at",
    )
    .bind((state.clock.now() - EVERY).to_string())
    .fetch_all(&state.db)
    .await?;
    let slots = Arc::new(Semaphore::new(AT_ONCE));
    let mut checks = JoinSet::new();
    for id in ids {
        let (state, slots) = (state.clone(), slots.clone());
        checks.spawn(async move {
            if let Err(err) = check(&state, &id, &slots).await {
                tracing::error!(%err, source = id, "source check failed");
            }
        });
    }
    while let Some(done) = checks.join_next().await {
        if let Err(err) = done {
            tracing::error!(%err, "source check failed");
        }
    }
    Ok(())
}

/// A source to read: its address, what it gave last time to ask for changes only, and why it could
/// not be read then, if so.
#[derive(sqlx::FromRow)]
struct Due(String, Option<String>, Option<String>, Option<String>);

/// Reads source `id`'s feed if it is due, then adds its entries that wait. `slots` are taken for
/// one read at a time, so a slow source leaves room for the others.
async fn check(state: &AppState, id: &str, slots: &Semaphore) -> anyhow::Result<()> {
    let now = state.clock.now();
    // Marked first, so that no other check starts, and a feed that would crash the server does
    // so once an hour at most.
    let due: Option<Due> = sqlx::query_as(
        "UPDATE sources SET checked_at = ? WHERE id = ? AND checked_at <= ? \
         RETURNING url, etag, last_modified, error",
    )
    .bind(now.to_string())
    .bind(id)
    .bind((now - EVERY).to_string())
    .fetch_optional(&state.db)
    .await?;
    if let Some(Due(url, etag, last_modified, failing)) = due {
        let known = Validators {
            etag,
            last_modified,
        };
        let slot = slots.acquire().await?;
        let read = match state.fetcher.download(&url, &known).await {
            Ok(Some(page)) => parsed(page, now).await.map(Some).map_err(|(f, _)| f),
            Ok(None) => Ok(None),
            Err(fault) => Err(fault),
        };
        drop(slot);
        let fault = read.as_ref().err().map(|fault| fault.code());
        store(&state.db, id, read, now).await?;
        // A feed that keeps failing would warn every hour.
        match (fault, failing) {
            (Some(reason), None) => tracing::warn!(source = id, reason, "feed cannot be read"),
            (Some(reason), Some(_)) => tracing::debug!(source = id, reason, "feed still fails"),
            (None, Some(_)) => tracing::info!(source = id, "feed can be read again"),
            (None, None) => tracing::debug!(source = id, "feed read"),
        }
    }
    let mut added = 0;
    while let Some(entry) = waiting(&state.db, id).await? {
        let _slot = slots.acquire().await?;
        added += u32::from(add_entry(state, id, entry).await?);
    }
    if added > 0 {
        tracing::info!(source = id, added, "items added from a feed");
    }
    Ok(())
}

/// Stores how a check went: a fault, no change, or what the feed holds.
async fn store(
    db: &SqlitePool,
    id: &str,
    read: std::result::Result<Option<(Feed, Validators)>, Fault>,
    now: Timestamp,
) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    let error = read.as_ref().err().map(|fault| fault.code());
    let exists = sqlx::query("UPDATE sources SET error = ? WHERE id = ?")
        .bind(error)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // Else it was removed meanwhile.
    if exists > 0
        && let Ok(Some((feed, validators))) = read
    {
        sqlx::query("UPDATE sources SET etag = ?, last_modified = ? WHERE id = ?")
            .bind(validators.etag)
            .bind(validators.last_modified)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // An imported source has not been read yet.
        let read_before: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM source_entries WHERE source_id = ?)")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        let most = if read_before { MOST } else { FIRST };
        remember(&mut tx, id, feed.entries, most, now).await?;
    }
    tx.commit().await
}

/// An entry to add, with what its source gives it.
#[derive(sqlx::FromRow)]
struct Waiting {
    key: String,
    url: String,
    title: Option<String>,
    list_id: String,
    name: String,
    importance: Importance,
    #[sqlx(json)]
    tags: Vec<String>,
    added_by: Option<String>,
}

/// The oldest entry of source `id` that waits.
async fn waiting(db: &SqlitePool, id: &str) -> sqlx::Result<Option<Waiting>> {
    sqlx::query_as(
        "SELECT e.key, e.url, e.title, s.list_id, s.name, s.importance, s.tags, s.added_by \
         FROM source_entries e JOIN sources s ON s.id = e.source_id \
         WHERE e.source_id = ? AND e.url IS NOT NULL ORDER BY e.rowid LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Makes an item of `entry`, unless the list has its URL. It is added by whoever added the
/// source or, once they have left or are disabled, by the first owner who is not. Says whether it
/// made one.
async fn add_entry(state: &AppState, source_id: &str, entry: Waiting) -> anyhow::Result<bool> {
    let new = NewItem {
        url: entry.url,
        title: entry.title,
        kind: Some(ItemType::Rss),
        source: Some(entry.name),
        importance: Some(entry.importance),
        tags: Some(entry.tags),
        ..NewItem::default()
    };
    // Checked when it was recorded.
    let mut item = items::validate(new).map_err(|key| anyhow::anyhow!(key))?;
    let known = items::known(&state.db, &entry.list_id, &item.canonical_url).await?;
    let thumbnail = match known {
        Some(_) => None,
        None => items::fill(state, &mut item).await,
    };
    let now = state.clock.now();
    let mut tx = crate::db::write(&state.db).await?;
    let expires_at = items::expiry(&mut tx, &entry.list_id, entry.importance, now).await?;
    let still = sqlx::query(
        "UPDATE source_entries SET url = NULL, title = NULL \
         WHERE source_id = ? AND key = ? AND url IS NOT NULL",
    )
    .bind(source_id)
    .bind(&entry.key)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let mut added = false;
    // Else the source was removed meanwhile.
    if still > 0 && known.is_none() {
        let by: Option<String> = sqlx::query_scalar(
            "SELECT u.id FROM memberships m JOIN users u ON u.id = m.user_id \
             WHERE m.list_id = ?1 AND u.disabled_at IS NULL \
             AND (u.id = ?2 OR m.permission = 'owner') \
             ORDER BY u.id = ?2 DESC, m.created_at, u.id LIMIT 1",
        )
        .bind(&entry.list_id)
        .bind(&entry.added_by)
        .fetch_optional(&mut *tx)
        .await?;
        let (list, by, dates) = (&entry.list_id, by.as_deref(), (now, expires_at.as_deref()));
        let id = items::insert(&mut tx, list, by, &item, thumbnail, dates, now).await?;
        if let Some(id) = id {
            sqlx::query("UPDATE items SET source_id = ? WHERE id = ?")
                .bind(source_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            added = true;
        }
    }
    tx.commit().await?;
    Ok(added)
}

/// A source to add. Only `url` is required.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewSource {
    /// An RSS, Atom or JSON feed, or a page that names one.
    pub url: String,
    /// Of its items; defaults to `low`.
    pub importance: Option<Importance>,
    /// Of its items.
    pub tags: Option<Vec<String>>,
}

/// Fields to change; absent fields are kept. Items already added do not change.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct SourcePatch {
    pub importance: Option<Importance>,
    pub tags: Option<Vec<String>>,
}

/// The feeds délire reads into a list (owners only).
#[utoipa::path(get, path = "/api/v1/lists/{id}/sources", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    responses(
        (status = OK, body = Vec<SourceView>),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
    ))]
pub async fn list_sources(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> Result {
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    Ok(Json(of_list(&state.db, &id).await?).into_response())
}

/// Have délire read a feed into a list, every hour (owners only). Its 5 newest entries become
/// items shortly after, and older ones never do.
#[utoipa::path(post, path = "/api/v1/lists/{id}/sources", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    request_body = NewSource,
    responses(
        (status = CREATED, body = SourceView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = CONFLICT, description = "Already a source of this list", body = ApiError),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value, no feed there, or 100 sources already", body = ApiError),
    ))]
pub async fn post_source(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(new): Json<NewSource>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    match add(&state, &id, &user.id, new).await? {
        Ok(source) => {
            let source = one(&state.db, &id, &source).await?;
            Ok((StatusCode::CREATED, Json(source)).into_response())
        }
        Err((status, key)) => Ok(api_error(status, key)),
    }
}

/// Change the importance and tags a source gives its next items (owners only).
#[utoipa::path(patch, path = "/api/v1/lists/{id}/sources/{source_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("source_id" = String, Path, description = "Source id"),
    ),
    request_body = SourcePatch,
    responses(
        (status = OK, body = SourceView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or source, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
    ))]
pub async fn patch_source(
    State(state): State<AppState>,
    user: User,
    Path((id, source)): Path<(String, String)>,
    headers: HeaderMap,
    Json(patch): Json<SourcePatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    if let Err(key) = update(&state.db, &id, &source, patch).await? {
        return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key));
    }
    Ok(match one(&state.db, &id, &source).await? {
        Some(source) => Json(source).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

/// Stop reading a feed into a list (owners only). Its items stay.
#[utoipa::path(delete, path = "/api/v1/lists/{id}/sources/{source_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("source_id" = String, Path, description = "Source id"),
    ),
    responses(
        (status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or source, or not a member"),
    ))]
pub async fn delete_source(
    State(state): State<AppState>,
    user: User,
    Path((id, source)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    Ok(match remove(&state.db, &id, &source).await? {
        true => StatusCode::NO_CONTENT.into_response(),
        false => StatusCode::NOT_FOUND.into_response(),
    })
}

/// The add and change forms.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SourceForm {
    csrf: String,
    pub url: String,
    pub importance: Importance,
    pub tags: String,
}

impl Default for SourceForm {
    fn default() -> Self {
        SourceForm {
            csrf: String::new(),
            url: String::new(),
            importance: Importance::Low,
            tags: String::new(),
        }
    }
}

impl SourceForm {
    fn tags(&self) -> Option<Vec<String>> {
        Some(self.tags.split([',', '\n']).map(str::to_owned).collect())
    }
}

/// The sources on a list's page.
fn section(list_id: &str) -> Redirect {
    Redirect::to(&Tab::Sources.url(list_id))
}

pub async fn add_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<SourceForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let new = NewSource {
        url: form.url.clone(),
        importance: Some(form.importance),
        tags: form.tags(),
    };
    match add(&state, &id, &user.id, new).await? {
        Ok(_) => Ok(section(&id).into_response()),
        Err((status @ (StatusCode::NOT_FOUND | StatusCode::FORBIDDEN), _)) => {
            Ok(status.into_response())
        }
        Err(refused) => lists::source_refused(&state, &user, ctx, &id, form, refused).await,
    }
}

pub async fn change_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path((id, source)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<SourceForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let patch = SourcePatch {
        importance: Some(form.importance),
        tags: form.tags(),
    };
    match update(&state.db, &id, &source, patch).await? {
        Ok(true) => Ok(section(&id).into_response()),
        Ok(false) => Ok(StatusCode::NOT_FOUND.into_response()),
        Err(key) => {
            let refused = (StatusCode::UNPROCESSABLE_ENTITY, key);
            let form = SourceForm::default();
            lists::source_refused(&state, &user, ctx, &id, form, refused).await
        }
    }
}

pub async fn remove_form(
    State(state): State<AppState>,
    user: User,
    Path((id, source)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    // Already gone is as good.
    remove(&state.db, &id, &source).await?;
    Ok(section(&id).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(feed: &str) -> Option<Feed> {
        let base = Url::parse("https://example.org/blog/feed.xml").unwrap();
        parse(
            feed.as_bytes(),
            &base,
            "2026-12-20T12:00:00Z".parse().unwrap(),
        )
    }

    fn rss(items: &str) -> Feed {
        read(&format!(
            "<rss version=\"2.0\"><channel><title>A &amp;amp; <![CDATA[<b>B</b>]]></title>{items}\
             </channel></rss>"
        ))
        .unwrap()
    }

    fn urls(feed: &Feed) -> Vec<&str> {
        feed.entries.iter().map(|e| e.url.as_str()).collect()
    }

    #[test]
    fn entries_are_cleaned_and_newest_first() {
        let long = "é".repeat(100_000);
        let feed = rss(&format!(
            "<item><link>/old</link><title>Old</title><pubDate>Mon, 01 Dec 2025 10:00:00 GMT</pubDate></item>\
             <item><link>with-old</link><title> </title></item>\
             <item><link>https://example.org/future</link><title>{long}</title><pubDate>Fri, 01 Jan 2100 10:00:00 GMT</pubDate></item>\
             <item><link>https://example.org/new</link><title>&lt;img src=x onerror=alert(1)&gt;R&amp;amp;D &lt;i&gt;now&lt;/i&gt;&#10;x</title><pubDate>Sat, 20 Dec 2026 10:00:00 GMT</pubDate></item>\
             <item><link>https://example.org/new?utm_source=rss#top</link><title>Same page</title></item>\
             <item><guid>https://example.org/guid</guid><pubDate>garbage</pubDate></item>\
             <item><link>javascript:alert(1)</link></item>\
             <item><link>file:///etc/passwd</link></item>\
             <item><link>https://example.org/{}</link></item>\
             <item><title>No link</title><guid isPermaLink=\"false\">7</guid></item>",
            "x".repeat(2000)
        ));
        assert_eq!(feed.name, "A & B");
        assert_eq!(
            urls(&feed),
            [
                "https://example.org/future",
                "https://example.org/new",
                "https://example.org/guid",
                "https://example.org/old",
                "https://example.org/blog/with-old",
            ]
        );
        let titles: Vec<Option<&str>> = feed.entries.iter().map(|e| e.title.as_deref()).collect();
        assert_eq!(titles[0].unwrap().chars().count(), 500);
        assert_eq!(titles[1..], [Some("R&D now x"), None, Some("Old"), None]);
    }

    #[test]
    fn an_id_shared_by_entries_is_no_id() {
        let feed = rss(
            "<item><link>/1</link><guid>same</guid></item><item><link>/2</link><guid>same</guid></item>\
             <item><link>/3</link><guid>own</guid></item><item><link>/4</link></item>",
        );
        let ids: Vec<Option<&str>> = feed.entries.iter().map(|e| e.id.as_deref()).collect();
        assert_eq!(ids, [None, None, Some("own"), None]);
    }

    #[test]
    fn atom_titles_say_whether_they_have_markup() {
        let feed = read(
            r#"<feed xmlns="http://www.w3.org/2005/Atom" xml:base="https://other.example/">
               <entry><title>Vec&lt;T&gt;</title><link rel="self" href="/self"/><link href="a"/></entry>
               <entry><title type="html">&lt;b&gt;Bold&lt;/b&gt;</title><link href="b"/></entry>
               <entry><title>No page</title><id>urn:x</id><link rel="enclosure" href="c.mp3"/></entry>
               </feed>"#,
        )
        .unwrap();
        assert_eq!(feed.name, "example.org");
        assert_eq!(
            urls(&feed),
            ["https://other.example/a", "https://other.example/b"]
        );
        assert_eq!(feed.entries[0].title.as_deref(), Some("Vec<T>"));
        assert_eq!(feed.entries[1].title.as_deref(), Some("Bold"));
    }

    #[test]
    fn what_is_not_a_feed_is_refused_and_entities_do_not_expand() {
        for body in [
            "",
            "hello",
            "{}",
            "<html><title>x</title></html>",
            "<rss><channel>",
        ] {
            assert_eq!(read(body), None, "{body}");
        }
        let bomb = r#"<!DOCTYPE rss [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;">
            <!ENTITY f SYSTEM "file:///etc/hosts">]><rss version="2.0"><channel><title>t</title>
            <item><link>/x</link><title>&b;&f;</title></item></channel></rss>"#;
        let feed = read(bomb).unwrap();
        assert_eq!(feed.entries[0].title.as_deref(), Some("&b;&f;"));
    }

    #[test]
    fn the_first_feed_a_page_names_is_found() {
        let url = Url::parse("https://example.org/blog/").unwrap();
        let html = r#"<link rel="alternate" hreflang="fr" href="/fr">
            <link rel="alternate" type="application/rss+xml" href="javascript:alert(1)">
            <LINK REL="alternate" TYPE="application/atom+xml" HREF="feed.xml#x">
            <link rel="alternate" type="application/rss+xml" href="/comments">"#;
        let link = feed_link(html, &url);
        assert_eq!(link.as_deref(), Some("https://example.org/blog/feed.xml"));
        assert_eq!(feed_link("<a href=/feed>Feed</a>", &url), None);
    }

    /// The worst a megabyte can cost. Quadratic parsing would take minutes.
    #[test]
    fn hostile_feeds_do_not_take_long() {
        let start = std::time::Instant::now();
        let n = 1 << 20;
        let deep = "<a>".repeat(n / 3);
        let spaces: String = (0..n / 30)
            .map(|i| format!("<a xmlns:n{i}=\"urn:x\">"))
            .collect();
        let items = "<item><link>/1</link></item>".repeat(n / 28);
        for part in [
            deep.clone(),
            spaces,
            items,
            format!("<item><link>/1</link><title>{deep}"),
            format!("<item><link>/1</link><title><![CDATA[{deep}]]></title></item>"),
            format!("<item><link>/1</link><title>{}", "&lt;".repeat(n / 4)),
        ] {
            let _ = read(&format!(
                "<rss version=\"2.0\"><channel>{part}</channel></rss>"
            ));
            println!("{:?}", start.elapsed());
        }
        assert!(start.elapsed() < Duration::from_secs(60));
    }
}
