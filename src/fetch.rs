//! Fetching a page to fill in what the adder left out (spec §2.2), within the limits of §10:
//! public addresses only, 1 MiB, 5 s, at most 3 redirects. The same limits apply to thumbnail
//! images, which are decoded and re-encoded, never kept as fetched, and to remote feeds. OpenAlex's
//! answers can be larger.

use std::{
    collections::HashMap,
    io::Cursor,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use image::{ImageReader, Limits, codecs::jpeg::JpegEncoder};
use jiff::{Span, SpanRelativeTo, Unit};
use reqwest::{
    Client, Response, StatusCode,
    dns::{Addrs, Name, Resolve, Resolving},
    header, redirect,
};
use scraper::{Html, Selector};
use serde_json::Value;
use tokio::sync::Mutex;
use url::{Host, Url};

const MAX_BYTES: usize = 1 << 20;
/// For OpenAlex: a paper with 3,000 authors is over 2 MB.
const MAX_PAPER: usize = 8 << 20;
const MAX_REDIRECTS: usize = 3;
const WORDS_PER_MINUTE: usize = 230;
/// A summary taken from the page's paragraphs stops once it has this many characters.
const EXCERPT: usize = 300;
/// A thumbnail fits in this many pixels each way: enough for the Grid layout, where it is as
/// wide as its card.
const THUMB: u32 = 640;

/// What a page says about itself. Every field is already within the item's limits.
#[derive(Debug, Default, PartialEq)]
pub struct Meta {
    pub title: Option<String>,
    pub source: Option<String>,
    pub summary: Option<String>,
    pub image_url: Option<String>,
    /// Counted from its words.
    pub read_minutes: Option<i64>,
    /// Whether it says it is a video's page.
    pub video: bool,
    /// How long that video lasts.
    pub video_minutes: Option<i64>,
}

/// What a server gives with a page, to ask it later for changes only.
#[derive(Debug, Clone, Default, PartialEq, sqlx::FromRow)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// What an address serves, of any type.
pub struct Download {
    /// After redirects.
    pub url: Url,
    /// Up to one byte past the size limit.
    pub body: Vec<u8>,
    pub validators: Validators,
}

impl Download {
    pub fn too_large(&self) -> bool {
        self.body.len() > MAX_BYTES
    }
}

/// Why a feed or a paper's details could not be read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fault {
    /// No answer in time, or an address délire refuses: not told apart, so that nobody learns
    /// what is on the server's own network.
    Unreachable,
    /// The status answered.
    Http(u16),
    TooLarge,
    NotAFeed,
}

type Pages = HashMap<String, Result<Vec<u8>, Fault>>;

/// Where pages come from: the web, or in tests a fixed set of pages.
#[derive(Clone)]
pub enum Fetcher {
    Web(Client),
    /// Bodies, or faults, by URL; any other URL is a 404. A test that holds the lock makes them slow.
    Stub(Arc<Mutex<Pages>>),
}

