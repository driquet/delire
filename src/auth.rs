//! Local accounts: passwords, browser sessions, API tokens, CSRF and rate limiting.

use std::{
    collections::HashMap,
    convert::Infallible,
    net::SocketAddr,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    extract::{ConnectInfo, FromRequestParts, Request, State},
    http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{AppendHeaders, IntoResponse, IntoResponseParts, Redirect, Response},
};
use jiff::{SignedDuration, Timestamp, ZonedDateTime, civil, tz::TimeZone};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tracing::Span;
use ulid::Ulid;

use crate::{admin::Instance, app::AppState, db, guide, i18n::Lang, mcp, palette::Palette};

pub const SESSION_COOKIE: &str = "delire_session";
pub const CSRF_COOKIE: &str = "delire_csrf";
/// The page a login goes to, kept while logging in.
const NEXT_COOKIE: &str = "delire_next";
const NEXT_MAX_AGE: i64 = 600;
/// Header carrying the CSRF token on session-authenticated API writes.
pub const CSRF_HEADER: &str = "x-csrf-token";
pub const MIN_PASSWORD_LEN: usize = 8;

const CSRF_MAX_AGE: i64 = 365 * 86_400;
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
const LOGIN_MAX_PER_ACCOUNT: u32 = 10;
const LOGIN_MAX_PER_IP: u32 = 30;
const SIGNUP_MAX_PER_IP: u32 = 10;
const TOKEN_WRITE_WINDOW: Duration = Duration::from_secs(60);
const TOKEN_MAX_WRITES: u32 = 60;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn code(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }
}

/// How the pages are laid out; the theme colours any of them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Layout {
    Cards,
    Dense,
    Grid,
}

impl Layout {
    pub fn code(self) -> &'static str {
        match self {
            Layout::Cards => "cards",
            Layout::Dense => "dense",
            Layout::Grid => "grid",
        }
    }
}

/// The logged-in user, put in the request extensions by [`middleware`].
/// As an extractor it rejects anonymous requests: 401 under `/api/`, else a redirect to `/login`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct User {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    pub language: Lang,
    pub layout: Layout,
    pub theme: Theme,
    pub palette: Palette,
    pub timezone: String,
    /// The session this request came in on; None when it came in on an API token.
    pub session_id: Option<String>,
}

impl User {
    /// Whether this request came in on the browser session `id`.
    pub fn on_session(&self, id: &str) -> bool {
        self.session_id.as_deref() == Some(id)
    }

    pub fn zone(&self) -> TimeZone {
        zone(&self.timezone)
    }
}

/// A user's timezone by its stored name; UTC if the system no longer knows it.
pub fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

impl<S: Send + Sync> FromRequestParts<S> for User {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<User>().cloned().ok_or_else(|| {
            if parts.uri.path().starts_with("/api/") {
                StatusCode::UNAUTHORIZED.into_response()
            } else {
                Redirect::to("/login").into_response()
            }
        })
    }
}

/// This browser's CSRF token, put in the request extensions by [`middleware`] for forms to embed.
#[derive(Debug, Clone)]
pub struct CsrfToken(pub String);

/// 32 random bytes, hex-encoded.
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source is available");
    hex(&bytes)
}

pub fn sha256_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time string equality.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

pub async fn hash_password(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("hashing password: {e}"))
    })
    .await?
}

/// Checks `password` against a stored hash. Accounts without one still pay for a hash,
/// so the response time does not reveal which emails exist.
pub async fn verify_password(password: String, hash: Option<String>) -> bool {
    static DUMMY: OnceLock<String> = OnceLock::new();
    tokio::task::spawn_blocking(move || {
        let known = hash.is_some();
        let hash = hash.unwrap_or_else(|| {
            DUMMY
                .get_or_init(|| {
                    Argon2::default()
                        .hash_password(random_token().as_bytes())
                        .expect("hashing a random string")
                        .to_string()
                })
                .clone()
        });
        let ok = PasswordHash::new(&hash).is_ok_and(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        });
        known && ok
    })
    .await
    .unwrap_or(false)
}

/// The value of cookie `name` in the request headers.
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

pub fn set_cookie(name: &str, value: &str, max_age: i64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}"
    ))
    .expect("cookie values are visible ASCII")
}

