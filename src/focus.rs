//! Focuses: what to look for in a list until a day, on top of its description. They are stored and
//! shown, nothing more; a query leaves out those that are over, so none has to be ended.

use std::collections::HashMap;

use axum::{
    Form, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use jiff::{SignedDuration, Timestamp, civil::Date};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};
use ulid::Ulid;
use utoipa::ToSchema;

use crate::{
    account::ApiError,
    app::AppState,
    auth::{self, User},
    breaks,
    items::{self, Permission, access, api_error, parse_time},
    lists::{self, CsrfForm, list_url},
    web::{Ctx, Result},
};

/// No focus set here ends later than this from now: the last day is one of [`days`], ends as the next
/// one starts, and a day more covers clock changes.
pub(crate) const LONGEST: SignedDuration = SignedDuration::from_hours((breaks::MAX_DAYS + 2) * 24);

/// What to look for in a list, until a day.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Focus {
    pub id: String,
    pub text: String,
    /// The day it ends, in my timezone, as `2027-01-10`.
    pub last_day: String,
    /// When it is over: the end of the last day, where the owner who set it lives.
    pub ends_at: String,
}

/// The focuses of the lists of `user`, by list id, the first to end first. Not those that are over.
pub async fn of_user(
    db: &SqlitePool,
    user: &User,
    now: Timestamp,
) -> sqlx::Result<HashMap<String, Vec<Focus>>> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT f.list_id, f.id, f.text, f.ends_at FROM focuses f \
         JOIN memberships m ON m.list_id = f.list_id AND m.user_id = ? \
         WHERE f.ends_at > ? ORDER BY f.ends_at, f.rowid",
    )
    .bind(&user.id)
    .bind(now.to_string())
    .fetch_all(db)
    .await?;
    let mut focuses: HashMap<String, Vec<Focus>> = HashMap::new();
    for (list_id, id, text, ends_at) in rows {
        // It ends as the next day starts.
        let last = parse_time(&ends_at) - SignedDuration::from_secs(1);
        focuses.entry(list_id).or_default().push(Focus {
            id,
            text,
            last_day: last.to_zoned_datetime(user.zone()).date().to_string(),
            ends_at,
        });
    }
    Ok(focuses)
}

/// Focus `id` of list `list_id`, unless it is over.
async fn one(
    state: &AppState,
    user: &User,
    list_id: &str,
    id: &str,
) -> sqlx::Result<Option<Focus>> {
    let mut focuses = of_user(&state.db, user, state.clock.now()).await?;
    let of_list = focuses.remove(list_id).unwrap_or_default();
    Ok(of_list.into_iter().find(|f| f.id == id))
}

/// The first and last days `user` can give as the last one.
pub fn days(user: &User, now: Timestamp) -> (Date, Date) {
    let today = now.to_zoned_datetime(user.zone()).date();
    (today, breaks::days(user, now).1)
}

/// The end of `last_day` for `user`, to store.
fn end_of(
    last_day: &str,
    user: &User,
    now: Timestamp,
) -> std::result::Result<String, &'static str> {
    let (first, last) = days(user, now);
    Date::strptime("%Y-%m-%d", last_day.trim())
        .ok()
        .filter(|day| (first..=last).contains(day))
        // The first moment of the next day, even where the clocks change at midnight.
        .and_then(|day| day.tomorrow().ok()?.to_zoned_datetime(user.zone()).ok())
        .map(|end| end.timestamp().to_string())
        .ok_or("error-focus-day")
}

pub(crate) fn checked_text(text: String) -> std::result::Result<String, &'static str> {
    items::text(Some(text), 500)
        .ok()
        .flatten()
        .ok_or("error-focus-text")
}

/// Stores a focus already checked; returns its id.
pub(crate) async fn insert(
    conn: &mut SqliteConnection,
    list_id: &str,
    text: &str,
    ends_at: &str,
) -> sqlx::Result<String> {
    let id = Ulid::generate().to_string();
    sqlx::query("INSERT INTO focuses (id, list_id, text, ends_at) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(list_id)
        .bind(text)
        .bind(ends_at)
        .execute(conn)
        .await?;
    Ok(id)
}

/// Adds a focus to list `list_id`, on behalf of `user`, and deletes those that are over. Returns
/// its id; the error is the translation key of a refusal.
async fn add(
    state: &AppState,
    user: &User,
    list_id: &str,
    new: NewFocus,
) -> sqlx::Result<std::result::Result<String, &'static str>> {
    let now = state.clock.now();
    let checked = checked_text(new.text)
        .and_then(|text| end_of(&new.last_day, user, now).map(|end| (text, end)));
    let (text, ends_at) = match checked {
        Ok(checked) => checked,
        Err(key) => return Ok(Err(key)),
    };
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM focuses WHERE list_id = ? AND ends_at <= ?")
        .bind(list_id)
        .bind(now.to_string())
        .execute(&mut *tx)
        .await?;
    let id = insert(&mut tx, list_id, &text, &ends_at).await?;
    tx.commit().await?;
    tracing::info!(focus = id, list = list_id, "focus set");
    Ok(Ok(id))
}

