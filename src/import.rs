//! Import: a délire export, whose lists come back as they were, or a browser's bookmarks, into one
//! list. Over REST, and a page linked from Settings.
//!
//! A file is read whole first, off the async threads, then stored in one transaction: all or
//! nothing. No page is fetched.

use std::collections::HashSet;

use askama::Template;
use axum::{
    Json,
    body::Bytes,
    extract::{Multipart, Query, State, multipart::MultipartError, rejection::BytesRejection},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use jiff::{SignedDuration, Timestamp};
use scraper::Html;
use serde::{Deserialize, Serialize, de::IgnoredAny};
use sqlx::SqliteConnection;
use utoipa::{IntoParams, ToSchema};

use crate::{
    account::ApiError,
    app::AppState,
    auth::{self, User},
    breaks::Breaks,
    db,
    export::{self, ExportedFocus, ExportedItem, ExportedSource},
    fetch::{cut, squash},
    focus,
    i18n::Lang,
    items::{self, Importance, NewItem, Reason, Status, Valid, writable_lists},
    lists::{self, ListView, Settings, my_lists},
    sources::{self, Restored},
    web::{Ctx, Result, render},
};

/// The largest request: a file, and the little a form adds to it.
pub const MAX_BYTES: usize = 20 << 20;

/// Why a file is refused.
#[derive(Debug, PartialEq)]
enum Refusal {
    /// With the translation key of the reason.
    Because(StatusCode, &'static str),
    /// Its format is newer than ours. With the version of délire that wrote it.
    Newer(String),
}

impl Refusal {
    const UNREADABLE: Refusal =
        Refusal::Because(StatusCode::UNPROCESSABLE_ENTITY, "error-import-file");

    fn status(&self) -> StatusCode {
        match self {
            Refusal::Because(status, _) => *status,
            Refusal::Newer(_) => StatusCode::UNPROCESSABLE_ENTITY,
        }
    }

    fn text(&self, lang: Lang) -> String {
        match self {
            Refusal::Because(_, key) => lang.t(key),
            Refusal::Newer(version) => lang.t_args("error-import-newer", &[("version", version)]),
        }
    }
}

/// Where a file comes from, as picked in the form.
#[derive(Clone, Copy, Default, PartialEq)]
enum Origin {
    #[default]
    Bookmarks,
    Delire,
}

impl Origin {
    const ALL: [Origin; 2] = [Origin::Bookmarks, Origin::Delire];

    fn code(self) -> &'static str {
        match self {
            Origin::Bookmarks => "bookmarks",
            Origin::Delire => "delire",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Origin::Bookmarks => ".html",
            Origin::Delire => ".json",
        }
    }
}

/// What a file holds, checked.
enum File {
    Bookmarks(Vec<Entry>, usize),
    Export(Vec<FileList>),
}

/// An item to be.
struct Entry {
    item: Valid,
    /// None for one that counts as added now.
    past: Option<Past>,
}

/// What an exported item had.
struct Past {
    created_at: Timestamp,
    /// None for must.
    expires_at: Option<Timestamp>,
    /// Why I archived it; None if I did not.
    reason: Option<Reason>,
    archived_at: Option<Timestamp>,
    /// My own deadline, when it is not the item's.
    deadline: Option<Timestamp>,
    favourite: bool,
    note: Option<String>,
    snoozes: i64,
}

struct FileList {
    /// On the instance it comes from.
    id: String,
    settings: Settings,
    /// Those that are not over.
    focuses: Vec<ExportedFocus>,
    sources: Vec<ExportedSource>,
    entries: Vec<Entry>,
    /// How many of its items, focuses and sources cannot be read.
    invalid: usize,
}

/// Reads one element at a time, so that a bad one costs only itself.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
    Good(Box<T>),
    Bad(IgnoredAny),
}

/// The start of an export, the same in every format.
#[derive(Deserialize)]
struct Head {
    version: u32,
    /// Absent before 0.3.0.
    delire_version: Option<String>,
}

#[derive(Deserialize)]
struct Export {
    lists: Vec<RawList>,
}

