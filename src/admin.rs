//! Administration: users, their sessions and the instance settings, over `/admin`,
//! `/api/v1/admin` (browser session only) and the `delire admin` command.

use askama::Template;
use axum::{
    Form, Json,
    extract::{FromRequestParts, Path, State},
    http::{HeaderMap, StatusCode, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteExecutor, SqlitePool};
use ulid::Ulid;
use utoipa::ToSchema;

use crate::{
    account::{self, ApiError, CsrfForm},
    alerts,
    app::AppState,
    auth::{self, MIN_PASSWORD_LEN, Role, User},
    i18n::Lang,
    items::api_error,
    lists::{self, Refused, present},
    web::{Ctx, Result, render},
};

const NO_SUCH_USER: Refused = (StatusCode::NOT_FOUND, "error-no-such-user");

/// A logged-in admin. As an extractor it rejects anonymous requests as [`User`] does, and
/// answers other users 403.
pub struct Admin(pub User);

impl<S: Send + Sync> FromRequestParts<S> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let user = User::from_request_parts(parts, state).await?;
        match user.role {
            Role::Admin => Ok(Admin(user)),
            Role::User => Err(StatusCode::FORBIDDEN.into_response()),
        }
    }
}

// ---------- Instance settings ----------

/// The instance settings.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Instance {
    pub name: String,
    /// Whether anyone can create a local account from the login page.
    pub signup: bool,
    /// Days before an unread item expires, by importance, on lists that do not set their own.
    pub ttl_high_days: i64,
    pub ttl_normal_days: i64,
    pub ttl_low_days: i64,
    /// Days a snooze gives an item; null for a fresh time to live, by importance.
    pub snooze_days: Option<i64>,
    /// Days a login lasts; null for the server configuration's `session_days`.
    pub session_days: Option<i64>,
    /// Whether papers are looked up with an OpenAlex API key. The key itself is never given.
    pub has_openalex_key: bool,
}

impl Default for Instance {
    fn default() -> Self {
        Instance {
            name: "délire".into(),
            signup: false,
            ttl_high_days: 30,
            ttl_normal_days: 14,
            ttl_low_days: 5,
            snooze_days: None,
            session_days: None,
            has_openalex_key: false,
        }
    }
}

/// Fields to change; absent fields are kept. A TTL change applies to items added afterwards, a
/// session change to later logins.
// No Debug: it may hold the OpenAlex key.
#[derive(Default, Deserialize, ToSchema)]
pub struct InstancePatch {
    /// 1 to 50 characters.
    name: Option<String>,
    signup: Option<bool>,
    /// 1 to 3650.
    ttl_high_days: Option<i64>,
    ttl_normal_days: Option<i64>,
    ttl_low_days: Option<i64>,
    /// 1 to 3650, or null for a fresh time to live, by importance.
    #[serde(default, deserialize_with = "present")]
    snooze_days: Option<Option<i64>>,
    /// 1 to 3650, or null for the server configuration's.
    #[serde(default, deserialize_with = "present")]
    session_days: Option<Option<i64>>,
    /// The OpenAlex API key, up to 200 characters without spaces, or null to remove it.
    #[serde(default, deserialize_with = "present")]
    #[schema(write_only)]
    openalex_key: Option<Option<String>>,
}

/// The OpenAlex API key, if one is set. A secret: never logged, and shown as [`masked`].
pub async fn openalex_key(db: impl SqliteExecutor<'_>) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = 'openalex_key'")
        .fetch_optional(db)
        .await
}

