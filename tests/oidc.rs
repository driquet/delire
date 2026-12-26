//! OIDC login, against a stub provider on a loopback port that signs real tokens.

use std::sync::{Arc, Mutex};

use axum::{
    Form, Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode, header},
    routing::{get, post},
};
use delire::{
    app::{AppState, Clock, router},
    config::{AuthConfig, Config, OidcConfig},
    db,
    fetch::Fetcher,
};
use http_body_util::BodyExt;
use openidconnect::{
    AdditionalClaims, ClientSecret, IdToken, IdTokenClaims, JsonWebKeyId, PkceCodeChallenge,
    PkceCodeVerifier, PrivateSigningKey,
    core::{
        CoreGenderClaim, CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt;
use url::Url;

const CALLBACK: &str = "http://delire.test/login/oidc/callback";

#[derive(Debug, Serialize, Deserialize)]
struct Extra {
    groups: Option<Vec<String>>,
}

impl AdditionalClaims for Extra {}

type StubToken =
    IdToken<Extra, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm>;

/// The provider: what it answers next is in `next`.
#[derive(Clone)]
struct Idp {
    issuer: String,
    next: Arc<Mutex<Next>>,
}

#[derive(Default)]
struct Next {
    nonce: String,
    challenge: String,
    /// Claims for the ID token, on top of the required ones.
    id_token: Value,
    userinfo: Value,
    /// Publishes a key other than the one that signs.
    wrong_key: bool,
}

fn key(kid: &str) -> CoreRsaPrivateSigningKey {
    CoreRsaPrivateSigningKey::from_pem(
        include_str!("stub-idp.pem"),
        Some(JsonWebKeyId::new(kid.into())),
    )
    .unwrap()
}

impl Idp {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let idp = Idp {
            issuer: format!("http://{}", listener.local_addr().unwrap()),
            next: Arc::default(),
        };
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(Self::metadata))
            .route("/jwks", get(Self::jwks))
            .route("/token", post(Self::token))
            .route("/userinfo", get(Self::userinfo))
            .with_state(idp.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        idp
    }

    async fn metadata(State(idp): State<Idp>) -> Json<Value> {
        let at = |path: &str| format!("{}{path}", idp.issuer);
        Json(json!({
            "issuer": idp.issuer,
            "authorization_endpoint": at("/authorize"),
            "token_endpoint": at("/token"),
            "userinfo_endpoint": at("/userinfo"),
            "jwks_uri": at("/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
        }))
    }

    async fn jwks(State(idp): State<Idp>) -> Json<Value> {
        let mut jwks = serde_json::to_value(CoreJsonWebKeySet::new(vec![
            key("stub").as_verification_key(),
        ]))
        .unwrap();
        if idp.next.lock().unwrap().wrong_key {
            // Another modulus of the same size.
            let n = jwks["keys"][0]["n"].as_str().unwrap();
            let swapped: String = n.chars().rev().collect();
            jwks["keys"][0]["n"] = json!(format!("w{}", &swapped[1..]));
        }
        Json(jwks)
    }

    async fn token(
        State(idp): State<Idp>,
        headers: HeaderMap,
        Form(form): Form<Vec<(String, String)>>,
    ) -> (StatusCode, Json<Value>) {
        let field = |name: &str| {
            let found = form.iter().find(|(k, _)| k == name);
            found.map(|(_, v)| v.clone()).unwrap_or_default()
        };
        let next = idp.next.lock().unwrap();
        let verifier = PkceCodeVerifier::new(field("code_verifier"));
        let challenge = PkceCodeChallenge::from_code_verifier_sha256(&verifier);
        if challenge.as_str() != next.challenge
            || field("code") != "the-code"
            || field("redirect_uri") != CALLBACK
            // delire:s3cret
            || headers[header::AUTHORIZATION] != "Basic ZGVsaXJlOnMzY3JldA=="
        {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant" })),
            );
        }
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": idp.issuer, "aud": ["delire"], "iat": now, "exp": now + 60,
            "nonce": next.nonce,
        });
        let extra = next.id_token.as_object().unwrap().clone();
        claims.as_object_mut().unwrap().extend(extra);
        let claims: IdTokenClaims<Extra, CoreGenderClaim> = serde_json::from_value(claims).unwrap();
        let alg = CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256;
        let id_token = StubToken::new(claims, &key("stub"), alg, None, None).unwrap();
        (
            StatusCode::OK,
            Json(json!({
                "access_token": "access", "token_type": "Bearer", "id_token": id_token,
            })),
        )
    }

    async fn userinfo(State(idp): State<Idp>, headers: HeaderMap) -> Json<Value> {
        assert_eq!(headers[header::AUTHORIZATION], "Bearer access");
        Json(idp.next.lock().unwrap().userinfo.clone())
    }

    /// Who logs in next, with their groups in userinfo only.
    fn user(&self, sub: &str, username: &str, groups: &[&str]) {
        let mut next = self.next.lock().unwrap();
        next.id_token = json!({ "sub": sub });
        next.userinfo = json!({
            "sub": sub, "preferred_username": username, "name": format!("{username} Doe"),
            "email": format!("{username}@example.com"), "groups": groups,
        });
    }
}