#[derive(Deserialize)]
struct RawList {
    id: String,
    name: String,
    description: Option<String>,
    icon: Option<String>,
    ttl_high_days: Option<i64>,
    ttl_normal_days: Option<i64>,
    ttl_low_days: Option<i64>,
    /// Absent before 0.4.0.
    #[serde(default)]
    focuses: Vec<Lenient<ExportedFocus>>,
    sources: Option<Vec<Lenient<ExportedSource>>>,
    items: Vec<Lenient<ExportedItem>>,
}

/// Reads `body`, whichever of the two formats it has. Bookmarks get `importance`.
fn read(body: &[u8], importance: Importance, now: Timestamp) -> std::result::Result<File, Refusal> {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    let body = body.trim_ascii_start();
    if body.starts_with(b"{") {
        return read_export(body, now).map(File::Export);
    }
    let start = &body[..body.len().min(1024)];
    let start = String::from_utf8_lossy(start).to_ascii_lowercase();
    if !start.contains("netscape-bookmark-file") {
        return Err(Refusal::UNREADABLE);
    }
    let mut invalid = 0;
    let entries = bookmarks(&String::from_utf8_lossy(body))
        .into_iter()
        .map(|link| NewItem {
            importance: Some(importance),
            ..link
        })
        .filter_map(|link| match items::validate(link) {
            Ok(item) => Some(Entry { item, past: None }),
            Err(_) => {
                invalid += 1;
                None
            }
        })
        .collect();
    Ok(File::Bookmarks(entries, invalid))
}

fn read_export(body: &[u8], now: Timestamp) -> std::result::Result<Vec<FileList>, Refusal> {
    let unreadable = |_| Refusal::UNREADABLE;
    let head: Head = serde_json::from_slice(body).map_err(unreadable)?;
    if head.version > export::VERSION {
        let version = head.delire_version.unwrap_or_else(|| "?".into());
        return Err(Refusal::Newer(cut(version, 50)));
    }
    let export: Export = serde_json::from_slice(body).map_err(unreadable)?;
    export
        .lists
        .into_iter()
        .map(|list| {
            // A newer délire may have icons that this one does not.
            let icon = list.icon.filter(|i| lists::icons().any(|n| n == i));
            let ttl = [list.ttl_high_days, list.ttl_normal_days, list.ttl_low_days];
            let settings = Settings::new(Some(list.name), list.description, ttl, icon)
                .map_err(|_| Refusal::UNREADABLE)?;
            let mut invalid = 0;
            let mut good = |entry: Option<Entry>| {
                invalid += usize::from(entry.is_none());
                entry
            };
            let entries = list
                .items
                .into_iter()
                .filter_map(|item| {
                    good(match item {
                        Lenient::Good(item) => exported(*item, now),
                        Lenient::Bad(_) => None,
                    })
                })
                .collect();
            let mut focuses = Vec::new();
            for focus in list.focuses {
                match focus {
                    Lenient::Good(focus) => match exported_focus(*focus, now) {
                        Some((end, focus)) if end > now => focuses.push(focus),
                        Some(_) => {}
                        None => invalid += 1,
                    },
                    Lenient::Bad(_) => invalid += 1,
                }
            }
            let mut sources = Vec::new();
            for source in list.sources.unwrap_or_default() {
                match source {
                    Lenient::Good(source) => sources.push(*source),
                    Lenient::Bad(_) => invalid += 1,
                }
            }
            Ok(FileList {
                id: list.id,
                settings,
                focuses,
                sources,
                entries,
                invalid,
            })
        })
        .collect()
}

/// An expiry further off than this is not délire's: times to live are ten years at most, and
/// reading breaks have to add up to it without leaving the calendar.
const FAR: SignedDuration = SignedDuration::from_hours(100 * 366 * 24);

/// A focus as it was exported, and when it ends; None if something in it is not valid.
fn exported_focus(given: ExportedFocus, now: Timestamp) -> Option<(Timestamp, ExportedFocus)> {
    let end: Timestamp = given.ends_at.parse().ok()?;
    // Compared as text once stored, so to the second like every other time.
    let end = Timestamp::from_second(end.as_second()).ok()?;
    let text = focus::checked_text(given.text).ok()?;
    let ends_at = end.to_string();
    (end <= now + focus::LONGEST).then_some((end, ExportedFocus { text, ends_at }))
}