/// Whether `key` can be an OpenAlex key. It is sent in a header.
fn valid_key(key: &str) -> bool {
    (1..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

/// Enough of a valid key to recognise it: its last four characters, if that leaves most of it out.
fn masked(key: &str) -> String {
    let end = if key.len() < 12 {
        ""
    } else {
        &key[key.len() - 4..]
    };
    format!("{}{end}", "*".repeat(16))
}

impl Instance {
    /// The stored settings, with the default for each one never saved.
    pub async fn load(db: impl SqliteExecutor<'_>) -> anyhow::Result<Self> {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM settings")
            .fetch_all(db)
            .await?;
        let mut instance = Instance::default();
        for (key, value) in rows {
            match key.as_str() {
                "name" => instance.name = value,
                "signup" => instance.signup = value.parse()?,
                "ttl_high_days" => instance.ttl_high_days = value.parse()?,
                "ttl_normal_days" => instance.ttl_normal_days = value.parse()?,
                "ttl_low_days" => instance.ttl_low_days = value.parse()?,
                "snooze_days" => instance.snooze_days = Some(value.parse()?),
                "session_days" => instance.session_days = Some(value.parse()?),
                "openalex_key" => instance.has_openalex_key = true,
                _ => {}
            }
        }
        Ok(instance)
    }
}

/// Stores the fields of `patch`. The inner error is the translation key of what was refused.
async fn save_instance(
    db: &SqlitePool,
    patch: InstancePatch,
) -> anyhow::Result<std::result::Result<(), &'static str>> {
    let name = patch.name.map(|n| n.trim().to_owned());
    if name
        .as_ref()
        .is_some_and(|n| n.is_empty() || n.chars().count() > 50)
    {
        return Ok(Err("error-instance-name"));
    }
    let ttls = [
        ("ttl_high_days", patch.ttl_high_days),
        ("ttl_normal_days", patch.ttl_normal_days),
        ("ttl_low_days", patch.ttl_low_days),
    ];
    if ttls
        .iter()
        .filter_map(|(_, days)| *days)
        .any(|d| !(1..=3650).contains(&d))
    {
        return Ok(Err("error-default-ttl"));
    }
    let durations = [
        ("snooze_days", patch.snooze_days),
        ("session_days", patch.session_days),
    ];
    if durations
        .iter()
        .filter_map(|(_, days)| days.flatten())
        .any(|d| !(1..=3650).contains(&d))
    {
        return Ok(Err("error-duration"));
    }
    let key = patch.openalex_key.map(|k| k.map(|k| k.trim().to_owned()));
    if !key.iter().flatten().all(|k| valid_key(k)) {
        return Ok(Err("error-openalex-key"));
    }
    // None keeps the stored value, Some(None) clears it.
    let mut values = vec![
        ("name", name.map(Some)),
        ("signup", patch.signup.map(|s| Some(s.to_string()))),
        ("openalex_key", key),
    ];
    values.extend(ttls.map(|(key, days)| (key, days.map(|d| Some(d.to_string())))));
    values.extend(durations.map(|(key, days)| (key, days.map(|d| d.map(|d| d.to_string())))));
    let before = serde_json::to_value(Instance::load(db).await?)?;
    let mut tx = db.begin().await?;
    for (key, value) in values {
        let Some(value) = value else { continue };
        let Some(value) = value else {
            sqlx::query("DELETE FROM settings WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            continue;
        };
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    // The form sends every setting, changed or not.
    let after = serde_json::to_value(Instance::load(db).await?)?;
    let changed: Vec<&String> = after
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, value)| before[key.as_str()] != **value)
        .map(|(key, _)| key)
        .collect();
    if !changed.is_empty() {
        tracing::info!(?changed, "instance settings changed");
    }
    Ok(Ok(()))
}

// ---------- Users ----------

/// A user as admins see them: how much they hold, never what.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct UserView {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    /// Whether they have a password to log in with.
    pub has_password: bool,
    /// Whether they have logged in through OIDC.
    pub has_oidc: bool,
    /// Their last visit or API token use, whichever is later; null if neither happened.
    pub last_active_at: Option<String>,
    /// When they were disabled; null if they are not.
    pub disabled_at: Option<String>,
    pub created_at: String,
    /// How many lists they are a member of.
    pub lists: i64,
    /// How many items they added.
    pub items: i64,
    /// Lists nobody else is on: deleting the user deletes them.
    pub lists_deleted: i64,
    /// Shared lists they alone own: deleting the user makes another member the owner.
    pub lists_handed_over: i64,
}

impl UserView {
    /// The translation key of how they log in.
    pub fn login_key(&self) -> &'static str {
        match (self.has_password, self.has_oidc) {
            (true, true) => "login-method-both",
            (true, false) => "login-method-password",
            (false, true) => "login-method-oidc",
            (false, false) => "login-method-none",
        }
    }

    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

