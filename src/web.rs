use askama::Template;
use axum::{
    Json,
    extract::{FromRequestParts, Query, State},
    http::{Method, StatusCode, header, request::Parts},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;

use crate::{
    admin::Instance,
    alerts::{self, Alert},
    app::{AppState, asset_url},
    auth::{CsrfToken, User},
    i18n::Lang,
    items::{self, Importance, Page, ttl_days},
    lists::{self, ListGroup, ListView},
    palette::Palette,
};

pub const SOURCE_URL: &str = env!("CARGO_PKG_REPOSITORY");
/// The documentation's page on agents.
pub const AGENTS_DOCS_URL: &str = concat!(env!("CARGO_PKG_HOMEPAGE"), "integrations/agents/");
pub const AUTHOR_URL: &str = "https://github.com/driquet";

/// What every page needs: language, the instance settings, the logged-in user if any, the CSRF token for forms, and
/// the sidebar and my alerts once logged in.
pub struct Ctx {
    pub lang: Lang,
    pub instance: Instance,
    pub user: Option<User>,
    pub csrf: String,
    pub nav: Option<Nav>,
    /// Shown once: only full GET pages take them.
    pub alerts: Vec<Alert>,
    pub now: jiff::Timestamp,
    /// A form was just saved: it redirected here with `?saved`.
    pub saved: bool,
}

/// The sidebar.
pub struct Nav {
    /// My lists, each with its unread count.
    pub lists: Vec<(ListView, usize)>,
    /// How many books the logo's cat sleeps on, from [`books`].
    pub books: u8,
    /// I am on a reading break, and so is the cat.
    pub away: bool,
    /// This page's entry, from [`here`].
    pub here: String,
}

impl Nav {
    pub fn is_list(&self, id: &str) -> bool {
        self.here.strip_prefix("list:") == Some(id)
    }

    pub fn groups(&self) -> [ListGroup<'_, (ListView, usize)>; 2] {
        lists::groups(&self.lists, |(l, _)| l)
    }
}

/// The logo's pile for a queue of `unread` links, over all my lists: one to three books.
pub fn books(unread: usize) -> u8 {
    match unread {
        0..=10 => 1,
        11..=30 => 2,
        _ => 3,
    }
}

/// The sidebar entry of a page: `unread`, `favourites`, `archive` or `browse` for `/` by its
/// search (`q` absent is my queue), `list:<id>` for the queue of one list, `lists`, `tags`,
/// `settings`, `admin`; `last-call`, `about`, `add` and `edit`, which have none; or empty.
fn here(path: &str, q: Option<&str>, list: &str) -> String {
    let under = |p: &str| path == p || path.strip_prefix(p).is_some_and(|r| r.starts_with('/'));
    if path == "/" {
        return match Page::of(q.unwrap_or("is:unread")) {
            Page::Unread if !list.is_empty() => format!("list:{list}"),
            Page::Unread => "unread".into(),
            Page::Favourites => "favourites".into(),
            Page::Archive => "archive".into(),
            Page::LastCall => "last-call".into(),
            Page::Browse => "browse".into(),
        };
    }
    if path == "/add" || (path.starts_with("/items/") && path.ends_with("/edit")) {
        return path.rsplit('/').next().unwrap_or_default().into();
    }
    ["lists", "tags", "stats", "settings", "admin", "about"]
        .into_iter()
        .find(|p| under(&format!("/{p}")))
        .unwrap_or_default()
        .into()
}

/// The part of a query string [`here`] reads.
#[derive(Default, Deserialize)]
struct HereQuery {
    q: Option<String>,
    #[serde(default)]
    list: String,
}

impl Ctx {
    pub fn t(&self, key: &str) -> String {
        self.lang.t(key)
    }

    /// How long an unread item of this importance stays in list `id`, or in the first of `lists`.
    pub fn ttl(&self, lists: &[ListView], id: &str, importance: &Importance) -> String {
        let list = lists.iter().find(|l| l.id == id).or(lists.first());
        let own = list.map_or((None, None, None), |l| {
            (l.ttl_high_days, l.ttl_normal_days, l.ttl_low_days)
        });
        match ttl_days(*importance, own, &self.instance) {
            Some(days) => self.lang.t_n("span-days", days),
            None => self.t("importance-never"),
        }
    }

    /// The page title in the phone top bar: the sidebar entry's, else the instance's name.
    pub fn bar_title(&self) -> String {
        let Some(nav) = &self.nav else {
            return self.instance.name.clone();
        };
        if let Some((list, _)) = nav.lists.iter().find(|(l, _)| nav.is_list(&l.id)) {
            return list.name.clone();
        }
        self.t(match nav.here.as_str() {
            "unread" => "home-title",
            "favourites" => "favourites-title",
            "archive" => "archive-title",
            "last-call" => "last-call-title",
            "browse" => "browse-title",
            "lists" => "lists-title",
            "tags" => "tags-title",
            "stats" => "stats-mine",
            "settings" => "settings-title",
            "admin" => "admin-title",
            "about" => "about-title",
            "add" => "add-title",
            "edit" => "item-edit-title",
            _ => return self.instance.name.clone(),
        })
    }

    pub fn layout(&self) -> &'static str {
        self.user
            .as_ref()
            .map_or(crate::auth::Layout::Cards, |u| u.layout)
            .code()
    }

    pub fn theme(&self) -> &'static str {
        self.user.as_ref().map_or("system", |u| u.theme.code())
    }

    pub fn palette(&self) -> Palette {
        self.user
            .as_ref()
            .map_or_else(Palette::default, |u| u.palette)
    }

    /// A stored RFC 3339 timestamp as `YYYY-MM-DD HH:MM` in my timezone (UTC if logged out).
    pub fn time(&self, stored: &str) -> String {
        let Ok(at) = stored.parse::<jiff::Timestamp>() else {
            return stored.to_owned();
        };
        let tz = self
            .user
            .as_ref()
            .map_or(jiff::tz::TimeZone::UTC, User::zone);
        at.to_zoned_datetime(tz)
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    }

    /// How far a stored timestamp is from now, such as `2 hours ago` or `in 3 months`.
    pub fn ago(&self, stored: &str) -> String {
        let Ok(at) = stored.parse::<jiff::Timestamp>() else {
            return stored.to_owned();
        };
        let seconds = at.as_second() - self.now.as_second();
        const DAY: i64 = 86400;
        let distance = seconds.abs();
        let (key, unit) = match distance {
            s if s < 60 => return self.t("time-now"),
            s if s < 3600 => ("span-minutes", 60),
            s if s < DAY => ("span-hours", 3600),
            s if s < 60 * DAY => ("span-days", DAY),
            s if s < 730 * DAY => ("span-months", 30 * DAY),
            _ => ("span-years", 365 * DAY),
        };
        let span = self.lang.t_n(key, (distance + unit / 2) / unit);
        let key = if seconds < 0 { "time-ago" } else { "time-in" };
        self.lang.t_args(key, &[("span", &span)])
    }

    /// A session's device from its user agent, such as `Safari on iPhone`; the user agent
    /// itself when it is not a browser I know.
    pub fn device(&self, user_agent: &Option<String>) -> String {
        let Some(ua) = user_agent else {
            return self.t("session-unknown-device");
        };
        // In this order: most browsers also claim to be Chrome or Safari.
        let find = |names: &[(&str, &'static str)]| {
            names.iter().find(|(p, _)| ua.contains(p)).map(|(_, n)| *n)
        };
        let browser = find(&[
            ("Edg", "Edge"),
            ("OPR/", "Opera"),
            ("SamsungBrowser/", "Samsung Internet"),
            ("Firefox/", "Firefox"),
            ("FxiOS/", "Firefox"),
            ("CriOS/", "Chrome"),
            ("Chrome/", "Chrome"),
            ("Safari/", "Safari"),
        ]);
        let system = find(&[
            ("iPhone", "iPhone"),
            ("iPad", "iPad"),
            ("Android", "Android"),
            ("Windows", "Windows"),
            ("Mac OS X", "Mac"),
            ("CrOS", "ChromeOS"),
            ("Linux", "Linux"),
        ]);
        match (browser, system) {
            (Some(browser), Some(system)) => self.lang.t_args(
                "session-device",
                &[("browser", browser), ("system", system)],
            ),
            _ => ua.clone(),
        }
    }
}

