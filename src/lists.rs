//! Lists: creating, renaming, setting TTLs, sharing and deleting, over REST and HTML.

use std::collections::HashMap;

use askama::Template;
use axum::{
    Form, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use jiff::{Timestamp, civil::Date};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::{SqliteConnection, SqliteExecutor, SqlitePool};
use ulid::Ulid;
use utoipa::{
    ToSchema,
    openapi::{
        Object, ObjectBuilder,
        schema::{SchemaType, Type},
    },
};

use crate::{
    account::ApiError,
    alerts,
    app::AppState,
    atom,
    auth::{self, User},
    focus::{self, Focus, FocusForm},
    i18n::Lang,
    items::{Importance, Permission, access, api_error, text},
    sources::{self, Outcomes, SourceForm, SourceView},
    stats::{self, ListStats},
    web::{Ctx, Result, render},
};

/// A list, with my permission on it.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct ListView {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// Days; null means the instance default.
    pub ttl_high_days: Option<i64>,
    pub ttl_normal_days: Option<i64>,
    pub ttl_low_days: Option<i64>,
    pub created_at: String,
    #[schema(schema_with = icon_schema)]
    pub icon: Option<String>,
    pub permission: Permission,
}

impl ListView {
    pub fn writable(&self) -> bool {
        self.permission >= Permission::Editor
    }

    pub fn owned(&self) -> bool {
        self.permission == Permission::Owner
    }
}

/// A list, with what to look for in it at the moment.
#[derive(Debug, Serialize, ToSchema)]
pub struct ListDetail {
    #[serde(flatten)]
    list: ListView,
    /// What to look for until a day, on top of the description: all of them apply, the first to
    /// end first. Those that are over are left out.
    focuses: Vec<Focus>,
}

/// Whether I own these lists, their heading's translation key, and the lists.
pub type ListGroup<'a, T> = (bool, &'static str, Vec<&'a T>);

/// My lists (I am an owner), then the ones shared with me.
pub fn groups<T>(lists: &[T], view: impl Fn(&T) -> &ListView) -> [ListGroup<'_, T>; 2] {
    let (mine, shared) = lists.iter().partition(|l| view(l).owned());
    [(true, "lists-mine", mine), (false, "lists-shared", shared)]
}

macro_rules! select_lists {
    ($rest:literal) => {
        concat!(
            "SELECT l.id, l.name, l.description, l.ttl_high_days, l.ttl_normal_days, \
             l.ttl_low_days, l.created_at, l.icon, m.permission FROM lists l \
             JOIN memberships m ON m.list_id = l.id AND m.user_id = ?1 ",
            $rest
        )
    };
}

/// `user_id`'s lists, the default one (the first joined) first.
pub async fn my_lists(db: impl SqliteExecutor<'_>, user_id: &str) -> sqlx::Result<Vec<ListView>> {
    sqlx::query_as(select_lists!("ORDER BY m.created_at, l.id"))
        .bind(user_id)
        .fetch_all(db)
        .await
}

/// `lists`, which are `user`'s, with their focuses.
async fn detailed(
    state: &AppState,
    user: &User,
    lists: Vec<ListView>,
) -> sqlx::Result<Vec<ListDetail>> {
    let mut focuses = focus::of_user(&state.db, user, state.clock.now()).await?;
    let lists = lists.into_iter().map(|list| ListDetail {
        focuses: focuses.remove(&list.id).unwrap_or_default(),
        list,
    });
    Ok(lists.collect())
}

/// List `id` of `user`, for the API.
async fn list_json(state: &AppState, user: &User, id: &str) -> Result<Json<ListDetail>> {
    let list = my_list(&state.db, &user.id, id).await?;
    Ok(Json(detailed(state, user, vec![list]).await?.remove(0)))
}

async fn my_list(db: &SqlitePool, user_id: &str, id: &str) -> sqlx::Result<ListView> {
    sqlx::query_as(select_lists!("WHERE l.id = ?2"))
        .bind(user_id)
        .bind(id)
        .fetch_one(db)
        .await
}

const ICONS: &str = include_str!("../assets/list-icons.svg");

/// The names of the icons a list can have, in the order the picker shows them. To add one: its
/// `<symbol>` in `assets/list-icons.svg` and its label, `icon-<name>`, in each language.
pub fn icons() -> impl Iterator<Item = &'static str> {
    ICONS
        .split("<symbol id=\"")
        .skip(1)
        .filter_map(|symbol| symbol.split('"').next())
}