/// An item as it was exported; None if something in it is not valid.
fn exported(item: ExportedItem, now: Timestamp) -> Option<Entry> {
    let time = |t: Option<String>| t.map(|t| t.parse::<Timestamp>()).transpose().ok();
    let must = item.importance == Importance::Must;
    let expires_at = time(item.expires_at)?.filter(|_| !must);
    let deadline = time(item.deadline)?.filter(|d| !must && Some(*d) != expires_at);
    let far = |t: Option<Timestamp>| t.is_some_and(|t| t > now + FAR);
    if (expires_at.is_none() && !must) || far(expires_at) || far(deadline) {
        return None;
    }
    let past = Past {
        created_at: item.created_at.parse::<Timestamp>().ok()?.min(now),
        expires_at,
        // What expired does so again from its dates.
        reason: item
            .reason
            .filter(|r| item.status == Status::Archived && *r != Reason::Expired),
        archived_at: time(item.archived_at)?.map(|at| at.min(now)),
        deadline,
        favourite: item.favourite,
        note: items::note(item.note.unwrap_or_default()).ok()?,
        snoozes: item.snoozes.clamp(0, 10_000),
    };
    let item = items::validate(NewItem {
        // The address stands for a missing title, and may be longer than one can be.
        title: Some(item.title).filter(|t| *t != item.url),
        url: item.url,
        kind: Some(item.kind),
        source: item.source,
        importance: Some(item.importance),
        why: item.why,
        summary: item.summary,
        tags: Some(item.tags),
        read_minutes: item.read_minutes,
        image_url: item.image_url,
    })
    .ok()?;
    Some(Entry {
        item,
        past: Some(past),
    })
}

/// The links of a bookmarks file, in its order. The format is a list of
/// `<DT><A HREF="…" ADD_DATE="…" TAGS="a,b">Title</A>`, never closed: its tags are read here one
/// by one, as an HTML parser takes minutes on a hostile file of this size.
fn bookmarks(html: &str) -> Vec<NewItem> {
    let lower = html.to_ascii_lowercase();
    let mut links = Vec::new();
    let mut at = 0;
    while let Some(tag) = lower[at..].find("<a") {
        at += tag + 2;
        if !lower[at..].starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let (mut url, mut tags) = (None, None);
        loop {
            at += lower[at..].len() - lower[at..].trim_ascii_start().len();
            let rest = &html[at..];
            if rest.is_empty() || rest.starts_with('>') {
                break;
            }
            let name = rest
                .find(|c: char| c.is_ascii_whitespace() || "=>".contains(c))
                .unwrap_or(rest.len());
            let Some(value) = rest[name..].strip_prefix('=') else {
                at += name;
                continue;
            };
            let quote = value.chars().next().filter(|c| "\"'".contains(*c));
            let value = &value[usize::from(quote.is_some())..];
            let end = value
                .find(|c: char| match quote {
                    Some(quote) => c == quote,
                    None => c.is_ascii_whitespace() || c == '>',
                })
                .unwrap_or(value.len());
            match &lower[at..at + name] {
                "href" => url = Some(&value[..end]),
                "tags" => tags = Some(&value[..end]),
                _ => {}
            }
            let after = &value[end..];
            at = html.len() - after.len();
            at += usize::from(quote.is_some() && !after.is_empty());
        }
        let Some(url) = url else { continue };
        let title = &html[at..];
        let title = title.strip_prefix('>').unwrap_or(title);
        let title = &title[..title.find('<').unwrap_or(title.len())];
        links.push(NewItem {
            url: attribute(url),
            title: Some(cut(squash(&decoded(title)), 500)),
            tags: tags.map(|tags| {
                let tags = attribute(tags);
                let tags = tags.split(',').filter(|t| t.trim().chars().count() <= 50);
                tags.take(20).map(str::to_owned).collect()
            }),
            ..NewItem::default()
        });
    }
    links
}

