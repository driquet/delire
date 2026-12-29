//! Items: adding, ranking, editing and deleting, over REST and HTML.

use std::collections::{HashMap, HashSet};

use anyhow::Context;
use askama::Template;
use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use jiff::{SignedDuration, Timestamp};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqliteExecutor, SqlitePool, types::Json as SqlJson};
use ulid::Ulid;
use utoipa::{IntoParams, ToSchema};

use crate::{
    account::ApiError,
    admin::Instance,
    alerts,
    app::AppState,
    auth::{self, User, back},
    breaks::Breaks,
    db,
    fetch::Meta,
    i18n::Lang,
    lists::{ListView, my_lists, present},
    papers::{self, Paper, PaperState},
    search::{self, Is, Term, Word},
    web::{Ctx, Nav, Result, books, render},
};

/// How much an item matters: sets its time to live and its weight in the ranking.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    sqlx::Type,
    ToSchema,
    JsonSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Importance {
    Must,
    High,
    #[default]
    Normal,
    Low,
}

impl Importance {
    pub const ALL: [Importance; 4] = [
        Importance::Must,
        Importance::High,
        Importance::Normal,
        Importance::Low,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Importance::Must => "must",
            Importance::High => "high",
            Importance::Normal => "normal",
            Importance::Low => "low",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Importance::Must => "importance-must",
            Importance::High => "importance-high",
            Importance::Normal => "importance-normal",
            Importance::Low => "importance-low",
        }
    }

    pub fn weight(self) -> f64 {
        match self {
            Importance::Must => 8.0,
            Importance::High => 4.0,
            Importance::Normal => 2.0,
            Importance::Low => 1.0,
        }
    }
}

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    sqlx::Type,
    ToSchema,
    JsonSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum ItemType {
    Article,
    Paper,
    Post,
    Video,
    Rss,
    #[default]
    Other,
}

impl ItemType {
    pub const ALL: [ItemType; 6] = [
        ItemType::Article,
        ItemType::Paper,
        ItemType::Post,
        ItemType::Video,
        ItemType::Rss,
        ItemType::Other,
    ];

    pub fn code(self) -> &'static str {
        match self {
            ItemType::Article => "article",
            ItemType::Paper => "paper",
            ItemType::Post => "post",
            ItemType::Video => "video",
            ItemType::Rss => "rss",
            ItemType::Other => "other",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ItemType::Article => "type-article",
            ItemType::Paper => "type-paper",
            ItemType::Post => "type-post",
            ItemType::Video => "type-video",
            ItemType::Rss => "type-rss",
            ItemType::Other => "type-other",
        }
    }
}

/// Where one member stands with one item: in their queue (unread) or out of it (archived).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Status {
    Unread,
    Archived,
}

impl Status {
    pub const ALL: [Status; 2] = [Status::Unread, Status::Archived];

    pub fn code(self) -> &'static str {
        match self {
            Status::Unread => "unread",
            Status::Archived => "archived",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Status::Unread => "status-unread",
            Status::Archived => "status-archived",
        }
    }
}

/// Why an item is archived. `expired` is derived from the deadline, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Reason {
    Read,
    NotInteresting,
    Expired,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::Read => "reason-read",
            Reason::NotInteresting => "reason-not-interesting",
            Reason::Expired => "reason-expired",
        }
    }
}

/// A status a member may set: archived as read or not interesting, or unread. The error is
/// the translation key of what was refused.
fn wanted(
    status: Status,
    reason: Option<Reason>,
) -> std::result::Result<Option<Reason>, &'static str> {
    match (status, reason) {
        (Status::Archived, Some(r @ (Reason::Read | Reason::NotInteresting))) => Ok(Some(r)),
        (Status::Unread, None) => Ok(None),
        _ => Err("error-status"),
    }
}

/// A member's permission on a list, from least to most.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type, ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Permission {
    /// Sees items and every member's state; sets their own.
    Viewer,
    /// Also adds, edits, moves and deletes items.
    Editor,
    /// Also manages members and list settings, and deletes the list.
    Owner,
}

impl Permission {
    pub const ALL: [Permission; 3] = [Permission::Viewer, Permission::Editor, Permission::Owner];

    pub fn code(self) -> &'static str {
        match self {
            Permission::Viewer => "viewer",
            Permission::Editor => "editor",
            Permission::Owner => "owner",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Permission::Viewer => "permission-viewer",
            Permission::Editor => "permission-editor",
            Permission::Owner => "permission-owner",
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct Item {
    pub id: String,
    pub list_id: String,
    /// As submitted.
    pub url: String,
    pub canonical_url: String,
    pub title: String,
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub kind: ItemType,
    pub source: Option<String>,
    pub importance: Importance,
    pub why: Option<String>,
    pub summary: Option<String>,
    #[sqlx(json)]
    pub tags: Vec<String>,
    /// Minutes, rounded up: how long a video lasts, or the reading time of anything else. Null
    /// when unknown.
    pub read_minutes: Option<i64>,
    /// Given, or the page's `og:image`.
    pub image_url: Option<String>,
    /// Whether `GET /api/v1/items/{id}/thumbnail` serves a thumbnail made from `image_url`.
    pub thumbnail: bool,
    /// The user who added it; null once that user is deleted.
    pub added_by: Option<String>,
    /// Null for must.
    pub expires_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub(crate) fn parse_time(t: &str) -> Timestamp {
    t.parse().expect("stored timestamps are RFC 3339")
}

/// A time to live: when it starts, and when it is over if no reading break makes it wait.
type Life = (Timestamp, Timestamp);

/// The [`Life`] between two stored times; None without an end.
fn life(from: &str, until: Option<&str>) -> Option<Life> {
    until.map(|until| (parse_time(from), parse_time(until)))
}

impl Item {
    /// None for must.
    fn life(&self) -> Option<Life> {
        life(&self.created_at, self.expires_at.as_deref())
    }

    /// The item's own time to live; None for must.
    fn ttl(&self) -> Option<SignedDuration> {
        self.life().map(|(from, until)| until.duration_since(from))
    }
}

/// An item with the caller's status on it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ItemView {
    #[serde(flatten)]
    pub item: Item,
    /// My status.
    pub status: Status,
    /// Why I archived it (`read`, `not_interesting`), or `expired`; null unless archived.
    pub reason: Option<Reason>,
    /// When the item expires for me, my reading breaks counted; null for must.
    pub deadline: Option<String>,
    /// When I archived it, or its deadline if it expired; null unless archived.
    pub archived_at: Option<String>,
    /// Whether I starred it.
    pub favourite: bool,
    /// My note on it.
    pub note: Option<String>,
    /// How many times I snoozed it: each time that pushed its deadline by an hour or more. Never
    /// reset.
    pub snoozes: i64,
}

impl ItemView {
    /// How long until it expires for me; None for must, or once archived.
    fn left(&self, now: Timestamp) -> Option<SignedDuration> {
        let deadline = self.deadline.as_deref()?;
        (self.status == Status::Unread).then(|| parse_time(deadline).duration_since(now))
    }

    /// Its rank when times to live run again, at `resume`: during a reading break, the order stays.
    fn score(&self, resume: Timestamp) -> f64 {
        let deadline = self.deadline.as_deref().map(parse_time);
        score(self.item.importance, self.item.ttl(), deadline, resume)
    }
}

/// What a search gives: each item, or each link once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Per {
    /// The API, which works within one list, and whatever counts items.
    Item,
    /// The pages. A link in several of my lists is one item in each: its copies. Over all lists
    /// they make one card.
    Link,
}

/// An item that a search found.
struct Found {
    view: ItemView,
    /// The adder's display name.
    adder: Option<String>,
    /// How long until it leaves my queue, with its last copy if it is a link; None for must, or once
    /// archived.
    left: Option<SignedDuration>,
    /// Its rank ([`ItemView::score`]).
    score: f64,
}

/// Gives the copies of each link what is the link's, over all my lists: it is starred if a copy is,
/// and leaves my queue with the last of its unread copies, never if one is must.
fn share(found: &mut [Found]) {
    const NEVER: SignedDuration = SignedDuration::MAX;
    let mut links: HashMap<String, (bool, SignedDuration)> = HashMap::new();
    for f in found.iter() {
        let url = f.view.item.canonical_url.clone();
        let (favourite, left) = links.entry(url).or_insert((false, SignedDuration::MIN));
        *favourite |= f.view.favourite;
        if f.view.status == Status::Unread {
            *left = f.left.unwrap_or(NEVER).max(*left);
        }
    }
    for f in found {
        let (favourite, left) = links[&f.view.item.canonical_url];
        f.view.favourite = favourite;
        if f.view.status == Status::Unread {
            f.left = Some(left).filter(|left| *left != NEVER);
        }
    }
}

/// Keeps one copy of each link, where the first one is: that one, or an unread one if it is
/// archived. It has the best score of all.
fn merge(found: Vec<Found>) -> Vec<Found> {
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut links: Vec<Found> = Vec::new();
    for copy in found {
        let Some(&i) = places.get(&copy.view.item.canonical_url) else {
            places.insert(copy.view.item.canonical_url.clone(), links.len());
            links.push(copy);
            continue;
        };
        let score = links[i].score.max(copy.score);
        if (links[i].view.status, copy.view.status) == (Status::Archived, Status::Unread) {
            links[i] = copy;
        }
        links[i].score = score;
    }
    links
}

/// An item row joined with one user's membership of its list and status row.
#[derive(sqlx::FromRow)]
struct ItemRow {
    #[sqlx(flatten)]
    item: Item,
    my_status: Option<Status>,
    my_reason: Option<Reason>,
    my_deadline: Option<String>,
    /// When `my_deadline` was set.
    my_reset_at: String,
    my_archived_at: Option<String>,
    my_favourite: bool,
    my_note: Option<String>,
    my_snoozes: i64,
    list_name: String,
    /// The adder's display name.
    adder: Option<String>,
}

impl ItemRow {
    /// `breaks` are the same user's.
    fn view(self, breaks: &Breaks, now: Timestamp) -> ItemView {
        let own = life(&self.my_reset_at, self.my_deadline.as_deref());
        let row = self.my_status.map(|s| (s, self.my_reason, own));
        let (status, reason, deadline) =
            effective(self.item.importance, self.item.life(), row, breaks, now);
        let deadline = deadline.map(|d| d.to_string());
        let archived_at = match reason {
            Some(Reason::Expired) => deadline.clone(),
            Some(_) => self.my_archived_at,
            None => None,
        };
        ItemView {
            item: self.item,
            status,
            reason,
            deadline,
            archived_at,
            favourite: self.my_favourite,
            note: self.my_note,
            snoozes: self.my_snoozes,
        }
    }
}

macro_rules! item_columns {
    () => {
        "items.id, items.list_id, items.url, items.canonical_url, items.title, items.type, \
         items.source, items.importance, items.why, items.summary, items.tags, \
         items.read_minutes, items.image_url, items.added_by, items.expires_at, \
         items.created_at, items.updated_at, \
         EXISTS (SELECT 1 FROM thumbnails t WHERE t.item_id = items.id) AS thumbnail"
    };
}

/// `SELECT` of every item column, followed by the rest of the query.
macro_rules! select_items {
    ($rest:literal) => {
        concat!("SELECT ", item_columns!(), " FROM items ", $rest)
    };
}

/// [`select_items`] plus user `?1`'s membership of the item's list and status row, as
/// [`ItemRow`]. Only items of lists `?1` is a member of.
macro_rules! select_rows {
    ($rest:literal) => {
        concat!(
            "SELECT ",
            item_columns!(),
            ", s.status AS my_status, s.reason AS my_reason, s.deadline AS my_deadline, \
             COALESCE(s.reset_at, items.created_at) AS my_reset_at, \
             s.archived_at AS my_archived_at, COALESCE(s.favourite, 0) AS my_favourite, \
             s.note AS my_note, COALESCE(s.snoozes, 0) AS my_snoozes, l.name AS list_name, a.display_name AS adder FROM items \
             JOIN memberships m ON m.list_id = items.list_id AND m.user_id = ?1 \
             JOIN lists l ON l.id = items.list_id \
             LEFT JOIN users a ON a.id = items.added_by \
             LEFT JOIN statuses s ON s.item_id = items.id AND s.user_id = ?1 ",
            $rest
        )
    };
}

/// Response header on a list's items: the time to pass as the next `updated_since`.
pub const AS_OF_HEADER: &str = "x-as-of";

/// An item to add. Only `url` is required. Missing title, source, summary, length and image are
/// read from the page; fields given are kept as they are.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema, JsonSchema)]
pub struct NewItem {
    /// http or https.
    pub url: String,
    /// Defaults to the page's `og:title` or `<title>`, else the URL.
    pub title: Option<String>,
    /// Defaults to `other`. An `other` or `rss` becomes `paper` for an arXiv link, or `video` if
    /// its page is read, for a field left out, and says it is one.
    #[serde(rename = "type")]
    pub kind: Option<ItemType>,
    /// Defaults to the page's `og:site_name`, else its domain.
    pub source: Option<String>,
    /// Defaults to `normal`.
    pub importance: Option<Importance>,
    /// The adder's one-line reason.
    pub why: Option<String>,
    /// Defaults to the page's `og:description`.
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
    /// 0 to 10000. Defaults to how long a video lasts, if its page says so, or to the words of any
    /// other page at 230 per minute.
    pub read_minutes: Option<i64>,
    /// http or https; defaults to the page's `og:image`.
    pub image_url: Option<String>,
}

/// Fields to change; absent fields are kept, an empty string clears source, why or summary.
/// Changing the importance recomputes the expiry.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema, JsonSchema)]
pub struct ItemPatch {
    /// Moves the item to this list; needs write on both. Keeps its dates and every member's
    /// status, favourite and note. An importance change in the same request uses the new list's TTLs.
    pub list_id: Option<String>,
    pub title: Option<String>,
    pub importance: Option<Importance>,
    pub tags: Option<Vec<String>>,
    pub summary: Option<String>,
    pub why: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<ItemType>,
    pub source: Option<String>,
    /// How long a video lasts, or the reading time of anything else: 0 to 10000, null clears it.
    /// An item that becomes a video loses its time, even one given, unless it is sent along.
    /// Skipped when absent, so that MCP does not pass on a null.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub read_minutes: Option<Option<i64>>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    /// Importance weight times freshness, newest first on ties.
    #[default]
    Score,
    /// Most important first, then by score.
    Importance,
    /// Newest first.
    Date,
    /// Last archived by me first; items I have not archived last.
    Archived,
    /// What expires first for me first; must and archived items last.
    Expires,
}

impl Sort {
    pub const ALL: [Sort; 5] = [
        Sort::Score,
        Sort::Importance,
        Sort::Date,
        Sort::Archived,
        Sort::Expires,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Sort::Score => "score",
            Sort::Importance => "importance",
            Sort::Date => "date",
            Sort::Archived => "archived",
            Sort::Expires => "expires",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Sort::Score => "sort-score",
            Sort::Importance => "sort-importance",
            Sort::Date => "sort-date",
            Sort::Archived => "sort-archived",
            Sort::Expires => "sort-expires",
        }
    }
}

/// Filters on a list's items. Empty values are ignored.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ItemsQuery {
    /// The search box's syntax: words AND-ed, matching the title, URL, source or tags; `-`
    /// excludes; quotes keep a phrase. Filters: `is:unread`, `is:archived`, `is:fav`, `is:new`,
    /// `reason:read|not_interesting|expired`, `importance:must|high|normal|low`, `tag:`,
    /// `is:tagged`, `has:note` (my own), `has:why`, `type:article|paper|post|video|rss|other`,
    /// `title:`, `url:`, `source:` and `by:` (display name) (contain), `age:<7d` and `age:>2w` (time since
    /// added: a whole number of `h`, `d` or `w`; percent-encode `<` and `>`), `expires:<7d` and
    /// `expires:>2w` (time until my `deadline`; must and archived items match neither),
    /// `length:<20` and `length:>20` (`read_minutes`; an item without one matches neither).
    /// `fits:20` picks what
    /// to read in 20 minutes among what the rest of the search finds: by score whatever the
    /// sort, skipping items too long for the time left and those without `read_minutes`. My
    /// queue is `is:unread`.
    #[serde(default)]
    q: String,
    /// RFC 3339. Only items whose fields or any member's status, favourite or note changed
    /// after it; an expiry counts as a change at the deadline.
    #[serde(default)]
    updated_since: String,
    sort: Option<Sort>,
    /// `states` adds every member's status, favourite and note to each item.
    #[serde(default)]
    include: String,
}

/// A checked [`ItemsQuery`].
#[derive(Debug, Default)]
struct Filter {
    terms: Vec<Term>,
    /// Minutes to fill with the items the rest keeps.
    fits: Option<i64>,
    updated_since: Option<Timestamp>,
    sort: Sort,
    /// `include=states`.
    states: bool,
}

/// Whether `item` was added by someone else since my previous visit, `seen`.
fn is_new(item: &Item, seen: Option<&str>, me: &str) -> bool {
    seen.is_some_and(|seen| item.created_at.as_str() > seen) && item.added_by.as_deref() != Some(me)
}