/// Whether a user agent is a phone's or a tablet's.
pub fn is_mobile(user_agent: &Option<String>) -> bool {
    user_agent
        .as_ref()
        .is_some_and(|ua| ["Mobile", "Android", "iPad"].iter().any(|p| ua.contains(p)))
}

/// The letter that stands for a user.
pub fn initial(name: &str) -> String {
    name.chars().take(1).flat_map(char::to_uppercase).collect()
}

impl FromRequestParts<AppState> for Ctx {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> std::result::Result<Self, Self::Rejection> {
        let user = parts.extensions.get::<User>().cloned();
        // htmx partials do not extend the base template, so they need no sidebar.
        // Loaded for every other request taking a Ctx, POSTs that redirect included;
        // load it per page if it ever shows in timings.
        // The guide and One at a time have none, and leave my alerts for the page after them.
        let path = parts.uri.path();
        let bare = path.split('/').nth(1) == Some("guide") || path == items::ONE;
        let full = !parts.headers.contains_key("hx-request") && !bare;
        let nav = match &user {
            Some(u) if full => {
                let Query(query) = Query::<HereQuery>::try_from_uri(&parts.uri).unwrap_or_default();
                let here = here(parts.uri.path(), query.q.as_deref(), &query.list);
                Some(items::nav(state, &u.id, here).await?)
            }
            _ => None,
        };
        // A POST answered with a page (a form error) or a redirect would use them up unseen.
        let alerts = match &user {
            Some(u) if full && parts.method == Method::GET => {
                alerts::take(&state.db, &u.id).await?
            }
            _ => Vec::new(),
        };
        Ok(Ctx {
            lang: Lang::from_request_parts(parts, state).await?,
            instance: Instance::load(&state.db).await?,
            user,
            csrf: parts
                .extensions
                .get::<CsrfToken>()
                .map(|t| t.0.clone())
                .unwrap_or_default(),
            nav,
            alerts,
            now: state.clock.now(),
            saved: parts.uri.query() == Some("saved"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(timezone: Option<&str>) -> Ctx {
        Ctx {
            lang: Lang::En,
            instance: Instance::default(),
            user: timezone.map(|tz| User {
                id: String::new(),
                email: String::new(),
                display_name: String::new(),
                role: crate::auth::Role::User,
                language: Lang::En,
                layout: crate::auth::Layout::Cards,
                theme: crate::auth::Theme::System,
                palette: Palette::default(),
                timezone: tz.into(),
                session_id: None,
            }),
            csrf: String::new(),
            nav: None,
            alerts: Vec::new(),
            now: "2026-12-20T12:00:00Z".parse().unwrap(),
            saved: false,
        }
    }

    #[test]
    fn sidebar_entries() {
        assert_eq!(here("/", None, ""), "unread");
        assert_eq!(here("/", None, "L1"), "list:L1");
        assert_eq!(here("/", Some("is:unread"), "L1"), "list:L1");
        assert_eq!(here("/", Some(" is:fav "), ""), "favourites");
        assert_eq!(here("/", Some("is:fav"), "L1"), "favourites");
        assert_eq!(here("/", Some("is:archived"), ""), "archive");
        assert_eq!(here("/", Some("expires:<3d fits:20"), "L1"), "last-call");
        assert_eq!(here("/", Some("expires:<8d"), ""), "browse");
        assert_eq!(here("/", Some(""), ""), "browse");
        assert_eq!(here("/", Some("tag:nlp"), ""), "browse");
        assert_eq!(here("/lists", None, ""), "lists");
        assert_eq!(here("/lists/L1", None, ""), "lists");
        assert_eq!(here("/listsx", None, ""), "");
        assert_eq!(here("/tags", None, ""), "tags");
        assert_eq!(here("/stats", None, ""), "stats");
        assert_eq!(here("/settings", None, ""), "settings");
        assert_eq!(here("/about", None, ""), "about");
        assert_eq!(here("/admin/users", None, ""), "admin");
        assert_eq!(here("/items/I1", None, ""), "");
    }

    #[test]
    fn times_show_in_my_timezone() {
        let at = "2026-12-20T13:24:13Z";
        assert_eq!(ctx(None).time(at), "2026-12-20 13:24");
        assert_eq!(ctx(Some("Europe/Paris")).time(at), "2026-12-20 14:24");
        assert_eq!(ctx(Some("Nowhere/Else")).time(at), "2026-12-20 13:24");
        assert_eq!(ctx(None).time("garbage"), "garbage");
    }

    #[test]
    fn times_are_told_from_now() {
        for (at, told) in [
            ("2026-12-20T12:00:30Z", "just now"),
            ("2026-12-20T11:59:00Z", "1 minute ago"),
            ("2026-12-20T09:45:00Z", "2 hours ago"),
            ("2026-12-19T12:00:00Z", "1 day ago"),
            ("2027-01-19T12:00:00Z", "in 30 days"),
            ("2027-03-20T12:00:00Z", "in 3 months"),
            ("2024-12-19T12:00:00Z", "2 years ago"),
            ("garbage", "garbage"),
        ] {
            assert_eq!(ctx(None).ago(at), told, "{at}");
        }
    }

    #[test]
    fn devices_are_named() {
        let mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko)";
        for (ua, name, mobile) in [
            (format!("{mac} Chrome/143.0.0.0 Safari/537.36"), "Chrome on Mac", false),
            (format!("{mac} Chrome/143.0.0.0 Safari/537.36 Edg/143.0"), "Edge on Mac", false),
            (format!("{mac} Version/19.1 Safari/605.1.15"), "Safari on Mac", false),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 19_1 like Mac OS X) Version/19.1 Mobile/15E148 Safari/604.1".into(),
                "Safari on iPhone",
                true,
            ),
            (
                "Mozilla/5.0 (Android 16; Mobile; rv:145.0) Gecko/145.0 Firefox/145.0".into(),
                "Firefox on Android",
                true,
            ),
            ("curl/8.9".into(), "curl/8.9", false),
        ] {
            let ua = Some(ua);
            assert_eq!(ctx(None).device(&ua), name);
            assert_eq!(is_mobile(&ua), mobile, "{name}");
        }
        assert_eq!(ctx(None).device(&None), "Unknown device");
    }
}

/// Any unexpected failure: logged, answered with a bare 500.
pub struct AppError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(err: E) -> Self {
        AppError(err.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::error!(err = %self.0, "request failed");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

pub type Result<T = Response> = std::result::Result<T, AppError>;

/// Renders a template, or a 500 if rendering fails.
pub fn render(template: impl Template) -> Response {
    match template.render() {
        Ok(html) => Html(html).into_response(),
        Err(err) => {
            tracing::error!(%err, "template rendering failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The web app manifest: makes délire installable and, on Android, a share target with shortcuts
/// on its icon. Browsers fetch it without cookies, so its language is the browser's.
pub async fn manifest(State(state): State<AppState>, lang: Lang) -> Result {
    let name = Instance::load(&state.db).await?.name;
    let icon = |path: &str, sizes: &str, purpose: &str| {
        serde_json::json!({
            "src": asset_url(path), "sizes": sizes, "type": "image/png", "purpose": purpose,
        })
    };
    let shortcut = |key: &str, url: &str| serde_json::json!({ "name": lang.t(key), "url": url });
    let last_call = format!("/?q={}", items::encode(items::LAST_CALL));
    let manifest = serde_json::json!({
        "id": "/",
        "name": name,
        "short_name": name,
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        // --page, light.
        "background_color": "#f1ede5",
        "theme_color": "#f1ede5",
        "icons": [
            icon("icon-192.png", "192x192", "any"),
            icon("icon-512.png", "512x512", "any"),
            icon("icon-maskable-512.png", "512x512", "maskable"),
        ],
        "shortcuts": [
            shortcut("add-submit", "/add"),
            shortcut("random", "/random"),
            shortcut("last-call-title", &last_call),
        ],
        "share_target": {
            "action": "/add",
            "method": "GET",
            "params": { "title": "title", "text": "text", "url": "url" },
        },
    });
    let content_type = [(header::CONTENT_TYPE, "application/manifest+json")];
    Ok((content_type, Json(manifest)).into_response())
}

#[derive(Template)]
#[template(path = "about.html")]
struct About {
    ctx: Ctx,
    version: &'static str,
    source_url: &'static str,
    author_url: &'static str,
}

pub async fn about(ctx: Ctx) -> Response {
    render(About {
        ctx,
        version: env!("CARGO_PKG_VERSION"),
        source_url: SOURCE_URL,
        author_url: AUTHOR_URL,
    })
}
