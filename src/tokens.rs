//! Personal API tokens: created, listed and revoked from the settings page, the REST API
//! (browser session only) and the `delire token` command. Checked in [`auth::middleware`].

use axum::{
    Form, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use ulid::Ulid;
use utoipa::ToSchema;

use crate::{
    account::{self, ApiError},
    app::AppState,
    auth::{self, User},
    i18n::Lang,
    web::{Ctx, Result},
};

pub const SECRET_PREFIX: &str = "tsk_";
const MAX_EXPIRY_DAYS: u32 = 3650;

/// An API token, without its secret.
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct Token {
    pub id: String,
    pub name: String,
    /// The secret's first 8 characters.
    pub prefix: String,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub created_at: String,
}

/// A token just created, with its secret: the only time it is shown.
#[derive(Serialize, ToSchema)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub token: Token,
    /// `tsk_…`, to send as `Authorization: Bearer <token>`.
    pub secret: String,
}

#[derive(Deserialize, ToSchema)]
pub struct NewToken {
    name: String,
    /// Days until it stops working; absent means never.
    expires_in_days: Option<u32>,
}

/// Creates a token for `user_id`. The inner error is the translation key of what was refused.
pub async fn create(
    db: &SqlitePool,
    user_id: &str,
    name: &str,
    expires_in_days: Option<u32>,
    now: Timestamp,
) -> sqlx::Result<std::result::Result<CreatedToken, &'static str>> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Ok(Err("error-token-name"));
    }
    if expires_in_days.is_some_and(|d| d == 0 || d > MAX_EXPIRY_DAYS) {
        return Ok(Err("error-token-expiry"));
    }
    let secret = format!("{SECRET_PREFIX}{}", auth::random_token());
    let token = Token {
        id: Ulid::generate().to_string(),
        name: name.to_owned(),
        prefix: secret[..8].to_owned(),
        expires_at: expires_in_days
            .map(|d| (now + SignedDuration::from_hours(24 * i64::from(d))).to_string()),
        last_used_at: None,
        created_at: now.to_string(),
    };
    sqlx::query(
        "INSERT INTO api_tokens (id, user_id, name, prefix, hash, expires_at, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&token.id)
    .bind(user_id)
    .bind(&token.name)
    .bind(&token.prefix)
    .bind(auth::sha256_hex(&secret))
    .bind(&token.expires_at)
    .bind(&token.created_at)
    .execute(db)
    .await?;
    tracing::info!(token = token.id, account = user_id, "token created");
    Ok(Ok(CreatedToken { token, secret }))
}

/// `user_id`'s tokens that are not revoked, newest first; expired ones included.
pub async fn list(db: &SqlitePool, user_id: &str) -> sqlx::Result<Vec<Token>> {
    sqlx::query_as(
        "SELECT id, name, prefix, expires_at, last_used_at, created_at FROM api_tokens \
         WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await
}

/// Revokes `user_id`'s token `id`; false if there is no such live token.
pub async fn revoke(
    db: &SqlitePool,
    user_id: &str,
    id: &str,
    now: Timestamp,
) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
    )
    .bind(now.to_string())
    .bind(id)
    .bind(user_id)
    .execute(db)
    .await?;
    let revoked = done.rows_affected() > 0;
    if revoked {
        tracing::info!(token = id, account = user_id, "token revoked");
    }
    Ok(revoked)
}

/// My API tokens, without their secrets. Browser session only.
#[utoipa::path(get, path = "/api/v1/tokens", tag = "tokens", responses(
    (status = OK, body = Vec<Token>),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Called with an API token"),
))]
pub async fn list_tokens(State(state): State<AppState>, user: User) -> Result {
    Ok(Json(list(&state.db, &user.id).await?).into_response())
}

/// Create an API token; its secret is in this response only. Browser session only,
/// with the CSRF token in `X-CSRF-Token`.
#[utoipa::path(post, path = "/api/v1/tokens", tag = "tokens", request_body = NewToken, responses(
    (status = CREATED, body = CreatedToken),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Called with an API token, or missing CSRF token"),
    (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
))]
pub async fn create_token(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Json(new): Json<NewToken>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let now = state.clock.now();
    Ok(
        match create(&state.db, &user.id, &new.name, new.expires_in_days, now).await? {
            Ok(created) => (StatusCode::CREATED, Json(created)).into_response(),
            Err(key) => {
                let body = ApiError {
                    error: Lang::En.t(key),
                };
                (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response()
            }
        },
    )
}

/// Revoke one of my API tokens; it stops working at once. Browser session only,
/// with the CSRF token in `X-CSRF-Token`.
#[utoipa::path(delete, path = "/api/v1/tokens/{id}", tag = "tokens",
    params(("id" = String, Path, description = "Token id")),
    responses(
        (status = NO_CONTENT, description = "Revoked"),
        (status = UNAUTHORIZED, description = "Not logged in"),
        (status = FORBIDDEN, description = "Called with an API token, or missing CSRF token"),
        (status = NOT_FOUND, description = "No such token of mine, or already revoked"),
    ))]
pub async fn revoke_token(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    Ok(
        if revoke(&state.db, &user.id, &id, state.clock.now()).await? {
            StatusCode::NO_CONTENT.into_response()
        } else {
            StatusCode::NOT_FOUND.into_response()
        },
    )
}

#[derive(Deserialize)]
pub struct TokenForm {
    csrf: String,
    name: String,
    /// Blank means never.
    #[serde(default)]
    expires_in_days: String,
}

/// The Connections tab of the settings: the bookmarklet and my tokens.
pub async fn page(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
) -> Result {
    account::settings_page(&state, &headers, user, ctx, "connections", None, None).await
}

/// Creates a token from the settings page and shows the page again with its secret,
/// rather than redirecting, so the secret is never stored anywhere.
pub async fn create_form(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<TokenForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let days = match form.expires_in_days.trim() {
        "" => Ok(None),
        d => d.parse().map(Some).map_err(|_| "error-token-expiry"),
    };
    let created = match days {
        Ok(days) => create(&state.db, &user.id, &form.name, days, state.clock.now()).await?,
        Err(key) => Err(key),
    };
    match created {
        Ok(created) => {
            account::settings_page(
                &state,
                &headers,
                user,
                ctx,
                "connections",
                None,
                Some(created.secret),
            )
            .await
        }
        Err(key) => {
            account::settings_page(&state, &headers, user, ctx, "connections", Some(key), None)
                .await
        }
    }
}

pub async fn revoke_form(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<account::CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    revoke(&state.db, &user.id, &id, state.clock.now()).await?;
    Ok(Redirect::to("/settings/tokens").into_response())
}