impl Filter {
    /// Whether every term holds for `found`, as `me` sees it with my previous visit `seen`, at
    /// `now`.
    fn keeps(&self, found: &Found, seen: Option<&str>, me: &str, now: Timestamp) -> bool {
        let Found {
            view, adder, left, ..
        } = found;
        let item = &view.item;
        let age = || now.duration_since(parse_time(&item.created_at));
        let contains = |field: &str, s: &str| field.to_lowercase().contains(s);
        self.terms.iter().all(|term| {
            let holds = match &term.word {
                Word::Is(Is::Unread) => view.status == Status::Unread,
                Word::Is(Is::Archived) => view.status == Status::Archived,
                Word::Is(Is::Fav) => view.favourite,
                Word::Is(Is::New) => is_new(item, seen, me),
                Word::Is(Is::Tagged) => !item.tags.is_empty(),
                Word::HasNote => view.note.is_some(),
                Word::HasWhy => item.why.is_some(),
                Word::Reason(r) => view.reason == Some(*r),
                Word::Importance(i) => item.importance == *i,
                Word::Type(t) => item.kind == *t,
                Word::Tag(t) => item.tags.contains(t),
                Word::Title(s) => contains(&item.title, s),
                Word::Url(s) => contains(&item.url, s),
                Word::Source(s) => item.source.as_deref().is_some_and(|f| contains(f, s)),
                Word::By(s) => adder.as_deref().is_some_and(|a| contains(a, s)),
                Word::Newer(d) => age() < *d,
                Word::Older(d) => age() > *d,
                Word::Sooner(d) => left.is_some_and(|left| left < *d),
                Word::Later(d) => left.is_some_and(|left| left > *d),
                Word::Shorter(n) => item.read_minutes.is_some_and(|m| m < *n),
                Word::Longer(n) => item.read_minutes.is_some_and(|m| m > *n),
                Word::Text(s) => [&item.title, &item.url]
                    .into_iter()
                    .chain(&item.source)
                    .chain(&item.tags)
                    .any(|f| contains(f, s)),
            };
            holds != term.not
        })
    }
}

impl ItemsQuery {
    /// The filter, and the unknown filters in `q`, which it ignores. The error is the
    /// translation key of what was refused.
    fn filter(&self) -> std::result::Result<(Filter, Vec<String>), &'static str> {
        let updated_since = Some(self.updated_since.trim())
            .filter(|s| !s.is_empty())
            .map(|t| t.parse::<Timestamp>().map_err(|_| "error-filter"))
            .transpose()?;
        let states = match self.include.trim().to_lowercase().as_str() {
            "" => false,
            "states" => true,
            _ => return Err("error-filter"),
        };
        let search = search::parse(&self.q);
        let filter = Filter {
            terms: search.terms,
            fits: search.fits,
            updated_since,
            sort: self.sort.unwrap_or_default(),
            states,
        };
        Ok((filter, search.unknown))
    }
}

/// The canonical form of an http or https URL, which identifies an item within its list:
/// lowercase scheme and host, no fragment, no tracking parameters, other parameters sorted. The
/// addresses a few sites give to one page become one ([`one_address`]).
pub fn canonical_url(raw: &str) -> Option<String> {
    let mut url = url::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if let Some(url) = one_address(&url) {
        return Some(url);
    }
    url.set_fragment(None);
    let mut params: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| {
            !k.starts_with("utm_") && !matches!(&**k, "fbclid" | "gclid" | "mc_cid" | "mc_eid")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    // Stable, so repeated keys keep their order.
    params.sort_by(|a, b| a.0.cmp(&b.0));
    if params.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(params);
    }
    Some(url.into())
}

/// What the canonical URL of a YouTube video starts with.
const YOUTUBE: &str = "https://www.youtube.com/watch?v=";

/// What the canonical URL of an arXiv paper starts with.
pub(crate) const ARXIV: &str = "https://arxiv.org/abs/";

/// Whether an item is a video, by its type or its address: a YouTube video may have another type,
/// chosen or because its page was not read.
fn is_video(kind: ItemType, canonical_url: &str) -> bool {
    kind == ItemType::Video || canonical_url.starts_with(YOUTUBE)
}

/// The type of a new item before its page is read: an arXiv link is a paper, unless its type was
/// chosen.
fn link_kind(kind: ItemType, canonical_url: &str) -> ItemType {
    match kind {
        ItemType::Other | ItemType::Rss if canonical_url.starts_with(ARXIV) => ItemType::Paper,
        _ => kind,
    }
}

/// The type of an item once its page is read: a video's page makes it a video, unless its type
/// was chosen.
fn page_kind(page: &Meta, kind: ItemType) -> ItemType {
    match kind {
        ItemType::Other | ItemType::Rss if page.video => ItemType::Video,
        _ => kind,
    }
}

/// The `read_minutes` that `page` gives an item. Its words say nothing of a video.
fn page_minutes(page: &Meta, kind: ItemType, canonical_url: &str) -> Option<i64> {
    match is_video(kind, canonical_url) {
        true => page.video_minutes,
        false => page.read_minutes,
    }
}

/// The one address of an arXiv paper (whatever its format or version), a YouTube video, a DOI or a
/// mobile Wikipedia page; none for any other URL. Changing a rule leaves the items already stored
/// under their old address.
fn one_address(url: &url::Url) -> Option<String> {
    let path = url.path().trim_matches('/');
    let param = |name| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v);
    match url.host_str()? {
        "arxiv.org" | "www.arxiv.org" | "export.arxiv.org" => {
            let (format, id) = path.split_once('/')?;
            let id = id.strip_suffix(".pdf").unwrap_or(id);
            (matches!(format, "abs" | "pdf" | "html") && !id.is_empty()).then(|| arxiv(id))
        }
        "youtu.be" => youtube(path),
        "youtube.com"
        | "www.youtube.com"
        | "m.youtube.com"
        | "music.youtube.com"
        | "www.youtube-nocookie.com" => match path.split_once('/') {
            None if path == "watch" => youtube(&param("v")?),
            Some(("shorts" | "live" | "embed", id)) => youtube(id),
            _ => None,
        },
        "doi.org" | "www.doi.org" | "dx.doi.org" => {
            // A DOI has no case.
            let doi = path.to_ascii_lowercase();
            match doi.strip_prefix("10.48550/arxiv.") {
                Some(id) => Some(arxiv(id)),
                None => doi
                    .starts_with("10.")
                    .then(|| format!("https://doi.org/{doi}")),
            }
        }
        host => {
            let language = host.strip_suffix(".m.wikipedia.org")?;
            let mut desktop = url.clone();
            desktop
                .set_host(Some(&format!("{language}.wikipedia.org")))
                .ok()?;
            canonical_url(desktop.as_str())
        }
    }
}

/// An arXiv paper's page, without the version: `1810.04805v2` is `1810.04805`.
fn arxiv(id: &str) -> String {
    format!("{ARXIV}{}", without_version(id))
}

/// `id` without the version that arXiv and bioRxiv may put at its end.
pub(crate) fn without_version(id: &str) -> &str {
    match id.rsplit_once('v') {
        Some((paper, version))
            if paper.ends_with(|c: char| c.is_ascii_digit())
                && !version.is_empty()
                && version.bytes().all(|b| b.is_ascii_digit()) =>
        {
            paper
        }
        _ => id,
    }
}

/// A YouTube video's page, if `id` looks like a video's: `embed/videoseries` is a playlist.
fn youtube(id: &str) -> Option<String> {
    let valid = id.len() == 11
        && id != "videoseries"
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    valid.then(|| format!("{YOUTUBE}{id}"))
}

/// Ranking score (spec §2.3): `weight × clamp((deadline − now) / TTL, 0, 1)`, with the member's
/// deadline and the item's own TTL. Without a deadline or a TTL (must) the freshness is 1.
pub fn score(
    importance: Importance,
    ttl: Option<SignedDuration>,
    deadline: Option<Timestamp>,
    now: Timestamp,
) -> f64 {
    let freshness = match (deadline, ttl) {
        (Some(deadline), Some(ttl)) => {
            let ttl = ttl.as_secs_f64();
            if ttl <= 0.0 {
                0.0
            } else {
                (deadline.duration_since(now).as_secs_f64() / ttl).clamp(0.0, 1.0)
            }
        }
        _ => 1.0,
    };
    importance.weight() * freshness
}

/// A stored status row: status, reason, and the time to live from its last reset, if any.
type StatusRow = (Status, Option<Reason>, Option<Life>);

/// A member's status, reason and deadline on an item, from their status row if they have one
/// (spec §2.4). The time to live is the row's once set, else the item's, and none for must; the
/// deadline is its end, pushed back by the member's `breaks`. Unread past it is archived as
/// expired. Nothing else may tell a member's deadline from the stored times.
fn effective(
    importance: Importance,
    item: Option<Life>,
    row: Option<StatusRow>,
    breaks: &Breaks,
    now: Timestamp,
) -> (Status, Option<Reason>, Option<Timestamp>) {
    let (status, reason, life) = match row {
        None => (Status::Unread, None, item),
        Some((status, reason, own)) => (status, reason, own.or(item)),
    };
    let life = life.filter(|_| importance != Importance::Must);
    let deadline = life.map(|(from, until)| breaks.push_back(from, until));
    match status {
        Status::Unread if deadline.is_some_and(|d| d <= now) => {
            (Status::Archived, Some(Reason::Expired), deadline)
        }
        _ => (status, reason, deadline),
    }
}

/// Time to live in days for `importance`, given a list's overrides for high, normal and low
/// and the instance's defaults.
/// None for must, which never expires.
pub fn ttl_days(
    importance: Importance,
    overrides: (Option<i64>, Option<i64>, Option<i64>),
    defaults: &Instance,
) -> Option<i64> {
    match importance {
        Importance::Must => None,
        Importance::High => Some(overrides.0.unwrap_or(defaults.ttl_high_days)),
        Importance::Normal => Some(overrides.1.unwrap_or(defaults.ttl_normal_days)),
        Importance::Low => Some(overrides.2.unwrap_or(defaults.ttl_low_days)),
    }
}

/// When an item of `list_id` created at `created` expires, with the list's and instance's current TTLs.
pub(crate) async fn expiry(
    conn: &mut SqliteConnection,
    list_id: &str,
    importance: Importance,
    created: Timestamp,
) -> anyhow::Result<Option<String>> {
    let overrides = sqlx::query_as(
        "SELECT ttl_high_days, ttl_normal_days, ttl_low_days FROM lists WHERE id = ?",
    )
    .bind(list_id)
    .fetch_one(&mut *conn)
    .await?;
    let defaults = Instance::load(&mut *conn).await?;
    Ok(ttl_days(importance, overrides, &defaults)
        .map(|days| (created + SignedDuration::from_hours(24 * days)).to_string()))
}

/// The user's permission on a list.
#[derive(Debug, Clone, Copy, sqlx::FromRow)]
pub struct Member {
    pub permission: Permission,
}

pub async fn member(db: &SqlitePool, list_id: &str, user_id: &str) -> sqlx::Result<Option<Member>> {
    sqlx::query_as("SELECT permission FROM memberships WHERE list_id = ? AND user_id = ?")
        .bind(list_id)
        .bind(user_id)
        .fetch_optional(db)
        .await
}

/// Whether `user_id` has at least `need` on `list_id`: 404 for non-members, so a list's
/// existence does not leak, 403 below `need`.
pub async fn access(
    db: &SqlitePool,
    list_id: &str,
    user_id: &str,
    need: Permission,
) -> sqlx::Result<std::result::Result<Member, StatusCode>> {
    Ok(match member(db, list_id, user_id).await? {
        None => Err(StatusCode::NOT_FOUND),
        Some(m) if m.permission < need => Err(StatusCode::FORBIDDEN),
        Some(m) => Ok(m),
    })
}

/// The item `id` and the user's membership of its list; None if either is missing.
async fn item_for(
    db: &SqlitePool,
    id: &str,
    user_id: &str,
) -> sqlx::Result<Option<(Item, Member)>> {
    let Some(item) = sqlx::query_as::<_, Item>(select_items!("WHERE id = ?"))
        .bind(id)
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    Ok(member(db, &item.list_id, user_id).await?.map(|m| (item, m)))
}

/// The item `id` as `user_id`, a member of its list, sees it.
async fn view(db: &SqlitePool, id: &str, user_id: &str, now: Timestamp) -> sqlx::Result<ItemView> {
    let row: ItemRow = sqlx::query_as(select_rows!("WHERE items.id = ?2"))
        .bind(user_id)
        .bind(id)
        .fetch_one(db)
        .await?;
    Ok(row.view(&Breaks::of(db, user_id).await?, now))
}

/// Trims `value`; empty becomes None. Err if longer than `max` characters.
pub fn text(
    value: Option<String>,
    max: usize,
) -> std::result::Result<Option<String>, &'static str> {
    let value = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    match value {
        Some(v) if v.chars().count() > max => Err("error-too-long"),
        v => Ok(v),
    }
}

/// Trimmed, lowercased, deduplicated tags, without empty ones.
pub(crate) fn tags(tags: Vec<String>) -> std::result::Result<Vec<String>, &'static str> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().to_lowercase();
        if tag.chars().count() > 50 {
            return Err("error-tags");
        }
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    if out.len() > 20 {
        return Err("error-tags");
    }
    Ok(out)
}

fn title(title: Option<String>) -> std::result::Result<Option<String>, &'static str> {
    text(title, 500).map_err(|_| "error-title")
}

fn read_minutes(minutes: Option<i64>) -> std::result::Result<Option<i64>, &'static str> {
    match minutes {
        Some(m) if !(0..=10_000).contains(&m) => Err("error-read-minutes"),
        m => Ok(m),
    }
}

/// A checked [`NewItem`], ready to store.
pub(crate) struct Valid {
    url: String,
    pub(crate) canonical_url: String,
    /// None until read from the page, or the URL.
    title: Option<String>,
    kind: ItemType,
    source: Option<String>,
    importance: Importance,
    why: Option<String>,
    summary: Option<String>,
    tags: Vec<String>,
    read_minutes: Option<i64>,
    image_url: Option<String>,
    /// The summary, if it was read from the page.
    page_summary: Option<String>,
}

/// Checks a new item. The error is the translation key of what was refused.
pub(crate) fn validate(new: NewItem) -> std::result::Result<Valid, &'static str> {
    let url = new.url.trim().to_owned();
    let canonical_url = canonical_url(&url).ok_or("error-url")?;
    if url.len() > 2000 {
        return Err("error-url");
    }
    let image_url = text(new.image_url, 2000).map_err(|_| "error-image-url")?;
    let web = |u: &str| url::Url::parse(u).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if image_url.as_deref().is_some_and(|i| !web(i)) {
        return Err("error-image-url");
    }
    let unsaid = link_kind(ItemType::default(), &canonical_url);
    Ok(Valid {
        title: title(new.title)?,
        url,
        canonical_url,
        kind: new.kind.unwrap_or(unsaid),
        source: text(new.source, 200)?,
        importance: new.importance.unwrap_or_default(),
        why: text(new.why, 500)?,
        summary: text(new.summary, 5000)?,
        tags: tags(new.tags.unwrap_or_default())?,
        read_minutes: read_minutes(new.read_minutes)?,
        image_url,
        page_summary: None,
    })
}

/// The item of `list_id` with this canonical URL.
pub(crate) async fn known(
    db: &SqlitePool,
    list_id: &str,
    canonical_url: &str,
) -> sqlx::Result<Option<Item>> {
    sqlx::query_as(select_items!("WHERE list_id = ? AND canonical_url = ?"))
        .bind(list_id)
        .bind(canonical_url)
        .fetch_optional(db)
        .await
}

/// Gives a new item its type if it was not chosen, reads what it lacks from its page, and gives its
/// thumbnail.
pub(crate) async fn fill(state: &AppState, item: &mut Valid) -> Option<Vec<u8>> {
    item.kind = link_kind(item.kind, &item.canonical_url);
    let missing = item.title.is_none()
        || item.source.is_none()
        || item.summary.is_none()
        || item.read_minutes.is_none()
        || item.image_url.is_none();
    if missing && let Some(page) = state.fetcher.metadata(&item.url).await {
        item.kind = page_kind(&page, item.kind);
        let minutes = page_minutes(&page, item.kind, &item.canonical_url);
        item.read_minutes = item.read_minutes.or(minutes);
        item.title = item.title.take().or(page.title);
        item.source = item.source.take().or(page.source);
        if item.summary.is_none() {
            item.summary = page.summary.clone();
            item.page_summary = page.summary;
        }
        item.image_url = item.image_url.take().or(page.image_url);
    }
    state.fetcher.thumbnail(item.image_url.as_deref()?).await
}