/// Text without its entities, such as `&amp;`. None is longer than what an item can hold.
fn decoded(text: &str) -> String {
    let text = cut(text.to_owned(), 10_000);
    if !text.contains('&') {
        return text;
    }
    let text = text.replace('<', "&lt;");
    Html::parse_fragment(&text).root_element().text().collect()
}

/// An attribute's value without its entities. Unlike in a text, `&copy=` is not one there: many
/// addresses are written with a bare `&`.
fn attribute(value: &str) -> String {
    let value = cut(value.to_owned(), 10_000);
    if !value.contains('&') {
        return value;
    }
    let tag = format!("<a href=\"{}\">", value.replace('"', "&quot;"));
    let tag = Html::parse_fragment(&tag);
    let mut nodes = tag.root_element().descendants();
    let value = nodes.find_map(|n| n.value().as_element()?.attr("href"));
    value.unwrap_or_default().to_owned()
}

/// What an import did.
#[derive(Debug, Serialize, ToSchema)]
pub struct Imported {
    /// One for each list of a délire export, or the one that bookmarks went into.
    lists: Vec<ImportedList>,
}

#[derive(Debug, Default, Serialize, ToSchema)]
struct ImportedList {
    id: String,
    name: String,
    /// Whether the import made this list.
    created: bool,
    /// Whether nothing was imported, since I can only read this list.
    read_only: bool,
    /// How many items were added.
    added: usize,
    /// How many links the list had already, left as they were.
    known: usize,
    /// How many feeds were added.
    sources: usize,
    /// How many links and feeds could not be imported.
    invalid: usize,
}