/// A list's icon in the OpenAPI document, with the names it can take.
fn icon_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(SchemaType::from_iter([Type::String, Type::Null]))
        .description(Some(
            "Shown before the list's name to all its members; null for none",
        ))
        .enum_values(Some(
            icons()
                .map(serde_json::Value::from)
                .chain([serde_json::Value::Null]),
        ))
        .build()
}

/// A list's own settings, checked.
pub(crate) struct Settings {
    pub(crate) name: String,
    description: Option<String>,
    ttl: [Option<i64>; 3],
    icon: Option<String>,
}

impl Settings {
    /// The error is the translation key of what was refused.
    pub(crate) fn new(
        name: Option<String>,
        description: Option<String>,
        ttl: [Option<i64>; 3],
        icon: Option<String>,
    ) -> std::result::Result<Self, &'static str> {
        let name = text(name, 100).ok().flatten().ok_or("error-list-name")?;
        // A form sends its line breaks as CRLF, the API as LF: one text, one length.
        let description = description.map(|d| d.replace("\r\n", "\n"));
        let description = text(description, 5000).map_err(|_| "error-list-description")?;
        if ttl.iter().flatten().any(|d| !(1..=3650).contains(d)) {
            return Err("error-ttl");
        }
        let icon = icon.filter(|i| !i.is_empty());
        if icon.as_deref().is_some_and(|i| !icons().any(|n| n == i)) {
            return Err("error-list-icon");
        }
        Ok(Settings {
            name,
            description,
            ttl,
            icon,
        })
    }
}

