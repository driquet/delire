//! OIDC login: authorization code with PKCE against the provider in `auth.oidc`.

use std::time::Duration;

use anyhow::{Context, bail};
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Redirect, Response},
};
use openidconnect::{
    AdditionalClaims, AuthenticationFlow, AuthorizationCode, Client, ClientId, CsrfToken,
    EmptyExtraTokenFields, EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpClientError,
    HttpRequest, HttpResponse, IdTokenFields, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, StandardErrorResponse,
    StandardTokenResponse, TokenResponse, UserInfoClaims,
    core::{
        CoreAuthDisplay, CoreAuthPrompt, CoreErrorResponseType, CoreGenderClaim, CoreJsonWebKey,
        CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm, CoreProviderMetadata,
        CoreResponseType, CoreRevocableToken, CoreRevocationErrorResponse,
        CoreTokenIntrospectionResponse, CoreTokenType,
    },
};
use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::{
    account,
    app::AppState,
    auth,
    config::OidcConfig,
    i18n::Lang,
    web::{Ctx, Result},
};

/// Holds `state.nonce.verifier` between the redirect to the provider and its callback.
const FLOW_COOKIE: &str = "delire_oidc";
const FLOW_MAX_AGE: i64 = 600;

/// The claims délire reads beyond the standard ones.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Groups {
    groups: Option<Vec<String>>,
}

impl AdditionalClaims for Groups {}

type Tokens = StandardTokenResponse<
    IdTokenFields<
        Groups,
        EmptyExtraTokenFields,
        CoreGenderClaim,
        CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    >,
    CoreTokenType,
>;

/// The library's `CoreClient` with [`Groups`] in its claims.
type OidcClient = Client<
    Groups,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    Tokens,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

/// What the provider says about who logged in.
struct Identity {
    /// `issuer#sub`.
    subject: String,
    username: Option<String>,
    display_name: Option<String>,
    email: Option<String>,
    groups: Vec<String>,
}

/// The client for the provider, which unlike the pages fetched for items may be on a private
/// address. Redirects are refused: the provider's endpoints answer directly.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("delire/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("the HTTP client builds")
}

async fn call(
    http: reqwest::Client,
    req: HttpRequest,
) -> std::result::Result<HttpResponse, HttpClientError<reqwest::Error>> {
    let res = http
        .execute(req.try_into().map_err(Box::new)?)
        .await
        .map_err(Box::new)?;
    let status = res.status();
    let headers = res.headers().clone();
    let mut out = HttpResponse::new(res.bytes().await.map_err(Box::new)?.to_vec());
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    Ok(out)
}

/// Reads the provider's metadata and keys. Done at each login, so that a provider that is down
/// does not stop délire from starting and a key rotation needs no restart.
async fn discover(state: &AppState, oidc: &OidcConfig) -> anyhow::Result<OidcClient> {
    let http = |req| call(state.http.clone(), req);
    let metadata =
        CoreProviderMetadata::discover_async(IssuerUrl::new(oidc.issuer.clone())?, &http)
            .await
            .context("discovery")?;
    let public_url = state.config.public_url.as_deref().unwrap_or_default();
    let callback = format!("{}/login/oidc/callback", public_url.trim_end_matches('/'));
    Ok(Client::from_provider_metadata(
        metadata,
        ClientId::new(oidc.client_id.clone()),
        oidc.client_secret.clone(),
    )
    .set_redirect_uri(RedirectUrl::new(callback)?))
}

fn failed(state: &AppState, ctx: Ctx, status: StatusCode, error: &'static str) -> Response {
    account::login_page(state, ctx, status, Some(error), String::new())
}

fn provider_failed(state: &AppState, ctx: Ctx, err: &anyhow::Error) -> Response {
    tracing::warn!(err = format!("{err:#}"), "OIDC login failed");
    failed(state, ctx, StatusCode::BAD_GATEWAY, "error-oidc")
}