/// Stores a new item with its thumbnail, unless `list_id` has its canonical URL. Gives its id if
/// it did. The dates are when it was added and when it expires, which comes from [`expiry`]. A paper
/// then waits to be looked up: notify `paper_added` once this is committed.
pub(crate) async fn insert(
    conn: &mut SqliteConnection,
    list_id: &str,
    added_by: Option<&str>,
    item: &Valid,
    thumbnail: Option<Vec<u8>>,
    (created_at, expires_at): (Timestamp, Option<&str>),
    now: Timestamp,
) -> sqlx::Result<Option<String>> {
    let id = Ulid::generate().to_string();
    let created = sqlx::query(
        "INSERT INTO items (id, list_id, url, canonical_url, title, type, source, importance, why, \
         summary, tags, read_minutes, image_url, added_by, expires_at, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (list_id, canonical_url) DO NOTHING",
    )
    .bind(&id)
    .bind(list_id)
    .bind(&item.url)
    .bind(&item.canonical_url)
    .bind(item.title.as_ref().unwrap_or(&item.url))
    .bind(item.kind)
    .bind(&item.source)
    .bind(item.importance)
    .bind(&item.why)
    .bind(&item.summary)
    .bind(SqlJson(&item.tags))
    .bind(item.read_minutes)
    .bind(&item.image_url)
    .bind(added_by)
    .bind(expires_at)
    .bind(created_at.to_string())
    .bind(now.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected()
        == 1;
    if created && let Some(bytes) = thumbnail {
        add_thumbnail(&mut *conn, &id, bytes, now).await?;
    }
    if created {
        let page_summary = item.page_summary.as_deref();
        papers::queue(conn, &id, item.kind, &item.canonical_url, page_summary).await?;
    }
    Ok(created.then_some(id))
}

/// Adds an item to `list_id`, or returns the one already there with the same canonical URL.
/// The flag says whether it was created. A new item's missing fields are read from its page. The
/// error is the status to answer: reading takes seconds, in which `user_id` may lose the list.
async fn create_item(
    state: &AppState,
    list_id: &str,
    user_id: &str,
    mut item: Valid,
) -> anyhow::Result<std::result::Result<(Item, bool), StatusCode>> {
    if let Some(existing) = known(&state.db, list_id, &item.canonical_url).await? {
        return Ok(Ok((existing, false)));
    }
    let thumbnail = fill(state, &mut item).await;
    if let Err(status) = access(&state.db, list_id, user_id, Permission::Editor).await? {
        return Ok(Err(status));
    }
    let now = state.clock.now();
    let mut tx = db::write(&state.db).await?;
    let expires_at = expiry(&mut tx, list_id, item.importance, now).await?;
    let dates = (now, expires_at.as_deref());
    let by = Some(user_id);
    let created = insert(&mut tx, list_id, by, &item, thumbnail, dates, now).await?;
    let created = created.is_some();
    tx.commit().await?;
    let item = known(&state.db, list_id, &item.canonical_url).await?;
    let item = item.context("the item was just added")?;
    if created {
        state.paper_added.notify_one();
        tracing::info!(item = item.id, list = list_id, "item added");
    }
    Ok(Ok((item, created)))
}

/// When `user_id` visited before their current visit; None before their second.
async fn previous_visit(
    db: impl SqliteExecutor<'_>,
    user_id: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT previous_visit_at FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(db)
        .await
}

/// The items of `list_id`, or of all `user_id`'s lists, as they see them, filtered and sorted. Over
/// all lists with [`Per::Link`], a link is there once if one of its copies passes the filter: the
/// copy that comes first in the sort, so that the best one gives it its place.
// Loads the whole lists and filters and sorts them in memory; move the filters to
// SQL and page if lists reach thousands of items.
async fn items_for(
    conn: &mut SqliteConnection,
    user_id: &str,
    list_id: Option<&str>,
    per: Per,
    filter: &Filter,
    now: Timestamp,
) -> sqlx::Result<Vec<Found>> {
    // Whole seconds, like stored timestamps, so the text comparison holds.
    let since = filter
        .updated_since
        .map(|t| Timestamp::from_second(t.as_second()).expect("in range"));
    // Only the API asks for changes, and on one list.
    let expired = match (since, list_id) {
        (Some(since), Some(list_id)) => expired_since(&mut *conn, list_id, since, now).await?,
        _ => Vec::new(),
    };
    let breaks = Breaks::of(&mut *conn, user_id).await?;
    let resume = breaks.resume(now);
    let seen = previous_visit(&mut *conn, user_id).await?;
    let rows: Vec<ItemRow> = sqlx::query_as(select_rows!(
        "WHERE (?2 IS NULL OR items.list_id = ?2) AND (?3 IS NULL OR items.updated_at > ?3 \
         OR items.id IN (SELECT value FROM json_each(?4)) \
         OR EXISTS (SELECT 1 FROM statuses x WHERE x.item_id = items.id AND x.changed_at > ?3)) \
         ORDER BY items.created_at DESC, items.id DESC"
    ))
    .bind(user_id)
    .bind(list_id)
    .bind(since.map(|t| t.to_string()))
    .bind(SqlJson(expired))
    .fetch_all(&mut *conn)
    .await?;
    let mut found: Vec<Found> = rows
        .into_iter()
        .map(|mut row| {
            let adder = row.adder.take();
            let view = row.view(&breaks, now);
            Found {
                left: view.left(now),
                score: view.score(resume),
                view,
                adder,
            }
        })
        .collect();
    let links = per == Per::Link && list_id.is_none();
    if links {
        share(&mut found);
    }
    found.retain(|f| filter.keeps(f, seen.as_deref(), user_id, now));
    // Stable, so ties stay newest first.
    match filter.sort {
        Sort::Score => found.sort_by(|a, b| b.score.total_cmp(&a.score)),
        Sort::Importance => found.sort_by(|a, b| {
            let key = |f: &Found| (f.view.item.importance.weight(), f.score);
            key(b).partial_cmp(&key(a)).expect("finite")
        }),
        Sort::Date => {}
        // RFC 3339 in UTC to the second, so the text sorts by time; None sorts last.
        Sort::Archived => found.sort_by(|a, b| b.view.archived_at.cmp(&a.view.archived_at)),
        Sort::Expires => found.sort_by_key(|f| f.left.unwrap_or(SignedDuration::MAX)),
    }
    if links {
        found = merge(found);
    }
    if let Some(minutes) = filter.fits {
        fit(&mut found, minutes);
    }
    Ok(found)
}

/// Keeps what to read in `minutes`, in the order given: from the best score down, whatever fits
/// in the time left. Items without a length go.
fn fit(found: &mut Vec<Found>, minutes: i64) {
    let mut ranked: Vec<usize> = (0..found.len()).collect();
    ranked.sort_by(|&a, &b| {
        let (a, b) = (&found[a], &found[b]);
        let (x, y) = (&a.view.item, &b.view.item);
        let newest = || (&y.created_at, &y.id).cmp(&(&x.created_at, &x.id));
        b.score.total_cmp(&a.score).then_with(newest)
    });
    let mut left = minutes;
    let mut fits = vec![false; found.len()];
    for i in ranked {
        if let Some(m) = found[i].view.item.read_minutes.filter(|m| *m <= left) {
            left -= m;
            fits[i] = true;
        }
    }
    let mut fits = fits.into_iter();
    found.retain(|_| fits.next().expect("one for each"));
}

/// The items of `list_id` that expired for one of its members after `since`.
async fn expired_since(
    conn: &mut SqliteConnection,
    list_id: &str,
    since: Timestamp,
    now: Timestamp,
) -> sqlx::Result<Vec<String>> {
    let states = states(conn, list_id, None, now).await?;
    let expired = |s: &MemberState| {
        s.reason == Some(Reason::Expired) && s.deadline.is_some_and(|d| d > since)
    };
    let items = states.into_iter().filter(|(_, s)| s.iter().any(expired));
    Ok(items.map(|(id, _)| id).collect())
}

/// The filter of a search with known words, `is:unread` (my queue) for one, in no order.
fn search(q: &str) -> Filter {
    let query = ItemsQuery {
        q: q.into(),
        sort: Some(Sort::Date),
        ..ItemsQuery::default()
    };
    query.filter().expect("a known filter").0
}

/// Every item of `user_id`'s lists as they see it, archived and expired ones included, newest
/// first.
pub(crate) async fn all(
    db: &SqlitePool,
    user_id: &str,
    now: Timestamp,
) -> sqlx::Result<Vec<ItemView>> {
    let mut conn = db.acquire().await?;
    let items = items_for(&mut conn, user_id, None, Per::Item, &search(""), now).await?;
    Ok(items.into_iter().map(|f| f.view).collect())
}

/// The sidebar of `user_id`: their lists, each with its unread count, and the logo's pile. A link in
/// two lists counts in each, but once in the pile.
pub async fn nav(state: &AppState, user_id: &str, here: String) -> sqlx::Result<Nav> {
    let now = state.clock.now();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut links = HashSet::new();
    for found in items_for(
        &mut *state.db.acquire().await?,
        user_id,
        None,
        Per::Item,
        &search("is:unread"),
        now,
    )
    .await?
    {
        links.insert(found.view.item.canonical_url);
        *counts.entry(found.view.item.list_id).or_default() += 1;
    }
    let lists = my_lists(&state.db, user_id)
        .await?
        .into_iter()
        .map(|l| {
            let n = counts.get(&l.id).copied().unwrap_or(0);
            (l, n)
        })
        .collect();
    let away = Breaks::of(&state.db, user_id).await?.resume(now) > now;
    Ok(Nav {
        lists,
        books: books(links.len()),
        away,
        here,
    })
}

/// A tag on items in my lists, and on how many: a URL that several lists have counts once.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct TagCount {
    pub tag: String,
    pub count: i64,
}

/// Every tag on items in `user_id`'s lists, most used first.
async fn my_tags(db: &SqlitePool, user_id: &str) -> sqlx::Result<Vec<TagCount>> {
    sqlx::query_as(
        "SELECT j.value AS tag, COUNT(DISTINCT items.canonical_url) AS count FROM items \
         JOIN memberships m ON m.list_id = items.list_id AND m.user_id = ? \
         JOIN json_each(items.tags) j GROUP BY j.value ORDER BY count DESC, tag",
    )
    .bind(user_id)
    .fetch_all(db)
    .await
}

/// `s` encoded for a query string, or a path segment if it has no whitespace.
pub fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Browse on one filter: `/?q=key:value`, the value quoted if it has whitespace.
fn search_href(key: &str, value: &str) -> String {
    let q = if value.contains(char::is_whitespace) {
        format!("{key}:\"{value}\"")
    } else {
        format!("{key}:{value}")
    };
    format!("/?q={}", encode(&q))
}

/// The least a snooze has to add to a deadline. Under it, it is a second click or a retry, right
/// after the deadline was reset. A retried unarchive is still a snooze where those last longer than
/// the TTL.
const WORTH: SignedDuration = SignedDuration::from_hours(1);

/// Whether a snooze to `fresh` would push `deadline` enough to count.
fn worth(fresh: Option<Timestamp>, deadline: Option<Timestamp>) -> bool {
    fresh
        .zip(deadline)
        .is_some_and(|(fresh, deadline)| fresh.duration_since(deadline) >= WORTH)
}

/// Sets `user_id`'s status on `item` (spec §2.4), `reason` being Some for archived, as
/// [`wanted`] checks. Archiving keeps the deadline; unarchiving an archived item, or snoozing
/// an unread one, resets it to now + TTL, which [`effective`] counts from the return during a
/// reading break. A snooze uses the instance's snooze duration if set. Snoozes are counted; one
/// that would not push the deadline by [`WORTH`] changes nothing, as does archiving with the
/// reason it already has. `undo`, without a reason, takes back an archiving: the deadline it kept
/// holds, unless it has passed, and an unread item is not snoozed. Says whether anything changed.
/// The error is the translation key of a refusal: snoozing a must item. Reads, then writes: call
/// it in a [`db::write`], or two at once would both count.
async fn set_status(
    conn: &mut SqliteConnection,
    item: &Item,
    user_id: &str,
    reason: Option<Reason>,
    undo: bool,
    now: Timestamp,
) -> anyhow::Result<std::result::Result<bool, &'static str>> {
    let breaks = Breaks::of(&mut *conn, user_id).await?;
    /// With its deadline, and when that was set.
    type Stored = (Status, Option<Reason>, Option<String>, Option<String>);
    let row: Option<Stored> = sqlx::query_as(
        "SELECT status, reason, deadline, reset_at FROM statuses \
         WHERE item_id = ? AND user_id = ?",
    )
    .bind(&item.id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    let stored_deadline = row.as_ref().and_then(|r| r.2.clone());
    let (current, current_reason, current_deadline) = effective(
        item.importance,
        item.life(),
        row.map(|(status, reason, deadline, reset_at)| {
            let from = reset_at.as_ref().unwrap_or(&item.created_at);
            (status, reason, life(from, deadline.as_deref()))
        }),
        &breaks,
        now,
    );
    let snoozed = (reason, current) == (None, Status::Unread);
    // Kept with a kept deadline: the breaks since it was set still count.
    let mut reset_at = reason.is_none().then(|| now.to_string());
    let (status, deadline, archived_at) = match (reason, current) {
        (Some(_), _) if reason != current_reason => {
            (Status::Archived, stored_deadline, Some(now.to_string()))
        }
        (None, Status::Unread) if undo => return Ok(Ok(false)),
        (None, Status::Unread) if item.importance == Importance::Must => {
            return Ok(Err("error-snooze-must"));
        }
        (None, Status::Unread) => {
            let fresh = match Instance::load(&mut *conn).await?.snooze_days {
                Some(days) => Some(now + SignedDuration::from_hours(24 * days)),
                None => expiry(&mut *conn, &item.list_id, item.importance, now)
                    .await?
                    .as_deref()
                    .map(parse_time),
            };
            let pushed = fresh.map(|fresh| breaks.push_back(now, fresh));
            if !worth(pushed, current_deadline) {
                return Ok(Ok(false));
            }
            (Status::Unread, fresh.map(|d| d.to_string()), None)
        }
        (None, _) if undo && current_deadline.is_none_or(|d| d > now) => {
            reset_at = None;
            (Status::Unread, stored_deadline, None)
        }
        (None, _) => (
            Status::Unread,
            expiry(&mut *conn, &item.list_id, item.importance, now).await?,
            None,
        ),
        _ => return Ok(Ok(false)),
    };
    sqlx::query(
        "INSERT INTO statuses (item_id, user_id, status, reason, archived_at, deadline, \
         reset_at, snoozes, changed_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (item_id, user_id) DO UPDATE SET \
         status = excluded.status, reason = excluded.reason, \
         archived_at = excluded.archived_at, deadline = excluded.deadline, \
         reset_at = COALESCE(excluded.reset_at, reset_at), \
         snoozes = snoozes + excluded.snoozes, changed_at = excluded.changed_at",
    )
    .bind(&item.id)
    .bind(user_id)
    .bind(status)
    .bind(reason)
    .bind(archived_at)
    .bind(deadline)
    .bind(reset_at)
    .bind(snoozed)
    .bind(now.to_string())
    .execute(conn)
    .await?;
    tracing::debug!(item = item.id, ?status, ?reason, "status set");
    Ok(Ok(true))
}

/// The items with this canonical URL in `user_id`'s lists, as they see them, each with its list's
/// name, by name.
async fn copies(
    conn: &mut SqliteConnection,
    user_id: &str,
    canonical_url: &str,
    now: Timestamp,
) -> sqlx::Result<Vec<(ItemView, String)>> {
    let breaks = Breaks::of(&mut *conn, user_id).await?;
    let rows: Vec<ItemRow> = sqlx::query_as(select_rows!(
        "WHERE items.canonical_url = ?2 ORDER BY l.name, items.id"
    ))
    .bind(user_id)
    .bind(canonical_url)
    .fetch_all(conn)
    .await?;
    let copies = rows.into_iter().map(|mut row| {
        let list = std::mem::take(&mut row.list_name);
        (row.view(&breaks, now), list)
    });
    Ok(copies.collect())
}

/// [`set_status`] on `item` and on its copies in `user_id`'s other lists, so that a link is answered
/// once. Archiving and snoozing take along the copies still in my queue: one archived before keeps
/// its reason and date. Unarchiving, or `undo`, takes those archived with the item, by the same
/// click, or for an expired item those expired as well. Gives the ids of what changed. A refusal is about `item`:
/// a must copy ignores a snooze.
async fn answer(
    conn: &mut SqliteConnection,
    item: &Item,
    user_id: &str,
    reason: Option<Reason>,
    undo: bool,
    now: Timestamp,
) -> anyhow::Result<std::result::Result<Vec<String>, &'static str>> {
    let copies = copies(&mut *conn, user_id, &item.canonical_url, now).await?;
    let mut changed = Vec::new();
    // None if I just lost its list.
    let Some((asked, _)) = copies.iter().find(|(v, _)| v.item.id == item.id) else {
        return Ok(Ok(changed));
    };
    for (copy, _) in &copies {
        let itself = copy.item.id == item.id;
        let along = match (reason, asked.reason) {
            (None, Some(Reason::Expired)) => copy.reason == asked.reason,
            (None, Some(_)) => {
                (copy.reason, &copy.archived_at) == (asked.reason, &asked.archived_at)
            }
            _ => copy.status == Status::Unread,
        };
        if !itself && !along {
            continue;
        }
        match set_status(&mut *conn, &copy.item, user_id, reason, undo, now).await? {
            Ok(true) => changed.push(copy.item.id.clone()),
            Err(key) if itself => return Ok(Err(key)),
            _ => {}
        }
    }
    Ok(Ok(changed))
}