/// Creates a list with `user_id` as its owner; returns its id.
pub async fn insert(
    conn: &mut SqliteConnection,
    user_id: &str,
    name: &str,
    now: Timestamp,
) -> sqlx::Result<String> {
    let id = Ulid::generate().to_string();
    sqlx::query("INSERT INTO lists (id, name, created_at) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(name)
        .bind(now.to_string())
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (list_id, user_id, permission, created_at) \
         VALUES (?, ?, 'owner', ?)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(now.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

/// Stores `settings` on list `id`.
async fn save(conn: &mut SqliteConnection, id: &str, settings: &Settings) -> sqlx::Result<()> {
    let [high, normal, low] = settings.ttl;
    sqlx::query(
        "UPDATE lists SET name = ?, description = ?, ttl_high_days = ?, ttl_normal_days = ?, \
         ttl_low_days = ?, icon = ? WHERE id = ?",
    )
    .bind(&settings.name)
    .bind(&settings.description)
    .bind(high)
    .bind(normal)
    .bind(low)
    .bind(&settings.icon)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Changes list `id` to `settings`.
async fn change(db: &SqlitePool, id: &str, settings: &Settings) -> sqlx::Result<()> {
    save(&mut *db.acquire().await?, id, settings).await?;
    tracing::info!(list = id, "list changed");
    Ok(())
}

/// Creates a list with `settings`, owned by `user_id`; returns its id.
pub(crate) async fn create_in(
    conn: &mut SqliteConnection,
    user_id: &str,
    settings: &Settings,
    now: Timestamp,
) -> sqlx::Result<String> {
    let id = insert(&mut *conn, user_id, &settings.name, now).await?;
    save(conn, &id, settings).await?;
    Ok(id)
}

async fn create(state: &AppState, user_id: &str, settings: &Settings) -> anyhow::Result<String> {
    let mut tx = state.db.begin().await?;
    let id = create_in(&mut tx, user_id, settings, state.clock.now()).await?;
    tx.commit().await?;
    tracing::info!(list = id, "list created");
    Ok(id)
}

/// Deletes list `id` with its items, every member's status, favourite and note, and memberships
/// (foreign key cascades), and the alerts leading to it.
pub(crate) async fn delete_in(conn: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM lists WHERE id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    alerts::forget(conn, None, &list_url(id)).await
}

async fn delete_list(db: &SqlitePool, id: &str) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    delete_in(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!(list = id, "list deleted");
    Ok(())
}

/// The list page, where alerts about a list lead.
pub(crate) fn list_url(id: &str) -> String {
    Tab::General.url(id)
}

/// The tabs of a list's page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    General,
    Members,
    /// For owners.
    Sources,
    Follow,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::General, Tab::Members, Tab::Sources, Tab::Follow];

    /// The address of this tab for list `id`.
    pub(crate) fn url(self, id: &str) -> String {
        match self {
            Tab::General => format!("/lists/{id}"),
            Tab::Members => format!("/lists/{id}/members"),
            Tab::Sources => format!("/lists/{id}/sources"),
            Tab::Follow => format!("/lists/{id}/feed"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::General => "list-general",
            Tab::Members => "members-title",
            Tab::Sources => "sources-title",
            Tab::Follow => "list-follow",
        }
    }
}

/// A member of a list.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct MemberView {
    pub user_id: String,
    /// Not unique.
    pub display_name: String,
    /// Null unless I own the list.
    pub email: Option<String>,
    pub permission: Permission,
    /// When they joined.
    pub created_at: String,
}

/// The members of list `id` as `me` sees them, in the order they joined.
async fn members(db: &SqlitePool, id: &str, me: &User) -> sqlx::Result<Vec<MemberView>> {
    sqlx::query_as(
        "SELECT m.user_id, u.display_name, m.permission, m.created_at, \
         CASE WHEN EXISTS (SELECT 1 FROM memberships o WHERE o.list_id = ?1 AND o.user_id = ?2 \
         AND o.permission = 'owner') THEN u.email END AS email \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.list_id = ?1 ORDER BY m.created_at, m.user_id",
    )
    .bind(id)
    .bind(&me.id)
    .fetch_all(db)
    .await
}

/// A refused change: the status to answer, and the translation key of why.
pub(crate) type Refused = (StatusCode, &'static str);

/// Whether user `user_id` is a member of list `id`.
async fn is_member(db: &SqlitePool, id: &str, user_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships WHERE list_id = ? AND user_id = ?)",
    )
    .bind(id)
    .bind(user_id)
    .fetch_one(db)
    .await
}

/// SQL that holds unless the change takes away list `?1`'s last owner: the member changed,
/// `?2`, is not an owner, or another owner remains. Checked in the same statement as the
/// change, so two owners leaving at once cannot both succeed.
macro_rules! keeps_an_owner {
    () => {
        "(m.permission != 'owner' OR (SELECT COUNT(*) FROM memberships o \
          WHERE o.list_id = ?1 AND o.permission = 'owner' AND o.user_id != ?2) > 0)"
    };
}

/// Adds the user with that email to list `id` at `permission`, on behalf of `by`, and leaves them
/// an alert in their language. Returns their id. An unknown address is said to be one: a typo would
/// otherwise go unnoticed.
async fn add_member(
    state: &AppState,
    by: &User,
    id: &str,
    email: &str,
    permission: Permission,
) -> anyhow::Result<std::result::Result<String, Refused>> {
    let user: Option<(String, Lang)> =
        sqlx::query_as("SELECT id, language FROM users WHERE email = ?")
            .bind(email.trim().to_lowercase())
            .fetch_optional(&state.db)
            .await?;
    let Some((user_id, lang)) = user else {
        return Ok(Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "error-no-such-user",
        )));
    };
    let now = state.clock.now();
    let mut tx = state.db.begin().await?;
    let added = sqlx::query(
        "INSERT INTO memberships (list_id, user_id, permission, created_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&user_id)
    .bind(permission)
    .bind(now.to_string())
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() == 0 {
        return Ok(Err((StatusCode::CONFLICT, "error-already-member")));
    }
    let (list,): (String,) = sqlx::query_as("SELECT name FROM lists WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let message = lang.t_args(
        "alert-added-to-list",
        &[("actor", &by.display_name), ("list", &list)],
    );
    alerts::add(&mut tx, &user_id, &message, Some(&list_url(id)), now).await?;
    tx.commit().await?;
    tracing::info!(list = id, member = user_id, ?permission, "member added");
    Ok(Ok(user_id))
}

/// Sets member `user_id`'s permission on list `id`. Refused for a non-member (404) and for
/// demoting the last owner (409).
async fn set_permission(
    db: &SqlitePool,
    id: &str,
    user_id: &str,
    permission: Permission,
) -> sqlx::Result<std::result::Result<(), Refused>> {
    if !is_member(db, id, user_id).await? {
        return Ok(Err((StatusCode::NOT_FOUND, "error-not-member")));
    }
    let changed = sqlx::query(concat!(
        "UPDATE memberships AS m SET permission = ?3 WHERE m.list_id = ?1 AND m.user_id = ?2 \
         AND (?3 = 'owner' OR ",
        keeps_an_owner!(),
        ")"
    ))
    .bind(id)
    .bind(user_id)
    .bind(permission)
    .execute(db)
    .await?;
    Ok(match changed.rows_affected() {
        0 => Err((StatusCode::CONFLICT, "error-last-owner")),
        _ => {
            tracing::info!(list = id, member = user_id, ?permission, "permission set");
            Ok(())
        }
    })
}