/// Changes a focus. False if the list has no such focus, or it is over.
async fn update(
    state: &AppState,
    user: &User,
    list_id: &str,
    id: &str,
    patch: FocusPatch,
) -> sqlx::Result<std::result::Result<bool, &'static str>> {
    let now = state.clock.now();
    let Some(current) = one(state, user, list_id, id).await? else {
        return Ok(Ok(false));
    };
    // The day they were shown, sent back: the end stays that of whoever set it.
    let day = patch.last_day.filter(|day| *day != current.last_day);
    let (text, ends_at) = match (
        patch.text.map(checked_text).transpose(),
        day.map(|day| end_of(&day, user, now)).transpose(),
    ) {
        (Ok(text), Ok(ends_at)) => (text, ends_at),
        (Err(key), _) | (_, Err(key)) => return Ok(Err(key)),
    };
    let done = sqlx::query(
        "UPDATE focuses SET text = COALESCE(?, text), ends_at = COALESCE(?, ends_at) \
         WHERE list_id = ? AND id = ? AND ends_at > ?",
    )
    .bind(text)
    .bind(ends_at)
    .bind(list_id)
    .bind(id)
    .bind(now.to_string())
    .execute(&state.db)
    .await?;
    let changed = done.rows_affected() > 0;
    if changed {
        tracing::info!(focus = id, list = list_id, "focus changed");
    }
    Ok(Ok(changed))
}

/// Ends a focus, which deletes it. False if there is none, or it was over.
async fn end(state: &AppState, list_id: &str, id: &str) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM focuses WHERE list_id = ? AND id = ? AND ends_at > ?")
        .bind(list_id)
        .bind(id)
        .bind(state.clock.now().to_string())
        .execute(&state.db)
        .await?;
    let ended = done.rows_affected() > 0;
    if ended {
        tracing::info!(focus = id, list = list_id, "focus ended");
    }
    Ok(ended)
}

/// A focus to set.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewFocus {
    /// 1 to 500 characters.
    pub text: String,
    /// As `2027-01-10`, in my timezone: from today to 365 days from now. It ends with that day.
    pub last_day: String,
}

/// Fields to change; absent fields are kept.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct FocusPatch {
    /// 1 to 500 characters.
    pub text: Option<String>,
    /// As `2027-01-10`, in my timezone: from today to 365 days from now. The day it has already, as
    /// returned to me, does not move its end.
    pub last_day: Option<String>,
}

/// Set a focus on a list (owners only): what to look for until a day, on top of its description.
/// A list can have several, which all apply. They are returned with the list, and ranking and
/// expiry do not change.
#[utoipa::path(post, path = "/api/v1/lists/{id}/focuses", tag = "lists",
    params(("id" = String, Path, description = "List id")),
    request_body = NewFocus,
    responses(
        (status = CREATED, body = Focus),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid text, not a date, or out of range", body = ApiError),
    ))]
pub async fn post_focus(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(new): Json<NewFocus>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    match add(&state, &user, &id, new).await? {
        Ok(focus) => {
            let focus = one(&state, &user, &id, &focus).await?;
            Ok((StatusCode::CREATED, Json(focus)).into_response())
        }
        Err(key) => Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    }
}

/// Change the text or the last day of a focus (owners only).
#[utoipa::path(patch, path = "/api/v1/lists/{id}/focuses/{focus_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("focus_id" = String, Path, description = "Focus id"),
    ),
    request_body = FocusPatch,
    responses(
        (status = OK, body = Focus),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or focus, a focus that is over, or not a member"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid text, not a date, or out of range", body = ApiError),
    ))]
pub async fn patch_focus(
    State(state): State<AppState>,
    user: User,
    Path((id, focus)): Path<(String, String)>,
    headers: HeaderMap,
    Json(patch): Json<FocusPatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    if let Err(key) = update(&state, &user, &id, &focus, patch).await? {
        return Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key));
    }
    Ok(match one(&state, &user, &id, &focus).await? {
        Some(focus) => Json(focus).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

/// End a focus now (owners only). It is not kept.
#[utoipa::path(delete, path = "/api/v1/lists/{id}/focuses/{focus_id}", tag = "lists",
    params(
        ("id" = String, Path, description = "List id"),
        ("focus_id" = String, Path, description = "Focus id"),
    ),
    responses(
        (status = NO_CONTENT, description = "Ended"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an owner, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such list or focus, a focus that is over, or not a member"),
    ))]
pub async fn delete_focus(
    State(state): State<AppState>,
    user: User,
    Path((id, focus)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    Ok(match end(&state, &id, &focus).await? {
        true => StatusCode::NO_CONTENT.into_response(),
        false => StatusCode::NOT_FOUND.into_response(),
    })
}

/// The add and change forms.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct FocusForm {
    csrf: String,
    pub text: String,
    pub last_day: String,
}

pub async fn add_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<FocusForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let new = NewFocus {
        text: form.text.clone(),
        last_day: form.last_day.clone(),
    };
    match add(&state, &user, &id, new).await? {
        Ok(_) => Ok(Redirect::to(&list_url(&id)).into_response()),
        Err(key) => lists::focus_refused(&state, &user, ctx, &id, Some(form), key).await,
    }
}

pub async fn change_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    Path((id, focus)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<FocusForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    let patch = FocusPatch {
        text: Some(form.text),
        last_day: Some(form.last_day),
    };
    match update(&state, &user, &id, &focus, patch).await? {
        Ok(true) => Ok(Redirect::to(&list_url(&id)).into_response()),
        Ok(false) => Ok(StatusCode::NOT_FOUND.into_response()),
        Err(key) => lists::focus_refused(&state, &user, ctx, &id, None, key).await,
    }
}

pub async fn end_form(
    State(state): State<AppState>,
    user: User,
    Path((id, focus)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if let Err(status) = access(&state.db, &id, &user.id, Permission::Owner).await? {
        return Ok(status.into_response());
    }
    // Already over is as good.
    end(&state, &id, &focus).await?;
    Ok(Redirect::to(&list_url(&id)).into_response())
}