macro_rules! select_users {
    ($rest:literal) => {
        concat!(
            "SELECT u.id, u.email, u.display_name, u.role, \
             u.password_hash IS NOT NULL AS has_password, u.oidc_subject IS NOT NULL AS has_oidc, \
             NULLIF(MAX(COALESCE(u.last_seen_at, ''), COALESCE((SELECT MAX(t.last_used_at) \
             FROM api_tokens t WHERE t.user_id = u.id), '')), '') AS last_active_at, \
             u.disabled_at, u.created_at, \
             (SELECT COUNT(*) FROM memberships m WHERE m.user_id = u.id) AS lists, \
             (SELECT COUNT(*) FROM items i WHERE i.added_by = u.id) AS items, \
             (SELECT COUNT(*) FROM memberships m WHERE m.user_id = u.id AND NOT EXISTS \
             (SELECT 1 FROM memberships o WHERE o.list_id = m.list_id AND o.user_id <> u.id)) \
             AS lists_deleted, \
             (SELECT COUNT(*) FROM memberships m WHERE m.user_id = u.id AND m.permission = 'owner' \
             AND EXISTS (SELECT 1 FROM memberships o WHERE o.list_id = m.list_id \
             AND o.user_id <> u.id) AND NOT EXISTS (SELECT 1 FROM memberships o \
             WHERE o.list_id = m.list_id AND o.user_id <> u.id AND o.permission = 'owner')) \
             AS lists_handed_over FROM users u ",
            $rest
        )
    };
}

async fn users(db: &SqlitePool) -> sqlx::Result<Vec<UserView>> {
    sqlx::query_as(select_users!("ORDER BY u.email"))
        .fetch_all(db)
        .await
}

async fn user(db: &SqlitePool, id: &str) -> sqlx::Result<Option<UserView>> {
    sqlx::query_as(select_users!("WHERE u.id = ?"))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// SQL on a `users` row that holds unless it is the only active admin. Checked in the same
/// statement as the change, so two admins removing each other cannot both succeed.
macro_rules! keeps_an_admin {
    () => {
        "(users.role <> 'admin' OR users.disabled_at IS NOT NULL OR EXISTS \
          (SELECT 1 FROM users o WHERE o.role = 'admin' AND o.disabled_at IS NULL \
          AND o.id <> users.id))"
    };
}

/// Why a change guarded by [`keeps_an_admin`] touched no row.
async fn not_changed(db: &mut sqlx::SqliteConnection, id: &str) -> sqlx::Result<Refused> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = ?)")
        .bind(id)
        .fetch_one(db)
        .await?;
    Ok(if exists {
        (StatusCode::CONFLICT, "error-last-admin")
    } else {
        NO_SUCH_USER
    })
}

/// Creates a local user, without a password if None, and returns their id. The first account
/// on an instance is an admin whatever `role` says.
pub async fn create_user(
    db: &SqlitePool,
    email: &str,
    password: Option<String>,
    role: Role,
    lang: Lang,
    now: Timestamp,
) -> anyhow::Result<std::result::Result<String, Refused>> {
    let Some(email) = account::email(email) else {
        return Ok(Err((StatusCode::UNPROCESSABLE_ENTITY, "error-email")));
    };
    let hash = match password {
        None => None,
        Some(p) if p.chars().count() < MIN_PASSWORD_LEN => {
            let refused = (StatusCode::UNPROCESSABLE_ENTITY, "error-password-short");
            return Ok(Err(refused));
        }
        Some(p) => Some(auth::hash_password(p).await?),
    };
    let id = Ulid::generate().to_string();
    let created = sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, language, created_at) \
         SELECT ?1, ?2, ?3, ?4, \
         CASE WHEN EXISTS (SELECT 1 FROM users) THEN ?5 ELSE 'admin' END, ?6, ?7 \
         WHERE true ON CONFLICT DO NOTHING",
    )
    .bind(&id)
    .bind(&email)
    .bind(account::name_from(&email))
    .bind(hash)
    .bind(role)
    .bind(lang)
    .bind(now.to_string())
    .execute(db)
    .await?
    .rows_affected();
    Ok(match created {
        0 => Err((StatusCode::CONFLICT, "error-email-taken")),
        _ => {
            tracing::info!(account = id, "account created");
            Ok(id)
        }
    })
}