/// Takes member `user_id` off list `id`, with their statuses, favourites and notes on its
/// items and their alerts about it. Refused for a non-member (404) and for the last owner (409).
async fn remove_member(
    db: &SqlitePool,
    id: &str,
    user_id: &str,
) -> sqlx::Result<std::result::Result<(), Refused>> {
    if !is_member(db, id, user_id).await? {
        return Ok(Err((StatusCode::NOT_FOUND, "error-not-member")));
    }
    let mut tx = db.begin().await?;
    let removed = sqlx::query(concat!(
        "DELETE FROM memberships AS m WHERE m.list_id = ?1 AND m.user_id = ?2 AND ",
        keeps_an_owner!()
    ))
    .bind(id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    if removed.rows_affected() == 0 {
        return Ok(Err((StatusCode::CONFLICT, "error-last-owner")));
    }
    sqlx::query(
        "DELETE FROM statuses WHERE user_id = ? AND item_id IN (SELECT id FROM items WHERE list_id = ?)",
    )
    .bind(user_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    alerts::forget(&mut tx, Some(user_id), &list_url(id)).await?;
    tx.commit().await?;
    tracing::info!(list = id, member = user_id, "member removed");
    Ok(Ok(()))
}

/// Whether `user` may take `user_id` off list `id`: owners remove anyone, any member leaves.
/// The error is the status to answer.
async fn may_remove(
    db: &SqlitePool,
    user: &User,
    id: &str,
    user_id: &str,
) -> sqlx::Result<std::result::Result<(), StatusCode>> {
    let leaving = user_id == user.id;
    let need = if leaving {
        Permission::Viewer
    } else {
        Permission::Owner
    };
    Ok(access(db, id, &user.id, need).await?.map(|_| ()))
}

/// A list to create. Only `name` is required.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewList {
    pub name: String,
    pub description: Option<String>,
    /// Days, 1 to 3650; absent means the instance default.
    pub ttl_high_days: Option<i64>,
    pub ttl_normal_days: Option<i64>,
    pub ttl_low_days: Option<i64>,
    #[schema(schema_with = icon_schema)]
    pub icon: Option<String>,
}

/// Fields to change: absent fields are kept, null clears the description or the icon, or puts a
/// TTL back to the instance default. A TTL change applies to items added afterwards.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct ListPatch {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub ttl_high_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub ttl_normal_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub ttl_low_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(schema_with = icon_schema)]
    pub icon: Option<Option<String>>,
}

/// A field that is present, null or not: `serde(default)` leaves absent ones None.
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// My lists, with my permission; the default one first.
#[utoipa::path(get, path = "/api/v1/lists", tag = "lists",
    responses(
        (status = OK, body = Vec<ListDetail>),
        (status = UNAUTHORIZED, description = "Not logged in"),
    ))]
pub async fn list_lists(State(state): State<AppState>, user: User) -> Result {
    let lists = my_lists(&state.db, &user.id).await?;
    Ok(Json(detailed(&state, &user, lists).await?).into_response())
}

/// Create a list; I become its owner.
#[utoipa::path(post, path = "/api/v1/lists", tag = "lists",
    request_body = NewList,
    responses(
        (status = CREATED, body = ListDetail),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Missing CSRF token"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
    ))]
pub async fn create_list(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Json(new): Json<NewList>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let ttl = [new.ttl_high_days, new.ttl_normal_days, new.ttl_low_days];
    let settings = match Settings::new(Some(new.name), new.description, ttl, new.icon) {
        Ok(s) => s,
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    let id = create(&state, &user.id, &settings).await?;
    let list = list_json(&state, &user, &id).await?;
    Ok((StatusCode::CREATED, list).into_response())
}

/// One of my lists.
#[utoipa::path(get, path = "/api/v1/lists/{id}", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    responses(
        (status = OK, body = ListDetail),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
    ))]
pub async fn get_list(State(state): State<AppState>, user: User, Path(id): Path<String>) -> Result {
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    Ok(list_json(&state, &user, &id).await?.into_response())
}

