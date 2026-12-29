use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use delire::{
    app::{AppState, Clock, router},
    config::Config,
    db,
    fetch::{Fault, Fetcher, openalex_url},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse";

/// Never touches the network: pages come from the stub fetcher. Time only moves when a test
/// advances the clock.
async fn state(config: Config) -> AppState {
    let mut state = AppState::new(db::memory().await.unwrap(), config);
    state.fetcher = Fetcher::stub();
    state.clock = Clock::frozen();
    state
}

async fn app() -> Router {
    router(state(Config::default()).await)
}

struct Res {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
    bytes: Vec<u8>,
}

impl Res {
    fn location(&self) -> &str {
        self.headers[header::LOCATION].to_str().unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

async fn send(app: Router, req: Request<Body>) -> Res {
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    Res {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
        bytes: body.to_vec(),
    }
}

async fn get(app: Router, uri: &str) -> Res {
    send(app, Request::get(uri).body(Body::empty()).unwrap()).await
}

/// A client that keeps cookies between requests, like a browser.
struct Browser {
    app: Router,
    cookies: Vec<(String, String)>,
    accept_language: Option<&'static str>,
}

impl Browser {
    fn new(app: &Router) -> Self {
        Browser {
            app: app.clone(),
            cookies: Vec::new(),
            accept_language: None,
        }
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    async fn send(&mut self, mut req: axum::http::request::Builder, body: Body) -> Res {
        if !self.cookies.is_empty() {
            let jar: Vec<String> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            req = req.header(header::COOKIE, jar.join("; "));
        }
        if let Some(lang) = self.accept_language {
            req = req.header(header::ACCEPT_LANGUAGE, lang);
        }
        let res = send(self.app.clone(), req.body(body).unwrap()).await;
        for set in res.headers.get_all(header::SET_COOKIE) {
            let set = set.to_str().unwrap();
            let (pair, attrs) = set.split_once(';').unwrap_or((set, ""));
            let (k, v) = pair.split_once('=').unwrap();
            self.cookies.retain(|(name, _)| name != k);
            if !attrs.contains("Max-Age=0") {
                self.cookies.push((k.to_owned(), v.to_owned()));
            }
        }
        res
    }

    async fn get(&mut self, uri: &str) -> Res {
        self.send(Request::get(uri), Body::empty()).await
    }

    async fn csrf(&mut self) -> String {
        if self.cookie("delire_csrf").is_none() {
            self.get("/about").await;
        }
        self.cookie("delire_csrf").unwrap().to_owned()
    }

    /// Posts a form, adding this browser's CSRF token.
    async fn post(&mut self, uri: &str, form: &[(&str, &str)]) -> Res {
        let csrf = self.csrf().await;
        let mut fields = form.to_vec();
        fields.push(("csrf", &csrf));
        self.post_raw(uri, &fields).await
    }

    async fn post_raw(&mut self, uri: &str, fields: &[(&str, &str)]) -> Res {
        let req =
            Request::post(uri).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        let body = serde_urlencoded::to_string(fields).unwrap();
        self.send(req, Body::from(body)).await
    }

    /// Posts a form as htmx does, with this browser's CSRF token.
    async fn post_htmx(&mut self, uri: &str, form: &[(&str, &str)]) -> Res {
        let csrf = self.csrf().await;
        let mut fields = form.to_vec();
        fields.push(("csrf", &csrf));
        let req = Request::post(uri)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("hx-request", "true");
        let body = serde_urlencoded::to_string(fields).unwrap();
        self.send(req, Body::from(body)).await
    }

    async fn json(&mut self, method: Method, uri: &str, value: Value, csrf: bool) -> Res {
        // The clock is frozen, so ids alone order what is added, and only to the millisecond.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if csrf {
            req = req.header("x-csrf-token", self.csrf().await);
        }
        self.send(req, Body::from(value.to_string())).await
    }

    async fn login(&mut self, name: &str, password: &str) -> Res {
        self.post("/login", &[("email", &mail(name)), ("password", password)])
            .await
    }
}

/// The email of the test user `name`; an address is kept as it is.
fn mail(name: &str) -> String {
    if name.contains('@') {
        name.to_owned()
    } else {
        format!("{name}@mail.test")
    }
}

/// Creates the admin `alice` through `/setup`; the returned browser is logged in.
async fn setup(app: &Router) -> Browser {
    let mut browser = Browser::new(app);
    let res = browser
        .post(
            "/setup",
            &[
                ("email", "alice@mail.test"),
                ("password", PASSWORD),
                ("repeat", PASSWORD),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/guide");
    browser
}

/// The user `name`, with that id too.
async fn add_user(state: &AppState, name: &str, password: &str) {
    let hash = delire::auth::hash_password(password.into()).await.unwrap();
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, language, created_at) \
         VALUES (?1, ?1 || '@mail.test', ?1, ?2, 'user', 'en', '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(hash)
    .execute(&state.db)
    .await
    .unwrap();
}

async fn list_names(state: &AppState, name: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT l.name FROM lists l JOIN memberships m ON m.list_id = l.id \
         JOIN users u ON u.id = m.user_id \
         WHERE u.display_name = ? AND m.permission = 'owner'",
    )
    .bind(name)
    .fetch_all(&state.db)
    .await
    .unwrap()
}

#[tokio::test]
async fn healthz_is_ok() {
    assert_eq!(get(app().await, "/healthz").await.status, StatusCode::OK);
}

#[tokio::test]
async fn readyz_follows_the_database() {
    let state = state(Config::default()).await;
    assert_eq!(
        get(router(state.clone()), "/readyz").await.status,
        StatusCode::OK
    );
    state.db.close().await;
    assert_eq!(
        get(router(state), "/readyz").await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn openapi_lists_endpoints() {
    let res = get(app().await, "/api/v1/openapi.json").await;
    assert_eq!(res.status, StatusCode::OK);
    let doc = res.json();
    assert_eq!(doc["info"]["title"], "délire");
    assert_eq!(doc["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["info"]["license"]["identifier"], "AGPL-3.0-or-later");
    assert!(doc["paths"]["/healthz"]["get"].is_object());
    assert!(doc["paths"]["/readyz"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/me"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/me"]["patch"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/items"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/items"]["post"].is_object());
    for method in ["get", "patch", "delete"] {
        assert!(doc["paths"]["/api/v1/items/{id}"][method].is_object());
    }
    let schemas = &doc["components"]["schemas"];
    assert_eq!(schemas["Status"]["enum"], json!(["unread", "archived"]));
    assert_eq!(
        schemas["Reason"]["enum"],
        json!(["read", "not_interesting", "expired"])
    );
    assert!(schemas["StatusChange"]["properties"]["reason"].is_object());
    assert!(doc["paths"]["/api/v1/tokens"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/tokens"]["post"].is_object());
    assert!(doc["paths"]["/api/v1/tokens/{id}"]["delete"].is_object());
    assert!(doc["paths"]["/api/v1/items/{id}/status"]["put"].is_object());
    assert!(doc["paths"]["/api/v1/items/{id}/favourite"]["put"].is_object());
    assert!(doc["paths"]["/api/v1/items/{id}/note"]["put"].is_object());
    assert!(doc["paths"]["/api/v1/items/{id}/refresh"]["post"].is_object());
    assert!(doc["paths"]["/api/v1/tags"]["get"].is_object());
    for method in ["get", "put", "delete"] {
        assert!(doc["paths"]["/api/v1/break"][method].is_object());
    }
    assert!(doc["paths"]["/api/v1/export"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/import"]["post"].is_object());
    assert!(doc["paths"]["/api/v1/items/{id}/feedback"].is_null());
    assert!(doc["paths"]["/api/v1/lists/{id}/feedback"].is_null());
    assert!(schemas["ItemDetail"].is_object() && schemas["Paper"].is_object());
    assert!(schemas["MemberState"]["properties"]["note"].is_object());
    assert!(doc["paths"]["/api/v1/lists"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/lists"]["post"].is_object());
    for method in ["get", "patch", "delete"] {
        assert!(doc["paths"]["/api/v1/lists/{id}"][method].is_object());
    }
    assert!(doc["paths"]["/api/v1/lists/{id}/members"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/members"]["post"].is_object());
    for method in ["patch", "delete"] {
        assert!(doc["paths"]["/api/v1/lists/{id}/members/{user_id}"][method].is_object());
    }
    assert!(doc["paths"]["/api/v1/lists/{id}/stats"]["get"].is_object());
    assert!(schemas["ListStats"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/focuses"]["post"].is_object());
    for method in ["patch", "delete"] {
        assert!(doc["paths"]["/api/v1/lists/{id}/focuses/{focus_id}"][method].is_object());
    }
    assert!(schemas["ListDetail"].is_object() && schemas["Focus"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/sources"]["get"].is_object());
    assert!(doc["paths"]["/api/v1/lists/{id}/sources"]["post"].is_object());
    for method in ["patch", "delete"] {
        assert!(doc["paths"]["/api/v1/lists/{id}/sources/{source_id}"][method].is_object());
    }
    assert_eq!(
        schemas["Permission"]["enum"],
        json!(["viewer", "editor", "owner"])
    );
    assert!(schemas["ListView"]["properties"]["reader"].is_null());
}

#[tokio::test]
async fn home_is_english_by_default() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let res = alice.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(
        r#"<html lang="en" data-layout="cards" data-theme="system" data-palette="delire">"#
    ));
    assert!(res.body.contains("Welcome!"));
}

#[tokio::test]
async fn pages_follow_accept_language_when_logged_out() {
    let req = Request::get("/about")
        .header(header::ACCEPT_LANGUAGE, "fr-FR,fr;q=0.9,en;q=0.8")
        .body(Body::empty())
        .unwrap();
    let res = send(app().await, req).await;
    assert!(res.body.contains(r#"<html lang="fr""#));
    assert!(res.body.contains("À propos"));
}

#[tokio::test]
async fn about_has_version_licence_and_attribution() {
    let res = get(app().await, "/about").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(env!("CARGO_PKG_VERSION")));
    assert!(res.body.contains("AGPL-3.0-or-later"));
    assert!(
        res.body
            .contains(r#"<a href="https://github.com/driquet">Damien Riquet</a>"#)
    );
}

#[tokio::test]
async fn security_headers_without_hsts_by_default() {
    let res = get(app().await, "/about").await;
    let csp = res.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(csp.contains("script-src 'self'") && !csp.contains("unsafe-inline"));
    assert_eq!(res.headers[header::X_FRAME_OPTIONS], "DENY");
    assert_eq!(res.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(res.headers.get(header::STRICT_TRANSPORT_SECURITY).is_none());
}

#[tokio::test]
async fn hsts_when_public_url_is_https() {
    let config = Config {
        public_url: Some("https://read.example.com".into()),
        ..Config::default()
    };
    let res = get(router(state(config).await), "/about").await;
    assert!(res.headers.get(header::STRICT_TRANSPORT_SECURITY).is_some());
}

#[tokio::test]
async fn assets_are_served_with_their_type() {
    let res = get(app().await, "/assets/app.css").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], "text/css");
    let res = get(app().await, "/assets/favicon.svg").await;
    assert_eq!(res.headers[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(
        get(app().await, "/assets/nope.js").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn pages_link_assets_by_content_version() {
    let body = get(app().await, "/setup").await.body;
    let (_, rest) = body.split_once(r#"href="/assets/app.css?v="#).unwrap();
    let version = &rest[..rest.find('"').unwrap()];
    assert_eq!(version.len(), 8);
    assert!(version.bytes().all(|b| b.is_ascii_hexdigit()));
    let res = get(app().await, &format!("/assets/app.css?v={version}")).await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn pages_have_no_inline_styles_or_scripts() {
    // The CSP allows only same-origin stylesheets and scripts.
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut pages = vec![get(app.clone(), "/setup").await.body];
    let mut alice = setup(&app).await;
    pages.push(get(app.clone(), "/login").await.body);
    let list = default_list(&state, "alice").await;
    let item = alice
        .add_item(
            &list,
            json!({"url": "https://example.org", "why": "Because."}),
        )
        .await
        .json();
    alice.post("/settings/tokens", &[("name", "agent")]).await;
    let page = format!("/items/{}", item["id"].as_str().unwrap());
    let edit = format!("{page}/edit");
    let settings = format!("/lists/{list}");
    // A second list brings the list navigation and pickers.
    alice.create_list(json!({"name": "Papers"})).await;
    for uri in [
        "/",
        "/?q=is:new",
        "/?q=is:fav",
        "/?q=is:archived",
        "/?q=",
        "/one-at-a-time",
        "/settings",
        "/settings/security",
        "/settings/tokens",
        "/about",
        "/add",
        "/lists",
        "/stats",
        &settings,
        &page,
        &edit,
    ] {
        let res = alice.get(uri).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        pages.push(res.body);
    }
    for body in pages {
        assert!(!body.contains(" style="));
        assert!(
            body.match_indices("<script")
                .all(|(at, _)| body[at..].starts_with("<script src=\"/assets/"))
        );
    }
}

#[tokio::test]
async fn fresh_instance_goes_to_setup_once() {
    let app = app().await;
    let res = get(app.clone(), "/").await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/setup");
    assert_eq!(get(app.clone(), "/setup").await.status, StatusCode::OK);

    let mut alice = setup(&app).await;
    let me = alice.get("/api/v1/me").await.json();
    assert_eq!(me["display_name"], "alice");
    assert_eq!(me["role"], "admin");

    // Once a user exists, setup is closed.
    let mut other = Browser::new(&app);
    assert_eq!(other.get("/").await.location(), "/login");
    assert_eq!(other.get("/setup").await.location(), "/login");
    let res = other
        .post(
            "/setup",
            &[
                ("email", "mallory@mail.test"),
                ("password", PASSWORD),
                ("repeat", PASSWORD),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn setup_validates_its_input() {
    let app = app().await;
    let mut browser = Browser::new(&app);
    let res = browser
        .post(
            "/setup",
            &[
                ("email", "alice@mail.test"),
                ("password", "short"),
                ("repeat", "short"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("at least 8 characters"));
    let res = browser
        .post(
            "/setup",
            &[
                ("email", "a b@mail.test"),
                ("password", PASSWORD),
                ("repeat", PASSWORD),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let typo = [("email", "alice@mail.test"), ("password", PASSWORD)];
    let res = browser
        .post(
            "/setup",
            &[&typo[..], &[("repeat", "correct hrose")]].concat(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("not the same"));
    assert_eq!(browser.get("/").await.location(), "/setup");
}

#[tokio::test]
async fn login_and_logout() {
    let app = app().await;
    setup(&app).await;

    let mut browser = Browser::new(&app);
    let res = browser.login("alice", "wrong password").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(res.body.contains("Wrong email or password."));
    let res = browser.login("nobody", PASSWORD).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let res = browser.login("Alice", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let set: Vec<&str> = res
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    let session = set
        .iter()
        .find(|c| c.starts_with("delire_session="))
        .unwrap();
    assert!(session.contains("HttpOnly") && session.contains("SameSite=Lax"));
    assert!(session.contains("Secure"));
    assert!(session.contains(&format!("Max-Age={}", 30 * 86_400)));
    assert_eq!(browser.get("/").await.status, StatusCode::OK);

    let token = browser.cookie("delire_session").unwrap().to_owned();
    let res = browser.post("/logout", &[]).await;
    assert_eq!(res.location(), "/login");
    assert!(browser.cookie("delire_session").is_none());

    // The old cookie is dead server-side too.
    let req = Request::get("/api/v1/me")
        .header(header::COOKIE, format!("delire_session={token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(app, req).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cookies_are_not_secure_on_plain_http() {
    let config = Config {
        public_url: Some("http://192.168.1.10:8080".into()),
        ..Config::default()
    };
    let res = get(router(state(config).await), "/about").await;
    let csrf = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(csrf.starts_with("delire_csrf=") && !csrf.contains("Secure"));
}

#[tokio::test]
async fn forms_and_api_writes_need_the_csrf_token() {
    let app = app().await;
    let mut alice = setup(&app).await;

    let res = alice.post_raw("/logout", &[]).await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "missing field"
    );
    let res = alice.post_raw("/logout", &[("csrf", "forged")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(
        alice.get("/").await.status,
        StatusCode::OK,
        "still logged in"
    );

    let mut fresh = Browser::new(&app);
    let res = fresh
        .post_raw(
            "/login",
            &[
                ("csrf", ""),
                ("email", "alice@mail.test"),
                ("password", PASSWORD),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let patch = json!({ "display_name": "Al" });
    let res = alice
        .json(Method::PATCH, "/api/v1/me", patch.clone(), false)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn login_is_rate_limited_per_account() {
    let app = app().await;
    setup(&app).await;
    let mut browser = Browser::new(&app);
    for _ in 0..10 {
        let res = browser.login("alice", "wrong password").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }
    let res = browser.login("alice", PASSWORD).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(res.body.contains("Too many attempts."));
}

#[tokio::test]
async fn login_attempts_sent_at_once_are_all_counted() {
    let app = app().await;
    setup(&app).await;
    // Those that succeed do not count.
    for _ in 0..12 {
        let res = Browser::new(&app).login("alice", PASSWORD).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
    }
    let mut attempts = tokio::task::JoinSet::new();
    for _ in 0..25 {
        let mut browser = Browser::new(&app);
        attempts.spawn(async move { browser.login("alice", "wrong password").await.status });
    }
    let checked = attempts.join_all().await;
    let checked = checked.iter().filter(|s| **s == StatusCode::UNAUTHORIZED);
    assert_eq!(checked.count(), 10);
}

#[tokio::test]
async fn login_is_rate_limited_per_ip() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    setup(&app).await;
    let mut browser = Browser::new(&app);
    for i in 0..30 {
        let res = browser.login(&format!("user{i}"), "wrong password").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }
    let res = browser.login("alice", PASSWORD).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn first_login_creates_the_default_list_once() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    setup(&app).await;
    assert_eq!(list_names(&state, "alice").await, ["Reading"]);
    Browser::new(&app).login("alice", PASSWORD).await;
    assert_eq!(list_names(&state, "alice").await, ["Reading"]);

    // Its name follows the user's language at first login.
    add_user(&state, "bob", PASSWORD).await;
    sqlx::query("UPDATE users SET language = 'fr' WHERE display_name = 'bob'")
        .execute(&state.db)
        .await
        .unwrap();
    assert!(list_names(&state, "bob").await.is_empty());
    Browser::new(&app).login("bob", PASSWORD).await;
    assert_eq!(list_names(&state, "bob").await, ["À lire"]);
}

#[tokio::test]
async fn the_first_login_opens_the_guide() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    assert_eq!(alice.login("alice", PASSWORD).await.location(), "/");

    // An account made by an administrator: once, at its first login.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    assert_eq!(bob.login("bob", PASSWORD).await.location(), "/guide");
    assert_eq!(bob.login("bob", PASSWORD).await.location(), "/");

    // A shared link comes first.
    add_user(&state, "carol", PASSWORD).await;
    let mut phone = Browser::new(&app);
    let shared = "/add?url=https%3A%2F%2Fexample.org";
    phone.get(shared).await;
    assert_eq!(phone.login("carol", PASSWORD).await.location(), shared);

    // Logged out, a link to a screen comes back to it.
    let mut other = Browser::new(&app);
    assert_eq!(other.get("/guide/feeds").await.location(), "/login");
    let res = other.login("alice", PASSWORD).await;
    assert_eq!(res.location(), "/guide/feeds");
}

#[tokio::test]
async fn the_guide_goes_screen_by_screen() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_user(&state, "bob", PASSWORD).await;
    alice
        .post(
            &format!("/lists/{list}/members"),
            &[("email", "bob@mail.test"), ("permission", "viewer")],
        )
        .await;
    alice.patch_settings(json!({"ttl_high_days": 45})).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;

    for lang in ["en", "fr"] {
        sqlx::query("UPDATE users SET language = ?")
            .bind(lang)
            .execute(&state.db)
            .await
            .unwrap();
        let mut at = bob.get("/guide").await.location().to_owned();
        assert_eq!(at, "/guide/expiry");
        let mut screens = 0;
        loop {
            let res = bob.get(&at).await;
            assert_eq!(res.status, StatusCode::OK, "{at}");
            let page = res.body;
            screens += 1;
            assert!(!page.contains("Unknown localization"), "{at}");
            let place = [
                format!("Screen {screens} of 6"),
                format!("Écran {screens} sur 6"),
            ];
            assert!(place.iter().any(|p| page.contains(p)), "{at}");
            // The page allows no inline style.
            assert!(!page.contains("style="), "{at}");
            assert!(page.contains(r#"class="skip"><a href="/">"#), "{at}");
            assert_eq!(page.contains(r#"rel="prev""#), screens > 1, "{at}");
            // This instance's times.
            let own = page.contains("45 days") || page.contains("45 jours");
            assert_eq!(own, at == "/guide/expiry", "{at}");
            // Shown once: they wait for the next page.
            assert!(!page.contains(r#"class="alerts""#), "{at}");
            match page.split_once(r#"rel="next" href=""#) {
                Some((_, next)) => at = next.split('"').next().unwrap().to_owned(),
                None => {
                    assert!(page.contains(r#"href="/add""#));
                    break;
                }
            }
        }
        assert_eq!(screens, 6);
    }
    let home = bob.get("/").await.body;
    assert!(home.contains(r#"class="alerts""#));
    assert!(home.contains(r#"href="/guide""#));
    assert_eq!(bob.get("/guide/nope").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn setup_takes_the_browser_language() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut browser = Browser::new(&app);
    browser.accept_language = Some("fr");
    browser
        .post(
            "/setup",
            &[
                ("email", "alice@mail.test"),
                ("password", PASSWORD),
                ("repeat", PASSWORD),
            ],
        )
        .await;
    assert_eq!(list_names(&state, "alice").await, ["À lire"]);
    assert_eq!(browser.get("/api/v1/me").await.json()["language"], "fr");
}

#[tokio::test]
async fn me_reads_and_changes_preferences() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let me = alice.get("/api/v1/me").await.json();
    assert_eq!(me["display_name"], "alice");
    assert_eq!(me["layout"], "cards");
    assert_eq!(me["theme"], "system");
    assert_eq!(me["palette"], "delire");
    assert_eq!(me["timezone"], "UTC");

    let patch = json!({
        "display_name": "Alice",
        "language": "fr",
        "layout": "cards",
        "theme": "dark",
        "palette": "gruvbox",
        "timezone": "Europe/Paris",
    });
    let res = alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
    assert_eq!(res.status, StatusCode::OK);
    let me = res.json();
    assert_eq!(me["display_name"], "Alice");
    assert_eq!(me["language"], "fr");
    assert_eq!(me["layout"], "cards");
    assert_eq!(me["timezone"], "Europe/Paris");

    // The user's language beats Accept-Language; the theme reaches the page.
    alice.accept_language = Some("en");
    let res = alice.get("/").await;
    assert!(res.body.contains(
        r#"<html lang="fr" data-layout="cards" data-theme="dark" data-palette="gruvbox">"#
    ));
    assert!(res.body.contains(r##"content="#1d2021""##));
    assert!(res.body.contains("Bienvenue"));

    for bad in [
        json!({ "timezone": "Mars/Olympus" }),
        json!({ "display_name": "  " }),
        json!({ "language": "de" }),
        json!({ "layout": "newspaper" }),
        json!({ "palette": "beige" }),
        json!({ "password": "short", "current_password": PASSWORD }),
    ] {
        let res = alice
            .json(Method::PATCH, "/api/v1/me", bad.clone(), true)
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

#[tokio::test]
async fn changing_the_password_needs_the_current_one_and_logs_out_elsewhere() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let mut phone = Browser::new(&app);
    phone.login("alice", PASSWORD).await;

    let wrong = json!({ "password": "new password", "current_password": "nope" });
    let res = alice.json(Method::PATCH, "/api/v1/me", wrong, true).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let form = [("current_password", PASSWORD), ("password", "new password")];
    let typo = [&form[..], &[("repeat", "new pasword")]].concat();
    let res = alice.post("/settings/password", &typo).await;
    assert!(res.body.contains("not the same"));
    let form = [&form[..], &[("repeat", "new password")]].concat();
    let res = alice.post("/settings/password", &form).await;
    assert_eq!(res.location(), "/settings/security?saved");
    let page = alice.get(res.location()).await.body;
    assert!(page.contains("Saved."));
    assert!(
        !alice
            .get("/settings/security")
            .await
            .body
            .contains("Saved.")
    );
    assert_eq!(alice.get("/").await.status, StatusCode::OK);
    assert_eq!(phone.get("/").await.location(), "/login");

    let mut browser = Browser::new(&app);
    assert_eq!(
        browser.login("alice", PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser.login("alice", "new password").await.status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn settings_page_saves_preferences() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let res = alice.get("/settings").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(
        res.body
            .contains(r#"<option value="Europe/Paris">Europe/Paris (UTC+0"#)
    );
    assert!(
        res.body
            .contains(r#"<option value="Asia/Kolkata">Asia/Kolkata (UTC+05:30)</option>"#)
    );
    assert!(
        res.body
            .contains(r#"<option value="UTC" selected>UTC (UTC+00:00)</option>"#)
    );
    let cards = r#"name="layout" value="cards" checked"#;
    assert!(res.body.contains(cards));

    let form = [
        ("display_name", "Alice"),
        ("language", "fr"),
        ("layout", "cards"),
        ("theme", "light"),
        ("palette", "solarized"),
        ("timezone", "Nope/Nope"),
    ];
    let res = alice.post("/settings", &form).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Unknown timezone."));

    let form = [
        ("display_name", "Alice"),
        ("language", "fr"),
        ("layout", "cards"),
        ("theme", "light"),
        ("palette", "solarized"),
        ("timezone", "America/New_York"),
    ];
    assert_eq!(
        alice.post("/settings", &form).await.location(),
        "/settings?saved"
    );
    let res = alice.get("/settings").await;
    assert!(res.body.contains(r#"data-theme="light""#));
    assert!(
        res.body
            .contains(r#"name="palette" value="solarized" checked"#)
    );
    assert!(res.body.contains(cards));
    assert!(res.body.contains("Fuseau horaire"));
    assert!(
        res.body
            .contains(r#"<option value="America/New_York" selected>America/New_York (UTC-0"#)
    );

    let form = [
        ("display_name", "Alice"),
        ("language", "fr"),
        ("layout", "dense"),
        ("theme", "light"),
        ("palette", "solarized"),
        ("timezone", "UTC"),
    ];
    alice.post("/settings", &form).await;
    let res = alice.get("/settings").await;
    assert!(res.body.contains(r#"data-layout="dense""#));
    assert!(res.body.contains(r#"name="layout" value="dense" checked"#));
    assert_eq!(alice.get("/api/v1/me").await.json()["layout"], "dense");

    let patch = json!({ "layout": "grid" });
    alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
    let res = alice.get("/settings").await;
    assert!(res.body.contains(r#"data-layout="grid""#));
    assert!(res.body.contains(r#"name="layout" value="grid" checked"#));
}

#[tokio::test]
async fn sessions_are_listed_and_revoked() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let mut phone = Browser::new(&app);
    let req = Request::post("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::USER_AGENT, "PhoneBrowser/1.0");
    let csrf = phone.csrf().await;
    let body = serde_urlencoded::to_string([
        ("csrf", csrf.as_str()),
        ("email", "alice@mail.test"),
        ("password", PASSWORD),
    ])
    .unwrap();
    assert_eq!(
        phone.send(req, Body::from(body)).await.status,
        StatusCode::SEE_OTHER
    );

    let res = alice.get("/settings/security").await;
    assert!(res.body.contains("PhoneBrowser/1.0"));
    // Mine comes first, though the other was opened later; it logs out instead.
    let at = |s: &str| res.body.find(s).unwrap();
    assert!(at("this session") < at("PhoneBrowser/1.0"));
    assert_eq!(res.body.matches("/revoke\"").count(), 1);

    let phone_id: String =
        sqlx::query_scalar("SELECT id FROM sessions WHERE user_agent = 'PhoneBrowser/1.0'")
            .fetch_one(&state.db)
            .await
            .unwrap();

    // Another user cannot revoke it.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    bob.post(&format!("/settings/sessions/{phone_id}/revoke"), &[])
        .await;
    assert_eq!(phone.get("/").await.status, StatusCode::OK);

    let res = alice
        .post(&format!("/settings/sessions/{phone_id}/revoke"), &[])
        .await;
    assert_eq!(res.location(), "/settings/security");
    assert_eq!(phone.get("/").await.location(), "/login");
    assert_eq!(alice.get("/").await.status, StatusCode::OK);
    assert!(
        !alice
            .get("/settings/security")
            .await
            .body
            .contains("PhoneBrowser/1.0")
    );
}

#[tokio::test]
async fn anonymous_requests_are_turned_away() {
    let app = app().await;
    setup(&app).await;
    for page in ["/", "/settings", "/settings/security", "/settings/tokens"] {
        let res = get(app.clone(), page).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{page}");
        assert_eq!(res.location(), "/login");
    }
    assert_eq!(
        get(app.clone(), "/api/v1/me").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(get(app, "/login").await.status, StatusCode::OK);
}

#[tokio::test]
async fn sessions_expire() {
    let config = Config {
        session_days: 0,
        ..Config::default()
    };
    let app = router(state(config).await);
    let mut alice = setup(&app).await;
    assert_eq!(alice.get("/").await.location(), "/login");
}

#[tokio::test]
async fn cleanup_drops_only_expired_sessions() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut old = setup(&app).await;
    state.clock.advance(days(20));
    let mut recent = Browser::new(&app);
    recent.login("alice", PASSWORD).await;

    let clean = || delire::auth::drop_expired_sessions(&state.db, state.clock.now());
    assert_eq!(clean().await.unwrap(), 0);
    // The first session reaches its 30 days; the second has 20 left.
    state.clock.advance(days(10));
    assert_eq!(clean().await.unwrap(), 1);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(left, 1);
    assert_eq!(old.get("/").await.location(), "/login");
    assert_eq!(recent.get("/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn disabled_users_lose_their_sessions() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    sqlx::query("UPDATE users SET disabled_at = '2026-01-01T00:00:00Z'")
        .execute(&state.db)
        .await
        .unwrap();
    assert_eq!(alice.get("/").await.location(), "/login");
    let res = Browser::new(&app).login("alice", PASSWORD).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

/// The id of `name`'s default list.
async fn default_list(state: &AppState, name: &str) -> String {
    sqlx::query_scalar(
        "SELECT m.list_id FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE u.display_name = ? ORDER BY m.created_at LIMIT 1",
    )
    .bind(name)
    .fetch_one(&state.db)
    .await
    .unwrap()
}

/// A second list owned by nobody, with `name` as a member at `permission`.
async fn add_membership(state: &AppState, list_id: &str, name: &str, permission: &str) {
    sqlx::query("INSERT OR IGNORE INTO lists (id, name, created_at) VALUES (?, 'Other', '2026-01-01T00:00:00Z')")
        .bind(list_id)
        .execute(&state.db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO memberships (list_id, user_id, permission, created_at) \
         SELECT ?, id, ?, '2026-01-01T00:00:00Z' FROM users WHERE display_name = ?",
    )
    .bind(list_id)
    .bind(permission)
    .bind(name)
    .execute(&state.db)
    .await
    .unwrap();
}

fn days(n: i64) -> jiff::SignedDuration {
    jiff::SignedDuration::from_hours(24 * n)
}

impl Browser {
    async fn add_item(&mut self, list: &str, item: Value) -> Res {
        self.json(
            Method::POST,
            &format!("/api/v1/lists/{list}/items"),
            item,
            true,
        )
        .await
    }

    async fn titles(&mut self, list: &str, sort: &str) -> Vec<String> {
        // The queue: my unread items.
        let uri = match sort {
            "" => format!("/api/v1/lists/{list}/items?q=is:unread"),
            sort => format!("/api/v1/lists/{list}/items?q=is:unread&sort={sort}"),
        };
        let res = self.get(&uri).await;
        assert_eq!(res.status, StatusCode::OK);
        res.json()
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[tokio::test]
async fn adding_a_known_url_returns_the_existing_item() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    let res = alice
        .add_item(
            &list,
            json!({"url": "https://Example.org/post?b=2&a=1", "title": "First"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let first = res.json();
    assert_eq!(first["canonical_url"], "https://example.org/post?a=1&b=2");
    assert_eq!(first["url"], "https://Example.org/post?b=2&a=1");

    let res = alice
        .add_item(
            &list,
            json!({"url": "https://example.org/post?a=1&utm_source=rss&b=2#top", "title": "Second"}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let known = res.json();
    assert_eq!(known["id"], first["id"]);
    assert_eq!(known["title"], "First");
    assert_eq!(known["status"], "unread");
    assert_eq!(known["states"][0]["name"], "alice");

    // Another address of the same page is the same item, which still opens as it was added.
    let pdf = "https://arxiv.org/pdf/1810.04805v2";
    let paper = alice.add_item(&list, json!({"url": pdf})).await;
    assert_eq!(paper.status, StatusCode::CREATED);
    let res = alice
        .add_item(&list, json!({"url": "https://arxiv.org/abs/1810.04805"}))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["id"], paper.json()["id"]);
    assert_eq!(res.json()["url"], pdf);

    // The same URL in another list is a different item.
    add_membership(&state, "other", "alice", "editor").await;
    let res = alice
        .add_item("other", json!({"url": "https://example.org/post?a=1&b=2"}))
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_ne!(res.json()["id"], first["id"]);
}

#[tokio::test]
async fn a_known_url_is_shown_never_revived() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_user(&state, "bob", PASSWORD).await;
    add_membership(&state, &list, "bob", "editor").await;
    let url = "https://example.org/old";
    let id = alice
        .add_item(&list, json!({"url": url, "title": "Old"}))
        .await
        .json()["id"]
        .clone();

    // Left untouched past its time to live, then added again.
    state.clock.advance(days(15));
    let res = alice.add_item(&list, json!({"url": url})).await;
    assert_eq!(res.status, StatusCode::OK);
    let known = res.json();
    assert_eq!(known["id"], id);
    assert_eq!(known["status"], "archived");
    assert_eq!(known["reason"], "expired");
    let states = known["states"].as_array().unwrap();
    assert_eq!(states.len(), 2);
    for s in states {
        assert_eq!(s["status"], "archived", "{s}");
        assert_eq!(s["reason"], "expired", "{s}");
    }

    // The web form shows the existing item, still archived.
    let res = alice
        .post("/items", &[("list_id", &list), ("url", url)])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let page = format!("/items/{}", id.as_str().unwrap());
    assert_eq!(res.location(), page);
    let name: String = sqlx::query_scalar("SELECT name FROM lists WHERE id = ?")
        .bind(&list)
        .fetch_one(&state.db)
        .await
        .unwrap();
    let body = alice.get(&page).await.body;
    assert!(body.contains(&format!("Already in {name}.")), "{body}");
    assert!(!alice.get(&page).await.body.contains("Already in"));
    let api = format!("/api/v1/items/{}", id.as_str().unwrap());
    assert_eq!(alice.get(&api).await.json()["status"], "archived");

    // In the member's language.
    sqlx::query("UPDATE users SET language = 'fr' WHERE display_name = 'bob'")
        .execute(&state.db)
        .await
        .unwrap();
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    bob.post("/items", &[("list_id", &list), ("url", url)])
        .await;
    assert!(
        bob.get(&page)
            .await
            .body
            .contains(&format!("Déjà dans {name}."))
    );
}

#[tokio::test]
async fn items_get_defaults_and_an_expiry() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    let item = alice
        .add_item(
            &list,
            json!({"url": "https://example.org/a", "tags": [" NLP", "nlp", ""]}),
        )
        .await
        .json();
    assert_eq!(item["title"], "https://example.org/a");
    assert_eq!(item["type"], "other");
    assert_eq!(item["importance"], "normal");
    assert_eq!(item["tags"], json!(["nlp"]));
    assert_eq!(item["source"], Value::Null);
    let created: jiff::Timestamp = item["created_at"].as_str().unwrap().parse().unwrap();
    let expires: jiff::Timestamp = item["expires_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(expires - created, days(14));

    let item = alice
        .add_item(
            &list,
            json!({
                "url": "https://example.org/b", "title": "Distilling", "type": "post",
                "source": "example.org RSS", "importance": "must", "why": "Follow-up",
                "summary": "Short.", "tags": ["nlp"], "read_minutes": 12
            }),
        )
        .await
        .json();
    assert_eq!(item["importance"], "must");
    assert_eq!(item["expires_at"], Value::Null);
    assert_eq!(item["read_minutes"], 12);
    assert_eq!(item["why"], "Follow-up");
}

/// A page of `words` words, with text no reader sees around it.
fn page(head: &str, words: usize) -> String {
    format!(
        "<html><head>{head}<style>p {{ a b c }}</style></head><body>\
         <nav>Home About Contact</nav><script>var a = 1 + 2;</script>\
         <noscript>enable scripts</noscript><p>{}</p></body></html>",
        vec!["word"; words].join(" ")
    )
}

#[tokio::test]
async fn adding_a_url_reads_the_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    state.fetcher.serve(
        "https://example.org/og",
        page(
            r#"<title>Plain</title>
               <meta property="og:title" content=" Distilling
                 knowledge ">
               <meta property="og:site_name" content="Example Blog">
               <meta property="og:description" content="On &amp; on.">
               <meta property="og:image" content="/img/cover.png">"#,
            231,
        ),
    );
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/og"}))
        .await
        .json();
    assert_eq!(item["title"], "Distilling knowledge");
    assert_eq!(item["source"], "Example Blog");
    assert_eq!(item["summary"], "On & on.");
    assert_eq!(item["image_url"], "https://example.org/img/cover.png");
    // 231 visible words: two minutes; nav, script, style and noscript are not read.
    assert_eq!(item["read_minutes"], 2);

    // Without Open Graph: the <title> and the domain.
    state.fetcher.serve(
        "https://www.example.com/plain",
        page("<title> Plain </title>", 230),
    );
    let item = alice
        .add_item(&list, json!({"url": "https://www.example.com/plain"}))
        .await
        .json();
    assert_eq!(item["title"], "Plain");
    assert_eq!(item["source"], "example.com");
    // No description: the page's first paragraph, cut.
    let summary = item["summary"].as_str().unwrap();
    assert!(summary.starts_with("word word") && summary.ends_with('…'));
    assert_eq!(item["image_url"], Value::Null);
    assert_eq!(item["read_minutes"], 1);
}

#[tokio::test]
async fn given_fields_are_never_overwritten_by_the_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    state.fetcher.serve(
        "https://example.org/a",
        page(
            r#"<meta property="og:title" content="Page title">
               <meta property="og:description" content="Page summary">"#,
            1000,
        ),
    );
    let item = alice
        .add_item(
            &list,
            json!({"url": "https://example.org/a", "title": "Mine", "read_minutes": 3,
                   "image_url": "https://cdn.example.org/mine.png"}),
        )
        .await
        .json();
    assert_eq!(item["title"], "Mine");
    assert_eq!(item["read_minutes"], 3);
    assert_eq!(item["image_url"], "https://cdn.example.org/mine.png");
    // What was left out still comes from the page.
    assert_eq!(item["summary"], "Page summary");
    assert_eq!(item["source"], "example.org");

    // Adding it again gives back the item as it is.
    state.fetcher.serve(
        "https://example.org/a",
        page(r#"<meta property="og:title" content="Changed">"#, 1),
    );
    let res = alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let known = res.json();
    for field in [
        "id",
        "title",
        "summary",
        "source",
        "read_minutes",
        "image_url",
    ] {
        assert_eq!(known[field], item[field], "{field}");
    }
}

/// A YouTube page: its text is only a footer, whatever the video.
fn youtube(duration: &str) -> String {
    let head = format!(
        r#"<title>Talk</title><meta property="og:type" content="video.other">
           <meta itemprop="duration" content="{duration}">"#
    );
    page(&head, 27)
}

#[tokio::test]
async fn a_video_shows_how_long_it_lasts_or_nothing() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    let url = "https://youtu.be/dQw4w9WgXcQ";
    state.fetcher.serve(url, youtube("PT1H3M34S"));
    let item = alice.add_item(&list, json!({ "url": url })).await.json();
    assert_eq!(item["type"], "video");
    assert_eq!(item["read_minutes"], 64);
    let item_page = format!("/items/{}", id(&item));
    for uri in ["/", item_page.as_str()] {
        assert!(alice.get(uri).await.body.contains("64\u{a0}min video<"));
    }

    // On air, or a page that is not the video's: no time, until a refresh finds one.
    let url = "https://www.youtube.com/live/aaaaaaaaaaa";
    state.fetcher.serve(url, page("<title>Live</title>", 500));
    let item = alice.add_item(&list, json!({ "url": url })).await.json();
    assert_eq!(item["title"], "Live");
    assert_eq!(item["read_minutes"], Value::Null);
    state.fetcher.serve(url, youtube("PT12M"));
    let refresh = format!("/items/{}/refresh", id(&item));
    let body = alice.post_htmx(&refresh, &[]).await.body;
    assert!(body.contains("Filled in: type, length.") && body.contains("12\u{a0}min video<"));

    // Another site's page that does not say it is a video; what is given stays.
    let url = "https://vimeo.com/1";
    state.fetcher.serve(url, page("<title>Film</title>", 300));
    let new = json!({"url": url, "type": "video"});
    let item = alice.add_item(&list, new).await.json();
    assert_eq!(item["read_minutes"], Value::Null);
    let new = json!({"url": "https://vimeo.com/2", "type": "video", "read_minutes": 5});
    let item = alice.add_item(&list, new).await.json();
    assert_eq!(item["read_minutes"], 5);
    let url = "https://www.youtube.com/watch?v=bbbbbbbbbbb";
    state.fetcher.serve(url, youtube("PT12M"));
    let new = json!({"url": url, "read_minutes": 5});
    let item = alice.add_item(&list, new).await.json();
    assert_eq!(item["read_minutes"], 5);
}

/// A page that says it is a video, and how long in schema.org's terms.
fn video_page(duration: &str) -> String {
    let data = json!({"@type": "VideoObject", "duration": duration});
    let head = format!(
        r#"<title>Film</title><meta property="og:type" content="video.other">
           <script type="application/ld+json">{data}</script>"#
    );
    page(&head, 500)
}

#[tokio::test]
async fn a_page_that_says_it_is_a_video_makes_the_item_one() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let url = |n: u8| format!("https://videos.example.org/{n}");
    for (n, duration, given, kind, minutes) in [
        (1, "PT19M11S", json!({}), "video", json!(20)),
        (2, "", json!({}), "video", Value::Null),
        // The add form sends "other" unless another is chosen.
        (3, "PT19M", json!({"type": "other"}), "video", json!(19)),
        (4, "PT19M", json!({"type": "rss"}), "video", json!(19)),
        (5, "PT19M", json!({"read_minutes": 5}), "video", json!(5)),
        // A chosen type stays, and its words count.
        (6, "PT19M", json!({"type": "article"}), "article", json!(3)),
    ] {
        state.fetcher.serve(&url(n), video_page(duration));
        let mut new = given.clone();
        new["url"] = json!(url(n));
        let item = alice.add_item(&list, new).await.json();
        assert_eq!(item["type"], kind, "{given}");
        assert_eq!(item["read_minutes"], minutes, "{given}");
    }

    // Its page could not be read when it was added.
    let item = alice.add_item(&list, json!({"url": url(7)})).await.json();
    assert_eq!(item["type"], "other");
    state.fetcher.serve(&url(7), video_page("PT19M"));
    let refresh = format!("/api/v1/items/{}/refresh", id(&item));
    let res = alice.json(Method::POST, &refresh, json!({}), true).await;
    assert_eq!(res.json()["type"], "video");
    assert_eq!(res.json()["read_minutes"], 19);

    // One that has a time keeps its type: the time may be a count of words.
    state.fetcher.serve(&url(8), page("", 300));
    let item = alice.add_item(&list, json!({"url": url(8)})).await.json();
    state.fetcher.serve(&url(8), video_page("PT19M"));
    let refresh = format!("/api/v1/items/{}/refresh", id(&item));
    let res = alice.json(Method::POST, &refresh, json!({}), true).await;
    assert_eq!(res.json()["title"], "Film");
    assert_eq!(res.json()["type"], "other");
    assert_eq!(res.json()["read_minutes"], 2);
}

#[tokio::test]
async fn an_item_that_becomes_a_video_loses_its_time_unless_one_is_sent() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut ids = Vec::new();
    for n in 0..4 {
        let url = format!("https://example.org/{n}");
        state.fetcher.serve(&url, page("<title>Page</title>", 300));
        let item = alice.add_item(&list, json!({ "url": url })).await.json();
        assert_eq!(item["read_minutes"], 2);
        ids.push(id(&item));
    }
    let video = json!({"type": "video"});
    for (id, patch, minutes) in [
        (&ids[0], json!({"why": "W"}), json!(2)),
        (&ids[0], json!({"type": "article"}), json!(2)),
        (&ids[0], video.clone(), Value::Null),
        // The same number, but sent for the video. It was one already the second time.
        (
            &ids[1],
            json!({"type": "video", "read_minutes": 2}),
            json!(2),
        ),
        (&ids[1], video.clone(), json!(2)),
        (&ids[1], json!({"type": "article"}), json!(2)),
    ] {
        let uri = format!("/api/v1/items/{id}");
        let res = alice.json(Method::PATCH, &uri, patch.clone(), true).await;
        assert_eq!(res.json()["read_minutes"], minutes, "{patch}");
    }
    // The form sends the time it was shown, which is not one given for the video.
    for (id, sent, minutes) in [(&ids[2], "2", Value::Null), (&ids[3], "9", json!(9))] {
        let fields = [("title", "T"), ("type", "video"), ("read_minutes", sent)];
        let res = alice.post(&format!("/items/{id}/edit"), &fields).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        assert_eq!(alice.item(id).await["read_minutes"], minutes, "{sent}");
    }

    // A YouTube address was a video whatever its type.
    let url = "https://www.youtube.com/watch?v=ccccccccccc";
    state.fetcher.serve(url, youtube("PT12M"));
    let item = alice.add_item(&list, json!({ "url": url })).await.json();
    let uri = format!("/api/v1/items/{}", id(&item));
    let res = alice.json(Method::PATCH, &uri, video, true).await;
    assert_eq!(res.json()["read_minutes"], 12);

    // Not a video after all: a refresh counts the words again.
    let uri = format!("/api/v1/items/{}", ids[0]);
    let article = json!({"type": "article"});
    alice.json(Method::PATCH, &uri, article, true).await;
    let refresh = format!("{uri}/refresh");
    let res = alice.json(Method::POST, &refresh, json!({}), true).await;
    assert_eq!(res.json()["read_minutes"], 2);
}

#[tokio::test]
async fn a_failed_fetch_falls_back_to_the_url() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/gone"}))
        .await
        .json();
    assert_eq!(item["title"], "https://example.org/gone");
    for field in ["source", "summary", "image_url", "read_minutes"] {
        assert_eq!(item[field], Value::Null, "{field}");
    }
    assert_eq!(item["thumbnail"], false);
}

/// A `width` × `height` PNG.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(width, height, image::Rgb([200, 80, 40]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[tokio::test]
async fn the_page_image_becomes_a_thumbnail_served_to_members() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    state.fetcher.serve(
        "https://example.org/og",
        r#"<title>Cover</title><meta property="og:image" content="/cover.png">"#,
    );
    state
        .fetcher
        .serve("https://example.org/cover.png", png(1200, 800));
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/og"}))
        .await
        .json();
    assert_eq!(item["thumbnail"], true);
    let src = format!("/api/v1/items/{}/thumbnail", item["id"].as_str().unwrap());

    let res = alice.get(&src).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(
        res.headers[header::CACHE_CONTROL],
        "private, max-age=31536000, immutable"
    );
    let thumb = image::load_from_memory(&res.bytes).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (640, 427));
    // A small image keeps its size.
    let small = delire::fetch::shrink(&png(300, 200)).unwrap();
    let small = image::load_from_memory(&small).unwrap();
    assert_eq!((small.width(), small.height()), (300, 200));

    // The card and the item page show it; the list's JSON says so.
    assert!(alice.get("/").await.body.contains(&src));
    let page = format!("/items/{}", item["id"].as_str().unwrap());
    assert!(alice.get(&page).await.body.contains(&src));
    let items = alice
        .get(&format!("/api/v1/lists/{list}/items"))
        .await
        .json();
    assert_eq!(items[0]["thumbnail"], true);

    // Not a member of the list: no such item.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    assert_eq!(bob.get(&src).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_image_that_is_too_big_or_not_an_image_leaves_no_thumbnail() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    // A valid PNG past 1 MiB: the size cap refuses it, not the decoder.
    let mut big = png(40, 40);
    big.resize((1 << 20) + 1, 0);
    assert!(image::load_from_memory(&big).is_ok());
    state.fetcher.serve("https://example.org/big.png", big);
    state
        .fetcher
        .serve("https://example.org/page.png", "<html>not an image</html>");
    for image_url in [
        "https://example.org/big.png",
        "https://example.org/page.png",
        "https://example.org/gone.png",
    ] {
        let item = alice
            .add_item(
                &list,
                json!({"url": format!("{image_url}.html"), "title": "T",
                       "image_url": image_url}),
            )
            .await;
        assert_eq!(item.status, StatusCode::CREATED, "{image_url}");
        let item = item.json();
        assert_eq!(item["thumbnail"], false, "{image_url}");
        let src = format!("/api/v1/items/{}/thumbnail", item["id"].as_str().unwrap());
        assert_eq!(alice.get(&src).await.status, StatusCode::NOT_FOUND);
        assert!(!alice.get("/").await.body.contains(&src));
    }
}

#[tokio::test]
async fn the_add_panel_reads_the_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    state.fetcher.serve(
        "https://example.org/p",
        page("<title>From the page</title>", 460),
    );
    let res = alice
        .post(
            "/items",
            &[
                ("list_id", &list),
                ("url", "https://example.org/p"),
                ("title", ""),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let home = alice.get("/").await;
    assert!(home.body.contains("From the page"));
    assert!(home.body.contains("example.org\u{a0}· 2\u{a0}min"));
    // Said once, with a link to it.
    assert!(
        home.body.contains("Added to Reading: From the page</a>")
            && home.body.contains(r#"<p><a href="/items/"#)
    );
    assert!(!alice.get("/").await.body.contains("Added to"));
}

#[tokio::test]
async fn the_add_form_tells_how_long_items_stay() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    alice
        .create_list(json!({"name": "Slow", "ttl_high_days": 90}))
        .await;
    for page in ["/", "/add"] {
        let body = alice.get(page).await.body;
        assert!(body.contains(r#"data-high="30 days""#), "{page}");
        assert!(body.contains(r#"data-high="90 days""#), "{page}");
        assert!(body.contains(r#"<small data-ttl="must">never</small>"#));
        assert!(body.contains(r#"<small data-ttl="high">30 days</small>"#));
    }
}

#[tokio::test]
async fn tags_complete_the_last_one_typed() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    for (n, tags) in [
        json!(["my-data", "x"]),
        json!(["my-data"]),
        json!(["databases"]),
    ]
    .into_iter()
    .enumerate()
    {
        let url = format!("https://example.org/{n}");
        alice
            .add_item(&list, json!({"url": url, "title": "T", "tags": tags}))
            .await;
    }
    // Those starting with it first, whatever their count.
    let body = alice.get("/tags/complete?tags=X%2C+Da").await.body;
    let fill = |f: &str| body.find(&format!(r#"data-fill="{f}, ""#)).unwrap();
    assert!(fill("x, databases") < fill("x, my-data"));
    for none in ["", "x,", "databases", "my-data, my-data"] {
        let uri = format!("/tags/complete?tags={}", none.replace(' ', "+"));
        assert!(!alice.get(&uri).await.body.contains("data-fill"), "{none}");
    }
    // Only from my lists.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let body = bob.get("/tags/complete?tags=da").await.body;
    assert!(!body.contains("data-fill"));
}

#[tokio::test]
async fn adding_validates_its_input() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    for item in [
        json!({"url": "ftp://example.org/file"}),
        json!({"url": "javascript:alert(1)"}),
        json!({"url": "example.org"}),
        json!({"url": "https://example.org", "read_minutes": 20000}),
        json!({"url": "https://example.org", "image_url": "javascript:alert(1)"}),
        json!({"url": "https://example.org", "why": "x".repeat(501)}),
        json!({"url": "https://example.org", "tags": ["x".repeat(51)]}),
    ] {
        let res = alice.add_item(&list, item.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{item}");
        assert!(res.json()["error"].is_string());
    }
    assert!(alice.titles(&list, "date").await.is_empty());
}

#[tokio::test]
async fn queue_is_ranked_by_score_importance_or_date() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/must", "title": "must", "importance": "must"}),
        )
        .await;
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/high", "title": "old high", "importance": "high"}),
        )
        .await;
    state.clock.advance(days(20));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/normal", "title": "normal"}),
        )
        .await;
    state.clock.advance(days(1));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/low", "title": "low", "importance": "low"}),
        )
        .await;
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/low2", "title": "newer low", "importance": "low"}),
        )
        .await;

    // must 8, newer low and low 1 (tie: newest first), normal 2×13/14, old high 4×9/30.
    assert_eq!(
        alice.titles(&list, "score").await,
        ["must", "normal", "old high", "newer low", "low"]
    );
    assert_eq!(
        alice.titles(&list, "score").await,
        alice.titles(&list, "").await[..]
    );
    assert_eq!(
        alice.titles(&list, "date").await,
        ["newer low", "low", "normal", "old high", "must"]
    );
    assert_eq!(
        alice.titles(&list, "importance").await,
        ["must", "old high", "normal", "newer low", "low"]
    );
}

#[tokio::test]
async fn expired_items_leave_the_queue() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/n", "title": "Gone soon"}),
        )
        .await;
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/m", "title": "Forever", "importance": "must"}),
        )
        .await;

    state
        .clock
        .advance(days(14) - jiff::SignedDuration::from_secs(1));
    assert_eq!(alice.titles(&list, "score").await, ["Forever", "Gone soon"]);
    state.clock.advance(jiff::SignedDuration::from_secs(1));
    assert_eq!(alice.titles(&list, "score").await, ["Forever"]);
    let home = alice.get("/").await;
    assert!(home.body.contains("Forever"));
    assert!(!home.body.contains("Gone soon"));
}

#[tokio::test]
async fn items_are_edited_and_deleted() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/a", "title": "A", "summary": "S", "importance": "low"}))
        .await
        .json();
    let uri = format!("/api/v1/items/{}", item["id"].as_str().unwrap());
    let created: jiff::Timestamp = item["created_at"].as_str().unwrap().parse().unwrap();

    state.clock.advance(days(2));
    let res = alice
        .json(
            Method::PATCH,
            &uri,
            json!({"importance": "high", "title": "B", "summary": "", "tags": ["x"], "type": "paper"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let edited = res.json();
    assert_eq!(edited["title"], "B");
    assert_eq!(edited["summary"], Value::Null);
    assert_eq!(edited["tags"], json!(["x"]));
    assert_eq!(edited["type"], "paper");
    assert_eq!(edited["created_at"], item["created_at"]);
    assert_ne!(edited["updated_at"], item["updated_at"]);
    let expires: jiff::Timestamp = edited["expires_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(expires - created, days(30));
    // The detail adds every member's state.
    let mut detail = alice.get(&uri).await.json();
    let states = detail.as_object_mut().unwrap().remove("states").unwrap();
    assert_eq!(states[0]["name"], "alice");
    let paper = detail.as_object_mut().unwrap().remove("paper").unwrap();
    assert_eq!(paper["state"], "no_id");
    assert_eq!(detail, edited);

    let res = alice
        .json(Method::PATCH, &uri, json!({"importance": "must"}), true)
        .await;
    assert_eq!(res.json()["expires_at"], Value::Null);
    let res = alice
        .json(Method::PATCH, &uri, json!({"title": " "}), true)
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let res = alice.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(alice.get(&uri).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn items_follow_list_permissions() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await
        .json();
    let uri = format!("/api/v1/items/{}", item["id"].as_str().unwrap());
    let items = format!("/api/v1/lists/{list}/items");

    // Without the CSRF header, session writes are refused.
    let res = alice
        .json(
            Method::POST,
            &items,
            json!({"url": "https://example.org/b"}),
            false,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.json(Method::DELETE, &uri, json!({}), false).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    // Not a member: the list and its items do not exist for bob.
    assert_eq!(bob.get(&items).await.status, StatusCode::NOT_FOUND);
    assert_eq!(bob.get(&uri).await.status, StatusCode::NOT_FOUND);
    let res = bob
        .add_item(&list, json!({"url": "https://example.org/b"}))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = bob
        .json(Method::PATCH, &uri, json!({"title": "x"}), true)
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    add_membership(&state, &list, "bob", "viewer").await;
    assert_eq!(bob.get(&items).await.status, StatusCode::OK);
    assert_eq!(bob.get(&uri).await.status, StatusCode::OK);
    let res = bob
        .add_item(&list, json!({"url": "https://example.org/b"}))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob
        .json(Method::PATCH, &uri, json!({"title": "x"}), true)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    // A viewer sets their own status, favourite and note.
    let id = item["id"].as_str().unwrap();
    assert_eq!(bob.set_status(id, "read").await.status, StatusCode::OK);
    assert_eq!(bob.favourite(id, true).await.status, StatusCode::OK);
    assert_eq!(bob.note(id, "Mine.").await.status, StatusCode::OK);
    // But manages neither members nor the list.
    let members = format!("/api/v1/lists/{list}/members");
    let res = bob
        .json(
            Method::POST,
            &members,
            json!({"email": "alice@mail.test"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob
        .json(
            Method::PATCH,
            &format!("{members}/bob"),
            json!({"permission": "owner"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob
        .json(
            Method::PATCH,
            &format!("/api/v1/lists/{list}"),
            json!({"name": "x"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // An editor edits and deletes items.
    let res = alice
        .json(
            Method::PATCH,
            &format!("{members}/bob"),
            json!({"permission": "editor"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = bob
        .json(Method::PATCH, &uri, json!({"title": "x"}), true)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = bob
        .add_item(&list, json!({"url": "https://example.org/b"}))
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let res = bob.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    // Still not the members.
    let res = bob
        .json(Method::DELETE, &format!("{members}/alice"), json!({}), true)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let anonymous = get(app, &items).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn queue_page_adds_and_shows_items() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let add = "/items";

    let res = alice
        .post(
            add,
            &[
                ("list_id", &list),
                ("url", "https://example.org/x"),
                ("title", "<script>alert(1)</script>"),
                ("importance", "high"),
                ("type", "article"),
                ("source", "Example"),
                ("why", "Because <b>"),
                ("summary", ""),
                ("tags", "a, b"),
                ("read_minutes", "12"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/");

    let home = alice.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(
        home.body
            .contains("&#60;script&#62;alert(1)&#60;/script&#62;")
    );
    assert!(!home.body.contains("<script>alert(1)"));
    assert!(!home.body.contains("<b>"));
    assert!(home.body.contains("</span>High</span>"));
    assert!(home.body.contains("Example\u{a0}· 12\u{a0}min"));
    assert!(!home.body.contains("/open"));
    assert!(!home.body.contains("expires in"));

    // A countdown once some time has passed: rounded days, then hours under a day.
    state.clock.advance(days(28));
    let home = alice.get("/").await.body;
    assert!(home.contains("expires in 2 days"));
    state.clock.advance(jiff::SignedDuration::from_hours(36));
    let home = alice.get("/").await.body;
    assert!(home.contains("expires in 12 hours"));
    alice
        .json(Method::PATCH, "/api/v1/me", json!({"language": "fr"}), true)
        .await;
    assert!(alice.get("/").await.body.contains("expire dans 12 heures"));

    // Invalid input re-renders the form with the error and what was typed.
    let res = alice
        .post(
            add,
            &[("list_id", &list), ("url", "ftp://nope"), ("title", "Kept")],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("URL http ou https"));
    assert!(res.body.contains(r#"value="Kept""#));
    let res = alice
        .post(
            add,
            &[
                ("list_id", &list),
                ("url", "https://example.org/y"),
                ("read_minutes", "abc"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = alice
        .post_raw(add, &[("list_id", &list), ("url", "https://example.org/y")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn edit_page_changes_and_deletes_items() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let id = alice
        .add_item(
            &list,
            json!({"url": "https://example.org/a", "title": "Before", "tags": ["t"]}),
        )
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let page = alice.get(&format!("/items/{id}/edit")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(">Before</textarea>"));
    assert!(page.body.contains(&format!("/items/{id}/delete")));

    let edit = format!("/items/{id}/edit");
    let res = alice
        .post(
            &edit,
            &[
                ("title", "After\r\n all"),
                ("importance", "must"),
                ("type", "video"),
                ("tags", ""),
                ("read_minutes", "7"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), format!("/items/{id}"));
    let item = alice.get(&format!("/api/v1/items/{id}")).await.json();
    assert_eq!(item["title"], "After all");
    assert_eq!(item["read_minutes"], 7);
    assert_eq!(item["importance"], "must");
    assert_eq!(item["type"], "video");
    assert_eq!(item["tags"], json!([]));
    assert!(alice.get("/").await.body.contains("</span>Must</span>"));

    let res = alice.post(&edit, &[("title", "")]).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    for minutes in ["soon", "10001"] {
        let form = [("title", "After"), ("read_minutes", minutes)];
        let res = alice.post(&edit, &form).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{minutes}");
    }
    let api = format!("/api/v1/items/{id}");
    for (patch, minutes) in [
        (json!({"why": "W"}), json!(7)),
        (json!({"read_minutes": null}), Value::Null),
    ] {
        let res = alice.json(Method::PATCH, &api, patch, true).await;
        assert_eq!(res.json()["read_minutes"], minutes);
    }

    let res = alice.post(&format!("/items/{id}/delete"), &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.get(&edit).await.status, StatusCode::NOT_FOUND);
}

/// A request with `Authorization: Bearer <token>` and no cookies.
async fn bearer(app: &Router, method: Method, uri: &str, token: &str, body: Option<Value>) -> Res {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    send(app.clone(), req.body(body).unwrap()).await
}

impl Browser {
    /// Creates an API token through the API; returns its secret.
    async fn new_token(&mut self, body: Value) -> String {
        let res = self.json(Method::POST, "/api/v1/tokens", body, true).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        res.json()["secret"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn tokens_are_created_listed_and_used_without_csrf() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    let res = alice
        .json(
            Method::POST,
            "/api/v1/tokens",
            json!({"name": "curl"}),
            false,
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::FORBIDDEN,
        "session writes still need CSRF"
    );
    let res = alice
        .json(Method::POST, "/api/v1/tokens", json!({"name": "  "}), true)
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let secret = alice.new_token(json!({"name": "curl"})).await;
    assert!(secret.starts_with("tsk_"));
    assert_eq!(secret.len(), 4 + 64);

    let listed = alice.get("/api/v1/tokens").await.json();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["name"], "curl");
    assert_eq!(listed[0]["prefix"], &secret[..8]);
    assert!(listed[0]["last_used_at"].is_null());
    assert!(listed[0]["expires_at"].is_null());
    assert!(!alice.get("/api/v1/tokens").await.body.contains(&secret));

    let uri = format!("/api/v1/lists/{list}/items");
    let item = json!({"url": "https://example.com/a", "title": "A"});
    let res = bearer(&app, Method::POST, &uri, &secret, Some(item)).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
    let res = bearer(&app, Method::GET, &uri, &secret, None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()[0]["title"], "A");
    let id = res.json()[0]["id"].as_str().unwrap().to_owned();
    let res = bearer(
        &app,
        Method::DELETE,
        &format!("/api/v1/items/{id}"),
        &secret,
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);

    let listed = alice.get("/api/v1/tokens").await.json();
    assert!(listed[0]["last_used_at"].is_string());
}

#[tokio::test]
async fn tokens_cannot_reach_session_only_endpoints() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let secret = alice.new_token(json!({"name": "agent"})).await;

    for (method, uri) in [
        (Method::GET, "/api/v1/me"),
        (Method::PATCH, "/api/v1/me"),
        (Method::GET, "/api/v1/tokens"),
        (Method::POST, "/api/v1/tokens"),
        (Method::DELETE, "/api/v1/tokens/whatever"),
        (Method::GET, "/api/v1/admin/users"),
    ] {
        let res = bearer(&app, method, uri, &secret, Some(json!({"name": "x"}))).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{uri}");
    }
    let res = bearer(&app, Method::GET, "/api/v1/lists/x/items", "tsk_nope", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    // A bearer token does not log a browser in.
    let req = Request::get("/settings")
        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(app.clone(), req).await.location(), "/login");
}

#[tokio::test]
async fn revoked_expired_and_disabled_tokens_are_refused() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let uri = format!("/api/v1/lists/{list}/items");
    let ok = |res: Res| res.status == StatusCode::OK;

    let revoked = alice.new_token(json!({"name": "a"})).await;
    let short = alice
        .new_token(json!({"name": "b", "expires_in_days": 7}))
        .await;
    let other = alice.new_token(json!({"name": "c"})).await;
    for t in [&revoked, &short, &other] {
        assert!(ok(bearer(&app, Method::GET, &uri, t, None).await));
    }

    let listed = alice.get("/api/v1/tokens").await.json();
    let id = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "a")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = alice
        .json(
            Method::DELETE,
            &format!("/api/v1/tokens/{id}"),
            json!({}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let res = alice
        .json(
            Method::DELETE,
            &format!("/api/v1/tokens/{id}"),
            json!({}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = bearer(&app, Method::GET, &uri, &revoked, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        alice
            .get("/api/v1/tokens")
            .await
            .json()
            .as_array()
            .unwrap()
            .len(),
        2
    );

    state.clock.advance(days(7));
    let res = bearer(&app, Method::GET, &uri, &short, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(ok(bearer(&app, Method::GET, &uri, &other, None).await));

    sqlx::query("UPDATE users SET disabled_at = '2026-01-01T00:00:00Z'")
        .execute(&state.db)
        .await
        .unwrap();
    let res = bearer(&app, Method::GET, &uri, &other, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_proxy_s_basic_login_does_not_hide_the_session() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let basic = |method: Method, uri: &str| {
        axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, "Basic YTpi")
            .header(header::CONTENT_TYPE, "application/json")
    };
    let res = alice
        .send(basic(Method::GET, "/api/v1/lists"), Body::empty())
        .await;
    assert_eq!(res.status, StatusCode::OK);
    // Still a session: a write needs the CSRF token, and MCP takes tokens only.
    let list = Body::from(r#"{"name": "New"}"#);
    let res = alice.send(basic(Method::POST, "/api/v1/lists"), list).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.send(basic(Method::POST, "/mcp"), Body::empty()).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = Browser::new(&app)
        .send(basic(Method::GET, "/api/v1/lists"), Body::empty())
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn token_writes_are_rate_limited() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let secret = alice.new_token(json!({"name": "busy"})).await;
    let uri = format!("/api/v1/lists/{list}/items");

    for n in 0..60 {
        let item = json!({"url": format!("https://example.com/{n}"), "title": "x"});
        let res = bearer(&app, Method::POST, &uri, &secret, Some(item)).await;
        assert_eq!(res.status, StatusCode::CREATED, "write {n}");
    }
    let item = json!({"url": "https://example.com/61", "title": "x"});
    let res = bearer(&app, Method::POST, &uri, &secret, Some(item)).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(bearer(&app, Method::GET, &uri, &secret, None).await.status == StatusCode::OK);
    // Another token of the same user has its own budget.
    let fresh = alice.new_token(json!({"name": "calm"})).await;
    let item = json!({"url": "https://example.com/62", "title": "x"});
    let res = bearer(&app, Method::POST, &uri, &fresh, Some(item)).await;
    assert_eq!(res.status, StatusCode::CREATED);
}

#[tokio::test]
async fn settings_page_creates_shows_once_and_revokes_tokens() {
    let config = Config {
        public_url: Some("https://read.example.com/".into()),
        ..Config::default()
    };
    let state = state(config).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;

    let res = alice.post("/settings/tokens", &[("name", "")]).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = alice
        .post(
            "/settings/tokens",
            &[("name", "x"), ("expires_in_days", "0")],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = alice
        .post_raw("/settings/tokens", &[("name", "x"), ("csrf", "bad")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = alice
        .post(
            "/settings/tokens",
            &[("name", "phone <b>"), ("expires_in_days", "30")],
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let start = res.body.find("tsk_").unwrap();
    let secret = &res.body[start..start + 68];
    assert!(res.body.contains("phone &#60;b&#62;"));
    // Ready to paste: the address and the token, as JSON once unescaped.
    let config = res
        .body
        .split("<pre class=\"secret\"><code>")
        .nth(1)
        .unwrap();
    let config = config.split("</code>").next().unwrap();
    let config: Value = serde_json::from_str(&config.replace("&#34;", "\"")).unwrap();
    let server = &config["mcpServers"]["delire"];
    assert_eq!(server["url"], "https://read.example.com/mcp");
    assert_eq!(
        server["headers"]["Authorization"],
        format!("Bearer {secret}")
    );
    assert!(res.body.contains("/integrations/agents/#agent-skill"));
    let uri = format!("/api/v1/lists/{list}/items");
    assert_eq!(
        bearer(&app, Method::GET, &uri, secret, None).await.status,
        StatusCode::OK
    );

    let page = alice.get("/settings/tokens").await;
    assert!(page.body.contains(&secret[..8]));
    assert!(!page.body.contains(secret), "the secret is shown once");
    assert!(!page.body.contains("mcpServers"));

    let id: String = sqlx::query_scalar("SELECT id FROM api_tokens")
        .fetch_one(&state.db)
        .await
        .unwrap();
    let res = alice
        .post(&format!("/settings/tokens/{id}/revoke"), &[])
        .await;
    assert_eq!(res.location(), "/settings/tokens");
    assert_eq!(
        bearer(&app, Method::GET, &uri, secret, None).await.status,
        StatusCode::UNAUTHORIZED
    );

    let prefs = [
        ("display_name", "alice"),
        ("language", "fr"),
        ("layout", "cards"),
        ("theme", "system"),
        ("palette", "solarized"),
        ("timezone", "UTC"),
    ];
    alice.post("/settings", &prefs).await;
    assert!(
        alice
            .get("/settings/tokens")
            .await
            .body
            .contains("Jetons d&#39;API")
    );
}

#[tokio::test]
async fn tokens_minted_outside_the_web_work_over_http() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    setup(&app).await;
    let list = default_list(&state, "alice").await;
    let user_id: String = sqlx::query_scalar("SELECT id FROM users WHERE display_name = 'alice'")
        .fetch_one(&state.db)
        .await
        .unwrap();
    let created = delire::tokens::create(&state.db, &user_id, "agent", None, state.clock.now())
        .await
        .unwrap()
        .unwrap();
    let uri = format!("/api/v1/lists/{list}/items");
    let res = bearer(&app, Method::GET, &uri, &created.secret, None).await;
    assert_eq!(res.status, StatusCode::OK);
    let listed = delire::tokens::list(&state.db, &user_id).await.unwrap();
    assert_eq!(listed[0].name, "agent");
    assert!(
        delire::tokens::revoke(&state.db, &user_id, &created.token.id, state.clock.now())
            .await
            .unwrap()
    );
    let res = bearer(&app, Method::GET, &uri, &created.secret, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

impl Browser {
    /// Archives the item with `reason` (`read`, `not_interesting`), or unarchives it (`unread`).
    async fn set_status(&mut self, id: &str, reason: &str) -> Res {
        let body = match reason {
            "unread" => json!({"status": "unread"}),
            reason => json!({"status": "archived", "reason": reason}),
        };
        self.put_status(id, body).await
    }

    async fn put_status(&mut self, id: &str, body: Value) -> Res {
        self.json(
            Method::PUT,
            &format!("/api/v1/items/{id}/status"),
            body,
            true,
        )
        .await
    }

    async fn item(&mut self, id: &str) -> Value {
        self.get(&format!("/api/v1/items/{id}")).await.json()
    }

    /// Titles of the list's items matching `query`, e.g. `q=is:archived`.
    async fn find(&mut self, list: &str, query: &str) -> Vec<String> {
        let res = self
            .get(&format!("/api/v1/lists/{list}/items?{query}"))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{query}: {}", res.body);
        res.json()
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn id(item: &Value) -> String {
    item["id"].as_str().unwrap().to_owned()
}

fn time(value: &Value) -> jiff::Timestamp {
    value.as_str().unwrap().parse().unwrap()
}

/// `bob`, logged in, member of `list` at `permission`.
async fn bob(app: &Router, state: &AppState, list: &str, permission: &str) -> Browser {
    add_user(state, "bob", PASSWORD).await;
    add_membership(state, list, "bob", permission).await;
    let mut bob = Browser::new(app);
    assert_eq!(
        bob.login("bob", PASSWORD).await.status,
        StatusCode::SEE_OTHER
    );
    bob
}

#[tokio::test]
async fn status_is_unread_or_archived_with_a_reason() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let n = id(&alice
        .add_item(&list, json!({"url": "https://example.org/n", "title": "N"}))
        .await
        .json());
    let start = state.clock.now();

    // No row yet: unread, with the item's expiry as deadline.
    let item = alice.item(&n).await;
    assert_eq!(item["status"], "unread");
    assert_eq!(item["reason"], Value::Null);
    assert_eq!(item["deadline"], item["expires_at"]);

    // Done and Not for me archive it, with their reason; unarchive brings it back.
    for reason in ["read", "not_interesting"] {
        let res = alice.set_status(&n, reason).await;
        assert_eq!(res.status, StatusCode::OK);
        let item = res.json();
        assert_eq!(
            (&item["status"], &item["reason"]),
            (&json!("archived"), &json!(reason))
        );
        assert!(alice.titles(&list, "").await.is_empty());
        assert_eq!(alice.find(&list, "q=is:archived").await, ["N"]);
        assert_eq!(
            alice.set_status(&n, "unread").await.json()["status"],
            "unread"
        );
    }

    // Unarchiving gives a fresh deadline.
    assert_eq!(time(&alice.item(&n).await["deadline"]) - start, days(14));
    state.clock.advance(days(1));

    // Unread past the deadline is archived as expired, from that moment.
    state
        .clock
        .advance(days(13) - jiff::SignedDuration::from_secs(1));
    assert_eq!(alice.titles(&list, "").await, ["N"]);
    state.clock.advance(jiff::SignedDuration::from_secs(1));
    assert!(alice.titles(&list, "").await.is_empty());
    let item = alice.item(&n).await;
    assert_eq!(
        (&item["status"], &item["reason"]),
        (&json!("archived"), &json!("expired"))
    );
    assert_eq!(alice.find(&list, "q=is:archived").await, ["N"]);

    // Unarchiving an expired item gives a fresh deadline, from now.
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(item["status"], "unread");
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
    assert_eq!(alice.titles(&list, "").await, ["N"]);

    // Archived stays archived past the deadline.
    alice.set_status(&n, "read").await;
    state.clock.advance(days(100));
    alice.login("alice", PASSWORD).await;
    assert_eq!(alice.item(&n).await["reason"], "read");

    for bad in [
        json!({"status": "opened"}),
        json!({"status": "read"}),
        json!({"status": "dismissed"}),
        json!({"status": "expired"}),
        json!({"status": "archived"}),
        json!({"status": "archived", "reason": "expired"}),
        json!({"status": "archived", "reason": "bogus"}),
        json!({"status": "unread", "reason": "read"}),
    ] {
        let res = alice.put_status(&n, bad.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let res = alice
        .json(
            Method::PUT,
            &format!("/api/v1/items/{n}/status"),
            json!({"status": "unread"}),
            false,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(
        alice.set_status("nope", "read").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn must_items_have_no_deadline() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let m = id(&alice
        .add_item(
            &list,
            json!({"url": "https://example.org/m", "importance": "must"}),
        )
        .await
        .json());
    assert_eq!(
        alice.set_status(&m, "not_interesting").await.json()["deadline"],
        Value::Null
    );
    let item = alice.set_status(&m, "unread").await.json();
    assert_eq!(item["deadline"], Value::Null);
    state.clock.advance(days(1000));
    alice.login("alice", PASSWORD).await;
    assert_eq!(alice.item(&m).await["status"], "unread");

    // Unread, it cannot be snoozed: there is no deadline to push, so no countdown or Snooze.
    let res = alice.set_status(&m, "unread").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("never expires"));
    assert!(!alice.get("/").await.body.contains(r#"class="countdown""#));
    let page = alice.get(&format!("/items/{m}")).await.body;
    assert!(!page.contains(r#"class="countdown""#));
}

#[tokio::test]
async fn snooze_pushes_the_deadline_when_it_would() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let n = id(&alice
        .add_item(&list, json!({"url": "https://example.org/n", "title": "N"}))
        .await
        .json());
    let page = format!("/items/{n}");

    // Just added, snoozing would not push the deadline: no countdown, no Snooze.
    assert!(!alice.get("/").await.body.contains(r#"class="countdown""#));
    assert!(!alice.get(&page).await.body.contains(r#"class="countdown""#));

    // Any time later on the item page, but in the last 3 days on the card.
    state.clock.advance(jiff::SignedDuration::from_hours(1));
    let item_page = alice.get(&page).await.body;
    assert!(item_page.contains(r#"class="countdown""#) && item_page.contains(">Snooze<"));
    assert!(item_page.contains(">14 d<"));
    state.clock.advance(days(10));
    let home = alice.get("/").await.body;
    assert!(!home.contains(r#"class="countdown""#) && !home.contains("expires in"));
    state.clock.advance(days(2));
    let home = alice.get("/").await.body;
    assert!(home.contains(r#"class="countdown""#) && home.contains(">Snooze<"));
    assert!(home.contains("expires in 2 days"));
    assert!(home.contains(&format!(r#"hx-post="/items/{n}/status" hx-swap="delete""#)));

    // Snooze from the card: a fresh deadline, so the countdown is gone.
    let status = format!("/items/{n}/status");
    let snooze = [("status", "unread"), ("back", "/")];
    let res = alice.post(&status, &snooze).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/");
    let item = alice.item(&n).await;
    assert_eq!(item["status"], "unread");
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
    assert!(!alice.get("/").await.body.contains(r#"class="countdown""#));
    assert_eq!(
        alice.post_htmx(&status, &snooze).await.status,
        StatusCode::OK
    );

    // From the item page, back to it; in French, Repousser.
    state.clock.advance(days(1));
    alice
        .json(Method::PATCH, "/api/v1/me", json!({"language": "fr"}), true)
        .await;
    let item_page = alice.get(&page).await.body;
    assert!(item_page.contains(">Repousser<") && item_page.contains(">13 j<"));
    let res = alice
        .post(&status, &[("status", "unread"), ("back", &page)])
        .await;
    assert_eq!(res.location(), page);
    assert_eq!(
        time(&alice.item(&n).await["deadline"]) - state.clock.now(),
        days(14)
    );

    // Snoozing via the API, from the queue (the deadline moves into updated_since).
    state.clock.advance(days(1));
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
}

#[tokio::test]
async fn unread_ends_with_a_summary() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    for (slug, importance) in [
        ("old", "normal"),
        ("a", "normal"),
        ("b", "low"),
        ("c", "high"),
        ("m", "must"),
    ] {
        // Read 8 days ago: not this week.
        if slug == "a" {
            state.clock.advance(days(8));
        }
        let body = json!({"url": format!("https://example.org/{slug}"), "importance": importance});
        let added = id(&alice.add_item(&list, body).await.json());
        if matches!(slug, "old" | "c") {
            alice.set_status(&added, "read").await;
        }
    }

    state.clock.advance(days(3));
    let home = alice.get("/").await.body;
    assert!(home.contains(
        r#"3 unread · <a href="/?q=expires%3A%3C3d">1 expires soon</a> · 1 read this week"#
    ));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/d", "importance": "low"}),
        )
        .await;
    let home = alice.get(&format!("/?list={list}")).await.body;
    assert!(home.contains(&format!(
        "4 unread · <a href=\"/?q=expires%3A%3C3d&#38;list={list}\">1 expires soon</a> \
         · 1 read this week"
    )));
    for other in ["/?q=", "/?q=is:archived", "/?q=is:fav"] {
        assert!(
            !alice.get(other).await.body.contains("queue-summary"),
            "{other}"
        );
    }
    alice
        .json(Method::PATCH, "/api/v1/me", json!({"language": "fr"}), true)
        .await;
    let home = alice.get("/").await.body;
    assert!(
        home.contains("4 non lus · <a")
            && home.contains(">1 expire bientôt</a> · 1 lu cette semaine")
    );
}

#[tokio::test]
async fn statuses_are_per_member() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let a = id(&alice
        .add_item(&list, json!({"url": "https://example.org/a", "title": "A"}))
        .await
        .json());

    assert_eq!(alice.set_status(&a, "read").await.status, StatusCode::OK);
    assert_eq!(bob.item(&a).await["status"], "unread");
    assert_eq!(bob.titles(&list, "").await, ["A"]);
    // A read member sets their own status.
    assert_eq!(
        bob.set_status(&a, "not_interesting").await.status,
        StatusCode::OK
    );
    assert_eq!(alice.item(&a).await["reason"], "read");
    assert_eq!(bob.item(&a).await["reason"], "not_interesting");
}

#[tokio::test]
async fn queue_ranks_by_my_deadline() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let old = id(&alice
        .add_item(
            &list,
            json!({"url": "https://example.org/old", "title": "old"}),
        )
        .await
        .json());
    state.clock.advance(days(1));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/new", "title": "new"}),
        )
        .await;
    state.clock.advance(days(9));
    assert_eq!(alice.titles(&list, "score").await, ["new", "old"]);
    // Archived then unarchived, old now has 14 days left out of 14; new has 5.
    alice.set_status(&old, "read").await;
    alice.set_status(&old, "unread").await;
    assert_eq!(alice.titles(&list, "score").await, ["old", "new"]);
    assert_eq!(alice.titles(&list, "date").await, ["new", "old"]);
}

#[tokio::test]
async fn items_are_picked_to_fit_a_time() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    // Not in rank order, which is Unknown, Talk, Twelve, Seven, Zero, Low.
    for (title, importance, minutes) in [
        ("Twelve", "high", json!(12)),
        ("Unknown", "must", Value::Null),
        ("Zero", "normal", json!(0)),
        ("Seven", "normal", json!(7)),
        ("Low", "low", json!(3)),
        ("Talk", "high", json!(64)),
    ] {
        let url = format!("https://vimeo.com/{title}");
        let item = json!({"url": url, "title": title, "importance": importance, "type": "video",
                          "read_minutes": minutes});
        let res = alice.add_item(&list, item).await;
        assert_eq!(res.json()["read_minutes"], minutes);
    }

    // The length filter, strict; an item without a length matches neither side.
    assert_eq!(alice.search(&list, "length:<7").await, ["Zero", "Low"]);
    assert_eq!(alice.search(&list, "length:>12").await, ["Talk"]);
    assert_eq!(
        alice.search(&list, "-length:>7").await,
        ["Unknown", "Seven", "Zero", "Low"]
    );

    // In rank order: Talk is too long, Seven fits after Twelve, then Low does not.
    let picked = ["Twelve", "Seven", "Zero"];
    assert_eq!(alice.search(&list, "is:unread fits:20").await, picked);
    assert_eq!(alice.search(&list, "fits:19").await, picked);
    assert_eq!(
        alice.search(&list, "fits:18").await,
        ["Twelve", "Zero", "Low"]
    );
    assert_eq!(
        alice.search(&list, "fits:20 -title:twelve").await,
        ["Seven", "Zero", "Low"]
    );
    // The sort orders what is picked, it does not change it.
    for (sort, expected) in [
        ("importance", picked),
        ("date", ["Seven", "Zero", "Twelve"]),
        ("archived", ["Seven", "Zero", "Twelve"]),
    ] {
        let query = format!("q=fits:20&sort={sort}");
        assert_eq!(alice.find(&list, &query).await, expected, "{sort}");
        let page = alice.get(&format!("/?{query}")).await.body;
        assert_eq!(card_titles(&page), expected, "{sort}");
    }
    for bad in ["fits:0", "fits:abc", "-fits:20", "length:20"] {
        let res = alice
            .get(&format!("/api/v1/lists/{list}/items?q={bad}"))
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(res.body.contains(bad), "{bad}");
    }

    // The page: the queue offers the times, and what is picked is still the queue.
    let home = alice.get("/").await.body;
    assert!(home.contains(r#"href="/?q=fits%3A40+is%3Aunread""#));
    assert!(home.contains(r#"class="icon-button" popovertarget="pick""#));
    assert!(home.contains(r#"stroke-dasharray="40 60""#) && home.contains("<strong>40</strong>"));
    assert!(!home.contains("No limit"));
    assert!(
        !alice
            .get("/?q=")
            .await
            .body
            .contains(r#"popovertarget="pick""#)
    );
    let page = alice
        .get(&format!(
            "/?q=fits:20+is:unread+type:video&list={list}&sort=date"
        ))
        .await
        .body;
    let same = format!("+is%3Aunread+type%3Avideo&#38;list={list}&#38;sort=date\"");
    assert!(page.contains(&format!("{same} aria-current=\"true\"><svg")));
    assert!(page.contains(&format!(
        "href=\"/?q=is%3Aunread+type%3Avideo&#38;list={list}&#38;sort=date\">No limit"
    )));
    let page = alice.get("/?q=fits:20+is:unread").await.body;
    assert!(page.contains("<h1>Unread</h1>") && page.contains(r#"href="/random""#));
    assert!(page.contains(r#"class="icon-button active" popovertarget="pick""#));
    assert!(page.contains("19 of 20\u{a0}min · 1 item without a length left out"));

    // Once one is done, the next load picks anew from what is left.
    let uri = format!("/api/v1/lists/{list}/items?q=title:twelve");
    let twelve = id(&alice.get(&uri).await.json()[0]);
    let form = [
        ("status", "archived"),
        ("reason", "read"),
        ("back", "/?q=fits:20"),
    ];
    let res = alice.post(&format!("/items/{twelve}/status"), &form).await;
    assert_eq!(res.location(), "/?q=fits:20");
    let page = alice.get("/?q=fits:20+is:unread").await.body;
    assert_eq!(card_titles(&page), ["Seven", "Zero", "Low"]);
    let page = alice.get("/?q=fits:5+title:talk").await.body;
    assert!(page.contains("Nothing fits in 5 minutes.") && page.contains("0 of 5\u{a0}min"));
    // Nothing found at all, whatever the time.
    let page = alice.get("/?q=fits:5+title:nope").await.body;
    assert!(page.contains("No items match.") && !page.contains("Nothing fits"));

    // On equal scores the newest is picked, even where the sort puts the older one first.
    let item = json!({"url": "https://vimeo.com/Eight", "title": "Eight", "type": "video",
                      "read_minutes": 8});
    let eight = id(&alice.add_item(&list, item).await.json());
    alice.set_status(&eight, "read").await;
    state.clock.advance(jiff::SignedDuration::from_secs(60));
    let uri = format!("/api/v1/lists/{list}/items?q=title:seven");
    let seven = id(&alice.get(&uri).await.json()[0]);
    alice.set_status(&seven, "read").await;
    let query = "q=is:archived+importance:normal&sort=archived";
    assert_eq!(alice.find(&list, query).await, ["Seven", "Eight"]);
    let query = "q=is:archived+importance:normal+fits:8&sort=archived";
    assert_eq!(alice.find(&list, query).await, ["Eight"]);
}

/// The title One at a time shows, or None at the end.
fn one(page: &str) -> Option<&str> {
    let (_, rest) = page.split_once("<article class=\"panel item\">")?;
    let (_, rest) = rest.split_once("<h1 ")?;
    let (title, _) = rest.split_once("</a></h1>")?;
    Some(title.rsplit_once('>')?.1)
}

/// Presses a button of One at a time as a browser without JavaScript does: sends the form that holds
/// `button`, with its hidden fields, and gives the page this leads to.
async fn press(who: &mut Browser, page: &str, button: &str) -> String {
    let label = format!(">{button}</button>");
    let at = page.find(&label).unwrap_or_else(|| panic!("no {button}"));
    let form = &page[page[..at].rfind("<form ").unwrap()..at + 1];
    let attribute = |tag: &str, name: &str| {
        let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
        Some(rest.split_once('"')?.0.replace("&#38;", "&"))
    };
    let mut fields = Vec::new();
    for tag in form.split('<').filter(|t| t.starts_with("input ")) {
        fields.push((
            attribute(tag, "name").unwrap(),
            attribute(tag, "value").unwrap(),
        ));
    }
    let pressed = &form[form.rfind("<button").unwrap()..];
    fields.push((
        attribute(pressed, "name").unwrap(),
        attribute(pressed, "value").unwrap(),
    ));
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (&**k, &**v)).collect();
    let res = who
        .post_raw(&attribute(form, "action").unwrap(), &fields)
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let next = res.location().to_owned();
    assert!(next.starts_with("/one-at-a-time?"), "{next}");
    who.get(&next).await.body
}

/// Presses Skip on the item `id`, with `note` typed in.
async fn skip(who: &mut Browser, page: &str, id: &str, note: &str) -> String {
    let (_, button) = page.split_once(r#"<button class="next""#).unwrap();
    let path = format!("/items/{id}/note");
    assert!(button.starts_with(&format!(r#" formaction="{path}" name="later" value=""#)));
    let later = button.split('"').nth(5).unwrap().replace("&#38;", "&");
    let res = who.post(&path, &[("note", note), ("later", &later)]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    who.get(res.location()).await.body
}

/// Follows the link called `label`.
async fn follow(who: &mut Browser, page: &str, label: &str) -> String {
    let at = page
        .find(&format!(">{label}</a>"))
        .unwrap_or_else(|| panic!("no {label}"));
    let (_, href) = page[..at].rsplit_once("href=\"").unwrap();
    let href = href.split_once('"').unwrap().0.replace("&#38;", "&");
    who.get(&href).await.body
}

#[tokio::test]
async fn one_at_a_time_goes_through_the_queue() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let must = add(&mut alice, &list, "Must", "must").await;
    let high = add(&mut alice, &list, "High", "high").await;
    let normal = add(&mut alice, &list, "Normal", "normal").await;
    let low = add(&mut alice, &list, "Low", "low").await;
    state.clock.advance(days(2));
    // A viewer answers for themselves, and is told nothing about editing.
    let mut bob = bob(&app, &state, &list, "viewer").await;

    assert!(
        !bob.get("/?q=is:archived")
            .await
            .body
            .contains("One at a time")
    );
    let page = bob.get("/").await.body;
    assert!(page.contains(r#"href="/one-at-a-time?q=is%3Aunread" aria-label="One at a time""#));
    let first = bob.get("/one-at-a-time").await.body;
    assert_eq!(one(&first), Some("Must"));
    assert!(first.contains("Added by alice 2 days ago") && !first.contains("expires on"));
    assert!(first.contains("4 left") && first.contains(r#"<h1 tabindex="-1" autofocus>"#));
    assert!(!first.contains(r#"class="sidebar""#) && !first.contains(">Undo<"));
    // A must cannot be snoozed: Skip leaves it.
    assert!(!first.contains(">Snooze<"));
    let page = skip(&mut bob, &first, &must, "").await;
    assert_eq!(one(&page), Some("High"));
    assert!(page.contains("Still unread: Must") && page.contains("3 left"));
    assert!(page.contains("expires on 2"));
    let page = follow(&mut bob, &page, "Go back").await;
    assert_eq!(one(&page), Some("Must"));
    let page = skip(&mut bob, &page, &must, "").await;
    assert!(!page.contains(&format!("{must}.{must}")));

    // Snoozed, it ranks first again, but is not shown again.
    let page = press(&mut bob, &page, "Snooze").await;
    assert_eq!(bob.item(&high).await["snoozes"], 1);
    assert_eq!(one(&page), Some("Normal"));
    assert!(page.contains("Still unread: High"));

    // Undo brings the item before, with its deadline.
    let deadline = bob.item(&normal).await["deadline"].clone();
    let page = press(&mut bob, &page, "Not for me").await;
    assert_eq!(bob.item(&normal).await["reason"], "not_interesting");
    assert_eq!(one(&page), Some("Low"));
    assert!(page.contains("Archived: Normal"));
    let page = press(&mut bob, &page, "Undo").await;
    assert_eq!(one(&page), Some("Normal"));
    assert_eq!(bob.item(&normal).await["deadline"], deadline);
    let page = press(&mut bob, &page, "Done").await;
    assert_eq!(bob.item(&normal).await["reason"], "read");

    // Done elsewhere, then deleted: the mode goes on.
    let shown = page.clone();
    bob.set_status(&low, "read").await;
    let end = press(&mut bob, &shown, "Done").await;
    assert!(one(&end).is_none() && end.contains("That was the last one."));
    // The last answer can be undone too.
    assert_eq!(one(&press(&mut bob, &end, "Undo").await), Some("Low"));
    let path = format!("/api/v1/items/{low}");
    alice.json(Method::DELETE, &path, Value::Null, true).await;
    let end = press(&mut bob, &shown, "Done").await;
    assert!(one(&end).is_none() && !end.contains(">Undo<"));
    // Elsewhere, still a 404.
    let form = [("status", "archived"), ("reason", "read"), ("back", "/")];
    let res = bob.post(&format!("/items/{low}/status"), &form).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // Hers did not move, and an item of a list one is not on is not named.
    assert_eq!(one(&alice.get("/one-at-a-time").await.body), Some("Must"));
    let mine = bob.create_list(json!({"name": "Mine"})).await;
    let secret = add(&mut bob, &mine, "Secret", "low").await;
    let uri = format!("/one-at-a-time?last={secret}&item={secret}");
    assert!(!alice.get(&uri).await.body.contains("Secret"));
    // From the start, what was skipped is there again.
    assert_eq!(one(&bob.get("/one-at-a-time").await.body), Some("Must"));
    assert_eq!(bob.item(&must).await["status"], "unread");
    let back = [
        ("status", "archived"),
        ("reason", "read"),
        ("back", "/one-at-a-time"),
    ];
    let res = bob.post_raw(&format!("/items/{must}/status"), &back).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = get(app, "/one-at-a-time").await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn one_at_a_time_goes_all_the_way_back() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut ids = Vec::new();
    for (title, importance) in [("A", "must"), ("B", "high"), ("C", "normal"), ("D", "low")] {
        ids.push(add(&mut alice, &list, title, importance).await);
    }
    let [a, b, c, d] = &ids[..] else {
        unreachable!()
    };

    // To the end, back to the first, and to the end again.
    let mut page = alice.get("/one-at-a-time").await.body;
    let (_, footer) = page.split_once("<footer>").unwrap();
    assert!(footer.contains(r#"popovertarget="shortcuts""#));
    for _ in 0..2 {
        for (title, id) in [("A", a), ("B", b), ("C", c), ("D", d)] {
            assert_eq!(one(&page), Some(title));
            page = skip(&mut alice, &page, id, "").await;
        }
        assert!(one(&page).is_none());
        for title in ["D", "C", "B", "A"] {
            page = follow(&mut alice, &page, "Go back").await;
            assert_eq!(one(&page), Some(title));
        }
        assert!(!page.contains("Go back"));
    }

    // Past an answer that is not the last one, without undoing it.
    page = skip(&mut alice, &page, a, "").await;
    page = press(&mut alice, &page, "Done").await;
    page = skip(&mut alice, &page, c, "").await;
    page = follow(&mut alice, &page, "Go back").await;
    assert_eq!(one(&page), Some("C"));
    assert!(!page.contains(">Undo<"));
    page = follow(&mut alice, &page, "Go back").await;
    assert_eq!(one(&page), Some("A"));
    assert_eq!(alice.item(b).await["reason"], "read");
    page = skip(&mut alice, &page, a, "").await;
    assert_eq!(one(&page), Some("C"));

    // Past an item deleted meanwhile.
    let path = format!("/api/v1/items/{c}");
    alice.json(Method::DELETE, &path, Value::Null, true).await;
    page = skip(&mut alice, &page, c, "").await;
    assert_eq!(one(&page), Some("D"));
    assert_eq!(one(&follow(&mut alice, &page, "Go back").await), Some("A"));
}

#[tokio::test]
async fn one_at_a_time_takes_notes() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let a = add(&mut alice, &list, "A", "must").await;
    let b = add(&mut alice, &list, "B", "high").await;
    add(&mut alice, &list, "C", "normal").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;

    // Skip keeps what is typed, and shows it on the way back.
    let first = bob.get("/one-at-a-time").await.body;
    let page = skip(&mut bob, &first, &a, "For later").await;
    assert_eq!(one(&page), Some("B"));
    assert!(!page.contains("For later"));
    assert_eq!(bob.item(&a).await["note"], "For later");
    let page = follow(&mut bob, &page, "Go back").await;
    assert!(page.contains(">For later</textarea>"));

    // Without a note, it leaves no trace.
    let page = skip(&mut bob, &page, &a, "For later").await;
    skip(&mut bob, &page, &b, "").await;
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statuses WHERE item_id = ?")
        .bind(&b)
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // Deleted meanwhile: on to the next.
    let path = format!("/api/v1/items/{b}");
    alice.json(Method::DELETE, &path, Value::Null, true).await;
    assert_eq!(one(&skip(&mut bob, &page, &b, "Lost").await), Some("C"));
}

#[tokio::test]
async fn one_at_a_time_follows_the_search() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, _]) = three_lists(&app, &state).await;
    // Of 5 minutes each.
    for title in ["A", "B", "C", "D"] {
        add(&mut alice, &reading, title, "normal").await;
        state.clock.advance(days(1));
    }
    add(&mut alice, &work, "Elsewhere", "high").await;

    // Its list and sort, on every page; archived items are not for answering.
    let query = format!("?q=-title:b&list={reading}&sort=date");
    let mut page = alice.get(&format!("/one-at-a-time{query}")).await.body;
    for title in ["D", "C", "A"] {
        assert_eq!(one(&page), Some(title));
        page = press(&mut alice, &page, "Done").await;
    }
    assert!(one(&page).is_none());
    let queue = format!("/?q=-title%3Ab&#38;list={reading}&#38;sort=date");
    assert!(page.contains(&format!(r#"href="{queue}">Back to the queue"#)));

    // What fits: picked once, not anew after each answer.
    for title in ["E", "F"] {
        add(&mut alice, &reading, title, "normal").await;
        state.clock.advance(days(1));
    }
    let page = alice.get("/one-at-a-time?q=fits:10+is:unread").await.body;
    assert_eq!(one(&page), Some("Elsewhere"));
    assert!(page.contains("2 left"));
    let page = press(&mut alice, &page, "Done").await;
    assert_eq!(one(&page), Some("F"));
    let page = press(&mut alice, &page, "Snooze").await;
    assert!(one(&page).is_none());
    assert_eq!(one(&follow(&mut alice, &page, "Go back").await), Some("F"));

    // On Last call, a snoozed item no longer matches: no way back to it.
    state.clock.advance(days(11));
    let page = alice.get("/one-at-a-time?q=expires:%3C3d").await.body;
    assert_eq!(one(&page), Some("E"));
    let page = press(&mut alice, &page, "Snooze").await;
    assert!(page.contains("Still unread: E") && !page.contains("Go back"));
}

#[tokio::test]
async fn one_at_a_time_shows_a_link_once() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, _]) = three_lists(&app, &state).await;
    let a = copy(&mut alice, &reading, "Old", json!({"importance": "high"})).await;
    state.clock.advance(days(25));
    let b = copy(&mut alice, &work, "New", json!({"importance": "normal"})).await;
    add(&mut alice, &work, "Other", "low").await;

    // Another copy stands for the link once both are snoozed.
    state.clock.advance(days(1));
    let page = alice.get("/one-at-a-time").await.body;
    assert_eq!(one(&page), Some("New"));
    assert!(page.contains("also in <a href="));
    let page = press(&mut alice, &page, "Snooze").await;
    assert_eq!(card_titles(&alice.get("/").await.body), ["Old", "Other"]);
    assert_eq!(one(&page), Some("Other"));
    let page = follow(&mut alice, &page, "Go back").await;
    assert_eq!(one(&page), Some("Old"));
    let page = press(&mut alice, &page, "Done").await;
    assert_eq!(one(&page), Some("Other"));
    for id in [&a, &b] {
        assert_eq!(alice.item(id).await["reason"], "read");
    }
    press(&mut alice, &page, "Undo").await;
    for id in [&a, &b] {
        assert_eq!(alice.item(id).await["status"], "unread");
    }
}

/// Adds an item called `title`, and gives its id.
async fn add(who: &mut Browser, list: &str, title: &str, importance: &str) -> String {
    let url = format!("https://example.org/{title}");
    let item = json!({"url": url, "title": title, "importance": importance, "read_minutes": 5});
    id(&who.add_item(list, item).await.json())
}

#[tokio::test]
async fn last_call_shows_what_expires_soon() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let old = add(&mut alice, &list, "Old", "normal").await;
    add(&mut alice, &list, "Gone", "low").await;
    let read = add(&mut alice, &list, "Read", "normal").await;
    alice.set_status(&read, "read").await;
    state.clock.advance(days(7));
    // Exactly 7 days left is not less than 7 days.
    assert_eq!(alice.search(&list, "expires:<7d").await, [""; 0]);
    let home = alice.get("/").await.body;
    assert!(home.contains("1 unread · 0 expire soon · 0 read"));
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert!(page.contains("Nothing expires soon.") && !page.contains("/last-call"));

    state.clock.advance(days(2));
    let must = add(&mut alice, &list, "Must", "must").await;
    state.clock.advance(jiff::SignedDuration::from_hours(1));
    let low = add(&mut alice, &list, "Low", "low").await;
    add(&mut alice, &list, "High", "high").await;
    for (q, titles) in [
        ("expires:<7d", &["Old", "Low"][..]),
        ("expires:<121h", &["Old", "Low"]),
        ("expires:<120h", &["Old"]),
        ("expires:>2w", &["High"]),
        ("-expires:<7d is:unread", &["High", "Must"]),
        ("expires:<7d fits:9", &["Low"]),
    ] {
        let query = serde_urlencoded::to_string([("q", q), ("sort", "expires")]).unwrap();
        assert_eq!(alice.find(&list, &query).await, titles, "{q}");
    }
    // Soonest first; what does not expire comes last.
    let query = "q=is:unread&sort=expires";
    state.clock.advance(days(1));
    assert_eq!(
        alice.find(&list, query).await,
        ["Old", "Low", "High", "Must"]
    );
    let res = alice
        .get(&format!("/api/v1/lists/{list}/items?q=expires:7d"))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Exactly 3 days left is not soon, on the summary line as on the page.
    state.clock.advance(days(1));
    assert!(alice.get("/").await.body.contains(">1 expires soon</a>"));
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert_eq!(card_titles(&page), ["Old"]);
    state.clock.advance(jiff::SignedDuration::from_hours(1));
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert_eq!(card_titles(&page), ["Old", "Low"]);
    assert!(page.contains("<h1>Last call</h1>") && page.contains("2 expire soon"));
    assert!(page.contains(r#"<option value="expires" selected>"#));
    // Both say when, and offer Snooze and Not for me, not Done.
    assert_eq!(page.matches(">expires in 3 days").count(), 2);
    assert_eq!(page.matches(">Snooze</button>").count(), 2);
    assert_eq!(
        page.matches(r#"name="reason" value="not_interesting""#)
            .count(),
        2
    );
    assert!(!page.contains(r#"value="read""#));
    let home = alice.get("/").await.body;
    assert!(home.contains(">2 expire soon</a>") && !home.contains("last-call"));

    // With a snooze shorter than the time left, there is nothing to snooze yet, though the card
    // still says when.
    alice.patch_settings(json!({"snooze_days": 2})).await;
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert!(!page.contains(">Snooze</button>"));
    // Nor for Snooze all; Archive all stays.
    assert!(!page.contains("Snooze all") && page.contains("Archive all"));
    assert_eq!(page.matches(">expires in 3 days").count(), 2);
    alice.patch_settings(json!({"snooze_days": null})).await;

    // Not for me, then Undo: the item is as before, and so is the card.
    let before = alice.item(&old).await;
    let status = format!("/items/{old}/status");
    assert!(page.contains(r#"<input type="hidden" name="last_call" value="true">"#));
    let archive = [
        ("status", "archived"),
        ("reason", "not_interesting"),
        ("last_call", "true"),
    ];
    let undo = [
        ("status", "unread"),
        ("undo", "true"),
        ("back", "/?q=expires:%3C3d"),
        ("last_call", "true"),
    ];
    let res = alice.post_htmx(&status, &archive).await;
    assert!(res.body.contains("Undo"));
    for name in ["undo", "last_call"] {
        let field = format!(r#"<input type="hidden" name="{name}" value="true">"#);
        assert!(res.body.contains(&field), "{name}");
    }
    assert_eq!(alice.item(&old).await["reason"], "not_interesting");
    // A second click changes nothing: it is no snooze.
    for _ in 0..2 {
        let res = alice.post_htmx(&status, &undo).await;
        assert!(res.body.contains(r#"value="not_interesting""#));
        let item = alice.item(&old).await;
        for field in ["status", "reason", "deadline", "snoozes"] {
            assert_eq!(item[field], before[field], "{field}");
        }
    }
    let query = "q=expires:%3C3d&sort=expires";
    assert_eq!(alice.find(&list, query).await, ["Old", "Low"]);
    // Without JavaScript, back to the page.
    alice.post(&status, &archive).await;
    let res = alice.post(&status, &undo).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/?q=expires:%3C3d");
    assert_eq!(alice.item(&old).await["status"], "unread");
    // Elsewhere, the card gets Done back.
    let res = alice.post_htmx(&status, &archive[..2]).await;
    assert!(res.body.contains("Undo") && !res.body.contains("last_call"));
    let res = alice.post_htmx(&status, &undo[..2]).await;
    assert!(res.body.contains(r#"value="read""#));
    alice.set_status(&old, "unread").await;
    // Alone on the page: nothing to do for all at once.
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert!(!page.contains("Archive all") && page.contains("1 expires soon"));
    // Snoozed, even the shortest-lived item leaves the page.
    alice.set_status(&low, "unread").await;
    assert_eq!(alice.search(&list, "expires:<3d").await, [""; 0]);
    // A must item never expires, whatever deadline it had; one that no longer is one does.
    let must_now = json!({"importance": "must"});
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{old}"),
            must_now,
            true,
        )
        .await;
    assert!(!alice.item(&old).await["expires_at"].is_string());
    assert_eq!(alice.search(&list, "expires:<4w").await, ["High", "Low"]);
    assert_eq!(alice.search(&list, "expires:>1h").await, ["High", "Low"]);
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{must}"),
            json!({"importance": "low"}),
            true,
        )
        .await;
    let query = "q=expires:%3C7d&sort=expires";
    assert_eq!(alice.find(&list, query).await, ["Must", "Low"]);
}

#[tokio::test]
async fn last_call_acts_on_all_the_items_it_showed() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let name = json!({"name": "Mine"});
    let mine = id(&bob
        .json(Method::POST, "/api/v1/lists", name, true)
        .await
        .json());
    let mut ids = Vec::new();
    for title in ["A", "B", "Snoozed", "Done", "Unseen"] {
        ids.push(add(&mut alice, &list, title, "normal").await);
    }
    let private = add(&mut bob, &mine, "Private", "normal").await;
    state.clock.advance(days(12));
    let fresh = add(&mut alice, &list, "Fresh", "normal").await;
    let [a, b, snoozed, done, unseen] = &ids[..] else {
        unreachable!()
    };

    let uri = format!("/?q=expires:%3C3d&list={list}");
    let page = bob.get(&uri).await.body;
    assert_eq!(
        last_call_urls(&page).len(),
        ids.len(),
        "each card sends its link"
    );
    assert!(page.contains("Snooze all") && page.contains(r#"popovertarget="archive-all""#));

    // Since then, elsewhere: one snoozed, one done.
    bob.set_status(snoozed, "unread").await;
    bob.set_status(done, "read").await;
    let form = |action: &'static str, titles: &[&str]| -> Vec<(String, String)> {
        let urls = titles
            .iter()
            .map(|t| ("url".into(), format!("https://example.org/{t}")));
        [("action", action), ("back", &uri)]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into_iter()
            .chain(urls)
            .collect()
    };
    let sent = form("archive", &["A", "B", "Snoozed", "Done", "Fresh", "nope"]);
    let sent: Vec<(&str, &str)> = sent.iter().map(|(k, v)| (&**k, &**v)).collect();
    // Without the token, or with another action, nothing happens.
    let res = bob.post_raw("/last-call", &sent).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob
        .post(
            "/last-call",
            &[("action", "delete"), ("url", "https://example.org/A")],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bob.item(a).await["status"], "unread");

    let res = bob.post("/last-call", &sent).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), uri);
    let page = bob.get(&uri).await.body;
    assert_eq!(card_titles(&page), ["Unseen"]);
    assert!(page.contains(r#"<a href="/?q=is:archived">2 items archived."#));
    for (id, reason) in [
        (a, json!("not_interesting")),
        (b, json!("not_interesting")),
        (done, json!("read")),
        (snoozed, Value::Null),
        (&fresh, Value::Null),
        (unseen, Value::Null),
    ] {
        assert_eq!(bob.item(id).await["reason"], reason);
        // Hers are as they were.
        assert_eq!(alice.item(id).await["status"], "unread");
    }

    // Snooze all. An item of a list I am not on is left alone.
    let sent = form("snooze", &["A", "Unseen", "Private"]);
    let sent: Vec<(&str, &str)> = sent.iter().map(|(k, v)| (&**k, &**v)).collect();
    alice.post("/last-call", &sent).await;
    assert!(alice.get("/").await.body.contains("2 items snoozed."));
    let item = alice.item(a).await;
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
    assert_eq!(item["snoozes"], 1);
    assert_eq!(alice.item(b).await["snoozes"], 0);
    let theirs = bob.item(&private).await;
    assert_eq!(
        (&theirs["status"], &theirs["snoozes"]),
        (&json!("unread"), &json!(0))
    );
    // Sent again, there is nothing left to do.
    alice.post("/last-call", &sent).await;
    assert!(alice.get("/").await.body.contains("Nothing changed."));
    assert_eq!(alice.item(a).await["snoozes"], 1);
}

/// The links that Snooze all and Archive all send, as a browser reads them on the page.
fn last_call_urls(page: &str) -> Vec<String> {
    page.split(r#"<input type="hidden" name="url" value=""#)
        .skip(1)
        .map(|rest| {
            let (value, rest) = rest.split_once('"').unwrap();
            assert!(rest.starts_with(r#" form="last-call">"#));
            value
                .replace("&#39;", "'")
                .replace("&#34;", "\"")
                .replace("&#38;", "&")
        })
        .collect()
}

const SAME: &str = "https://example.org/same";

/// Adds to `list` an item with the same URL each time, unless `item` has one, and gives its id.
async fn copy(who: &mut Browser, list: &str, title: &str, item: Value) -> String {
    let mut new = json!({"url": SAME, "title": title, "read_minutes": 5});
    new.as_object_mut()
        .unwrap()
        .extend(item.as_object().unwrap().clone());
    let res = who.add_item(list, new).await;
    assert_eq!(res.status, StatusCode::CREATED);
    id(&res.json())
}

/// Alice with the lists Reading, Work and Papers, and their ids.
async fn three_lists(app: &Router, state: &AppState) -> (Browser, [String; 3]) {
    let mut alice = setup(app).await;
    let reading = default_list(state, "alice").await;
    let work = alice.create_list(json!({"name": "Work"})).await;
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    (alice, [reading, work, papers])
}

#[tokio::test]
async fn a_link_in_several_lists_shows_once() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, papers]) = three_lists(&app, &state).await;
    copy(
        &mut alice,
        &reading,
        "Low",
        json!({"importance": "low", "tags": ["x"]}),
    )
    .await;
    add(&mut alice, &reading, "Other", "normal").await;
    // Tracking parameters aside, the same address.
    let url = "https://example.org/same?utm_source=x";
    let high = json!({"importance": "high", "url": url, "tags": ["x", "y"]});
    let high = copy(&mut alice, &work, "High", high).await;
    copy(&mut alice, &papers, "Third", json!({"importance": "low"})).await;
    // Not one of her lists: neither shown nor named.
    let mut bob = bob(&app, &state, "L3", "owner").await;
    copy(&mut bob, "L3", "Hidden", json!({"importance": "must"})).await;
    sqlx::query("UPDATE lists SET name = 'Secret' WHERE id = 'L3'")
        .execute(&state.db)
        .await
        .unwrap();

    // The most important copy gives the rank, and the card names every list.
    let home = alice.get("/").await.body;
    assert_eq!(card_titles(&home), ["High", "Other"]);
    assert!(home.contains("5\u{a0}min\u{a0}· Papers, Reading, Work<"));
    assert!(home.contains("2 unread · 0 expire"));
    assert!(!home.contains("Secret"));
    // The sidebar counts each list's own.
    assert!(home.contains(r#"<span>Reading</span> <span class="count">2</span>"#));
    assert!(home.contains(r#"<span>Work</span> <span class="count">1</span>"#));
    for (query, titles) in [
        ("sort=importance", &["High", "Other"][..]),
        // The last added.
        ("sort=date", &["Third", "Other"]),
        // Found by the copies that match the whole search.
        ("q=importance:low", &["Third"]),
        ("q=importance:low+tag:x", &["Low"]),
        ("q=importance:low+tag:y", &[]),
        ("q=-tag:x", &["Other", "Third"]),
        // Counted once: 5 minutes, not 15.
        ("q=is:unread+fits:10", &["High", "Other"]),
        ("q=is:unread+fits:10&sort=date", &["Third", "Other"]),
        ("q=is:unread+fits:5&sort=date", &["Third"]),
    ] {
        let page = alice.get(&format!("/?{query}")).await.body;
        assert_eq!(card_titles(&page), titles, "{query}");
    }
    let page = alice.get("/?q=importance:low").await.body;
    assert!(page.contains("5\u{a0}min\u{a0}· Papers, Reading, Work<"));
    let page = alice.get("/?q=fits:10").await.body;
    assert!(page.contains("10 of 10\u{a0}min"));

    // On one list, its own items, which say where else the link is.
    let page = alice.get(&format!("/?list={reading}")).await.body;
    assert_eq!(card_titles(&page), ["Other", "Low"]);
    assert_eq!(page.matches("also in Papers, Work").count(), 1);
    // Its page leads to the others.
    let page = alice.get(&format!("/items/{high}")).await.body;
    assert!(page.contains("also in <a href=") && page.contains("in every list of yours"));
    assert_eq!(page.matches(r#"<a href="/items/"#).count(), 2);
    // Bob, on one of them, is told nothing.
    add_membership(&state, &work, "bob", "viewer").await;
    let page = bob.get(&format!("/items/{high}")).await.body;
    assert!(page.contains(">Secret</a>") && !page.contains("Papers"));

    // Tags count what Browse shows.
    let tags = alice.get("/api/v1/tags").await.json();
    assert_eq!(
        tags,
        json!([{"tag": "x", "count": 1}, {"tag": "y", "count": 1}])
    );
    // The API works list by list.
    assert_eq!(alice.titles(&reading, "score").await, ["Other", "Low"]);
    let export = alice.get("/api/v1/export").await.json();
    let lists = export["lists"].as_array().unwrap();
    let items = lists.iter().map(|l| l["items"].as_array().unwrap().len());
    assert_eq!(items.sum::<usize>(), 4);

    // Random opens one copy of a link.
    let gone = add(&mut alice, &reading, "Gone", "low").await;
    alice.set_status(&gone, "read").await;
    for _ in 0..10 {
        let at = alice.get("/random").await.location().to_owned();
        assert!(!at.is_empty());
        let title = alice.item(at.strip_prefix("/items/").unwrap()).await["title"].clone();
        assert!(title == "Third" || title == "Other", "{title}");
    }
}

#[tokio::test]
async fn done_archives_every_copy_and_undo_brings_back_those() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, papers]) = three_lists(&app, &state).await;
    let minute = jiff::SignedDuration::from_secs(60);
    let before = copy(&mut alice, &reading, "A", json!({})).await;
    alice.set_status(&before, "read").await;
    state.clock.advance(minute);
    let b = copy(&mut alice, &work, "B", json!({"importance": "high"})).await;
    let c = copy(&mut alice, &papers, "C", json!({"importance": "must"})).await;
    let mut bob = bob(&app, &state, &work, "owner").await;
    let theirs = id(&bob
        .json(Method::POST, "/api/v1/lists", json!({"name": "Mine"}), true)
        .await
        .json());
    let hers = copy(&mut bob, &theirs, "Hers", json!({})).await;
    let read = alice.item(&before).await;

    // From the queue, one click.
    assert_eq!(card_titles(&alice.get("/").await.body), ["C"]);
    let status = |id: &str| format!("/items/{id}/status");
    let done = [("status", "archived"), ("reason", "read")];
    let unarchive = [("status", "unread")];
    let undo = [("status", "unread"), ("undo", "true")];
    let deadline = alice.deadline(&b).await;
    let res = alice.post_htmx(&status(&c), &done).await;
    assert!(res.body.contains("Archived in 2 lists") && res.body.contains("Undo"));
    for id in [&b, &c] {
        assert_eq!(alice.item(id).await["reason"], "read");
    }
    let page = alice.get("/").await.body;
    assert!(card_titles(&page).is_empty() && page.contains("1 read this week"));
    // Only hers, and only in her lists.
    assert_eq!(bob.item(&b).await["status"], "unread");
    assert_eq!(bob.item(&hers).await["status"], "unread");
    assert_eq!(bob.item(&b).await["states"][0]["reason"], "read");
    // What was read before did not change, neither now nor with Undo.
    assert_eq!(alice.item(&before).await, read);
    let at = res.body.split(r#"action=""#).nth(1).unwrap();
    let at = at[..at.find('"').unwrap()].to_owned();
    state.clock.advance(minute);
    alice.post_htmx(&at, &undo).await;
    for id in [&b, &c] {
        assert_eq!(alice.item(id).await["status"], "unread");
    }
    assert_eq!(alice.deadline(&b).await, deadline);
    assert_eq!(alice.item(&before).await, read);
    // Read in one list and unread in others: in both the queue and the archive.
    assert_eq!(card_titles(&alice.get("/?q=is:archived").await.body), ["A"]);
    // A search that finds both shows what is left to do, even if what is archived sorts first.
    for query in ["q=", "q=&sort=archived"] {
        let page = alice.get(&format!("/?{query}")).await.body;
        assert_eq!(card_titles(&page), ["C"], "{query}");
        assert!(page.contains(r#"value="read""#));
    }

    // Not for me, from the page of one list, without JavaScript; then Unarchive, days later.
    let back = format!("/?list={work}");
    let not = [
        ("status", "archived"),
        ("reason", "not_interesting"),
        ("back", &back),
    ];
    assert_eq!(alice.post(&status(&b), &not).await.location(), back);
    assert_eq!(alice.item(&c).await["reason"], "not_interesting");
    state.clock.advance(days(3));
    let page = alice.get("/?q=is:archived").await.body;
    assert_eq!(card_titles(&page).len(), 1);
    alice.post(&status(&c), &unarchive).await;
    assert_eq!(alice.item(&b).await["status"], "unread");
    assert_eq!(alice.item(&before).await, read);

    // On a page left open, whose item was archived elsewhere: Undo is about this click.
    alice.set_status(&c, "read").await;
    let read = alice.item(&c).await;
    state.clock.advance(minute);
    let res = alice.post_htmx(&status(&c), &done).await;
    assert!(res.body.contains(&format!(r#"action="{}""#, status(&b))));
    alice.post_htmx(&status(&b), &undo).await;
    assert_eq!(alice.item(&b).await["status"], "unread");
    assert_eq!(alice.item(&c).await, read);

    // Archived in the same second, but not by the same click: each has its reason.
    alice.set_status(&b, "not_interesting").await;
    alice.set_status(&c, "unread").await;
    alice.set_status(&c, "read").await;
    alice.post_htmx(&status(&c), &undo).await;
    assert_eq!(alice.item(&c).await["status"], "unread");
    assert_eq!(alice.item(&b).await["reason"], "not_interesting");

    // Once off a list, its copy is out of reach.
    alice.set_status(&b, "unread").await;
    sqlx::query("DELETE FROM memberships WHERE list_id = ? AND user_id != 'bob'")
        .bind(&work)
        .execute(&state.db)
        .await
        .unwrap();
    alice.post(&status(&c), &done).await;
    let kept: String =
        sqlx::query_scalar("SELECT status FROM statuses WHERE item_id = ? AND user_id != 'bob'")
            .bind(&b)
            .fetch_one(&state.db)
            .await
            .unwrap();
    assert_eq!(kept, "unread");
}

#[tokio::test]
async fn the_star_is_on_every_copy_and_the_note_on_one() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, _]) = three_lists(&app, &state).await;
    let a = copy(&mut alice, &reading, "A", json!({"tags": ["x"]})).await;
    let b = copy(&mut alice, &work, "B", json!({"importance": "high"})).await;
    let star = |id: &str| format!("/items/{id}/favourite");
    let favourites = async |alice: &mut Browser| {
        let (a, b) = (alice.item(&a).await, alice.item(&b).await);
        (a["favourite"] == true, b["favourite"] == true)
    };
    // By the API, one: the link is starred, whichever copy shows.
    let uri = format!("/api/v1/items/{a}/favourite");
    alice
        .json(Method::PUT, &uri, json!({"favourite": true}), true)
        .await;
    assert_eq!(favourites(&mut alice).await, (true, false));
    for q in ["is:unread", "is:fav", "is:fav importance:high"] {
        let query = serde_urlencoded::to_string([("q", q)]).unwrap();
        let page = alice.get(&format!("/?{query}")).await.body;
        assert_eq!(card_titles(&page), ["B"], "{q}");
        assert!(page.contains(r#"aria-pressed="true""#));
    }
    assert!(card_titles(&alice.get("/?q=-is:fav").await.body).is_empty());
    // On one list, its own.
    let page = alice.get(&format!("/?q=is:fav&list={work}")).await.body;
    assert!(card_titles(&page).is_empty());

    alice.post_htmx(&star(&b), &[("favourite", "false")]).await;
    assert_eq!(favourites(&mut alice).await, (false, false));
    alice.post(&star(&b), &[("favourite", "true")]).await;
    assert_eq!(favourites(&mut alice).await, (true, true));

    let done = [("status", "archived"), ("reason", "read"), ("note", "Good")];
    alice.post(&format!("/items/{a}/status"), &done).await;
    assert_eq!(alice.item(&a).await["note"], "Good");
    let other = alice.item(&b).await;
    assert_eq!(
        (&other["note"], &other["reason"]),
        (&Value::Null, &json!("read"))
    );
}

#[tokio::test]
async fn a_link_leaves_the_queue_with_its_last_copy() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, papers]) = three_lists(&app, &state).await;
    let low = copy(&mut alice, &reading, "Low", json!({"importance": "low"})).await;
    let normal = copy(&mut alice, &work, "Normal", json!({})).await;
    let last_call = "/?q=expires:%3C3d";
    state.clock.advance(days(3));
    // 2 and 11 days left: nothing to decide yet, except on the list where it expires.
    assert!(card_titles(&alice.get(last_call).await.body).is_empty());
    assert!(alice.get("/").await.body.contains("0 expire soon"));
    let one = format!("{last_call}&list={reading}");
    assert_eq!(card_titles(&alice.get(&one).await.body), ["Low"]);

    // 1 and 10 days left, then 2 days left of the second alone.
    state.clock.advance(days(1));
    assert!(!alice.get("/").await.body.contains("expires in"));
    state.clock.advance(days(8));
    let page = alice.get("/").await.body;
    assert!(page.contains("1 expires soon"));
    assert_eq!(alice.item(&low).await["reason"], "expired");
    // Snooze: what expired stays so.
    let page = alice.get(last_call).await.body;
    assert_eq!(card_titles(&page), ["Normal"]);
    assert!(page.contains("expires in 2 days") && page.contains(">Snooze</button>"));
    alice
        .post(&format!("/items/{normal}/status"), &[("status", "unread")])
        .await;
    assert_eq!(alice.item(&low).await["reason"], "expired");
    let left = |item: &Value| time(&item["deadline"]) - state.clock.now();
    assert_eq!(left(&alice.item(&normal).await), days(14));

    // A must copy keeps the link: no countdown, no Snooze. From the other list, it is left alone.
    let must = copy(&mut alice, &papers, "Must", json!({"importance": "must"})).await;
    state.clock.advance(days(12));
    assert!(card_titles(&alice.get(last_call).await.body).is_empty());
    let page = alice.get("/").await.body;
    assert_eq!(card_titles(&page), ["Must"]);
    assert!(!page.contains("expires in 2 days") && !page.contains(">Snooze<"));
    let page = alice.get(&format!("/?list={work}")).await.body;
    assert!(page.contains("expires in 2 days") && page.contains(">Snooze<"));
    let snooze = [("status", "unread")];
    let res = alice
        .post_htmx(&format!("/items/{normal}/status"), &snooze)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(left(&alice.item(&normal).await), days(14));
    assert_eq!(alice.item(&must).await["snoozes"], 0);
    let res = alice
        .post_htmx(&format!("/items/{must}/status"), &snooze)
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Unarchived, an expired item takes along the others expired.
    alice.set_status(&must, "read").await;
    state.clock.advance(days(20));
    // Her session is over.
    alice.login("alice", PASSWORD).await;
    assert_eq!(
        card_titles(&alice.get("/?q=reason:expired").await.body).len(),
        1
    );
    alice.post(&format!("/items/{low}/status"), &snooze).await;
    for id in [&low, &normal] {
        assert_eq!(alice.item(id).await["status"], "unread");
    }
    assert_eq!(alice.item(&must).await["reason"], "read");
}

#[tokio::test]
async fn last_call_answers_links() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, _]) = three_lists(&app, &state).await;
    let a = copy(&mut alice, &reading, "A", json!({})).await;
    let b = copy(&mut alice, &work, "B", json!({})).await;
    let other = add(&mut alice, &reading, "Other", "normal").await;
    state.clock.advance(days(12));
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert_eq!(card_titles(&page).len(), 2);
    assert!(page.contains("2 expire soon"));
    let urls = last_call_urls(&page);
    assert_eq!(urls.len(), 2);

    let send = |action| [("action", action), ("url", &*urls[0]), ("url", &*urls[1])];
    alice.post("/last-call", &send("snooze")).await;
    assert!(alice.get("/").await.body.contains("2 items snoozed."));
    for id in [&a, &b, &other] {
        let item = alice.item(id).await;
        assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
        assert_eq!(item["snoozes"], 1);
    }
    state.clock.advance(days(12));
    alice.post("/last-call", &send("archive")).await;
    assert!(alice.get("/").await.body.contains("2 items archived."));
    for id in [&a, &b, &other] {
        assert_eq!(alice.item(id).await["reason"], "not_interesting");
    }
}

#[tokio::test]
async fn last_call_sends_any_url_unharmed() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, ..]) = three_lists(&app, &state).await;
    let mut ids = Vec::new();
    for url in [
        r#"https://example.org/l'été "x"?b='2'&a="é"&amp=1&c=%26+%2B"#,
        "https://日本.example/café?q=a&lt=<b>",
    ] {
        ids.push(copy(&mut alice, &reading, "A", json!({"url": url})).await);
    }
    state.clock.advance(days(12));
    let page = alice.get("/?q=expires:%3C3d").await.body;
    let urls = last_call_urls(&page);
    let mut stored = Vec::new();
    for id in &ids {
        let item = alice.item(id).await;
        stored.push(item["canonical_url"].as_str().unwrap().to_owned());
    }
    assert!(stored[0].contains('\'') && stored[0].contains('&'));
    // Raw, it would mean something else in the page.
    assert!(!page.contains(&stored[0]));
    assert!(stored.iter().all(|url| urls.contains(url)));
    let form = [("action", "snooze"), ("url", &*urls[0]), ("url", &*urls[1])];
    alice.post("/last-call", &form).await;
    assert!(alice.get("/").await.body.contains("2 items snoozed."));
    for id in &ids {
        assert_eq!(alice.item(id).await["snoozes"], 1);
    }
}

#[tokio::test]
async fn last_call_goes_by_what_the_link_became() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let (mut alice, [reading, work, papers]) = three_lists(&app, &state).await;
    let mut bob = bob(&app, &state, "L3", "owner").await;
    let hers = add(&mut bob, "L3", "Hers", "normal").await;
    let first = copy(&mut alice, &reading, "First", json!({})).await;
    state.clock.advance(days(1));
    let second = copy(&mut alice, &work, "Second", json!({})).await;
    state.clock.advance(days(12));
    let reason = async |alice: &mut Browser, id: &str| alice.item(id).await["reason"].clone();
    let page = alice
        .get(&format!("/?q=expires:%3C3d&list={reading}"))
        .await
        .body;
    assert_eq!(card_titles(&page), ["First"]);

    // One copy snoozed since: the link stays for longer, so it is off the page over all lists.
    alice.set_status(&second, "unread").await;
    let archive = [("action", "archive"), ("list", ""), ("url", SAME)];
    let nothing = async |alice: &mut Browser, form: &[(&str, &str)]| {
        alice.post("/last-call", form).await;
        assert!(alice.get("/").await.body.contains("Nothing changed."));
        for id in [&first, &second] {
            assert_eq!(alice.item(id).await["status"], "unread");
        }
    };
    nothing(&mut alice, &archive).await;
    // So does a must copy added since.
    let must = copy(&mut alice, &papers, "Must", json!({"importance": "must"})).await;
    nothing(&mut alice, &archive).await;
    // Forged: a list I am not on, then a link that only such a list has.
    let forged = [("action", "archive"), ("list", "L3"), ("url", SAME)];
    nothing(&mut alice, &forged).await;
    for list in ["", "L3", &*reading] {
        let hers = "https://example.org/Hers";
        let forged = [("action", "archive"), ("list", list), ("url", hers)];
        nothing(&mut alice, &forged).await;
    }
    assert_eq!(bob.item(&hers).await["status"], "unread");

    // The page of one list goes by its own deadlines.
    let one = [("action", "snooze"), ("list", &*reading), ("url", SAME)];
    alice.post("/last-call", &one).await;
    assert!(alice.get("/").await.body.contains("1 item snoozed."));
    assert_eq!(alice.item(&first).await["snoozes"], 1);

    // The copy shown has left the queue, and another still expires: the link is answered.
    alice.set_status(&must, "read").await;
    alice.set_status(&first, "read").await;
    state.clock.advance(days(12));
    alice.post("/last-call", &archive).await;
    assert!(alice.get("/").await.body.contains("1 item archived."));
    assert_eq!(reason(&mut alice, &second).await, "not_interesting");
    assert_eq!(reason(&mut alice, &first).await, "read");
    assert_eq!(reason(&mut alice, &must).await, "read");
}

#[tokio::test]
async fn a_snooze_adds_an_hour_or_does_nothing() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let n = add(&mut alice, &list, "N", "normal").await;
    let page = format!("/items/{n}");
    let seconds = jiff::SignedDuration::from_secs;
    let countdown = r#"class="countdown""#;

    // Just under the hour, then at it, for the button as for the API.
    state.clock.advance(seconds(3599));
    assert!(!alice.get(&page).await.body.contains(countdown));
    let before = alice.item(&n).await;
    let item = alice.set_status(&n, "unread").await;
    assert_eq!(item.status, StatusCode::OK);
    assert_eq!(item.json()["deadline"], before["deadline"]);
    assert_eq!(item.json()["snoozes"], 0);
    state.clock.advance(seconds(1));
    assert!(alice.get(&page).await.body.contains(countdown));
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
    assert_eq!(item["snoozes"], 1);

    // A second click seconds later is not a second snooze, nor is one on Unarchive.
    state.clock.advance(seconds(5));
    let again = alice.set_status(&n, "unread").await.json();
    assert_eq!(again["deadline"], item["deadline"]);
    assert_eq!(again["snoozes"], 1);
    alice.set_status(&n, "read").await;
    let status = format!("/items/{n}/status");
    alice.post_htmx(&status, &[("status", "unread")]).await;
    let undone = alice.item(&n).await;
    // Unarchiving resets the deadline, however little it adds.
    assert_eq!(time(&undone["deadline"]) - state.clock.now(), days(14));
    state.clock.advance(seconds(5));
    alice.post_htmx(&status, &[("status", "unread")]).await;
    let again = alice.item(&n).await;
    assert_eq!(again["deadline"], undone["deadline"]);
    assert_eq!(again["snoozes"], 1);
    assert!(!alice.get(&page).await.body.contains(countdown));
}

#[tokio::test(flavor = "multi_thread")]
async fn snoozes_at_the_same_time_count_once() {
    // On a file, as in memory there is a single connection.
    let dir = std::env::temp_dir().join(format!("delire-snoozes-{}", ulid::Ulid::generate()));
    let mut state = AppState::new(db::open(&dir).await.unwrap(), Config::default());
    state.fetcher = Fetcher::stub();
    state.clock = Clock::frozen();
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let token = alice.new_token(json!({"name": "T"})).await;
    let n = add(&mut alice, &list, "N", "normal").await;
    for round in 1..=5 {
        state.clock.advance(days(1));
        let snoozes = (0..8).map(|_| {
            let req = Request::put(format!("/api/v1/items/{n}/status"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"status": "unread"}"#))
                .unwrap();
            tokio::spawn(send(app.clone(), req))
        });
        for snooze in snoozes.collect::<Vec<_>>() {
            assert_eq!(snooze.await.unwrap().status, StatusCode::OK);
        }
        assert_eq!(alice.item(&n).await["snoozes"], round);
    }
    state.db.close().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// The day `n` days from now, in UTC as users are at first.
fn day(state: &AppState, n: i64) -> String {
    (state.clock.now() + days(n)).to_string()[..10].to_owned()
}

impl Browser {
    /// Takes a break, or changes it, through the API; returns when it ends.
    async fn away_until(&mut self, day: &str) -> jiff::Timestamp {
        let body = json!({"back_on": day});
        let res = self.json(Method::PUT, "/api/v1/break", body, true).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        let taken = res.json();
        assert_eq!(taken["back_on"], day);
        assert_eq!(self.get("/api/v1/break").await.json(), taken);
        time(&taken["ends_at"])
    }

    async fn end_break(&mut self) {
        let res = self
            .json(Method::DELETE, "/api/v1/break", json!({}), true)
            .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        assert_eq!(self.get("/api/v1/break").await.json(), Value::Null);
    }

    async fn deadline(&mut self, id: &str) -> jiff::Timestamp {
        time(&self.item(id).await["deadline"])
    }

    /// My status on an item, with the reason once archived.
    async fn stand(&mut self, id: &str) -> String {
        let item = self.item(id).await;
        let reason = item["reason"].as_str();
        reason.unwrap_or(item["status"].as_str().unwrap()).into()
    }
}

#[tokio::test]
async fn a_reading_break_moves_my_deadlines_and_no_one_elses() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let gone = add(&mut alice, &list, "Gone", "low").await;
    let snoozed = add(&mut alice, &list, "Snoozed", "normal").await;
    state.clock.advance(days(5));
    let last = add(&mut alice, &list, "Last", "low").await;
    // Its last hour.
    state
        .clock
        .advance(days(5) - jiff::SignedDuration::from_hours(1));
    let low = add(&mut alice, &list, "Low", "low").await;
    let must = add(&mut alice, &list, "Must", "must").await;
    // A row of mine without a deadline of its own, and a snooze of before breaks existed.
    alice.favourite(&last, true).await;
    alice.set_status(&snoozed, "unread").await;
    sqlx::query("UPDATE statuses SET reset_at = NULL")
        .execute(&state.db)
        .await
        .unwrap();
    let start = state.clock.now();
    let before = [
        alice.deadline(&last).await,
        alice.deadline(&low).await,
        alice.deadline(&snoozed).await,
    ];

    let ends = alice.away_until(&day(&state, 20)).await;
    assert_eq!(ends.to_string(), format!("{}T00:00:00Z", day(&state, 20)));
    let length = ends.duration_since(start);
    for (id, before) in [&last, &low, &snoozed].into_iter().zip(before) {
        assert_eq!(alice.deadline(id).await, before + length);
    }
    assert_eq!(bob.deadline(&last).await, before[0]);
    assert_eq!(bob.deadline(&low).await, before[1]);
    assert_eq!(alice.item(&must).await["deadline"], Value::Null);
    // What had expired does not come back.
    assert_eq!(alice.stand(&gone).await, "expired");
    assert_eq!(
        alice.deadline(&gone).await + days(5),
        start + jiff::SignedDuration::from_hours(1)
    );

    // Nothing expires meanwhile, for me. Curators see it unread, not expired untouched, nor in
    // what changed; Bob's own expiry is there.
    state.clock.advance(days(16));
    let late = add(&mut alice, &list, "Late", "low").await;
    assert_eq!(alice.stand(&last).await, "unread");
    assert_eq!(alice.stand(&snoozed).await, "unread");
    assert_eq!(bob.stand(&last).await, "expired");
    let uri = format!("/api/v1/lists/{list}/items?q=title:Last&include=states");
    let states = &bob.get(&uri).await.json()[0]["states"];
    assert_eq!(states[0]["name"], "alice");
    assert_eq!(
        (&states[0]["status"], &states[0]["reason"]),
        (&json!("unread"), &Value::Null)
    );
    assert_eq!(states[1]["reason"], "expired");
    // Nothing says that I am away.
    assert!(!states.to_string().contains("deadline") && !states.to_string().contains("break"));
    // The sidebar counts them.
    assert_eq!(alice.titles(&list, "").await.len(), 5);
    assert!(alice.get("/").await.body.contains("5 unread"));
    // Added during the break: its time starts at my return.
    assert_eq!(alice.deadline(&late).await, ends + days(5));

    // It ends on its own.
    state.clock.advance(ends.duration_since(state.clock.now()));
    assert_eq!(alice.get("/api/v1/break").await.json(), Value::Null);
    assert_eq!(alice.stand(&last).await, "unread");
    assert_eq!(
        alice.deadline(&last).await,
        ends + jiff::SignedDuration::from_hours(1)
    );
    let since = state.clock.now();
    state.clock.advance(jiff::SignedDuration::from_hours(1));
    assert_eq!(alice.stand(&last).await, "expired");
    assert_eq!(alice.stand(&low).await, "unread");
    // That expiry is a change at its own time, and Bob sees it.
    let query = format!("updated_since={since}");
    assert_eq!(bob.find(&list, &query).await, ["Last"]);
    let archived = &alice.item(&last).await["archived_at"];
    assert_eq!(time(archived), state.clock.now());
}

#[tokio::test]
async fn a_break_can_be_ended_moved_and_taken_again() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    // Without a break, ending one does nothing.
    alice.end_break().await;
    let low = add(&mut alice, &list, "Low", "low").await;
    state.clock.advance(days(4));
    let deadline = alice.deadline(&low).await;
    let left = days(1);

    // Longer, then shorter: one break, from its start to the last day given.
    alice.away_until(&day(&state, 10)).await;
    state.clock.advance(days(3));
    let ends = alice.away_until(&day(&state, 30)).await;
    assert_eq!(alice.deadline(&low).await, ends + left);
    let ends = alice.away_until(&day(&state, 2)).await;
    assert_eq!(alice.deadline(&low).await, ends + left);

    // Ended early, it counts for the time it lasted. Again, nothing changes.
    let new = add(&mut alice, &list, "New", "low").await;
    alice.end_break().await;
    assert_eq!(alice.deadline(&low).await, deadline + days(3));
    assert_eq!(alice.deadline(&new).await, state.clock.now() + days(5));
    state.clock.advance(jiff::SignedDuration::from_hours(12));
    alice.end_break().await;
    assert_eq!(alice.deadline(&low).await, deadline + days(3));

    // Another break adds to the first, also one that starts and ends at once.
    alice.away_until(&day(&state, 5)).await;
    alice.end_break().await;
    assert_eq!(alice.deadline(&low).await, deadline + days(3));
    let ends = alice.away_until(&day(&state, 5)).await;
    assert_eq!(alice.deadline(&low).await, ends + days(1) / 2);
    state
        .clock
        .advance(ends.duration_since(state.clock.now()) + days(1) / 2);
    assert_eq!(alice.stand(&low).await, "expired");
    // A break does not revive it.
    alice.away_until(&day(&state, 5)).await;
    assert_eq!(alice.stand(&low).await, "expired");
    assert_eq!(alice.stand(&new).await, "unread");
}

#[tokio::test]
async fn what_i_do_during_a_break_counts_from_my_return() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let low = add(&mut alice, &list, "Low", "low").await;
    let other = add(&mut alice, &list, "Other", "normal").await;
    let done = add(&mut alice, &list, "Done", "low").await;
    alice.set_status(&done, "read").await;
    // An earlier break, over before what follows: it must not count again.
    alice.away_until(&day(&state, 2)).await;
    state.clock.advance(days(3));
    let ends = alice.away_until(&day(&state, 10)).await;
    state.clock.advance(days(6));

    // A snooze gives a whole time to live from the return; a second one, days later, nothing.
    alice.set_status(&low, "unread").await;
    let item = alice.item(&low).await;
    assert_eq!(
        (time(&item["deadline"]), &item["snoozes"]),
        (ends + days(5), &json!(1))
    );
    state.clock.advance(days(1));
    alice.set_status(&low, "unread").await;
    assert_eq!(alice.item(&low).await["snoozes"], 1);
    // So does Unarchive.
    alice.set_status(&done, "unread").await;
    assert_eq!(alice.deadline(&done).await, ends + days(5));
    // Archived and starred, it keeps that deadline.
    alice.set_status(&done, "read").await;
    alice.favourite(&done, true).await;
    assert_eq!(alice.deadline(&done).await, ends + days(5));

    // Raised by someone, an item gets the longer time, both breaks counted.
    let before = alice.deadline(&other).await;
    let patch = json!({"importance": "high"});
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{other}"),
            patch,
            true,
        )
        .await;
    assert_eq!(alice.deadline(&other).await, before + days(16));
    assert!(before > ends);
    // Moved, it keeps it, even to a list I joined during the break.
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    let patch = json!({"list_id": papers});
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{other}"),
            patch,
            true,
        )
        .await;
    assert_eq!(alice.deadline(&other).await, before + days(16));

    // Back early: whatever was reset moves with the return.
    alice.end_break().await;
    let now = state.clock.now();
    assert_eq!(alice.deadline(&low).await, now + days(5));
    // A break after a snooze moves it as well.
    state.clock.advance(days(1));
    let ends = alice.away_until(&day(&state, 4)).await;
    let length = ends.duration_since(state.clock.now());
    assert_eq!(alice.deadline(&low).await, now + days(5) + length);
    // Undo gives that deadline back, the break included.
    state.clock.advance(days(2));
    alice.set_status(&low, "read").await;
    let undo = [("status", "unread"), ("undo", "true")];
    let res = alice.post(&format!("/items/{low}/status"), &undo).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.stand(&low).await, "unread");
    assert_eq!(alice.deadline(&low).await, now + days(5) + length);
}

#[tokio::test]
async fn the_queue_keeps_its_order_during_a_break_and_last_call_tells_the_time() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let old = add(&mut alice, &list, "Old", "normal").await;
    state.clock.advance(days(9));
    add(&mut alice, &list, "Low", "low").await;
    add(&mut alice, &list, "High", "high").await;
    let hour = jiff::SignedDuration::from_hours(1);
    state.clock.advance(days(2) + hour);
    // Under 3 days of 14 left weigh less than as much of 5 at half the weight.
    let order = ["High", "Low", "Old"];
    assert_eq!(alice.titles(&list, "score").await, order);
    assert!(alice.get("/").await.body.contains("2 expire soon"));

    let ends = alice.away_until(&day(&state, 15)).await;
    assert_eq!(alice.titles(&list, "score").await, order);
    assert_eq!(
        alice.titles(&list, "importance").await,
        ["High", "Old", "Low"]
    );
    assert_eq!(alice.find(&list, "q=is:unread+fits:5").await, ["High"]);
    // The page picks by that order too: each item takes 5 minutes, and Old would come before Low
    // if the break counted as time left.
    let page = alice.get("/?q=is:unread+fits:10").await.body;
    assert!(page.contains(">High</a>") && page.contains(">Low</a>") && !page.contains(">Old</a>"));
    let home = alice.get("/").await.body;
    assert!(home.contains("0 expire soon") && !home.contains(">Snooze<"));
    assert!(alice.find(&list, "q=expires:%3C7d").await.is_empty());
    let to_return = ends.duration_since(state.clock.now());
    state.clock.advance(to_return - hour / 2);
    assert_eq!(alice.titles(&list, "score").await, order);

    // Close to the return, what expires soon after it shows, with the real time left.
    let page = alice.get("/?q=expires:%3C3d").await.body;
    assert!(page.contains("On a break until") && page.contains(&ends.to_string()[..10]));
    assert_eq!(page.matches(">Snooze<").count(), 2);
    let left = alice.deadline(&old).await.duration_since(state.clock.now());
    let expected = format!("expires in {} days", (left.as_secs_f64() / 86400.0).round());
    assert!(page.contains(&expected), "{expected}");
    alice.end_break().await;
    assert_eq!(alice.titles(&list, "score").await, order);
}

#[tokio::test]
async fn a_break_is_taken_changed_and_ended_on_the_pages() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let settings = alice.get("/settings").await.body;
    assert!(settings.contains("Reading break") && settings.contains(">Start the break<"));
    let (first, last) = (day(&state, 1), day(&state, 365));
    let field = format!(r#"name="back_on" type="date" min="{first}" max="{last}""#);
    assert!(settings.contains(&field), "{field}");
    assert!(!settings.contains("End the break"));
    assert!(!alice.get("/").await.body.contains("On a break"));

    let back = day(&state, 8);
    let res = alice
        .post_raw("/settings/break", &[("back_on", &back)])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post("/settings/break", &[("back_on", "soon")]).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Give the day you are back"));
    let res = alice.post("/settings/break", &[("back_on", &back)]).await;
    assert_eq!(res.location(), "/settings?saved");

    let says = format!("On a break until {back}<");
    let settings = alice.get("/settings").await.body;
    assert!(settings.contains(&says) && settings.contains(&format!(r#"value="{back}""#)));
    assert!(settings.contains("End the break"));
    let list = default_list(&state, "alice").await;
    for page in [
        "/",
        &format!("/?list={list}"),
        "/?q=is:unread+fits:5",
        "/?q=expires:%3C3d",
    ] {
        let link = format!(r#"<a href="/settings#break">{says}"#);
        assert!(alice.get(page).await.body.contains(&link), "{page}");
    }
    assert!(!alice.get("/?q=is:archived").await.body.contains(&says));

    let res = alice.post_raw("/settings/break/end", &[]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post("/settings/break/end", &[]).await;
    assert_eq!(res.location(), "/settings?saved");
    assert!(!alice.get("/").await.body.contains(&says));
}

#[tokio::test]
async fn a_break_ends_as_the_day_starts_where_i_am() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let zone = json!({"timezone": "Pacific/Kiritimati"});
    alice.json(Method::PATCH, "/api/v1/me", zone, true).await;
    let here = |n: i64| {
        let there = state.clock.now() + jiff::SignedDuration::from_hours(14) + days(n);
        there.to_string()[..10].to_owned()
    };
    for bad in [
        "",
        "soon",
        "2026-02-30",
        &here(0),
        &here(-1),
        &here(366),
        "9999-12-31",
        &format!("{}T10:00", here(3)),
    ] {
        let body = json!({"back_on": bad});
        let res = alice.json(Method::PUT, "/api/v1/break", body, true).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad:?}");
        assert!(res.json()["error"].as_str().unwrap().contains("YYYY-MM-DD"));
    }
    assert_eq!(alice.get("/api/v1/break").await.json(), Value::Null);
    alice.away_until(&here(365)).await;
    let ends = alice.away_until(&here(1)).await;
    // Midnight there is 10:00 the day before in UTC.
    let midnight: jiff::Timestamp = format!("{}T00:00:00+14:00", here(1)).parse().unwrap();
    assert_eq!(ends, midnight);
}

#[tokio::test]
async fn the_day_i_am_back_stays_when_i_change_timezone() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let low = add(&mut alice, &list, "Low", "low").await;
    let deadline = alice.deadline(&low).await;
    let start = state.clock.now();
    let back = day(&state, 3);
    alice.away_until(&back).await;
    // West, east, and a change that is not one.
    for (zone, offset) in [
        ("Pacific/Honolulu", "-10:00"),
        ("Pacific/Kiritimati", "+14:00"),
        ("Pacific/Kiritimati", "+14:00"),
    ] {
        let patch = json!({"timezone": zone});
        let res = alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
        assert_eq!(res.status, StatusCode::OK);
        let taken = alice.get("/api/v1/break").await.json();
        assert_eq!(taken["back_on"], back, "{zone}");
        let midnight: jiff::Timestamp = format!("{back}T00:00:00{offset}").parse().unwrap();
        assert_eq!(time(&taken["ends_at"]), midnight, "{zone}");
        let settings = alice.get("/settings").await.body;
        assert!(settings.contains(&format!(r#"value="{back}""#)), "{zone}");
        let length = midnight.duration_since(start);
        assert_eq!(alice.deadline(&low).await, deadline + length, "{zone}");
    }
    // Back tomorrow in Honolulu, a day that has started in Kiritimati: the break ends now.
    let patch = json!({"timezone": "Pacific/Honolulu"});
    alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
    let there = state.clock.now() - jiff::SignedDuration::from_hours(10) + days(1);
    alice.away_until(&there.to_string()[..10]).await;
    state.clock.advance(jiff::SignedDuration::from_secs(1));
    let patch = json!({"timezone": "Pacific/Kiritimati"});
    alice.json(Method::PATCH, "/api/v1/me", patch, true).await;
    assert_eq!(alice.get("/api/v1/break").await.json(), Value::Null);
    let lasted = jiff::SignedDuration::from_secs(1);
    assert_eq!(alice.deadline(&low).await, deadline + lasted);
}

#[tokio::test]
async fn a_token_takes_a_break_for_its_own_user() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let token = bob.new_token(json!({"name": "T"})).await;
    let uri = "/api/v1/break";
    let body = json!({"back_on": day(&state, 3)});
    assert_eq!(get(app.clone(), uri).await.status, StatusCode::UNAUTHORIZED);
    // From a browser it needs the CSRF token.
    for method in [Method::PUT, Method::DELETE] {
        let res = bob.json(method, uri, body.clone(), false).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    let res = bearer(&app, Method::PUT, uri, &token, Some(body.clone())).await;
    assert_eq!(res.json()["back_on"], body["back_on"]);
    let seen = bearer(&app, Method::GET, uri, &token, None).await;
    assert_eq!(seen.json(), res.json());
    assert_eq!(bob.get(uri).await.json(), res.json());
    assert_eq!(alice.get(uri).await.json(), Value::Null);
    alice.end_break().await;
    assert_eq!(bob.get(uri).await.json(), res.json());
    let res = bearer(&app, Method::DELETE, uri, &token, None).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(bob.get(uri).await.json(), Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn breaks_taken_at_the_same_time_are_one() {
    // On a file, as in memory there is a single connection.
    let dir = std::env::temp_dir().join(format!("delire-breaks-{}", ulid::Ulid::generate()));
    let mut state = AppState::new(db::open(&dir).await.unwrap(), Config::default());
    state.fetcher = Fetcher::stub();
    state.clock = Clock::frozen();
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let token = alice.new_token(json!({"name": "T"})).await;
    let breaks = async || -> i64 {
        let count = sqlx::query_scalar("SELECT COUNT(*) FROM breaks");
        count.fetch_one(&state.db).await.unwrap()
    };
    for round in 1..=3 {
        for (method, done) in [
            (Method::PUT, StatusCode::OK),
            (Method::DELETE, StatusCode::NO_CONTENT),
        ] {
            let calls = (1..=8).map(|n| {
                let body = json!({"back_on": day(&state, n)});
                let (app, token, method) = (app.clone(), token.clone(), method.clone());
                tokio::spawn(async move {
                    bearer(&app, method, "/api/v1/break", &token, Some(body)).await
                })
            });
            for call in calls.collect::<Vec<_>>() {
                assert_eq!(call.await.unwrap().status, done);
            }
            assert_eq!(breaks().await, round);
        }
        state.clock.advance(days(1));
    }
    state.db.close().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_item_snoozed_three_times_says_so() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let n = add(&mut alice, &list, "N", "normal").await;
    let page = format!("/items/{n}");
    for snoozes in 1..=3 {
        state.clock.advance(days(12));
        alice.login("alice", PASSWORD).await;
        assert!(!alice.get("/").await.body.contains("snoozed"));
        assert!(!alice.get(&page).await.body.contains("snoozed"));
        let item = alice.set_status(&n, "unread").await.json();
        assert_eq!(item["snoozes"], snoozes);
        // Again at once: it pushes nothing, and does not count.
        let item = alice.set_status(&n, "unread").await.json();
        assert_eq!(item["snoozes"], snoozes);
    }
    // Neither do Done, Undo, a star or a note, and nothing resets it, a move included.
    alice.set_status(&n, "read").await;
    assert!(!alice.get(&page).await.body.contains("snoozed"));
    let undo = [("status", "unread"), ("undo", "true")];
    alice.post_htmx(&format!("{page}/status"), &undo).await;
    alice.favourite(&n, true).await;
    alice.note(&n, "Later").await;
    let other = alice
        .json(
            Method::POST,
            "/api/v1/lists",
            json!({"name": "Other"}),
            true,
        )
        .await;
    let patch = json!({"list_id": id(&other.json())});
    alice
        .json(Method::PATCH, &format!("/api/v1/items/{n}"), patch, true)
        .await;
    assert_eq!(alice.item(&n).await["snoozes"], 3);
    assert!(
        alice
            .get(&page)
            .await
            .body
            .contains("<span>snoozed 3 times</span>")
    );
    state.clock.advance(days(12));
    alice.login("alice", PASSWORD).await;
    for uri in ["/", "/?q=expires:%3C3d"] {
        let page = alice.get(uri).await.body;
        assert!(page.contains(r#"expires in 2 days<span class="snoozed"> · snoozed 3 times"#));
    }

    // Mine alone: other members see neither the count nor a field for it.
    let m = add(&mut alice, &list, "M", "normal").await;
    state.clock.advance(days(1));
    alice.set_status(&m, "unread").await;
    bob.login("bob", PASSWORD).await;
    let item = bob.item(&m).await;
    assert_eq!(item["snoozes"], 0);
    assert!(item["states"][0]["snoozes"].is_null());
}

/// The card titles on a page, in order.
fn card_titles(body: &str) -> Vec<String> {
    body.split(r#"<a class="title""#)
        .skip(1)
        .map(|card| card[card.find('>').unwrap() + 1..card.find("</a>").unwrap()].to_owned())
        .collect()
}

impl Browser {
    /// Titles of the list's items matching the search `q`, through the API; Browse on the same
    /// search, scoped to the list, must show the same.
    async fn search(&mut self, list: &str, q: &str) -> Vec<String> {
        let query = serde_urlencoded::to_string([("q", q)]).unwrap();
        let api = self.find(list, &query).await;
        let page = self.get(&format!("/?{query}&list={list}")).await;
        assert_eq!(page.status, StatusCode::OK);
        assert_eq!(card_titles(&page.body), api, "{q}");
        api
    }
}

#[tokio::test]
async fn items_are_searched() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "editor").await;
    let distilling = id(&alice
        .add_item(
            &list,
            json!({"url": "https://arxiv.org/abs/1", "title": "Distilling", "importance": "high",
                   "source": "arXiv", "type": "paper", "tags": ["nlp", "distillation"]}),
        )
        .await
        .json());
    state.clock.advance(days(1));
    let rust = id(&bob
        .add_item(
            &list,
            json!({"url": "https://blog.example/rust", "title": "Async Rust", "tags": ["rust"],
                   "source": "Medium"}),
        )
        .await
        .json());
    state.clock.advance(days(1));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/models", "title": "Large language models",
                   "importance": "low"}),
        )
        .await;
    alice.favourite(&rust, true).await;
    alice.set_status(&distilling, "read").await;

    // Words: AND-ed, any case, over title, URL, source and tags; quotes keep a phrase.
    assert_eq!(alice.search(&list, "arxiv").await, ["Distilling"]);
    assert_eq!(alice.search(&list, "BLOG.example").await, ["Async Rust"]);
    assert_eq!(alice.search(&list, "distillation").await, ["Distilling"]);
    assert_eq!(alice.search(&list, "s rust").await, ["Async Rust"]);
    assert_eq!(
        alice.search(&list, r#""language models""#).await,
        ["Large language models"]
    );
    assert!(alice.search(&list, r#""models language""#).await.is_empty());
    // Each filter.
    assert_eq!(alice.search(&list, "is:archived").await, ["Distilling"]);
    assert_eq!(
        alice.search(&list, "is:unread").await,
        ["Async Rust", "Large language models"]
    );
    assert_eq!(alice.search(&list, "is:fav").await, ["Async Rust"]);
    assert_eq!(alice.search(&list, "reason:read").await, ["Distilling"]);
    assert!(
        alice
            .search(&list, "reason:not_interesting")
            .await
            .is_empty()
    );
    assert_eq!(alice.search(&list, "importance:high").await, ["Distilling"]);
    assert_eq!(alice.search(&list, "tag:NLP").await, ["Distilling"]);
    assert!(alice.search(&list, "tag:nl").await.is_empty());
    assert_eq!(alice.search(&list, "source:medi").await, ["Async Rust"]);
    assert_eq!(alice.search(&list, "by:Bob").await, ["Async Rust"]);
    // My own note, not bob's.
    alice.note(&distilling, "Read twice").await;
    bob.note(&rust, "Not mine to alice").await;
    assert_eq!(alice.search(&list, "has:note").await, ["Distilling"]);
    assert_eq!(bob.search(&list, "has:note").await, ["Async Rust"]);
    // The item's why, the same for every member; an emptied one does not count.
    for (item, why) in [(&distilling, "Short"), (&rust, "Good"), (&rust, "")] {
        let uri = format!("/api/v1/items/{item}");
        let res = alice
            .json(Method::PATCH, &uri, json!({ "why": why }), true)
            .await;
        assert_eq!(res.status, StatusCode::OK);
    }
    for member in [&mut alice, &mut bob] {
        assert_eq!(member.search(&list, "has:why").await, ["Distilling"]);
        assert_eq!(
            member.search(&list, "-has:why").await,
            ["Async Rust", "Large language models"]
        );
    }
    assert_eq!(
        alice.search(&list, "-is:tagged").await,
        ["Large language models"]
    );
    assert_eq!(alice.search(&list, "type:paper").await, ["Distilling"]);
    // One field each: "models" is in a title and a URL, "arxiv" in a URL and a source.
    assert_eq!(
        alice.search(&list, "title:\"language models\"").await,
        ["Large language models"]
    );
    assert!(alice.search(&list, "title:arxiv").await.is_empty());
    assert_eq!(
        alice.search(&list, "url:https://arxiv.org").await,
        ["Distilling"]
    );
    assert!(alice.search(&list, "url:nlp").await.is_empty());
    // Added two days ago, one day ago and now; an age is strictly less or more.
    assert_eq!(
        alice.search(&list, "age:<1d").await,
        ["Large language models"]
    );
    assert_eq!(alice.search(&list, "age:>1d").await, ["Distilling"]);
    assert_eq!(
        alice.search(&list, "age:>23h age:<1w -age:>47h").await,
        ["Async Rust"]
    );
    // Negation, of filters and of words, and several filters at once.
    assert_eq!(
        alice.search(&list, "-by:bob").await,
        ["Distilling", "Large language models"]
    );
    assert_eq!(
        alice.search(&list, "-is:archived -rust").await,
        ["Large language models"]
    );
    assert!(
        alice
            .search(&list, "tag:rust importance:high")
            .await
            .is_empty()
    );
    assert_eq!(alice.search(&list, "").await.len(), 3);

    // Sorts: by date, and last archived first.
    alice.set_status(&rust, "not_interesting").await;
    let sorted = |sort| format!("sort={sort}");
    assert_eq!(
        alice.find(&list, &sorted("date")).await,
        ["Large language models", "Async Rust", "Distilling"]
    );
    assert_eq!(
        alice.find(&list, &sorted("archived")).await,
        ["Async Rust", "Distilling", "Large language models"]
    );
    let archive = alice.get("/?q=is:archived").await.body;
    assert_eq!(card_titles(&archive), ["Async Rust", "Distilling"]);
    assert_eq!(
        card_titles(&alice.get("/?q=is:fav").await.body),
        ["Async Rust"]
    );
    assert_eq!(
        card_titles(&alice.get("/?q=reason:read").await.body),
        ["Distilling"]
    );
    assert_eq!(
        card_titles(&alice.get("/").await.body),
        ["Large language models"]
    );
    // One screen: the box holds the whole search, `is:unread` by default, and the page is
    // named after it. Editing `is:unread` into `is:archived` finds the archived items.
    let home = alice.get("/").await.body;
    assert!(home.contains(r#"action="/" role="search""#));
    assert!(home.contains("<h1>Unread</h1>"));
    assert!(archive.contains("<h1>Archive</h1>"));
    assert!(
        alice
            .get("/?q=is:archived+rust")
            .await
            .body
            .contains("<h1>Browse</h1>")
    );
    assert!(home.contains(r#"name="q" type="search" value="is:unread""#));
    assert!(archive.contains(r#"value="is:archived""#));
    assert_eq!(
        card_titles(&alice.get("/?q=is:archived&sort=score").await.body).len(),
        2
    );

    // The old pages redirect to the one screen, Browse keeping its query.
    for (from, to) in [
        ("/favourites", "/?q=is:fav"),
        ("/archive", "/?q=is:archived"),
        ("/browse", "/?q="),
        ("/browse?list=x", "/?q=&list=x"),
        ("/browse?q=tag:nlp&sort=date", "/?q=tag:nlp&sort=date"),
    ] {
        assert_eq!(alice.get(from).await.location(), to, "{from}");
    }

    // Unknown filters: refused by the API, named and ignored on the page.
    for bad in [
        "q=is:gone",
        "q=status:unread",
        "q=importance:urgent",
        "q=tag:",
        "q=has:thumbnail",
        "q=age:7d",
        "updated_since=yesterday",
        "include=everything",
    ] {
        let res = alice
            .get(&format!("/api/v1/lists/{list}/items?{bad}"))
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let res = alice
        .get(&format!("/api/v1/lists/{list}/items?q=tg:nlp+rust"))
        .await;
    assert_eq!(res.json()["error"], "Unknown filters: tg:nlp");
    let page = alice.get("/?q=tg:nlp+rust").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Unknown filters, ignored: tg:nlp"));
    assert_eq!(card_titles(&page.body), ["Async Rust"]);
    // The old filter parameters are gone from the API.
    let doc = alice.get("/api/v1/openapi.json").await.json();
    let params = doc["paths"]["/api/v1/lists/{id}/items"]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(params.contains(&"q".to_owned()));
    assert!(
        !params
            .iter()
            .any(|p| ["status", "importance", "tag"].contains(&p.as_str()))
    );
}

#[tokio::test]
async fn updated_since_reports_edits_statuses_and_expiries() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let add = |title: &'static str| json!({"url": format!("https://example.org/{title}"), "title": title});
    let edited = id(&alice.add_item(&list, add("edited")).await.json());
    let read = id(&alice.add_item(&list, add("read")).await.json());
    alice.add_item(&list, add("expiring")).await;
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/must", "title": "must", "importance": "must"}),
        )
        .await;
    let since = |t: jiff::Timestamp| format!("updated_since={}", t);

    state.clock.advance(days(13));
    let t = state.clock.now();
    assert!(alice.find(&list, &since(t)).await.is_empty());
    state.clock.advance(jiff::SignedDuration::from_secs(5));
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{edited}"),
            json!({"title": "edited"}),
            true,
        )
        .await;
    // Another member's status counts too.
    bob.set_status(&read, "read").await;
    let mut found = alice.find(&list, &since(t)).await;
    found.sort();
    assert_eq!(found, ["edited", "read"]);

    // The expiry passing counts as a change at the deadline, for every member.
    state.clock.advance(days(2));
    let mut found = alice.find(&list, &since(t)).await;
    found.sort();
    assert_eq!(found, ["edited", "expiring", "read"]);
    assert_eq!(bob.find(&list, &since(state.clock.now())).await.len(), 0);

    // Archived by every member, it does not come back as its deadline passes.
    let done = id(&alice.add_item(&list, add("done")).await.json());
    alice.set_status(&done, "read").await;
    bob.set_status(&done, "not_interesting").await;
    let t = state.clock.now();
    state.clock.advance(days(14));
    assert_eq!(alice.stand(&done).await, "read");
    assert!(alice.find(&list, &since(t)).await.is_empty());

    // Fractional seconds and offsets are accepted.
    let res = alice
        .get(&format!(
            "/api/v1/lists/{list}/items?updated_since=2026-01-01T00:00:00.5%2B02:00"
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn items_added_since_my_last_visit_are_highlighted() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "editor").await;
    let new_cards = |body: &str| {
        body.split("<li class=\"card")
            .skip(1)
            .filter(|card| card.starts_with(" new"))
            .map(|card| card.contains("From Bob"))
            .collect::<Vec<_>>()
    };
    alice.get("/").await;

    // Bob adds an item after Alice's visit ended; during a visit, nothing is highlighted yet.
    state.clock.advance(jiff::SignedDuration::from_mins(1));
    bob.add_item(
        &list,
        json!({"url": "https://example.org/b", "title": "From Bob"}),
    )
    .await;
    assert!(new_cards(&alice.get("/").await.body).is_empty());

    // After a gap of over 30 minutes, the new visit shows what others added since the last
    // one ended; Alice's own additions are never highlighted.
    state.clock.advance(jiff::SignedDuration::from_mins(31));
    alice
        .add_item(
            &list,
            json!({"url": "https://example.org/a", "title": "Mine"}),
        )
        .await;
    let home = alice.get("/").await.body;
    assert!(home.contains("Mine"));
    assert_eq!(new_cards(&home), [true]);
    assert!(home.contains(">New<"));
    let only_new = alice.get("/?q=is:new").await.body;
    assert!(only_new.contains("From Bob") && !only_new.contains("Mine"));
    // It stays highlighted for the whole visit.
    state.clock.advance(jiff::SignedDuration::from_mins(10));
    assert_eq!(new_cards(&alice.get("/").await.body), [true]);

    // Nothing new on the next visit.
    state.clock.advance(jiff::SignedDuration::from_mins(31));
    assert!(new_cards(&alice.get("/").await.body).is_empty());
}

#[tokio::test]
async fn queue_and_browse_pages_set_statuses() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let x = id(&alice
        .add_item(
            &list,
            json!({"url": "https://example.org/x#part", "title": "X", "tags": ["nlp"]}),
        )
        .await
        .json());

    // The title opens the item page, whose Open goes to the original; neither sets a status.
    let home = alice.get("/").await.body;
    assert!(home.contains(&format!(r#"class="title" href="/items/{x}""#)));
    let page = alice.get(&format!("/items/{x}")).await.body;
    assert!(page.contains(
        r#"href="https://example.org/x#part" target="_blank" rel="noopener noreferrer""#
    ));
    assert_eq!(
        alice.get(&format!("/items/{x}/open")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(alice.item(&x).await["status"], "unread");
    // Cards offer Done only; Not for me is on the item page.
    assert!(home.contains(r#"name="reason" value="read""#));
    assert!(!home.contains(r#"value="not_interesting""#));
    assert!(home.contains(&format!(r#"hx-post="/items/{x}/status""#)));

    let status = format!("/items/{x}/status");
    let done = [("status", "archived"), ("reason", "read"), ("back", "/")];
    let res = alice.post(&status, &done).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/");
    assert_eq!(alice.item(&x).await["reason"], "read");
    assert!(!alice.get("/").await.body.contains(">X<"));
    alice.post(&status, &[("status", "unread")]).await;

    // From htmx, Done answers "Archived" with Undo; Undo answers Done again, with the
    // deadline it had.
    let deadline = alice.item(&x).await["deadline"].clone();
    let res = alice.post_htmx(&status, &done).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("Archived") && res.body.contains(">Undo<"));
    assert!(res.body.contains(r#"class="actions undo""#));
    // The card goes away after a few seconds, unless undone first.
    assert!(res.body.contains(r#"hx-trigger="load delay:5s""#));
    assert!(
        res.body
            .contains(r#"hx-target="closest li" hx-swap="delete""#)
    );
    assert!(!res.body.contains("<html"));
    assert_eq!(alice.item(&x).await["status"], "archived");
    state.clock.advance(days(2));
    let undo = [("status", "unread"), ("undo", "true"), ("back", "/")];
    let res = alice.post_htmx(&status, &undo).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(r#"name="reason" value="read""#));
    let item = alice.item(&x).await;
    assert_eq!(item["status"], "unread");
    assert_eq!(item["deadline"], deadline);
    // Past that deadline, a fresh one: it would go straight back to the archive.
    alice.post_htmx(&status, &done).await;
    state.clock.advance(days(13));
    alice.post_htmx(&status, &undo).await;
    let item = alice.item(&x).await;
    assert_eq!(item["status"], "unread");
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));

    // Browse finds it by status and tag and unarchives it, back to the same search.
    alice.post(&status, &done).await;
    let back = "/?q=is:archived+tag:nlp&sort=date";
    let browse = alice.get(back).await;
    assert_eq!(browse.status, StatusCode::OK);
    assert!(browse.body.contains(">X<"));
    assert!(browse.body.contains(">Unarchive<"));
    assert!(browse.body.contains(r#"<span>Read</span>"#));
    assert!(browse.body.contains(r#"<option value="date" selected>"#));
    assert!(
        alice
            .get("/?q=is:unread+tag:none")
            .await
            .body
            .contains("No items match.")
    );
    assert!(browse.body.contains(&format!(
        r#"name="back" value="{}""#,
        back.replace('&', "&#38;")
    )));
    let res = alice
        .post(&status, &[("status", "unread"), ("back", back)])
        .await;
    assert_eq!(res.location(), back);
    assert_eq!(alice.item(&x).await["status"], "unread");

    // Only same-site paths are followed back.
    for evil in [
        "https://evil.example/",
        "//evil.example/",
        "/\\evil.example",
        "/a\nb",
    ] {
        let res = alice
            .post(
                &status,
                &[("status", "archived"), ("reason", "read"), ("back", evil)],
            )
            .await;
        assert_eq!(res.location(), "/", "{evil:?}");
    }
    for bad in [
        &[("status", "read")][..],
        &[("status", "archived")],
        &[("status", "archived"), ("reason", "expired")],
        &[("status", "unread"), ("reason", "read")],
    ] {
        let res = alice.post(&status, bad).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad:?}");
    }
    let res = alice.post_raw(&status, &[("status", "unread")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    alice.accept_language = Some("fr");
    alice
        .json(Method::PATCH, "/api/v1/me", json!({"language": "fr"}), true)
        .await;
    let browse = alice.get("/?q=is:archived+is:gone").await.body;
    assert!(browse.contains("Parcourir"));
    assert!(browse.contains("Filtres inconnus, ignorés : is:gone"));
    assert!(
        alice
            .get("/?q=is:fav")
            .await
            .body
            .contains("<h1>Favoris</h1>")
    );
    assert!(
        alice
            .get("/?q=is:archived")
            .await
            .body
            .contains("<h1>Archives</h1>")
    );
    assert!(browse.contains("Désarchiver"));
}

impl Browser {
    async fn favourite(&mut self, id: &str, favourite: bool) -> Res {
        let uri = format!("/api/v1/items/{id}/favourite");
        let body = json!({ "favourite": favourite });
        self.json(Method::PUT, &uri, body, true).await
    }

    async fn note(&mut self, id: &str, note: &str) -> Res {
        let uri = format!("/api/v1/items/{id}/note");
        self.json(Method::PUT, &uri, json!({ "note": note }), true)
            .await
    }
}

/// Every member's (name, status, reason, favourite, note) in `item`'s states.
fn states(item: &Value) -> Vec<(String, Value, Value, bool, Value)> {
    item["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["status"].clone(),
                s["reason"].clone(),
                s["favourite"].as_bool().unwrap(),
                s["note"].clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn favourites_and_notes() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let a = alice.add_url(&list, "https://example.org/a", "A").await;

    // Star and unstar, whatever the status.
    alice.set_status(&a, "read").await;
    let res = alice.favourite(&a, true).await;
    assert_eq!(res.status, StatusCode::OK);
    let item = res.json();
    assert_eq!(item["favourite"], true);
    assert_eq!(item["reason"], "read");
    assert_eq!(alice.favourite(&a, false).await.json()["favourite"], false);
    alice.favourite(&a, true).await;

    // A note is trimmed, edited, then cleared by an empty one.
    let res = alice.note(&a, "  Check the appendix.  ").await;
    assert_eq!(res.json()["note"], "Check the appendix.");
    assert_eq!(
        alice.note(&a, "More like this.").await.json()["note"],
        "More like this."
    );
    let res = alice.note(&a, &"x".repeat(2001)).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(alice.item(&a).await["note"], "More like this.");
    assert_eq!(
        alice.note(&a, &"é".repeat(2000)).await.status,
        StatusCode::OK
    );
    assert_eq!(alice.note(&a, " ").await.json()["note"], Value::Null);
    alice.note(&a, "More like this.").await;

    // A viewer stars and writes notes too.
    assert_eq!(bob.favourite(&a, true).await.status, StatusCode::OK);
    bob.note(&a, "Seen it.").await;

    // Every member sees every member's state, on the item and with include=states.
    let read = (json!("archived"), json!("read"));
    let want = vec![
        (
            "alice".into(),
            read.0,
            read.1,
            true,
            json!("More like this."),
        ),
        (
            "bob".into(),
            json!("unread"),
            Value::Null,
            true,
            json!("Seen it."),
        ),
    ];
    assert_eq!(states(&bob.item(&a).await), want);
    let uri = format!("/api/v1/lists/{list}/items?include=states");
    let items = bob.get(&uri).await.json();
    assert_eq!(states(&items[0]), want);
    // Bob's own view has his star and note.
    assert_eq!(items[0]["favourite"], true);
    assert_eq!(items[0]["note"], "Seen it.");
    // Without include, no states; an unknown include is refused.
    let items = bob.get(&format!("/api/v1/lists/{list}/items")).await.json();
    assert!(items[0].get("states").is_none());
    let res = bob
        .get(&format!("/api/v1/lists/{list}/items?include=feedback"))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // CSRF, and items of lists one is not a member of.
    let uri = format!("/api/v1/items/{a}/favourite");
    let res = alice
        .json(Method::PUT, &uri, json!({"favourite": true}), false)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    add_user(&state, "carol", PASSWORD).await;
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    assert_eq!(
        carol.favourite(&a, true).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(carol.note(&a, "Hi").await.status, StatusCode::NOT_FOUND);
    assert_eq!(alice.note("nope", "Hi").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn updated_since_sees_favourites_and_notes() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let a = alice.add_url(&list, "https://example.org/a", "A").await;
    alice.add_url(&list, "https://example.org/b", "B").await;
    let since = |t: jiff::Timestamp| format!("updated_since={}", t.to_string().replace('+', "%2B"));

    state.clock.advance(days(1));
    let t1 = state.clock.now();
    state.clock.advance(days(1));
    assert!(alice.find(&list, &since(t1)).await.is_empty());
    bob.favourite(&a, true).await;
    assert_eq!(alice.find(&list, &since(t1)).await, ["A"]);

    state.clock.advance(days(1));
    let t2 = state.clock.now();
    state.clock.advance(days(1));
    // Starring again changes nothing.
    bob.favourite(&a, true).await;
    assert!(alice.find(&list, &since(t2)).await.is_empty());
    bob.note(&a, "Less hype.").await;
    assert_eq!(alice.find(&list, &since(t2)).await, ["A"]);

    state.clock.advance(days(1));
    let t3 = state.clock.now();
    state.clock.advance(days(1));
    bob.note(&a, "Less hype. ").await;
    assert!(alice.find(&list, &since(t3)).await.is_empty());
    bob.note(&a, "").await;
    assert_eq!(alice.find(&list, &since(t3)).await, ["A"]);
}

#[tokio::test]
async fn star_note_and_item_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let x = id(&alice
        .add_item(
            &list,
            json!({
                "url": "https://example.org/x",
                "title": "X",
                "summary": "All about X. ".repeat(20),
                "why": "Settles the X debate.",
                "source": "Example Blog",
                "tags": ["a", "b", "c", "large models"],
            }),
        )
        .await
        .json());
    let star = format!(r#"action="/items/{x}/favourite""#);

    // The card: its title opens the item page, 3 tag chips to Browse, then the count left.
    let home = alice.get("/").await.body;
    assert!(home.contains(&format!(r#"class="title" href="/items/{x}""#)));
    assert!(home.contains(r#"<a href="/?q=tag%3Aa">a</a>"#));
    assert!(home.contains(r#"<a href="/?q=tag%3Ac">c</a>"#));
    assert!(!home.contains(">large models</a>"));
    assert!(home.contains(r#"<li class="more-tags">+1</li>"#));
    // The why; without one, the start of the summary.
    assert!(home.contains(r#"<span class="visually-hidden">Why: </span>Settles the X debate."#));
    assert!(!home.contains("All about X."));
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{x}"),
            json!({"why": ""}),
            true,
        )
        .await;
    let home = alice.get("/").await.body;
    assert!(home.contains(r#"<span class="visually-hidden">Summary: </span>All about X."#));
    assert!(home.contains("All about X. All about…</p>"));
    alice
        .json(
            Method::PATCH,
            &format!("/api/v1/items/{x}"),
            json!({"why": "Settles the X debate."}),
            true,
        )
        .await;

    // The queue's card has the star, through htmx.
    let home = alice.get("/").await.body;
    assert!(home.contains(&star));
    assert!(home.contains(&format!(r#"hx-post="/items/{x}/favourite""#)));
    assert!(home.contains(r#"aria-pressed="false""#));
    let res = alice
        .post_htmx(
            &format!("/items/{x}/favourite"),
            &[("favourite", "true"), ("back", "/")],
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(r#"aria-pressed="true""#));
    assert!(res.body.contains(r#"name="favourite" value="false""#));
    assert!(!res.body.contains("<li"));
    assert_eq!(alice.item(&x).await["favourite"], true);
    // Without htmx it goes back.
    let res = alice
        .post(
            &format!("/items/{x}/favourite"),
            &[("favourite", "false"), ("back", "/browse")],
        )
        .await;
    assert_eq!(res.location(), "/browse");
    assert_eq!(alice.item(&x).await["favourite"], false);
    let res = alice
        .post_raw(&format!("/items/{x}/favourite"), &[("favourite", "true")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // The item page: its star without htmx, my note, then every member.
    let page = alice.get(&format!("/items/{x}")).await.body;
    assert!(page.contains(&"All about X. ".repeat(20).trim_end().to_owned()));
    assert!(page.contains("Why, by alice</h2>"));
    assert!(page.contains(&star));
    // Only the note saves itself, and Refresh leaves it alone.
    assert_eq!(page.matches("hx-post").count(), 2);
    assert!(page.contains(&format!(r#"hx-post="/items/{x}/refresh" hx-params="csrf""#)));
    assert!(page.contains(&format!(r#"hx-post="/items/{x}/note""#)));
    assert!(page.contains(r#"name="reason" value="not_interesting""#));
    // The source, Open, then the facts: adder, date, list, expiry.
    assert!(page.contains(r#"class="source">Example Blog"#));
    assert!(page.contains(r#"href="https://example.org/x" target="_blank""#));
    let (_, facts) = page.split_once(r#"<p class="added">"#).unwrap();
    let (facts, _) = facts.split_once("</p>").unwrap();
    assert!(facts.contains("Added by alice ") && facts.contains(r#"<span title="2"#));
    assert!(facts.contains("List: </span>") && facts.contains("expires on 2"));
    // Open scrolls to the feedback (app.js).
    assert!(page.contains("data-open") && page.contains("panel feedback"));
    // Every tag, and the source, lead to Browse.
    assert!(page.contains(r#"<a href="/?q=tag%3A%22large+models%22">large models</a>"#));
    assert!(
        page.contains(r#"<a href="/?q=source%3A%22Example+Blog%22">More from Example Blog</a>"#)
    );
    let res = alice
        .post(
            &format!("/items/{x}/note"),
            &[("note", "<b>Bold</b> claim.")],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), format!("/items/{x}"));
    bob.favourite(&x, true).await;
    bob.note(&x, "Agreed.").await;
    let page = alice.get(&format!("/items/{x}")).await.body;
    // Notes are plain text, in the form and in the members list.
    assert!(!page.contains("<b>Bold</b>"));
    assert_eq!(
        page.matches("&#60;b&#62;Bold&#60;/b&#62; claim.").count(),
        2
    );
    assert!(page.contains("Agreed."));
    assert!(page.contains("<strong>bob</strong>"));
    assert!(page.contains("★"));
    let res = alice
        .post(&format!("/items/{x}/note"), &[("note", &"x".repeat(2001))])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = alice
        .post(&format!("/items/{x}/note"), &[("note", "")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.item(&x).await["note"], Value::Null);
    let res = alice
        .post_raw(&format!("/items/{x}/note"), &[("note", "Hi")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    // As I type, htmx gets a bare 204. A form's line breaks are stored as htmx's.
    let uri = format!("/items/{x}/note");
    let res = alice.post_htmx(&uri, &[("note", "One\nTwo")]).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(alice.item(&x).await["note"], "One\nTwo");
    alice.post(&uri, &[("note", "One\r\nTwo, three")]).await;
    assert_eq!(alice.item(&x).await["note"], "One\nTwo, three");
    // A lost session must not look like a save: app.js trusts only the 204.
    let res = Browser::new(&app).post_htmx(&uri, &[("note", "Hi")]).await;
    assert_ne!(res.status, StatusCode::NO_CONTENT);
    // Nor can someone outside the list write one.
    add_user(&state, "carol", PASSWORD).await;
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    let res = carol.post_htmx(&uri, &[("note", "Hi")]).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    alice.accept_language = Some("fr");
    alice
        .json(Method::PATCH, "/api/v1/me", json!({"language": "fr"}), true)
        .await;
    let page = alice.get(&format!("/items/{x}")).await.body;
    assert!(page.contains("Ma note"));
    assert!(page.contains("Membres"));
    assert!(page.contains(">Ouvrir<"));
    assert!(page.contains("Ajouté par"));
    assert!(page.contains("Plus de Example Blog"));

    // Done on the item page archives it, saves the note typed next to it and comes back to the page, without its expiry.
    let res = alice
        .post(
            &format!("/items/{x}/status"),
            &[
                ("status", "archived"),
                ("reason", "read"),
                ("back", &format!("/items/{x}")),
                ("note", "Typed, then Done."),
            ],
        )
        .await;
    assert_eq!(res.location(), format!("/items/{x}"));
    let page = alice.get(&format!("/items/{x}")).await.body;
    assert!(page.contains("<span>Lu</span>"));
    assert_eq!(alice.item(&x).await["note"], "Typed, then Done.");
    assert!(!page.contains("Expire le"));
    assert!(page.contains(r#"name="status" value="unread""#));
}

#[tokio::test]
async fn welcome_before_the_first_item() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let open = r#"<details class="add" open>"#;

    // A new user is welcomed, and its button opens the add form.
    let home = alice.get("/").await.body;
    assert!(home.contains("Welcome!"));
    assert!(home.contains(r#"href="/?add=true""#));
    assert!(!home.contains(open));
    assert!(alice.get("/?add=true").await.body.contains(open));

    // Once an item was added, the usual empty queue, even after it left the queue.
    let x = id(&alice
        .add_item(&list, json!({"url": "https://example.org/x", "title": "X"}))
        .await
        .json());
    alice
        .json(
            Method::PUT,
            &format!("/api/v1/items/{x}/status"),
            json!({"status": "archived", "reason": "read"}),
            true,
        )
        .await;
    let home = alice.get("/?add=true").await.body;
    assert!(home.contains("Nothing to read yet."));
    assert!(!home.contains("Welcome!"));
    assert!(!home.contains(open));
}

impl Browser {
    /// Creates a list through the API; returns its id.
    async fn create_list(&mut self, list: Value) -> String {
        let res = self.json(Method::POST, "/api/v1/lists", list, true).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        res.json()["id"].as_str().unwrap().to_owned()
    }

    /// Adds `url` to `list` through the API; returns the item's id.
    async fn add_url(&mut self, list: &str, url: &str, title: &str) -> String {
        let res = self
            .add_item(list, json!({"url": url, "title": title}))
            .await;
        res.json()["id"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn lists_are_created_changed_and_deleted() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;

    let res = alice
        .json(
            Method::POST,
            "/api/v1/lists",
            json!({"name": " Papers ", "description": "ML", "ttl_low_days": 2}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let papers = res.json();
    assert_eq!(papers["name"], "Papers");
    assert_eq!(papers["description"], "ML");
    assert_eq!(papers["ttl_low_days"], 2);
    assert_eq!(papers["ttl_high_days"], Value::Null);
    assert_eq!(papers["permission"], "owner");
    let id = papers["id"].as_str().unwrap();
    let uri = format!("/api/v1/lists/{id}");

    // The default list comes first.
    let mine = alice.get("/api/v1/lists").await.json();
    let ids: Vec<&str> = mine
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [reading.as_str(), id]);
    assert_eq!(alice.get(&uri).await.json()["name"], "Papers");

    // Absent fields are kept, null clears.
    let res = alice
        .json(
            Method::PATCH,
            &uri,
            json!({"name": "ML papers", "ttl_high_days": 60, "ttl_low_days": null}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let changed = res.json();
    assert_eq!(changed["name"], "ML papers");
    assert_eq!(changed["description"], "ML");
    assert_eq!(changed["ttl_high_days"], 60);
    assert_eq!(changed["ttl_low_days"], Value::Null);
    let res = alice
        .json(Method::PATCH, &uri, json!({"description": null}), true)
        .await;
    assert_eq!(res.json()["description"], Value::Null);

    for bad in [
        json!({"name": ""}),
        json!({"name": "x".repeat(101)}),
        json!({"name": "x", "description": "x".repeat(5001)}),
        json!({"name": "x", "ttl_normal_days": 0}),
        json!({"name": "x", "ttl_high_days": 3651}),
    ] {
        let res = alice
            .json(Method::POST, "/api/v1/lists", bad.clone(), true)
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        let res = alice.json(Method::PATCH, &uri, bad.clone(), true).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let res = alice
        .json(Method::POST, "/api/v1/lists", json!({"name": "x"}), false)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.json(Method::DELETE, &uri, json!({}), false).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Non-members do not see the list; members below owner cannot change it.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    assert_eq!(bob.get(&uri).await.status, StatusCode::NOT_FOUND);
    let res = bob
        .json(Method::PATCH, &uri, json!({"name": "x"}), true)
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    add_membership(&state, id, "bob", "editor").await;
    let seen = bob.get(&uri).await.json();
    assert_eq!(seen["permission"], "editor");
    let res = bob
        .json(Method::PATCH, &uri, json!({"name": "x"}), true)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = alice.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(alice.get(&uri).await.status, StatusCode::NOT_FOUND);
    assert_eq!(bob.get(&uri).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn list_ttls_apply_to_items_added_afterwards() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let expiry = |item: &Value| {
        let created: jiff::Timestamp = item["created_at"].as_str().unwrap().parse().unwrap();
        let expires: jiff::Timestamp = item["expires_at"].as_str().unwrap().parse().unwrap();
        expires.duration_since(created)
    };

    let before = alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await
        .json();
    assert_eq!(expiry(&before), days(14));
    let uri = format!("/api/v1/lists/{list}");
    alice
        .json(Method::PATCH, &uri, json!({"ttl_normal_days": 3}), true)
        .await;
    let after = alice
        .add_item(&list, json!({"url": "https://example.org/b"}))
        .await
        .json();
    assert_eq!(expiry(&after), days(3));
    // Items already there keep their expiry.
    let item = format!("/api/v1/items/{}", before["id"].as_str().unwrap());
    assert_eq!(expiry(&alice.get(&item).await.json()), days(14));

    alice
        .json(Method::PATCH, &uri, json!({"ttl_normal_days": null}), true)
        .await;
    let again = alice
        .add_item(&list, json!({"url": "https://example.org/c"}))
        .await
        .json();
    assert_eq!(expiry(&again), days(14));
}

#[tokio::test]
async fn deleting_a_list_deletes_its_items_and_statuses() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    let kept = alice
        .add_url(&papers, "https://example.org/k", "Kept")
        .await;
    let gone = alice
        .add_url(&reading, "https://example.org/g", "Gone")
        .await;
    alice.note(&gone, "Gone soon.").await;

    let res = alice
        .json(
            Method::DELETE,
            &format!("/api/v1/lists/{reading}"),
            json!({}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    for query in [
        "SELECT COUNT(*) FROM items WHERE id = ?",
        "SELECT COUNT(*) FROM statuses WHERE item_id = ?",
    ] {
        let left: i64 = sqlx::query_scalar(query)
            .bind(&gone)
            .fetch_one(&state.db)
            .await
            .unwrap();
        assert_eq!(left, 0, "{query}");
    }
    let uri = format!("/api/v1/items/{kept}");
    assert_eq!(alice.get(&uri).await.status, StatusCode::OK);

    // The next list becomes the default: the add form adds to it.
    let home = alice.get("/").await.body;
    assert!(home.contains(&format!(r#"name="list_id" value="{papers}""#)));

    // Without any list, home invites to create one.
    alice.post(&format!("/lists/{papers}/delete"), &[]).await;
    let home = alice.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("You have no lists."));
    assert!(!home.body.contains(r#"action="/items""#));
}

#[tokio::test]
async fn items_move_between_lists() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    let papers = alice
        .create_list(json!({"name": "Papers", "ttl_high_days": 90}))
        .await;
    let id = alice.add_url(&reading, "https://example.org/a", "A").await;
    let item_uri = format!("/api/v1/items/{id}");
    alice
        .json(
            Method::PUT,
            &format!("{item_uri}/status"),
            json!({"status": "archived", "reason": "read"}),
            true,
        )
        .await;
    alice.favourite(&id, true).await;
    alice.note(&id, "Keep.").await;
    let before = alice.get(&item_uri).await.json();
    state.clock.advance(days(1));

    let res = alice
        .json(Method::PATCH, &item_uri, json!({"list_id": papers}), true)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let moved = res.json();
    assert_eq!(moved["list_id"], papers.as_str());
    assert_eq!(moved["reason"], "read");
    for kept in ["created_at", "expires_at", "deadline"] {
        assert_eq!(moved[kept], before[kept], "{kept}");
    }
    assert_ne!(moved["updated_at"], before["updated_at"]);
    assert_eq!(moved["favourite"], true);
    assert_eq!(moved["note"], "Keep.");
    // The target's updated_since sees it.
    let since = before["updated_at"].as_str().unwrap().replace('+', "%2B");
    let res = alice
        .get(&format!(
            "/api/v1/lists/{papers}/items?updated_since={since}"
        ))
        .await;
    assert_eq!(res.json().as_array().unwrap().len(), 1);

    // An importance change in the same request uses the new list's TTLs.
    let res = alice
        .json(
            Method::PATCH,
            &item_uri,
            json!({"list_id": reading, "importance": "high"}),
            true,
        )
        .await;
    let back = res.json();
    let created: jiff::Timestamp = back["created_at"].as_str().unwrap().parse().unwrap();
    let expires: jiff::Timestamp = back["expires_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(expires.duration_since(created), days(30));

    // The target already holds the same canonical URL.
    alice
        .add_url(&papers, "https://example.org/a#frag", "Dup")
        .await;
    let res = alice
        .json(
            Method::PATCH,
            &item_uri,
            json!({"list_id": papers, "title": "New"}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(alice.get(&item_uri).await.json()["title"], "A");

    // Unknown target, or one I cannot write to.
    let res = alice
        .json(Method::PATCH, &item_uri, json!({"list_id": "nope"}), true)
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    add_membership(&state, "shared", "alice", "viewer").await;
    let res = alice
        .json(Method::PATCH, &item_uri, json!({"list_id": "shared"}), true)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(
        alice.get(&item_uri).await.json()["list_id"],
        reading.as_str()
    );

    // The edit page moves too, and shows a refusal.
    let page = alice.get(&format!("/items/{id}/edit")).await.body;
    assert!(page.contains(r#"name="list_id""#));
    assert!(!page.contains(r#"value="shared""#));
    let res = alice
        .post(
            &format!("/items/{id}/edit"),
            &[("list_id", &papers), ("title", "A"), ("importance", "high")],
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert!(res.body.contains("That list already holds this URL."));
    let other = alice.create_list(json!({"name": "Other"})).await;
    let res = alice
        .post(
            &format!("/items/{id}/edit"),
            &[("list_id", &other), ("title", "A"), ("importance", "high")],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.get(&item_uri).await.json()["list_id"], other.as_str());
}

#[tokio::test]
async fn editors_move_an_item_from_its_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    let id = alice.add_url(&reading, "https://example.org/a", "A").await;
    let page = format!("/items/{id}");
    let uri = format!("{page}/move");
    let button = format!(r#"formaction="{uri}""#);
    // Nowhere to move it to.
    assert!(!alice.get(&page).await.body.contains(&button));

    let papers = alice.create_list(json!({"name": "Papers"})).await;
    let full = alice.create_list(json!({"name": "Full"})).await;
    let twin = alice
        .add_url(&full, "https://example.org/a#x", "Twin")
        .await;
    add_membership(&state, "shared", "alice", "viewer").await;
    let mut bob = bob(&app, &state, &reading, "viewer").await;
    bob.note(&id, "Bob's.").await;
    let body = alice.get(&page).await.body;
    assert!(body.contains(&button));
    assert!(body.contains(&format!(r#"<option value="{reading}" selected>"#)));
    assert!(body.contains(&format!(r#"<option value="{papers}">Papers</option>"#)));
    // Not the one I only read.
    assert!(!body.contains(r#"<option value="shared""#));

    // Refused: the page says why, once, and leads to the item in the way. The note is saved.
    let form = [("list_id", full.as_str()), ("note", "Typed.")];
    let res = alice.post(&uri, &form).await;
    assert_eq!(res.location(), page);
    let body = alice.get(&page).await.body;
    assert!(body.contains(&format!(
        r#"<a href="/items/{twin}">Not moved: Full already has this link.</a>"#
    )));
    assert!(!alice.get(&page).await.body.contains("Not moved"));
    let item = alice.item(&id).await;
    assert_eq!(item["list_id"], reading.as_str());
    assert_eq!(item["note"], "Typed.");
    alice.post(&uri, &[("list_id", "shared")]).await;
    let body = alice.get(&page).await.body;
    assert!(body.contains("You cannot add items to that list."));
    alice.post(&uri, &[("list_id", "nope")]).await;
    assert!(alice.get(&page).await.body.contains("No such list."));
    // Its own list changes nothing.
    alice.post(&uri, &[("list_id", &reading)]).await;
    let after = alice.item(&id).await;
    assert_eq!(after["list_id"], reading.as_str());
    assert_eq!(after["updated_at"], item["updated_at"]);

    // A viewer cannot, even to a list of theirs, nor a request without the CSRF token.
    assert!(!bob.get(&page).await.body.contains(&button));
    let bobs = default_list(&state, "bob").await;
    let res = bob.post(&uri, &[("list_id", &bobs)]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post_raw(&uri, &[("list_id", &papers)]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(alice.item(&id).await["list_id"], reading.as_str());

    // Moved: bob, only on the list it left, loses sight of it, and his note is shown to nobody.
    let form = [("list_id", papers.as_str()), ("note", "Typed, then moved.")];
    alice.post(&uri, &form).await;
    let body = alice.get(&page).await.body;
    assert!(body.contains("Moved to Papers."));
    assert!(!body.contains("Bob's.") && !body.contains("Bob&#39;s."));
    let item = alice.item(&id).await;
    assert_eq!(item["list_id"], papers.as_str());
    assert_eq!(item["note"], "Typed, then moved.");
    assert_eq!(bob.get(&page).await.status, StatusCode::NOT_FOUND);
    let res = bob.post(&uri, &[("list_id", &bobs)]).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    // Back where it was, so is his note.
    alice.post(&uri, &[("list_id", &reading)]).await;
    assert_eq!(bob.item(&id).await["note"], "Bob's.");
}

#[tokio::test]
async fn refresh_fills_only_what_is_missing() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let url = "https://example.org/a";
    let id = alice.add_item(&list, json!({ "url": url })).await.json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (page_uri, uri) = (format!("/items/{id}"), format!("/items/{id}/refresh"));
    let api = format!("/api/v1/items/{id}/refresh");
    let before = alice.item(&id).await;

    // The page still cannot be read: said, and nothing changes. The note is saved.
    state.clock.advance(jiff::SignedDuration::from_secs(60));
    let res = alice.post(&uri, &[("note", "Typed.")]).await;
    assert_eq!(res.location(), page_uri);
    let body = alice.get(&page_uri).await.body;
    assert!(body.contains("The page could not be read."));
    let item = alice.item(&id).await;
    assert_eq!(item["note"], "Typed.");
    assert_eq!(item["title"], url);
    assert_eq!(item["updated_at"], before["updated_at"]);

    // Viewers, strangers and requests without the CSRF token are refused.
    let mut bob = bob(&app, &state, &list, "viewer").await;
    assert!(!bob.get(&page_uri).await.body.contains(&uri));
    assert_eq!(bob.post(&uri, &[]).await.status, StatusCode::FORBIDDEN);
    let res = bob.json(Method::POST, &api, json!({}), true).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    add_user(&state, "carol", PASSWORD).await;
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    assert_eq!(carol.post(&uri, &[]).await.status, StatusCode::NOT_FOUND);
    let res = carol.json(Method::POST, &api, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = alice.post_raw(&uri, &[]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.json(Method::POST, &api, json!({}), false).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // The page is back, its image is not. The summary, written by hand, stays.
    let patch = json!({"summary": "Mine"});
    let item_uri = format!("/api/v1/items/{id}");
    alice.json(Method::PATCH, &item_uri, patch, true).await;
    state.fetcher.serve(
        url,
        page(
            r#"<title>Page title</title><meta property="og:description" content="Theirs">
               <meta property="og:image" content="/cover.png">"#,
            300,
        ),
    );
    let res = alice.json(Method::POST, &api, json!({}), true).await;
    assert_eq!(res.status, StatusCode::OK);
    let item = res.json();
    let filled = json!(["title", "source", "read_minutes", "image_url"]);
    assert_eq!(item["filled"], filled);
    assert_eq!(item["failed"], json!(["image"]));
    assert_eq!(item["title"], "Page title");
    assert_eq!(item["source"], "example.org");
    assert_eq!(item["summary"], "Mine");
    assert_eq!(item["read_minutes"], 2);
    assert_eq!(item["thumbnail"], false);
    assert_ne!(item["updated_at"], before["updated_at"]);

    // From htmx: the item as it now is, and what happened, on the page itself.
    state
        .fetcher
        .serve("https://example.org/cover.png", png(40, 40));
    let body = alice.post_htmx(&uri, &[]).await.body;
    assert!(body.contains(&format!("{item_uri}/thumbnail")));
    assert!(body.contains(">Filled in: thumbnail.</p>"));
    assert_eq!(alice.item(&id).await["note"], "Typed.");

    // Nothing is missing: whatever the page now says, nothing changes.
    state.clock.advance(jiff::SignedDuration::from_secs(60));
    let before = alice.item(&id).await;
    state
        .fetcher
        .serve(url, page("<title>Changed</title>", 9000));
    let res = alice.json(Method::POST, &api, json!({}), true).await.json();
    assert_eq!((&res["filled"], &res["failed"]), (&json!([]), &json!([])));
    assert_eq!(alice.item(&id).await, before);
    let body = alice.post_htmx(&uri, &[]).await.body;
    assert!(body.contains("Nothing new to fill in."));
}

#[tokio::test]
async fn refresh_keeps_what_is_filled_in_while_it_reads_the_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let url = "https://example.org/slow";
    let item = alice.add_item(&list, json!({ "url": url })).await.json();
    let id = item["id"].as_str().unwrap().to_owned();
    let mut bob = bob(&app, &state, &list, "editor").await;
    state.fetcher.serve(url, video_page("PT19M"));

    let Fetcher::Stub(pages) = &state.fetcher else {
        unreachable!()
    };
    let slow = pages.lock().await;
    let uri = format!("/items/{id}/refresh");
    let refresh = tokio::spawn(async move { bob.post(&uri, &[("note", "Started")]).await });
    // Bob's note is saved once his request has read the item, before the page.
    while !refresh.is_finished() && !alice.item(&id).await.to_string().contains("Started") {
        tokio::task::yield_now().await;
    }
    let patch = json!({"title": "Hers", "summary": "Hers too", "type": "article"});
    let res = alice
        .json(Method::PATCH, &format!("/api/v1/items/{id}"), patch, true)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    drop(slow);
    assert_eq!(refresh.await.unwrap().status, StatusCode::SEE_OTHER);

    let item = alice.item(&id).await;
    assert_eq!(item["title"], "Hers");
    assert_eq!(item["summary"], "Hers too");
    assert_eq!(item["source"], "example.org");
    // A type chosen meanwhile makes it a page to read, not a video.
    assert_eq!(item["type"], "article");
    assert_eq!(item["read_minutes"], 3);
}

#[tokio::test]
async fn an_editor_removed_while_the_page_is_read_adds_nothing() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "editor").await;

    let Fetcher::Stub(pages) = &state.fetcher else {
        unreachable!()
    };
    let slow = pages.lock().await;
    let uri = format!("/api/v1/lists/{list}/items");
    let new = json!({"url": "https://example.org/slow"});
    let add = tokio::spawn(async move { bob.json(Method::POST, &uri, new, true).await });
    // Time to get to the page, which nothing tells.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!add.is_finished());
    let member = format!("/api/v1/lists/{list}/members/bob");
    let res = alice.json(Method::DELETE, &member, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    drop(slow);
    assert_eq!(add.await.unwrap().status, StatusCode::NOT_FOUND);
    let res = alice.get(&format!("/api/v1/lists/{list}/items")).await;
    assert_eq!(res.json(), json!([]));
}

#[tokio::test]
async fn queue_spans_my_lists_or_one() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    alice
        .add_url(&reading, "https://example.org/r", "In reading")
        .await;

    // With one list, no list select and no list names.
    let home = alice.get("/").await.body;
    assert!(!home.contains("All lists"));
    assert!(!home.contains(r#"<select name="list_id""#));

    let papers = alice.create_list(json!({"name": "Papers"})).await;
    alice
        .add_url(&papers, "https://example.org/p", "In papers")
        .await;
    // Every list I am a member of fills my queue, one I curate included (ADR 0001).
    let curated = alice.create_list(json!({"name": "Curated"})).await;
    alice
        .add_url(&curated, "https://example.org/c", "In curated")
        .await;

    let home = alice.get("/").await.body;
    assert!(home.contains("In reading") && home.contains("In papers"));
    assert!(home.contains("In curated"));
    assert!(home.contains("All lists"));
    assert!(home.contains(r#"class="source">Papers<"#));
    assert!(home.contains(&format!(r#"<option value="{papers}">Papers<"#)));

    let one = alice.get(&format!("/?list={papers}&sort=date")).await.body;
    assert!(one.contains("In papers") && !one.contains("In reading"));
    assert!(!one.contains(r#"class="source">Papers<"#));
    // The search form keeps the list and the sort.
    assert!(one.contains(&format!(r#"<option value="{papers}" selected>"#)));
    assert!(one.contains(r#"<option value="date" selected>"#));
    // The add form picks the list shown first.
    let select = &one[one.find(r#"<select name="list_id">"#).unwrap()..];
    let first = &select[select.find("<option").unwrap()..];
    assert!(first.starts_with(&format!(r#"<option value="{papers}""#)));
    let res = alice
        .post(
            "/items",
            &[
                ("list_id", &papers),
                ("url", "https://example.org/p2"),
                ("title", "Second paper"),
                ("back", &format!("/?list={papers}")),
            ],
        )
        .await;
    assert_eq!(res.location(), format!("/?list={papers}"));
    assert_eq!(
        alice.titles(&papers, "date").await,
        ["Second paper", "In papers"]
    );

    // Another user's list shows nothing and cannot be added to.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let peek = bob.get(&format!("/?list={papers}")).await.body;
    assert!(!peek.contains("In papers"));
    let res = bob
        .post(
            "/items",
            &[("list_id", &papers), ("url", "https://example.org/x")],
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // Browse filters by list.
    let browse = alice.get("/?q=").await.body;
    assert!(browse.contains("In reading") && browse.contains("In curated"));
    let browse = alice.get(&format!("/?list={papers}&q=")).await.body;
    assert!(browse.contains("In papers") && !browse.contains("In reading"));
    assert!(browse.contains(&format!(r#"<option value="{papers}" selected>"#)));
}

#[tokio::test]
async fn list_pages_create_change_and_delete() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;

    let res = alice.post("/lists", &[("name", "")]).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("List names are 1 to 100 characters."));
    let res = alice
        .post("/lists", &[("name", "Papers"), ("description", "ML")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let id = res.location().strip_prefix("/?list=").unwrap().to_owned();
    let page = alice.get("/lists").await.body;
    assert!(page.contains("Reading") && page.contains("Papers"));
    assert!(page.contains(&format!(r#"href="/lists/{id}""#)));

    let uri = format!("/lists/{id}");
    let page = alice.get(&uri).await.body;
    assert!(page.contains(r#"placeholder="30""#));
    assert!(page.contains(r#"name="ttl_high_days""#));
    let res = alice
        .post(
            &uri,
            &[
                ("name", "ML papers"),
                ("description", ""),
                ("ttl_high_days", "60"),
                ("ttl_normal_days", ""),
                ("ttl_low_days", "abc"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains(r#"value="abc""#));
    let res = alice
        .post(&uri, &[("name", "ML papers"), ("ttl_high_days", "60")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let page = alice.get(res.location()).await.body;
    assert!(page.contains("Saved.") && page.contains(r#"value="60""#));
    let list = alice.get(&format!("/api/v1/lists/{id}")).await.json();
    assert_eq!(list["name"], "ML papers");
    assert_eq!(list["description"], Value::Null);
    assert_eq!(list["ttl_high_days"], 60);
    let res = alice.post_raw(&uri, &[("name", "Nope")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Other members see the settings, without changing them.
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    assert_eq!(bob.get(&uri).await.status, StatusCode::NOT_FOUND);
    add_membership(&state, &id, "bob", "editor").await;
    let page = bob.get(&uri).await.body;
    assert!(!page.contains(r#"name="ttl_high_days""#) && !page.contains("Delete this list"));
    assert!(page.contains("60 days") && page.contains("14 days"));
    assert_eq!(
        bob.post(&uri, &[("name", "x")]).await.status,
        StatusCode::FORBIDDEN
    );
    let delete = format!("/lists/{id}/delete");
    assert_eq!(bob.post(&delete, &[]).await.status, StatusCode::FORBIDDEN);

    let res = alice.post(&delete, &[]).await;
    assert_eq!(res.location(), "/lists");
    assert!(!alice.get("/lists").await.body.contains("ML papers"));
    assert_eq!(alice.get(&uri).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_list_description_has_up_to_5000_characters() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let (most, over) = ("é".repeat(5000), "é".repeat(5001));

    let list = alice
        .create_list(json!({"name": "Papers", "description": most}))
        .await;
    let uri = format!("/api/v1/lists/{list}");
    let short = json!({"description": "Short"});
    alice.json(Method::PATCH, &uri, short, true).await;
    let long = json!({"description": most});
    let res = alice.json(Method::PATCH, &uri, long, true).await;
    assert_eq!(res.json()["description"], most);

    let page = format!("/lists/{list}");
    for uri in ["/lists", &page] {
        let res = alice
            .post(uri, &[("name", "Papers"), ("description", &most)])
            .await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{uri}");
        let res = alice
            .post(uri, &[("name", "Papers"), ("description", &over)])
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{uri}");
        assert!(res.body.contains("Descriptions are up to 5000 characters."));
    }
    // A form sends its line breaks as CRLF; each counts as one character, as in the browser.
    let lines = "a\r\n".repeat(2499) + "aa";
    for uri in ["/lists", &page] {
        let res = alice
            .post(uri, &[("name", "Papers"), ("description", &lines)])
            .await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{uri}");
    }
    let kept = &alice.get(&uri).await.json()["description"];
    assert_eq!(*kept, lines.replace('\r', ""));

    let export = |description: &str| {
        json!({"version": 1, "lists": [
            {"id": "x", "name": "Moved", "description": description, "items": []}]})
    };
    let moved = id(&alice.import_export(&export(&most)).await[0]);
    let uri = format!("/api/v1/lists/{moved}");
    assert_eq!(alice.get(&uri).await.json()["description"], most);
    let res = alice.import("", export(&over).to_string()).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_long_list_description_is_folded_for_those_who_read_it() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let (uri, page) = (format!("/api/v1/lists/{list}"), format!("/lists/{list}"));
    let control = "Full description";
    for (description, folded) in [
        ("Small models".to_owned(), false),
        ("x".repeat(500), false),
        ("x".repeat(501), true),
        ("a\nb\nc\nd\ne".to_owned(), false),
        ("a\nb\nc\nd\ne\nf".to_owned(), true),
    ] {
        let change = json!({"description": description});
        alice.json(Method::PATCH, &uri, change, true).await;
        let body = bob.get(&page).await.body;
        assert!(body.contains(&format!(r#"<p class="summary">{description}</p>"#)));
        assert_eq!(body.contains(control), folded, "{description}");
        assert!(!alice.get(&page).await.body.contains(control));
    }
}

#[tokio::test]
async fn owners_give_a_list_an_icon_every_member_sees() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;

    // Through the forms.
    let res = alice
        .post("/lists", &[("name", "Papers"), ("icon", "brain")])
        .await;
    let id = res.location().strip_prefix("/?list=").unwrap().to_owned();
    let (page, uri) = (format!("/lists/{id}"), format!("/api/v1/lists/{id}"));
    assert_eq!(alice.get(&uri).await.json()["icon"], "brain");
    let button = r#"aria-label="Icon, Brain""#;
    assert!(
        alice
            .get(&format!("/lists/{id}"))
            .await
            .body
            .contains(button)
    );
    let body = alice.get(&page).await.body;
    assert!(body.contains(r#"value="brain" aria-label="Brain" checked"#));
    let res = alice
        .post(&page, &[("name", "Papers"), ("icon", "nope")])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("List icons are chosen among"));

    // Through the API: absent is kept, unknown is refused, null clears.
    let res = alice
        .json(Method::PATCH, &uri, json!({"name": "ML"}), true)
        .await;
    assert_eq!(res.json()["icon"], "brain");
    for (method, uri) in [(Method::POST, "/api/v1/lists"), (Method::PATCH, &uri)] {
        for bad in ["nope", "Brain", "\"><script>"] {
            let res = alice
                .json(method.clone(), uri, json!({"name": "x", "icon": bad}), true)
                .await;
            assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        }
    }
    alice
        .json(Method::PATCH, &uri, json!({"icon": "rss"}), true)
        .await;

    // An editor sees it in the sidebar, on Lists and on the list's page, but cannot change it.
    add_user(&state, "bob", PASSWORD).await;
    add_membership(&state, &id, "bob", "editor").await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    for (path, times) in [("/", 2), ("/lists", 3), (page.as_str(), 3)] {
        let body = bob.get(path).await.body;
        // The sidebar is there twice, once in the phone menu; the picker's own do not count.
        let used =
            body.matches(r##"#rss"/>"##).count() - body.matches(r#"aria-label="Feed""#).count();
        assert_eq!(used, times, "{path}");
    }
    let body = bob.get(&page).await.body;
    assert!(!body.contains(r#"name="icon""#));
    let res = bob
        .json(Method::PATCH, &uri, json!({"icon": "star"}), true)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob.post(&page, &[("name", "x"), ("icon", "star")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(bob.get(&uri).await.json()["icon"], "rss");

    let res = alice
        .json(Method::PATCH, &uri, json!({"icon": null}), true)
        .await;
    assert_eq!(res.json()["icon"], Value::Null);
    assert!(!alice.get("/").await.body.contains("list-icons.svg"));

    let doc = alice.get("/api/v1/openapi.json").await.json();
    for schema in ["ListView", "NewList", "ListPatch"] {
        let icon = &doc["components"]["schemas"][schema]["properties"]["icon"];
        assert!(icon["enum"].as_array().unwrap().contains(&json!("brain")));
    }
}

#[tokio::test]
async fn the_logos_cat_sleeps_on_a_pile_that_follows_my_queue() {
    /// The books of the first logo of a page, and whether the cat is there.
    fn logo(body: &str) -> (usize, bool) {
        let logo = body.split(r#"<svg class="logo""#).nth(1).expect("a logo");
        let logo = logo.split("</svg>").next().unwrap();
        (
            logo.matches("#ffb703").count(),
            logo.contains("#6a5ed3") && logo.contains("cat-z"),
        )
    }
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_membership(&state, "L2", "alice", "owner").await;
    assert_eq!(logo(&alice.get("/").await.body), (1, true));

    let mut last = String::new();
    for n in 1..=31 {
        let url = json!({"url": format!("https://example.org/{n}")});
        last = id(&alice.add_item(&list, url.clone()).await.json());
        // A link in two lists counts once.
        if n <= 10 {
            alice.add_item("L2", url).await;
        }
        let expected = [(10, 1), (11, 2), (30, 2), (31, 3)];
        if let Some((_, books)) = expected.iter().find(|(at, _)| *at == n) {
            assert_eq!(logo(&alice.get("/").await.body), (*books, true), "{n}");
        }
    }
    // The whole queue, whatever the page shows.
    for page in ["/?list=L2", "/?q=is:archived", "/settings"] {
        assert_eq!(logo(&alice.get(page).await.body), (3, true), "{page}");
    }
    // About's own logo comes after the sidebar's.
    let about = alice.get("/about").await.body;
    assert_eq!(logo(&about), (3, true));
    assert_eq!(logo(about.split("<main>").nth(1).unwrap()), (1, true));
    for page in ["/login", "/about"] {
        assert_eq!(
            logo(&get(app.clone(), page).await.body),
            (1, true),
            "{page}"
        );
    }

    let back = day(&state, 8);
    alice.post("/settings/break", &[("back_on", &back)]).await;
    assert_eq!(logo(&alice.get("/").await.body), (3, false));
    alice.post("/settings/break/end", &[]).await;
    assert_eq!(logo(&alice.get("/").await.body), (3, true));

    alice.set_status(&last, "read").await;
    assert_eq!(logo(&alice.get("/").await.body), (2, true));
}

#[tokio::test]
async fn sidebar_shows_my_lists_with_unread_counts_and_the_current_page() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    add_membership(&state, "L2", "alice", "owner").await;
    add_user(&state, "bob", PASSWORD).await;
    add_membership(&state, "L3", "bob", "owner").await;
    sqlx::query("UPDATE lists SET name = 'Secret' WHERE id = 'L3'")
        .execute(&state.db)
        .await
        .unwrap();

    alice
        .add_item(&reading, json!({"url": "https://a.example/"}))
        .await;
    let read = alice
        .add_item(&reading, json!({"url": "https://b.example/"}))
        .await
        .json();
    alice.set_status(&id(&read), "read").await;
    alice
        .add_item(
            &reading,
            json!({"url": "https://c.example/", "importance": "low"}),
        )
        .await;
    for url in ["https://d.example/", "https://e.example/"] {
        alice.add_item("L2", json!({"url": url})).await;
    }
    // The low item expires.
    state.clock.advance(days(6));

    let home = alice.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains(&format!(
        r#"<a href="/?list={reading}"><span>Reading</span> <span class="count">1</span></a>"#
    )));
    assert!(
        home.body
            .contains(r#"<a href="/?list=L2"><span>Other</span> <span class="count">2</span></a>"#)
    );
    assert!(!home.body.contains("Secret"));
    for href in ["/?q=is:archived", "/?q=", "/lists", "/tags", "/settings"] {
        assert!(home.body.contains(&format!(r#"href="{href}""#)), "{href}");
    }
    assert!(
        home.body
            .contains(r#"<a href="/" aria-current="page">Unread</a>"#)
    );

    let current =
        |body: &str, href: &str| body.contains(&format!(r#"href="{href}" aria-current="page""#));
    let fav = alice.get("/?q=is:fav").await.body;
    assert!(current(&fav, "/?q=is:fav"));
    assert!(!current(&fav, "/"));
    let list = alice.get("/?list=L2").await.body;
    assert!(current(&list, "/?list=L2"));
    assert!(list.contains(r#"<span class="bar-title">Other</span>"#));
    assert!(current(&alice.get("/tags").await.body, "/tags"));
    assert!(current(&alice.get("/lists/L2").await.body, "/lists"));

    // The shortcuts' help is on every page, its button waiting for app.js.
    let help = r#"popovertarget="shortcuts" hidden"#;
    assert!(home.body.contains(help) && home.body.contains(r#"id="shortcuts""#));
    assert!(!get(app.clone(), "/about").await.body.contains("shortcuts"));

    // htmx partials carry no sidebar; logged-out pages neither.
    let partial = alice
        .post_htmx(
            &format!("/items/{}/favourite", id(&read)),
            &[("favourite", "true")],
        )
        .await;
    assert!(!partial.body.contains("bar-title"));
    assert!(!get(app.clone(), "/about").await.body.contains("bar-title"));
}

#[tokio::test]
async fn tags_page_counts_tags_on_items_in_my_lists() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    assert!(alice.get("/tags").await.body.contains("No tags yet."));
    for (url, tags) in [
        ("https://a.example/", json!(["nlp", "rust"])),
        ("https://b.example/", json!(["nlp"])),
        ("https://c.example/", json!(["two words"])),
    ] {
        alice
            .add_item(&reading, json!({"url": url, "tags": tags}))
            .await;
    }
    let mut bob = bob(&app, &state, "L3", "owner").await;
    bob.add_item(
        "L3",
        json!({"url": "https://d.example/", "tags": ["nlp", "secret"]}),
    )
    .await;

    let api = alice.get("/api/v1/tags").await;
    assert_eq!(api.status, StatusCode::OK);
    assert_eq!(
        api.json(),
        json!([
            {"tag": "nlp", "count": 2},
            {"tag": "rust", "count": 1},
            {"tag": "two words", "count": 1},
        ])
    );
    let page = alice.get("/tags").await.body;
    assert!(page.contains(r#"href="/?q=tag%3Anlp""#));
    assert!(page.contains(r#"href="/?q=tag%3A%22two+words%22""#));
    assert!(!page.contains("secret"));
    assert!(!page.contains("tag-filter") && !page.contains("Most used"));
    // The link finds the item.
    let found = alice.get("/?q=tag%3A%22two+words%22").await.body;
    assert!(found.contains("https://c.example/"));
    assert!(!found.contains("https://a.example/"));
}

#[tokio::test]
async fn many_tags_get_a_filter_and_the_most_used_first() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    let tags: Vec<String> = ('a'..='s').map(|c| format!("{c}-tag")).collect();
    for (url, tags) in [
        ("https://a.example/", json!(tags)),
        ("https://b.example/", json!(["zebra", "éclair"])),
        ("https://c.example/", json!(["zebra"])),
    ] {
        let added = alice
            .add_item(&reading, json!({"url": url, "tags": tags}))
            .await;
        assert_eq!(added.status, StatusCode::CREATED);
    }
    let page = alice.get("/tags").await.body;
    assert!(page.contains(r#"id="tag-filter" hidden"#));
    let (top, all) = page.split_once("All tags").unwrap();
    // On top, only tags on several items; below, all of them under their letter.
    assert!(top.contains("<span>zebra</span>") && !top.contains("<span>a-tag</span>"));
    assert!(all.contains("<h3>E</h3>") && !all.contains("<h3>É</h3>"));
    let at = |tag: &str| all.find(&format!("<span>{tag}</span>")).unwrap();
    assert!(at("e-tag") < at("éclair") && at("éclair") < at("f-tag") && at("f-tag") < at("zebra"));
    assert!(all.contains("2 items") && all.contains("1 item<"));
}

#[tokio::test]
async fn random_opens_an_unread_item_of_mine() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let reading = default_list(&state, "alice").await;
    let unread = alice
        .add_item(&reading, json!({"url": "https://a.example/"}))
        .await
        .json();
    let read = alice
        .add_item(&reading, json!({"url": "https://b.example/"}))
        .await
        .json();
    alice.set_status(&id(&read), "read").await;
    let mut bob = bob(&app, &state, "L3", "owner").await;
    bob.add_item("L3", json!({"url": "https://c.example/"}))
        .await;

    assert!(alice.get("/").await.body.contains(r#"href="/random""#));
    for _ in 0..10 {
        let res = alice.get("/random").await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        assert_eq!(res.location(), format!("/items/{}", id(&unread)));
    }
    assert_eq!(alice.get("/random?list=L3").await.location(), "/?list=L3");

    alice.set_status(&id(&unread), "read").await;
    assert_eq!(alice.get("/random").await.location(), "/");
    assert!(!alice.get("/").await.body.contains(r#"href="/random""#));
}

#[tokio::test]
async fn search_filters_are_marked_when_picked() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    add_membership(&state, "L2", "alice", "owner").await;

    let plain = r#"class="icon-button search-options""#;
    let marked = r#"class="icon-button search-options active""#;
    assert!(alice.get("/").await.body.contains(plain));
    let list = alice.get("/?list=L2").await.body;
    assert!(list.contains(plain));
    assert!(alice.get("/?list=L2&sort=date").await.body.contains(marked));

    // The queue of one list is named after it; another search in it keeps its own name.
    assert!(list.contains("<h1>Other</h1>") && list.contains("<title>Other · "));
    let fav = alice.get("/?q=is:fav&list=L2").await.body;
    assert!(fav.contains("<h1>Favourites</h1>"));
    // One list picked: a way to its page.
    let settings = r#"href="/lists/L2" aria-label="List settings""#;
    assert!(list.contains(settings) && fav.contains(settings));
    assert!(!alice.get("/").await.body.contains("List settings"));
    // Not mine: not named.
    let unknown = alice.get("/?list=L9").await.body;
    assert!(unknown.contains("<h1>Unread</h1>"));

    // app.js submits the form when a select marked for it changes.
    for select in ["list", "sort"] {
        assert!(list.contains(&format!(r#"<select name="{select}" data-submit>"#)));
    }
    assert!(list.contains("/assets/app.js?v="));
    let js = alice.get("/assets/app.js").await;
    assert_eq!(js.status, StatusCode::OK);
    assert!(alice.get("/?q=is:fav&sort=date").await.body.contains(plain));
    assert!(
        alice
            .get("/?q=is:fav&sort=score")
            .await
            .body
            .contains(marked)
    );
}

// Sharing

impl Browser {
    async fn add_member(&mut self, list: &str, name: &str, permission: &str) -> Res {
        let uri = format!("/api/v1/lists/{list}/members");
        let body = json!({"email": mail(name), "permission": permission});
        self.json(Method::POST, &uri, body, true).await
    }

    async fn set_permission(&mut self, list: &str, name: &str, permission: &str) -> Res {
        let user_id = self.member_id(list, name).await;
        let uri = format!("/api/v1/lists/{list}/members/{user_id}");
        let body = json!({ "permission": permission });
        self.json(Method::PATCH, &uri, body, true).await
    }

    async fn remove_member(&mut self, list: &str, name: &str) -> Res {
        let user_id = self.member_id(list, name).await;
        let uri = format!("/api/v1/lists/{list}/members/{user_id}");
        self.json(Method::DELETE, &uri, json!({}), true).await
    }

    /// The id of the member named `name`, or `name` if there is none.
    async fn member_id(&mut self, list: &str, name: &str) -> String {
        let res = self.get(&format!("/api/v1/lists/{list}/members")).await;
        let members: Vec<Value> = serde_json::from_str(&res.body).unwrap_or_default();
        members
            .iter()
            .find(|m| m["display_name"] == name)
            .map_or(name, |m| m["user_id"].as_str().unwrap())
            .to_owned()
    }

    async fn members(&mut self, list: &str) -> Vec<(String, String)> {
        let res = self.get(&format!("/api/v1/lists/{list}/members")).await;
        assert_eq!(res.status, StatusCode::OK);
        res.json()
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                let s = |k: &str| m[k].as_str().unwrap().to_owned();
                (s("display_name"), s("permission"))
            })
            .collect()
    }
}

fn pairs(members: &[(&str, &str)]) -> Vec<(String, String)> {
    members
        .iter()
        .map(|(u, p)| (u.to_string(), p.to_string()))
        .collect()
}

#[tokio::test]
async fn owners_manage_members() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_user(&state, "bob", PASSWORD).await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;

    let res = alice.add_member(&list, "nobody", "viewer").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.json()["error"], "No user has that email.");
    // Usernames match without case; the permission defaults to viewer.
    let uri = format!("/api/v1/lists/{list}/members");
    let res = alice
        .json(
            Method::POST,
            &uri,
            json!({"email": " BOB@Mail.Test "}),
            true,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(res.json()["display_name"], "bob");
    assert_eq!(res.json()["permission"], "viewer");
    assert_eq!(
        alice.add_member(&list, "bob", "editor").await.status,
        StatusCode::CONFLICT
    );
    let want = pairs(&[("alice", "owner"), ("bob", "viewer")]);
    assert_eq!(alice.members(&list).await, want);
    // Every member sees the members.
    assert_eq!(bob.members(&list).await, want);

    assert_eq!(
        alice.set_permission(&list, "carol", "editor").await.status,
        StatusCode::NOT_FOUND
    );
    let res = alice.set_permission(&list, "bob", "editor").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["permission"], "editor");

    // A list keeps at least one owner.
    let res = alice.set_permission(&list, "alice", "editor").await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(
        res.json()["error"],
        "A list keeps at least one owner: make someone else owner first."
    );
    assert_eq!(
        alice.remove_member(&list, "alice").await.status,
        StatusCode::CONFLICT
    );
    // With two owners, one can leave; then the other is the last.
    alice.set_permission(&list, "bob", "owner").await;
    assert_eq!(
        alice.remove_member(&list, "alice").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        alice.get(&format!("/api/v1/lists/{list}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(bob.members(&list).await, pairs(&[("bob", "owner")]));
    assert_eq!(
        bob.set_permission(&list, "bob", "viewer").await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        bob.remove_member(&list, "bob").await.status,
        StatusCode::CONFLICT
    );

    // An owner removes others; a member who is not an owner can only leave.
    bob.add_member(&list, "alice", "editor").await;
    add_user(&state, "carol", PASSWORD).await;
    bob.add_member(&list, "carol", "viewer").await;
    assert_eq!(
        alice.remove_member(&list, "carol").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bob.remove_member(&list, "carol").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        alice.remove_member(&list, "alice").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(bob.members(&list).await, pairs(&[("bob", "owner")]));
}

#[tokio::test]
async fn leaving_deletes_only_my_states() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let a = id(&alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await
        .json());
    for who in [&mut alice, &mut bob] {
        who.set_status(&a, "read").await;
        who.favourite(&a, true).await;
        who.note(&a, "Note.").await;
    }

    assert_eq!(
        bob.remove_member(&list, "bob").await.status,
        StatusCode::NO_CONTENT
    );
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM statuses WHERE user_id = 'bob'")
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
    let item = alice.item(&a).await;
    assert_eq!(item["reason"], "read");
    assert_eq!(item["note"], "Note.");
    assert_eq!(states(&item).len(), 1);

    // Coming back starts afresh.
    alice.add_member(&list, "bob", "viewer").await;
    let item = bob.item(&a).await;
    assert_eq!(item["status"], "unread");
    assert_eq!(item["favourite"], false);
    assert_eq!(item["note"], Value::Null);
}

#[tokio::test]
async fn a_late_member_sees_only_live_items_unread() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let low = |url: &str| json!({"url": url, "importance": "low"});
    let old = id(&alice
        .add_item(&list, low("https://example.org/old"))
        .await
        .json());
    state.clock.advance(days(4));
    let fresh = id(&alice
        .add_item(&list, low("https://example.org/new"))
        .await
        .json());
    state.clock.advance(days(2));

    let mut bob = bob(&app, &state, &list, "viewer").await;
    let item = bob.item(&old).await;
    assert_eq!(item["status"], "archived");
    assert_eq!(item["reason"], "expired");
    assert_eq!(bob.item(&fresh).await["status"], "unread");
    assert_eq!(bob.titles(&list, "").await.len(), 1);
    // A viewer is not offered Edit and Delete on the item page; an owner is.
    let page = format!("/items/{fresh}");
    let edit = format!(r#"href="/items/{fresh}/edit""#);
    let delete = format!(r#"action="/items/{fresh}/delete""#);
    let seen = bob.get(&page).await.body;
    assert!(!seen.contains(&edit) && !seen.contains(&delete));
    let seen = alice.get(&page).await.body;
    assert!(seen.contains(&edit) && seen.contains(&delete));
    // Add an item is greyed where a viewer cannot add, and works on their own list.
    let off = r#"<button class="add-off" type="button" disabled>"#;
    assert!(bob.get(&format!("/?list={list}")).await.body.contains(off));
    let mine = bob.create_list(json!({"name": "Mine"})).await;
    let home = bob.get(&format!("/?list={mine}")).await.body;
    assert!(!home.contains(off) && home.contains(r#"<details class="add""#));
    assert!(
        !alice
            .get(&format!("/?list={list}"))
            .await
            .body
            .contains(off)
    );
}

#[tokio::test]
async fn an_added_member_is_alerted_once() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_user(&state, "bob", PASSWORD).await;
    sqlx::query("UPDATE users SET language = 'fr' WHERE display_name = 'bob'")
        .execute(&state.db)
        .await
        .unwrap();
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;

    // Creating a list alerts nobody.
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    assert!(!alice.get("/").await.body.contains(r#"class="alerts""#));

    // Added from the list page, in the new member's language, linking to the list.
    let res = alice
        .post(
            &format!("/lists/{list}/members"),
            &[("email", "bob@mail.test"), ("permission", "editor")],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), format!("/lists/{list}/members"));
    let alert = format!(r#"<p><a href="/lists/{list}">alice vous a ajouté à Reading.</a></p>"#);
    // Neither an htmx request nor a POST uses it up.
    let req = Request::get("/").header("hx-request", "true");
    assert!(!bob.send(req, Body::empty()).await.body.contains(&alert));
    let item = alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await
        .json();
    bob.post(
        &format!("/items/{}/favourite", id(&item)),
        &[("favourite", "true")],
    )
    .await;
    assert!(bob.get("/tags").await.body.contains(&alert));
    assert!(!bob.get("/tags").await.body.contains(&alert));

    // Removed, or the list deleted, before the next visit: no alert.
    alice.add_member(&papers, "bob", "viewer").await;
    alice.remove_member(&papers, "bob").await;
    let other = alice.create_list(json!({"name": "Other"})).await;
    alice.add_member(&other, "bob", "viewer").await;
    alice.post(&format!("/lists/{other}/delete"), &[]).await;
    assert!(!bob.get("/").await.body.contains(r#"class="alerts""#));
}

#[tokio::test]
async fn list_page_manages_members() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    add_user(&state, "bob", PASSWORD).await;
    let page = format!("/lists/{list}/members");
    let me = alice.member_id(&list, "alice").await;

    let res = alice.post(&page, &[("email", "nobody@mail.test")]).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("No user has that email."));
    alice.post(&page, &[("email", "bob@mail.test")]).await;
    let body = alice.get(&page).await.body;
    // The last owner has no controls on their own row; others do.
    assert!(!body.contains(&format!(r#"action="{page}/{me}/remove""#)));
    assert!(body.contains(&format!(r#"action="{page}/bob""#)));
    assert!(body.contains(r#"<option value="viewer" selected>Viewer</option>"#));

    let res = alice
        .post(&format!("{page}/bob"), &[("permission", "owner")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let res = alice
        .post(&format!("{page}/{me}"), &[("permission", "nope")])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    // Two owners: alice can leave, and lands on her lists.
    let body = alice.get(&page).await.body;
    assert!(body.contains(&format!(r#"action="{page}/{me}/remove""#)));
    assert!(body.contains(">Leave</button>"));
    let res = alice.post(&format!("{page}/{me}/remove"), &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/lists");
    assert_eq!(alice.get(&page).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn emails_show_to_list_owners_only() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    for name in ["bob", "carol"] {
        add_user(&state, name, PASSWORD).await;
        alice.add_member(&list, name, "editor").await;
    }
    let item = alice
        .add_url(&list, "https://example.org/a", "Shared")
        .await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let secret = bob.new_token(json!({"name": "agent"})).await;

    let pages = [
        format!("/api/v1/lists/{list}/members"),
        format!("/lists/{list}/members"),
        format!("/items/{item}"),
        format!("/api/v1/items/{item}"),
        format!("/api/v1/lists/{list}/items?include=states"),
        format!("/?list={list}"),
        "/api/v1/export".into(),
    ];
    for uri in &pages[..2] {
        assert!(
            alice.get(uri).await.body.contains("carol@mail.test"),
            "{uri}"
        );
    }
    for uri in &pages {
        let res = bob.get(uri).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        for other in ["alice@", "carol@"] {
            assert!(!res.body.contains(other), "{uri}: {}", res.body);
        }
        let res = bearer(&app, Method::GET, uri, &secret, None).await;
        for other in ["alice@", "carol@"] {
            assert!(!res.body.contains(other), "{uri}: {}", res.body);
        }
    }

    // Two people can have the same name; the id tells them apart.
    alice
        .create_user(json!({"email": "bob@other.test", "password": PASSWORD}))
        .await;
    alice.add_member(&list, "bob@other.test", "viewer").await;
    let members = alice.get(&pages[0]).await.json();
    let bobs = members.as_array().unwrap().iter();
    assert_eq!(bobs.filter(|m| m["display_name"] == "bob").count(), 2);
}

/// Sends one MCP request to `/mcp`, under a public host name as behind a proxy.
async fn rpc(app: &Router, token: &str, method: &str, params: Value) -> Res {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let req = Request::post("/mcp")
        .header(header::HOST, "read.example.com")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(body.to_string()))
        .unwrap();
    send(app.clone(), req).await
}

/// Calls an MCP tool: its JSON result, or the text of its error.
async fn tool(app: &Router, token: &str, name: &str, args: Value) -> Result<Value, String> {
    let params = json!({"name": name, "arguments": args});
    let res = rpc(app, token, "tools/call", params).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let result = &res.json()["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{}", res.body));
    if result["isError"] == true {
        return Err(text.to_owned());
    }
    Ok(serde_json::from_str(text).unwrap())
}

#[tokio::test]
async fn mcp_needs_a_live_token() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    // Even before the first account exists: never a redirect.
    let res = send(
        app.clone(),
        Request::post("/mcp").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let mut alice = setup(&app).await;
    let res = alice.json(Method::POST, "/mcp", json!({}), true).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "sessions do not work");
    let res = rpc(&app, "tsk_nope", "tools/list", json!({})).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let secret = alice.new_token(json!({"name": "agent"})).await;
    let res = rpc(&app, &secret, "tools/list", json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let id = alice.get("/api/v1/tokens").await.json()[0]["id"].clone();
    let uri = format!("/api/v1/tokens/{}", id.as_str().unwrap());
    alice.json(Method::DELETE, &uri, json!({}), true).await;
    let res = rpc(&app, &secret, "tools/list", json!({})).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mcp_describes_its_six_tools() {
    let app = app().await;
    let secret = setup(&app).await.new_token(json!({"name": "agent"})).await;
    let params = json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": {"name": "test", "version": "1"},
    });
    let res = rpc(&app, &secret, "initialize", params).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let result = &res.json()["result"];
    assert_eq!(result["serverInfo"]["name"], "delire");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));

    let res = rpc(&app, &secret, "tools/list", json!({})).await.json();
    let tools = res["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "add_item",
            "get_item",
            "list_items",
            "list_lists",
            "set_note",
            "update_item"
        ]
    );
    let add = tools.iter().find(|t| t["name"] == "add_item").unwrap();
    assert_eq!(add["inputSchema"]["required"], json!(["list_id", "url"]));
    for field in ["title", "type", "importance", "why", "tags"] {
        assert!(
            add["inputSchema"]["properties"][field].is_object(),
            "{field}: {add}"
        );
    }
    assert!(
        add["description"]
            .as_str()
            .unwrap()
            .contains("Do not retry")
    );
}

#[tokio::test]
async fn mcp_tools_curate_a_shared_list() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    add_user(&state, "scout", PASSWORD).await;
    let mut scout = Browser::new(&app);
    scout.login("scout", PASSWORD).await;
    let token = scout.new_token(json!({"name": "agent"})).await;

    let list = default_list(&state, "alice").await;
    let uri = format!("/api/v1/lists/{list}");
    let brief = json!({"description": "Small models, no hype"});
    let res = alice.json(Method::PATCH, &uri, brief, true).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let until = day(&state, 2);
    alice.focus(&list, "Prefer papers with code", &until).await;

    // Not a member yet, then a viewer, then an editor.
    let add = json!({
        "list_id": list, "url": "https://example.com/a", "title": "Small & good",
        "type": "post", "importance": "low", "tags": ["nlp"],
    });
    let err = tool(&app, &token, "add_item", add.clone())
        .await
        .unwrap_err();
    assert!(err.starts_with("404"), "{err}");
    add_membership(&state, &list, "scout", "viewer").await;
    let err = tool(&app, &token, "add_item", add.clone())
        .await
        .unwrap_err();
    assert!(err.starts_with("403"), "{err}");
    sqlx::query("UPDATE memberships SET permission = 'editor' WHERE user_id = 'scout'")
        .execute(&state.db)
        .await
        .unwrap();

    let lists = tool(&app, &token, "list_lists", json!({})).await.unwrap();
    let shared = lists
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == list.as_str())
        .unwrap();
    assert_eq!(shared["description"], "Small models, no hype");
    assert_eq!(shared["focuses"][0]["text"], "Prefer papers with code");
    assert_eq!(shared["permission"], "editor");

    let added = tool(&app, &token, "add_item", add.clone()).await.unwrap();
    assert_eq!(added["created"], true);
    assert_eq!(added["item"]["type"], "post");
    assert_eq!(added["item"]["added_by"], "scout");
    let id = added["item"]["id"].as_str().unwrap().to_owned();
    let again = tool(&app, &token, "add_item", add).await.unwrap();
    assert_eq!(again["created"], false);
    assert_eq!(again["item"]["id"], id.as_str());
    assert!(again["item"]["states"].is_array());

    let args = json!({"item_id": id, "read_minutes": 9});
    tool(&app, &token, "update_item", args).await.unwrap();
    let args = json!({"item_id": id, "importance": "high"});
    let updated = tool(&app, &token, "update_item", args).await.unwrap();
    assert_eq!(updated["importance"], "high");
    assert_eq!(updated["title"], "Small & good", "absent fields are kept");
    assert_eq!(updated["read_minutes"], 9, "absent fields are kept");

    let args = json!({"list_id": list, "q": "tag:nlp \"small & good\""});
    let found = tool(&app, &token, "list_items", args).await.unwrap();
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert!(found["items"][0]["states"].is_null());
    let args = json!({"list_id": list, "q": "tag:other"});
    let found = tool(&app, &token, "list_items", args).await.unwrap();
    assert_eq!(found["items"], json!([]));
    for (q, n) in [("fits:9", 1), ("fits:8", 0), ("length:<9", 0)] {
        let args = json!({"list_id": list, "q": q});
        let found = tool(&app, &token, "list_items", args).await.unwrap();
        assert_eq!(found["items"].as_array().unwrap().len(), n, "{q}");
    }
    let args = json!({"list_id": list, "q": "is:nope"});
    let err = tool(&app, &token, "list_items", args).await.unwrap_err();
    assert!(err.starts_with("422") && err.contains("is:nope"), "{err}");

    let item = tool(&app, &token, "get_item", json!({"item_id": id}))
        .await
        .unwrap();
    assert_eq!(item["states"].as_array().unwrap().len(), 2);
    for bad in ["../tokens", "", "01"] {
        let err = tool(&app, &token, "get_item", json!({"item_id": bad})).await;
        assert!(err.unwrap_err().starts_with("not an id"));
    }
}

#[tokio::test]
async fn mcp_sets_and_clears_your_own_note() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let item = json!({"url": "https://example.com/a", "title": "A"});
    let id = id(&alice.add_item(&list, item).await.json());
    let uri = format!("/api/v1/items/{id}/note");
    let note = json!({"note": "Mine"});
    alice.json(Method::PUT, &uri, note, true).await;

    // A viewer may annotate.
    add_user(&state, "scout", PASSWORD).await;
    add_membership(&state, &list, "scout", "viewer").await;
    let mut scout = Browser::new(&app);
    scout.login("scout", PASSWORD).await;
    let token = scout.new_token(json!({"name": "agent"})).await;
    for (note, seen) in [
        ("First", json!("First")),
        ("Second", json!("Second")),
        ("", Value::Null),
    ] {
        let args = json!({"item_id": id, "note": note});
        let item = tool(&app, &token, "set_note", args).await.unwrap();
        assert_eq!(item["note"], seen);
        let args = json!({"item_id": id});
        let item = tool(&app, &token, "get_item", args).await.unwrap();
        let states = item["states"].as_array().unwrap();
        let of = |user: &str| &states.iter().find(|s| s["name"] == user).unwrap()["note"];
        assert_eq!(*of("scout"), seen);
        assert_eq!(*of("alice"), "Mine");
    }
}

#[tokio::test]
async fn mcp_as_of_is_the_next_updated_since() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let token = alice.new_token(json!({"name": "agent"})).await;
    let list = default_list(&state, "alice").await;
    let item = json!({"url": "https://example.com/a", "title": "A"});
    let id = alice.add_item(&list, item).await.json()["id"].clone();
    state.clock.advance(days(1));

    let args = json!({"list_id": list});
    let seen = tool(&app, &token, "list_items", args).await.unwrap();
    let since = json!({
        "list_id": list, "updated_since": seen["as_of"], "include_states": true,
    });
    let changed = tool(&app, &token, "list_items", since.clone())
        .await
        .unwrap();
    assert_eq!(changed["items"], json!([]));

    // Within the same second as the first call: still not missed.
    let uri = format!("/api/v1/items/{}/note", id.as_str().unwrap());
    let note = json!({"note": "more like this"});
    alice.json(Method::PUT, &uri, note, true).await;
    let changed = tool(&app, &token, "list_items", since).await.unwrap();
    assert_eq!(changed["items"][0]["states"][0]["note"], "more like this");
}

#[tokio::test]
async fn mcp_reads_do_not_use_the_write_limit() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let token = alice.new_token(json!({"name": "agent"})).await;
    for _ in 0..65 {
        tool(&app, &token, "list_lists", json!({})).await.unwrap();
    }
    let list = default_list(&state, "alice").await;
    let add = json!({"list_id": list, "url": "https://example.com/a", "title": "A"});
    for _ in 0..60 {
        tool(&app, &token, "add_item", add.clone()).await.unwrap();
    }
    let err = tool(&app, &token, "add_item", add).await.unwrap_err();
    assert!(err.starts_with("429"), "{err}");
}

impl Browser {
    /// Creates a user as an admin, through the API; returns their id.
    async fn create_user(&mut self, user: Value) -> String {
        let res = self
            .json(Method::POST, "/api/v1/admin/users", user, true)
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        id(&res.json())
    }

    async fn patch_user(&mut self, id: &str, patch: Value) -> Res {
        let uri = format!("/api/v1/admin/users/{id}");
        self.json(Method::PATCH, &uri, patch, true).await
    }

    async fn delete_user(&mut self, id: &str) -> Res {
        let uri = format!("/api/v1/admin/users/{id}");
        self.json(Method::DELETE, &uri, json!(null), true).await
    }

    /// The user named `name`, as the admin API shows them.
    async fn admin_view(&mut self, name: &str) -> Value {
        let users = self.get("/api/v1/admin/users").await.json();
        let found = users.as_array().unwrap().iter();
        found
            .into_iter()
            .find(|u| u["display_name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    }

    async fn patch_settings(&mut self, patch: Value) -> Res {
        self.json(Method::PATCH, "/api/v1/admin/settings", patch, true)
            .await
    }
}

#[tokio::test]
async fn administration_is_for_admins_in_a_browser() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let bob_id = alice
        .create_user(json!({"email": "bob@mail.test", "password": PASSWORD}))
        .await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let user_page = format!("/admin/users/{bob_id}");
    for uri in [
        "/admin",
        "/admin/users",
        &user_page,
        "/api/v1/admin/users",
        "/api/v1/admin/sessions",
        "/api/v1/admin/settings",
    ] {
        let res = alice.get(uri).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        assert!(!res.body.contains(" style="), "{uri}");
        assert_eq!(bob.get(uri).await.status, StatusCode::FORBIDDEN, "{uri}");
        let anonymous = get(app.clone(), uri).await.status;
        let expected = if uri.starts_with("/api/") {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::SEE_OTHER
        };
        assert_eq!(anonymous, expected, "{uri}");
    }
    let res = bob.patch_user(&bob_id, json!({"role": "admin"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = bob.delete_user(&bob_id).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // An admin's own token reaches none of it, and writes need the CSRF token.
    let token = alice
        .json(
            Method::POST,
            "/api/v1/tokens",
            json!({"name": "agent"}),
            true,
        )
        .await
        .json();
    let secret = token["secret"].as_str().unwrap();
    let res = bearer(&app, Method::GET, "/api/v1/admin/users", secret, None).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let uri = format!("/api/v1/admin/users/{bob_id}");
    let res = alice.json(Method::DELETE, &uri, json!(null), false).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice
        .post_raw(&format!("{user_page}/delete"), &[("csrf", "no")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Only admins have the menu entry, and lists stay private to their members.
    assert!(alice.get("/").await.body.contains(r#"href="/admin""#));
    assert!(!bob.get("/").await.body.contains(r#"href="/admin""#));
    let list = default_list(&state, "bob").await;
    for uri in [
        format!("/lists/{list}"),
        format!("/lists/{list}/members"),
        format!("/lists/{list}/sources"),
        format!("/lists/{list}/feed"),
        format!("/api/v1/lists/{list}"),
        format!("/api/v1/lists/{list}/items"),
    ] {
        assert_eq!(alice.get(&uri).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn admins_create_users() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    // An agent: no password, active once its token is used.
    let scout = alice.create_user(json!({"email": "scout@mail.test"})).await;
    let view = alice.admin_view("scout").await;
    assert_eq!(view["role"], "user");
    assert_eq!(view["has_password"], false);
    assert_eq!(view["last_active_at"], Value::Null);
    let res = Browser::new(&app).login("scout", "").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let now = state.clock.now();
    let token = delire::tokens::create(&state.db, &scout, "t", None, now).await;
    let secret = token.unwrap().unwrap().secret;
    bearer(&app, Method::GET, "/api/v1/lists", &secret, None).await;
    let view = alice.admin_view("scout").await;
    assert_eq!(view["last_active_at"], now.to_string());

    for (user, status) in [
        (json!({"email": "SCOUT@mail.test"}), StatusCode::CONFLICT),
        (
            json!({"email": "a b@mail.test"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"email": "carol@mail.test", "password": "short"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let res = alice
            .json(Method::POST, "/api/v1/admin/users", user, true)
            .await;
        assert_eq!(res.status, status, "{}", res.body);
    }

    // The same from the page, where a blank password is none.
    let form = [
        ("email", "dan@mail.test"),
        ("password", ""),
        ("role", "admin"),
    ];
    let res = alice.post("/admin/users", &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let view = alice.admin_view("dan").await;
    assert_eq!(view["role"], "admin");
    assert_eq!(view["has_password"], false);
    assert_eq!(res.location(), format!("/admin/users/{}", id(&view)));
    let res = alice.post("/admin/users", &form).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert!(res.body.contains("already has that email"));
}

#[tokio::test]
async fn disabling_stops_sessions_and_tokens() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let bob_id = alice
        .create_user(json!({"email": "bob@mail.test", "password": PASSWORD}))
        .await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let token = delire::tokens::create(&state.db, &bob_id, "t", None, state.clock.now()).await;
    let secret = token.unwrap().unwrap().secret;

    let uri = format!("/admin/users/{bob_id}");
    let res = alice.post(&uri, &[("disabled", "true")]).await;
    assert_eq!(res.location(), format!("{uri}?saved"));
    assert_eq!(bob.get("/").await.location(), "/login");
    let res = bearer(&app, Method::GET, "/api/v1/lists", &secret, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(alice.admin_view("bob").await["disabled_at"].is_string());

    // Re-enabled: the token works again, the old session does not.
    alice.post(&uri, &[("disabled", "false")]).await;
    let res = bearer(&app, Method::GET, "/api/v1/lists", &secret, None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(bob.get("/").await.location(), "/login");
    let res = bob.login("bob", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_last_active_admin_stays() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let me = id(&alice.get("/api/v1/me").await.json());
    let bob = alice.create_user(json!({"email": "bob@mail.test"})).await;
    let demote = json!({"role": "user"});
    let disable = json!({"disabled": true});

    // A disabled admin does not count.
    alice.patch_user(&bob, json!({"role": "admin"})).await;
    alice.patch_user(&bob, disable.clone()).await;
    for patch in [&demote, &disable] {
        let res = alice.patch_user(&me, patch.clone()).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
    }
    assert_eq!(alice.delete_user(&me).await.status, StatusCode::CONFLICT);
    let uri = format!("/admin/users/{me}");
    let res = alice.post(&uri, &[("role", "user")]).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert!(res.body.contains("only active admin"));
    let res = alice.patch_user(&me, json!({"role": "admin"})).await;
    assert_eq!(res.status, StatusCode::OK);

    // With another active admin, I can step down.
    alice.patch_user(&bob, json!({"disabled": false})).await;
    let res = alice.post(&uri, &[("role", "user")]).await;
    assert_eq!(res.location(), "/");
    assert_eq!(alice.get("/admin").await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn unknown_users_are_not_found() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let res = alice.patch_user("nobody", json!({"disabled": true})).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = alice.patch_user("nobody", json!({"role": "admin"})).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = alice.delete_user("nobody").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = alice.get("/admin/users/nobody").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn deleting_a_user_hands_over_shared_lists() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let bob_id = alice
        .create_user(json!({"email": "bob@mail.test", "password": PASSWORD}))
        .await;
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    let private = default_list(&state, "bob").await;
    bob.add_item(&private, json!({"url": "https://example.org/private"}))
        .await;

    // Shared with, in the order they joined: a viewer, a disabled editor, two editors.
    let shared = bob.create_list(json!({"name": "Papers"})).await;
    for (name, permission) in [
        ("viewer", "viewer"),
        ("gone", "editor"),
        ("carol", "editor"),
        ("dan", "editor"),
    ] {
        state.clock.advance(jiff::SignedDuration::from_secs(1));
        let new = alice
            .create_user(json!({"email": mail(name), "password": PASSWORD}))
            .await;
        bob.add_member(&shared, name, permission).await;
        if name == "gone" {
            alice.patch_user(&new, json!({"disabled": true})).await;
        }
    }
    // One bob co-owns: its other owner keeps it.
    let owned = alice.create_list(json!({"name": "Ours"})).await;
    alice.add_member(&owned, "bob", "owner").await;
    let item = bob
        .add_item(
            &shared,
            json!({"url": "https://example.org/a", "why": "Good."}),
        )
        .await
        .json();
    bob.set_status(&id(&item), "read").await;

    let view = alice.admin_view("bob").await;
    assert_eq!(view["lists"], 3);
    assert_eq!(view["items"], 2);
    assert_eq!(view["lists_deleted"], 1);
    assert_eq!(view["lists_handed_over"], 1);
    let page = format!("/admin/users/{bob_id}");
    let body = alice.get(&page).await.body;
    assert!(body.contains("1 list that nobody else is on will be deleted"));
    assert!(body.contains("1 shared list that they alone own will pass"));
    assert!(!body.contains("Papers"));

    let res = alice.post(&format!("{page}/delete"), &[]).await;
    assert_eq!(res.location(), "/admin/users");
    assert_eq!(alice.admin_view("bob").await, Value::Null);
    assert_eq!(bob.get("/").await.location(), "/login");
    let lists: Vec<String> = sqlx::query_scalar("SELECT id FROM lists")
        .fetch_all(&state.db)
        .await
        .unwrap();
    assert!(!lists.contains(&private) && lists.contains(&shared) && lists.contains(&owned));

    // The first active editor owns the list, and is told so.
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    let home = carol.get("/").await.body;
    assert!(home.contains("You now own Papers"), "{home}");
    let uri = format!("/api/v1/lists/{shared}/members");
    let members = carol.get(&uri).await.json();
    let owners: Vec<_> = members
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["permission"] == "owner")
        .map(|m| m["display_name"].as_str().unwrap())
        .collect();
    assert_eq!(owners, ["carol"]);
    // Bob's item stays, without him.
    let page = carol.get(&format!("/items/{}", id(&item))).await.body;
    assert!(page.contains("Why, by a deleted user"));
    assert_eq!(carol.item(&id(&item)).await["added_by"], Value::Null);
}

#[tokio::test]
async fn admins_see_and_revoke_any_session() {
    let app = app().await;
    let mut alice = setup(&app).await;
    alice
        .create_user(json!({"email": "bob@mail.test", "password": PASSWORD}))
        .await;
    let mut bob = Browser::new(&app);
    let mut phone = Browser::new(&app);
    bob.login("bob", PASSWORD).await;
    phone.login("bob", PASSWORD).await;
    let sessions = alice.get("/api/v1/admin/sessions").await.json();
    let of_bob: Vec<String> = sessions
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["email"] == "bob@mail.test")
        .map(id)
        .collect();
    assert_eq!((sessions.as_array().unwrap().len(), of_bob.len()), (3, 2));

    let uri = format!("/api/v1/admin/sessions/{}", of_bob[0]);
    let res = alice.json(Method::DELETE, &uri, json!(null), true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let res = alice.json(Method::DELETE, &uri, json!(null), true).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let alive = |status| status == StatusCode::OK;
    let left = [bob.get("/").await.status, phone.get("/").await.status];
    assert_eq!(left.into_iter().filter(|s| alive(*s)).count(), 1);
    // From a user's page, all at once; their tokens stay.
    bob.login("bob", PASSWORD).await;
    phone.login("bob", PASSWORD).await;
    let secret = bob.new_token(json!({"name": "agent"})).await;
    let page = format!("/admin/users/{}", id(&alice.admin_view("bob").await));
    let shown = alice.get(&page).await.body;
    assert!(shown.contains("active sessions.") && shown.contains("Log out everywhere"));
    let uri = format!("{page}/logout");
    assert_eq!(bob.post(&uri, &[]).await.status, StatusCode::FORBIDDEN);
    let res = alice.post_raw(&uri, &[("csrf", "no")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post(&uri, &[]).await;
    assert_eq!(res.location(), format!("{page}?saved"));
    assert_eq!(bob.get("/").await.location(), "/login");
    assert_eq!(phone.get("/").await.location(), "/login");
    assert_eq!(alice.get("/").await.status, StatusCode::OK);
    let res = bearer(&app, Method::GET, "/api/v1/lists", &secret, None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!alice.get(&page).await.body.contains("Log out everywhere"));
    // On my own page, me too.
    let me = format!("/admin/users/{}", id(&alice.admin_view("alice").await));
    let res = alice.post(&format!("{me}/logout"), &[]).await;
    assert_eq!(res.location(), "/login");
    assert_eq!(alice.get("/").await.location(), "/login");
}

#[tokio::test]
async fn instance_settings_name_the_pages_and_set_default_ttls() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let days_left = |item: &Value| {
        let left = time(&item["expires_at"]).duration_since(time(&item["created_at"]));
        left.as_hours() / 24
    };
    let before = alice
        .add_item(&list, json!({"url": "https://example.org/a"}))
        .await
        .json();
    assert_eq!(days_left(&before), 14);

    let form = [
        ("name", "Chez nous"),
        ("ttl_high_days", "40"),
        ("ttl_normal_days", "7"),
        ("ttl_low_days", "2"),
    ];
    let res = alice.post("/admin", &form).await;
    assert_eq!(res.location(), "/admin?saved");
    assert_eq!(
        alice.get("/api/v1/admin/settings").await.json(),
        json!({"name": "Chez nous", "signup": false, "ttl_high_days": 40,
               "ttl_normal_days": 7, "ttl_low_days": 2,
               "snooze_days": null, "session_days": null, "has_openalex_key": false})
    );
    let login = get(app.clone(), "/login").await.body;
    assert!(login.contains("· Chez nous</title>"));
    assert!(login.contains(r#"<span class="brand-name">Chez nous</span>"#));
    assert!(!login.contains("délire"));
    let page = alice.get(&format!("/lists/{list}")).await.body;
    assert!(page.contains(r#"placeholder="7""#));
    let after = alice
        .add_item(&list, json!({"url": "https://example.org/b"}))
        .await
        .json();
    assert_eq!(days_left(&after), 7);
    assert_eq!(days_left(&alice.item(&id(&before)).await), 14);

    // Absent fields are kept, and nothing is saved from a refused change.
    let res = alice.patch_settings(json!({"ttl_low_days": 3})).await;
    assert_eq!(res.json()["name"], "Chez nous");
    for bad in [
        json!({"name": " "}),
        json!({"name": "New", "ttl_high_days": 0}),
        json!({"ttl_low_days": 3651}),
    ] {
        let res = alice.patch_settings(bad).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let res = alice
        .post("/admin", &[&form[..3], &[("ttl_low_days", "")]].concat())
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let kept = alice.get("/api/v1/admin/settings").await.json();
    assert_eq!(
        (&kept["name"], &kept["ttl_low_days"]),
        (&json!("Chez nous"), &json!(3))
    );
}

#[tokio::test]
async fn admins_set_how_long_a_snooze_lasts() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let n = id(&alice
        .add_item(&list, json!({"url": "https://example.org/n"}))
        .await
        .json());
    let res = alice.patch_settings(json!({"snooze_days": 7})).await;
    assert_eq!(res.json()["snooze_days"], 7);
    let countdown = r#"class="countdown""#;

    // 13 days left of 14: a snooze is not offered, and through the API changes nothing.
    state.clock.advance(days(1));
    let before = state.clock.now();
    assert!(!alice.get("/").await.body.contains(countdown));
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(13));
    assert_eq!(item["snoozes"], 0);
    let since = format!(
        "updated_since={}",
        before - jiff::SignedDuration::from_secs(1)
    );
    assert_eq!(alice.find(&list, &since).await, [""; 0]);

    // 2 days left: it pushes the deadline to 7.
    state.clock.advance(days(11));
    assert!(alice.get("/").await.body.contains(countdown));
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(7));
    assert!(!alice.get("/").await.body.contains(countdown));

    // Unarchiving still gives a full time to live, and so does a snooze once cleared.
    alice.set_status(&n, "read").await;
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
    let res = alice.patch_settings(json!({"snooze_days": null})).await;
    assert_eq!(res.json()["snooze_days"], Value::Null);
    state.clock.advance(days(1));
    let item = alice.set_status(&n, "unread").await.json();
    assert_eq!(time(&item["deadline"]) - state.clock.now(), days(14));
}

#[tokio::test]
async fn admins_set_how_long_a_session_lasts() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let form = [
        ("name", "délire"),
        ("ttl_high_days", "30"),
        ("ttl_normal_days", "14"),
        ("ttl_low_days", "5"),
        ("snooze_days", ""),
        ("session_days", "2"),
    ];
    let res = alice.post("/admin", &form).await;
    assert_eq!(res.location(), "/admin?saved");
    let page = alice.get("/admin").await.body;
    assert!(page.contains(r#"value="2" placeholder="30""#));

    // Later logins only: the open session keeps its 30 days.
    let mut phone = Browser::new(&app);
    phone.login("alice", PASSWORD).await;
    state.clock.advance(days(1));
    assert_eq!(phone.get("/").await.status, StatusCode::OK);
    state.clock.advance(days(1));
    assert_eq!(phone.get("/").await.location(), "/login");
    assert_eq!(alice.get("/").await.status, StatusCode::OK);

    // Refused values change nothing; a blank one goes back to the configuration's.
    for bad in [json!({"session_days": 0}), json!({"snooze_days": 3651})] {
        let res = alice.patch_settings(bad).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let bad = [&form[..5], &[("session_days", "soon")]].concat();
    let res = alice.post("/admin", &bad).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Durations are a number of days"));
    let settings = alice.get("/api/v1/admin/settings").await.json();
    assert_eq!(settings["session_days"], 2);
    alice.post("/admin", &form[..5]).await;
    let settings = alice.get("/api/v1/admin/settings").await.json();
    assert_eq!(settings["session_days"], Value::Null);
}

#[tokio::test]
async fn lists_i_own_and_lists_shared_with_me_are_apart() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    for uri in ["/", "/lists"] {
        let page = alice.get(uri).await.body;
        assert!(page.contains("My lists") && !page.contains("Shared lists"));
    }
    add_membership(&state, "L2", "alice", "owner").await;
    add_membership(&state, "L3", "alice", "editor").await;
    add_membership(&state, "L4", "alice", "viewer").await;
    for uri in ["/tags", "/lists"] {
        let page = alice.get(uri).await.body;
        // The last heading: on /lists, the page's own rather than the sidebar's.
        let shared = page.rfind("Shared lists").unwrap();
        let mine = page[..shared].rfind("My lists").unwrap();
        let entry = if uri == "/lists" {
            "/lists/"
        } else {
            "/?list="
        };
        let at = |id: &str| page.rfind(&format!(r#"href="{entry}{id}""#)).unwrap();
        assert!(mine < at("L2") && at("L2") < shared, "{uri}");
        assert!(shared < at("L3") && shared < at("L4"), "{uri}");
    }
}

#[tokio::test]
async fn signup_is_off_until_an_admin_allows_it() {
    let app = app().await;
    let mut alice = setup(&app).await;
    let mut bob = Browser::new(&app);
    let form = [
        ("email", "bob@mail.test"),
        ("password", PASSWORD),
        ("repeat", PASSWORD),
    ];
    assert_eq!(bob.get("/signup").await.status, StatusCode::NOT_FOUND);
    let res = bob.post("/signup", &form).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(!bob.get("/login").await.body.contains("/signup"));

    alice.patch_settings(json!({"signup": true})).await;
    assert!(bob.get("/login").await.body.contains("/signup"));
    assert_eq!(bob.get("/signup").await.status, StatusCode::OK);
    let res = bob
        .post_raw("/signup", &[&form[..], &[("csrf", "no")]].concat())
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let typo = [form[0], form[1], ("repeat", "correct hrose")];
    let res = bob.post("/signup", &typo).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("not the same") && res.body.contains(r#"value="bob@mail.test""#));
    let res = bob.post("/signup", &form).await;
    assert_eq!(res.location(), "/guide");
    let me = bob.get("/api/v1/me").await.json();
    assert_eq!(
        (&me["display_name"], &me["role"]),
        (&json!("bob"), &json!("user"))
    );

    // Taken, then too many attempts from one address.
    let mut other = Browser::new(&app);
    let res = other.post("/signup", &form).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    for _ in 0..8 {
        other.post("/signup", &form).await;
    }
    let res = other
        .post(
            "/signup",
            &[
                ("email", "eve@mail.test"),
                ("password", PASSWORD),
                ("repeat", PASSWORD),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn signup_needs_local_accounts() {
    let mut config = Config::default();
    let state = {
        config.auth.local = false;
        state(config).await
    };
    let app = router(state.clone());
    add_user(&state, "bob", PASSWORD).await;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('signup', 'true')")
        .execute(&state.db)
        .await
        .unwrap();
    assert_eq!(get(app, "/signup").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_shell_recovers_an_account() {
    use delire::{admin, auth::Role, i18n::Lang};
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let now = state.clock.now();
    // The first account is an admin, or nobody could administer the instance.
    let created = admin::create_user(
        &state.db,
        "alice@mail.test",
        None,
        Role::User,
        Lang::En,
        now,
    )
    .await;
    let alice_id = created.unwrap().unwrap();
    admin::reset_password(&state.db, &alice_id, PASSWORD.into())
        .await
        .unwrap();
    let mut alice = Browser::new(&app);
    alice.login("alice", PASSWORD).await;
    assert_eq!(alice.get("/admin").await.status, StatusCode::OK);

    admin::reset_password(&state.db, &alice_id, "another password".into())
        .await
        .unwrap();
    assert_eq!(alice.get("/").await.location(), "/login");
    let res = alice.login("alice", PASSWORD).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = alice.login("alice", "another password").await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_manifest_makes_it_installable_and_a_share_target() {
    // Public, even before setup.
    let app = app().await;
    let res = get(app.clone(), "/manifest.webmanifest").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.headers[header::CONTENT_TYPE],
        "application/manifest+json"
    );
    let manifest = res.json();
    assert_eq!(manifest["name"], "délire");
    assert_eq!(manifest["share_target"]["action"], "/add");
    assert_eq!(manifest["share_target"]["method"], "GET");
    let icons = manifest["icons"].as_array().unwrap();
    assert_eq!(icons.len(), 3);
    for icon in icons {
        let res = get(app.clone(), icon["src"].as_str().unwrap()).await;
        assert_eq!(res.status, StatusCode::OK, "{icon}");
        assert_eq!(res.headers[header::CONTENT_TYPE], "image/png");
    }
    let body = get(app, "/setup").await.body;
    assert!(body.contains(r#"<link rel="manifest" href="/manifest.webmanifest">"#));
}

#[tokio::test]
async fn the_installed_icon_has_shortcuts() {
    let app = app().await;
    let mut browser = Browser::new(&app);
    let manifest = browser.get("/manifest.webmanifest").await.json();
    let name = |i: usize| manifest["shortcuts"][i]["name"].as_str().unwrap();
    assert_eq!(
        [name(0), name(1), name(2)],
        ["Add", "Surprise me", "Last call"]
    );
    browser.accept_language = Some("fr");
    let french = browser.get("/manifest.webmanifest").await.json();
    assert_eq!(french["shortcuts"][0]["name"], "Ajouter");

    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    alice
        .add_item(&list, json!({"url": "https://example.org/post"}))
        .await;
    let url = |i: usize| manifest["shortcuts"][i]["url"].as_str().unwrap();
    let add = alice.get(url(0)).await;
    assert!(add.body.contains(r#"name="quick""#), "{}", add.body);
    assert!(alice.get(url(1)).await.location().starts_with("/items/"));
    let last_call = alice.get(url(2)).await;
    assert!(last_call.body.contains("<h1>Last call</h1>"));
}

#[tokio::test]
async fn sharing_opens_quick_add_which_adds_on_submit() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM items")
            .fetch_one(&state.db)
            .await
            .unwrap()
    };

    let res = alice
        .get("/add?title=Hello&text=Read%20this%3A%20https%3A%2F%2Fexample.org%2Fpost")
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(r#"value="https://example.org/post""#));
    assert!(res.body.contains("Papers"));
    assert_eq!(count().await, 0, "opening the page adds nothing");

    let form = [
        ("quick", "true"),
        ("list_id", papers.as_str()),
        ("importance", "high"),
        ("url", "https://example.org/post"),
    ];
    let res = alice.post("/items", &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), "/");
    let (id, list, importance): (String, String, String) =
        sqlx::query_as("SELECT id, list_id, importance FROM items")
            .fetch_one(&state.db)
            .await
            .unwrap();
    assert_eq!((list, importance.as_str()), (papers.clone(), "high"));

    // Known already: its page, with the alert.
    let res = alice.post("/items", &form).await;
    assert_eq!(res.location(), format!("/items/{id}"));
    assert!(
        alice
            .get(&format!("/items/{id}"))
            .await
            .body
            .contains("Already in Papers.")
    );

    // An error stays on the quick-add page and keeps what was picked.
    let bad = [&form[..3], &[("url", "ftp://example.org")]].concat();
    let res = alice.post("/items", &bad).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains(r#"name="quick""#) && res.body.contains(r#"role="alert""#));
    assert!(res.body.contains(r#"value="ftp://example.org""#));
    assert!(res.body.contains(&format!(r#"value="{papers}" selected"#)));
    assert!(res.body.contains(r#"value="high" checked"#));
    assert_eq!(count().await, 1);
}

#[tokio::test]
async fn sharing_while_logged_out_comes_back_after_login() {
    let app = app().await;
    setup(&app).await;
    let mut phone = Browser::new(&app);
    let shared = "/add?url=https%3A%2F%2Fexample.org%2Fa;b";
    let res = phone.get(shared).await;
    assert_eq!(res.location(), "/login");
    // A wrong password does not lose it.
    phone.login("alice", "wrong password").await;
    let res = phone.login("alice", PASSWORD).await;
    assert_eq!(res.location(), "/add?url=https%3A%2F%2Fexample.org%2Fa%3Bb");
    let page = phone.get(res.location()).await;
    assert!(page.body.contains(r#"value="https://example.org/a;b""#));

    // Once only.
    assert_eq!(phone.login("alice", PASSWORD).await.location(), "/");

    // A planted cookie cannot send anyone to another site.
    for planted in ["//evil.example", "https://evil.example", "/\\evil.example"] {
        let mut victim = Browser::new(&app);
        victim.cookies.push(("delire_next".into(), planted.into()));
        let res = victim.login("alice", PASSWORD).await;
        assert_eq!(res.location(), "/", "{planted}");
    }
}

#[tokio::test]
async fn settings_offer_a_bookmarklet() {
    let config = Config {
        public_url: Some("https://read.example.com/".into()),
        ..Config::default()
    };
    let mut alice = setup(&router(state(config).await)).await;
    let body = alice.get("/settings/tokens").await.body;
    assert!(body.contains("javascript:void window.open("), "{body}");
    assert!(body.contains("https://read.example.com/add?url="));
    assert!(body.contains("Add to délire"));

    // Without a public URL, the address the browser used.
    let mut alice = setup(&app().await).await;
    for (host, link) in [
        ("127.0.0.1:8080", Some("http://127.0.0.1:8080/add?url=")),
        (
            "read.example.com",
            Some("https://read.example.com/add?url="),
        ),
        ("x');alert('", None),
    ] {
        let req = Request::get("/settings/tokens").header(header::HOST, host);
        let body = alice.send(req, Body::empty()).await.body;
        match link {
            Some(link) => assert!(body.contains(link), "{host}"),
            None => assert!(!body.contains("javascript:"), "{host}"),
        }
    }
}

impl Browser {
    /// Makes my feed address for `list` and returns its path, secret included.
    async fn feed_address(&mut self, list: &str) -> String {
        let res = self.post(&format!("/lists/{list}/feed"), &[]).await;
        assert_eq!(res.status, StatusCode::OK);
        let (_, rest) = res.body.split_once(r#"<code class="secret">"#).unwrap();
        let address = rest.split('<').next().unwrap();
        address[address.find("/feeds/").unwrap()..].to_owned()
    }
}

#[tokio::test]
async fn a_feed_shows_the_items_and_nothing_personal() {
    let state = state(Config {
        public_url: Some("https://read.example.com/".into()),
        ..Config::default()
    })
    .await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "R&D <b>"})).await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let old = alice
        .add_url(&list, "https://example.org/old", "Older")
        .await;
    state.clock.advance(days(1));
    let new = alice
        .add_item(
            &list,
            json!({
                "url": "https://example.org/a b?x=1&y=\"2\"",
                "title": "<script>alert(1)</script> & ]]> \u{0}\u{8}\u{1b}\u{ffff}é😀",
                "source": "A \"quoted\" <source>",
                "why": "Why & how",
                "summary": "]]><entry/>",
                "tags": ["a\"><b"],
            }),
        )
        .await;
    let new = id(&new.json());
    alice.note(&new, "PRIVATE-NOTE").await;
    bob.note(&new, "PRIVATE-NOTE").await;
    alice.favourite(&new, true).await;
    alice.set_status(&old, "read").await;

    let page = bob.post(&format!("/lists/{list}/feed"), &[]).await;
    assert!(page.body.contains("https://read.example.com/feeds/"));
    let address = bob.feed_address(&list).await;
    // Shown once.
    let page = bob.get(&format!("/lists/{list}/feed")).await;
    assert!(page.body.contains("Your feed address") && !page.body.contains("/feeds/"));
    let stored: Vec<String> = sqlx::query_scalar("SELECT hash FROM feed_addresses")
        .fetch_all(&state.db)
        .await
        .unwrap();
    assert_eq!(
        stored,
        [delire::auth::sha256_hex(&address["/feeds/".len()..])]
    );

    let before = bob.item(&new).await;
    let res = get(app.clone(), &address).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.headers[header::CONTENT_TYPE],
        "application/atom+xml; charset=utf-8"
    );
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(res.headers[header::REFERRER_POLICY], "same-origin");
    assert!(res.headers.get(header::SET_COOKIE).is_none());
    assert_eq!(bob.item(&new).await, before);

    let xml = res.body;
    assert!(xml.starts_with(r#"<?xml version="1.0" encoding="utf-8"?>"#));
    for part in [
        "<title>R&#38;D &#60;b&#62;</title>",
        "<title>&#60;script&#62;alert(1)&#60;/script&#62; &#38; ]]&#62; é😀</title>",
        "href=\"https://example.org/a%20b?x=1&#38;y=%222%22\"",
        "<name>A &#34;quoted&#34; &#60;source&#62;</name>",
        "<summary>Why &#38; how\n\n]]&#62;&#60;entry/&#62;</summary>",
        "<category term=\"a&#34;&#62;&#60;b\"/>",
        "href=\"https://read.example.com/?list=",
    ] {
        assert!(xml.contains(part), "{part} in {xml}");
    }
    let at = |id: &str| xml.find(&format!("<id>urn:ulid:{id}</id>")).unwrap();
    assert!(at(&new) < at(&old), "newest first");
    assert_eq!(xml.matches("<entry>").count(), 2);
    let secret = &address["/feeds/".len()..];
    for private in ["PRIVATE-NOTE", secret, "alice", "bob"] {
        assert!(!xml.contains(private), "{private}");
    }
}

#[tokio::test]
async fn a_feed_address_works_only_for_an_active_member() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    alice
        .add_url(&list, "https://example.org/x", "SECRET-ITEM")
        .await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let bob_id: String = sqlx::query_scalar("SELECT id FROM users WHERE display_name = 'bob'")
        .fetch_one(&state.db)
        .await
        .unwrap();
    let mut eve = {
        add_user(&state, "eve", PASSWORD).await;
        let mut eve = Browser::new(&app);
        eve.login("eve", PASSWORD).await;
        eve
    };

    let works = async |address: &str| get(app.clone(), address).await.status == StatusCode::OK;
    let unknown = get(app.clone(), "/feeds/unknown").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.body, "");
    let refused = async |address: &str| {
        let res = get(app.clone(), address).await;
        assert_eq!(
            (res.status, &res.headers, &res.body),
            (unknown.status, &unknown.headers, &unknown.body)
        );
    };

    // Making or removing one takes a member and the CSRF token.
    let path = format!("/lists/{list}/feed");
    let res = bob.post_raw(&path, &[("csrf", "wrong")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    for uri in [path.clone(), format!("{path}/remove")] {
        assert_eq!(eve.post(&uri, &[]).await.status, StatusCode::NOT_FOUND);
    }

    // Replacing stops the old one; removing mine leaves the others'.
    let hers = alice.feed_address(&list).await;
    let first = bob.feed_address(&list).await;
    let second = bob.feed_address(&list).await;
    assert!(works(&second).await);
    refused(&first).await;
    let res = bob.post_raw(&format!("{path}/remove"), &[]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert!(works(&second).await);
    let res = bob.post(&format!("{path}/remove"), &[]).await;
    assert_eq!(res.location(), format!("/lists/{list}/feed"));
    refused(&second).await;
    assert!(works(&hers).await);

    // Removed from the list, then back on it: the old address stays dead.
    let address = bob.feed_address(&list).await;
    alice.remove_member(&list, "bob").await;
    refused(&address).await;
    alice.add_member(&list, "bob", "viewer").await;
    refused(&address).await;
    // The same when he leaves.
    let address = bob.feed_address(&list).await;
    bob.remove_member(&list, "bob").await;
    refused(&address).await;
    alice.add_member(&list, "bob", "viewer").await;

    let address = bob.feed_address(&list).await;
    alice.patch_user(&bob_id, json!({"disabled": true})).await;
    refused(&address).await;
    alice.patch_user(&bob_id, json!({"disabled": false})).await;
    assert!(works(&address).await);
    alice.delete_user(&bob_id).await;
    refused(&address).await;

    // The secret is neither a token nor a session, and a token is not a feed address.
    let secret = &hers["/feeds/".len()..];
    let res = bearer(&app, Method::GET, "/api/v1/lists", secret, None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let mut thief = Browser::new(&app);
    thief
        .cookies
        .push(("delire_session".into(), secret.to_owned()));
    assert_eq!(
        thief.get("/api/v1/lists").await.status,
        StatusCode::UNAUTHORIZED
    );
    let token = alice.new_token(json!({"name": "t"})).await;
    refused(&format!("/feeds/{token}")).await;

    alice
        .json(
            Method::DELETE,
            &format!("/api/v1/lists/{list}"),
            json!({}),
            true,
        )
        .await;
    refused(&hers).await;
}

#[derive(Clone, Default)]
struct LogBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything this test's thread logs, at every level, until it is dropped.
struct Log {
    buffer: LogBuffer,
    _guard: tracing::subscriber::DefaultGuard,
    _second: tracing::Dispatch,
}

impl Log {
    fn capture() -> Self {
        // With a single subscriber, tracing asks only the thread that first reaches a log line
        // whether it is wanted, and remembers a no from another test. With two, it asks the
        // subscribers.
        let _second = tracing::Dispatch::new(tracing_subscriber::registry());
        let buffer = LogBuffer::default();
        let writer = buffer.clone();
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );
        Log {
            buffer,
            _guard,
            _second,
        }
    }

    fn text(&self) -> String {
        String::from_utf8(self.buffer.0.lock().unwrap().clone()).unwrap()
    }
}

#[tokio::test]
async fn secrets_and_personal_data_stay_out_of_the_logs() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;

    let log = Log::capture();
    let address = alice.feed_address(&list).await;
    get(app.clone(), &address).await;
    get(app.clone(), &format!("{address}/typo")).await;
    get(app.clone(), "/about").await;

    let secret = alice.new_token(json!({"name": "Laptop"})).await;
    let item = alice
        .add_url(&list, "https://example.com/private", "Private title")
        .await;
    alice.note(&item, "Private note").await;
    alice
        .get(&format!("/api/v1/lists/{list}/items?q=private-search"))
        .await;
    let user = json!({"email": "bob@mail.test", "password": "bob's password"});
    alice.create_user(user).await;
    alice.add_member(&list, "bob", "viewer").await;
    let mut bob = Browser::new(&app);
    // The password in the wrong field.
    bob.login("bob's password", "x").await;
    bob.login("bob", "a wrong password").await;
    bob.login("bob", "bob's password").await;
    let session = bob.cookie("delire_session").unwrap().to_owned();
    get(app.clone(), "/login/oidc/callback?code=private-code").await;
    // A failure is logged too.
    state.db.close().await;
    let res = get(app, &address).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);

    let log = log.text();
    assert!(
        log.contains("path=/feeds/…") && log.contains("path=/about"),
        "{log}"
    );
    assert!(log.contains("request failed"));
    for event in [
        "feed address created",
        "token created",
        "item added",
        "note set",
        "account created",
        "member added",
        "login failed",
        "logged in",
    ] {
        assert!(log.contains(event), "{event}: {log}");
    }
    let private = [
        &address["/feeds/".len()..],
        &secret,
        &session,
        "Papers",
        "Laptop",
        "rivate", // titles, notes, searches, addresses and codes above
        "mail.test",
        "password\"",
        "bob's",
        "a wrong",
    ];
    for private in private {
        assert!(!log.contains(private), "{private}: {log}");
    }
}

impl Browser {
    async fn export(&mut self) -> Value {
        let res = self.get("/api/v1/export").await;
        assert_eq!(res.status, StatusCode::OK);
        res.json()
    }
}

/// The exported list `id`.
fn exported<'a>(export: &'a Value, id: &str) -> &'a Value {
    let lists = export["lists"].as_array().unwrap();
    lists.iter().find(|l| l["id"] == id).unwrap()
}

/// The item called `title` in an exported list.
fn titled<'a>(list: &'a Value, title: &str) -> &'a Value {
    let items = list["items"].as_array().unwrap();
    items.iter().find(|i| i["title"] == title).unwrap()
}

#[tokio::test]
async fn an_export_holds_my_side_of_shared_lists_only() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let shared = alice
        .create_list(json!({"name": "Papers", "icon": "brain", "ttl_low_days": 3}))
        .await;
    let private = alice.create_list(json!({"name": "ALICE-LIST"})).await;
    let mut bob = bob(&app, &state, &shared, "editor").await;
    let kept = alice
        .add_url(&shared, "https://example.org/kept", "Kept")
        .await;
    let moved = alice
        .add_url(&shared, "https://example.org/moved", "Moved")
        .await;
    alice
        .add_url(&private, "https://example.org/hidden", "ALICE-ITEM")
        .await;
    alice.note(&kept, "ALICE-NOTE").await;
    alice.favourite(&kept, true).await;
    alice.set_status(&kept, "not_interesting").await;
    bob.note(&kept, "BOB-NOTE").await;
    bob.note(&moved, "BOB-MOVED").await;
    let mut secrets = Vec::new();
    for who in [&mut alice, &mut bob] {
        secrets.push(who.new_token(json!({"name": "TOKEN-NAME"})).await);
        let address = who.feed_address(&shared).await;
        secrets.push(address["/feeds/".len()..].to_owned());
    }
    let hashes: Vec<String> = sqlx::query_scalar(
        "SELECT hash FROM api_tokens UNION ALL SELECT hash FROM feed_addresses \
         UNION ALL SELECT id FROM users UNION ALL SELECT id FROM sessions",
    )
    .fetch_all(&state.db)
    .await
    .unwrap();
    let hashes: Vec<&String> = hashes.iter().filter(|h| *h != "bob").collect();
    assert!(hashes.len() >= 7);

    let res = bob.get("/api/v1/export").await;
    let export = res.json();
    let common = ["TOKEN-NAME", "tsk_", "$argon2", "/feeds/", "@mail.test"];
    let absent = |body: &str, others: &[&str]| {
        let secret = secrets.iter().chain(hashes.iter().copied());
        for s in secret.map(String::as_str).chain(common) {
            assert!(!body.contains(s), "{s} in {body}");
        }
        for s in others {
            assert!(!body.contains(s), "{s} in {body}");
        }
    };
    absent(&res.body, &["ALICE", "alice"]);
    let list = exported(&export, &shared);
    assert_eq!(list["permission"], "editor");
    assert_eq!(list["icon"], "brain");
    assert_eq!(list["ttl_low_days"], 3);
    let item = titled(list, "Kept");
    assert_eq!(item["status"], "unread");
    assert_eq!(item["reason"], Value::Null);
    assert_eq!(item["favourite"], false);
    assert_eq!(item["note"], "BOB-NOTE");
    // A field added here has to be one a member may take away: nothing about the others.
    let fields: Vec<&str> = item.as_object().unwrap().keys().map(|k| &**k).collect();
    assert_eq!(
        fields.join(" "),
        "archived_at created_at deadline expires_at favourite id image_url importance note \
         read_minutes reason snoozes source status summary tags title type updated_at url why"
    );

    let res = alice.get("/api/v1/export").await;
    absent(&res.body, &["BOB", "bob"]);
    let export = res.json();
    let item = titled(exported(&export, &shared), "Kept");
    assert_eq!(item["status"], "archived");
    assert_eq!(item["reason"], "not_interesting");
    assert_eq!(item["favourite"], true);
    assert_eq!(item["note"], "ALICE-NOTE");

    // What I can no longer see is no longer in it, my own note included.
    let patch = json!({"list_id": private});
    let uri = format!("/api/v1/items/{moved}");
    let res = alice.json(Method::PATCH, &uri, patch, true).await;
    assert_eq!(res.status, StatusCode::OK);
    let export = bob.export().await;
    assert_eq!(
        exported(&export, &shared)["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!export.to_string().contains("BOB-MOVED"));
    alice.remove_member(&shared, "bob").await;
    let export = bob.export().await.to_string();
    assert!(!export.contains(&shared) && !export.contains("BOB-NOTE"));
}

#[tokio::test]
async fn an_export_is_a_file_with_every_item() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Big"})).await;
    let read = alice.add_url(&list, "https://example.org/r", "Read").await;
    alice.set_status(&read, "read").await;
    let archived_at = alice.item(&read).await["archived_at"].clone();
    alice
        .add_url(&list, "https://example.org/e", "Expired")
        .await;
    state.clock.advance(days(20));
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) \
         INSERT INTO items (id, list_id, url, canonical_url, title, type, importance, \
         created_at, updated_at) SELECT 'bulk' || i, ?1, 'https://example.org/' || i, \
         'https://example.org/' || i, 'Bulk', 'other', 'must', ?2, ?2 FROM n",
    )
    .bind(&list)
    .bind(state.clock.now().to_string())
    .execute(&state.db)
    .await
    .unwrap();
    let empty = alice.create_list(json!({"name": "Empty"})).await;

    // Near midnight UTC or not, the name has my own date.
    let me = json!({"timezone": "Pacific/Kiritimati"});
    alice.json(Method::PATCH, "/api/v1/me", me, true).await;
    let there = jiff::tz::TimeZone::get("Pacific/Kiritimati").unwrap();
    let date = state.clock.now().to_zoned_datetime(there).date();

    assert!(
        alice
            .get("/settings")
            .await
            .body
            .contains(r#"href="/api/v1/export" download"#)
    );
    let res = alice.get("/api/v1/export").await;
    assert_eq!(
        res.headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"delire-{date}.json\"")
    );
    assert_eq!(res.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    let export = res.json();
    assert_eq!(export["version"], 1);
    assert_eq!(export["delire_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(time(&export["exported_at"]), state.clock.now());
    assert_eq!(exported(&export, &empty)["items"], json!([]));
    let list = exported(&export, &list);
    assert_eq!(list["items"].as_array().unwrap().len(), 3002);
    let find = |title: &str| titled(list, title);
    assert_eq!(find("Read")["reason"], "read");
    assert_eq!(find("Read")["archived_at"], archived_at);
    assert_eq!(find("Expired")["status"], "archived");
    assert_eq!(find("Expired")["reason"], "expired");
    assert_eq!(find("Bulk")["deadline"], Value::Null);

    // A token reads the same; nobody else does.
    let secret = alice.new_token(json!({"name": "backup"})).await;
    let res = bearer(&app, Method::GET, "/api/v1/export", &secret, None).await;
    assert_eq!(res.json(), export);
    let res = get(app.clone(), "/api/v1/export").await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

/// An RSS feed of entries `/<name>`, newest first as given, named `Blog`.
fn feed(names: &[String]) -> String {
    let items: String = names
        .iter()
        .map(|n| format!("<item><title>T {n}</title><link>/{n}</link><guid>{n}</guid></item>"))
        .collect();
    format!("<rss version=\"2.0\"><channel><title>Blog</title>{items}</channel></rss>")
}

/// Names `n` down to 1.
fn down_from(n: usize) -> Vec<String> {
    (1..=n).rev().map(|i| i.to_string()).collect()
}

const FEED: &str = "https://blog.example/feed.xml";

impl Browser {
    async fn add_source(&mut self, list: &str, source: Value) -> Res {
        let uri = format!("/api/v1/lists/{list}/sources");
        self.json(Method::POST, &uri, source, true).await
    }

    async fn sources(&mut self, list: &str) -> Value {
        let res = self.get(&format!("/api/v1/lists/{list}/sources")).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        res.json()
    }

    /// Items added in the same millisecond of a frozen clock have no order.
    async fn sorted_titles(&mut self, list: &str) -> Vec<String> {
        let mut titles = self.titles(list, "date").await;
        titles.sort();
        titles
    }
}

async fn check(state: &AppState) {
    delire::sources::check_due(state).await.unwrap();
}

/// An hour later, the feeds are read again.
async fn next_check(state: &AppState) {
    state.clock.advance(jiff::SignedDuration::from_hours(1));
    check(state).await;
}

#[tokio::test]
async fn a_source_adds_its_new_entries_once() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let other = alice.create_list(json!({"name": "Other"})).await;
    // Mine already, from the feed's newest entry.
    let mine = alice
        .add_url(&list, "https://blog.example/8?utm_source=x", "Mine")
        .await;
    let before = alice.item(&mine).await;
    let site = r#"<link rel="alternate" type="application/rss+xml" href="/feed.xml">"#;
    state.fetcher.serve("https://blog.example/", page(site, 1));
    state.fetcher.serve(FEED, feed(&down_from(8)));
    state.fetcher.serve(
        "https://blog.example/7",
        page(
            r#"<title>Page</title><meta name="description" content="About 7">"#,
            300,
        ),
    );

    let new = json!({"url": "https://blog.example/", "tags": ["Blog"]});
    let res = alice.add_source(&list, new).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
    let source = res.json();
    assert_eq!(source["url"], FEED);
    assert_eq!(source["name"], "Blog");
    assert_eq!(source["importance"], "low");
    assert_eq!(source["waiting"], 5);
    assert_eq!(source["error"], Value::Null);
    assert_eq!(alice.titles(&list, "date").await, ["Mine"]);
    let res = alice.add_source(&list, json!({ "url": FEED })).await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // The 5 newest, one of which I have: it did not change.
    check(&state).await;
    let titles = alice.sorted_titles(&list).await;
    assert_eq!(titles, ["Mine", "T 4", "T 5", "T 6", "T 7"]);
    assert_eq!(alice.item(&mine).await, before);
    assert_eq!(alice.sources(&list).await[0]["waiting"], 0);
    let items = alice.get(&format!("/api/v1/lists/{list}/items?q=7")).await;
    let item = items.json()[0].clone();
    assert_eq!(item["type"], "rss");
    assert_eq!(item["source"], "Blog");
    assert_eq!(item["summary"], "About 7");
    assert_eq!(item["read_minutes"], 2);
    assert_eq!(item["importance"], "low");
    assert_eq!(item["tags"], json!(["blog"]));
    assert_eq!(item["added_by"], before["added_by"]);

    // Deleted or moved, they do not come back, not even with another id or address. A change to
    // the source is for the next entries.
    let seven = format!("/api/v1/items/{}", id(&item));
    alice.json(Method::DELETE, &seven, Value::Null, true).await;
    let six = alice
        .get(&format!("/api/v1/lists/{list}/items?q=title:6"))
        .await;
    let six = format!("/api/v1/items/{}", id(&six.json()[0]));
    let res = alice
        .json(Method::PATCH, &six, json!({ "list_id": other }), true)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let uri = format!("/api/v1/lists/{list}/sources/{}", id(&source));
    let patch = json!({"importance": "high", "tags": []});
    let res = alice.json(Method::PATCH, &uri, patch, true).await;
    assert_eq!(res.json()["importance"], "high");
    let changed = feed(&down_from(9))
        .replace("<guid>7</guid>", "<guid>new-7</guid>")
        .replace("<link>/6</link>", "<link>/six</link>");
    state.fetcher.serve(FEED, &changed);
    check(&state).await;
    assert_eq!(alice.titles(&list, "date").await.len(), 3, "not due yet");
    next_check(&state).await;
    assert!(alice.titles(&list, "date").await.contains(&"T 9".into()));
    assert_eq!(alice.titles(&list, "date").await.len(), 4);
    let nine = alice
        .get(&format!("/api/v1/lists/{list}/items?q=title:9"))
        .await;
    assert_eq!(nine.json()[0]["importance"], "high");

    // At most 20 at once, the newest; the others never.
    state.fetcher.serve(FEED, feed(&down_from(40)));
    next_check(&state).await;
    next_check(&state).await;
    let titles = alice.sorted_titles(&list).await;
    assert_eq!(titles.len(), 24);
    assert!((21..=40).all(|n| titles.contains(&format!("T {n}"))));

    // Removed: nothing more comes, and what came stays.
    let res = alice.json(Method::DELETE, &uri, Value::Null, true).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    state.fetcher.serve(FEED, feed(&down_from(41)));
    next_check(&state).await;
    assert_eq!(alice.titles(&list, "date").await.len(), 24);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM source_entries")
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_failing_source_stops_no_other_and_recovers() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let bad = "https://bad.example/feed";
    state.fetcher.serve(bad, feed(&down_from(1)));
    state.fetcher.serve(FEED, feed(&down_from(1)));
    for url in [bad, FEED] {
        let res = alice.add_source(&list, json!({ "url": url })).await;
        assert_eq!(res.status, StatusCode::CREATED);
    }
    let log = Log::capture();
    check(&state).await;

    state.fetcher.serve(bad, "<html>Down</html>");
    state.fetcher.serve(FEED, feed(&down_from(2)));
    next_check(&state).await;
    let sources = alice.sources(&list).await;
    assert_eq!(sources[0]["error"], "not_a_feed");
    assert_eq!(time(&sources[0]["checked_at"]), state.clock.now());
    assert_eq!(sources[1]["error"], Value::Null);
    assert_eq!(alice.titles(&list, "date").await.len(), 3);
    let page = alice.get(&format!("/lists/{list}/sources")).await;
    assert!(page.body.contains("No feed found at this address."));
    // The other tabs say so too.
    let marked = r#"aria-label="A source has a problem""#;
    let page = format!("/lists/{list}/members");
    assert!(alice.get(&page).await.body.contains(marked));
    let alerts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alerts")
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(alerts, 0);

    let Fetcher::Stub(pages) = &state.fetcher else {
        unreachable!()
    };
    pages.lock().await.remove(bad);
    next_check(&state).await;
    assert_eq!(alice.sources(&list).await[0]["error"], "http_404");
    // Unchanged since it last worked, or not, it is fine again.
    state.fetcher.serve(bad, feed(&down_from(1)));
    next_check(&state).await;
    assert_eq!(alice.sources(&list).await[0]["error"], Value::Null);
    assert_eq!(alice.titles(&list, "date").await.len(), 3);
    // Failed twice, warned about once.
    let log = log.text();
    let count = |message: &str| log.matches(message).count();
    assert_eq!(count("feed cannot be read"), 1, "{log}");
    assert_eq!(count("feed can be read again"), 1);
    assert_eq!(count("items added from a feed"), 3);
}

#[tokio::test]
async fn a_check_stopped_halfway_loses_and_repeats_nothing() {
    let mut state = state(Config::default()).await;
    // In a file: stopping a query may drop its connection, and with it a database in memory.
    let dir = std::env::temp_dir().join(format!("delire-test-{}", std::process::id()));
    state.db = db::open(&dir).await.unwrap();
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    state.fetcher.serve(FEED, feed(&down_from(9)));
    let res = alice.add_source(&list, json!({ "url": FEED })).await;
    assert_eq!(res.status, StatusCode::CREATED);
    // Stopped a little later each time, wherever it is.
    for step in 0..20 {
        let halfway = state.clone();
        let running = tokio::spawn(async move { check(&halfway).await });
        tokio::time::sleep(std::time::Duration::from_micros(100 * step)).await;
        running.abort();
        let _ = running.await;
    }
    // Two at once, and the feed no longer has them.
    state.fetcher.serve(FEED, feed(&[]));
    tokio::join!(next_check(&state), check(&state));
    let titles = alice.sorted_titles(&list).await;
    assert_eq!(titles, ["T 5", "T 6", "T 7", "T 8", "T 9"]);
    state.db.close().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn sources_are_for_owners() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let other = alice.create_list(json!({"name": "Other"})).await;
    let mut bob = bob(&app, &state, &list, "editor").await;
    state.fetcher.serve(FEED, feed(&down_from(1)));
    let secret = "https://blog.example/feed.xml?key=SECRET";
    state.fetcher.serve(secret, feed(&down_from(1)));
    let source = alice.add_source(&list, json!({ "url": secret })).await;
    let source = id(&source.json());
    let all = format!("/api/v1/lists/{list}/sources");
    let one = format!("{all}/{source}");
    let page = format!("/lists/{list}/sources");

    for (permission, status) in [("editor", 403), ("viewer", 403), ("", 404)] {
        if permission.is_empty() {
            alice.remove_member(&list, "bob").await;
        } else {
            alice.set_permission(&list, "bob", permission).await;
            let shown = bob.get(&format!("/lists/{list}")).await.body;
            assert!(!shown.contains("SECRET") && !shown.contains(&page));
            assert!(shown.contains(&format!("/lists/{list}/members")));
            let export = bob.export().await;
            assert_eq!(exported(&export, &list)["sources"], Value::Null);
            assert!(!export.to_string().contains("SECRET"));
        }
        assert_eq!(bob.get(&all).await.status, status);
        assert_eq!(bob.get(&page).await.status, status);
        let new = json!({ "url": FEED });
        assert_eq!(bob.add_source(&list, new).await.status, status);
        for (method, body) in [
            (Method::PATCH, json!({"importance": "must"})),
            (Method::DELETE, Value::Null),
        ] {
            let res = bob.json(method, &one, body, true).await;
            assert_eq!(res.status, status);
        }
        for uri in [
            &page,
            &format!("{page}/{source}"),
            &format!("{page}/{source}/remove"),
        ] {
            let res = bob
                .post(uri, &[("url", FEED), ("importance", "must")])
                .await;
            assert_eq!(res.status, status, "{uri}");
        }
    }
    // Nor without the CSRF token, nor through another list of mine.
    let res = alice
        .json(Method::POST, &all, json!({ "url": FEED }), false)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post_raw(&page, &[("url", FEED)]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let elsewhere = format!("/api/v1/lists/{other}/sources/{source}");
    for method in [Method::PATCH, Method::DELETE] {
        let res = alice.json(method, &elsewhere, json!({}), true).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(alice.sources(&list).await[0]["importance"], "low");
    let export = alice.export().await;
    assert_eq!(exported(&export, &other)["sources"], json!([]));
    let sources = &exported(&export, &list)["sources"];
    assert_eq!(sources[0]["url"], secret);
    let fields: Vec<&str> = sources[0]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| &**k)
        .collect();
    assert_eq!(fields.join(" "), "created_at importance name tags url");
}

#[tokio::test]
async fn the_list_page_adds_changes_and_removes_sources() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let page = format!("/lists/{list}/sources");
    state.fetcher.serve(FEED, feed(&down_from(2)));
    state
        .fetcher
        .serve("https://plain.example/", "<p>No feed</p>");
    for (url, error) in [
        ("ftp://blog.example/", "Enter an http or https URL."),
        ("https://plain.example/", "No feed found at this address."),
        (
            "https://nowhere.example/",
            "The site answered with an error.",
        ),
    ] {
        let form = [("url", url), ("importance", "high"), ("tags", "a, b")];
        let res = alice.post(&page, &form).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(res.body.contains(error), "{url}");
        assert!(
            res.body.contains(&format!("value=\"{url}\"")),
            "what I typed is kept"
        );
        assert!(res.body.contains("value=\"a, b\""));
    }
    let form = [("url", FEED), ("importance", "low"), ("tags", "a, b")];
    let res = alice.post(&page, &form).await;
    assert_eq!(res.location(), page);
    let shown = alice.get(&page).await.body;
    assert!(shown.contains("2 entries about to be added"));
    assert!(!shown.contains("A source has a problem"));
    let source = alice.sources(&list).await[0].clone();
    assert_eq!(source["tags"], json!(["a", "b"]));
    let uri = format!("{page}/{}", id(&source));
    let res = alice
        .post(&uri, &[("importance", "must"), ("tags", "")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let source = alice.sources(&list).await[0].clone();
    assert_eq!(source["importance"], "must");
    assert_eq!(source["tags"], json!([]));
    let res = alice.post(&format!("{uri}/remove"), &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.sources(&list).await, json!([]));
}

/// The text of what became of a source's items, on the Sources tab of a list with one source.
fn shelf(body: &str) -> String {
    let (_, html) = body.split_once(r#"<div class="outcomes">"#).unwrap();
    let (html, _) = html.split_once("</ul>").unwrap();
    let text = html.split('<').filter_map(|part| part.split_once('>'));
    let text: Vec<&str> = text.flat_map(|(_, t)| t.split_whitespace()).collect();
    text.join(" ")
}

#[tokio::test]
async fn the_sources_tab_says_what_became_of_the_items() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let other = alice.create_list(json!({"name": "Other"})).await;
    let mut bob = bob(&app, &state, &list, "editor").await;
    let page = format!("/lists/{list}/sources");
    // Mine, though the feed has it too, and one from before items remembered their source.
    for n in [5, 0] {
        let url = format!("https://blog.example/{n}");
        let new = json!({"url": url, "title": "Mine", "source": "Blog", "importance": "must"});
        alice.add_item(&list, new).await;
    }
    state.fetcher.serve(FEED, feed(&down_from(5)));
    let source = id(&alice.add_source(&list, json!({ "url": FEED })).await.json());
    assert!(!alice.get(&page).await.body.contains("Last "));
    check(&state).await;
    let shows = async |alice: &mut Browser, outcomes: &str| {
        let body = alice.get(&page).await.body;
        assert_eq!(shelf(&body), outcomes);
        assert!(!body.contains("Nobody has read"));
    };
    // Still unread, they do not count.
    assert!(!alice.get(&page).await.body.contains("Last "));

    // Each item counts once: read by anyone, else not for someone.
    let mut ids = Vec::new();
    for n in 1..=4 {
        let found = alice
            .get(&format!("/api/v1/lists/{list}/items?q=title:%22T%20{n}%22"))
            .await;
        ids.push(id(&found.json()[0]));
    }
    let [one, two, three, four] = &ids[..] else {
        panic!("{ids:?}")
    };
    alice.set_status(four, "read").await;
    bob.set_status(four, "not_interesting").await;
    bob.set_status(three, "not_interesting").await;
    let star = format!("/api/v1/items/{two}/favourite");
    let body = json!({"favourite": true});
    let res = bob.json(Method::PUT, &star, body, true).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let some = "Last 2 items to leave the queue 1 read 1 not for me";
    shows(&mut alice, some).await;

    // Expired once it is for everyone: Bob keeps one.
    state.clock.advance(days(4));
    bob.set_status(one, "unread").await;
    state.clock.advance(days(2));
    let some = "Last 3 items to leave the queue 1 read 1 not for me 1 expired ★ 1 favourite";
    shows(&mut alice, some).await;

    // On another list, it is no longer this list's.
    let uri = format!("/api/v1/items/{four}");
    let to = |list: &str| json!({ "list_id": list });
    alice.json(Method::PATCH, &uri, to(&other), true).await;
    let left = "Last 2 items to leave the queue 1 not for me 1 expired ★ 1 favourite";
    shows(&mut alice, left).await;
    alice.json(Method::PATCH, &uri, to(&list), true).await;
    shows(&mut alice, some).await;

    // The items stay without their source, and are not those of the same feed added again.
    let res = alice.post(&format!("{page}/{source}/remove"), &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(alice.find(&list, "").await.len(), 6);
    alice.add_source(&list, json!({ "url": FEED })).await;
    check(&state).await;
    assert!(!alice.get(&page).await.body.contains("Last "));
}

#[tokio::test]
async fn a_source_nobody_reads_says_so() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let page = format!("/lists/{list}/sources");
    state.fetcher.serve(FEED, feed(&down_from(5)));
    alice.add_source(&list, json!({ "url": FEED })).await;
    check(&state).await;
    let ignored = async |alice: &mut Browser, outcomes: &str| {
        let body = alice.get(&page).await.body;
        assert!(shelf(&body).contains(outcomes), "{body}");
        body.contains("Nobody has read any of these items.")
    };
    // Too few, then too many that may still be read.
    state.clock.advance(days(6));
    assert!(!ignored(&mut alice, "Last 5 items to leave the queue 5 expired").await);
    state.fetcher.serve(FEED, feed(&down_from(10)));
    check(&state).await;
    assert!(!ignored(&mut alice, "Last 5 items to leave the queue 5 expired").await);
    state.clock.advance(days(6));
    assert!(ignored(&mut alice, "10 expired").await);

    // A star is enough, as is one item read.
    let ten = alice
        .get(&format!("/api/v1/lists/{list}/items?q=title:10"))
        .await;
    let ten = id(&ten.json()[0]);
    let star = format!("/api/v1/items/{ten}/favourite");
    for favourite in [true, false] {
        let body = json!({ "favourite": favourite });
        alice.json(Method::PUT, &star, body, true).await;
        assert_eq!(ignored(&mut alice, "10 expired").await, !favourite);
    }
    alice.set_status(&ten, "read").await;
    assert!(!ignored(&mut alice, "1 read 9 expired").await);

    // Only the last 30 to leave count: not what is unread, nor the one read before them.
    for n in [30, 40] {
        state.fetcher.serve(FEED, feed(&down_from(n)));
        next_check(&state).await;
    }
    let before = "Last 10 items to leave the queue 1 read 9 expired";
    assert!(!ignored(&mut alice, before).await);
    state.clock.advance(days(6));
    let after = "Last 30 items to leave the queue 30 expired";
    assert!(ignored(&mut alice, after).await);
}

#[tokio::test]
async fn a_source_outlives_whoever_added_it() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Blogs"})).await;
    let mut bob = bob(&app, &state, &list, "owner").await;
    state.fetcher.serve(FEED, feed(&down_from(1)));
    let res = bob.add_source(&list, json!({ "url": FEED })).await;
    assert_eq!(res.status, StatusCode::CREATED);
    check(&state).await;
    let mut n = 1;
    let mut newest_by = async |state: &AppState| {
        n += 1;
        state.fetcher.serve(FEED, feed(&down_from(n)));
        next_check(state).await;
        sqlx::query_scalar::<_, String>(
            "SELECT u.display_name FROM items i JOIN users u ON u.id = i.added_by WHERE i.title = ?",
        )
        .bind(format!("T {n}"))
        .fetch_optional(&state.db)
        .await
        .unwrap()
    };
    assert_eq!(newest_by(&state).await.as_deref(), Some("bob"));
    alice.set_permission(&list, "bob", "viewer").await;
    assert_eq!(newest_by(&state).await.as_deref(), Some("bob"));
    let disable = async |who: &str, at: Option<&str>| {
        sqlx::query("UPDATE users SET disabled_at = ? WHERE display_name = ?")
            .bind(at)
            .bind(who)
            .execute(&state.db)
            .await
            .unwrap();
    };
    let now = Some("2026-01-01T00:00:00Z");
    disable("bob", now).await;
    assert_eq!(newest_by(&state).await.as_deref(), Some("alice"));
    // Nobody left to read it: it waits.
    disable("alice", now).await;
    assert_eq!(newest_by(&state).await, None);
    disable("alice", None).await;
    assert_eq!(newest_by(&state).await.as_deref(), Some("alice"));
    disable("bob", None).await;
    alice.remove_member(&list, "bob").await;
    assert_eq!(newest_by(&state).await.as_deref(), Some("alice"));
    assert_eq!(
        alice.delete_user("bob").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(newest_by(&state).await.as_deref(), Some("alice"));
    assert_eq!(alice.titles(&list, "date").await.len(), 8);
}

impl Browser {
    /// Sends `file` to the API, for the list and importance in `query`.
    async fn import(&mut self, query: &str, file: impl Into<Body>) -> Res {
        let req = Request::post(format!("/api/v1/import{query}"))
            .header("x-csrf-token", self.csrf().await);
        self.send(req, file.into()).await
    }

    /// Imports an export; gives what became of each list.
    async fn import_export(&mut self, export: &Value) -> Vec<Value> {
        let res = self.import("", export.to_string()).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        res.json()["lists"].as_array().unwrap().clone()
    }

    /// Sends the import form.
    async fn import_form(&mut self, fields: &[(&str, &str)]) -> Res {
        let mut body = String::new();
        for (name, value) in fields {
            let file = if *name == "file" {
                "; filename=\"f\""
            } else {
                ""
            };
            body += &format!(
                "--XX\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\n\r\n{value}\r\n"
            );
        }
        body += "--XX--\r\n";
        let req = Request::post("/settings/import")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XX");
        self.send(req, Body::from(body)).await
    }
}

/// The counts of an imported list: added, known, sources, invalid.
fn counts(list: &Value) -> [i64; 4] {
    ["added", "known", "sources", "invalid"].map(|k| list[k].as_i64().unwrap())
}

/// An export without what is new on each instance: ids, and the times that are not kept.
fn portable(export: &Value) -> Value {
    let mut lists = export["lists"].clone();
    for list in lists.as_array_mut().unwrap() {
        let list = list.as_object_mut().unwrap();
        list.retain(|k, _| k != "id" && k != "created_at");
        for source in list["sources"].as_array_mut().unwrap() {
            source.as_object_mut().unwrap().remove("created_at");
        }
        let items = list["items"].as_array_mut().unwrap();
        for item in items.iter_mut() {
            let item = item.as_object_mut().unwrap();
            item.retain(|k, _| k != "id" && k != "updated_at");
        }
        items.sort_by_key(|i| i["url"].to_string());
    }
    lists
}

/// A bookmarks file of links, each an address and a title.
fn bookmarks(links: &[(&str, &str)]) -> String {
    let links: String = links
        .iter()
        .map(|(url, title)| format!("<DT><A HREF=\"{url}\" TAGS=\"Web,b\">{title}</A>\n"))
        .collect();
    format!("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<H1>Bookmarks</H1>\n<DL><p>\n{links}</DL><p>")
}

#[tokio::test]
async fn an_export_moves_to_another_instance() {
    let old = state(Config::default()).await;
    let app = router(old.clone());
    let mut alice = setup(&app).await;
    let papers = alice
        .create_list(
            json!({"name": "Papers", "description": "To cite", "icon": "brain",
            "ttl_high_days": 40, "ttl_low_days": 3}),
        )
        .await;
    let blogs = alice.create_list(json!({"name": "Blogs"})).await;
    old.fetcher.serve(FEED, feed(&down_from(2)));
    let source = json!({"url": FEED, "importance": "high", "tags": ["blog"]});
    let res = alice.add_source(&blogs, source).await;
    assert_eq!(res.status, StatusCode::CREATED);
    check(&old).await;
    add(&mut alice, &papers, "Expired", "low").await;
    add(&mut alice, &papers, "Must", "must").await;
    add(&mut alice, &papers, "Plain", "normal").await;
    let snoozed = add(&mut alice, &papers, "Snoozed", "normal").await;
    let read = add(&mut alice, &papers, "Read", "high").await;
    let starred = add(&mut alice, &papers, "Starred", "normal").await;
    // Its address stands for its title, over the length one can have.
    let long = format!("https://example.org/{}", "x".repeat(700));
    alice.add_item(&papers, json!({"url": long})).await;
    old.clock.advance(days(5));
    alice
        .put_status(&snoozed, json!({"status": "unread"}))
        .await;
    alice.set_status(&read, "not_interesting").await;
    alice.favourite(&starred, true).await;
    alice.note(&starred, "Mine").await;
    let until = self::day(&old, 8);
    alice.focus(&papers, "With code", &until).await;
    // The export is made during a break, and imported on an instance that knows of none.
    let day = day(&old, 10);
    alice.away_until(&day).await;
    let export = alice.export().await;
    let list = exported(&export, &papers);
    assert_eq!(titled(list, "Expired")["reason"], "expired");
    assert_eq!(titled(list, "Snoozed")["snoozes"], 1);
    assert_ne!(
        titled(list, "Plain")["deadline"],
        titled(list, "Plain")["expires_at"]
    );

    let new = state(Config::default()).await;
    new.clock
        .advance(old.clock.now().duration_since(new.clock.now()));
    let mut moved = setup(&router(new.clone())).await;
    let done = moved.import_export(&export).await;
    // The list of the first login goes on.
    let created: Vec<&Value> = done.iter().map(|l| &l["created"]).collect();
    assert_eq!(created, [false, true, true]);
    assert_eq!(counts(&done[1]), [7, 0, 0, 0]);
    assert_eq!(counts(&done[2]), [2, 0, 1, 0]);
    let back = moved.export().await;
    assert_eq!(back["lists"][1]["focuses"][0]["text"], "With code");
    assert_eq!(portable(&back), portable(&export));

    // Again: nothing twice.
    let done = moved.import_export(&export).await;
    assert_eq!(counts(&done[1]), [0, 7, 0, 0]);
    assert_eq!(counts(&done[2]), [0, 2, 0, 0]);
    assert_eq!(portable(&moved.export().await), portable(&export));

    // Its own instance knows the lists by id, whatever their names, and leaves changes alone.
    let patch = json!({"name": "Renamed"});
    let uri = format!("/api/v1/lists/{papers}");
    alice.json(Method::PATCH, &uri, patch, true).await;
    alice.note(&starred, "Changed").await;
    let done = alice.import_export(&export).await;
    assert_eq!(done[1]["id"], json!(papers));
    assert_eq!(done[1]["name"], "Renamed");
    assert_eq!(counts(&done[1]), [0, 7, 0, 0]);
    assert_eq!(alice.item(&starred).await["note"], "Changed");
}

#[tokio::test]
async fn deleted_items_come_back_with_their_deadline_during_a_break() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let item = add(&mut alice, &list, "One", "normal").await;
    state.clock.advance(days(2));
    let day = day(&state, 10);
    alice.away_until(&day).await;
    let deadline = alice.deadline(&item).await;
    let export = alice.export().await;
    let uri = format!("/api/v1/items/{item}");
    alice.json(Method::DELETE, &uri, json!(null), true).await;
    alice.import_export(&export).await;
    let back = alice.export().await;
    let back = titled(exported(&back, &list), "One");
    assert_eq!(time(&back["deadline"]), deadline);
}

#[tokio::test]
async fn an_export_goes_into_the_lists_i_can_edit() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let viewed = alice.create_list(json!({"name": "Viewed"})).await;
    let edited = alice.create_list(json!({"name": "Edited"})).await;
    let mut bob = bob(&app, &state, &viewed, "viewer").await;
    alice.add_member(&edited, "bob", "editor").await;
    let item = |name: &str| {
        json!({"id": "x", "url": format!("https://example.org/{name}"), "title": name,
            "type": "article", "importance": "must", "tags": [], "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z", "status": "unread", "favourite": false})
    };
    let source = json!({"url": FEED, "name": "Blog", "importance": "low", "tags": [],
        "created_at": "2026-01-01T00:00:00Z"});
    let bad = json!({"url": "file:///etc/passwd", "name": "Bad", "importance": "low", "tags": [],
        "created_at": "2026-01-01T00:00:00Z"});
    let mut script = item("s");
    script["url"] = json!("javascript:alert(1)");
    let mut endless = item("e");
    endless["importance"] = json!("low");
    // From 0.2.0: without the version of délire, or of an item's snoozes in 0.1.0.
    let export = json!({"version": 1, "exported_at": "2026-01-01T00:00:00Z", "lists": [
        {"id": viewed, "name": "Other", "items": [item("a")], "sources": [source]},
        {"id": "gone", "name": "Edited", "items": [item("b"), script, endless, 3],
            "sources": [source]},
        {"id": "gone too", "name": "Edited", "items": [item("c")], "sources": [source, bad, source]},
    ]});
    let done = bob.import_export(&export).await;
    assert_eq!(done[0]["read_only"], true);
    assert_eq!(done[0]["name"], "Viewed");
    assert_eq!(counts(&done[0]), [0, 0, 0, 0]);
    // I am no owner of it: its feeds are not mine to add.
    assert_eq!(done[1]["id"], json!(edited));
    assert_eq!(counts(&done[1]), [1, 0, 0, 3]);
    // Two lists of one name stay two.
    assert_eq!(done[2]["created"], true);
    assert_eq!(counts(&done[2]), [1, 0, 1, 1]);
    assert_eq!(alice.sources(&edited).await, json!([]));
    assert_eq!(alice.titles(&viewed, "date").await, Vec::<String>::new());
}

#[tokio::test]
async fn an_import_cannot_break_the_queue() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let item = |name: &str, expires: &str, deadline: &str| {
        json!({"id": "x", "url": format!("https://example.org/{name}"), "title": name,
            "type": "article", "importance": "low", "tags": [], "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z", "status": "unread", "favourite": false,
            "expires_at": expires, "deadline": deadline, "snoozes": i64::MAX})
    };
    let (far, near) = ("9999-12-30T00:00:00Z", day(&state, 5) + "T00:00:00Z");
    let export = json!({"version": 1, "lists": [{"id": "x", "name": "L", "items": [
        item("a", far, far), item("b", &near, far), item("c", &near, &near)]}]});
    let done = alice.import_export(&export).await;
    assert_eq!(counts(&done[0]), [1, 0, 0, 2]);
    let day = day(&state, 10);
    alice.away_until(&day).await;
    assert_eq!(alice.get("/").await.status, StatusCode::OK);
    let export = alice.export().await;
    let kept = id(titled(exported(&export, &id(&done[0])), "c"));
    let res = alice.put_status(&kept, json!({"status": "unread"})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
}

#[tokio::test]
async fn an_imported_feed_starts_like_a_new_one() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let export = json!({"version": 1, "lists": [{"id": "x", "name": "Blogs", "items": [],
        "sources": [{"url": FEED, "name": "Blog", "importance": "high", "tags": ["b"],
            "created_at": "2026-01-01T00:00:00Z"}]}]});
    let list = id(&alice.import_export(&export).await[0]);
    state.fetcher.serve(FEED, feed(&down_from(30)));
    check(&state).await;
    let five = ["T 26", "T 27", "T 28", "T 29", "T 30"];
    assert_eq!(alice.sorted_titles(&list).await, five);
    // Then as any other.
    state.fetcher.serve(FEED, feed(&down_from(40)));
    next_check(&state).await;
    assert_eq!(alice.sorted_titles(&list).await.len(), 15);
}

#[tokio::test]
async fn bookmarks_go_into_one_list() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice
        .create_list(json!({"name": "Links", "ttl_low_days": 3}))
        .await;
    alice.add_url(&list, "https://a.example/", "Mine").await;
    let file = bookmarks(&[
        ("https://a.example/?utm_source=x", "A"),
        ("https://b.example/", "B &amp; co"),
        ("https://b.example/#top", "B again"),
        ("javascript:alert(1)", "Script"),
        ("https://c.example/", ""),
    ]);
    let query = format!("?list_id={list}&importance=low");
    let res = alice.import(&query, file.clone()).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(counts(&res.json()["lists"][0]), [2, 2, 0, 1]);
    let export = alice.export().await;
    let b = titled(exported(&export, &list), "B & co");
    assert_eq!(b["importance"], "low");
    assert_eq!(b["tags"], json!(["web", "b"]));
    assert_eq!(time(&b["created_at"]), state.clock.now());
    assert_eq!(time(&b["deadline"]), state.clock.now() + days(3));
    titled(exported(&export, &list), "https://c.example/");

    // Refusals.
    let status =
        async |who: &mut Browser, query: &str| who.import(query, file.clone()).await.status;
    assert_eq!(
        status(&mut alice, "").await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        status(&mut alice, "?list_id=no").await,
        StatusCode::NOT_FOUND
    );
    let mut bob = bob(&app, &state, &list, "viewer").await;
    assert_eq!(status(&mut bob, &query).await, StatusCode::FORBIDDEN);
    let mut nobody = Browser::new(&app);
    assert_eq!(status(&mut nobody, &query).await, StatusCode::UNAUTHORIZED);
    let req = Request::post(format!("/api/v1/import{query}"));
    let res = alice.send(req, Body::from(file.clone())).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.import(&query, vec![b' '; (20 << 20) + 1]).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(res.json()["error"].as_str().unwrap().contains("20 MB"));
    let newer = r#"{"version": 2, "delire_version": "9.1.0"}"#;
    let res = alice.import("", newer).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.json()["error"].as_str().unwrap().contains("9.1.0"));
}

#[tokio::test]
async fn the_import_page_takes_a_file() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    assert!(alice.get("/").await.body.contains("/settings/import"));
    let settings = alice.get("/settings").await.body;
    assert!(settings.contains(r#"href="/settings/import""#));
    let list = alice.create_list(json!({"name": "Links"})).await;
    let page = alice.get("/settings/import").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(r#"enctype="multipart/form-data""#));
    assert!(page.body.contains(&format!(r#"<option value="{list}""#)));

    let file = bookmarks(&[("https://a.example/", "A"), ("place:x", "B")]);
    let csrf = alice.csrf().await;
    let fields = [
        ("csrf", csrf.as_str()),
        ("list_id", &list),
        ("importance", "must"),
        ("file", &file),
    ];
    let res = alice.import_form(&fields).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(
        res.body.contains("1 added, 1 could not be imported"),
        "{}",
        res.body
    );
    let export = alice.export().await;
    assert_eq!(titled(exported(&export, &list), "A")["importance"], "must");

    let export = export.to_string();
    let res = alice
        .import_form(&[("csrf", &csrf), ("source", "delire"), ("file", &export)])
        .await;
    assert!(
        res.body.contains("0 added, 1 already there"),
        "{}",
        res.body
    );
    let res = alice
        .import_form(&[("csrf", &csrf), ("file", "hello")])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("neither a délire export"), "{}", res.body);
    let large = " ".repeat(20 << 20);
    let res = alice
        .import_form(&[("csrf", &csrf), ("file", &large)])
        .await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(res.body.contains("over 20 MB"));

    // Each source takes its own files, and the choices stay.
    let choice = |code| format!(r#"value="{code}" data-accept="#);
    for (source, file, error) in [
        ("bookmarks", &export, "Choose délire as the source"),
        ("delire", &file, "Choose Bookmarks as the source"),
    ] {
        let fields = [
            ("csrf", csrf.as_str()),
            ("source", source),
            ("list_id", &list),
            ("importance", "low"),
            ("file", file),
        ];
        let res = alice.import_form(&fields).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(res.body.contains(error), "{}", res.body);
        let (_, input) = res.body.split_once(&choice(source)).unwrap();
        assert!(input.split('>').next().unwrap().ends_with(" checked"));
        assert!(res.body.contains(&format!(r#"value="{list}" selected"#)));
        assert!(res.body.contains(r#"value="low" checked"#));
    }
    let res = alice
        .import_form(&[("csrf", &csrf), ("source", "pocket"), ("file", &file)])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // The token first, and the right one.
    for fields in [
        &[("file", file.as_str()), ("csrf", &csrf)][..],
        &[("csrf", "wrong"), ("file", &file)],
        &[("file", &file)],
    ] {
        let res = alice.import_form(fields).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }

    // Without a list to add to, a délire export still brings its own.
    let deleted = sqlx::query("DELETE FROM lists").execute(&state.db).await;
    assert!(deleted.unwrap().rows_affected() > 0);
    let page = alice.get("/settings/import").await.body;
    assert!(page.contains("you have none that you can add to"));
    assert!(!page.contains(r#"name="importance""#));
    let fields = [
        ("csrf", csrf.as_str()),
        ("source", "bookmarks"),
        ("file", &file),
    ];
    let res = alice.import_form(&fields).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = [
        ("csrf", csrf.as_str()),
        ("source", "delire"),
        ("file", &export),
    ];
    let res = alice.import_form(&fields).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("new list"), "{}", res.body);
}

/// The cells of the statistics row that starts with `name`, separated by spaces.
fn stats_row(body: &str, name: &str) -> Option<String> {
    body.split("<tr").skip(1).find_map(|row| {
        let row = row.split_once('>')?.1.split("</tr>").next()?;
        let text: Vec<&str> = row
            .split('<')
            .filter_map(|part| part.split_once('>').map_or(Some(part), |(_, t)| Some(t)))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();
        (text[0] == name).then(|| text[1..].join(" ").replace('\u{a0}', " "))
    })
}

impl Browser {
    /// Adds an item titled `title` to `list`; returns its id.
    async fn add_for_stats(&mut self, list: &str, title: &str, more: Value) -> String {
        let mut item = json!({"url": format!("https://example.org/{title}"), "title": title});
        item.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let res = self.add_item(list, item).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        id(&res.json())
    }

    async fn star(&mut self, id: &str) {
        let uri = format!("/api/v1/items/{id}/favourite");
        let res = self
            .json(Method::PUT, &uri, json!({"favourite": true}), true)
            .await;
        assert_eq!(res.status, StatusCode::OK);
    }

    /// The API's statistics of `list`: read, not interesting, expired and favourites, from must to
    /// low.
    async fn list_stats(&mut self, list: &str, since: &str) -> Vec<[i64; 4]> {
        let uri = format!("/api/v1/lists/{list}/stats?since={since}");
        let res = self.get(&uri).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        let rows = res.json();
        let rows = rows.as_array().unwrap();
        let importances: Vec<&str> = rows
            .iter()
            .map(|r| r["importance"].as_str().unwrap())
            .collect();
        assert_eq!(importances, ["must", "high", "normal", "low"]);
        let keys = ["read", "not_interesting", "expired", "favourite"];
        rows.iter()
            .map(|r| keys.map(|k| r[k].as_i64().unwrap()))
            .collect()
    }
}

#[tokio::test]
async fn my_statistics_tell_what_came_in_and_what_became_of_it() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let papers = alice.create_list(json!({"name": "Papers"})).await;
    let blogs = alice.create_list(json!({"name": "Blogs"})).await;
    assert!(alice.get("/stats").await.body.contains("Nothing came in"));

    let low = |minutes: i64| json!({"importance": "low", "read_minutes": minutes});
    let one = alice
        .add_for_stats(&papers, "one", json!({"read_minutes": 90}))
        .await;
    let two = alice.add_for_stats(&papers, "two", json!({})).await;
    let gone = alice.add_for_stats(&papers, "gone", low(30)).await;
    let kept = alice.add_for_stats(&papers, "kept", low(5)).await;
    let nope = alice.add_for_stats(&papers, "nope", json!({})).await;
    // In two lists: one read in both, one that expires in one and stays in the other.
    let both = alice.add_for_stats(&papers, "both", low(20)).await;
    let again = alice.add_for_stats(&blogs, "both", low(20)).await;
    alice.add_for_stats(&papers, "stays", low(10)).await;
    let must = json!({"importance": "must", "read_minutes": 10});
    alice.add_for_stats(&blogs, "stays", must).await;
    for id in [&one, &two, &both, &again] {
        alice.set_status(id, "read").await;
    }
    alice.set_status(&nope, "not_interesting").await;
    alice.star(&gone).await;
    state.clock.advance(days(4));
    alice.set_status(&kept, "unread").await;
    state.clock.advance(days(2));

    let row = |body: &str, name: &str| stats_row(body, name).unwrap_or_default();
    let body = alice.get("/stats").await.body;
    assert_eq!(row(&body, "All lists"), "7 2 h 35 min 3 1 h 50 min 1 1 1");
    assert_eq!(row(&body, "Papers"), "7 2 h 35 min 3 1 h 50 min 1 2 1");
    assert_eq!(row(&body, "Blogs"), "2 30 min 1 20 min 0 0 0");
    // Nothing there: not shown.
    assert_eq!(stats_row(&body, "Reading"), None);
    assert!(body.contains("without a length: 2 of those that came in, 1 of those read."));
    assert!(!body.contains("At least 3 times"));

    // Mine only, and the periods one click away: the month is the one shown.
    assert!(body.contains("<h1 class=\"page-title\">My statistics</h1>"));
    let current = |body: &str| {
        let (_, rest) = body.split_once(r#"" aria-current="page">Last "#)?;
        Some(rest.split_once('<')?.0.to_owned())
    };
    assert_eq!(current(&body).as_deref(), Some("month"));
    for period in ["quarter", "year"] {
        let (before, _) = body.split_once(&format!(">Last {period}<")).unwrap();
        let (_, link) = before.rsplit_once("href=\"").unwrap();
        let body = alice.get(link.trim_end_matches('"')).await.body;
        assert_eq!(current(&body).as_deref(), Some(period));
        assert_eq!(row(&body, "Blogs"), "2 30 min 1 20 min 0 0 0");
    }

    // The day it expired; the snoozed one does later.
    let on = |n: i64| {
        let day = day(&state, n);
        format!("/stats?from={day}&to={day}")
    };
    let (expired, today) = (on(-1), on(0));
    let body = alice.get(&expired).await.body;
    assert_eq!(current(&body), None);
    assert_eq!(row(&body, "All lists"), "0 0 min 0 0 min 0 1 1");
    assert_eq!(stats_row(&body, "Blogs"), None);
    assert!(alice.get(&today).await.body.contains("Nothing came in"));
    let later = on(3);
    state.clock.advance(days(4));
    let body = alice.get(&later).await.body;
    assert_eq!(row(&body, "Papers"), "0 0 min 0 0 min 0 1 0");

    // Back in my queue, it is no longer read.
    alice.set_status(&one, "unread").await;
    let body = alice.get("/stats").await.body;
    assert_eq!(row(&body, "All lists"), "7 2 h 35 min 2 20 min 1 2 1");

    // Both days are kept as typed when refused.
    let res = alice.get("/stats?from=2027-02-02&to=2027-02-01").await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Give days as YYYY-MM-DD"));
    assert!(res.body.contains(r#"value="2027-02-02""#));
    assert_eq!(stats_row(&res.body, "All lists"), None);
    let res = Browser::new(&app).get("/stats").await;
    assert_eq!(res.location(), "/login");
}

#[tokio::test]
async fn my_statistics_point_out_lists_that_take_in_far_more_than_i_read() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let mut ids = Vec::new();
    for n in 0..10 {
        assert!(!alice.get("/stats").await.body.contains("At least 3 times"));
        ids.push(alice.add_for_stats(&list, &n.to_string(), json!({})).await);
    }
    for id in &ids[..4] {
        assert!(alice.get("/stats").await.body.contains("At least 3 times"));
        alice.set_status(id, "read").await;
    }
    assert!(!alice.get("/stats").await.body.contains("At least 3 times"));
}

#[tokio::test]
async fn my_statistics_start_when_i_join_a_list() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let private = alice.create_list(json!({"name": "Private"})).await;
    alice.add_for_stats(&private, "secret", json!({})).await;
    alice
        .add_for_stats(&list, "low", json!({"importance": "low"}))
        .await;
    alice.add_for_stats(&list, "normal", json!({})).await;
    state.clock.advance(days(6));
    add_user(&state, "bob", PASSWORD).await;
    let members = format!("/api/v1/lists/{list}/members");
    let new = json!({"email": mail("bob"), "permission": "viewer"});
    let res = alice.json(Method::POST, &members, new, true).await;
    assert!(res.status.is_success(), "{}", res.body);
    let mut bob = Browser::new(&app);
    bob.login("bob", PASSWORD).await;

    // What had expired never was in his queue; the rest came in as he joined.
    let today = format!("/stats?from={}", day(&state, 0));
    let body = bob.get(&today).await.body;
    let papers = stats_row(&body, "Papers").unwrap();
    assert_eq!(papers, "1 0 min 0 0 min 0 0 0");
    assert!(!body.contains("Private"));
    let body = alice.get("/stats").await.body;
    let papers = stats_row(&body, "Papers").unwrap();
    assert_eq!(papers, "2 0 min 0 0 min 0 1 0");
}

#[tokio::test]
async fn list_statistics_count_each_item_once_for_all_members() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let other = alice.create_list(json!({"name": "Other"})).await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let high = json!({"importance": "high"});
    let read = alice.add_for_stats(&list, "read", high.clone()).await;
    let nope = alice.add_for_stats(&list, "nope", high).await;
    let low = json!({"importance": "low"});
    alice.add_for_stats(&list, "gone", low).await;
    let must = json!({"importance": "must"});
    let star = alice.add_for_stats(&list, "star", must).await;
    let start = state.clock.now();
    state.clock.advance(days(1));
    alice.set_status(&read, "not_interesting").await;
    bob.set_status(&read, "read").await;
    bob.set_status(&nope, "not_interesting").await;
    bob.star(&star).await;
    // Expired for Bob only: Alice is away.
    alice.away_until(&day(&state, 3)).await;
    state.clock.advance(days(5));
    let mut expected = vec![[0, 0, 0, 1], [1, 1, 0, 0], [0; 4], [0; 4]];
    assert_eq!(alice.list_stats(&list, "").await, expected);
    state.clock.advance(days(3));
    expected[3][2] = 1;
    assert_eq!(bob.list_stats(&list, "").await, expected);
    assert_eq!(bob.list_stats(&list, &start.to_string()).await, expected);

    // Its page says the same to a viewer.
    let page = format!("/lists/{list}");
    let body = bob.get(&page).await.body;
    for (name, cells) in ["Must", "High", "Normal", "Low"].iter().zip(&expected) {
        let cells = cells.map(|n| n.to_string()).join(" ");
        assert_eq!(stats_row(&body, name), Some(cells), "{name}");
    }

    // From a moment on: that included, and stars of what came in or left since.
    let left = start + days(1);
    let since =
        async |bob: &mut Browser, at: jiff::Timestamp| bob.list_stats(&list, &at.to_string()).await;
    expected[0][3] = 0;
    assert_eq!(since(&mut bob, left).await, expected);
    expected[1] = [0; 4];
    let after = left + jiff::SignedDuration::from_secs(1);
    assert_eq!(since(&mut bob, after).await, expected);
    assert_eq!(since(&mut bob, state.clock.now()).await, [[0; 4]; 4]);

    // On another list, it is no longer this one's.
    let uri = format!("/api/v1/items/{read}");
    let to = json!({ "list_id": other });
    alice.json(Method::PATCH, &uri, to, true).await;
    assert_eq!(bob.list_stats(&list, "").await[1], [0, 1, 0, 0]);

    // Only its members, with a token or not.
    let stats = |list: &str| format!("/api/v1/lists/{list}/stats");
    for uri in [stats(&other), stats("nope"), format!("/lists/{other}")] {
        assert_eq!(bob.get(&uri).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
    let token = bob.new_token(json!({"name": "agent"})).await;
    for (list, status) in [(&list, StatusCode::OK), (&other, StatusCode::NOT_FOUND)] {
        let res = bearer(&app, Method::GET, &stats(list), &token, None).await;
        assert_eq!(res.status, status);
    }
    let res = get(app.clone(), &stats(&list)).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    let res = bob.get(&format!("{}?since=yesterday", stats(&list))).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.json()["error"], "Invalid since date.");
}

impl Browser {
    /// Sets a focus on `list` through the API; returns it.
    async fn focus(&mut self, list: &str, text: &str, last_day: &str) -> Value {
        let uri = format!("/api/v1/lists/{list}/focuses");
        let focus = json!({"text": text, "last_day": last_day});
        let res = self.json(Method::POST, &uri, focus, true).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        res.json()
    }

    /// The texts of the focuses of `list`, from the API.
    async fn focuses(&mut self, list: &str) -> Vec<String> {
        let one = self.get(&format!("/api/v1/lists/{list}")).await.json();
        let all = self.get("/api/v1/lists").await.json();
        let same = all.as_array().unwrap().iter().find(|l| l["id"] == list);
        assert_eq!(same.unwrap()["focuses"], one["focuses"]);
        let focuses = one["focuses"].as_array().unwrap();
        let text = |f: &Value| f["text"].as_str().unwrap().to_owned();
        focuses.iter().map(text).collect()
    }

    async fn live_in(&mut self, zone: &str) {
        let zone = json!({"timezone": zone});
        let res = self.json(Method::PATCH, "/api/v1/me", zone, true).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    }
}

#[tokio::test]
async fn owners_set_change_and_end_focuses() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    let other = alice.create_list(json!({"name": "Blogs"})).await;
    assert!(alice.focuses(&list).await.is_empty());

    // The first to end first; on the same day, the first set.
    let late = alice.focus(&list, " Late ", &day(&state, 9)).await;
    alice.focus(&list, "Soon", &day(&state, 2)).await;
    alice.focus(&list, "Soon too", &day(&state, 2)).await;
    assert_eq!(late["text"], "Late");
    assert_eq!(late["last_day"], day(&state, 9));
    let end = format!("{}T00:00:00Z", day(&state, 10));
    assert_eq!(late["ends_at"], end);
    assert_eq!(alice.focuses(&list).await, ["Soon", "Soon too", "Late"]);
    assert!(alice.focuses(&other).await.is_empty());

    let all = format!("/api/v1/lists/{list}/focuses");
    let uri = format!("{all}/{}", late["id"].as_str().unwrap());
    let first = json!({"last_day": day(&state, 0)});
    let res = alice.json(Method::PATCH, &uri, first, true).await;
    assert_eq!(res.json()["text"], "Late", "absent fields are kept");
    assert_eq!(alice.focuses(&list).await, ["Late", "Soon", "Soon too"]);
    let res = alice
        .json(Method::PATCH, &uri, json!({"text": "First"}), true)
        .await;
    assert_eq!(res.json()["last_day"], day(&state, 0));

    for bad in [
        json!({"text": " "}),
        json!({"text": "x".repeat(501)}),
        json!({"last_day": "soon"}),
        json!({"last_day": ""}),
        json!({"last_day": day(&state, -1)}),
        json!({"last_day": day(&state, 366)}),
    ] {
        let res = alice.json(Method::PATCH, &uri, bad.clone(), true).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(res.json()["error"].is_string());
        let mut new = json!({"text": "x", "last_day": day(&state, 1)});
        let bad = bad.as_object().unwrap().clone();
        new.as_object_mut().unwrap().extend(bad);
        let res = alice.json(Method::POST, &all, new.clone(), true).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{new}");
    }
    let good = json!({"text": "x", "last_day": day(&state, 365)});
    // Another list's address does not reach it.
    let elsewhere = uri.replace(&list, &other);
    for method in [Method::PATCH, Method::DELETE] {
        let res = alice
            .json(method.clone(), &elsewhere, good.clone(), true)
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
        let res = alice.json(method, &uri, good.clone(), false).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    let res = alice.json(Method::POST, &all, good.clone(), false).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Members read them; only owners set them.
    add_user(&state, "carol", PASSWORD).await;
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    for permission in ["viewer", "editor"] {
        sqlx::query("UPDATE memberships SET permission = ? WHERE user_id = 'bob'")
            .bind(permission)
            .execute(&state.db)
            .await
            .unwrap();
        assert_eq!(bob.focuses(&list).await, ["First", "Soon", "Soon too"]);
        for (who, refused) in [
            (&mut bob, StatusCode::FORBIDDEN),
            (&mut carol, StatusCode::NOT_FOUND),
        ] {
            for (method, uri) in [
                (Method::POST, &all),
                (Method::PATCH, &uri),
                (Method::DELETE, &uri),
            ] {
                let res = who.json(method.clone(), uri, good.clone(), true).await;
                assert_eq!(res.status, refused, "{permission} {method}");
            }
            let page = uri.trim_start_matches("/api/v1");
            let form = [("text", "x"), ("last_day", &day(&state, 1))];
            for uri in [
                format!("/lists/{list}/focuses"),
                page.to_owned(),
                format!("{page}/end"),
            ] {
                assert_eq!(who.post(&uri, &form).await.status, refused, "{uri}");
            }
        }
    }

    // With an owner's token.
    let token = alice.new_token(json!({"name": "T"})).await;
    let req = Request::delete(&uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(app, req).await.status, StatusCode::NO_CONTENT);
    assert_eq!(alice.focuses(&list).await, ["Soon", "Soon too"]);
    let res = alice.json(Method::DELETE, &uri, json!({}), true).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_focus_ends_for_everyone_with_the_last_day_of_whoever_set_it() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "owner").await;
    alice.live_in("Pacific/Kiritimati").await;
    bob.live_in("Pacific/Honolulu").await;
    let zone = jiff::tz::TimeZone::get("Pacific/Kiritimati").unwrap();
    let today = state.clock.now().to_zoned_datetime(zone.clone()).date();
    let end = today.tomorrow().unwrap().to_zoned_datetime(zone).unwrap();

    // Today there, a day ahead of Bob, who reads his own day.
    let focus = alice.focus(&list, "Today", &today.to_string()).await;
    assert_eq!(time(&focus["ends_at"]), end.timestamp());
    let seen = &bob.get(&format!("/api/v1/lists/{list}")).await.json()["focuses"][0];
    assert_eq!(seen["ends_at"], focus["ends_at"]);
    let before = today.yesterday().unwrap().to_string();
    assert_eq!(seen["last_day"], before);

    // His form changes the text without moving the end, unless he picks another day.
    let id = focus["id"].as_str().unwrap();
    let uri = format!("/lists/{list}/focuses/{id}");
    let form = [("text", "Changed"), ("last_day", before.as_str())];
    let res = bob.post(&uri, &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let seen = &alice.get(&format!("/api/v1/lists/{list}")).await.json()["focuses"][0];
    assert_eq!(seen["text"], "Changed");
    assert_eq!(seen["ends_at"], focus["ends_at"]);
    // Nor does the API, for the day it gave him.
    let api = format!("/api/v1{uri}");
    let same = json!({"last_day": before});
    let res = bob.json(Method::PATCH, &api, same, true).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.json()["ends_at"], focus["ends_at"]);
    // Another day is his, and ends where he lives.
    let his = today.to_string();
    let res = bob
        .json(Method::PATCH, &api, json!({"last_day": his}), true)
        .await;
    let zone = jiff::tz::TimeZone::get("Pacific/Honolulu").unwrap();
    let later = today.tomorrow().unwrap().to_zoned_datetime(zone).unwrap();
    assert_eq!(time(&res.json()["ends_at"]), later.timestamp());
    let back = json!({"last_day": his});
    let res = alice.json(Method::PATCH, &api, back, true).await;
    assert_eq!(res.json()["ends_at"], focus["ends_at"]);
    // Alice moving house does not move it either.
    alice.live_in("Europe/Paris").await;
    let seen = &alice.get(&format!("/api/v1/lists/{list}")).await.json()["focuses"][0];
    assert_eq!(seen["ends_at"], focus["ends_at"]);

    // There until its very last second, then nowhere.
    let left = end.timestamp().duration_since(state.clock.now());
    state
        .clock
        .advance(left - jiff::SignedDuration::from_secs(1));
    for who in [&mut alice, &mut bob] {
        assert_eq!(who.focuses(&list).await, ["Changed"]);
    }
    state.clock.advance(jiff::SignedDuration::from_secs(1));
    for who in [&mut alice, &mut bob] {
        assert!(who.focuses(&list).await.is_empty());
        let page = who.get(&format!("/lists/{list}")).await.body;
        assert!(!page.contains("Changed"));
        assert!(!who.export().await.to_string().contains("Changed"));
        for method in [Method::PATCH, Method::DELETE] {
            let res = who.json(method, &api, json!({"text": "x"}), true).await;
            assert_eq!(res.status, StatusCode::NOT_FOUND);
        }
    }
    // The next one takes its place.
    let tomorrow = day(&state, 1);
    alice.focus(&list, "Next", &tomorrow).await;
    let kept: Vec<String> = sqlx::query_scalar("SELECT text FROM focuses")
        .fetch_all(&state.db)
        .await
        .unwrap();
    assert_eq!(kept, ["Next"]);
}

#[tokio::test]
async fn the_list_page_sets_changes_and_ends_focuses() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let uri = format!("/lists/{list}");
    let all = format!("{uri}/focuses");
    let until = day(&state, 3);
    assert!(alice.get(&uri).await.body.contains("Set a focus"));
    assert!(!bob.get(&uri).await.body.contains("Focus"));

    // Refused, what was typed stays, in a form left open.
    let bad = [("text", "Papers <b>"), ("last_day", "2020-01-01")];
    let res = alice.post(&all, &bad).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Give the last day as YYYY-MM-DD"));
    assert!(res.body.contains(r#"value="2020-01-01""#));
    assert!(res.body.contains(r#"<details class="fold new" open>"#));
    assert!(!res.body.contains("Papers <b>") && res.body.contains("Papers &#60;b&#62;"));
    let good = [("text", "Papers <b>"), ("last_day", until.as_str())];
    let res = alice.post_raw(&all, &good).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = alice.post(&all, &good).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.location(), uri);

    let page = bob.get(&uri).await.body;
    assert!(page.contains("Papers &#60;b&#62;") && page.contains(&format!("Last day: {until}")));
    assert!(!page.contains("/focuses"));
    let page = alice.get(&uri).await.body;
    assert!(page.contains(&format!("Last day: {until}")));
    let change = page.split(&format!(r#"action="{all}/"#)).nth(1).unwrap();
    let one = format!("{all}/{}", change.split('"').next().unwrap());

    let res = alice
        .post(&one, &[("text", ""), ("last_day", &until)])
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(res.body.contains("Say what to look for"));
    assert!(res.body.contains(r#"<details class="fold new">"#));
    let next = day(&state, 4);
    let res = alice
        .post(&one, &[("text", "Posts"), ("last_day", &next)])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let page = bob.get(&uri).await.body;
    assert!(page.contains("Posts") && page.contains(&format!("Last day: {next}")));
    for gone in ["first", "again"] {
        let res = alice.post(&format!("{one}/end"), &[]).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{gone}");
        assert!(!bob.get(&uri).await.body.contains("Focus"));
    }
    assert_eq!(alice.post(&one, &good).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_import_takes_the_focuses_of_new_lists_that_are_not_over() {
    let state = state(Config::default()).await;
    let mut alice = setup(&router(state.clone())).await;
    let mine = alice.create_list(json!({"name": "Mine"})).await;
    let focus = |text: &str, n: i64| {
        let ends_at = (state.clock.now() + days(n)).to_string();
        json!({"text": text, "ends_at": ends_at})
    };
    // Fractions of a second are dropped.
    let now = state.clock.now();
    let fraction = jiff::SignedDuration::from_millis(900);
    let split = (now + days(2) + fraction).to_string();
    let just_over = (now + fraction).to_string();
    let focuses = json!([
        focus("Later", 5),
        focus("Now", 1),
        focus("Over", 0),
        focus("Year", 366),
        focus("Far", 368),
        {"text": "Split", "ends_at": split},
        {"text": "Just over", "ends_at": just_over},
        focus("", 1),
        {"text": "When?", "ends_at": "soon"},
        "bad",
    ]);
    let list =
        |id: &str, name: &str| json!({"id": id, "name": name, "items": [], "focuses": focuses});
    let export = json!({"version": 1, "lists": [list("x", "New"), list("y", "Mine")]});
    let done = alice.import_export(&export).await;
    assert_eq!(counts(&done[0]), [0, 0, 0, 4]);
    let new = done[0]["id"].as_str().unwrap();
    assert_eq!(alice.focuses(new).await, ["Now", "Split", "Later", "Year"]);
    let list = alice.get(&format!("/api/v1/lists/{new}")).await.json();
    assert_eq!(time(&list["focuses"][1]["ends_at"]), now + days(2));
    assert_eq!(done[1]["id"], json!(mine));
    assert!(alice.focuses(&mine).await.is_empty());
}

/// Makes OpenAlex know the paper with this DOI, when asked with `key` if there is one.
fn serve_paper(state: &AppState, doi: &str, key: Option<&str>, venue: &str, retracted: bool) {
    let url = openalex_url(doi);
    let url = key.map_or(url.clone(), |key| format!("{url} {key}"));
    let kind = match venue {
        "arXiv" => "repository",
        _ => "journal",
    };
    let work = json!({
        "doi": format!("https://doi.org/{doi}"),
        "title": "Tom & <i>Jerry</i>",
        "type": "article",
        "publication_year": 2020,
        "is_retracted": retracted,
        "primary_location": {"source": {"display_name": venue, "type": kind}},
        "authorships": [{"author": {"display_name": "Ada Lovelace"}}],
        "biblio": {"volume": "1", "issue": null, "first_page": "2", "last_page": "3"},
    });
    state.fetcher.serve(&url, work.to_string());
}

async fn look_up_waiting(state: &AppState) {
    assert!(delire::papers::look_up_waiting(state).await.unwrap());
}

#[tokio::test]
async fn an_arxiv_link_is_a_paper_unless_its_type_was_chosen() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = alice.create_list(json!({"name": "Papers"})).await;
    for (url, kind, got) in [
        ("https://arxiv.org/pdf/2001.00001v2", None, "paper"),
        ("https://doi.org/10.48550/arXiv.2001.00002", None, "paper"),
        // As the form sends it, untouched.
        ("https://arxiv.org/abs/2001.00003", Some("other"), "paper"),
        (
            "https://arxiv.org/abs/2001.00004",
            Some("article"),
            "article",
        ),
        ("https://arxiv.org/list/cs.CL/recent", None, "other"),
        ("https://doi.org/10.1000/book", None, "other"),
    ] {
        let res = alice
            .add_item(&list, json!({"url": url, "type": kind}))
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        assert_eq!(res.json()["type"], got, "{url}");
    }

    // From bookmarks and from a feed.
    let file = bookmarks(&[("https://arxiv.org/abs/2001.00005", "Bookmark")]);
    let res = alice.import(&format!("?list_id={list}"), file).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let link = "https://arxiv.org/abs/2001.00006".to_owned();
    let entries = feed(std::slice::from_ref(&link)).replace(&format!("/{link}"), &link);
    state.fetcher.serve(FEED, entries);
    let res = alice.add_source(&list, json!({ "url": FEED })).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
    check(&state).await;
    for id in ["2001.00005", "2001.00006"] {
        let uri = format!("/api/v1/lists/{list}/items?q=url:{id}");
        let items = alice.get(&uri).await.json();
        assert_eq!(items[0]["type"], "paper", "{items}");
    }

    // Other can be chosen afterwards, and stays after an export and import.
    let uri = format!("/api/v1/lists/{list}/items?q=url:2001.00001");
    let first = id(&alice.get(&uri).await.json()[0]);
    let uri = format!("/api/v1/items/{first}");
    let res = alice
        .json(Method::PATCH, &uri, json!({"type": "other"}), true)
        .await;
    assert_eq!(res.json()["type"], "other");
    let export = alice.export().await.to_string();
    alice.json(Method::DELETE, &uri, Value::Null, true).await;
    let res = alice.import("", export).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    let uri = format!("/api/v1/lists/{list}/items?q=url:2001.00001");
    assert_eq!(alice.get(&uri).await.json()[0]["type"], "other");
}

#[tokio::test]
async fn a_paper_is_looked_up_once_added() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    let doi = "10.48550/arXiv.2001.00001";
    serve_paper(&state, doi, None, "Acta & Co", false);

    // Adding does not wait for it.
    let new = json!({"url": "https://arxiv.org/pdf/2001.00001v2", "type": "paper"});
    let res = alice.add_item(&list, new).await;
    assert_eq!(res.status, StatusCode::CREATED);
    let paper = id(&res.json());
    let uri = format!("/items/{paper}");
    assert_eq!(alice.item(&paper).await["paper"]["state"], "waiting");
    assert!(alice.get(&uri).await.body.contains("Being looked up"));
    let before = alice.item(&paper).await["updated_at"].clone();

    look_up_waiting(&state).await;
    let bibtex = "@article{lovelace2020jerry,\n  author = {Ada Lovelace},\n  \
                  title = {Tom \\& Jerry},\n  journal = {Acta \\& Co},\n  year = {2020},\n  \
                  volume = {1},\n  pages = {2--3},\n  doi = {10.48550/arXiv.2001.00001},\n  \
                  eprint = {2001.00001},\n  archivePrefix = {arXiv}\n}";
    // Every member sees it.
    let item = bob.item(&paper).await;
    assert_eq!(
        item["paper"],
        json!({"state": "found", "doi": doi, "venue": "Acta & Co", "archive": false,
               "authors": ["Ada Lovelace"], "year": 2020, "retracted": false,
               "bibtex": bibtex, "looked_up_at": state.clock.now().to_string()})
    );
    assert_eq!(item["updated_at"], before);
    let page = bob.get(&uri).await.body;
    assert!(page.contains("Published in: Acta &#38; Co"), "{page}");
    assert!(page.contains("Ada Lovelace · 2020"), "{page}");
    assert!(page.contains("@article{lovelace2020jerry,"));
    assert!(!page.contains("Retracted"));

    // An archive is not where it was published.
    serve_paper(&state, "10.48550/arXiv.2001.00009", None, "arXiv", false);
    let new = json!({"url": "https://arxiv.org/abs/2001.00009"});
    let preprint = id(&alice.add_item(&list, new).await.json());
    look_up_waiting(&state).await;
    assert_eq!(alice.item(&preprint).await["paper"]["archive"], true);
    let page = alice.get(&format!("/items/{preprint}")).await.body;
    assert!(page.contains("On arXiv, an archive."), "{page}");
    assert!(!page.contains("Published in"));

    // Not in a list, and not on another type.
    let items = format!("/api/v1/lists/{list}/items?include=states");
    assert!(alice.get(&items).await.json()[0].get("paper").is_none());
    let new = json!({"url": "https://doi.org/10.1000/x"});
    let other = id(&alice.add_item(&list, new).await.json());
    assert!(alice.item(&other).await.get("paper").is_none());
    assert!(
        !alice
            .get(&format!("/items/{other}"))
            .await
            .body
            .contains("Paper details")
    );
}

#[tokio::test]
async fn an_abstract_is_the_summary_unless_somebody_wrote_one() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let head = r#"<title>Page</title><meta name="description" content="From the page">"#;
    let mut papers = Vec::new();
    for (name, words, summary) in [
        ("page", true, None),
        ("written", true, Some("Mine")),
        ("without", false, None),
        ("edited", true, None),
        ("older", true, None),
    ] {
        let url = format!("https://doi.org/10.1000/{name}");
        if name != "older" {
            state.fetcher.serve(&url, page(head, 1));
        }
        let mut work = json!({"is_retracted": false});
        if words {
            work["abstract_inverted_index"] =
                json!({"is": [1], "<i>This": [0], "it</i>": [2, 4], "or": [3]});
        }
        let doi = format!("10.1000/{name}");
        state.fetcher.serve(&openalex_url(&doi), work.to_string());
        let new = json!({"url": url, "type": "paper", "summary": summary});
        papers.push(id(&alice.add_item(&list, new).await.json()));
    }
    let uri = |n: usize| format!("/api/v1/items/{}", papers[n]);
    assert_eq!(alice.item(&papers[0]).await["summary"], "From the page");
    let edit = json!({"summary": "Edited"});
    alice.json(Method::PATCH, &uri(3), edit, true).await;
    // As added before papers were looked up.
    sqlx::query("DELETE FROM papers WHERE item_id = ?")
        .bind(&papers[4])
        .execute(&state.db)
        .await
        .unwrap();
    state.clock.advance(days(1));
    look_up_waiting(&state).await;
    for (n, summary) in [
        (0, json!("This is it or it")),
        (1, json!("Mine")),
        (2, json!("From the page")),
        (3, json!("Edited")),
        (4, Value::Null),
    ] {
        let item = alice.item(&papers[n]).await;
        assert_eq!(item["summary"], summary, "{n}");
        // Those who read what changed see it.
        let changed = time(&item["updated_at"]) == state.clock.now();
        assert_eq!(changed, n == 0, "{n}");
    }

    let refresh = async |alice: &mut Browser, n: usize| {
        let uri = format!("{}/refresh", uri(n));
        alice
            .json(Method::POST, &uri, Value::Null, true)
            .await
            .json()
    };
    let done = refresh(&mut alice, 4).await;
    assert_eq!(done["filled"], json!(["paper", "summary"]));
    assert_eq!(done["summary"], "This is it or it");
    // Nothing changes the second time, nor a summary that somebody wrote.
    assert_eq!(refresh(&mut alice, 4).await["filled"], json!([]));
    let done = refresh(&mut alice, 3).await;
    assert_eq!(
        (&done["filled"], &done["summary"]),
        (&json!([]), &json!("Edited"))
    );
}

#[tokio::test]
async fn a_paper_not_found_is_not_a_failed_lookup() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    state
        .fetcher
        .serve(&openalex_url("10.1000/down"), "<html>Try later</html>");
    serve_paper(&state, "10.1000/bad", None, "Acta", true);
    let mut papers = Vec::new();
    for url in [
        "https://doi.org/10.1000/none",
        "https://doi.org/10.1000/down",
        "https://doi.org/10.1000/bad",
        "https://example.org/paper.pdf",
    ] {
        let new = json!({"url": url, "type": "paper"});
        papers.push(id(&alice.add_item(&list, new).await.json()));
    }
    look_up_waiting(&state).await;
    for (paper, stand, said) in [
        (
            &papers[0],
            "not_found",
            "Not found: OpenAlex has no paper with the DOI 10.1000/none.",
        ),
        (&papers[1], "failed", "The lookup failed"),
        (&papers[2], "found", "Retracted: this paper was withdrawn"),
        (&papers[3], "no_id", "its address has no arXiv id or DOI"),
    ] {
        let details = &alice.item(paper).await["paper"];
        assert_eq!(details["state"], stand);
        let retracted = if stand == "found" {
            json!(true)
        } else {
            Value::Null
        };
        assert_eq!(details["retracted"], retracted);
        let page = alice.get(&format!("/items/{paper}")).await.body;
        assert!(page.contains(said), "{said}");
    }

    // Refresh tries again.
    serve_paper(&state, "10.1000/down", None, "Acta", false);
    let uri = format!("/items/{}", papers[1]);
    let res = alice
        .post(&format!("{uri}/refresh"), &[("note", "Typed.")])
        .await;
    assert_eq!(res.location(), uri);
    assert!(
        alice
            .get(&uri)
            .await
            .body
            .contains("Filled in: paper details.")
    );
    let item = alice.item(&papers[1]).await;
    assert_eq!(
        (&item["paper"]["state"], &item["note"]),
        (&json!("found"), &json!("Typed."))
    );

    // A failure leaves what was found, and says so; a 404 is an answer.
    state.fetcher.serve(&openalex_url("10.1000/down"), "{}");
    alice.post(&format!("{uri}/refresh"), &[]).await;
    let page = alice.get(&uri).await.body;
    assert!(page.contains("The paper could not be looked up."), "{page}");
    assert_eq!(alice.item(&papers[1]).await["paper"], item["paper"]);
    let Fetcher::Stub(pages) = &state.fetcher else {
        unreachable!()
    };
    pages.lock().await.remove(&openalex_url("10.1000/down"));
    alice.post(&format!("{uri}/refresh"), &[]).await;
    let details = &alice.item(&papers[1]).await["paper"];
    assert_eq!(
        (&details["state"], &details["bibtex"]),
        (&json!("not_found"), &Value::Null)
    );
}

#[tokio::test]
async fn refresh_looks_up_older_papers() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    serve_paper(&state, "10.1000/x", None, "Acta", false);
    let new = json!({"url": "https://doi.org/10.1000/x", "type": "paper"});
    let paper = id(&alice.add_item(&list, new).await.json());
    // As added before papers were looked up.
    sqlx::query("DELETE FROM papers")
        .execute(&state.db)
        .await
        .unwrap();
    look_up_waiting(&state).await;
    assert_eq!(alice.item(&paper).await["paper"]["state"], "never");

    let page = format!("/items/{paper}");
    let uri = format!("{page}/refresh");
    let mut bob = bob(&app, &state, &list, "viewer").await;
    assert!(!bob.get(&page).await.body.contains(&uri));
    assert_eq!(bob.post(&uri, &[]).await.status, StatusCode::FORBIDDEN);
    add_user(&state, "carol", PASSWORD).await;
    let mut carol = Browser::new(&app);
    carol.login("carol", PASSWORD).await;
    assert_eq!(carol.post(&uri, &[]).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        alice.post_raw(&uri, &[]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(alice.item(&paper).await["paper"]["state"], "never");
    alice.post(&uri, &[]).await;
    assert_eq!(alice.item(&paper).await["paper"]["state"], "found");
}

#[tokio::test]
async fn the_details_follow_the_type() {
    let state = state(Config::default()).await;
    let mut alice = setup(&router(state.clone())).await;
    let list = default_list(&state, "alice").await;
    let there = alice.create_list(json!({"name": "There"})).await;
    serve_paper(&state, "10.1000/x", None, "Acta", false);
    let new = json!({"url": "https://doi.org/10.1000/x"});
    let item = id(&alice.add_item(&list, new).await.json());
    let uri = format!("/api/v1/items/{item}");

    // It becomes a paper: looked up, by itself.
    alice
        .json(Method::PATCH, &uri, json!({"type": "paper"}), true)
        .await;
    assert_eq!(alice.item(&item).await["paper"]["state"], "waiting");
    look_up_waiting(&state).await;
    let found = alice.item(&item).await["paper"].clone();
    assert_eq!(found["venue"], "Acta");
    // Another edit, or a move, keeps the details.
    let patch = json!({"title": "New", "list_id": there});
    alice.json(Method::PATCH, &uri, patch, true).await;
    assert_eq!(alice.item(&item).await["paper"], found);
    // No longer a paper: forgotten, not hidden.
    alice
        .json(Method::PATCH, &uri, json!({"type": "article"}), true)
        .await;
    assert!(alice.item(&item).await.get("paper").is_none());
    alice
        .json(Method::PATCH, &uri, json!({"type": "paper"}), true)
        .await;
    assert_eq!(alice.item(&item).await["paper"]["state"], "waiting");

    // An export leaves them out; an import looks its papers up.
    look_up_waiting(&state).await;
    let export = alice.get("/api/v1/export").await;
    assert!(!export.body.contains("Acta"));
    alice.json(Method::DELETE, &uri, json!({}), true).await;
    alice.import_export(&export.json()).await;
    let items = alice
        .get(&format!("/api/v1/lists/{there}/items"))
        .await
        .json();
    let item = id(&items[0]);
    assert_eq!(alice.item(&item).await["paper"]["state"], "waiting");
    look_up_waiting(&state).await;
    assert_eq!(alice.item(&item).await["paper"]["venue"], "Acta");
}

#[tokio::test]
async fn the_openalex_key_is_used_and_never_given_back() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    let list = default_list(&state, "alice").await;
    let log = Log::capture();
    let form = |key: &'static str| {
        [
            ("name", "délire"),
            ("ttl_high_days", "30"),
            ("ttl_normal_days", "14"),
            ("ttl_low_days", "5"),
            ("openalex_key", key),
        ]
    };
    for (key, venue) in [
        (None, "No key"),
        (Some("k3y-one"), "One"),
        (Some("k3y-two"), "Two"),
    ] {
        serve_paper(&state, "10.1000/x", key, venue, false);
    }
    let new = json!({"url": "https://doi.org/10.1000/x", "type": "paper"});
    let paper = id(&alice.add_item(&list, new).await.json());
    let asked_with = async |alice: &mut Browser| {
        alice.post(&format!("/items/{paper}/refresh"), &[]).await;
        alice.item(&paper).await["paper"]["venue"].clone()
    };
    assert_eq!(asked_with(&mut alice).await, "No key");

    let res = alice.post("/admin", &form(" k3y-one ")).await;
    assert_eq!(res.location(), "/admin?saved");
    assert_eq!(asked_with(&mut alice).await, "One");
    // A blank field keeps it, and so does the API without the field.
    alice.post("/admin", &form("")).await;
    alice.patch_settings(json!({"name": "x"})).await;
    assert_eq!(asked_with(&mut alice).await, "One");
    let res = alice
        .patch_settings(json!({"openalex_key": "k3y-two"}))
        .await;
    assert_eq!(res.json()["has_openalex_key"], true);
    assert!(!res.body.contains("k3y"));
    assert_eq!(asked_with(&mut alice).await, "Two");

    // Refused values are not repeated, and change nothing.
    for bad in ["k3y three", "k3y\nfour", "k3yé"] {
        let res = alice.post("/admin", &form(bad)).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!res.body.contains("k3y"));
    }
    let long = "k".repeat(201);
    for bad in ["", " ", &long] {
        let res = alice.patch_settings(json!({"openalex_key": bad})).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(asked_with(&mut alice).await, "Two");
    for uri in [
        "/admin",
        "/api/v1/admin/settings",
        "/api/v1/export",
        "/api/v1/me",
    ] {
        assert!(!alice.get(uri).await.body.contains("k3y"), "{uri}");
    }
    let page = alice.get("/admin").await.body;
    assert!(page.contains("A key is set."));

    // Too short to show any of it.
    assert!(page.contains(&format!("placeholder=\"{}\"", "*".repeat(16))));

    let res = alice.post("/admin/openalex-key/remove", &[]).await;
    assert!(res.body.contains("Key removed.") && !res.body.contains("A key is set."));
    assert_eq!(asked_with(&mut alice).await, "No key");
    assert!(!alice.get("/admin").await.body.contains("A key is set."));
    alice
        .patch_settings(json!({"openalex_key": "k3y-one"}))
        .await;
    let res = alice.patch_settings(json!({"openalex_key": null})).await;
    assert_eq!(res.json()["has_openalex_key"], false);
    assert_eq!(asked_with(&mut alice).await, "No key");

    let log = log.text();
    assert!(
        log.contains("has_openalex_key") && !log.contains("k3y"),
        "{log}"
    );
}

#[tokio::test]
async fn admins_recognise_and_test_the_openalex_key() {
    let state = state(Config::default()).await;
    let app = router(state.clone());
    let mut alice = setup(&app).await;
    const TEST: &str = "/admin/openalex-key/test";
    let url = openalex_url("10.48550/arXiv.1706.03762");
    state.fetcher.serve(&format!("{url} stored-k3y-1234"), "{}");
    for (key, status) in [("wrong", 401), ("busy", 429)] {
        let url = format!("{url} {key}");
        state.fetcher.fail(&url, Fault::Http(status));
    }
    // Without a key, there is nothing to test.
    assert!(!alice.get("/admin").await.body.contains(TEST));
    let res = alice.post(TEST, &[]).await;
    assert!(res.body.contains("up to 200 characters"));

    alice
        .patch_settings(json!({"openalex_key": "stored-k3y-1234"}))
        .await;
    let page = alice.get("/admin").await.body;
    assert!(page.contains("****1234\"") && !page.contains("k3y-1234"));
    for (typed, went) in [
        ("", "The key works."),
        ("wrong", "OpenAlex refuses this key."),
        ("busy", "The key could not be tested"),
        ("not a key", "up to 200 characters"),
    ] {
        let res = alice.post(TEST, &[("openalex_key", typed)]).await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(res.body.contains(went), "{typed}");
        // The one typed is not saved.
        assert!(res.body.contains("****1234\""), "{typed}");
    }

    let list = default_list(&state, "alice").await;
    let mut bob = bob(&app, &state, &list, "viewer").await;
    for uri in [TEST, "/admin/openalex-key/remove"] {
        assert_eq!(bob.post(uri, &[]).await.status, StatusCode::FORBIDDEN);
    }
    assert!(alice.get("/admin").await.body.contains("****1234\""));
}

#[tokio::test]
async fn lookups_go_on_after_too_many_requests_and_database_errors() {
    let state = state(Config::default()).await;
    let mut alice = setup(&router(state.clone())).await;
    let list = default_list(&state, "alice").await;
    let mut papers = Vec::new();
    for doi in ["10.1000/a", "10.1000/b"] {
        state.fetcher.fail(&openalex_url(doi), Fault::Http(429));
        let new = json!({"url": format!("https://doi.org/{doi}"), "type": "paper"});
        papers.push(id(&alice.add_item(&list, new).await.json()));
    }
    assert!(!delire::papers::look_up_waiting(&state).await.unwrap());
    for paper in &papers {
        assert_eq!(alice.item(paper).await["paper"]["state"], "waiting");
    }
    // Refresh does not wait: it says that it failed.
    alice
        .post(&format!("/items/{}/refresh", papers[1]), &[])
        .await;
    assert_eq!(alice.item(&papers[1]).await["paper"]["state"], "failed");

    // Nothing wakes the lookups again: they go on by themselves, once the database works too.
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        let sql = sqlx::AssertSqlSafe(sql);
        sqlx::query(sql).execute(&state.db).await.unwrap();
    };
    rename("papers", "broken").await;
    let log = Log::capture();
    let retry = std::time::Duration::from_millis(5);
    let lookups = tokio::spawn(delire::papers::keep_looking_up(state.clone(), retry));
    let logged = async |message: &str| {
        for _ in 0..1000 {
            if log.text().contains(message) {
                return;
            }
            tokio::time::sleep(retry).await;
        }
        panic!("{message} is not in {}", log.text());
    };
    logged("paper lookups failed").await;
    rename("broken", "papers").await;
    logged("too many requests to OpenAlex").await;
    serve_paper(&state, "10.1000/a", None, "Acta", false);
    logged("paper looked up").await;
    assert_eq!(alice.item(&papers[0]).await["paper"]["venue"], "Acta");
    lookups.abort();
}