/// Fields to change; absent fields are kept.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct UserPatch {
    pub role: Option<Role>,
    /// Disabling ends the user's sessions and stops their API tokens, which work again once
    /// the user is re-enabled.
    pub disabled: Option<bool>,
}

/// Applies `patch` to user `id`. Refused if it would leave the instance without an active admin.
pub async fn update_user(
    db: &SqlitePool,
    id: &str,
    patch: UserPatch,
    now: Timestamp,
) -> sqlx::Result<std::result::Result<(), Refused>> {
    let before: Option<(Role, bool)> =
        sqlx::query_as("SELECT role, disabled_at IS NOT NULL FROM users WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?;
    let mut tx = db.begin().await?;
    let changed = sqlx::query(concat!(
        "UPDATE users SET role = COALESCE(?2, role), disabled_at = CASE \
         WHEN ?3 IS NULL THEN disabled_at WHEN ?3 THEN COALESCE(disabled_at, ?4) END \
         WHERE id = ?1 AND ((?2 IS NOT 'user' AND ?3 IS NOT 1) OR ",
        keeps_an_admin!(),
        ")"
    ))
    .bind(id)
    .bind(patch.role)
    .bind(patch.disabled)
    .bind(now.to_string())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Ok(Err(not_changed(&mut tx, id).await?));
    }
    if patch.disabled == Some(true) {
        end_sessions(&mut *tx, id).await?;
    }
    tx.commit().await?;
    if let Some((role, disabled)) = before {
        if let Some(role) = patch.role.filter(|r| *r != role) {
            tracing::info!(account = id, ?role, "role changed");
        }
        match patch.disabled.filter(|d| *d != disabled) {
            Some(true) => tracing::info!(account = id, "account disabled"),
            Some(false) => tracing::info!(account = id, "account enabled"),
            None => {}
        }
    }
    Ok(Ok(()))
}

/// Deletes user `id`; only the last active admin is refused. Lists nobody else is on go with
/// them. A shared list they alone own passes to another member, who gets an alert: active users
/// first, then editors before viewers, then whoever joined earliest. Foreign keys delete the
/// user's memberships, statuses, sessions, tokens and alerts, and clear `added_by` on their items.
async fn delete_user(
    db: &SqlitePool,
    id: &str,
    now: Timestamp,
) -> sqlx::Result<std::result::Result<(), Refused>> {
    let mut tx = db.begin().await?;
    // Disabled first: this checks the guard and takes the write lock before anything is read.
    let allowed = sqlx::query(concat!(
        "UPDATE users SET disabled_at = COALESCE(disabled_at, ?2) WHERE id = ?1 AND ",
        keeps_an_admin!()
    ))
    .bind(id)
    .bind(now.to_string())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if allowed == 0 {
        return Ok(Err(not_changed(&mut tx, id).await?));
    }
    let orphans: Vec<(String, String)> = sqlx::query_as(
        "SELECT l.id, l.name FROM lists l JOIN memberships m ON m.list_id = l.id \
         WHERE m.user_id = ?1 AND NOT EXISTS (SELECT 1 FROM memberships o \
         WHERE o.list_id = l.id AND o.user_id <> ?1 AND o.permission = 'owner')",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let mut fates = Vec::new();
    for (list, name) in orphans {
        let heir: Option<(String, Lang)> = sqlx::query_as(
            "SELECT u.id, u.language FROM memberships m JOIN users u ON u.id = m.user_id \
             WHERE m.list_id = ? AND u.id <> ? ORDER BY u.disabled_at IS NOT NULL, \
             m.permission <> 'editor', m.created_at, u.id LIMIT 1",
        )
        .bind(&list)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((heir, lang)) = heir else {
            lists::delete_in(&mut tx, &list).await?;
            fates.push((list, None));
            continue;
        };
        sqlx::query(
            "UPDATE memberships SET permission = 'owner' WHERE list_id = ? AND user_id = ?",
        )
        .bind(&list)
        .bind(&heir)
        .execute(&mut *tx)
        .await?;
        let message = lang.t_args("alert-now-owner", &[("list", &name)]);
        alerts::add(&mut tx, &heir, &message, Some(&lists::list_url(&list)), now).await?;
        fates.push((list, Some(heir)));
    }
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(account = id, "account deleted");
    for (list, heir) in fates {
        match heir {
            Some(heir) => tracing::info!(list, owner = heir, "list handed over"),
            None => tracing::info!(list, "list deleted"),
        }
    }
    Ok(Ok(()))
}

/// Gives user `id` a new password and ends their sessions.
pub async fn reset_password(db: &SqlitePool, id: &str, password: String) -> anyhow::Result<()> {
    let hash = auth::hash_password(password).await?;
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    end_sessions(&mut *tx, id).await?;
    tx.commit().await?;
    tracing::info!(account = id, "password reset");
    Ok(())
}

// ---------- Sessions ----------

/// A user's live browser session.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct SessionView {
    pub id: String,
    pub email: String,
    pub user_agent: Option<String>,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
}

