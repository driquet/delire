//! First-run setup, sign-up, login and logout, the settings page and `/api/v1/me`.

use askama::Template;
use axum::{
    Form, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use ulid::Ulid;
use utoipa::ToSchema;

use crate::{
    admin,
    app::AppState,
    auth::{self, ClientIp, Layout, MIN_PASSWORD_LEN, Role, Theme, User},
    breaks::{self, Break, Breaks},
    db,
    i18n::Lang,
    mcp,
    palette::Palette,
    tokens,
    web::{AGENTS_DOCS_URL, Ctx, Result, render},
};

#[derive(Template)]
#[template(path = "setup.html")]
struct SetupPage {
    ctx: Ctx,
    error: Option<&'static str>,
    email: String,
    /// The login modes on offer.
    local: bool,
    oidc: bool,
}

#[derive(Template)]
#[template(path = "signup.html")]
struct SignupPage {
    ctx: Ctx,
    error: Option<&'static str>,
    email: String,
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    ctx: Ctx,
    error: Option<&'static str>,
    email: String,
    /// The login modes on offer.
    local: bool,
    oidc: bool,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    ctx: Ctx,
    /// `preferences`, `security` or `connections`.
    tab: &'static str,
    user: User,
    error: Option<&'static str>,
    /// Whether I have a password to log in with.
    has_password: bool,
    sessions: Vec<SessionRow>,
    tokens: Vec<tokens::Token>,
    /// The secret of the token just created, shown this once.
    new_token: Option<String>,
    /// The MCP configuration that goes with it; None if my address is unknown.
    mcp_config: Option<String>,
    agents_docs_url: &'static str,
    /// The bookmarklet's `javascript:` link; None if my address is unknown.
    bookmarklet: Option<String>,
    /// The timezones to pick from: name and current UTC offset.
    timezones: Vec<(String, String)>,
    /// My reading break, while it is on.
    on_break: Option<Break>,
    /// The first and last days I can be back on.
    break_days: (Date, Date),
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    user_agent: Option<String>,
    created_at: String,
    last_seen_at: String,
}

#[derive(Deserialize)]
pub struct Credentials {
    csrf: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
pub struct NewAccount {
    csrf: String,
    email: String,
    password: String,
    /// The password again, to catch a typo.
    #[serde(default)]
    repeat: String,
}

#[derive(Deserialize)]
pub struct CsrfForm {
    pub(crate) csrf: String,
}

pub(crate) fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::USER_AGENT)?.to_str().ok()
}

pub(crate) async fn has_users(db: &SqlitePool) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(db)
        .await
}

/// An email address as stored: trimmed, in lowercase. None if it cannot be one. No mail is ever
/// sent, so it need not lead anywhere.
pub(crate) fn email(typed: &str) -> Option<String> {
    let email = typed.trim().to_lowercase();
    let (local, domain) = email.split_once('@')?;
    let ok = !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && email.len() <= 254
        && !email.contains(|c: char| c.is_whitespace() || c.is_control());
    ok.then_some(email)
}

/// The display name of a new account, until its user picks one: what comes before the `@`. The
/// whole address would show to other members.
pub(crate) fn name_from(email: &str) -> &str {
    email.split('@').next().unwrap_or(email)
}

pub async fn setup_form(State(state): State<AppState>, ctx: Ctx) -> Result {
    if has_users(&state.db).await? {
        return Ok(Redirect::to("/login").into_response());
    }
    Ok(render(SetupPage {
        ctx,
        error: None,
        email: String::new(),
        local: state.config.auth.local,
        oidc: state.config.auth.oidc.is_some(),
    }))
}

