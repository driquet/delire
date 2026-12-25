//! My data as one JSON file, over REST; Settings links to it.

use std::collections::HashMap;

use axum::{
    Json,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
};
use jiff::tz::TimeZone;
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    app::AppState,
    auth::User,
    items::{self, Importance, ItemType, ItemView, Reason, Status},
    lists::{ListView, my_lists},
    sources::{self, SourceView},
    web::Result,
};

/// Raised when a field changes meaning or goes away, not when one is added.
const VERSION: u32 = 1;

/// Every list I am a member of, with its items and what I did with them.
#[derive(Serialize, ToSchema)]
pub struct Export {
    /// The format of this file: 1.
    version: u32,
    exported_at: String,
    /// In the order I joined them.
    lists: Vec<ExportedList>,
}

#[derive(Serialize, ToSchema)]
struct ExportedList {
    #[serde(flatten)]
    list: ListView,
    /// The feeds délire reads into it; null unless I am an owner, who alone sees them.
    sources: Option<Vec<ExportedSource>>,
    /// Newest first, archived and expired ones included.
    items: Vec<ExportedItem>,
}

/// What it takes to add the source again.
#[derive(Serialize, ToSchema)]
struct ExportedSource {
    url: String,
    name: String,
    importance: Importance,
    tags: Vec<String>,
    created_at: String,
}

impl From<SourceView> for ExportedSource {
    fn from(source: SourceView) -> Self {
        ExportedSource {
            url: source.url,
            name: source.name,
            importance: source.importance,
            tags: source.tags,
            created_at: source.created_at,
        }
    }
}

/// An item with my status, favourite and note. Its fields are named one by one, so that nothing
/// added to the API ends up in a file by accident.
#[derive(Serialize, ToSchema)]
struct ExportedItem {
    id: String,
    /// As submitted.
    url: String,
    title: String,
    #[serde(rename = "type")]
    kind: ItemType,
    source: Option<String>,
    importance: Importance,
    why: Option<String>,
    summary: Option<String>,
    tags: Vec<String>,
    /// Minutes: how long a video lasts, or the reading time of anything else.
    read_minutes: Option<i64>,
    image_url: Option<String>,
    /// Null for must.
    expires_at: Option<String>,
    created_at: String,
    updated_at: String,
    /// My status.
    status: Status,
    /// Why I archived it (`read`, `not_interesting`), or `expired`; null unless archived.
    reason: Option<Reason>,
    /// When the item expires for me; null for must.
    deadline: Option<String>,
    /// When I archived it, or its deadline if it expired; null unless archived.
    archived_at: Option<String>,
    /// Whether I starred it.
    favourite: bool,
    /// My note on it.
    note: Option<String>,
    /// How many times I snoozed it.
    snoozes: i64,
}

impl From<ItemView> for ExportedItem {
    fn from(view: ItemView) -> Self {
        let item = view.item;
        ExportedItem {
            id: item.id,
            url: item.url,
            title: item.title,
            kind: item.kind,
            source: item.source,
            importance: item.importance,
            why: item.why,
            summary: item.summary,
            tags: item.tags,
            read_minutes: item.read_minutes,
            image_url: item.image_url,
            expires_at: item.expires_at,
            created_at: item.created_at,
            updated_at: item.updated_at,
            status: view.status,
            reason: view.reason,
            deadline: view.deadline,
            archived_at: view.archived_at,
            favourite: view.favourite,
            note: view.note,
            snoozes: view.snoozes,
        }
    }
}

/// My data as one JSON file: every list I am a member of, all its items, and my status,
/// favourite and note on each, and the sources of the lists I own. Nothing about other members.
#[utoipa::path(get, path = "/api/v1/export", tag = "account", responses(
    (status = OK, body = Export, description = "Sent as a file to save, `delire-<date>.json`"),
    (status = UNAUTHORIZED, description = "Not logged in"),
))]
pub async fn get_export(State(state): State<AppState>, user: User) -> Result<Response> {
    let now = state.clock.now();
    let lists = my_lists(&state.db, &user.id).await?;
    let mut by_list: HashMap<String, Vec<ExportedItem>> = HashMap::new();
    for view in items::all(&state.db, &user.id, now).await? {
        let list_id = view.item.list_id.clone();
        by_list.entry(list_id).or_default().push(view.into());
    }
    let mut sources = sources::of_owner(&state.db, &user.id).await?;
    let export = Export {
        version: VERSION,
        exported_at: now.to_string(),
        lists: lists
            .into_iter()
            .map(|list| ExportedList {
                sources: sources
                    .remove(&list.id)
                    .map(|s| s.into_iter().map(ExportedSource::from).collect()),
                items: by_list.remove(&list.id).unwrap_or_default(),
                list,
            })
            .collect(),
    };
    let today = now.to_zoned_datetime(TimeZone::get(&user.timezone).unwrap_or(TimeZone::UTC));
    let file = today
        .strftime("attachment; filename=\"delire-%Y-%m-%d.json\"")
        .to_string();
    let headers = [
        (header::CONTENT_DISPOSITION, file),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((headers, Json(export)).into_response())
}