/// Sends the browser to log in, then back to `path` ([`log_in`]).
pub fn login_first(state: &AppState, path: &str) -> Response {
    // A `;` would end the cookie's value.
    let next = back(path).replace(';', "%3B");
    let cookie = set_cookie(
        NEXT_COOKIE,
        &next,
        NEXT_MAX_AGE,
        state.config.cookie_secure(),
    );
    ([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response()
}

/// Logs a user in, then goes to the page that asked for it, else to the guide on their first
/// login, else to their queue.
pub async fn log_in(
    state: &AppState,
    user_id: &str,
    headers: &HeaderMap,
) -> anyhow::Result<Response> {
    let agent = headers.get(header::USER_AGENT);
    let agent = agent.and_then(|v| v.to_str().ok());
    let (cookies, first) = start_session(state, user_id, agent).await?;
    let next = match back(cookie(headers, NEXT_COOKIE).unwrap_or("/")) {
        "/" if first => guide::PATH,
        next => next,
    };
    let clear = set_cookie(NEXT_COOKIE, "", 0, state.config.cookie_secure());
    let clear = AppendHeaders([(header::SET_COOKIE, clear)]);
    Ok((cookies, clear, Redirect::to(next)).into_response())
}

/// A same-site path to go back to, or `/`.
pub fn back(path: &str) -> &str {
    let safe = path.starts_with('/')
        && !path.starts_with("//")
        && !path.starts_with("/\\")
        && path.bytes().all(|b| b.is_ascii_graphic());
    if safe { path } else { "/" }
}

/// Whether `submitted` matches this browser's CSRF cookie.
pub fn csrf_ok(headers: &HeaderMap, submitted: Option<&str>) -> bool {
    match (cookie(headers, CSRF_COOKIE), submitted) {
        (Some(c), Some(s)) => !c.is_empty() && same(c, s),
        _ => false,
    }
}

/// CSRF check for API writes: the token in [`CSRF_HEADER`] for a browser session;
/// API tokens need none, a browser never sends them on its own.
pub fn api_csrf_ok(user: &User, headers: &HeaderMap) -> bool {
    user.session_id.is_none()
        || csrf_ok(
            headers,
            headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok()),
        )
}

/// Opens a session, after creating the user's default list on their first login.
/// Returns the cookies to set, the session and a fresh CSRF token, and whether it is that login.
async fn start_session(
    state: &AppState,
    user_id: &str,
    user_agent: Option<&str>,
) -> anyhow::Result<(impl IntoResponseParts + use<>, bool)> {
    let now = state.clock.now();
    let days = Instance::load(&state.db)
        .await?
        .session_days
        .unwrap_or(state.config.session_days.into());
    let mut tx = db::write(&state.db).await?;

    let (first, lang): (bool, Lang) =
        sqlx::query_as("SELECT last_seen_at IS NULL, language FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "UPDATE users SET previous_visit_at = CASE WHEN last_seen_at < ?3 \
         THEN last_seen_at ELSE previous_visit_at END, last_seen_at = ?1 WHERE id = ?2",
    )
    .bind(now.to_string())
    .bind(user_id)
    .bind((now - SignedDuration::from_mins(30)).to_string())
    .execute(&mut *tx)
    .await?;
    let mut list = None;
    if first {
        let name = lang.t("default-list-name");
        list = Some(crate::lists::insert(&mut tx, user_id, &name, now).await?);
    }

    let token = random_token();
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, user_agent, created_at, last_seen_at, expires_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Ulid::generate().to_string())
    .bind(user_id)
    .bind(sha256_hex(&token))
    .bind(user_agent.map(|ua| ua.chars().take(255).collect::<String>()))
    .bind(now.to_string())
    .bind(now.to_string())
    .bind((now + SignedDuration::from_hours(24 * days)).to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(account = user_id, "logged in");
    if let Some(list) = list {
        tracing::info!(list, account = user_id, "default list created");
    }

    let secure = state.config.cookie_secure();
    let cookies = AppendHeaders([
        (
            header::SET_COOKIE,
            set_cookie(SESSION_COOKIE, &token, days * 86_400, secure),
        ),
        (
            header::SET_COOKIE,
            set_cookie(CSRF_COOKIE, &random_token(), CSRF_MAX_AGE, secure),
        ),
    ]);
    Ok((cookies, first))
}

/// Ends the session the request came in on and clears its cookie.
pub async fn end_session(
    state: &AppState,
    user: &User,
) -> anyhow::Result<impl IntoResponseParts + use<>> {
    sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(user.session_id.as_deref())
        .execute(&state.db)
        .await?;
    tracing::info!("logged out");
    Ok(AppendHeaders([(
        header::SET_COOKIE,
        set_cookie(SESSION_COOKIE, "", 0, state.config.cookie_secure()),
    )]))
}

/// Deletes the sessions expired at `now` and says how many there were.
pub async fn drop_expired_sessions(db: &SqlitePool, now: Timestamp) -> sqlx::Result<u64> {
    let done = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now.to_string())
        .execute(db)
        .await?;
    Ok(done.rows_affected())
}