async fn sessions(db: &SqlitePool, now: Timestamp) -> sqlx::Result<Vec<SessionView>> {
    sqlx::query_as(
        "SELECT s.id, u.email, s.user_agent, s.created_at, s.last_seen_at, s.expires_at \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.expires_at > ? ORDER BY s.last_seen_at DESC, s.id DESC",
    )
    .bind(now.to_string())
    .fetch_all(db)
    .await
}

/// Ends session `id`; false if there is none.
async fn revoke(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    let ended = done.rows_affected() > 0;
    if ended {
        tracing::info!(session = id, "session ended");
    }
    Ok(ended)
}

/// Logs user `id` out everywhere.
async fn end_sessions(db: impl sqlx::SqliteExecutor<'_>, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

// ---------- REST ----------

/// A local user to create.
#[derive(Deserialize, ToSchema)]
pub struct NewUser {
    /// Unique, whatever the case. Nothing is sent to it.
    email: String,
    /// At least 8 characters; absent for a user who only uses API tokens.
    password: Option<String>,
    /// `user` if absent.
    role: Option<Role>,
}

/// Every user, by email. Admins only, browser session only.
#[utoipa::path(get, path = "/api/v1/admin/users", tag = "admin", responses(
    (status = OK, body = Vec<UserView>),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Not an admin, or called with an API token"),
))]
pub async fn list_users(State(state): State<AppState>, _: Admin) -> Result {
    Ok(Json(users(&state.db).await?).into_response())
}

/// Create a local user. Admins only, browser session only, with the CSRF token in
/// `X-CSRF-Token`.
#[utoipa::path(post, path = "/api/v1/admin/users", tag = "admin", request_body = NewUser, responses(
    (status = CREATED, body = UserView),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Not an admin, called with an API token, or missing CSRF token"),
    (status = CONFLICT, description = "Email taken", body = ApiError),
    (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
))]
pub async fn post_user(
    State(state): State<AppState>,
    Admin(me): Admin,
    headers: HeaderMap,
    Json(new): Json<NewUser>,
) -> Result {
    if !auth::api_csrf_ok(&me, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let role = new.role.unwrap_or(Role::User);
    let now = state.clock.now();
    match create_user(&state.db, &new.email, new.password, role, me.language, now).await? {
        Ok(id) => {
            let created = user(&state.db, &id).await?;
            Ok((StatusCode::CREATED, Json(created)).into_response())
        }
        Err((status, key)) => Ok(api_error(status, key)),
    }
}

/// Change a user's role, disable or re-enable them. Admins only, browser session only, with
/// the CSRF token in `X-CSRF-Token`.
#[utoipa::path(patch, path = "/api/v1/admin/users/{id}", tag = "admin",
    params(("id" = String, Path, description = "User id")),
    request_body = UserPatch,
    responses(
        (status = OK, body = UserView),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an admin, called with an API token, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such user", body = ApiError),
        (status = CONFLICT, description = "The last active admin", body = ApiError),
    ))]