impl Fetcher {
    pub fn web() -> Self {
        let client = Client::builder()
            .user_agent(concat!("delire/", env!("CARGO_PKG_VERSION")))
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .dns_resolver(PublicOnly)
            .redirect(redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if !allowed(attempt.url()) {
                    attempt.error("address refused")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("the HTTP client builds");
        Self::Web(client)
    }

    pub fn stub() -> Self {
        Self::Stub(Arc::default())
    }

    /// Makes the stub answer `url` with `body`.
    pub fn serve(&self, url: &str, body: impl AsRef<[u8]>) {
        self.answer(url, Ok(body.as_ref().to_vec()));
    }

    /// Makes the stub fail on `url`.
    pub fn fail(&self, url: &str, fault: Fault) {
        self.answer(url, Err(fault));
    }

    fn answer(&self, url: &str, answer: Result<Vec<u8>, Fault>) {
        match self {
            Self::Stub(pages) => pages
                .try_lock()
                .expect("no page is being read")
                .insert(url.into(), answer),
            Self::Web(_) => panic!("only the stub serves pages"),
        };
    }

    /// The page's metadata; None if it cannot be fetched or is not HTML.
    pub async fn metadata(&self, url: &str) -> Option<Meta> {
        let (url, mut body) = self.body(url, "html").await?;
        body.truncate(MAX_BYTES);
        // Assumes UTF-8, decode the declared charset if other encodings show up.
        Some(parse(&String::from_utf8_lossy(&body), &url))
    }

    /// The image at `url` as a small JPEG; None if it cannot be fetched, is over the size
    /// limit or is not an image.
    pub async fn thumbnail(&self, url: &str) -> Option<Vec<u8>> {
        let (_, body) = self.body(url, "image/").await?;
        if body.len() > MAX_BYTES {
            return None;
        }
        tokio::task::spawn_blocking(move || shrink(&body))
            .await
            .ok()?
    }

    /// What `url` serves; None if it has not changed since it gave `known`. The stub's entity tag
    /// is a hash of the page.
    pub async fn download(&self, url: &str, known: &Validators) -> Result<Option<Download>, Fault> {
        match self {
            Self::Web(client) => download(client, url, known).await,
            Self::Stub(pages) => {
                let body = pages.lock().await.get(url).cloned();
                let body = body.unwrap_or(Err(Fault::Http(404)))?;
                let etag = Some(crate::auth::sha256_hex(&String::from_utf8_lossy(&body)));
                if etag == known.etag {
                    return Ok(None);
                }
                Ok(Some(Download {
                    url: Url::parse(url).map_err(|_| Fault::Unreachable)?,
                    body,
                    validators: Validators {
                        etag,
                        last_modified: None,
                    },
                }))
            }
        }
    }

    /// What OpenAlex answers about the paper with this DOI, percent-encoded as in a URL. `key` is
    /// the instance's API key; the stub finds a page asked for with one under its URL, a space and
    /// the key.
    pub async fn openalex(&self, doi: &str, key: Option<&str>) -> Result<Vec<u8>, Fault> {
        let url = openalex_url(doi);
        match self {
            Self::Web(client) => openalex(client, &url, key).await,
            Self::Stub(pages) => {
                let page = key.map_or(url.clone(), |key| format!("{url} {key}"));
                let body = pages.lock().await.get(&page).cloned();
                body.unwrap_or(Err(Fault::Http(404)))
            }
        }
    }

    /// The final URL and up to one byte past the size limit of what `url` serves, if its
    /// content type contains `kind`. The stub serves anything under any type.
    async fn body(&self, url: &str, kind: &str) -> Option<(Url, Vec<u8>)> {
        match self {
            Self::Web(client) => match get(client, url, kind).await {
                Ok(body) => body,
                Err(err) => {
                    tracing::debug!(%err, url, "fetch failed");
                    None
                }
            },
            Self::Stub(pages) => {
                let body = pages.lock().await.get(url)?.clone().ok()?;
                Some((Url::parse(url).ok()?, body))
            }
        }
    }
}

/// See [`Fetcher::body`].
async fn get(client: &Client, url: &str, kind: &str) -> anyhow::Result<Option<(Url, Vec<u8>)>> {
    let url = Url::parse(url)?;
    anyhow::ensure!(allowed(&url), "address refused");
    let res = client.get(url).send().await?.error_for_status()?;
    let wanted = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|t| t.to_str().ok())
        .is_some_and(|t| t.contains(kind));
    if !wanted {
        return Ok(None);
    }
    Ok(Some((res.url().clone(), read(res, MAX_BYTES).await?)))
}

/// Where OpenAlex describes the paper with this DOI: only the fields délire reads, and for free.
/// The DOI is one segment of the path, whatever it has, so it cannot lead anywhere else.
pub fn openalex_url(doi: &str) -> String {
    let doi = doi.replace('/', "%2F").replace('\\', "%5C");
    let doi = doi.replace('?', "%3F").replace('#', "%23");
    format!(
        "https://api.openalex.org/works/doi:{doi}?select=doi,title,type,publication_year,\
         is_retracted,primary_location,authorships,biblio,abstract_inverted_index"
    )
}

/// See [`Fetcher::openalex`]. The key goes in a header, which no error or log repeats.
async fn openalex(client: &Client, url: &str, key: Option<&str>) -> Result<Vec<u8>, Fault> {
    let failed = |err: reqwest::Error| {
        tracing::debug!(err = %err.without_url(), "paper fetch failed");
        Fault::Unreachable
    };
    let mut req = client.get(url);
    if let Some(key) = key {
        req = req.bearer_auth(key);
    }
    let res = req.send().await.map_err(failed)?;
    if !res.status().is_success() {
        return Err(Fault::Http(res.status().as_u16()));
    }
    let body = read(res, MAX_PAPER).await.map_err(failed)?;
    match body.len() > MAX_PAPER {
        true => Err(Fault::TooLarge),
        false => Ok(body),
    }
}

/// See [`Fetcher::download`].
async fn download(
    client: &Client,
    url: &str,
    known: &Validators,
) -> Result<Option<Download>, Fault> {
    let failed = |err: reqwest::Error| {
        // Without the address, which may hold a secret.
        tracing::debug!(err = %err.without_url(), "feed fetch failed");
        Fault::Unreachable
    };
    let url = Url::parse(url)
        .ok()
        .filter(allowed)
        .ok_or(Fault::Unreachable)?;
    let mut req = client.get(url);
    for (name, value) in [
        (header::IF_NONE_MATCH, &known.etag),
        (header::IF_MODIFIED_SINCE, &known.last_modified),
    ] {
        if let Some(value) = value {
            req = req.header(name, value);
        }
    }
    let res = req.send().await.map_err(failed)?;
    if res.status() == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(Fault::Http(res.status().as_u16()));
    }
    let given = |name| {
        let value = res.headers().get(name)?.to_str().ok()?;
        (value.len() <= 500).then(|| value.to_owned())
    };
    let validators = Validators {
        etag: given(header::ETAG),
        last_modified: given(header::LAST_MODIFIED),
    };
    Ok(Some(Download {
        url: res.url().clone(),
        body: read(res, MAX_BYTES).await.map_err(failed)?,
        validators,
    }))
}

