use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Instant,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use jiff::{SignedDuration, Timestamp};
use rust_embed::Embed;
use sqlx::SqlitePool;
use tokio::sync::Notify;
use tower_http::{compression::CompressionLayer, set_header::SetResponseHeaderLayer};
use tracing::{Instrument, field::Empty};
use utoipa::OpenApi;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

use crate::{
    account, admin, atom, auth, breaks, config::Config, export, fetch::Fetcher, focus, guide,
    import, items, lists, mcp, oidc, sources, stats, tokens, web,
};

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Config,
    pub limiter: Arc<auth::Limiter>,
    pub clock: Clock,
    pub fetcher: Fetcher,
    /// For the OIDC provider.
    pub http: reqwest::Client,
    /// Wakes [`sources::check_hourly`].
    pub source_added: Arc<Notify>,
    /// Wakes [`crate::papers::keep_looking_up`].
    pub paper_added: Arc<Notify>,
}

impl AppState {
    pub fn new(db: SqlitePool, config: Config) -> Self {
        Self {
            db,
            config,
            limiter: Arc::default(),
            clock: Clock::default(),
            fetcher: Fetcher::web(),
            http: oidc::http_client(),
            source_added: Arc::default(),
            paper_added: Arc::default(),
        }
    }
}

/// The time every request sees: the real time, or in tests a frozen one that only `advance` moves.
#[derive(Clone, Default)]
pub struct Clock {
    frozen_at: Option<Timestamp>,
    offset: Arc<AtomicI64>,
}

impl Clock {
    /// Stopped at the current time, so a test never sees a second tick between two requests.
    pub fn frozen() -> Self {
        Self {
            frozen_at: Some(Timestamp::now()),
            ..Self::default()
        }
    }

    /// The current time to the second: stored as RFC 3339 text, which then sorts correctly.
    pub fn now(&self) -> Timestamp {
        let base = self.frozen_at.unwrap_or_else(Timestamp::now);
        Timestamp::from_second(base.as_second() + self.offset.load(Ordering::Relaxed))
            .expect("current time is in range")
    }

    pub fn advance(&self, by: SignedDuration) {
        self.offset.fetch_add(by.as_secs(), Ordering::Relaxed);
    }
}

#[derive(OpenApi)]
#[openapi(info(
    title = "délire",
    description = "A self-hosted reading queue that cleans itself",
    license(name = "AGPL-3.0-or-later", identifier = "AGPL-3.0-or-later")
))]
struct ApiDoc;

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