/// Applies `user_id`'s `patch` to `item` and stores it. The error is the status to answer and
/// the translation key of what was refused.
async fn update_item(
    state: &AppState,
    user_id: &str,
    mut item: Item,
    patch: ItemPatch,
) -> anyhow::Result<std::result::Result<Item, (StatusCode, &'static str)>> {
    let now = state.clock.now();
    let from = item.list_id.clone();
    let was_video = is_video(item.kind, &item.canonical_url);
    let was_paper = item.kind == ItemType::Paper;
    let checked = (|| {
        if let Some(t) = patch.title {
            item.title = title(Some(t))?.ok_or("error-title")?;
        }
        if let Some(tags_) = patch.tags {
            item.tags = tags(tags_)?;
        }
        if let Some(s) = patch.summary {
            item.summary = text(Some(s), 5000)?;
        }
        if let Some(w) = patch.why {
            item.why = text(Some(w), 500)?;
        }
        if let Some(s) = patch.source {
            item.source = text(Some(s), 200)?;
        }
        if let Some(k) = patch.kind {
            item.kind = k;
        }
        if let Some(m) = patch.read_minutes {
            item.read_minutes = read_minutes(m)?;
        } else if !was_video && is_video(item.kind, &item.canonical_url) {
            // Most likely counted from the page's words.
            item.read_minutes = None;
        }
        Ok(())
    })();
    if let Err(key) = checked {
        return Ok(Err((StatusCode::UNPROCESSABLE_ENTITY, key)));
    }
    if let Some(target) = patch.list_id.filter(|t| *t != item.list_id) {
        match access(&state.db, &target, user_id, Permission::Editor).await? {
            Ok(_) => item.list_id = target,
            Err(StatusCode::FORBIDDEN) => {
                return Ok(Err((StatusCode::FORBIDDEN, "error-move-forbidden")));
            }
            // Not a member: the list does not exist for them.
            Err(_) => return Ok(Err((StatusCode::UNPROCESSABLE_ENTITY, "error-list"))),
        }
    }
    if let Some(importance) = patch.importance.filter(|i| *i != item.importance) {
        let created = item.created_at.parse()?;
        item.expires_at = expiry(
            &mut *state.db.acquire().await?,
            &item.list_id,
            importance,
            created,
        )
        .await?;
        item.importance = importance;
    }
    item.updated_at = now.to_string();
    let mut tx = db::write(&state.db).await?;
    let updated = sqlx::query(
        "UPDATE items SET list_id = ?, title = ?, type = ?, source = ?, importance = ?, why = ?, \
         summary = ?, tags = ?, read_minutes = ?, expires_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&item.list_id)
    .bind(&item.title)
    .bind(item.kind)
    .bind(&item.source)
    .bind(item.importance)
    .bind(&item.why)
    .bind(&item.summary)
    .bind(SqlJson(&item.tags))
    .bind(item.read_minutes)
    .bind(&item.expires_at)
    .bind(&item.updated_at)
    .bind(&item.id)
    .execute(&mut *tx)
    .await;
    match updated {
        // The target list already holds the canonical URL.
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Ok(Err((StatusCode::CONFLICT, "error-move-conflict")));
        }
        r => r?,
    };
    if item.kind != ItemType::Paper {
        papers::forget(&mut tx, &item.id).await?;
    } else if !was_paper {
        papers::queue(&mut tx, &item.id, item.kind, &item.canonical_url, None).await?;
    }
    tx.commit().await?;
    state.paper_added.notify_one();
    if item.list_id == from {
        tracing::info!(item = item.id, list = from, "item edited");
    } else {
        tracing::info!(item = item.id, from, to = item.list_id, "item moved");
    }
    Ok(Ok(item))
}

/// Stores the item's thumbnail, unless it has one.
async fn add_thumbnail(
    conn: &mut SqliteConnection,
    item_id: &str,
    bytes: Vec<u8>,
    now: Timestamp,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO thumbnails (item_id, mime, bytes, created_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT (item_id) DO NOTHING",
    )
    .bind(item_id)
    .bind("image/jpeg")
    .bind(bytes)
    .bind(now.to_string())
    .execute(conn)
    .await?;
    Ok(())
}

/// How a refresh went.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct Refreshed {
    /// The fields filled in: `title`, `type`, `source`, `summary`, `read_minutes`, `image_url`,
    /// `thumbnail`, and `paper` if its details changed.
    pub filled: Vec<&'static str>,
    /// What could not be read: `page`, `image`, `paper`.
    pub failed: Vec<&'static str>,
}

/// Reads the page of `item` again for the fields it lacks: those empty, the title if it is still
/// the URL, and the thumbnail. Nothing is fetched when none is missing. A paper is looked up again
/// in any case, first: its abstract is a better summary than its page's. The error is the status to
/// answer: reading takes seconds, in which `user_id` may lose the item.
async fn refresh_item(
    state: &AppState,
    user_id: &str,
    mut item: Item,
) -> anyhow::Result<std::result::Result<Refreshed, StatusCode>> {
    let mut done = Refreshed::default();
    if let Some(mut before) = papers::of(&state.db, &item).await? {
        if !papers::refresh(state, &item).await? {
            done.failed.push("paper");
        }
        let Some((now, _)) = item_for(&state.db, &item.id, user_id).await? else {
            return Ok(Err(StatusCode::NOT_FOUND));
        };
        if let Some(after) = papers::of(&state.db, &now).await? {
            before.looked_up_at.clone_from(&after.looked_up_at);
            if after.state == PaperState::Found && after != before {
                done.filled.push("paper");
            }
        }
        if item.summary.is_none() && now.summary.is_some() {
            done.filled.push("summary");
        }
        item = now;
    }
    let looked_up = done.filled.len();
    let mut page = Meta::default();
    let missing = item.title == item.url
        || item.source.is_none()
        || item.summary.is_none()
        || item.read_minutes.is_none()
        || item.image_url.is_none();
    if missing {
        match state.fetcher.metadata(&item.url).await {
            Some(read) => page = read,
            None => done.failed.push("page"),
        }
    }
    let mut thumbnail = None;
    if !item.thumbnail
        && let Some(url) = item.image_url.as_ref().or(page.image_url.as_ref())
    {
        thumbnail = state.fetcher.thumbnail(url).await;
        if thumbnail.is_none() {
            done.failed.push("image");
        }
    }
    // As it is now: what someone else filled in meanwhile stays.
    let Some((item, member)) = item_for(&state.db, &item.id, user_id).await? else {
        return Ok(Err(StatusCode::NOT_FOUND));
    };
    if member.permission < Permission::Editor {
        return Ok(Err(StatusCode::FORBIDDEN));
    }
    // A time already there may be a count of words, which a video would show as its length.
    let kind = match item.read_minutes {
        None => page_kind(&page, item.kind),
        Some(_) => item.kind,
    };
    let minutes = page_minutes(&page, kind, &item.canonical_url);
    let title = page.title.filter(|t| *t != item.url);
    for (field, fills) in [
        ("title", item.title == item.url && title.is_some()),
        ("type", kind != item.kind),
        ("source", item.source.is_none() && page.source.is_some()),
        ("summary", item.summary.is_none() && page.summary.is_some()),
        (
            "read_minutes",
            item.read_minutes.is_none() && minutes.is_some(),
        ),
        (
            "image_url",
            item.image_url.is_none() && page.image_url.is_some(),
        ),
        ("thumbnail", !item.thumbnail && thumbnail.is_some()),
    ] {
        if fills {
            done.filled.push(field);
        }
    }
    if done.filled.len() == looked_up {
        return Ok(Ok(done));
    }
    let now = state.clock.now();
    if let Some(bytes) = thumbnail {
        add_thumbnail(&mut *state.db.acquire().await?, &item.id, bytes, now).await?;
    }
    // Each column checks again that it is still empty.
    sqlx::query(
        "UPDATE items SET title = CASE WHEN title = url THEN COALESCE(?, title) ELSE title END, \
         type = CASE WHEN type = ? AND read_minutes IS NULL THEN ? ELSE type END, \
         source = COALESCE(source, ?), summary = COALESCE(summary, ?), \
         read_minutes = COALESCE(read_minutes, ?), image_url = COALESCE(image_url, ?), \
         updated_at = ? WHERE id = ?",
    )
    .bind(title)
    .bind(item.kind)
    .bind(kind)
    .bind(page.source)
    .bind(page.summary)
    .bind(minutes)
    .bind(page.image_url)
    .bind(now.to_string())
    .bind(&item.id)
    .execute(&state.db)
    .await?;
    tracing::info!(item = item.id, filled = ?done.filled, "item refreshed");
    Ok(Ok(done))
}

async fn delete_item(db: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM items WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    tracing::info!(item = id, "item deleted");
    Ok(())
}

/// One member's status, favourite and note on an item.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MemberState {
    pub user_id: String,
    /// Their display name.
    pub name: String,
    pub status: Status,
    /// Why they archived it (`read`, `not_interesting`), or `expired`; null unless archived.
    pub reason: Option<Reason>,
    pub favourite: bool,
    pub note: Option<String>,
    /// Not told to the others: it would show their breaks and snoozes.
    #[serde(skip)]
    deadline: Option<Timestamp>,
    /// When they archived it, or its deadline if it expired; None unless archived.
    #[serde(skip)]
    pub(crate) archived_at: Option<Timestamp>,
}

/// A member's status row on an item, or its absence, with what [`effective`] needs.
#[derive(sqlx::FromRow)]
struct StateRow {
    item_id: String,
    importance: Importance,
    created_at: String,
    expires_at: Option<String>,
    user_id: String,
    name: String,
    status: Option<Status>,
    reason: Option<Reason>,
    deadline: Option<String>,
    reset_at: String,
    archived_at: Option<String>,
    favourite: bool,
    note: Option<String>,
}

/// Every member's state on the items of `list_id`, or only on item `only`, by item id.
/// Members are ordered by name.
// Reads every member's state on the whole list; narrow to the items asked for if
// lists reach thousands of items.
pub(crate) async fn states(
    conn: &mut SqliteConnection,
    list_id: &str,
    only: Option<&str>,
    now: Timestamp,
) -> sqlx::Result<HashMap<String, Vec<MemberState>>> {
    let rows: Vec<StateRow> = sqlx::query_as(
        "SELECT items.id AS item_id, items.importance, items.created_at, items.expires_at, \
         m.user_id, u.display_name AS name, s.status, s.reason, s.deadline, \
         COALESCE(s.reset_at, items.created_at) AS reset_at, s.archived_at, \
         COALESCE(s.favourite, 0) AS favourite, s.note FROM items \
         JOIN memberships m ON m.list_id = items.list_id JOIN users u ON u.id = m.user_id \
         LEFT JOIN statuses s ON s.item_id = items.id AND s.user_id = m.user_id \
         WHERE items.list_id = ?1 AND (?2 IS NULL OR items.id = ?2) \
         ORDER BY u.display_name, m.user_id",
    )
    .bind(list_id)
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let breaks = Breaks::of_members(conn, list_id).await?;
    let none = Breaks::default();
    let mut states: HashMap<String, Vec<MemberState>> = HashMap::new();
    for r in rows {
        let own = life(&r.reset_at, r.deadline.as_deref());
        let row = r.status.map(|s| (s, r.reason, own));
        let item = life(&r.created_at, r.expires_at.as_deref());
        let theirs = breaks.get(&r.user_id).unwrap_or(&none);
        let (status, reason, deadline) = effective(r.importance, item, row, theirs, now);
        states.entry(r.item_id).or_default().push(MemberState {
            user_id: r.user_id,
            name: r.name,
            status,
            reason,
            favourite: r.favourite,
            note: r.note,
            deadline,
            archived_at: match reason {
                Some(Reason::Expired) => deadline,
                Some(_) => r.archived_at.as_deref().map(parse_time),
                None => None,
            },
        });
    }
    Ok(states)
}

/// Stars or unstars `item_id` for `user_id`. An unchanged value changes nothing.
async fn set_favourite(
    db: impl SqliteExecutor<'_>,
    item_id: &str,
    user_id: &str,
    favourite: bool,
    now: Timestamp,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO statuses (item_id, user_id, status, favourite, changed_at) \
         VALUES (?, ?, 'unread', ?, ?) ON CONFLICT (item_id, user_id) DO UPDATE SET \
         favourite = excluded.favourite, changed_at = excluded.changed_at \
         WHERE statuses.favourite IS NOT excluded.favourite",
    )
    .bind(item_id)
    .bind(user_id)
    .bind(favourite)
    .bind(now.to_string())
    .execute(db)
    .await?;
    tracing::debug!(item = item_id, favourite, "favourite set");
    Ok(())
}

/// Sets or clears (None) `user_id`'s note on `item_id`. An unchanged note changes nothing.
async fn set_note(
    db: impl SqliteExecutor<'_>,
    item_id: &str,
    user_id: &str,
    note: Option<String>,
    now: Timestamp,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO statuses (item_id, user_id, status, note, changed_at) \
         SELECT ?1, ?2, 'unread', ?3, ?4 WHERE ?3 IS NOT NULL \
         OR EXISTS (SELECT 1 FROM statuses WHERE item_id = ?1 AND user_id = ?2) \
         ON CONFLICT (item_id, user_id) DO UPDATE SET \
         note = excluded.note, changed_at = excluded.changed_at \
         WHERE statuses.note IS NOT excluded.note",
    )
    .bind(item_id)
    .bind(user_id)
    .bind(note)
    .bind(now.to_string())
    .execute(db)
    .await?;
    tracing::debug!(item = item_id, "note set");
    Ok(())
}

/// A note as members write it: trimmed, empty clears it. The error is the translation key.
pub(crate) fn note(note: String) -> std::result::Result<Option<String>, &'static str> {
    // A form sends its line breaks as CRLF, htmx and the API as LF: one text, one length.
    text(Some(note.replace("\r\n", "\n")), 2000)
}

pub fn api_error(status: StatusCode, key: &str) -> Response {
    let body = ApiError {
        error: Lang::En.t(key),
    };
    (status, Json(body)).into_response()
}

/// A list's items with my status, searched with `q`, ranked by score, importance, date added,
/// date archived or what expires first.
/// With `include=states`, each also has every member's status, favourite and note.
#[utoipa::path(get, path = "/api/v1/lists/{id}/items", tag = "items",
    params(("id" = String, Path, description = "List id"), ItemsQuery),
    responses(
        (status = OK, body = Vec<ItemDetail>, description = "`states` only with `include=states`",
            headers(("x-as-of" = String, description = "Pass it as the next `updated_since` to get what changed after this response"))),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Unknown filter in `q`, or invalid `updated_since` or `include`", body = ApiError),
    ))]
pub async fn list_items(
    State(state): State<AppState>,
    user: User,
    Path(list_id): Path<String>,
    Query(query): Query<ItemsQuery>,
) -> Result {
    if let Err(status) = access(&state.db, &list_id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    let filter = match query.filter() {
        Ok((f, unknown)) if unknown.is_empty() => f,
        Ok((_, unknown)) => {
            let error = format!("{} {}", Lang::En.t("error-search"), unknown.join(" "));
            let body = Json(ApiError { error });
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, body).into_response());
        }
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    let now = state.clock.now();
    // Times are whole seconds: one second back, so a change later in this same second is
    // repeated next time rather than missed.
    let as_of = [(
        AS_OF_HEADER,
        (now - SignedDuration::from_secs(1)).to_string(),
    )];
    let items = items_for(
        &mut *state.db.acquire().await?,
        &user.id,
        Some(&list_id),
        Per::Item,
        &filter,
        now,
    )
    .await?
    .into_iter()
    .map(|f| f.view);
    if !filter.states {
        return Ok((as_of, Json(items.collect::<Vec<_>>())).into_response());
    }
    let mut states = states(&mut *state.db.acquire().await?, &list_id, None, now).await?;
    let items: Vec<ItemDetail> = items
        .map(|view| ItemDetail {
            states: states.remove(&view.item.id).unwrap_or_default(),
            view,
            paper: None,
        })
        .collect();
    Ok((as_of, Json(items)).into_response())
}

/// Add an item. A URL already in the list (same canonical URL) gives back the existing item,
/// unchanged, with every member's status, favourite and note.
#[utoipa::path(post, path = "/api/v1/lists/{id}/items", tag = "items",
    params(("id" = String, Path, description = "List id")),
    request_body = NewItem,
    responses(
        (status = CREATED, body = Item, description = "Added"),
        (status = OK, body = ItemDetail, description = "Already in the list, unchanged, with every member's status, favourite and note"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "No write permission, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
    ))]
pub async fn add_item(
    State(state): State<AppState>,
    user: User,
    Path(list_id): Path<String>,
    headers: HeaderMap,
    Json(new): Json<NewItem>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &list_id, &user.id, Permission::Editor).await? {
        return Ok(status.into_response());
    }
    let valid = match validate(new) {
        Ok(v) => v,
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    let (item, created) = match create_item(&state, &list_id, &user.id, valid).await? {
        Ok(done) => done,
        Err(status) => return Ok(status.into_response()),
    };
    if created {
        return Ok((StatusCode::CREATED, Json(item)).into_response());
    }
    let detail = detail(&state.db, &item, &user.id, state.clock.now()).await?;
    Ok(Json(detail).into_response())
}

/// An item with my status, and every member's status, favourite and note.
#[derive(Debug, Serialize, ToSchema)]
pub struct ItemDetail {
    #[serde(flatten)]
    pub view: ItemView,
    /// Every member's, by name.
    pub states: Vec<MemberState>,
    /// What OpenAlex says of it: authors, where it was published, whether it was retracted, its BibTeX
    /// entry. Only for an item of type `paper` read alone, not in a list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paper: Option<Paper>,
}