pub async fn patch_user(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(patch): Json<UserPatch>,
) -> Result {
    if !auth::api_csrf_ok(&me, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match update_user(&state.db, &id, patch, state.clock.now()).await? {
        Ok(()) => Ok(Json(user(&state.db, &id).await?).into_response()),
        Err((status, key)) => Ok(api_error(status, key)),
    }
}

/// Delete a user with their statuses, favourites, notes, sessions and tokens. Lists nobody else
/// is on are deleted; a shared list they alone own passes to another member. The items they added
/// to other lists stay. Admins only, browser session only, with the CSRF token in `X-CSRF-Token`.
#[utoipa::path(delete, path = "/api/v1/admin/users/{id}", tag = "admin",
    params(("id" = String, Path, description = "User id")),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an admin, called with an API token, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such user", body = ApiError),
        (status = CONFLICT, description = "The last active admin", body = ApiError),
    ))]
pub async fn remove_user(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&me, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match delete_user(&state.db, &id, state.clock.now()).await? {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err((status, key)) => Ok(api_error(status, key)),
    }
}

/// Every user's live browser sessions, most recently used first. Admins only, browser session
/// only.
#[utoipa::path(get, path = "/api/v1/admin/sessions", tag = "admin", responses(
    (status = OK, body = Vec<SessionView>),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Not an admin, or called with an API token"),
))]
pub async fn list_sessions(State(state): State<AppState>, _: Admin) -> Result {
    Ok(Json(sessions(&state.db, state.clock.now()).await?).into_response())
}

/// End any user's session. Admins only, browser session only, with the CSRF token in
/// `X-CSRF-Token`.
#[utoipa::path(delete, path = "/api/v1/admin/sessions/{id}", tag = "admin",
    params(("id" = String, Path, description = "Session id")),
    responses(
        (status = NO_CONTENT, description = "Ended"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an admin, called with an API token, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such session"),
    ))]
pub async fn remove_session(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&me, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    Ok(if revoke(&state.db, &id).await? {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    })
}

/// The instance settings. Admins only, browser session only.
#[utoipa::path(get, path = "/api/v1/admin/settings", tag = "admin", responses(
    (status = OK, body = Instance),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Not an admin, or called with an API token"),
))]
pub async fn get_settings(State(state): State<AppState>, _: Admin) -> Result {
    Ok(Json(Instance::load(&state.db).await?).into_response())
}

/// Change the instance settings. Admins only, browser session only, with the CSRF token in
/// `X-CSRF-Token`.
#[utoipa::path(patch, path = "/api/v1/admin/settings", tag = "admin",
    request_body = InstancePatch,
    responses(
        (status = OK, body = Instance),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Not an admin, called with an API token, or missing CSRF token"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
    ))]