/// Rename a list, change its description, its icon or its TTLs (owners only).
#[utoipa::path(patch, path = "/api/v1/lists/{id}", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    request_body = ListPatch,
    responses(
        (status = OK, body = ListDetail),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
    ))]
pub async fn patch_list(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(patch): Json<ListPatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let list = my_list(&state.db, &user.id, &id).await?;
    let ttl = [
        patch.ttl_high_days.unwrap_or(list.ttl_high_days),
        patch.ttl_normal_days.unwrap_or(list.ttl_normal_days),
        patch.ttl_low_days.unwrap_or(list.ttl_low_days),
    ];
    let settings = match Settings::new(
        Some(patch.name.unwrap_or(list.name)),
        patch.description.unwrap_or(list.description),
        ttl,
        patch.icon.unwrap_or(list.icon),
    ) {
        Ok(s) => s,
        Err(key) => return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    };
    change(&state.db, &id, &settings).await?;
    Ok(list_json(&state, &user, &id).await?.into_response())
}

/// Delete a list with its items and every member's status, favourite and note (owners only).
#[utoipa::path(delete, path = "/api/v1/lists/{id}", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
    ))]
pub async fn remove_list(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    delete_list(&state.db, &id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// A member to add. `permission` defaults to `viewer`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewMember {
    /// Their whole email address.
    pub email: String,
    pub permission: Option<Permission>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemberPatch {
    pub permission: Permission,
}

/// The members of a list and their permissions.
#[utoipa::path(get, path = "/api/v1/lists/{id}/members", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    responses(
        (status = OK, body = Vec<MemberView>),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
    ))]
pub async fn list_members(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
) -> Result {
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Viewer).await? {
        return Ok(status.into_response());
    }
    Ok(Json(members(&state.db, &id, &user).await?).into_response())
}

/// One member, after a change.
async fn member_json(db: &SqlitePool, id: &str, me: &User, user_id: &str) -> Result {
    let all = members(db, id, me).await?;
    let member = all.into_iter().find(|m| m.user_id == user_id);
    Ok(Json(member).into_response())
}

/// Add a user to a list by email (owners only). There is no invitation: they are a member
/// at once, with every item still within its expiry unread, and see an alert on their next visit.
#[utoipa::path(post, path = "/api/v1/lists/{id}/members", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    request_body = NewMember,
    responses(
        (status = CREATED, body = MemberView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = CONFLICT, description = "Already a member", body = ApiError),
        (status = UNPROCESSABLE_ENTITY, description = "No such user", body = ApiError),
    ))]
pub async fn post_member(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(new): Json<NewMember>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let permission = new.permission.unwrap_or(Permission::Viewer);
    let added = match add_member(&state, &user, &id, &new.email, permission).await? {
        Ok(user_id) => user_id,
        Err((status, key)) => return Ok(api_error(status, key)),
    };
    let member = member_json(&state.db, &id, &user, &added).await?;
    Ok((StatusCode::CREATED, member).into_response())
}

/// Change a member's permission (owners only). A list keeps at least one owner.
#[utoipa::path(patch, path = "/api/v1/lists/{id}/members/{user_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("user_id" = String, Path, description = "The member's user id"),
    ),
    request_body = MemberPatch,
    responses(
        (status = OK, body = MemberView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or member", body = ApiError),
        (status = CONFLICT, description = "The last owner", body = ApiError),
    ))]
pub async fn patch_member(
    State(state): State<AppState>,
    user: User,
    Path((id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(patch): Json<MemberPatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    if let Err((status, key)) = set_permission(&state.db, &id, &user_id, patch.permission).await? {
        return Ok(api_error(status, key));
    }
    member_json(&state.db, &id, &user, &user_id).await
}

/// Take a member off a list (owners), or leave it (my own id). Deletes their statuses,
/// favourites and notes on its items. The last owner cannot leave.
#[utoipa::path(delete, path = "/api/v1/lists/{id}/members/{user_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("user_id" = String, Path, description = "The member's user id; mine to leave"),
    ),
    responses(
        (status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or member", body = ApiError),
        (status = CONFLICT, description = "The last owner", body = ApiError),
    ))]