/// Creates the first account, as admin, and logs it in. Refused once any user exists.
pub async fn setup(
    State(state): State<AppState>,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<NewAccount>,
) -> Result {
    if !state.config.auth.local || !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let email = email(&form.email);
    let error = if email.is_none() {
        Some("error-email")
    } else if form.password.chars().count() < MIN_PASSWORD_LEN {
        Some("error-password-short")
    } else if form.password != form.repeat {
        Some("error-password-repeat")
    } else {
        None
    };
    let (Some(email), None) = (email, error) else {
        let page = SetupPage {
            ctx,
            error,
            email: form.email,
            local: state.config.auth.local,
            oidc: state.config.auth.oidc.is_some(),
        };
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, render(page)).into_response());
    };

    let hash = auth::hash_password(form.password).await?;
    let id = Ulid::generate().to_string();
    let created = sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, language, created_at) \
         SELECT ?1, ?2, ?3, ?4, 'admin', ?5, ?6 WHERE NOT EXISTS (SELECT 1 FROM users)",
    )
    .bind(&id)
    .bind(&email)
    .bind(name_from(&email))
    .bind(&hash)
    .bind(ctx.lang)
    .bind(state.clock.now().to_string())
    .execute(&state.db)
    .await?
    .rows_affected();
    if created == 0 {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    tracing::info!(account = id, "account created");
    let cookies = auth::start_session(&state, &id, user_agent(&headers)).await?;
    Ok((cookies, Redirect::to("/")).into_response())
}

/// Whether the public can create local accounts.
fn signup_open(state: &AppState, ctx: &Ctx) -> bool {
    state.config.auth.local && ctx.instance.signup
}

pub async fn signup_form(State(state): State<AppState>, ctx: Ctx) -> Response {
    if !signup_open(&state, &ctx) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if ctx.user.is_some() {
        return Redirect::to("/").into_response();
    }
    render(SignupPage {
        ctx,
        error: None,
        email: String::new(),
    })
}

/// Creates a local account and logs it in, while sign-up is on.
pub async fn signup(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<NewAccount>,
) -> Result {
    if !signup_open(&state, &ctx) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let created = if form.password != form.repeat {
        Err((StatusCode::UNPROCESSABLE_ENTITY, "error-password-repeat"))
    } else if state.limiter.signup_allowed(&ip) {
        let password = Some(form.password);
        let now = state.clock.now();
        admin::create_user(&state.db, &form.email, password, Role::User, ctx.lang, now).await?
    } else {
        tracing::warn!("sign-up refused: too many attempts");
        Err((StatusCode::TOO_MANY_REQUESTS, "error-rate-limited"))
    };
    match created {
        Ok(id) => {
            let cookies = auth::start_session(&state, &id, user_agent(&headers)).await?;
            Ok((cookies, auth::after_login(&state, &headers)).into_response())
        }
        Err((status, key)) => {
            let page = SignupPage {
                ctx,
                error: Some(key),
                email: form.email,
            };
            Ok((status, render(page)).into_response())
        }
    }
}