/// Drops expired sessions every day at 03:00, server time. Never returns.
pub async fn clean_sessions_daily(state: AppState) {
    loop {
        let now = state.clock.now().to_zoned_datetime(TimeZone::system());
        tokio::time::sleep(next_cleanup(&now).duration_since(&now).unsigned_abs()).await;
        match drop_expired_sessions(&state.db, state.clock.now()).await {
            Ok(dropped) => tracing::info!(dropped, "session cleanup"),
            Err(err) => tracing::error!(%err, "session cleanup failed"),
        }
    }
}

/// The first 03:00 after `now`, in its timezone.
fn next_cleanup(now: &ZonedDateTime) -> ZonedDateTime {
    let at_three = |day: civil::Date| {
        day.at(3, 0, 0, 0)
            .to_zoned_datetime(now.time_zone().clone())
            .expect("date is in range")
    };
    let today = at_three(now.date());
    if today > *now {
        today
    } else {
        at_three(now.date().tomorrow().expect("date is in range"))
    }
}

async fn session_user(db: &SqlitePool, token: &str, now: Timestamp) -> sqlx::Result<Option<User>> {
    let user: Option<User> = sqlx::query_as(
        "SELECT s.id AS session_id, u.id, u.email, u.display_name, u.role, u.language, u.layout, u.theme, u.palette, u.timezone \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = ? AND s.expires_at > ? AND u.disabled_at IS NULL",
    )
    .bind(sha256_hex(token))
    .bind(now.to_string())
    .fetch_optional(db)
    .await?;
    if let Some(user) = &user {
        // At most one write a minute per session.
        let stale = (now - SignedDuration::from_mins(1)).to_string();
        sqlx::query("UPDATE sessions SET last_seen_at = ?1 WHERE id = ?2 AND last_seen_at < ?3")
            .bind(now.to_string())
            .bind(&user.session_id)
            .bind(&stale)
            .execute(db)
            .await?;
        // A gap of over 30 minutes starts a new visit: the previous one ended at last_seen_at.
        sqlx::query(
            "UPDATE users SET previous_visit_at = CASE WHEN last_seen_at < ?4 \
             THEN last_seen_at ELSE previous_visit_at END, last_seen_at = ?1 \
             WHERE id = ?2 AND last_seen_at < ?3",
        )
        .bind(now.to_string())
        .bind(&user.id)
        .bind(&stale)
        .bind((now - SignedDuration::from_mins(30)).to_string())
        .execute(db)
        .await?;
    }
    Ok(user)
}

#[derive(sqlx::FromRow)]
struct TokenUser {
    token_id: String,
    #[sqlx(flatten)]
    user: User,
}

async fn token_user(
    db: &SqlitePool,
    secret: &str,
    now: Timestamp,
) -> sqlx::Result<Option<TokenUser>> {
    let found: Option<TokenUser> = sqlx::query_as(
        "SELECT t.id AS token_id, NULL AS session_id, u.id, u.email, u.display_name, u.role, \
         u.language, u.layout, u.theme, u.palette, u.timezone \
         FROM api_tokens t JOIN users u ON u.id = t.user_id \
         WHERE t.hash = ?1 AND t.revoked_at IS NULL AND (t.expires_at IS NULL OR t.expires_at > ?2) \
         AND u.disabled_at IS NULL",
    )
    .bind(sha256_hex(secret))
    .bind(now.to_string())
    .fetch_optional(db)
    .await?;
    if let Some(found) = &found {
        // At most one write a minute per token.
        sqlx::query(
            "UPDATE api_tokens SET last_used_at = ?1 WHERE id = ?2 \
             AND (last_used_at IS NULL OR last_used_at < ?3)",
        )
        .bind(now.to_string())
        .bind(&found.token_id)
        .bind((now - SignedDuration::from_mins(1)).to_string())
        .execute(db)
        .await?;
    }
    Ok(found)
}

/// API paths a token may never reach, so a leaked one cannot mint tokens or change the account.
fn session_only(path: &str) -> bool {
    path == "/api/v1/me"
        || path == "/api/v1/tokens"
        || path.starts_with("/api/v1/tokens/")
        || path.starts_with("/api/v1/admin/")
}