/// One item, with my status, every member's status, favourite and note, and a paper's details.
#[utoipa::path(get, path = "/api/v1/items/{id}", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    responses(
        (status = OK, body = ItemDetail),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
    ))]
pub async fn get_item(State(state): State<AppState>, user: User, Path(id): Path<String>) -> Result {
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let detail = detail(&state.db, &item, &user.id, state.clock.now()).await?;
    Ok(Json(detail).into_response())
}

/// The item's thumbnail, a small JPEG made by the server from its `image_url`. It never
/// changes, so it is cached for a year.
#[utoipa::path(get, path = "/api/v1/items/{id}/thumbnail", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    responses(
        (status = OK, description = "The image", content_type = "image/jpeg", body = Vec<u8>),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such item or no thumbnail, or not a member of its list"),
    ))]
pub async fn get_thumbnail(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> Result {
    if item_for(&state.db, &id, &user.id).await?.is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let thumbnail: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT mime, bytes FROM thumbnails WHERE item_id = ?")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    Ok(match thumbnail {
        Some((mime, bytes)) => (
            [
                (header::CONTENT_TYPE, mime),
                (
                    header::CACHE_CONTROL,
                    "private, max-age=31536000, immutable".to_owned(),
                ),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

/// `item` as `user_id` sees it, with every member's status, favourite and note.
async fn detail(
    db: &SqlitePool,
    item: &Item,
    user_id: &str,
    now: Timestamp,
) -> sqlx::Result<ItemDetail> {
    let states = states(
        &mut *db.acquire().await?,
        &item.list_id,
        Some(&item.id),
        now,
    )
    .await?
    .remove(&item.id)
    .unwrap_or_default();
    let view = view(db, &item.id, user_id, now).await?;
    let paper = papers::of(db, item).await?;
    Ok(ItemDetail {
        view,
        states,
        paper,
    })
}

/// `{"favourite": true}` to star an item for me, `false` to unstar it.
#[derive(Debug, Deserialize, ToSchema)]
pub struct FavouriteChange {
    pub favourite: bool,
}

/// Star or unstar an item for me, whatever its status. Every member sees it. Only this item: the web
/// pages do it in each of my lists that has the URL.
#[utoipa::path(put, path = "/api/v1/items/{id}/favourite", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    request_body = FavouriteChange,
    responses(
        (status = OK, body = ItemView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
    ))]
pub async fn put_favourite(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(change): Json<FavouriteChange>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let now = state.clock.now();
    set_favourite(&state.db, &item.id, &user.id, change.favourite, now).await?;
    Ok(Json(view(&state.db, &item.id, &user.id, now).await?).into_response())
}

/// My note on an item.
#[derive(Debug, Serialize, Deserialize, ToSchema, JsonSchema)]
pub struct NoteChange {
    /// Plain text, up to 2000 characters; empty clears it.
    pub note: String,
}

/// Set or clear my note on an item. Every member sees it, the list's curators included.
#[utoipa::path(put, path = "/api/v1/items/{id}/note", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    request_body = NoteChange,
    responses(
        (status = OK, body = ItemView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
        (status = UNPROCESSABLE_ENTITY, description = "Note too long", body = ApiError),
    ))]
pub async fn put_note(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(change): Json<NoteChange>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let note = match note(change.note) {
        Ok(n) => n,
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    let now = state.clock.now();
    set_note(&state.db, &item.id, &user.id, note, now).await?;
    Ok(Json(view(&state.db, &item.id, &user.id, now).await?).into_response())
}

/// A new status for me on an item: `{"status": "archived", "reason": "read"}` (or
/// `"not_interesting"`), or `{"status": "unread"}` to unarchive or snooze.
#[derive(Debug, Deserialize, ToSchema)]
pub struct StatusChange {
    pub status: Status,
    /// `read` or `not_interesting`, only with `archived`.
    pub reason: Option<Reason>,
}

/// Set my status on an item. Archiving takes it out of my queue; `unread` puts an archived item
/// back (unarchive), or keeps an unread one (snooze), with a fresh deadline. A snooze that would
/// push the deadline by less than an hour changes nothing. Must items have no deadline: snoozing
/// one is refused. Only this item changes: the web pages do it in each of my lists that has the URL.
#[utoipa::path(put, path = "/api/v1/items/{id}/status", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    request_body = StatusChange,
    responses(
        (status = OK, body = ItemView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid status, or snooze on a must item",
            body = ApiError),
    ))]
pub async fn put_status(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(change): Json<StatusChange>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let reason = match wanted(change.status, change.reason) {
        Ok(r) => r,
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    let now = state.clock.now();
    let mut tx = db::write(&state.db).await?;
    if let Err(key) = set_status(&mut tx, &item, &user.id, reason, false, now).await? {
        return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key));
    }
    tx.commit().await?;
    let view = view(&state.db, &item.id, &user.id, now).await?;
    Ok(Json(view).into_response())
}

/// Edit an item's title, importance, tags, summary, why, type or source, or move it to
/// another list.
#[utoipa::path(patch, path = "/api/v1/items/{id}", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    request_body = ItemPatch,
    responses(
        (status = OK, body = ItemView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "No write permission on either list, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
        (status = CONFLICT, description = "The target list already holds this URL", body = ApiError),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value, or no such target list", body = ApiError),
    ))]
pub async fn patch_item(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(patch): Json<ItemPatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    Ok(match update_item(&state, &user.id, item, patch).await? {
        Ok(item) => {
            let now = state.clock.now();
            Json(view(&state.db, &item.id, &user.id, now).await?).into_response()
        }
        Err((status, key)) => api_error(status, key),
    })
}

/// An item after a refresh, with my status, and how it went.
#[derive(Debug, Serialize, ToSchema)]
pub struct RefreshedItem {
    #[serde(flatten)]
    pub item: ItemView,
    #[serde(flatten)]
    pub refreshed: Refreshed,
}

/// Read an item's web page again to fill in what is missing: empty source, summary, length and
/// image, the thumbnail, and the title if it is still the URL. Nothing is overwritten, but for
/// the type of an item without a length: `other` or `rss` becomes `video` if the page is one. The
/// page is not read when nothing is missing. An item of type `paper` is also looked up again on
/// OpenAlex, in any case. A page, image or paper that cannot be read is named in `failed`, with a
/// 200.
#[utoipa::path(post, path = "/api/v1/items/{id}/refresh", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    responses(
        (status = OK, body = RefreshedItem),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "No write permission, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
    ))]
pub async fn post_refresh(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let refreshed = match refresh_item(&state, &user.id, item).await? {
        Ok(refreshed) => refreshed,
        Err(status) => return Ok(status.into_response()),
    };
    let item = view(&state.db, &id, &user.id, state.clock.now()).await?;
    Ok(Json(RefreshedItem { item, refreshed }).into_response())
}

/// Delete an item for good.
#[utoipa::path(delete, path = "/api/v1/items/{id}", tag = "items",
    params(("id" = String, Path, description = "Item id")),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "No delete permission, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such item, or not a member of its list"),
    ))]
pub async fn remove_item(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    delete_item(&state.db, &item.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The add and edit forms. Every field is text, as browsers send it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ItemForm {
    csrf: String,
    /// The list to add to, or to move to.
    list_id: String,
    /// Where to go back to after adding.
    back: String,
    /// Sent from the quick-add page, which shows any error.
    quick: bool,
    url: String,
    title: String,
    #[serde(rename = "type")]
    kind: ItemType,
    source: String,
    importance: Importance,
    why: String,
    summary: String,
    tags: String,
    read_minutes: String,
}

impl ItemForm {
    fn from_item(item: &Item) -> Self {
        ItemForm {
            list_id: item.list_id.clone(),
            url: item.url.clone(),
            title: item.title.clone(),
            kind: item.kind,
            source: item.source.clone().unwrap_or_default(),
            importance: item.importance,
            why: item.why.clone().unwrap_or_default(),
            summary: item.summary.clone().unwrap_or_default(),
            tags: item.tags.join(", "),
            read_minutes: item.read_minutes.map(|m| m.to_string()).unwrap_or_default(),
            ..ItemForm::default()
        }
    }

    fn split_tags(&self) -> Vec<String> {
        self.tags.split([',', '\n']).map(str::to_owned).collect()
    }

    /// The title on one line: its field wraps, so a browser without the script sends newlines.
    fn title(&self) -> String {
        self.title.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn minutes(&self) -> std::result::Result<Option<i64>, &'static str> {
        match self.read_minutes.trim() {
            "" => Ok(None),
            m => m.parse().map(Some).map_err(|_| "error-read-minutes"),
        }
    }

    fn new_item(&self) -> std::result::Result<NewItem, &'static str> {
        Ok(NewItem {
            url: self.url.clone(),
            title: Some(self.title()),
            kind: Some(self.kind),
            source: Some(self.source.clone()),
            importance: Some(self.importance),
            why: Some(self.why.clone()),
            summary: Some(self.summary.clone()),
            tags: Some(self.split_tags()),
            read_minutes: self.minutes()?,
            image_url: None,
        })
    }

    fn patch(&self) -> std::result::Result<ItemPatch, &'static str> {
        Ok(ItemPatch {
            list_id: Some(self.list_id.clone()).filter(|l| !l.is_empty()),
            title: Some(self.title()),
            importance: Some(self.importance),
            tags: Some(self.split_tags()),
            summary: Some(self.summary.clone()),
            why: Some(self.why.clone()),
            kind: Some(self.kind),
            source: Some(self.source.clone()),
            read_minutes: Some(self.minutes()?),
        })
    }
}

/// One item in the queue or in Browse, with its text ready to show.
struct Card {
    item: Item,
    /// Mine.
    status: Status,
    reason: Option<Reason>,
    /// Source, reading time or a video's length, and lists.
    meta: String,
    /// The time left, short ("3 d") and long ("expires in 3 days"), while it can expire.
    countdown: Option<(String, String)>,
    /// Snoozing would push my deadline by [`WORTH`] or more. Snooze is offered.
    snooze: bool,
    /// And the deadline is within [`SOON`]: the card says so and offers Snooze.
    soon: bool,
    /// "snoozed 4 times", while unread, from [`OFTEN`].
    snoozed: Option<String>,
    /// Added by someone else since my last visit.
    new: bool,
    /// Mine.
    favourite: bool,
    note: Option<String>,
    /// Each tag with its Browse link.
    tags: Vec<(String, String)>,
    /// The summary's start, to help pick.
    excerpt: Option<String>,
}

/// The time left as a countdown: rounded hours under a day (at least 1), else rounded days.
/// The short ("3 d") and long ("expires in 3 days") translation keys, and the number.
fn countdown(left: SignedDuration) -> (&'static str, &'static str, i64) {
    let hours = left.as_secs_f64() / 3600.0;
    if hours < 23.5 {
        (
            "countdown-hours",
            "expires-in-hours",
            (hours.round() as i64).max(1),
        )
    } else {
        (
            "countdown-days",
            "expires-in",
            (hours / 24.0).round() as i64,
        )
    }
}

/// How close a deadline is for a card to show it.
const SOON: SignedDuration = SignedDuration::from_hours(3 * 24);

/// How many snoozes it takes for an item to say so.
const OFTEN: i64 = 3;

/// What a card shows of a summary.
const EXCERPT: usize = 140;

impl Card {
    /// `left` is the time left ([`Found`]); `lists` names the lists, when cards from several are
    /// mixed, or the others that have the link; `new` is as in [`is_new`]; `resume` is when my
    /// times to live run again ([`Breaks::resume`]).
    fn new(
        view: ItemView,
        left: Option<SignedDuration>,
        lists: Option<String>,
        new: bool,
        ctx: &Ctx,
        now: Timestamp,
        resume: Timestamp,
    ) -> Self {
        let lang = ctx.lang;
        let ItemView {
            item,
            status,
            reason,
            favourite,
            note,
            snoozes,
            ..
        } = view;
        let mut meta: Vec<String> = item.source.iter().cloned().collect();
        if let Some(m) = item.read_minutes {
            let key = match is_video(item.kind, &item.canonical_url) {
                true => "video-minutes",
                false => "read-minutes",
            };
            meta.push(lang.t_n(key, m));
        }
        // Last, as they can be long and a row of the dense list cuts the end.
        meta.extend(lists);
        let gives = match ctx.instance.snooze_days {
            Some(days) => Some(SignedDuration::from_hours(24 * days)),
            None => item.ttl(),
        };
        // Without a snooze duration, the item's own TTL, not its list's current one; they differ only after a
        // list TTL change, then Snooze may give a little more or less than shown.
        let snooze = worth(
            gives.map(|gives| resume + gives),
            left.map(|left| now + left),
        );
        let soon = snooze && left.is_some_and(|left| left <= SOON);
        let snoozed = (status == Status::Unread && snoozes >= OFTEN)
            .then(|| lang.t_n("item-snoozed", snoozes));
        let countdown = left.map(|left| {
            let (short, long, n) = countdown(left);
            (lang.t_n(short, n), lang.t_n(long, n))
        });
        let tags = item
            .tags
            .iter()
            .map(|t| (t.clone(), search_href("tag", t)))
            .collect();
        let excerpt = item.summary.clone().map(|s| {
            let short = crate::fetch::cut(s.clone(), EXCERPT);
            if short.len() < s.len() {
                // On a word boundary, unless the cut already is one.
                let whole = s[short.len()..].starts_with(char::is_whitespace);
                let words = short.rsplit_once(' ').filter(|_| !whole);
                format!("{}…", words.map_or(short.as_str(), |(words, _)| words))
            } else {
                s
            }
        });
        Card {
            // The dots stay at the end of a line when it wraps.
            meta: meta.join("\u{a0}· "),
            tags,
            excerpt,
            countdown,
            snooze,
            soon,
            snoozed,
            new,
            status,
            reason,
            favourite,
            note,
            item,
        }
    }
}

/// The search of Last call: what of my queue expires within [`SOON`].
pub const LAST_CALL: &str = "expires:<3d";

/// What a search on `/` is, by its words: Unread, Favourites, Archive and Last call are the search
/// of their filter alone, with or without `fits:`; anything else is Browse. It names the page and
/// picks its default sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Unread,
    Favourites,
    Archive,
    LastCall,
    Browse,
}

impl Page {
    pub(crate) fn of(q: &str) -> Page {
        match search::without_fits(q).as_str() {
            "is:unread" => Page::Unread,
            "is:fav" => Page::Favourites,
            "is:archived" => Page::Archive,
            LAST_CALL => Page::LastCall,
            _ => Page::Browse,
        }
    }

    fn sort(self) -> Sort {
        match self {
            Page::Unread | Page::Browse => Sort::Score,
            Page::Favourites => Sort::Date,
            Page::Archive => Sort::Archived,
            Page::LastCall => Sort::Expires,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Unread => "home-title",
            Page::Favourites => "favourites-title",
            Page::Archive => "archive-title",
            Page::LastCall => "last-call-title",
            Page::Browse => "browse-title",
        }
    }
}