/// Up to one byte past `max` bytes of a response's body.
async fn read(mut res: Response, max: usize) -> reqwest::Result<Vec<u8>> {
    let mut body = Vec::new();
    while body.len() <= max
        && let Some(chunk) = res.chunk().await?
    {
        body.extend_from_slice(&chunk);
    }
    body.truncate(max + 1);
    Ok(body)
}

/// `bytes` decoded, shrunk to fit [`THUMB`] pixels each way (never enlarged) and re-encoded as
/// JPEG; None if they are not an image, or one too large to decode safely.
pub fn shrink(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 << 20);
    reader.limits(limits);
    // Transparency is dropped (to_rgb8); flatten onto white if logos look wrong.
    let mut image = reader.decode().ok()?;
    if image.width().max(image.height()) > THUMB {
        image = image.thumbnail(THUMB, THUMB);
    }
    let image = image.to_rgb8();
    let mut out = Vec::new();
    image
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 80))
        .ok()?;
    Some(out)
}

/// http or https, and not an IP literal outside the public internet. Host names are checked
/// when they resolve ([`PublicOnly`]), which covers every connection, redirects included.
fn allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(Host::Ipv4(ip)) => public(ip.into()),
            Some(Host::Ipv6(ip)) => public(ip.into()),
            Some(Host::Domain(_)) => true,
            None => false,
        }
}

/// Resolves host names to their public addresses only.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("no public address for {host}").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Whether `ip` is on the public internet: not loopback, private, link-local (cloud metadata),
/// shared (CGNAT), unspecified, broadcast or multicast.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => public(v4.into()),
            None => {
                !(ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local())
            }
        },
    }
}

/// Elements whose text is never read.
const HIDDEN: [&str; 5] = ["script", "style", "nav", "noscript", "template"];

/// An ISO 8601 duration such as `PT3M34S` in minutes, rounded up. None if it is malformed, zero,
/// or over the item's limit, as for a stream that ran for months.
fn video_minutes(duration: &str) -> Option<i64> {
    let span: Span = duration.trim().parse().ok()?;
    // Some sites write their zero days: P0DT3M34S.
    let days = SpanRelativeTo::days_are_24_hours();
    let minutes = span.total((Unit::Minute, days)).ok()?.ceil() as i64;
    (1..=10_000).contains(&minutes).then_some(minutes)
}

/// The schema.org video that `data` describes, alone or first in a list. One inside something
/// else, such as an article or a film's trailer, is not the page's own.
fn schema_video(data: &Value) -> Option<&Value> {
    let is_video = |t: &Value| t == "VideoObject";
    match data {
        Value::Array(all) => all.iter().find_map(schema_video),
        Value::Object(_) => match &data["@type"] {
            Value::Array(types) if types.iter().any(is_video) => Some(data),
            t if is_video(t) => Some(data),
            _ => schema_video(&data["@graph"]),
        },
        _ => None,
    }
}