/// Stores `entries` in the list `done` is about, with `user_id`'s own side of them. Those added as
/// of now expire at `fresh`.
async fn store(
    conn: &mut SqliteConnection,
    user_id: &str,
    entries: Vec<Entry>,
    fresh: Option<&str>,
    now: Timestamp,
    done: &mut ImportedList,
) -> anyhow::Result<()> {
    // A deadline counts the breaks up to the export, the one that is on included.
    let reset_at = Breaks::of(&mut *conn, user_id).await?.resume(now);
    for Entry { item, past } in entries {
        let (created_at, expires_at) = match &past {
            Some(past) => (past.created_at, past.expires_at.map(|t| t.to_string())),
            None => (now, fresh.map(str::to_owned)),
        };
        let dates = (created_at, expires_at.as_deref());
        let id =
            items::insert(&mut *conn, &done.id, Some(user_id), &item, None, dates, now).await?;
        let Some(id) = id else {
            done.known += 1;
            continue;
        };
        done.added += 1;
        let Some(past) = past else { continue };
        let untouched = past.reason.is_none()
            && past.deadline.is_none()
            && !past.favourite
            && past.note.is_none()
            && past.snoozes == 0;
        if untouched {
            continue;
        }
        let (status, archived_at) = match past.reason {
            Some(_) => (Status::Archived, Some(past.archived_at.unwrap_or(now))),
            None => (Status::Unread, None),
        };
        sqlx::query(
            "INSERT INTO statuses (item_id, user_id, status, reason, archived_at, deadline, \
             reset_at, favourite, note, snoozes, changed_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user_id)
        .bind(status)
        .bind(past.reason)
        .bind(archived_at.map(|t| t.to_string()))
        .bind(past.deadline.map(|t| t.to_string()))
        .bind(past.deadline.map(|_| reset_at.to_string()))
        .bind(past.favourite)
        .bind(past.note)
        .bind(past.snoozes)
        .bind(now.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The list of mine that each list of an export goes into: the same one if I am on it, else one
/// of the same name that I can edit. None makes a new one.
fn targets<'a>(file: &[FileList], mine: &'a [ListView]) -> Vec<Option<&'a ListView>> {
    let mut taken: HashSet<&str> = file.iter().map(|l| l.id.as_str()).collect();
    let mut targets = Vec::new();
    for list in file {
        let same = mine.iter().find(|m| m.id == list.id);
        let target = same.or_else(|| {
            mine.iter().find(|m| {
                m.name == list.settings.name && m.writable() && !taken.contains(m.id.as_str())
            })
        });
        taken.extend(target.map(|t| t.id.as_str()));
        targets.push(target);
    }
    targets
}

/// Imports `body` for `user`. `place` is for bookmarks only. A file of another origin than
/// `expected` is refused.
async fn import(
    state: &AppState,
    user: &User,
    body: Bytes,
    place: &Place,
    expected: Option<Origin>,
) -> anyhow::Result<std::result::Result<Imported, Refusal>> {
    let refused = |status, key| Ok(Err(Refusal::Because(status, key)));
    let importance = place.importance;
    let now = state.clock.now();
    let read = tokio::task::spawn_blocking(move || read(&body, importance, now));
    let file = match read.await? {
        Ok(file) => file,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let (origin, mismatch) = match file {
        File::Bookmarks(..) => (Origin::Bookmarks, "error-import-is-bookmarks"),
        File::Export(_) => (Origin::Delire, "error-import-is-delire"),
    };
    if expected.is_some_and(|e| e != origin) {
        return refused(StatusCode::UNPROCESSABLE_ENTITY, mismatch);
    }
    let mut done = Vec::new();
    // ponytail: one transaction, so other writes wait for it, a few seconds for the largest files;
    // store in batches if that ever shows.
    let mut tx = db::write(&state.db).await?;
    let mine = my_lists(&mut *tx, &user.id).await?;
    match file {
        File::Bookmarks(entries, invalid) => {
            if place.list_id.is_empty() {
                return refused(StatusCode::UNPROCESSABLE_ENTITY, "error-import-list");
            }
            let Some(list) = mine.iter().find(|l| l.id == place.list_id) else {
                return refused(StatusCode::NOT_FOUND, "error-list");
            };
            if !list.writable() {
                return refused(StatusCode::FORBIDDEN, "error-move-forbidden");
            }
            let mut one = ImportedList {
                id: list.id.clone(),
                name: list.name.clone(),
                invalid,
                ..ImportedList::default()
            };
            let fresh = items::expiry(&mut tx, &list.id, importance, now).await?;
            store(&mut tx, &user.id, entries, fresh.as_deref(), now, &mut one).await?;
            done.push(one);
        }
        File::Export(file) => {
            let targets = targets(&file, &mine);
            for (i, (list, target)) in file.into_iter().zip(targets).enumerate() {
                let mut one = ImportedList {
                    created: target.is_none(),
                    read_only: target.is_some_and(|t| !t.writable()),
                    name: target.map_or(&list.settings.name, |t| &t.name).clone(),
                    ..ImportedList::default()
                };
                one.id = match target {
                    Some(target) => target.id.clone(),
                    None => {
                        // Lists are shown in the order I joined them: a second apart keeps it, after
                        // those I have.
                        let joined = now + SignedDuration::from_secs(i as i64 + 1);
                        let id =
                            lists::create_in(&mut tx, &user.id, &list.settings, joined).await?;
                        // Like the settings: a list already there keeps its own.
                        for f in &list.focuses {
                            focus::insert(&mut tx, &id, &f.text, &f.ends_at).await?;
                        }
                        id
                    }
                };
                if !one.read_only {
                    one.invalid = list.invalid;
                    store(&mut tx, &user.id, list.entries, None, now, &mut one).await?;
                }
                if target.is_none_or(ListView::owned) {
                    for source in list.sources {
                        match sources::restore(&mut tx, &one.id, &user.id, source, now).await? {
                            Restored::Added => one.sources += 1,
                            Restored::Known => {}
                            Restored::Refused => one.invalid += 1,
                        }
                    }
                }
                done.push(one);
            }
        }
    }
    tx.commit().await?;
    let added: usize = done.iter().map(|l| l.added).sum();
    tracing::info!(lists = done.len(), added, "file imported");
    if done.iter().any(|l| l.sources > 0) {
        state.source_added.notify_one();
    }
    state.paper_added.notify_one();
    Ok(Ok(Imported { lists: done }))
}

/// Where bookmarks go. A délire export brings its own lists and importances.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(default)]
#[into_params(parameter_in = Query)]
pub struct Place {
    /// The list bookmarks go into, which I can edit. Required for them, ignored for an export.
    #[param(required = false)]
    list_id: String,
    /// Of bookmarks; defaults to `normal`. Ignored for an export.
    #[param(required = false)]
    importance: Importance,
}

const TOO_LARGE: Refusal = Refusal::Because(StatusCode::PAYLOAD_TOO_LARGE, "error-import-large");

/// Import a file: a délire export, or bookmarks as browsers export them (HTML). Its content says
/// which. At most 20 MB.
///
/// The lists of an export go into the same lists if I am on them, else into those of the same
/// name that I can edit, else into new ones. Items keep their dates, and my status, favourite and
/// note. Bookmarks are added as of now. A link already in the list is left as it is, so importing
/// a file again adds nothing twice.
#[utoipa::path(post, path = "/api/v1/import", tag = "account",
    params(Place),
    request_body(content = String, content_type = "application/octet-stream", description = "The file"),
    responses(
        (status = OK, body = Imported),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "No write permission on the list, or missing CSRF token", body = ApiError),
        (status = NOT_FOUND, description = "No such list, or not a member", body = ApiError),
        (status = PAYLOAD_TOO_LARGE, description = "Over 20 MB", body = ApiError),
        (status = UNPROCESSABLE_ENTITY, description = "Neither format, an export of a newer délire, or bookmarks without a list", body = ApiError),
    ))]