pub async fn delete_member(
    State(state): State<AppState>,
    user: User,
    Path((id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = may_remove(&state.db, &user, &id, &user_id).await? {
        return Ok(status.into_response());
    }
    if let Err((status, key)) = remove_member(&state.db, &id, &user_id).await? {
        return Ok(api_error(status, key));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The create and settings forms. Every field is text, as browsers send it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ListForm {
    csrf: String,
    name: String,
    description: String,
    ttl_high_days: String,
    ttl_normal_days: String,
    ttl_low_days: String,
    /// Empty for none.
    icon: String,
}

impl ListForm {
    /// The name of the icon picked, or of none.
    fn icon_key(&self) -> String {
        match self.icon.as_str() {
            "" => "icon-none".into(),
            name => format!("icon-{name}"),
        }
    }

    fn from_list(list: &ListView) -> Self {
        let days = |d: Option<i64>| d.map(|d| d.to_string()).unwrap_or_default();
        ListForm {
            name: list.name.clone(),
            description: list.description.clone().unwrap_or_default(),
            ttl_high_days: days(list.ttl_high_days),
            ttl_normal_days: days(list.ttl_normal_days),
            ttl_low_days: days(list.ttl_low_days),
            icon: list.icon.clone().unwrap_or_default(),
            ..ListForm::default()
        }
    }

    fn settings(&self) -> std::result::Result<Settings, &'static str> {
        let days = |d: &str| match d.trim() {
            "" => Ok(None),
            d => d.parse().map(Some).map_err(|_| "error-ttl"),
        };
        let ttl = [
            days(&self.ttl_high_days)?,
            days(&self.ttl_normal_days)?,
            days(&self.ttl_low_days)?,
        ];
        Settings::new(
            Some(self.name.clone()),
            Some(self.description.clone()),
            ttl,
            Some(self.icon.clone()),
        )
    }
}

#[derive(Template)]
#[template(path = "lists.html")]
struct ListsPage {
    /// Its sidebar has my lists.
    ctx: Ctx,
    /// How many members each list has, by list id.
    members: HashMap<String, i64>,
    form: ListForm,
    error: Option<&'static str>,
}

impl ListsPage {
    /// The line under a list's name: my permission if I do not own it, then what it holds.
    fn facts(&self, list: &ListView, unread: &usize) -> String {
        let lang = self.ctx.lang;
        let members = self.members.get(&list.id).copied().unwrap_or(0);
        let facts = [
            (!list.owned()).then(|| lang.t(list.permission.key())),
            (*unread > 0).then(|| lang.t_n("summary-unread", *unread as i64)),
            (members > 1).then(|| lang.t_n("list-members", members)),
        ];
        facts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
}

#[derive(Template)]
#[template(path = "list.html")]
struct ListPage {
    ctx: Ctx,
    tab: Tab,
    list: ListView,
    form: ListForm,
    members: Vec<MemberView>,
    /// How many owners the list has: the last one cannot leave or be demoted.
    owners: usize,
    /// My user id.
    me: String,
    /// Why the tab's form was refused.
    error: Option<&'static str>,
    /// Empty unless I am an owner.
    sources: Vec<SourceView>,
    /// By source id. Empty but on the Sources tab.
    outcomes: HashMap<String, Outcomes>,
    source_form: SourceForm,
    /// When I made my feed address, if I have one.
    feed: Option<String>,
    /// The address just made, shown this once.
    new_feed: Option<String>,
    focuses: Vec<Focus>,
    /// The first and last days a focus can end.
    focus_days: (Date, Date),
    /// The new focus refused.
    focus_form: Option<FocusForm>,
    /// The first day of the statistics, and what they say. Only on the General tab.
    stats: Option<(String, Vec<ListStats>)>,
}

/// Importance code and name, the days typed, the days that apply, the instance's.
type Ttl<'a> = (&'static str, &'static str, &'a str, i64, i64);

impl ListPage {
    /// The tabs I can open.
    fn tabs(&self) -> impl Iterator<Item = Tab> {
        let owned = self.list.owned();
        Tab::ALL
            .into_iter()
            .filter(move |tab| owned || *tab != Tab::Sources)
    }

    /// Whether the last check of a source failed.
    fn failing(&self) -> bool {
        self.sources.iter().any(|s| s.error.is_some())
    }

    fn ttls(&self) -> [Ttl<'_>; 3] {
        let (form, list, instance) = (&self.form, &self.list, &self.ctx.instance);
        [
            (
                "high",
                "importance-high",
                &form.ttl_high_days,
                list.ttl_high_days.unwrap_or(instance.ttl_high_days),
                instance.ttl_high_days,
            ),
            (
                "normal",
                "importance-normal",
                &form.ttl_normal_days,
                list.ttl_normal_days.unwrap_or(instance.ttl_normal_days),
                instance.ttl_normal_days,
            ),
            (
                "low",
                "importance-low",
                &form.ttl_low_days,
                list.ttl_low_days.unwrap_or(instance.ttl_low_days),
                instance.ttl_low_days,
            ),
        ]
    }
}

async fn lists_page(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    form: ListForm,
    error: Option<&'static str>,
) -> Result {
    let page = ListsPage {
        members: sqlx::query_as::<_, (String, i64)>(
            "SELECT list_id, COUNT(*) FROM memberships WHERE list_id IN \
             (SELECT list_id FROM memberships WHERE user_id = ?) GROUP BY list_id",
        )
        .bind(&user.id)
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .collect(),
        ctx,
        form,
        error,
    };
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    Ok((status, render(page)).into_response())
}

/// My lists, and the form to create one.
pub async fn lists(State(state): State<AppState>, user: User, ctx: Ctx) -> Result {
    lists_page(&state, &user, ctx, ListForm::default(), None).await
}

pub async fn create_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<ListForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match form.settings() {
        Ok(settings) => {
            let id = create(&state, &user.id, &settings).await?;
            Ok(Redirect::to(&format!("/?list={id}")).into_response())
        }
        Err(key) => lists_page(&state, &user, ctx, form, Some(key)).await,
    }
}

/// What a list's page shows besides the list, after a form was sent.
#[derive(Default)]
pub(crate) struct Sent {
    /// Where the form is.
    pub(crate) tab: Tab,
    /// The settings refused.
    pub(crate) form: Option<ListForm>,
    /// Why the form was refused.
    pub(crate) error: Option<Refused>,
    /// The new focus refused.
    pub(crate) focus: Option<FocusForm>,
    /// The source refused.
    pub(crate) source: SourceForm,
    /// The feed address just made.
    pub(crate) new_feed: Option<String>,
}

impl Sent {
    fn member_refused(refused: Refused) -> Self {
        Sent {
            tab: Tab::Members,
            error: Some(refused),
            ..Sent::default()
        }
    }
}

/// List `id`'s page after a focus was refused, with what was typed for a new one.
pub(crate) async fn focus_refused(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    id: &str,
    form: Option<FocusForm>,
    key: &'static str,
) -> Result {
    let sent = Sent {
        focus: form,
        error: Some((StatusCode::UNPROCESSABLE_ENTITY, key)),
        ..Sent::default()
    };
    list_page(state, user, ctx, id, sent).await
}

/// List `id`'s page after a source was refused, with what was typed.
pub(crate) async fn source_refused(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    id: &str,
    form: SourceForm,
    refused: Refused,
) -> Result {
    let sent = Sent {
        tab: Tab::Sources,
        source: form,
        error: Some(refused),
        ..Sent::default()
    };
    list_page(state, user, ctx, id, sent).await
}

/// A tab of list `id`'s page, with the settings form filled from what was sent or else from the list.
pub(crate) async fn list_page(
    state: &AppState,
    user: &User,
    ctx: Ctx,
    id: &str,
    sent: Sent,
) -> Result {
    let Sent {
        tab,
        form,
        error,
        focus,
        source,
        new_feed,
    } = sent;
    let now = state.clock.now();
    let list = my_list(&state.db, &user.id, id).await?;
    let sources = if list.owned() {
        sources::of_list(&state.db, id).await?
    } else {
        Vec::new()
    };
    let outcomes = if list.owned() && tab == Tab::Sources {
        sources::outcomes(&state.db, id, now).await?
    } else {
        HashMap::new()
    };
    let stats = if tab == Tab::General {
        let (day, since) = stats::last_month(user, now)?;
        let stats = stats::of_list(&state.db, id, since, now).await?;
        Some((day.to_string(), stats))
    } else {
        None
    };
    let status = error.map_or(StatusCode::OK, |(status, _)| status);
    let members = members(&state.db, id, user).await?;
    let page = ListPage {
        ctx,
        tab,
        sources,
        outcomes,
        source_form: source,
        feed: atom::created_at(&state.db, id, &user.id).await?,
        new_feed,
        focuses: focus::of_user(&state.db, user, now)
            .await?
            .remove(id)
            .unwrap_or_default(),
        focus_days: focus::days(user, now),
        focus_form: focus,
        stats,
        form: form.unwrap_or_else(|| ListForm::from_list(&list)),
        list,
        owners: members
            .iter()
            .filter(|m| m.permission == Permission::Owner)
            .count(),
        members,
        me: user.id.clone(),
        error: error.map(|(_, key)| key),
    };
    Ok((status, render(page)).into_response())
}

async fn open_tab(state: AppState, user: User, ctx: Ctx, id: String, tab: Tab) -> Result {
    let needed = match tab {
        Tab::Sources => Permission::Owner,
        _ => Permission::Viewer,
    };
    if let Err(status) = access(&state.db, &id, &user.id, needed).await? {
        return Ok(status.into_response());
    }
    let sent = Sent {
        tab,
        ..Sent::default()
    };
    list_page(&state, &user, ctx, &id, sent).await
}

/// A list's settings: editable by its owners, shown to its other members.
pub async fn general_tab(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    open_tab(state, user, ctx, id, Tab::General).await
}

pub async fn members_tab(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    open_tab(state, user, ctx, id, Tab::Members).await
}

pub async fn sources_tab(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    open_tab(state, user, ctx, id, Tab::Sources).await
}

pub async fn follow_tab(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    open_tab(state, user, ctx, id, Tab::Follow).await
}

pub async fn save_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<ListForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    match form.settings() {
        Ok(settings) => {
            change(&state.db, &id, &settings).await?;
            Ok(Redirect::to(&format!("/lists/{id}?saved")).into_response())
        }
        Err(key) => {
            let sent = Sent {
                form: Some(form),
                error: Some((StatusCode::UNPROCESSABLE_ENTITY, key)),
                ..Sent::default()
            };
            list_page(&state, &user, ctx, &id, sent).await
        }
    }
}

#[derive(Deserialize)]
pub struct CsrfForm {
    #[serde(default)]
    pub(crate) csrf: String,
}

pub async fn delete_form(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    delete_list(&state.db, &id).await?;
    Ok(Redirect::to("/lists").into_response())
}

/// The add member and permission forms.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MemberForm {
    csrf: String,
    /// Of the member to add.
    email: String,
    permission: Option<Permission>,
}