/// The metadata of `html`, fetched from `url` (after redirects).
pub fn parse(html: &str, url: &Url) -> Meta {
    let doc = Html::parse_document(html);
    let first = |css: &str| {
        doc.select(&Selector::parse(css).expect("valid selector"))
            .next()
    };
    let content = |css: &str| {
        first(css)
            .and_then(|e| e.value().attr("content"))
            .map(squash)
            .filter(|s| !s.is_empty())
    };
    let og = |name: &str| content(&format!(r#"meta[property="og:{name}"]"#));
    let title = og("title")
        .or_else(|| first("title").map(|t| squash(&t.text().collect::<String>())))
        .filter(|s| !s.is_empty());
    let source = og("site_name").or_else(|| {
        url.host_str()
            .map(|h| h.strip_prefix("www.").unwrap_or(h).to_owned())
    });
    let image_url = og("image")
        .and_then(|i| url.join(&i).ok())
        .filter(|i| matches!(i.scheme(), "http" | "https"))
        .map(String::from)
        .filter(|i| i.len() <= 2000);
    let hides = |n: &scraper::Node| n.as_element().is_some_and(|e| HIDDEN.contains(&e.name()));
    let words: usize = first("body").map_or(0, |body| {
        body.descendants()
            .filter(|n| !n.ancestors().any(|a| hides(a.value())))
            .filter_map(|n| n.value().as_text())
            .map(|t| t.split_whitespace().count())
            .sum()
    });
    // Else the first paragraphs of the article, the main content, or the body.
    let excerpt = || {
        let root = first("article")
            .or_else(|| first("main"))
            .or_else(|| first("body"))?;
        let mut text = String::new();
        for p in root.select(&Selector::parse("p").expect("valid selector")) {
            if text.len() >= EXCERPT {
                break;
            }
            if p.ancestors().any(|a| hides(a.value())) {
                continue;
            }
            let p = squash(&p.text().collect::<String>());
            if !p.is_empty() {
                text = if text.is_empty() {
                    p
                } else {
                    format!("{text} {p}")
                };
            }
        }
        let short = cut(text.clone(), 500);
        if short.len() < text.len() {
            Some(format!("{short}…"))
        } else {
            (!text.is_empty()).then_some(text)
        }
    };
    let description = og("description").or_else(|| content(r#"meta[name="description"]"#));
    let video = og("type").is_some_and(|t| t.starts_with("video"));
    let video_length = || {
        let scripts = Selector::parse(r#"script[type="application/ld+json"]"#);
        doc.select(&scripts.expect("valid selector"))
            .filter_map(|s| serde_json::from_str(&s.text().collect::<String>()).ok())
            // The first video is the page's; its length may be unknown.
            .find_map(|data: Value| {
                schema_video(&data).map(|v| video_minutes(v["duration"].as_str()?))
            })
            .flatten()
            // YouTube's.
            .or_else(|| video_minutes(&content(r#"meta[itemprop="duration"]"#)?))
    };
    Meta {
        title: title.map(|t| cut(t, 500)),
        source: source.map(|s| cut(s, 200)),
        summary: description.or_else(excerpt).map(|s| cut(s, 5000)),
        image_url,
        video,
        video_minutes: video.then(video_length).flatten(),
        read_minutes: (words > 0).then(|| words.div_ceil(WORDS_PER_MINUTE) as i64),
    }
}

/// Whitespace runs become one space, trimmed.
pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `s` cut to `max` characters, on a character boundary.
pub fn cut(s: String, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((end, _)) => s[..end].trim_end().to_owned(),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_public_addresses_are_allowed() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip} should be refused");
        }
        for ip in ["93.184.215.14", "1.1.1.1", "100.128.0.1", "2606:4700::1111"] {
            assert!(public(ip.parse().unwrap()), "{ip} should be allowed");
        }
    }

    #[tokio::test]
    async fn the_web_fetcher_refuses_loopback_by_address_and_by_name() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut buf = [0; 1024];
                let _ = conn.read(&mut buf).await;
                let body = "<title>secret</title>";
                let res = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(res.as_bytes()).await;
            }
        });
        // The server answers a client without the guard...
        let open = Client::builder().no_proxy().build().unwrap();
        let res = open.get(format!("http://127.0.0.1:{port}/")).send().await;
        assert!(res.unwrap().text().await.unwrap().contains("secret"));
        // ...but not the fetcher.
        let web = Fetcher::web();
        for host in ["127.0.0.1", "localhost", "[::1]"] {
            let url = format!("http://{host}:{port}/");
            assert_eq!(web.metadata(&url).await, None, "{url}");
        }
    }

    #[tokio::test]
    async fn a_feed_is_asked_for_changes_only() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = conn.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let known = req.contains("if-none-match: \"v1\"")
                    && req.contains("if-modified-since: some day");
                let res = if req.starts_with("get /moved") {
                    "HTTP/1.1 301 Moved\r\nlocation: /feed\r\ncontent-length: 0\r\n\r\n".into()
                } else if req.starts_with("get /inside") {
                    "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1/\r\ncontent-length: 0\r\n\r\n"
                        .into()
                } else if req.starts_with("get /gone") {
                    "HTTP/1.1 410 Gone\r\ncontent-length: 0\r\n\r\n".into()
                } else if req.starts_with("get /big") {
                    let len = 3 * MAX_BYTES;
                    let body = "x".repeat(len);
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {len}\r\n\r\n{body}")
                } else if known {
                    "HTTP/1.1 304 Not Modified\r\n\r\n".into()
                } else {
                    "HTTP/1.1 200 OK\r\netag: \"v1\"\r\nlast-modified: Some day\r\n\
                     content-length: 4\r\n\r\nfeed"
                        .into()
                };
                let _ = conn.write_all(res.as_bytes()).await;
                let _ = conn.shutdown().await;
            }
        });
        // The web fetcher but for its resolver, which refuses this server.
        let Fetcher::Web(guarded) = Fetcher::web() else {
            unreachable!()
        };
        let policy = redirect::Policy::custom(|attempt| match allowed(attempt.url()) {
            true => attempt.follow(),
            false => attempt.error("address refused"),
        });
        let open = Client::builder()
            .no_proxy()
            .redirect(policy)
            .build()
            .unwrap();
        let none = Validators::default();
        let at = |path: &str| format!("http://localhost:{port}{path}");

        let first = download(&open, &at("/moved"), &none).await.ok().unwrap();
        let first = first.unwrap();
        assert_eq!(first.body, b"feed");
        assert_eq!(first.url.as_str(), at("/feed"));
        assert_eq!(first.validators.etag.as_deref(), Some("\"v1\""));
        let again = download(&open, &at("/feed"), &first.validators).await;
        assert!(again.ok().unwrap().is_none());
        let big = download(&open, &at("/big"), &none).await.ok().unwrap();
        assert!(big.unwrap().too_large());

        let fault = async |client, url: String| download(client, &url, &none).await.err();
        assert_eq!(fault(&open, at("/gone")).await, Some(Fault::Http(410)));
        let unreachable = Some(Fault::Unreachable);
        assert_eq!(fault(&open, at("/inside")).await, unreachable);
        assert_eq!(fault(&guarded, at("/feed")).await, unreachable);
        let literal = format!("http://127.0.0.1:{port}/feed");
        assert_eq!(fault(&open, literal).await, unreachable);
        assert_eq!(fault(&open, "file:///etc/hosts".into()).await, unreachable);
    }

    #[tokio::test]
    async fn openalex_gets_the_key_in_a_header_and_only_when_set() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = conn.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let res = if req.starts_with("GET /busy") {
                    "HTTP/1.1 429 Too Many\r\ncontent-length: 0\r\n\r\n".into()
                } else if req.starts_with("GET /big") {
                    let len = MAX_PAPER + 1;
                    let body = "x".repeat(len);
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {len}\r\n\r\n{body}")
                } else {
                    let len = req.len();
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {len}\r\n\r\n{req}")
                };
                let _ = conn.write_all(res.as_bytes()).await;
                let _ = conn.shutdown().await;
            }
        });
        let open = Client::builder().no_proxy().build().unwrap();
        let ask = async |path: &str, key| {
            let url = format!("http://127.0.0.1:{port}{path}");
            let answer = openalex(&open, &url, key).await;
            answer.map(|body| String::from_utf8(body).unwrap())
        };
        let with = ask("/x", Some("s3cret")).await.unwrap();
        assert!(with.starts_with("GET /x HTTP"), "{with}");
        assert!(with.contains("authorization: Bearer s3cret\r\n"), "{with}");
        let without = ask("/x", None).await.unwrap().to_lowercase();
        assert!(!without.contains("authorization"), "{without}");
        assert_eq!(ask("/busy", None).await, Err(Fault::Http(429)));
        assert_eq!(ask("/big", None).await, Err(Fault::TooLarge));
    }

    #[test]
    fn the_summary_is_the_description_else_the_first_paragraphs() {
        let url = Url::parse("https://example.org/").unwrap();
        let summary = |html: &str| parse(html, &url).summary;
        let og = r#"<meta property="og:description" content="OG"><meta name="description" content="Meta">"#;
        assert_eq!(summary(&format!("{og}<p>Text</p>")).as_deref(), Some("OG"));
        let meta = r#"<meta name="description" content=" Meta  one "><p>Text</p>"#;
        assert_eq!(summary(meta).as_deref(), Some("Meta one"));
        // The article first; empty and hidden paragraphs are skipped.
        let html = "<p>Cookies</p><article><nav><p>Menu</p></nav><p> </p><p>One\n two.</p>\
                    <p>Three.</p></article>";
        assert_eq!(summary(html).as_deref(), Some("One two. Three."));
        // Paragraphs stop once there is enough, and a long one is cut.
        let long = format!("<p>{}</p><p>Never</p>", "word ".repeat(200));
        let s = summary(&long).unwrap();
        assert!(s.ends_with('…') && !s.contains("Never"));
        assert_eq!(s.chars().count(), 500);
        assert_eq!(summary("<title>None</title>"), None);
    }

    #[test]
    fn a_video_length_is_in_whole_minutes_or_unknown() {
        for (duration, minutes) in [
            ("PT3M34S", Some(4)),
            ("PT3M", Some(3)),
            ("PT1S", Some(1)),
            ("PT11H22M33S", Some(683)),
            ("P0DT3M34S", Some(4)),
            ("P1DT1M", Some(1441)),
            ("PT10000M", Some(10_000)),
            ("PT10000M1S", None),
            ("PT2026691M52S", None),
            ("PT99999999999999999999M", None),
            ("PT0S", None),
            ("-PT3M", None),
            ("P1Y", None),
            ("PT", None),
            ("214", None),
            ("", None),
        ] {
            assert_eq!(video_minutes(duration), minutes, "{duration}");
        }
    }

    #[test]
    fn a_page_says_whether_it_is_a_video_and_how_long() {
        let url = Url::parse("https://example.org/").unwrap();
        let read = |kind: &str, data: &str| {
            let html = format!(
                r#"<meta property="og:type" content="{kind}">
                   <script type="application/ld+json">{{"@type": "WebSite"}}</script>
                   <script type="application/ld+json">not JSON</script>
                   <script type="application/ld+json">{data}</script>"#
            );
            let page = parse(&html, &url);
            (page.video, page.video_minutes)
        };
        let video = r#"{"@type": "VideoObject", "duration": "PT19M11S"}"#;
        let graph = format!(r#"{{"@graph": [{{"@type": "WebPage"}}, {video}]}}"#);
        let trailer = format!(r#"{{"@type": "Movie", "trailer": {video}}}"#);
        assert_eq!(read("video.other", video), (true, Some(20)));
        assert_eq!(read("video", &format!("[{video}]")), (true, Some(20)));
        assert_eq!(read("video.other", &graph), (true, Some(20)));
        assert_eq!(read("video.movie", &trailer), (true, None));
        let types = r#"{"@type": ["VideoObject", "LearningResource"], "duration": "PT19M"}"#;
        assert_eq!(read("video.other", types), (true, Some(19)));
        let related = format!(r#"[{{"@type": "VideoObject"}}, {video}]"#);
        assert_eq!(read("video.other", &related), (true, None));
        let both = format!(r#"{video}</script><meta itemprop="duration" content="PT5M"><script>"#);
        assert_eq!(read("video.other", &both), (true, Some(20)));
        let unknown = r#"{"@type": "VideoObject", "duration": 1151}"#;
        assert_eq!(read("video.other", unknown), (true, None));
        // An article with a video in it.
        assert_eq!(read("article", video), (false, None));
    }

    #[test]
    fn long_values_are_cut_on_a_character_boundary() {
        assert_eq!(cut("é".repeat(600), 500).chars().count(), 500);
        assert_eq!(cut("short".into(), 500), "short");
    }
}