pub async fn post_import(
    State(state): State<AppState>,
    user: User,
    Query(place): Query<Place>,
    headers: HeaderMap,
    body: std::result::Result<Bytes, BytesRejection>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let done = match body {
        Ok(body) => import(&state, &user, body, &place, None).await?,
        Err(err) if err.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(TOO_LARGE),
        Err(err) => return Ok(err.into_response()),
    };
    Ok(match done {
        Ok(done) => Json(done).into_response(),
        Err(refusal) => {
            let error = refusal.text(Lang::En);
            (refusal.status(), Json(ApiError { error })).into_response()
        }
    })
}

#[derive(Template)]
#[template(path = "import.html")]
struct ImportPage {
    ctx: Ctx,
    /// The lists I can add to.
    writable: Vec<ListView>,
    origin: Origin,
    form: Place,
    error: Option<String>,
    done: Option<Imported>,
}

impl ImportPage {
    /// "212 added, 14 already there".
    fn counts(&self, list: &ImportedList) -> String {
        if list.read_only {
            return self.ctx.t("import-read-only");
        }
        let counts = [
            ("import-added", list.added),
            ("import-known", list.known),
            ("import-sources", list.sources),
            ("import-invalid", list.invalid),
        ];
        counts
            .into_iter()
            .filter(|(key, n)| *n > 0 || *key == "import-added")
            .map(|(key, n)| self.ctx.lang.t_n(key, n as i64))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub async fn page(State(state): State<AppState>, user: User, ctx: Ctx) -> Result {
    Ok(render(ImportPage {
        writable: writable_lists(&state.db, &user.id).await?,
        ctx,
        origin: Origin::default(),
        form: Place::default(),
        error: None,
        done: None,
    }))
}

/// The form's file; the fields before it go to `origin` and `place`. The CSRF token has to come
/// first, so that nothing large is read for another site. The error is the status to answer.
async fn sent(
    mut form: Multipart,
    headers: &HeaderMap,
    origin: &mut Origin,
    place: &mut Place,
) -> std::result::Result<Bytes, StatusCode> {
    let status = |err: MultipartError| err.status();
    let mut trusted = false;
    while let Some(field) = form.next_field().await.map_err(status)? {
        let name = field.name().unwrap_or_default().to_owned();
        if name == "csrf" {
            trusted = auth::csrf_ok(headers, Some(&field.text().await.map_err(status)?));
            continue;
        }
        if !trusted {
            return Err(StatusCode::FORBIDDEN);
        }
        match name.as_str() {
            "source" => {
                let code = field.text().await.map_err(status)?;
                let known = Origin::ALL.into_iter().find(|o| o.code() == code);
                *origin = known.ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
            }
            "list_id" => place.list_id = field.text().await.map_err(status)?,
            "importance" => {
                let code = field.text().await.map_err(status)?;
                let known = Importance::ALL.into_iter().find(|i| i.code() == code);
                place.importance = known.ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
            }
            "file" => return field.bytes().await.map_err(status),
            _ => {}
        }
    }
    Err(StatusCode::UNPROCESSABLE_ENTITY)
}

/// The import form. It shows the result itself: sent again by a reload, it adds nothing twice.
pub async fn form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    form: Multipart,
) -> Result {
    let (mut origin, mut place) = (Origin::default(), Place::default());
    let done = match sent(form, &headers, &mut origin, &mut place).await {
        Ok(file) => import(&state, &user, file, &place, Some(origin)).await?,
        Err(StatusCode::PAYLOAD_TOO_LARGE) => Err(TOO_LARGE),
        Err(status) => return Ok(status.into_response()),
    };
    let status = done.as_ref().err().map_or(StatusCode::OK, Refusal::status);
    let (done, error) = match done {
        Ok(done) => (Some(done), None),
        Err(refusal) => (None, Some(refusal.text(ctx.lang))),
    };
    let page = ImportPage {
        writable: writable_lists(&state.db, &user.id).await?,
        ctx,
        origin,
        form: place,
        error,
        done,
    };
    Ok((status, render(page)).into_response())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn bookmarks_are_read() {
        let file = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<TITLE>Bookmarks</TITLE>\n<DL><p>\n\
            <DT><H3 ADD_DATE=\"1\">Folder <a></H3>\n<DL><p>\n\
            <DT><A HREF=\"https://a.example/?x=1&amp;y=2\" ADD_DATE=\"1\" ICON=\"data:a>b\" \
            TAGS=\"Rust, web &amp; co,\">Fish &amp;\n chips &lt;3</A>\n<DD>About it\n\
            <dt><a add_date=1 href='https://b.example/é'></a>\n\
            <DT><A HREF=https://c.example/>C</A><ADDRESS HREF=\"https://no.example\">\n\
            <DT><A NAME=\"x\">No link</A></DL></DL>";
        let links: Vec<_> = bookmarks(file)
            .into_iter()
            .map(|l| (l.url, l.title.unwrap(), l.tags.unwrap_or_default()))
            .collect();
        let tags = ["Rust", " web & co", ""].map(String::from).to_vec();
        assert_eq!(
            links,
            [
                (
                    "https://a.example/?x=1&y=2".into(),
                    "Fish & chips <3".into(),
                    tags
                ),
                ("https://b.example/é".into(), String::new(), vec![]),
                ("https://c.example/".into(), "C".into(), vec![]),
            ]
        );
    }

    #[test]
    fn a_bare_ampersand_in_an_address_stays() {
        assert_eq!(
            attribute("/?a=1&copy=2&lt=3&amp;b=%22"),
            "/?a=1&copy=2&lt=3&b=%22"
        );
        assert_eq!(attribute("a\"b&#39;<c>"), "a\"b'<c>");
    }

    #[test]
    fn hostile_files_do_not_take_long() {
        let start = Instant::now();
        for part in [
            "<a ",
            "<a href=",
            "<a href=\"",
            "<a x",
            "<a =",
            "<dl><p>",
            "<a href=x>&",
        ] {
            bookmarks(&part.repeat((4 << 20) / part.len()));
        }
        assert!(start.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn other_files_are_refused() {
        let now = Timestamp::UNIX_EPOCH;
        let refused = |file: &str| read(file.as_bytes(), Importance::Normal, now).err();
        let unreadable = Some(Refusal::UNREADABLE);
        for file in [
            "",
            "{",
            "{}",
            "[]",
            "<html><a href=\"https://a.example\">A</a>",
            r#"{"version": 1}"#,
        ] {
            assert_eq!(refused(file), unreadable, "{file}");
        }
        assert_eq!(
            refused(r#"{"version": 2, "delire_version": "9.1.0", "lists": 3}"#),
            Some(Refusal::Newer("9.1.0".into()))
        );
        assert_eq!(refused("\u{feff} {\"version\": 1, \"lists\": []}"), None);
    }
}