/// The query string of `/`.
#[derive(Debug, Default, Deserialize)]
pub struct PageQuery {
    /// The search box; `is:unread`, my queue, when absent.
    q: Option<String>,
    sort: Option<Sort>,
    /// One list's id; all my lists when empty.
    #[serde(default)]
    list: String,
    /// Opens the add form, from the welcome's button.
    #[serde(default)]
    add: bool,
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage {
    ctx: Ctx,
    page: Page,
    /// The page's name: the list's for the queue of one list, else the search's.
    heading: String,
    query: PageQuery,
    /// What the box searches.
    q: String,
    sort: Sort,
    /// Unknown filters in the box, ignored.
    unknown: Vec<String>,
    /// All my lists, for the list select.
    lists: Vec<ListView>,
    cards: Vec<Card>,
    /// On Last call, whether a card offers Snooze.
    snooze_all: bool,
    /// Where the card buttons come back to.
    back: String,
    /// The lists I can add to, the one picked in the add form first.
    writable: Vec<ListView>,
    /// Whether Add an item works here, else it is shown greyed.
    can_add: bool,
    form: ItemForm,
    error: Option<&'static str>,
    /// My queue is empty and none of my lists has ever had an item.
    welcome: bool,
    /// Its parts, each with where it leads, if anywhere. On Unread: "N unread", "N expire
    /// soon", which leads to Last call, and "N read this week". On Last call, the second alone. With
    /// `fits:`, on any page: "N of N min", and how many items have no length. On both pages, "On a
    /// break until 2027-01-11" while I am, which leads to Settings.
    summary: Vec<(String, Option<String>)>,
    /// With `fits:`, the same search without it.
    no_limit: Option<String>,
    /// In Pick for me, on my queue or with `fits:`: each of [`TIMES`], the same search in that
    /// time, and whether it is the one picked.
    times: Vec<(i64, String, bool)>,
    /// One at a time on this search, if it finds something unread.
    one: Option<String>,
    /// What to say without cards.
    empty: String,
}

/// The minutes offered to read in; the search takes any number.
const TIMES: [i64; 4] = [5, 10, 20, 40];

/// The Unread summary of `queue`, my unread links (or items, in `list_id` if picked): how many,
/// how many expire soon, and how many I archived as read in the last 7.
async fn summary(
    state: &AppState,
    user_id: &str,
    list_id: Option<&str>,
    queue: &[Found],
    lang: Lang,
    now: Timestamp,
) -> sqlx::Result<Vec<(String, Option<String>)>> {
    let week = SignedDuration::from_hours(7 * 24);
    // By the search it leads to, so that the page shows as many.
    let last_call = search(LAST_CALL);
    let expiring = queue
        .iter()
        .filter(|f| last_call.keeps(f, None, user_id, now))
        .count();
    let href = (expiring > 0).then(|| {
        let list = list_id.map(|l| format!("&list={}", encode(l)));
        format!("/?q={}{}", encode(LAST_CALL), list.unwrap_or_default())
    });
    // Loads every item I read to count a week of them; a SQL count if it gets slow.
    let read = items_for(
        &mut *state.db.acquire().await?,
        user_id,
        list_id,
        Per::Link,
        // So that a link counts by the copy I read last.
        &Filter {
            sort: Sort::Archived,
            ..search("reason:read")
        },
        now,
    )
    .await?;
    let this_week = |at: &str| parse_time(at) > now - week;
    let read = read
        .iter()
        .filter(|f| f.view.archived_at.as_deref().is_some_and(this_week))
        .count();
    Ok(vec![
        (lang.t_n("summary-unread", queue.len() as i64), None),
        (lang.t_n("summary-expiring", expiring as i64), href),
        (lang.t_n("summary-read", read as i64), None),
    ])
}

#[derive(Template)]
#[template(path = "item_edit.html")]
struct EditPage {
    ctx: Ctx,
    id: String,
    form: ItemForm,
    /// The lists it can move to, its own included.
    writable: Vec<ListView>,
    error: Option<&'static str>,
}

/// Lists, each with its id and name.
type Lists = Vec<(String, String)>;

/// The canonical URLs in `user_id`'s lists, each with the ids and names of the lists that have it,
/// by name.
async fn links(db: &SqlitePool, user_id: &str) -> sqlx::Result<HashMap<String, Lists>> {
    let rows: Vec<(String, SqlJson<Lists>)> = sqlx::query_as(
        "SELECT items.canonical_url, json_group_array(json_array(l.id, l.name) ORDER BY l.name) FROM items \
         JOIN memberships m ON m.list_id = items.list_id AND m.user_id = ? \
         JOIN lists l ON l.id = items.list_id \
         GROUP BY items.canonical_url",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(url, lists)| (url, lists.0))
        .collect())
}

/// The lists `user_id` can add items to, the default one first.
pub(crate) async fn writable_lists(db: &SqlitePool, user_id: &str) -> sqlx::Result<Vec<ListView>> {
    let mut lists = my_lists(db, user_id).await?;
    lists.retain(ListView::writable);
    Ok(lists)
}

/// The cards of what a search found, in the list `picked` if any. `several`: I have several lists, so
/// over all of them a card names its own.
async fn cards(
    state: &AppState,
    user_id: &str,
    ctx: &Ctx,
    found: Vec<Found>,
    several: bool,
    picked: Option<&str>,
) -> sqlx::Result<Vec<Card>> {
    let now = state.clock.now();
    let resume = Breaks::of(&state.db, user_id).await?.resume(now);
    let seen = previous_visit(&state.db, user_id).await?;
    let links = links(&state.db, user_id).await?;
    let cards = found.into_iter().map(|Found { view, left, .. }| {
        let names: Vec<&str> = links
            .get(&view.item.canonical_url)
            .into_iter()
            .flatten()
            .filter(|(id, _)| Some(id.as_str()) != picked)
            .map(|(_, name)| name.as_str())
            .collect();
        let names = names.join(", ");
        let lists = match picked {
            None => several.then_some(names),
            Some(_) => {
                (!names.is_empty()).then(|| ctx.lang.t_args("item-also-in", &[("lists", &*names)]))
            }
        };
        let new = is_new(&view.item, seen.as_deref(), user_id);
        Card::new(view, left, lists, new, ctx, now, resume)
    });
    Ok(cards.collect())
}

/// `path`, `/` or [`ONE`], on a search.
fn search_page(path: &str, q: &str, list: Option<&str>, sort: Option<Sort>) -> String {
    let list = list.map(|l| format!("&list={}", encode(l)));
    let sort = sort.map(|s| format!("&sort={}", s.code()));
    let (list, sort) = (list.unwrap_or_default(), sort.unwrap_or_default());
    format!("{path}?q={}{list}{sort}", encode(q))
}

/// The one viewing screen: the add form, the search box and the items it finds. `back` is
/// where the card buttons come back to; `form.list_id` picks the list the add form adds to.
async fn home_page(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    query: PageQuery,
    back: String,
    form: ItemForm,
    error: Option<&'static str>,
) -> Result {
    let lists = my_lists(&state.db, &user.id).await?;
    let q = query.q.clone().unwrap_or_else(|| "is:unread".into());
    let page = Page::of(&q);
    let items_query = ItemsQuery {
        q: q.clone(),
        sort: Some(query.sort.unwrap_or(page.sort())),
        ..ItemsQuery::default()
    };
    let (mut filter, unknown) = items_query.filter().expect("only q and sort are set");
    let picked = Some(query.list.as_str()).filter(|l| !l.is_empty());
    // An unknown list shows nothing, like one with no items: its existence does not leak.
    let now = state.clock.now();
    let on_break = Breaks::of(&state.db, &user.id)
        .await?
        .current(user, now)
        .filter(|_| matches!(page, Page::Unread | Page::LastCall))
        .map(|on_break| (on_break.notice(&ctx.lang), Some("/settings#break".into())));
    // Taken out, to see what it leaves out.
    let fits = filter.fits.take();
    let mut views = items_for(
        &mut *state.db.acquire().await?,
        &user.id,
        picked,
        Per::Link,
        &filter,
        now,
    )
    .await?;
    let empty = match fits {
        Some(n) if !views.is_empty() => ctx.lang.t_n("fits-nothing", n),
        _ if page == Page::Unread => ctx.t("home-empty"),
        _ if page == Page::LastCall => ctx.t("last-call-empty"),
        _ => ctx.t("browse-empty"),
    };
    let summary = match page {
        _ if let Some(minutes) = fits => {
            let unknown = views.iter().filter(|f| f.view.item.read_minutes.is_none());
            let unknown = unknown.count() as i64;
            fit(&mut views, minutes);
            let taken = views.iter().filter_map(|f| f.view.item.read_minutes);
            let taken: i64 = taken.sum();
            let (taken, minutes) = (taken.to_string(), minutes.to_string());
            let args = [("taken", taken.as_str()), ("minutes", minutes.as_str())];
            let mut parts = vec![(ctx.lang.t_args("fits-taken", &args), None)];
            if unknown > 0 {
                parts.push((ctx.lang.t_n("fits-no-length", unknown), None));
            }
            parts
        }
        Page::Unread => summary(state, &user.id, picked, &views, ctx.lang, now).await?,
        Page::LastCall if !views.is_empty() => {
            vec![(ctx.lang.t_n("summary-expiring", views.len() as i64), None)]
        }
        _ => Vec::new(),
    };
    let cards = cards(state, &user.id, &ctx, views, lists.len() > 1, picked).await?;
    // Items are only removed by hand (ADR 0004): none in my lists means none added yet.
    let welcome = page == Page::Unread
        && cards.is_empty()
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM items \
             JOIN memberships m ON m.list_id = items.list_id AND m.user_id = ?)",
        )
        .bind(&user.id)
        .fetch_one(&state.db)
        .await?;
    let adding_to = Some(form.list_id.as_str())
        .filter(|l| !l.is_empty())
        .or(picked);
    let mut writable: Vec<ListView> = lists.iter().filter(|l| l.writable()).cloned().collect();
    // On one list, adding needs editor on it; elsewhere, on any list.
    let can_add = match picked {
        Some(id) => writable.iter().any(|l| l.id == id),
        None => !writable.is_empty(),
    };
    if let Some(i) = writable
        .iter()
        .position(|l| Some(l.id.as_str()) == adding_to)
    {
        writable[..=i].rotate_right(1);
    }
    let status = match error {
        Some(_) => StatusCode::UNPROCESSABLE_ENTITY,
        None => StatusCode::OK,
    };
    let mut summary = if welcome { Vec::new() } else { summary };
    summary.extend(on_break);
    let rest = search::without_fits(&q);
    let href = |q: &str| search_page("/", q, picked, query.sort);
    let queue = filter.terms.contains(&Term {
        not: false,
        word: Word::Is(Is::Unread),
    });
    let mut times = Vec::new();
    if !welcome && (fits.is_some() || queue && !cards.is_empty()) {
        // First, so that a quote left open in the search does not swallow it.
        times.extend(TIMES.map(|n| {
            let href = href(format!("fits:{n} {rest}").trim());
            (n, href, fits == Some(n))
        }));
    }
    let no_limit = fits.map(|_| href(&rest));
    let unread = cards.iter().any(|card| card.status == Status::Unread);
    let one = unread.then(|| search_page(ONE, &q, picked, query.sort));
    let heading = lists
        .iter()
        .find(|l| page == Page::Unread && Some(l.id.as_str()) == picked)
        .map_or_else(|| ctx.t(page.title()), |l| l.name.clone());
    let page = HomePage {
        ctx,
        page,
        heading,
        sort: filter.sort,
        query,
        q,
        unknown,
        lists,
        snooze_all: cards.iter().any(|card| card.snooze),
        cards,
        back,
        writable,
        can_add,
        form,
        error,
        welcome,
        summary,
        no_limit,
        times,
        one,
        empty,
    };
    Ok((status, render(page)).into_response())
}

/// My queue by default; any search with `q`.
pub async fn home(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    uri: Uri,
    Query(query): Query<PageQuery>,
) -> Result {
    let back = uri.path_and_query().map_or("/", |p| p.as_str()).into();
    home_page(&state, &user, ctx, query, back, ItemForm::default(), None).await
}

/// Where One at a time is.
pub const ONE: &str = "/one-at-a-time";

/// The query string of [`ONE`]: the search, as in [`PageQuery`], and where I am in it. Nothing is
/// stored. Several ids are joined by dots.
// ponytail: some 280 skipped items make a URL of 8 KB, which some proxies refuse.
#[derive(Deserialize)]
pub struct OneQuery {
    q: Option<String>,
    sort: Option<Sort>,
    #[serde(default)]
    list: String,
    /// With `fits:`, what it picked at the start: it would pick anew after each answer.
    #[serde(default)]
    picks: String,
    /// What I skipped or snoozed, still unread, in that order: the way back.
    #[serde(default)]
    skip: String,
    /// The item to show, rather than the first: the one I went back to.
    #[serde(default)]
    item: String,
    /// The item before this one, for Undo.
    #[serde(default)]
    last: String,
}

#[derive(Template)]
#[template(path = "one.html")]
struct OnePage {
    ctx: Ctx,
    /// None at the end.
    shown: Option<(Card, Facts)>,
    /// "12 left", this one included.
    left: String,
    previous: Option<Previous>,
    /// Out of the mode: the same search on `/`.
    queue: String,
    /// This item again, for the star.
    here: String,
    /// The next item, once this one is archived.
    next: String,
    /// The next item, leaving this one unread: for Skip and Snooze.
    later: String,
}

/// Where an item comes from and until when it stays, on its page and in One at a time.
struct Facts {
    /// "Why, by *adder*".
    why_by: String,
    /// "Added by *adder* 3 days ago".
    added: String,
    /// Its list's name.
    list: String,
    /// My other lists that have the link, each with the id of its item there.
    copies: Vec<(String, String)>,
    /// "expires on *date*", while it can.
    expires: Option<String>,
}

/// The [`Facts`] of `item`, which has `left` before it leaves my queue.
async fn facts(
    state: &AppState,
    user_id: &str,
    ctx: &Ctx,
    item: &Item,
    left: Option<SignedDuration>,
) -> sqlx::Result<Facts> {
    let now = state.clock.now();
    let (list, adder): (String, Option<String>) = sqlx::query_as(
        "SELECT l.name, u.display_name FROM items JOIN lists l ON l.id = items.list_id \
         LEFT JOIN users u ON u.id = items.added_by WHERE items.id = ?",
    )
    .bind(&item.id)
    .fetch_one(&state.db)
    .await?;
    let adder = adder.unwrap_or_else(|| ctx.t("user-deleted"));
    let copies = copies(
        &mut *state.db.acquire().await?,
        user_id,
        &item.canonical_url,
        now,
    )
    .await?
    .into_iter()
    .filter(|(copy, _)| copy.item.id != item.id)
    .map(|(copy, list)| (list, copy.item.id))
    .collect();
    let ago = ctx.ago(&item.created_at);
    Ok(Facts {
        why_by: ctx.lang.t_args("item-why-by", &[("name", &adder)]),
        added: ctx
            .lang
            .t_args("item-added", &[("name", &*adder), ("ago", &*ago)]),
        list,
        copies,
        expires: left.map(|left| {
            let date = &ctx.time(&(now + left).to_string())[..10];
            ctx.lang.t_args("item-expires-on", &[("date", date)])
        }),
    })
}

/// The item to go back to: the one I just left, or the latest before it still there.
struct Previous {
    id: String,
    /// "Archived: *title*", or "Still unread: *title*".
    text: String,
    /// I archived it: Undo.
    archived: bool,
    /// Back to it; None once the search no longer finds it.
    href: Option<String>,
}

/// The canonical URLs of items by their ids, joined by dots.
async fn urls_of(db: &SqlitePool, ids: &str) -> sqlx::Result<HashSet<String>> {
    let ids: Vec<&str> = ids.split('.').collect();
    let urls: Vec<String> = sqlx::query_scalar(
        "SELECT canonical_url FROM items WHERE id IN (SELECT value FROM json_each(?))",
    )
    .bind(SqlJson(ids))
    .fetch_all(db)
    .await?;
    Ok(urls.into_iter().collect())
}

/// One at a time: the first unread item of a search, alone on the page. Each answer leads back here,
/// to the next.
pub async fn one(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Query(query): Query<OneQuery>,
) -> Result {
    let now = state.clock.now();
    let q = query.q.unwrap_or_else(|| "is:unread".into());
    let picked = Some(query.list.as_str()).filter(|l| !l.is_empty());
    let items_query = ItemsQuery {
        q: q.clone(),
        sort: Some(query.sort.unwrap_or(Page::of(&q).sort())),
        ..ItemsQuery::default()
    };
    let (mut filter, _) = items_query.filter().expect("only q and sort are set");
    let fits = filter.fits.is_some();
    if !query.picks.is_empty() {
        filter.fits = None;
    }
    let mut found = items_for(
        &mut *state.db.acquire().await?,
        &user.id,
        picked,
        Per::Link,
        &filter,
        now,
    )
    .await?;
    found.retain(|f| f.view.status == Status::Unread);
    let mut picks = String::new();
    if fits && query.picks.is_empty() {
        let ids: Vec<&str> = found.iter().map(|f| f.view.item.id.as_str()).collect();
        picks = ids.join(".");
    } else if fits {
        let urls = urls_of(&state.db, &query.picks).await?;
        found.retain(|f| urls.contains(&f.view.item.canonical_url));
        picks = query.picks;
    }

    let start = search_page(ONE, &q, picked, query.sort);
    let href = |skip: &str, item: &str, last: &str| {
        let mut href = start.clone();
        for (name, value) in [
            ("picks", picks.as_str()),
            ("skip", skip),
            ("item", item),
            ("last", last),
        ] {
            if !value.is_empty() {
                href += &format!("&{name}={}", encode(value));
            }
        }
        href
    };
    // The item I just left, then what I skipped before it, latest first, each with what was skipped
    // by then: going back and on again goes through the same items. The first still there is it.
    let trail: Vec<&str> = query.skip.split('.').filter(|id| !id.is_empty()).collect();
    let answered = (!trail.contains(&query.last.as_str())).then_some((&*query.last, &trail[..]));
    let skipped = (0..trail.len()).rev().map(|i| (trail[i], &trail[..i]));
    let mut previous = None;
    for (id, before) in answered.into_iter().chain(skipped) {
        let Some((item, _)) = item_for(&state.db, id, &user.id).await? else {
            continue;
        };
        let just_left = id == query.last;
        let reason = match just_left {
            true => view(&state.db, id, &user.id, now).await?.reason,
            false => None,
        };
        // Only the last answer can be undone. One that expired meanwhile was not my doing.
        let archived = just_left && reason.is_some_and(|r| r != Reason::Expired);
        let there = archived
            || found
                .iter()
                .any(|f| f.view.item.canonical_url == item.canonical_url);
        if !there && (!just_left || reason.is_some()) {
            continue;
        }
        let key = if archived { "one-archived" } else { "one-kept" };
        previous = Some(Previous {
            text: ctx.lang.t_args(key, &[("title", &item.title)]),
            href: there.then(|| href(&before.join("."), id, "")),
            archived,
            id: item.id,
        });
        if there {
            break;
        }
    }

    // By link, not by id: another copy may now stand for it.
    let skipped = urls_of(&state.db, &query.skip).await?;
    let asked = urls_of(&state.db, &query.item).await?;
    found.retain(|f| {
        let url = &f.view.item.canonical_url;
        asked.contains(url) || !skipped.contains(url)
    });
    let left = ctx.lang.t_n("one-left", found.len() as i64);
    let at = found
        .iter()
        .position(|f| asked.contains(&f.view.item.canonical_url));
    let current = (!found.is_empty()).then(|| found.swap_remove(at.unwrap_or(0)));
    let id = current
        .as_ref()
        .map_or_else(String::new, |f| f.view.item.id.clone());
    let shown = match current {
        Some(f) => {
            let facts = facts(&state, &user.id, &ctx, &f.view.item, f.left).await?;
            // The facts name the lists.
            let card = cards(&state, &user.id, &ctx, vec![f], false, None).await?;
            card.into_iter().next().map(|card| (card, facts))
        }
        None => None,
    };
    let skip = match query.skip.as_str() {
        "" => id.clone(),
        skip => format!("{skip}.{id}"),
    };
    Ok(render(OnePage {
        shown,
        left,
        previous,
        queue: search_page("/", &q, picked, query.sort),
        here: href(&query.skip, &id, &query.last),
        next: href(&query.skip, "", &id),
        later: href(&skip, "", &id),
        ctx,
    }))
}