struct Res {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

/// A browser: keeps its cookies.
struct Browser {
    app: Router,
    cookies: Vec<(String, String)>,
}

impl Browser {
    fn new(state: &AppState) -> Self {
        Browser {
            app: router(state.clone()),
            cookies: Vec::new(),
        }
    }

    async fn send(&mut self, req: axum::http::request::Builder, body: Body) -> Res {
        let jar: Vec<String> = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let req = req
            .header(header::COOKIE, jar.join("; "))
            .body(body)
            .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        for set in res.headers().get_all(header::SET_COOKIE) {
            let (pair, attrs) = set.to_str().unwrap().split_once(';').unwrap();
            let (k, v) = pair.split_once('=').unwrap();
            self.cookies.retain(|(name, _)| name != k);
            if !attrs.contains("Max-Age=0") {
                self.cookies.push((k.into(), v.into()));
            }
        }
        let status = res.status();
        let headers = res.headers().clone();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        Res {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    async fn get(&mut self, uri: &str) -> Res {
        self.send(Request::get(uri), Body::empty()).await
    }

    async fn post(&mut self, uri: &str, form: &[(&str, &str)]) -> Res {
        self.get("/about").await;
        let csrf = self.cookies.iter().find(|(k, _)| k == "delire_csrf");
        let csrf = csrf.unwrap().1.clone();
        let mut fields = form.to_vec();
        fields.push(("csrf", &csrf));
        let req =
            Request::post(uri).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        let body = serde_urlencoded::to_string(&fields).unwrap();
        self.send(req, Body::from(body)).await
    }

    /// Follows the login button to the provider; returns the callback's URL.
    async fn start_login(&mut self, idp: &Idp) -> String {
        let res = self.get("/login/oidc").await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
        let url = Url::parse(res.headers[header::LOCATION].to_str().unwrap()).unwrap();
        assert!(
            url.as_str()
                .starts_with(&format!("{}/authorize?", idp.issuer))
        );
        let param = |name: &str| {
            let found = url.query_pairs().find(|(k, _)| k == name);
            found.unwrap().1.into_owned()
        };
        assert_eq!(param("client_id"), "delire");
        assert_eq!(param("redirect_uri"), CALLBACK);
        assert_eq!(param("scope"), "openid profile groups");
        assert_eq!(param("code_challenge_method"), "S256");
        let mut next = idp.next.lock().unwrap();
        next.nonce = param("nonce");
        next.challenge = param("code_challenge");
        format!(
            "/login/oidc/callback?code=the-code&state={}",
            param("state")
        )
    }

    async fn login(&mut self, idp: &Idp) -> Res {
        let callback = self.start_login(idp).await;
        self.get(&callback).await
    }

    async fn me(&mut self) -> Value {
        serde_json::from_str(&self.get("/api/v1/me").await.body).unwrap()
    }
}

async fn instance(idp: &Idp, change: impl FnOnce(&mut AuthConfig)) -> AppState {
    let mut auth = AuthConfig {
        local: true,
        oidc: Some(OidcConfig {
            issuer: idp.issuer.clone(),
            client_id: "delire".into(),
            client_secret: Some(ClientSecret::new("s3cret".into())),
            client_secret_file: None,
            scopes: ["openid", "profile", "groups"].map(String::from).to_vec(),
            allowed_groups: Vec::new(),
            admin_groups: Vec::new(),
            auto_create_users: true,
        }),
    };
    change(&mut auth);
    let config = Config {
        public_url: Some("http://delire.test/".into()),
        auth,
        ..Config::default()
    };
    let mut state = AppState::new(db::memory().await.unwrap(), config);
    state.fetcher = Fetcher::stub();
    state.clock = Clock::frozen();
    state
}

/// Logs the user the provider has next in from a new browser, which must work.
async fn log_in(state: &AppState, idp: &Idp) -> Browser {
    let mut browser = Browser::new(state);
    let res = browser.login(idp).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let to = &res.headers[header::LOCATION];
    assert!(to == "/" || to == "/guide", "{to:?}");
    assert!(!browser.cookies.iter().any(|(k, _)| k == "delire_oidc"));
    browser
}

/// The same, for a login that must be refused with `status` and `message`.
async fn refused(state: &AppState, idp: &Idp, status: StatusCode, message: &str) {
    let mut browser = Browser::new(state);
    let res = browser.login(idp).await;
    assert_eq!(res.status, status);
    assert!(res.body.contains(message), "{}", res.body);
    assert!(!browser.cookies.iter().any(|(k, _)| k == "delire_session"));
}

async fn users(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn first_login_creates_the_account_and_the_first_is_admin() {
    let idp = Idp::start().await;
    let state = instance(&idp, |_| {}).await;
    let setup = Browser::new(&state).get("/setup").await;
    assert!(setup.body.contains("href=\"/login/oidc\""));

    idp.user("1", "alice", &[]);
    let mut alice = log_in(&state, &idp).await;
    let me = alice.me().await;
    assert_eq!(me["email"], "alice@example.com");
    assert_eq!(me["display_name"], "alice Doe");
    assert_eq!(me["role"], "admin");
    let lists: Value = serde_json::from_str(&alice.get("/api/v1/lists").await.body).unwrap();
    assert!(lists.to_string().contains("Reading"));
    // No password to change.
    let settings = alice.get("/settings/security").await;
    assert_eq!(settings.status, StatusCode::OK);
    assert!(!settings.body.contains("/settings/password"));

    idp.user("2", "bob", &[]);
    assert_eq!(log_in(&state, &idp).await.me().await["role"], "user");

    // The first login of an account opens the guide.
    idp.user("3", "carol", &[]);
    for to in ["/guide", "/"] {
        let res = Browser::new(&state).login(&idp).await;
        assert_eq!(res.headers[header::LOCATION], to);
    }

    // The subject identifies the account, not the email.
    idp.user("1", "renamed", &[]);
    let again = log_in(&state, &idp).await.me().await;
    assert_eq!(again["id"], me["id"]);
    assert_eq!(again["email"], "alice@example.com");
    assert_eq!(users(&state).await, 3);
}

#[tokio::test]
async fn groups_restrict_login_and_give_the_admin_role() {
    let idp = Idp::start().await;
    let state = instance(&idp, |auth| {
        let oidc = auth.oidc.as_mut().unwrap();
        oidc.allowed_groups = vec!["readers".into()];
        oidc.admin_groups = vec!["admins".into()];
    })
    .await;

    idp.user("1", "alice", &["admins"]);
    refused(&state, &idp, StatusCode::FORBIDDEN, "not in a group").await;
    assert_eq!(users(&state).await, 0);

    // The first account is admin whatever its groups, and stays so while it is the only one.
    idp.user("1", "alice", &["readers"]);
    for _ in 0..2 {
        assert_eq!(log_in(&state, &idp).await.me().await["role"], "admin");
    }

    idp.user("2", "bob", &["readers"]);
    assert_eq!(log_in(&state, &idp).await.me().await["role"], "user");
    // Groups in the ID token count as well.
    idp.next.lock().unwrap().id_token = json!({ "sub": "2", "groups": ["admins"] });
    assert_eq!(log_in(&state, &idp).await.me().await["role"], "admin");

    // With another admin around, the role follows the groups.
    idp.user("1", "alice", &["readers"]);
    assert_eq!(log_in(&state, &idp).await.me().await["role"], "user");

    // Leaving the allowed group stops the next login.
    idp.user("1", "alice", &[]);
    refused(&state, &idp, StatusCode::FORBIDDEN, "not in a group").await;
}

#[tokio::test]
async fn without_auto_creation_only_known_users_log_in() {
    let idp = Idp::start().await;
    let state = instance(&idp, |auth| {
        auth.oidc.as_mut().unwrap().auto_create_users = false;
    })
    .await;
    idp.user("1", "alice", &[]);
    assert_eq!(log_in(&state, &idp).await.me().await["role"], "admin");
    log_in(&state, &idp).await;
    idp.user("2", "bob", &[]);
    refused(&state, &idp, StatusCode::FORBIDDEN, "no account here").await;
    assert_eq!(users(&state).await, 1);
}

#[tokio::test]
async fn disabled_users_and_taken_emails_are_refused() {
    let idp = Idp::start().await;
    let state = instance(&idp, |_| {}).await;
    let mut local = Browser::new(&state);
    let form = [
        ("email", "alice@example.com"),
        ("password", "correct horse"),
        ("repeat", "correct horse"),
    ];
    let res = local.post("/setup", &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let settings = local.get("/settings/security").await;
    assert!(settings.body.contains("/settings/password"));

    idp.user("1", "Alice", &[]);
    refused(&state, &idp, StatusCode::FORBIDDEN, "already has your").await;
    idp.next.lock().unwrap().userinfo["email"] = json!("not an address");
    refused(&state, &idp, StatusCode::FORBIDDEN, "no email address").await;

    // Without a name of any kind, the start of the email address.
    idp.user("2", "", &[]);
    idp.next.lock().unwrap().userinfo =
        json!({ "sub": "2", "email": "Bob@example.com", "groups": [] });
    let bob = log_in(&state, &idp).await.me().await;
    assert_eq!(bob["email"], "bob@example.com");
    assert_eq!(bob["display_name"], "bob");
    sqlx::query("UPDATE users SET disabled_at = created_at WHERE email = 'bob@example.com'")
        .execute(&state.db)
        .await
        .unwrap();
    refused(&state, &idp, StatusCode::FORBIDDEN, "is disabled").await;
}

#[tokio::test]
async fn forged_or_failed_callbacks_are_refused() {
    let idp = Idp::start().await;
    let state = instance(&idp, |_| {}).await;
    idp.user("1", "alice", &[]);
    let failed = |res: Res| {
        assert_eq!(res.status, StatusCode::BAD_GATEWAY);
        assert!(res.body.contains("Single sign-on failed"), "{}", res.body);
    };

    // Another state, or a callback this browser never asked for.
    let mut browser = Browser::new(&state);
    browser.start_login(&idp).await;
    failed(
        browser
            .get("/login/oidc/callback?code=the-code&state=x")
            .await,
    );
    let callback = browser.start_login(&idp).await;
    failed(Browser::new(&state).get(&callback).await);
    failed(Browser::new(&state).get("/login/oidc/callback").await);

    // The provider says no.
    let denied = callback.replace("code=the-code", "error=access_denied");
    failed(browser.get(&denied).await);

    // Another nonce, PKCE challenge, audience, subject or key.
    let callback = browser.start_login(&idp).await;
    idp.next.lock().unwrap().nonce = "other".into();
    failed(browser.get(&callback).await);
    let callback = browser.start_login(&idp).await;
    idp.next.lock().unwrap().challenge = "other".into();
    failed(browser.get(&callback).await);
    idp.next.lock().unwrap().id_token = json!({ "sub": "1", "aud": ["other"] });
    failed(browser.login(&idp).await);
    idp.next.lock().unwrap().id_token = json!({ "sub": "2" });
    failed(browser.login(&idp).await);
    idp.next.lock().unwrap().id_token = json!({ "sub": "1" });
    idp.next.lock().unwrap().wrong_key = true;
    failed(browser.login(&idp).await);
    assert_eq!(users(&state).await, 0);

    idp.next.lock().unwrap().wrong_key = false;
    log_in(&state, &idp).await;
}

#[tokio::test]
async fn a_provider_that_is_down_shows_an_error() {
    let idp = Idp::start().await;
    // A port nothing listens on.
    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = gone.local_addr().unwrap();
    drop(gone);
    let state = instance(&idp, |auth| {
        auth.oidc.as_mut().unwrap().issuer = format!("http://{addr}");
    })
    .await;
    let res = Browser::new(&state).get("/login/oidc").await;
    assert_eq!(res.status, StatusCode::BAD_GATEWAY);
    assert!(res.body.contains("Single sign-on failed"));
}

#[tokio::test]
async fn local_login_can_be_off() {
    let idp = Idp::start().await;
    let state = instance(&idp, |auth| auth.local = false).await;
    let mut browser = Browser::new(&state);
    let form = [
        ("email", "alice@example.com"),
        ("password", "correct horse"),
    ];
    let res = browser.post("/setup", &form).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let page = browser.get("/setup").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("href=\"/login/oidc\""));
    assert!(!page.body.contains("type=\"password\""));

    idp.user("1", "alice", &[]);
    log_in(&state, &idp).await;
    let page = browser.get("/login").await;
    assert!(page.body.contains("href=\"/login/oidc\""));
    assert!(!page.body.contains("type=\"password\""));
    let res = browser.post("/login", &form).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn without_a_provider_there_is_no_oidc_login() {
    let idp = Idp::start().await;
    let state = instance(&idp, |auth| auth.oidc = None).await;
    let mut browser = Browser::new(&state);
    for path in ["/login/oidc", "/login/oidc/callback"] {
        assert_eq!(browser.get(path).await.status, StatusCode::NOT_FOUND);
    }
    assert!(!browser.get("/setup").await.body.contains("/login/oidc"));
}

#[tokio::test]
async fn login_comes_back_to_a_shared_link() {
    let idp = Idp::start().await;
    let state = instance(&idp, |_| {}).await;
    idp.user("1", "alice", &[]);
    log_in(&state, &idp).await;
    let mut phone = Browser::new(&state);
    let shared = "/add?url=https%3A%2F%2Fexample.org";
    assert_eq!(phone.get(shared).await.headers[header::LOCATION], "/login");
    let res = phone.login(&idp).await;
    assert_eq!(res.headers[header::LOCATION], shared);
    assert!(!phone.cookies.iter().any(|(k, _)| k == "delire_next"));
}