pub fn router(state: AppState) -> Router {
    let (api, mut openapi) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(healthz))
        .routes(routes!(readyz))
        .routes(routes!(account::get_me, account::patch_me))
        .routes(routes!(
            breaks::get_break,
            breaks::put_break,
            breaks::delete_break
        ))
        .routes(routes!(tokens::list_tokens, tokens::create_token))
        .routes(routes!(tokens::revoke_token))
        .routes(routes!(lists::list_lists, lists::create_list))
        .routes(routes!(lists::list_members, lists::post_member))
        .routes(routes!(lists::patch_member, lists::delete_member))
        .routes(routes!(
            lists::get_list,
            lists::patch_list,
            lists::remove_list
        ))
        .routes(routes!(stats::get_list_stats))
        .routes(routes!(focus::post_focus))
        .routes(routes!(focus::patch_focus, focus::delete_focus))
        .routes(routes!(sources::list_sources, sources::post_source))
        .routes(routes!(sources::patch_source, sources::delete_source))
        .routes(routes!(items::list_items, items::add_item))
        .routes(routes!(
            items::get_item,
            items::patch_item,
            items::remove_item
        ))
        .routes(routes!(items::get_thumbnail))
        .routes(routes!(items::post_refresh))
        .routes(routes!(items::put_status))
        .routes(routes!(items::put_favourite))
        .routes(routes!(items::put_note))
        .routes(routes!(items::list_tags))
        .routes(routes!(export::get_export))
        .routes(routes!(import::post_import).layer(DefaultBodyLimit::max(import::MAX_BYTES)))
        .routes(routes!(admin::list_users, admin::post_user))
        .routes(routes!(admin::patch_user, admin::remove_user))
        .routes(routes!(admin::list_sessions))
        .routes(routes!(admin::remove_session))
        .routes(routes!(admin::get_settings, admin::patch_settings))
        .split_for_parts();
    openapi.info.version = env!("CARGO_PKG_VERSION").into();

    let log = middleware::from_fn_with_state(state.config.trust_proxy, log_request);
    let auth = middleware::from_fn_with_state(state.clone(), auth::middleware);
    let mcp = mcp::service(api.clone().layer(auth.clone()).with_state(state.clone()));

    let hsts = state
        .config
        .https()
        .then(|| HeaderValue::from_static("max-age=31536000"));

    Router::new()
        .route("/", get(items::home))
        .route("/items", post(items::add_form))
        .route("/last-call", post(items::last_call_form))
        .route("/lists", get(lists::lists).post(lists::create_form))
        .route(
            "/lists/{id}",
            get(lists::general_tab).post(lists::save_form),
        )
        .route("/lists/{id}/delete", post(lists::delete_form))
        .route("/lists/{id}/focuses", post(focus::add_form))
        .route("/lists/{id}/focuses/{focus}", post(focus::change_form))
        .route("/lists/{id}/focuses/{focus}/end", post(focus::end_form))
        .route(
            "/lists/{id}/members",
            get(lists::members_tab).post(lists::add_member_form),
        )
        .route(
            "/lists/{id}/members/{user_id}",
            post(lists::permission_form),
        )
        .route(
            "/lists/{id}/members/{user_id}/remove",
            post(lists::remove_member_form),
        )
        .route(
            "/lists/{id}/feed",
            get(lists::follow_tab).post(atom::create_form),
        )
        .route("/lists/{id}/feed/remove", post(atom::remove_form))
        .route(
            "/lists/{id}/sources",
            get(lists::sources_tab).post(sources::add_form),
        )
        .route("/lists/{id}/sources/{source}", post(sources::change_form))
        .route(
            "/lists/{id}/sources/{source}/remove",
            post(sources::remove_form),
        )
        .route("/items/{id}", get(items::item_page))
        .route("/items/{id}/favourite", post(items::favourite_form))
        .route("/items/{id}/note", post(items::note_form))
        .route("/items/{id}/move", post(items::move_form))
        .route("/items/{id}/refresh", post(items::refresh_form))
        .route("/items/{id}/edit", get(items::edit_form).post(items::edit))
        .route("/items/{id}/delete", post(items::delete))
        .route("/items/{id}/status", post(items::status_form))
        .route("/browse", get(items::browse))
        .route("/favourites", get(items::favourites))
        .route("/archive", get(items::archive))
        .route("/tags", get(items::tags_page))
        .route("/stats", get(stats::page))
        .route("/tags/complete", get(items::complete_tags))
        .route("/random", get(items::random))
        .route(items::ONE, get(items::one))
        .route("/add", get(items::quick_add))
        .route(guide::PATH, get(guide::first))
        .route("/guide/{screen}", get(guide::screen))
        .route("/about", get(web::about))
        .route("/manifest.webmanifest", get(web::manifest))
        .route("/setup", get(account::setup_form).post(account::setup))
        .route("/signup", get(account::signup_form).post(account::signup))
        .route("/login", get(account::login_form).post(account::login))
        .route("/login/oidc", get(oidc::start))
        .route("/login/oidc/callback", get(oidc::callback))
        .route("/logout", post(account::logout))
        .route(
            "/settings",
            get(account::settings).post(account::save_preferences),
        )
        .route(
            "/settings/import",
            get(import::page)
                .post(import::form)
                .layer(DefaultBodyLimit::max(import::MAX_BYTES)),
        )
        .route("/settings/break", post(breaks::start_form))
        .route("/settings/break/end", post(breaks::end_form))
        .route("/settings/security", get(account::security))
        .route("/settings/password", post(account::change_password))
        .route(
            "/settings/sessions/{id}/revoke",
            post(account::revoke_session),
        )
        .route(
            "/settings/tokens",
            get(tokens::page).post(tokens::create_form),
        )
        .route("/settings/tokens/{id}/revoke", post(tokens::revoke_form))
        .route(
            "/admin",
            get(admin::settings_form).post(admin::save_settings),
        )
        .route("/admin/openalex-key/test", post(admin::test_openalex_key))
        .route(
            "/admin/openalex-key/remove",
            post(admin::remove_openalex_key),
        )
        .route(
            "/admin/users",
            get(admin::users_index).post(admin::create_form),
        )
        .route(
            "/admin/users/{id}",
            get(admin::user_page).post(admin::update_form),
        )
        .route("/admin/users/{id}/delete", post(admin::delete_form))
        .route("/admin/users/{id}/logout", post(admin::logout_form))
        .route("/assets/{*path}", get(asset))
        .route(
            "/api/v1/openapi.json",
            get(move || async move { Json(openapi) }),
        )
        .merge(api)
        .route_service(mcp::PATH, mcp)
        .layer(auth)
        // After the login layer, which would read a session and set cookies.
        .route("/feeds/{secret}", get(atom::feed))
        .with_state(state)
        .layer(SetResponseHeaderLayer::overriding(
            header::STRICT_TRANSPORT_SECURITY,
            hsts,
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(CompressionLayer::new())
        .layer(log)
}

/// Logs each request once answered, in a span that tells whatever is logged meanwhile who asks for
/// what. Never the query: it holds searches, shared links and the OIDC login code.
async fn log_request(State(trust_proxy): State<bool>, req: Request, next: Next) -> Response {
    let path = atom::loggable(req.uri().path());
    let quiet = matches!(&*path, "/healthz" | "/readyz") || path.starts_with("/assets/");
    // At the highest level, or a filter that keeps only warnings would strip them of it. The user
    // is filled in once known.
    let span = tracing::error_span!(
        "request",
        method = %req.method(),
        path = %path,
        ip = auth::client_ip(trust_proxy, req.headers(), req.extensions()),
        user = Empty,
    );
    let start = Instant::now();
    let res = next.run(req).instrument(span.clone()).await;
    let _in_span = span.enter();
    let (status, ms) = (res.status().as_u16(), start.elapsed().as_millis() as u64);
    // A target of its own, to turn off alone.
    if quiet {
        tracing::debug!(target: "delire::access", status, ms, "answered");
    } else {
        tracing::info!(target: "delire::access", status, ms, "answered");
    }
    res
}

/// Liveness: the process is up.
#[utoipa::path(get, path = "/healthz", tag = "health", responses((status = OK, description = "Alive")))]
async fn healthz() -> StatusCode {
    StatusCode::OK
}

/// Readiness: migrations ran and the database answers.
#[utoipa::path(get, path = "/readyz", tag = "health", responses(
    (status = OK, description = "Ready"),
    (status = SERVICE_UNAVAILABLE, description = "Database unavailable"),
))]
async fn readyz(State(state): State<AppState>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => StatusCode::OK,
        Err(err) => {
            tracing::warn!(%err, "readiness check failed");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

#[derive(Embed)]
#[folder = "assets/"]
struct Assets;

/// Where an asset is served, versioned by its content so browsers refetch it when it changes
/// despite the day-long cache.
pub fn asset_url(path: &str) -> String {
    let version = Assets::get(path).map_or_else(String::new, |file| {
        auth::hex(&file.metadata.sha256_hash()[..4])
    });
    format!("/assets/{path}?v={version}")
}

async fn asset(Path(path): Path<String>) -> Response {
    match Assets::get(&path) {
        Some(file) => (
            [
                (header::CONTENT_TYPE, file.metadata.mimetype().to_string()),
                (header::CACHE_CONTROL, "public, max-age=86400".to_string()),
            ],
            file.data,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