/// Authenticates an `Authorization: Bearer` API or MCP request: 401 for an unknown, revoked or
/// expired token or a disabled user, 403 on session-only paths, 429 past the write limit.
async fn bearer(state: &AppState, mut req: Request, next: Next, secret: &str) -> Response {
    let found = match token_user(&state.db, secret, state.clock.now()).await {
        Ok(Some(found)) => found,
        Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(err) => {
            tracing::error!(%err, "token lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    // In the request made for an MCP tool, the current span has no such field and ignores it.
    Span::current().record("user", &found.user.id);
    if session_only(req.uri().path()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Every MCP request is a POST; the API request it makes is the one that counts.
    if req.uri().path() != mcp::PATH
        && !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && !state.limiter.token_write_allowed(&found.token_id)
    {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    // MCP tools run in a task of their own, out of this request's span.
    req.extensions_mut().insert(Span::current());
    req.extensions_mut().insert(found.user);
    next.run(req).await
}

/// Paths reachable before the first account exists.
fn open_before_setup(path: &str) -> bool {
    path == "/setup"
        || path == "/login/oidc"
        || path == "/login/oidc/callback"
        || path == "/about"
        || path == "/manifest.webmanifest"
        || path == "/healthz"
        || path == "/readyz"
        || path.starts_with("/assets/")
        || path.starts_with("/api/")
}

/// Resolves an API bearer token or the session cookie into a [`User`], sends a fresh
/// instance to `/setup`, and makes sure the browser has a CSRF token.
pub async fn middleware(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let mcp = req.uri().path() == mcp::PATH;
    if mcp || req.uri().path().starts_with("/api/v1/") {
        // Any other scheme is not for délire: a browser sends its proxy's Basic login everywhere.
        let secret = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "))
            .map(|secret| secret.trim().to_owned());
        match secret {
            Some(secret) => return bearer(&state, req, next, &secret).await,
            // Tokens only: a browser session does not reach MCP.
            None if mcp => return StatusCode::UNAUTHORIZED.into_response(),
            None => {}
        }
    }
    let user = match cookie(req.headers(), SESSION_COOKIE) {
        Some(token) => match session_user(&state.db, token, state.clock.now()).await {
            Ok(user) => user,
            Err(err) => {
                tracing::error!(%err, "session lookup failed");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        },
        None => None,
    };
    match user {
        Some(user) => {
            Span::current().record("user", &user.id);
            req.extensions_mut().insert(user);
        }
        None if !open_before_setup(req.uri().path()) => {
            let any: Result<bool, _> = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
                .fetch_one(&state.db)
                .await;
            if let Ok(false) = any {
                return Redirect::to("/setup").into_response();
            }
        }
        None => {}
    }

    let existing = cookie(req.headers(), CSRF_COOKIE)
        .filter(|c| !c.is_empty())
        .map(str::to_owned);
    let fresh = existing.is_none();
    let csrf = existing.unwrap_or_else(random_token);
    req.extensions_mut().insert(CsrfToken(csrf.clone()));

    let mut res = next.run(req).await;
    if fresh {
        res.headers_mut().append(
            header::SET_COOKIE,
            set_cookie(
                CSRF_COOKIE,
                &csrf,
                CSRF_MAX_AGE,
                state.config.cookie_secure(),
            ),
        );
    }
    res
}

/// The client's IP: the peer address, or the last `X-Forwarded-For` entry with `trust_proxy`. Of
/// several such headers the last one counts: some proxies add theirs after what the client sent.
pub fn client_ip(trust_proxy: bool, headers: &HeaderMap, extensions: &Extensions) -> String {
    let forwarded = || {
        let v = headers.get_all("x-forwarded-for").iter().next_back()?;
        let v = v.to_str().ok()?;
        Some(v.rsplit(',').next()?.trim().to_owned())
    };
    let peer = || {
        extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string())
    };
    trust_proxy
        .then(forwarded)
        .flatten()
        .or_else(peer)
        .unwrap_or_else(|| "unknown".into())
}

/// See [`client_ip`].
pub struct ClientIp(pub String);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        let trust_proxy = state.config.trust_proxy;
        Ok(ClientIp(client_ip(
            trust_proxy,
            &parts.headers,
            &parts.extensions,
        )))
    }
}

/// Fixed-window counters keyed by string (an IP, an account, a token).
// In memory, so it resets on restart and counts per process; fine for one binary.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (u32, Instant)>>);

impl Limiter {
    /// Counts one hit for `key`, unless it already has `max` in its current window; says whether
    /// it did. In one step, so requests sent at once cannot all pass before the first is counted.
    fn take(&self, key: String, max: u32, window: Duration) -> bool {
        let mut map = self.0.lock().expect("limiter lock");
        if map.len() > 10_000 {
            // The longest window: a shorter one would forget login attempts.
            map.retain(|_, (_, start)| start.elapsed() < LOGIN_WINDOW);
        }
        let entry = map.entry(key).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= window {
            *entry = (0, Instant::now());
        }
        let allowed = entry.0 < max;
        entry.0 += u32::from(allowed);
        allowed
    }

    /// Takes one hit of `key` back.
    fn give_back(&self, key: &str) {
        if let Some((n, _)) = self.0.lock().expect("limiter lock").get_mut(key) {
            *n = n.saturating_sub(1);
        }
    }

    /// Counts a login attempt from `ip` for `email`, before its password is checked; false once
    /// too many failed. [`Limiter::login_succeeded`] takes it back.
    pub fn login_allowed(&self, ip: &str, email: &str) -> bool {
        let (ip, account) = login_keys(ip, email);
        if !self.take(ip.clone(), LOGIN_MAX_PER_IP, LOGIN_WINDOW) {
            return false;
        }
        let allowed = self.take(account, LOGIN_MAX_PER_ACCOUNT, LOGIN_WINDOW);
        if !allowed {
            self.give_back(&ip);
        }
        allowed
    }

    pub fn login_succeeded(&self, ip: &str, email: &str) {
        let (ip, account) = login_keys(ip, email);
        self.give_back(&ip);
        self.give_back(&account);
    }

    /// Counts a sign-up attempt from `ip`; false once there were too many.
    pub fn signup_allowed(&self, ip: &str) -> bool {
        self.take(format!("signup-ip:{ip}"), SIGNUP_MAX_PER_IP, LOGIN_WINDOW)
    }

    /// Counts a write made with a token; false once there were too many.
    fn token_write_allowed(&self, token_id: &str) -> bool {
        let key = format!("token:{token_id}");
        self.take(key, TOKEN_MAX_WRITES, TOKEN_WRITE_WINDOW)
    }
}

/// What login attempts are counted by: the address and the account.
fn login_keys(ip: &str, email: &str) -> (String, String) {
    (
        format!("login-ip:{ip}"),
        format!("login-user:{}", email.to_lowercase()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxy_s_address_wins_over_a_forged_one() {
        let ip = |values: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append("x-forwarded-for", HeaderValue::from_static(value));
            }
            client_ip(true, &headers, &Extensions::new())
        };
        assert_eq!(ip(&["203.0.113.9"]), "203.0.113.9");
        assert_eq!(ip(&["6.6.6.6, 203.0.113.9"]), "203.0.113.9");
        assert_eq!(ip(&["6.6.6.6", "203.0.113.9"]), "203.0.113.9");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn simultaneous_logins_all_succeed() {
        // On disk: the in-memory database has a single connection.
        let dir = std::env::temp_dir().join(format!("delire-logins-{}", Ulid::generate()));
        let state = AppState::new(
            crate::db::open(&dir).await.unwrap(),
            crate::config::Config::default(),
        );
        let now = state.clock.now();
        let mut logins = tokio::task::JoinSet::new();
        for i in 0..20 {
            let email = format!("u{i}@mail.test");
            let id = crate::admin::create_user(&state.db, &email, None, Role::User, Lang::En, now)
                .await
                .unwrap()
                .unwrap();
            let state = state.clone();
            logins.spawn(async move { start_session(&state, &id, None).await.map(drop) });
        }
        while let Some(login) = logins.join_next().await {
            login.unwrap().unwrap();
        }
        state.db.close().await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_runs_at_three_local_time() {
        for (now, next) in [
            ("2026-01-10T02:59:59", "2026-01-10T03:00:00+01:00"),
            ("2026-01-10T03:00:00", "2026-01-11T03:00:00+01:00"),
            ("2026-01-31T23:00:00", "2026-02-01T03:00:00+01:00"),
            // The clocks change overnight.
            ("2026-03-28T12:00:00", "2026-03-29T03:00:00+02:00"),
            ("2026-10-24T12:00:00", "2026-10-25T03:00:00+01:00"),
        ] {
            let now: ZonedDateTime = format!("{now}[Europe/Paris]").parse().unwrap();
            let next: Timestamp = next.parse().unwrap();
            assert_eq!(next_cleanup(&now).timestamp(), next, "{now}");
        }
    }
}