pub async fn patch_settings(
    State(state): State<AppState>,
    Admin(me): Admin,
    headers: HeaderMap,
    Json(patch): Json<InstancePatch>,
) -> Result {
    if !auth::api_csrf_ok(&me, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match save_instance(&state.db, patch).await? {
        Ok(()) => Ok(Json(Instance::load(&state.db).await?).into_response()),
        Err(key) => Ok(api_error(StatusCode::UNPROCESSABLE_ENTITY, key)),
    }
}

// ---------- Pages ----------

#[derive(Template)]
#[template(path = "admin_users.html")]
struct UsersPage {
    ctx: Ctx,
    tab: &'static str,
    users: Vec<UserView>,
    error: Option<&'static str>,
    /// The email typed in the refused form.
    email: String,
    /// Whether passwords can be used to log in.
    local: bool,
}

#[derive(Template)]
#[template(path = "admin_user.html")]
struct UserPage {
    ctx: Ctx,
    tab: &'static str,
    user: UserView,
    error: Option<&'static str>,
    /// Whether their next OIDC login sets their role again.
    role_from_groups: bool,
    /// How many live sessions they have.
    sessions: i64,
}

#[derive(Template)]
#[template(path = "admin_settings.html")]
struct SettingsPage {
    ctx: Ctx,
    tab: &'static str,
    form: InstanceForm,
    error: Option<&'static str>,
    local: bool,
    /// The server configuration's session duration, for a blank one.
    config_session_days: u32,
    /// The OpenAlex key, masked, if one is set.
    openalex_key: Option<String>,
    /// How testing or removing it went.
    key_state: Option<&'static str>,
}

async fn users_page(state: &AppState, ctx: Ctx, email: String, error: Option<Refused>) -> Result {
    let page = UsersPage {
        ctx,
        tab: "users",
        users: users(&state.db).await?,
        error: error.map(|(_, key)| key),
        email,
        local: state.config.auth.local,
    };
    let status = error.map_or(StatusCode::OK, |(status, _)| status);
    Ok((status, render(page)).into_response())
}

pub async fn users_index(State(state): State<AppState>, _: Admin, ctx: Ctx) -> Result {
    users_page(&state, ctx, String::new(), None).await
}

#[derive(Deserialize)]
pub struct NewUserForm {
    csrf: String,
    email: String,
    /// Blank for none.
    #[serde(default)]
    password: String,
    role: Role,
}

pub async fn create_form(
    State(state): State<AppState>,
    Admin(me): Admin,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<NewUserForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let password = Some(form.password).filter(|p| !p.is_empty());
    let now = state.clock.now();
    match create_user(
        &state.db,
        &form.email,
        password,
        form.role,
        me.language,
        now,
    )
    .await?
    {
        Ok(id) => Ok(Redirect::to(&format!("/admin/users/{id}")).into_response()),
        Err(refused) => users_page(&state, ctx, form.email, Some(refused)).await,
    }
}

async fn show_user(state: &AppState, ctx: Ctx, id: &str, error: Option<Refused>) -> Result {
    let Some(user) = user(&state.db, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let sessions =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE user_id = ? AND expires_at > ?")
            .bind(id)
            .bind(state.clock.now().to_string())
            .fetch_one(&state.db)
            .await?;
    let groups = state.config.auth.oidc.as_ref().map(|o| &o.admin_groups);
    let page = UserPage {
        ctx,
        tab: "users",
        role_from_groups: user.has_oidc && groups.is_some_and(|g| !g.is_empty()),
        user,
        sessions,
        error: error.map(|(_, key)| key),
    };
    let status = error.map_or(StatusCode::OK, |(status, _)| status);
    Ok((status, render(page)).into_response())
}

pub async fn user_page(
    State(state): State<AppState>,
    _: Admin,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result {
    show_user(&state, ctx, &id, None).await
}

/// Changes the role, or disables or re-enables: each form on the page sends one of the two.
#[derive(Deserialize)]
pub struct UserForm {
    csrf: String,
    role: Option<Role>,
    disabled: Option<bool>,
}

pub async fn update_form(
    State(state): State<AppState>,
    Admin(me): Admin,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<UserForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let patch = UserPatch {
        role: form.role,
        disabled: form.disabled,
    };
    match update_user(&state.db, &id, patch, state.clock.now()).await? {
        // I may no longer be an admin, or logged in.
        Ok(()) if id == me.id => Ok(Redirect::to("/").into_response()),
        Ok(()) => Ok(Redirect::to(&format!("/admin/users/{id}?saved")).into_response()),
        Err(refused) => show_user(&state, ctx, &id, Some(refused)).await,
    }
}

pub async fn delete_form(
    State(state): State<AppState>,
    Admin(me): Admin,
    ctx: Ctx,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match delete_user(&state.db, &id, state.clock.now()).await? {
        Ok(()) if id == me.id => Ok(Redirect::to("/login").into_response()),
        Ok(()) => Ok(Redirect::to("/admin/users").into_response()),
        Err(refused) => show_user(&state, ctx, &id, Some(refused)).await,
    }
}

/// Ends all sessions of a user.
pub async fn logout_form(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    end_sessions(&state.db, &id).await?;
    tracing::info!(account = id, "all sessions ended");
    let next = match id == me.id {
        true => "/login".into(),
        false => format!("/admin/users/{id}?saved"),
    };
    Ok(Redirect::to(&next).into_response())
}

/// The settings form, as browsers send it: an unticked `signup` is absent.
#[derive(Deserialize)]
pub struct InstanceForm {
    #[serde(default)]
    csrf: String,
    name: String,
    signup: Option<String>,
    ttl_high_days: String,
    ttl_normal_days: String,
    ttl_low_days: String,
    /// Blank for the default, like `session_days`.
    #[serde(default)]
    snooze_days: String,
    #[serde(default)]
    session_days: String,
    /// Blank keeps the one stored, of which the browser only gets the end.
    #[serde(default)]
    openalex_key: String,
}

impl InstanceForm {
    fn patch(&self) -> std::result::Result<InstancePatch, &'static str> {
        let days = |d: &str| d.trim().parse().map(Some).map_err(|_| "error-default-ttl");
        let blank_or_days = |d: &str| match d.trim() {
            "" => Ok(Some(None)),
            d => d
                .parse()
                .map(|d| Some(Some(d)))
                .map_err(|_| "error-duration"),
        };
        let openalex_key = match self.openalex_key.trim() {
            "" => None,
            key => Some(Some(key.to_owned())),
        };
        Ok(InstancePatch {
            name: Some(self.name.clone()),
            signup: Some(self.signup.is_some()),
            ttl_high_days: days(&self.ttl_high_days)?,
            ttl_normal_days: days(&self.ttl_normal_days)?,
            ttl_low_days: days(&self.ttl_low_days)?,
            snooze_days: blank_or_days(&self.snooze_days)?,
            session_days: blank_or_days(&self.session_days)?,
            openalex_key,
        })
    }
}

async fn settings_page(
    state: &AppState,
    ctx: Ctx,
    form: InstanceForm,
    error: Option<&'static str>,
    key_state: Option<&'static str>,
) -> Result {
    let status = match error {
        None => StatusCode::OK,
        Some(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    let page = SettingsPage {
        ctx,
        tab: "settings",
        form,
        error,
        local: state.config.auth.local,
        config_session_days: state.config.session_days,
        openalex_key: openalex_key(&state.db).await?.map(|key| masked(&key)),
        key_state,
    };
    Ok((status, render(page)).into_response())
}

fn stored_settings(instance: &Instance) -> InstanceForm {
    let blank_or_days = |d: Option<i64>| d.map(|d| d.to_string()).unwrap_or_default();
    InstanceForm {
        csrf: String::new(),
        name: instance.name.clone(),
        signup: instance.signup.then(String::new),
        ttl_high_days: instance.ttl_high_days.to_string(),
        ttl_normal_days: instance.ttl_normal_days.to_string(),
        ttl_low_days: instance.ttl_low_days.to_string(),
        snooze_days: blank_or_days(instance.snooze_days),
        session_days: blank_or_days(instance.session_days),
        openalex_key: String::new(),
    }
}

pub async fn settings_form(State(state): State<AppState>, _: Admin, ctx: Ctx) -> Result {
    let form = stored_settings(&ctx.instance);
    settings_page(&state, ctx, form, None, None).await
}

#[derive(Deserialize)]
pub struct KeyForm {
    #[serde(default)]
    csrf: String,
    /// Blank for the one stored.
    #[serde(default)]
    openalex_key: String,
}

/// Tests the key typed, before it is saved, or else the one stored.
pub async fn test_openalex_key(
    State(state): State<AppState>,
    _: Admin,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<KeyForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let key = match form.openalex_key.trim() {
        "" => openalex_key(&state.db).await?.unwrap_or_default(),
        key => key.to_owned(),
    };
    let went = if valid_key(&key) {
        // Any paper OpenAlex has: this costs nothing, and a wrong key is refused.
        let doi = "10.48550/arXiv.1706.03762";
        match state.fetcher.openalex(doi, Some(&key)).await {
            Ok(_) => "openalex-key-works",
            Err(crate::fetch::Fault::Http(401 | 403)) => "openalex-key-refused",
            Err(_) => "openalex-key-untested",
        }
    } else {
        "error-openalex-key"
    };
    let form = stored_settings(&ctx.instance);
    settings_page(&state, ctx, form, None, Some(went)).await
}

pub async fn remove_openalex_key(
    State(state): State<AppState>,
    _: Admin,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let patch = InstancePatch {
        openalex_key: Some(None),
        ..InstancePatch::default()
    };
    let _ = save_instance(&state.db, patch).await?;
    let form = stored_settings(&ctx.instance);
    settings_page(&state, ctx, form, None, Some("openalex-key-removed")).await
}

pub async fn save_settings(
    State(state): State<AppState>,
    _: Admin,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<InstanceForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let saved = match form.patch() {
        Ok(patch) => save_instance(&state.db, patch).await?,
        Err(key) => Err(key),
    };
    Ok(match saved {
        Ok(()) => Redirect::to("/admin?saved").into_response(),
        Err(key) => settings_page(&state, ctx, form, Some(key), None).await?,
    })
}