pub async fn favourites() -> Redirect {
    Redirect::to("/?q=is:fav")
}

pub async fn archive() -> Redirect {
    Redirect::to("/?q=is:archived")
}

/// `/` with the same query, searching everything unless it names a search.
pub async fn browse(uri: Uri) -> Redirect {
    let query = uri.query().unwrap_or_default();
    let has_q = query.split('&').any(|p| p == "q" || p.starts_with("q="));
    Redirect::to(&match (has_q, query) {
        (true, query) => format!("/?{query}"),
        (false, "") => "/?q=".into(),
        (false, query) => format!("/?q=&{query}"),
    })
}

#[derive(Deserialize)]
pub struct RandomQuery {
    /// One list's id; all my lists when empty.
    #[serde(default)]
    list: String,
}

/// A random link of my queue, of one list if picked; back to that queue if it is empty.
pub async fn random(
    State(state): State<AppState>,
    user: User,
    Query(query): Query<RandomQuery>,
) -> Result<Redirect> {
    let picked = Some(query.list.as_str()).filter(|l| !l.is_empty());
    let queue = items_for(
        &mut *state.db.acquire().await?,
        &user.id,
        picked,
        Per::Link,
        &search("is:unread"),
        state.clock.now(),
    )
    .await?;
    if queue.is_empty() {
        return Ok(Redirect::to(
            &picked.map_or_else(|| "/".into(), |l| format!("/?list={}", encode(l))),
        ));
    }
    let pick = getrandom::u64().expect("the OS random source is available") % queue.len() as u64;
    let id = &queue[pick as usize].view.item.id;
    Ok(Redirect::to(&format!("/items/{id}")))
}

/// Every tag on items in my lists, with how many items have it, most used first. A URL that several
/// of my lists have counts once.
#[utoipa::path(get, path = "/api/v1/tags", tag = "items",
    responses(
        (status = OK, body = Vec<TagCount>),
        (status = UNAUTHORIZED, description = "Not logged in"),
    ))]
pub async fn list_tags(State(state): State<AppState>, user: User) -> Result {
    Ok(Json(my_tags(&state.db, &user.id).await?).into_response())
}

/// A tag on the Tags page, with where it leads: Browse on `tag:`.
#[derive(Clone)]
struct TagLink {
    tag: String,
    count: i64,
    /// The count in words, for screen readers.
    items: String,
    href: String,
}

#[derive(Template)]
#[template(path = "tags.html")]
struct TagsPage {
    ctx: Ctx,
    /// Enough tags to need the filter and the most used ones on top.
    many: bool,
    /// The most used, among those on several items.
    top: Vec<TagLink>,
    /// Every tag, by first letter.
    letters: Vec<(char, Vec<TagLink>)>,
}

pub async fn tags_page(State(state): State<AppState>, user: User, ctx: Ctx) -> Result {
    let mut tags: Vec<_> = my_tags(&state.db, &user.id)
        .await?
        .into_iter()
        .map(|TagCount { tag, count }| TagLink {
            href: search_href("tag", &tag),
            items: ctx.lang.t_n("tags-items", count),
            tag,
            count,
        })
        .collect();
    let many = tags.len() >= 20;
    let top = if many {
        let used = tags.iter().filter(|t| t.count > 1);
        used.take(8).cloned().collect()
    } else {
        vec![]
    };
    tags.sort_by_cached_key(|t| (index_letter(&t.tag), unaccented(&t.tag)));
    let mut letters: Vec<(char, Vec<TagLink>)> = vec![];
    for t in tags {
        let letter = index_letter(&t.tag);
        match letters.last_mut() {
            Some((l, group)) if *l == letter => group.push(t),
            _ => letters.push((letter, vec![t])),
        }
    }
    Ok(render(TagsPage {
        ctx,
        many,
        top,
        letters,
    }))
}

/// The heading a tag goes under: its first letter without accent, or `#`, which sorts first.
fn index_letter(tag: &str) -> char {
    match unaccented(tag).chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().next().unwrap_or(c),
        _ => '#',
    }
}

/// A lowercase tag as it sorts: "été" next to "ete".
// Western European accents only; a Unicode collation crate if other languages need it.
pub(crate) fn unaccented(tag: &str) -> String {
    tag.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'æ' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'œ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

#[derive(Deserialize)]
pub struct CompleteQuery {
    #[serde(default)]
    tags: String,
}

#[derive(Template)]
#[template(path = "_tag_choices.html")]
struct TagChoices {
    /// Each tag, with the field's text once it is picked.
    choices: Vec<(String, String)>,
}

/// Completes the last tag of the field with tags of my lists: those starting with it first,
/// then the most used.
pub async fn complete_tags(
    State(state): State<AppState>,
    user: User,
    Query(query): Query<CompleteQuery>,
) -> Result {
    let mut typed: Vec<String> = query
        .tags
        .split([',', '\n'])
        .map(|t| t.trim().to_lowercase())
        .collect();
    let word = typed.pop().filter(|w| !w.is_empty());
    typed.retain(|t| !t.is_empty());
    let mut choices = Vec::new();
    if let Some(word) = word {
        let mut found = my_tags(&state.db, &user.id).await?;
        found.retain(|t| t.tag.contains(&word) && t.tag != word && !typed.contains(&t.tag));
        found.sort_by_key(|t| !t.tag.starts_with(&word));
        choices.extend(found.into_iter().take(6).map(|TagCount { tag, .. }| {
            let mut all = typed.clone();
            all.push(tag.clone());
            (tag, format!("{}, ", all.join(", ")))
        }));
    }
    Ok(render(TagChoices { choices }))
}

#[derive(Deserialize)]
pub struct StatusForm {
    #[serde(default)]
    csrf: String,
    status: Status,
    reason: Option<Reason>,
    #[serde(default)]
    back: String,
    /// From the item page, whose buttons share a form with my note: saved along.
    note: Option<String>,
    /// From Last call, whose cards have Not for me in the place of Done.
    #[serde(default)]
    last_call: bool,
    /// From Undo, with `status=unread`: the item goes back as it was.
    #[serde(default)]
    undo: bool,
}

/// A card's status buttons, alone: what htmx swaps in after one of them.
#[derive(Template)]
#[template(path = "_actions.html")]
struct Actions {
    ctx: Ctx,
    id: String,
    /// Done, or else Unarchive.
    unread: bool,
    back: String,
    /// Just archived: `archived` with Undo.
    undo: bool,
    /// "Archived", or "Archived in 2 lists".
    archived: String,
    /// Not for me in the place of Done.
    last_call: bool,
}

/// The Done, Not for me, Unarchive, Undo and Snooze buttons, with the note next to them. They act on
/// the link, in every list of mine that has it ([`answer`]), the note on this item. From htmx,
/// answers the buttons in their new state; otherwise goes back.
pub async fn status_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<StatusForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    // One at a time goes on when the item is gone, or became a must that cannot be snoozed.
    let refused = |status: StatusCode| match form.back.starts_with(ONE) {
        true => Redirect::to(back(&form.back)).into_response(),
        false => status.into_response(),
    };
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(refused(StatusCode::NOT_FOUND));
    };
    let Ok(reason) = wanted(form.status, form.reason) else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    let Ok(new_note) = form.note.map(note).transpose() else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    let now = state.clock.now();
    let mut tx = db::write(&state.db).await?;
    let Ok(changed) = answer(&mut tx, &item, &user.id, reason, form.undo, now).await? else {
        return Ok(refused(StatusCode::UNPROCESSABLE_ENTITY));
    };
    if let Some(note) = new_note {
        set_note(&mut *tx, &item.id, &user.id, note, now).await?;
    }
    tx.commit().await?;
    if !headers.contains_key("hx-request") {
        return Ok(Redirect::to(back(&form.back)).into_response());
    }
    let archived = match changed.len() {
        0 | 1 => ctx.t("item-archived"),
        n => ctx.lang.t_n("item-archived-in", n as i64),
    };
    Ok(render(Actions {
        ctx,
        archived,
        // One that this click archived, for Undo to find the others by: on a page left open, the
        // item itself may have been archived before.
        id: changed.into_iter().next().unwrap_or(item.id),
        unread: true,
        back: back(&form.back).into(),
        undo: reason.is_some(),
        last_call: form.last_call,
    }))
}

/// Snooze all (`action=snooze`) and Archive all (`action=archive`) on Last call, for the links of
/// the page ([`answer`]), each a canonical `url`, on the `list` picked if any. Only links still on
/// that page count: what was archived or snoozed since it was loaded stays as it is, and what it
/// did not show is not touched.
pub async fn last_call_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result {
    let field = |name| {
        let mut values = fields.iter().filter(|(k, _)| k == name);
        values.next().map_or("", |(_, value)| value.as_str())
    };
    if !auth::csrf_ok(&headers, Some(field("csrf"))) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let (reason, key, link) = match field("action") {
        "snooze" => (None, "last-call-snoozed", None),
        "archive" => (
            Some(Reason::NotInteresting),
            "last-call-archived",
            Some("/?q=is:archived"),
        ),
        _ => return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response()),
    };
    // Not the items' ids: the copy that the page showed may have left my queue since.
    let shown = fields.iter().filter(|(k, _)| k == "url");
    let shown: HashSet<&str> = shown.map(|(_, url)| url.as_str()).collect();
    let now = state.clock.now();
    let mut tx = db::write(&state.db).await?;
    let mut changed = 0;
    // Only my lists are searched, whatever was sent.
    let picked = Some(field("list")).filter(|l| !l.is_empty());
    let last_call = search(LAST_CALL);
    for Found { view, .. } in
        items_for(&mut tx, &user.id, picked, Per::Link, &last_call, now).await?
    {
        if shown.contains(view.item.canonical_url.as_str())
            && let Ok(copies) = answer(&mut tx, &view.item, &user.id, reason, false, now).await?
            && !copies.is_empty()
        {
            changed += 1;
        }
    }
    let message = ctx.lang.t_n(key, changed);
    let link = link.filter(|_| changed > 0);
    alerts::add(&mut tx, &user.id, &message, link, now).await?;
    tx.commit().await?;
    Ok(Redirect::to(back(field("back"))).into_response())
}

#[derive(Deserialize)]
pub struct FavouriteForm {
    #[serde(default)]
    csrf: String,
    favourite: bool,
    #[serde(default)]
    back: String,
}

/// A card's star, alone: what htmx swaps in after it.
#[derive(Template)]
#[template(path = "_star.html")]
struct Star {
    ctx: Ctx,
    id: String,
    favourite: bool,
    back: String,
    detail: bool,
}

/// The star, of the link: in every list of mine that has it. From htmx, answers the star in its new
/// state; otherwise goes back.
pub async fn favourite_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<FavouriteForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let now = state.clock.now();
    let mut tx = db::write(&state.db).await?;
    for (copy, _) in copies(&mut tx, &user.id, &item.canonical_url, now).await? {
        set_favourite(&mut *tx, &copy.item.id, &user.id, form.favourite, now).await?;
    }
    tx.commit().await?;
    if !headers.contains_key("hx-request") {
        return Ok(Redirect::to(back(&form.back)).into_response());
    }
    Ok(render(Star {
        ctx,
        id: item.id,
        favourite: form.favourite,
        back: back(&form.back).into(),
        detail: false,
    }))
}

#[derive(Deserialize)]
pub struct NoteForm {
    #[serde(default)]
    csrf: String,
    #[serde(default)]
    note: String,
    /// From Skip, in One at a time: the next item.
    later: Option<String>,
}

/// The note form of the item page and of One at a time; saving it empty clears the note. htmx, saving
/// as I type, gets a 204: nothing to swap in, and not to be taken for the login page a redirect
/// would lead to.
pub async fn note_form(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<NoteForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let next = form.later.map(|later| Redirect::to(back(&later)));
    let Some((item, _)) = item_for(&state.db, &id, &user.id).await? else {
        // One at a time goes on when the item is gone.
        return Ok(next.map_or(
            StatusCode::NOT_FOUND.into_response(),
            Redirect::into_response,
        ));
    };
    let Ok(note) = note(form.note) else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    set_note(&state.db, &item.id, &user.id, note, state.clock.now()).await?;
    if headers.contains_key("hx-request") {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let next = next.unwrap_or_else(|| Redirect::to(&format!("/items/{}", item.id)));
    Ok(next.into_response())
}

#[derive(Deserialize)]
pub struct MoveForm {
    #[serde(default)]
    csrf: String,
    list_id: String,
    /// The button sends the note's form: what is typed there is saved along.
    note: Option<String>,
}

/// Move on the item page. Goes back to the page, with an alert that says how it went; my note is
/// saved either way.
pub async fn move_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<MoveForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let Ok(new_note) = form.note.map(note).transpose() else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    // Before anything is refused: any member can write their note.
    if let Some(note) = new_note {
        set_note(&state.db, &item.id, &user.id, note, state.clock.now()).await?;
    }
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let target = form.list_id;
    // Its own list, or a second click: nothing to do.
    if target != item.list_id {
        let canonical_url = item.canonical_url.clone();
        let patch = ItemPatch {
            list_id: Some(target.clone()),
            ..ItemPatch::default()
        };
        let (key, link) = match update_item(&state, &user.id, item, patch).await? {
            Ok(_) => ("alert-moved", None),
            Err((StatusCode::CONFLICT, _)) => {
                let twin: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM items WHERE list_id = ? AND canonical_url = ?",
                )
                .bind(&target)
                .bind(&canonical_url)
                .fetch_optional(&state.db)
                .await?;
                ("alert-not-moved", twin.map(|id| format!("/items/{id}")))
            }
            Err((_, key)) => (key, None),
        };
        // Empty unless I am on that list: its name does not leak.
        let lists = my_lists(&state.db, &user.id).await?;
        let name = lists.iter().find(|l| l.id == target).map(|l| &l.name);
        let args = [("list", name.map_or("", String::as_str))];
        let message = ctx.lang.t_args(key, &args);
        let mut conn = state.db.acquire().await?;
        let now = state.clock.now();
        alerts::add(&mut conn, &user.id, &message, link.as_deref(), now).await?;
    }
    Ok(Redirect::to(&format!("/items/{id}")).into_response())
}

#[derive(Deserialize)]
pub struct RefreshForm {
    #[serde(default)]
    csrf: String,
    /// Without JavaScript the button sends the note's form: what is typed there is saved along.
    note: Option<String>,
}

/// Refresh on the item page. htmx gets the page as it now is, to swap in the item and how it
/// went; otherwise goes back to the page, with that as an alert.
pub async fn refresh_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<RefreshForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let Ok(new_note) = form.note.map(note).transpose() else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    // Before the page is read, and before anything is refused.
    if let Some(note) = new_note {
        set_note(&state.db, &item.id, &user.id, note, state.clock.now()).await?;
    }
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let refreshed = match refresh_item(&state, &user.id, item).await? {
        Ok(refreshed) => refreshed,
        Err(status) => return Ok(status.into_response()),
    };
    let message = refresh_message(ctx.lang, &refreshed);
    if headers.contains_key("hx-request") {
        return show_item(&state, &user, ctx, &id, message).await;
    }
    let mut conn = state.db.acquire().await?;
    alerts::add(&mut conn, &user.id, &message, None, state.clock.now()).await?;
    Ok(Redirect::to(&format!("/items/{id}")).into_response())
}

/// "Filled in: title, summary. The image could not be read."
fn refresh_message(lang: Lang, refreshed: &Refreshed) -> String {
    let fields: Vec<String> = refreshed
        .filled
        .iter()
        .filter_map(|field| match *field {
            "title" => Some("field-title"),
            "type" => Some("field-type"),
            "source" => Some("field-source"),
            "summary" => Some("field-summary"),
            "read_minutes" => Some("refresh-length"),
            "thumbnail" => Some("refresh-thumbnail"),
            "paper" => Some("paper-title"),
            // Seen as the thumbnail, or as the image that could not be read.
            _ => None,
        })
        .map(|key| lang.t(key).to_lowercase())
        .collect();
    let mut said = Vec::new();
    if !fields.is_empty() {
        said.push(lang.t_args("refresh-filled", &[("fields", &fields.join(", "))]));
    }
    for what in &refreshed.failed {
        said.push(lang.t(match *what {
            "page" => "refresh-no-page",
            "paper" => "refresh-no-paper",
            _ => "refresh-no-image",
        }));
    }
    if said.is_empty() {
        said.push(lang.t("refresh-nothing"));
    }
    said.join(" ")
}