/// Sends the browser to the provider.
pub async fn start(State(state): State<AppState>, ctx: Ctx) -> Result {
    let Some(oidc) = &state.config.auth.oidc else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if ctx.user.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    let client = match discover(&state, oidc).await {
        Ok(client) => client,
        Err(err) => return Ok(provider_failed(&state, ctx, &err)),
    };
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, csrf, nonce) = client
        .authorize_url(
            AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        // The library always asks for `openid` itself.
        .add_scopes(
            oidc.scopes
                .iter()
                .filter(|s| *s != "openid")
                .cloned()
                .map(Scope::new),
        )
        .set_pkce_challenge(challenge)
        .url();
    let flow = format!("{}.{}.{}", csrf.secret(), nonce.secret(), verifier.secret());
    let cookie = auth::set_cookie(
        FLOW_COOKIE,
        &flow,
        FLOW_MAX_AGE,
        state.config.cookie_secure(),
    );
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to(url.as_str())).into_response())
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Where the provider sends the browser back: checks who it is, then logs them in.
pub async fn callback(
    State(state): State<AppState>,
    ctx: Ctx,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Result {
    let Some(oidc) = &state.config.auth.oidc else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let flow = auth::cookie(&headers, FLOW_COOKIE).unwrap_or_default();
    let res = match identify(&state, oidc, flow, query).await {
        Err(err) => provider_failed(&state, ctx, &err),
        Ok(identity) => match find_or_create(&state, oidc, identity, ctx.lang).await? {
            Err(error) => {
                tracing::warn!(reason = error, "OIDC login refused");
                failed(&state, ctx, StatusCode::FORBIDDEN, error)
            }
            Ok(id) => {
                let agent = account::user_agent(&headers);
                let cookies = auth::start_session(&state, &id, agent).await?;
                (cookies, auth::after_login(&state, &headers)).into_response()
            }
        },
    };
    // Each attempt is good for one callback.
    let clear = auth::set_cookie(FLOW_COOKIE, "", 0, state.config.cookie_secure());
    Ok((AppendHeaders([(header::SET_COOKIE, clear)]), res).into_response())
}

/// Checks the callback against the browser's `flow` cookie, exchanges its code and verifies
/// the ID token.
async fn identify(
    state: &AppState,
    oidc: &OidcConfig,
    flow: &str,
    query: Callback,
) -> anyhow::Result<Identity> {
    let mut parts = flow.splitn(3, '.');
    let (Some(csrf), Some(nonce), Some(verifier)) = (parts.next(), parts.next(), parts.next())
    else {
        bail!("no login in progress in this browser");
    };
    if csrf.is_empty() || !auth::same(csrf, query.state.as_deref().unwrap_or_default()) {
        bail!("state mismatch");
    }
    if let Some(error) = query.error {
        bail!("the provider answered {error:?}");
    }
    let code = query.code.context("no code in the callback")?;

    let client = discover(state, oidc).await?;
    let http = |req| call(state.http.clone(), req);
    let tokens = client
        .exchange_code(AuthorizationCode::new(code))?
        .set_pkce_verifier(PkceCodeVerifier::new(verifier.to_owned()))
        .request_async(&http)
        .await
        .context("exchanging the code")?;
    let id_token = tokens.id_token().context("no ID token")?;
    let claims = id_token
        .claims(&client.id_token_verifier(), &Nonce::new(nonce.to_owned()))
        .context("verifying the ID token")?;

    let mut identity = Identity {
        subject: format!("{}#{}", claims.issuer().as_str(), claims.subject().as_str()),
        username: None,
        display_name: None,
        email: None,
        groups: Vec::new(),
    };
    // Providers differ in which of the two carries the profile and the groups.
    if client.user_info_url().is_some() {
        let info: UserInfoClaims<Groups, CoreGenderClaim> = client
            .user_info(
                tokens.access_token().clone(),
                Some(claims.subject().clone()),
            )?
            .request_async(&http)
            .await
            .context("reading userinfo")?;
        identity.add(
            info.preferred_username().map(|u| u.as_str()),
            info.name().and_then(|n| n.get(None)).map(|n| n.as_str()),
            info.email().map(|e| e.as_str()),
            info.additional_claims(),
        );
    }
    identity.add(
        claims.preferred_username().map(|u| u.as_str()),
        claims.name().and_then(|n| n.get(None)).map(|n| n.as_str()),
        claims.email().map(|e| e.as_str()),
        claims.additional_claims(),
    );
    Ok(identity)
}

impl Identity {
    /// Fills in what is still missing, and adds the groups.
    fn add(
        &mut self,
        username: Option<&str>,
        display_name: Option<&str>,
        email: Option<&str>,
        extra: &Groups,
    ) {
        for (field, value) in [
            (&mut self.username, username),
            (&mut self.display_name, display_name),
            (&mut self.email, email),
        ] {
            let value = value.map(str::trim).filter(|v| !v.is_empty());
            if field.is_none() {
                *field = value.map(str::to_owned);
            }
        }
        self.groups.extend(extra.groups.iter().flatten().cloned());
    }

    fn in_any(&self, groups: &[String]) -> bool {
        groups.iter().any(|g| self.groups.contains(g))
    }
}

/// The id of the account that logs in, created if needed and allowed. The inner error is the
/// translation key of why there is none.
async fn find_or_create(
    state: &AppState,
    oidc: &OidcConfig,
    identity: Identity,
    lang: Lang,
) -> Result<std::result::Result<String, &'static str>> {
    if !oidc.allowed_groups.is_empty() && !identity.in_any(&oidc.allowed_groups) {
        return Ok(Err("error-oidc-group"));
    }
    let admin = identity.in_any(&oidc.admin_groups);

    let known: Option<(String, bool)> =
        sqlx::query_as("SELECT id, disabled_at IS NOT NULL FROM users WHERE oidc_subject = ?")
            .bind(&identity.subject)
            .fetch_optional(&state.db)
            .await?;
    if let Some((id, disabled)) = known {
        if disabled {
            return Ok(Err("error-oidc-disabled"));
        }
        if !oidc.admin_groups.is_empty() {
            // The only active admin stays one, or nobody could administer the instance.
            let changed = sqlx::query(
                "UPDATE users SET role = CASE WHEN ?1 THEN 'admin' ELSE 'user' END \
                 WHERE id = ?2 AND role <> CASE WHEN ?1 THEN 'admin' ELSE 'user' END AND (?1 OR EXISTS (SELECT 1 FROM users \
                 WHERE role = 'admin' AND disabled_at IS NULL AND id <> ?2))",
            )
            .bind(admin)
            .bind(&id)
            .execute(&state.db)
            .await?
            .rows_affected();
            if changed > 0 {
                tracing::info!(account = id, admin, "role changed by the provider's groups");
            }
        }
        return Ok(Ok(id));
    }

    // The first account is created whatever auto_create_users says: there is no other way in.
    if !oidc.auto_create_users && account::has_users(&state.db).await? {
        return Ok(Err("error-oidc-no-account"));
    }
    let Some(email) = identity.email.as_deref().and_then(account::email) else {
        tracing::warn!(
            subject = identity.subject,
            "OIDC login without a usable email address"
        );
        return Ok(Err("error-oidc-email"));
    };
    let display_name: String = identity
        .display_name
        .or(identity.username)
        .as_deref()
        .unwrap_or(account::name_from(&email))
        .chars()
        .take(100)
        .collect();
    let id = Ulid::generate().to_string();
    // Never attached to an existing account with that email: whoever sets addresses at the
    // provider could then take it over.
    let created = sqlx::query(
        "INSERT INTO users (id, email, display_name, oidc_subject, role, language, created_at) \
         SELECT ?1, ?2, ?3, ?4, \
         CASE WHEN ?5 OR NOT EXISTS (SELECT 1 FROM users) THEN 'admin' ELSE 'user' END, ?6, ?7 \
         WHERE ?8 OR NOT EXISTS (SELECT 1 FROM users) \
         ON CONFLICT DO NOTHING",
    )
    .bind(&id)
    .bind(&email)
    .bind(display_name)
    .bind(&identity.subject)
    .bind(admin)
    .bind(lang)
    .bind(state.clock.now().to_string())
    .bind(oidc.auto_create_users)
    .execute(&state.db)
    .await?
    .rows_affected();
    Ok(if created == 0 {
        Err("error-oidc-email-taken")
    } else {
        tracing::info!(account = id, "account created");
        Ok(id)
    })
}