pub async fn add_member_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<MemberForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let permission = form.permission.unwrap_or(Permission::Viewer);
    match add_member(&state, &user, &id, &form.email, permission).await? {
        Ok(_) => Ok(Redirect::to(&Tab::Members.url(&id)).into_response()),
        Err(refused) => list_page(&state, &user, ctx, &id, Sent::member_refused(refused)).await,
    }
}

pub async fn permission_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path((id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<MemberForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let Some(permission) = form.permission else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    match set_permission(&state.db, &id, &user_id, permission).await? {
        Ok(()) => Ok(Redirect::to(&format!("{}?saved", Tab::Members.url(&id))).into_response()),
        Err(refused) => list_page(&state, &user, ctx, &id, Sent::member_refused(refused)).await,
    }
}

/// Removes a member, or leaves the list for my own id.
pub async fn remove_member_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path((id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = may_remove(&state.db, &user, &id, &user_id).await? {
        return Ok(status.into_response());
    }
    match remove_member(&state.db, &id, &user_id).await? {
        Ok(()) if user_id == user.id => Ok(Redirect::to("/lists").into_response()),
        Ok(()) => Ok(Redirect::to(&Tab::Members.url(&id)).into_response()),
        Err(refused) => list_page(&state, &user, ctx, &id, Sent::member_refused(refused)).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_plain_shapes_with_a_label_in_each_language() {
        let names: Vec<&str> = icons().collect();
        assert_eq!(names.len(), ICONS.matches("<symbol").count());
        for (i, name) in names.iter().enumerate() {
            assert!(!names[..i].contains(name), "{name} twice");
            for ftl in [
                include_str!("../locales/en/main.ftl"),
                include_str!("../locales/fr/main.ftl"),
            ] {
                assert!(ftl.contains(&format!("\nicon-{name} = ")), "{name}");
            }
        }
        // Third-party markup: nothing but shapes may come with it.
        for tag in ICONS.split('<').skip(1) {
            let element = tag.split([' ', '>']).next().unwrap();
            assert!(
                [
                    "!--", "svg", "/svg", "symbol", "/symbol", "path", "circle", "rect", "line",
                    "ellipse", "polyline", "polygon",
                ]
                .contains(&element),
                "<{element}>"
            );
        }
    }
}