#[derive(Template)]
#[template(path = "item.html")]
struct ItemPage {
    ctx: Ctx,
    card: Card,
    /// Whether I can edit it.
    editor: bool,
    /// How the refresh just asked for went, or empty.
    refreshed: String,
    /// The lists it can move to, its own included.
    writable: Vec<ListView>,
    states: Vec<MemberState>,
    paper: Option<Paper>,
    back: String,
    facts: Facts,
    /// "More from *source*" and its Browse link.
    more_from: Option<(String, String)>,
}

/// One item with my star and note, and every member's status, star and note.
pub async fn item_page(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    show_item(&state, &user, ctx, &id, String::new()).await
}

async fn show_item(state: &AppState, user: &User, ctx: Ctx, id: &str, refreshed: String) -> Result {
    let Some((item, member)) = item_for(&state.db, id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let now = state.clock.now();
    let ItemDetail {
        view,
        states,
        paper,
    } = detail(&state.db, &item, &user.id, now).await?;
    let resume = Breaks::of(&state.db, &user.id).await?.resume(now);
    let left = view.left(now);
    let facts = facts(state, &user.id, &ctx, &item, left).await?;
    let more_from = item.source.as_deref().map(|s| {
        let text = ctx.lang.t_args("item-more-from", &[("source", s)]);
        (text, search_href("source", s))
    });
    let page = ItemPage {
        back: format!("/items/{}", view.item.id),
        card: Card::new(view, left, None, false, &ctx, now, resume),
        facts,
        editor: member.permission >= Permission::Editor,
        refreshed,
        writable: writable_lists(&state.db, &user.id).await?,
        states,
        paper,
        more_from,
        ctx,
    };
    Ok(render(page))
}

/// The quick-add page: what the share target and the bookmarklet open.
#[derive(Template)]
#[template(path = "add.html")]
struct QuickPage {
    ctx: Ctx,
    /// The lists I can add to.
    writable: Vec<ListView>,
    form: ItemForm,
    error: Option<&'static str>,
}

/// What a share carries. Apps fill these as they like: on Android the link is often in `text`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Shared {
    url: String,
    text: String,
    title: String,
}

impl Shared {
    /// The link shared, or nothing.
    fn link(&self) -> &str {
        let url = self.url.trim();
        if url.starts_with("http://") || url.starts_with("https://") {
            return url;
        }
        [url, &self.text, &self.title]
            .into_iter()
            .find_map(first_link)
            .unwrap_or_default()
    }
}

/// The first web address in `text`, without the punctuation of the sentence around it.
fn first_link(text: &str) -> Option<&str> {
    text.split_whitespace().find_map(|word| {
        let start = [word.find("https://"), word.find("http://")]
            .into_iter()
            .flatten()
            .min()?;
        let mut link = &word[start..];
        while let Some(c) = link.chars().next_back() {
            let closes = c == ')' && link.matches(')').count() > link.matches('(').count();
            if !closes && !".,;:!?\"'»”’>]".contains(c) {
                break;
            }
            link = &link[..link.len() - c.len_utf8()];
        }
        Some(link)
    })
}

async fn quick_page(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    form: ItemForm,
    error: Option<&'static str>,
) -> Result {
    let status = match error {
        Some(_) => StatusCode::UNPROCESSABLE_ENTITY,
        None => StatusCode::OK,
    };
    let page = QuickPage {
        ctx,
        writable: writable_lists(&state.db, &user.id).await?,
        form,
        error,
    };
    Ok((status, render(page)).into_response())
}

/// Shows the quick-add page with the shared link. Adds nothing itself: any site can link here.
pub async fn quick_add(
    State(state): State<AppState>,
    ctx: Ctx,
    uri: Uri,
    Query(shared): Query<Shared>,
) -> Result {
    let Some(user) = ctx.user.clone() else {
        let here = uri.path_and_query().map_or("/", |p| p.as_str());
        return Ok(auth::login_first(&state, here));
    };
    let form = ItemForm {
        url: shared.link().to_owned(),
        ..ItemForm::default()
    };
    quick_page(&state, &user, ctx, form, None).await
}

/// The add form, into the list it picks.
pub async fn add_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<ItemForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let list_id = form.list_id.clone();
    if let Err(status) = access(&state.db, &list_id, &user.id, Permission::Editor).await? {
        return Ok(status.into_response());
    }
    match form.new_item().and_then(validate) {
        Ok(valid) => {
            let (item, created) = match create_item(&state, &list_id, &user.id, valid).await? {
                Ok(done) => done,
                Err(status) => return Ok(status.into_response()),
            };
            let list: String = sqlx::query_scalar("SELECT name FROM lists WHERE id = ?")
                .bind(&list_id)
                .fetch_one(&state.db)
                .await?;
            let page = format!("/items/{}", item.id);
            let (key, link, next) = match created {
                true => ("alert-added", Some(page.as_str()), back(&form.back)),
                false => ("alert-already-in-list", None, page.as_str()),
            };
            let args = [("list", list.as_str()), ("title", item.title.as_str())];
            let message = ctx.lang.t_args(key, &args);
            let mut conn = state.db.acquire().await?;
            alerts::add(&mut conn, &user.id, &message, link, state.clock.now()).await?;
            Ok(Redirect::to(next).into_response())
        }
        Err(key) if form.quick => quick_page(&state, &user, ctx, form, Some(key)).await,
        Err(key) => {
            let back = back(&form.back).to_owned();
            home_page(
                &state,
                &user,
                ctx,
                PageQuery::default(),
                back,
                form,
                Some(key),
            )
            .await
        }
    }
}

pub async fn edit_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    Ok(render(EditPage {
        ctx,
        form: ItemForm::from_item(&item),
        writable: writable_lists(&state.db, &user.id).await?,
        id: item.id,
        error: None,
    }))
}

pub async fn edit(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<ItemForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let url = item.url.clone();
    let updated = match form.patch() {
        Ok(mut patch) => {
            // The form sends every field: a time left as it was is not one given for a video.
            patch.read_minutes = patch.read_minutes.filter(|m| *m != item.read_minutes);
            update_item(&state, &user.id, item, patch).await?
        }
        Err(key) => Err((StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    match updated {
        Ok(_) => Ok(Redirect::to(&format!("/items/{id}")).into_response()),
        Err((status, key)) => {
            let page = EditPage {
                ctx,
                id,
                form: ItemForm { url, ..form },
                writable: writable_lists(&state.db, &user.id).await?,
                error: Some(key),
            };
            Ok((status, render(page)).into_response())
        }
    }
}

#[derive(Deserialize)]
pub struct CsrfForm {
    csrf: String,
}

pub async fn delete(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some((item, member)) = item_for(&state.db, &id, &user.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if member.permission < Permission::Editor {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    delete_item(&state.db, &item.id).await?;
    Ok(Redirect::to("/").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_urls() {
        let c = |u| canonical_url(u);
        assert_eq!(
            c("HTTPS://Example.ORG/Path?b=2&a=1#frag").as_deref(),
            Some("https://example.org/Path?a=1&b=2")
        );
        assert_eq!(
            c("https://example.org/p?utm_source=x&fbclid=1&gclid=2&mc_cid=3&mc_eid=4&id=7")
                .as_deref(),
            Some("https://example.org/p?id=7")
        );
        assert_eq!(
            c("https://example.org/p?utm_medium=rss").as_deref(),
            Some("https://example.org/p")
        );
        assert_eq!(
            c("https://example.org/p?").as_deref(),
            Some("https://example.org/p")
        );
        // Repeated keys keep their order.
        assert_eq!(
            c("http://example.org/?z=1&a=2&a=1").as_deref(),
            Some("http://example.org/?a=2&a=1&z=1")
        );
        assert_eq!(
            c("  https://example.org  ").as_deref(),
            Some("https://example.org/")
        );
        assert_eq!(c("javascript:alert(1)"), None);
        assert_eq!(c("ftp://example.org/file"), None);
        assert_eq!(c("example.org"), None);
        assert_eq!(c(""), None);
    }

    #[test]
    fn one_page_with_several_addresses() {
        for (page, addresses) in [
            (
                "https://arxiv.org/abs/1810.04805",
                &[
                    "https://arxiv.org/abs/1810.04805",
                    "http://www.arxiv.org/abs/1810.04805v2?context=cs#S1",
                    "https://arxiv.org/pdf/1810.04805v2.pdf",
                    "https://arxiv.org/pdf/1810.04805",
                    "https://arxiv.org/html/1810.04805v1/",
                    "https://export.arxiv.org/abs/1810.04805",
                    "https://doi.org/10.48550/arXiv.1810.04805",
                ][..],
            ),
            (
                "https://arxiv.org/abs/cs/0112017",
                &["https://arxiv.org/pdf/cs/0112017v1"],
            ),
            (
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                &[
                    "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL1&t=42s",
                    "https://youtube.com/watch?app=desktop&v=dQw4w9WgXcQ",
                    "https://youtu.be/dQw4w9WgXcQ?si=abc",
                    "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
                    "https://www.youtube.com/shorts/dQw4w9WgXcQ",
                    "https://www.youtube.com/live/dQw4w9WgXcQ?feature=share",
                    "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
                ],
            ),
            (
                "https://doi.org/10.1145/abc.123",
                &[
                    "http://dx.doi.org/10.1145/ABC.123",
                    "https://www.doi.org/10.1145/abc.123?x=1",
                ],
            ),
            (
                "https://en.wikipedia.org/wiki/Cat?a=1",
                &["https://en.m.wikipedia.org/wiki/Cat?utm_source=x&a=1#Sleep"],
            ),
        ] {
            for address in addresses {
                assert_eq!(canonical_url(address).as_deref(), Some(page), "{address}");
            }
        }
        // Other pages of these sites, and lookalikes, stay as they are.
        for url in [
            "https://arxiv.org/list/cs.CL/recent",
            "https://arxiv.org/abs/",
            "https://www.youtube.com/@channel/videos",
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/embed/videoseries?list=PL1",
            "https://youtu.be/",
            "https://doi.org/the-identifier",
            "https://en.wikipedia.org/wiki/Cat",
            "https://m.wikipedia.org/",
            "https://arxiv.org.example.org/pdf/1810.04805v2",
        ] {
            assert_eq!(canonical_url(url).as_deref(), Some(url));
        }
    }

    #[test]
    fn scores() {
        let t0: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let days = |n: i64| t0 + SignedDuration::from_hours(24 * n);
        let ttl = |n: i64| Some(SignedDuration::from_hours(24 * n));
        assert_eq!(score(Importance::Must, None, None, days(400)), 8.0);
        assert_eq!(score(Importance::High, ttl(30), Some(days(30)), t0), 4.0);
        assert_eq!(
            score(Importance::High, ttl(30), Some(days(30)), days(15)),
            2.0
        );
        assert_eq!(
            score(Importance::Normal, ttl(14), Some(days(14)), days(7)),
            1.0
        );
        assert_eq!(score(Importance::Low, ttl(5), Some(days(5)), t0), 1.0);
        // A deadline reset by unarchiving counts from the member's deadline.
        assert_eq!(
            score(Importance::Normal, ttl(14), Some(days(21)), days(14)),
            1.0
        );
        // Past the deadline, and further away than the TTL, freshness is clamped.
        assert_eq!(
            score(Importance::Normal, ttl(14), Some(days(14)), days(20)),
            0.0
        );
        assert_eq!(
            score(Importance::Normal, ttl(14), Some(days(14)), days(-1)),
            2.0
        );
        // A zero TTL does not divide by zero.
        assert_eq!(score(Importance::Low, ttl(0), Some(t0), t0), 0.0);
    }

    #[test]
    fn effective_statuses() {
        let t0: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let days = |n: i64| t0 + SignedDuration::from_hours(24 * n);
        let n = Importance::Normal;
        let none = Breaks::default();
        let e = |i, row, now| effective(i, Some((t0, days(14))), row, &none, now);
        let expired = Some(Reason::Expired);
        // No row: unread until the item's expiry, then archived as expired.
        assert_eq!(e(n, None, days(13)), (Status::Unread, None, Some(days(14))));
        assert_eq!(
            e(n, None, days(14)),
            (Status::Archived, expired, Some(days(14)))
        );
        // A row's deadline overrides the expiry; without one the expiry holds.
        let unread = Some((Status::Unread, None, Some((t0, days(20)))));
        assert_eq!(
            e(n, unread, days(19)),
            (Status::Unread, None, Some(days(20)))
        );
        assert_eq!(
            e(n, unread, days(20)),
            (Status::Archived, expired, Some(days(20)))
        );
        // Archived stays as archived, whatever the deadline.
        let read = Some((Status::Archived, Some(Reason::Read), None));
        assert_eq!(
            e(n, read, days(30)),
            (Status::Archived, Some(Reason::Read), Some(days(14)))
        );
        let not = Some((Status::Archived, Some(Reason::NotInteresting), None));
        assert_eq!(e(n, not, days(30)).1, Some(Reason::NotInteresting));
        // Must items have no deadline, even a stale one from before an importance change.
        let must = Importance::Must;
        assert_eq!(
            effective(must, None, None, &none, days(999)),
            (Status::Unread, None, None)
        );
        assert_eq!(e(must, unread, days(999)), (Status::Unread, None, None));
    }

    #[test]
    fn shared_links() {
        let link = |url: &str, text: &str, title: &str| {
            let shared = Shared {
                url: url.into(),
                text: text.into(),
                title: title.into(),
            };
            shared.link().to_owned()
        };
        let url = "https://example.org/a?b=c";
        assert_eq!(link(url, "https://other.example", ""), url);
        assert_eq!(link("", url, ""), url);
        assert_eq!(link("", &format!("Worth it:\n{url}."), ""), url);
        assert_eq!(link("", &format!("Look (see {url})!"), ""), url);
        assert_eq!(link("", "no link", &format!("Page {url}")), url);
        let wiki = "https://en.wikipedia.org/wiki/Rust_(fungus)";
        assert_eq!(link("", wiki, ""), wiki);
        assert_eq!(link("", &format!("«{wiki}»"), ""), wiki);
        assert_eq!(link("about:blank", "", ""), "");
        assert_eq!(link("javascript:alert(1)", "plain text", ""), "");
    }

    #[test]
    fn countdowns() {
        let h = SignedDuration::from_hours;
        let m = SignedDuration::from_mins;
        assert_eq!(countdown(m(5)), ("countdown-hours", "expires-in-hours", 1));
        assert_eq!(countdown(m(90)), ("countdown-hours", "expires-in-hours", 2));
        assert_eq!(
            countdown(h(23)),
            ("countdown-hours", "expires-in-hours", 23)
        );
        assert_eq!(
            countdown(m(23 * 60 + 40)),
            ("countdown-days", "expires-in", 1)
        );
        assert_eq!(countdown(h(35)), ("countdown-days", "expires-in", 1));
        assert_eq!(countdown(h(37)), ("countdown-days", "expires-in", 2));
        assert_eq!(
            countdown(h(13 * 24 + 23)),
            ("countdown-days", "expires-in", 14)
        );
    }

    #[test]
    fn wanted_statuses() {
        use Reason::*;
        assert_eq!(wanted(Status::Archived, Some(Read)), Ok(Some(Read)));
        assert_eq!(
            wanted(Status::Archived, Some(NotInteresting)),
            Ok(Some(NotInteresting))
        );
        assert_eq!(wanted(Status::Unread, None), Ok(None));
        assert!(wanted(Status::Archived, None).is_err());
        assert!(wanted(Status::Archived, Some(Expired)).is_err());
        assert!(wanted(Status::Unread, Some(Read)).is_err());
    }

    #[test]
    fn ttls() {
        let none = (None, None, None);
        let defaults = Instance::default();
        assert_eq!(
            ttl_days(Importance::Must, (Some(1), Some(1), Some(1)), &defaults),
            None
        );
        assert_eq!(ttl_days(Importance::High, none, &defaults), Some(30));
        assert_eq!(ttl_days(Importance::Normal, none, &defaults), Some(14));
        assert_eq!(ttl_days(Importance::Low, none, &defaults), Some(5));
        assert_eq!(
            ttl_days(Importance::Normal, (None, Some(3), None), &defaults),
            Some(3)
        );
    }

    #[test]
    fn tags_go_under_their_letter() {
        assert_eq!(index_letter("écologie"), 'E');
        assert_eq!(index_letter("rust"), 'R');
        assert_eq!(index_letter("3d"), '#');
        assert!(unaccented("été") < unaccented("etude"));
    }

    #[test]
    fn tags_are_cleaned() {
        let t = |v: &[&str]| tags(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(
            t(&[" NLP", "nlp", "", "Distillation "]),
            Ok(vec!["nlp".into(), "distillation".into()])
        );
        assert_eq!(t(&[&"x".repeat(51)]), Err("error-tags"));
        let many: Vec<String> = (0..21).map(|i| i.to_string()).collect();
        assert_eq!(tags(many), Err("error-tags"));
    }
}