/// The field a login, sign-up or setup form starts in: the one to correct, else the first. None
/// when SSO comes first: on a phone, the keyboard would cover it.
pub(crate) fn focus(email: &str, error: &Option<&'static str>, oidc: &bool) -> &'static str {
    match error {
        None if *oidc => "",
        Some(e) if e.starts_with("error-oidc") => "",
        Some(e) if !email.is_empty() && !e.starts_with("error-email") => "password",
        _ => "email",
    }
}

pub(crate) fn login_page(
    state: &AppState,
    ctx: Ctx,
    status: StatusCode,
    error: Option<&'static str>,
    email: String,
) -> Response {
    let page = LoginPage {
        ctx,
        error,
        email,
        local: state.config.auth.local,
        oidc: state.config.auth.oidc.is_some(),
    };
    (status, render(page)).into_response()
}

pub async fn login_form(State(state): State<AppState>, ctx: Ctx) -> Response {
    if ctx.user.is_some() {
        return Redirect::to("/").into_response();
    }
    login_page(&state, ctx, StatusCode::OK, None, String::new())
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<Credentials>,
) -> Result {
    if !state.config.auth.local || !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let email = form.email.trim().to_lowercase();
    let fail = |ctx, status, error| {
        let email = email.clone();
        Ok(login_page(&state, ctx, status, Some(error), email))
    };
    if !state.limiter.login_allowed(&ip, &email) {
        tracing::warn!("login refused: too many attempts");
        return fail(ctx, StatusCode::TOO_MANY_REQUESTS, "error-rate-limited");
    }

    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, password_hash FROM users WHERE email = ? AND disabled_at IS NULL",
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await?;
    let hash = row.as_ref().and_then(|(_, h)| h.clone());
    let ok = auth::verify_password(form.password, hash).await;
    match row {
        Some((id, _)) if ok => {
            state.limiter.login_succeeded(&ip, &email);
            let cookies = auth::start_session(&state, &id, user_agent(&headers)).await?;
            Ok((cookies, auth::after_login(&state, &headers)).into_response())
        }
        row => {
            // Not what was typed: people put their password in the wrong field.
            let account = row.map(|(id, _)| id);
            tracing::warn!(account, "login failed");
            fail(ctx, StatusCode::UNAUTHORIZED, "error-login")
        }
    }
}

pub async fn logout(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let cookies = auth::end_session(&state, &user).await?;
    Ok((cookies, Redirect::to("/login")).into_response())
}

/// Where this instance is reached: its public URL, else the host the request names, if it is safe
/// to put in a script. None if unknown.
pub(crate) fn origin(state: &AppState, headers: &HeaderMap) -> Option<String> {
    Some(match &state.config.public_url {
        Some(url) => url.trim_end_matches('/').to_owned(),
        None => {
            let host = headers.get(header::HOST)?.to_str().ok()?;
            let plain = |b: u8| b.is_ascii_alphanumeric() || b".-:[]".contains(&b);
            if !host.bytes().all(plain) {
                return None;
            }
            // Without a public URL cookies are `Secure`: plain http only works locally.
            let local = ["localhost", "127.0.0.1", "[::1]"]
                .iter()
                .any(|l| host == *l || host.starts_with(&format!("{l}:")));
            format!("{}://{host}", if local { "http" } else { "https" })
        }
    })
}

/// A link that opens the quick-add page, in a new tab, with the page it is clicked on.
fn bookmarklet(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let origin = origin(state, headers)?;
    Some(format!(
        "javascript:void window.open('{origin}/add?url='+encodeURIComponent(location.href))"
    ))
}

/// What an MCP client needs to connect here with this token, in the form most of them read.
fn mcp_config(origin: &str, token: &str) -> String {
    let config = json!({"mcpServers": {"delire": {
        "type": "http",
        "url": format!("{origin}{}", mcp::PATH),
        "headers": {"Authorization": format!("Bearer {token}")},
    }}});
    format!("{config:#}")
}

/// The usual timezones: main cities for each common offset. The API takes any IANA name.
const TIMEZONES: &[&str] = &[
    "Pacific/Pago_Pago",
    "Pacific/Honolulu",
    "America/Anchorage",
    "America/Los_Angeles",
    "America/Denver",
    "America/Phoenix",
    "America/Chicago",
    "America/Mexico_City",
    "America/Bogota",
    "America/Lima",
    "America/New_York",
    "America/Toronto",
    "America/Caracas",
    "America/Halifax",
    "America/Santiago",
    "America/St_Johns",
    "America/Argentina/Buenos_Aires",
    "America/Sao_Paulo",
    "Atlantic/South_Georgia",
    "Atlantic/Azores",
    "Atlantic/Cape_Verde",
    "UTC",
    "Atlantic/Reykjavik",
    "Europe/Dublin",
    "Europe/Lisbon",
    "Europe/London",
    "Africa/Casablanca",
    "Africa/Lagos",
    "Europe/Berlin",
    "Europe/Brussels",
    "Europe/Madrid",
    "Europe/Paris",
    "Europe/Rome",
    "Europe/Stockholm",
    "Europe/Warsaw",
    "Europe/Zurich",
    "Africa/Cairo",
    "Africa/Johannesburg",
    "Asia/Jerusalem",
    "Europe/Athens",
    "Europe/Bucharest",
    "Europe/Helsinki",
    "Europe/Kyiv",
    "Africa/Nairobi",
    "Asia/Riyadh",
    "Europe/Istanbul",
    "Europe/Moscow",
    "Asia/Tehran",
    "Asia/Dubai",
    "Asia/Kabul",
    "Asia/Karachi",
    "Asia/Tashkent",
    "Asia/Kolkata",
    "Asia/Kathmandu",
    "Asia/Dhaka",
    "Asia/Yangon",
    "Asia/Bangkok",
    "Asia/Ho_Chi_Minh",
    "Asia/Jakarta",
    "Asia/Hong_Kong",
    "Asia/Manila",
    "Asia/Shanghai",
    "Asia/Singapore",
    "Asia/Taipei",
    "Australia/Perth",
    "Asia/Seoul",
    "Asia/Tokyo",
    "Australia/Adelaide",
    "Australia/Darwin",
    "Australia/Brisbane",
    "Australia/Sydney",
    "Pacific/Guadalcanal",
    "Pacific/Noumea",
    "Pacific/Auckland",
    "Pacific/Fiji",
    "Pacific/Tongatapu",
    "Pacific/Kiritimati",
];

/// The timezones to pick from, west to east, each with its UTC offset at `now` such as `+02:00`.
/// `current` is always one of them, or saving the form would change it.
fn timezones(current: &str, now: jiff::Timestamp) -> Vec<(String, String)> {
    let extra = (!TIMEZONES.contains(&current)).then_some(current);
    let mut zones: Vec<_> = TIMEZONES
        .iter()
        .copied()
        .chain(extra)
        .filter_map(|name| match jiff::tz::TimeZone::get(name) {
            Ok(tz) => {
                let at = now.to_zoned_datetime(tz);
                let label = at.strftime("%:z").to_string();
                Some((at.offset().seconds(), name.to_owned(), label))
            }
            // A current zone the system no longer knows stays, without an offset.
            Err(_) => (name == current).then(|| (0, name.to_owned(), String::new())),
        })
        .collect();
    zones.sort();
    zones
        .into_iter()
        .map(|(_, name, label)| (name, label))
        .collect()
}

pub(crate) async fn settings_page(
    state: &AppState,
    headers: &HeaderMap,
    user: User,
    ctx: Ctx,
    tab: &'static str,
    error: Option<&'static str>,
    new_token: Option<String>,
) -> Result {
    let sessions = sqlx::query_as(
        "SELECT id, user_agent, created_at, last_seen_at FROM sessions \
         WHERE user_id = ? AND expires_at > ? ORDER BY id = ? DESC, last_seen_at DESC",
    )
    .bind(&user.id)
    .bind(state.clock.now().to_string())
    .bind(&user.session_id)
    .fetch_all(&state.db)
    .await?;
    let tokens = tokens::list(&state.db, &user.id).await?;
    let has_password = state.config.auth.local
        && sqlx::query_scalar("SELECT password_hash IS NOT NULL FROM users WHERE id = ?")
            .bind(&user.id)
            .fetch_one(&state.db)
            .await?;
    let status = match error {
        None => StatusCode::OK,
        Some("error-current-password") => StatusCode::FORBIDDEN,
        Some(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    let now = state.clock.now();
    let page = SettingsPage {
        on_break: Breaks::of(&state.db, &user.id).await?.current(&user, now),
        break_days: breaks::days(&user, now),
        bookmarklet: bookmarklet(state, headers),
        mcp_config: new_token
            .as_deref()
            .and_then(|token| Some(mcp_config(&origin(state, headers)?, token))),
        agents_docs_url: AGENTS_DOCS_URL,
        timezones: if tab == "preferences" {
            timezones(&user.timezone, now)
        } else {
            Vec::new()
        },
        ctx,
        tab,
        user,
        error,
        has_password,
        sessions,
        tokens,
        new_token,
    };
    Ok((status, render(page)).into_response())
}

pub async fn settings(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
) -> Result {
    settings_page(&state, &headers, user, ctx, "preferences", None, None).await
}

pub async fn security(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
) -> Result {
    settings_page(&state, &headers, user, ctx, "security", None, None).await
}

#[derive(Deserialize)]
pub struct PreferencesForm {
    csrf: String,
    display_name: String,
    language: Lang,
    layout: Layout,
    theme: Theme,
    palette: Palette,
    timezone: String,
}

pub async fn save_preferences(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<PreferencesForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let patch = MePatch {
        display_name: Some(form.display_name),
        language: Some(form.language),
        layout: Some(form.layout),
        theme: Some(form.theme),
        palette: Some(form.palette),
        timezone: Some(form.timezone),
        ..MePatch::default()
    };
    match update_me(&state, &user, patch).await? {
        Ok(()) => Ok(Redirect::to("/settings?saved").into_response()),
        Err(error) => {
            settings_page(
                &state,
                &headers,
                user,
                ctx,
                "preferences",
                Some(error),
                None,
            )
            .await
        }
    }
}

#[derive(Deserialize)]
pub struct PasswordForm {
    csrf: String,
    current_password: String,
    password: String,
    /// The password again, to catch a typo.
    #[serde(default)]
    repeat: String,
}

pub async fn change_password(
    State(state): State<AppState>,
    user: User,
    ctx: Ctx,
    headers: HeaderMap,
    Form(form): Form<PasswordForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let repeated = form.password == form.repeat;
    let patch = MePatch {
        password: Some(form.password),
        current_password: Some(form.current_password),
        ..MePatch::default()
    };
    let changed = if repeated {
        update_me(&state, &user, patch).await?
    } else {
        Err("error-password-repeat")
    };
    match changed {
        Ok(()) => Ok(Redirect::to("/settings/security?saved").into_response()),
        Err(error) => {
            settings_page(&state, &headers, user, ctx, "security", Some(error), None).await
        }
    }
}

pub async fn revoke_session(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Result {
    if !auth::csrf_ok(&headers, Some(&form.csrf)) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let ended = sqlx::query("DELETE FROM sessions WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(&user.id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if ended > 0 {
        tracing::info!(session = id, "session ended");
    }
    Ok(Redirect::to("/settings/security").into_response())
}

/// The logged-in user's account and preferences.
#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct Me {
    id: String,
    email: String,
    display_name: String,
    role: Role,
    language: Lang,
    layout: Layout,
    theme: Theme,
    palette: Palette,
    timezone: String,
}

/// Fields to change; absent fields are kept.
#[derive(Deserialize, ToSchema, Default)]
pub struct MePatch {
    display_name: Option<String>,
    language: Option<Lang>,
    layout: Option<Layout>,
    theme: Option<Theme>,
    palette: Option<Palette>,
    /// IANA name, such as `Europe/Paris`.
    timezone: Option<String>,
    /// New password; needs `current_password`. Logs out the user's other sessions.
    password: Option<String>,
    current_password: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ApiError {
    pub error: String,
}

/// Applies `patch` to `user`. The inner error is the translation key of what was refused.
async fn update_me(
    state: &AppState,
    user: &User,
    patch: MePatch,
) -> Result<std::result::Result<(), &'static str>> {
    let display_name = patch.display_name.map(|n| n.trim().to_owned());
    if display_name
        .as_ref()
        .is_some_and(|n| n.is_empty() || n.chars().count() > 100)
    {
        return Ok(Err("error-display-name"));
    }
    let timezone = patch.timezone.map(|tz| tz.trim().to_owned());
    if timezone
        .as_ref()
        .is_some_and(|tz| jiff::tz::TimeZone::get(tz).is_err())
    {
        return Ok(Err("error-timezone"));
    }
    let password_hash = match patch.password {
        None => None,
        Some(p) if p.chars().count() < MIN_PASSWORD_LEN => return Ok(Err("error-password-short")),
        Some(p) => {
            let current: Option<String> =
                sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
                    .bind(&user.id)
                    .fetch_one(&state.db)
                    .await?;
            let given = patch.current_password.unwrap_or_default();
            if !auth::verify_password(given, current).await {
                return Ok(Err("error-current-password"));
            }
            Some(auth::hash_password(p).await?)
        }
    };

    let mut tx = db::write(&state.db).await?;
    if let Some(zone) = &timezone {
        breaks::change_zone(&mut tx, &user.id, zone, state.clock.now()).await?;
    }
    sqlx::query(
        "UPDATE users SET display_name = COALESCE(?, display_name), language = COALESCE(?, language), \
         layout = COALESCE(?, layout), theme = COALESCE(?, theme), palette = COALESCE(?, palette), timezone = COALESCE(?, timezone), \
         password_hash = COALESCE(?, password_hash) WHERE id = ?",
    )
    .bind(display_name)
    .bind(patch.language)
    .bind(patch.layout)
    .bind(patch.theme)
    .bind(patch.palette)
    .bind(timezone)
    .bind(&password_hash)
    .bind(&user.id)
    .execute(&mut *tx)
    .await?;
    if password_hash.is_some() {
        sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id <> ?")
            .bind(&user.id)
            .bind(&user.session_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    if password_hash.is_some() {
        tracing::info!("password changed");
    }
    Ok(Ok(()))
}

async fn load_me(db: &SqlitePool, id: &str) -> sqlx::Result<Me> {
    sqlx::query_as(
        "SELECT id, email, display_name, role, language, layout, theme, palette, timezone FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_one(db)
    .await
}

/// My account and preferences. Browser session only, never a token.
#[utoipa::path(get, path = "/api/v1/me", tag = "account", responses(
    (status = OK, body = Me),
    (status = UNAUTHORIZED, description = "Not logged in"),
))]
pub async fn get_me(State(state): State<AppState>, user: User) -> Result {
    Ok(Json(load_me(&state.db, &user.id).await?).into_response())
}

/// Change my display name, language, layout, theme, palette, timezone or password. Browser session only,
/// with the CSRF token in `X-CSRF-Token`.
#[utoipa::path(patch, path = "/api/v1/me", tag = "account", request_body = MePatch, responses(
    (status = OK, body = Me),
    (status = UNAUTHORIZED, description = "Not logged in"),
    (status = FORBIDDEN, description = "Missing CSRF token or wrong current password", body = ApiError),
    (status = UNPROCESSABLE_ENTITY, description = "Invalid value", body = ApiError),
))]
pub async fn patch_me(
    State(state): State<AppState>,
    user: User,
    headers: HeaderMap,
    Json(patch): Json<MePatch>,
) -> Result {
    if !auth::api_csrf_ok(&user, &headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match update_me(&state, &user, patch).await? {
        Ok(()) => Ok(Json(load_me(&state.db, &user.id).await?).into_response()),
        Err(key) => {
            let status = if key == "error-current-password" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            let body = ApiError {
                error: Lang::En.t(key),
            };
            Ok((status, Json(body)).into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usual_timezones_go_west_to_east_and_keep_mine() {
        let now = "2026-01-15T12:00:00Z".parse().unwrap();
        let zones = timezones("Europe/Oslo", now);
        // Every name is known, and mine is added.
        assert_eq!(zones.len(), TIMEZONES.len() + 1);
        assert!(zones.contains(&("Europe/Oslo".into(), "+01:00".into())));
        assert_eq!(zones[0], ("Pacific/Pago_Pago".into(), "-11:00".into()));
        assert_eq!(zones.last().unwrap().1, "+14:00");
        assert_eq!(timezones("UTC", now).len(), TIMEZONES.len());
        assert!(timezones("Gone/Zone", now).contains(&("Gone/Zone".into(), String::new())));
    }

    #[test]
    fn emails_are_checked_for_their_form_only() {
        assert_eq!(email(" Alice@Mail.Test ").unwrap(), "alice@mail.test");
        assert_eq!(email("scout@localhost").unwrap(), "scout@localhost");
        let long = format!("{}@b", "a".repeat(253));
        for bad in ["", "alice", "@b", "a@", "a@b@c", "a b@c", "a@b\tc", &long] {
            assert_eq!(email(bad), None, "{bad:?}");
        }
        assert_eq!(name_from("alice@mail.test"), "alice");
    }

    #[test]
    fn forms_start_in_the_field_to_correct() {
        assert_eq!(focus("", &None, &false), "email");
        assert_eq!(focus("", &None, &true), "");
        assert_eq!(
            focus("bob@mail.test", &Some("error-login"), &true),
            "password"
        );
        assert_eq!(
            focus("bob@mail.test", &Some("error-email-taken"), &false),
            "email"
        );
        assert_eq!(focus("", &Some("error-oidc"), &true), "");
    }
}
