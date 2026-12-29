//! MCP server: six tools over the REST API, at `/mcp` and through `delire mcp`. Each call
//! becomes a REST request made with the caller's token, so permissions, validation and limits
//! are the API's own.

use std::sync::Arc;

use anyhow::Context;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header, request::Parts},
};
use rmcp::{
    ServerHandler, ServiceExt as _,
    handler::server::wrapper::Parameters,
    model::{
        CallToolResult, ContentBlock, Extensions, Implementation, ServerCapabilities, ServerConfig,
    },
    schemars::{self, JsonSchema},
    tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use tracing::{Instrument, Span};
use ulid::Ulid;

use crate::items::{AS_OF_HEADER, ItemPatch, NewItem, NoteChange, Sort, encode};

/// Where the MCP endpoint is served.
pub const PATH: &str = "/mcp";

const INSTRUCTIONS: &str = "\
délire is a reading queue. Items live in lists shared between members; each member archives, \
stars and annotates items for themselves, and unread items expire on their own. To curate a \
list: read its description and focuses with list_lists, see what members did with list_items \
(updated_since, include_states), then add a few well-chosen items with add_item.";

/// How a tool reaches the REST API.
#[derive(Clone)]
enum Api {
    /// In this process, with the `Authorization` header of the MCP request.
    Local(Router),
    /// Over HTTP, with one token.
    Remote {
        client: reqwest::Client,
        url: String,
        token: String,
    },
}

/// What the REST API answered.
struct Reply {
    status: StatusCode,
    as_of: Option<String>,
    body: String,
}

impl Api {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        call: &Extensions,
    ) -> anyhow::Result<Reply> {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        match self {
            Api::Local(router) => {
                let mut req = Request::builder()
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json");
                let caller = call.get::<Parts>();
                if let Some(auth) = caller.and_then(|p| p.headers.get(header::AUTHORIZATION)) {
                    req = req.header(header::AUTHORIZATION, auth);
                }
                let request = caller.and_then(|p| p.extensions.get::<Span>());
                let span = tracing::error_span!(
                    parent: request.and_then(Span::id),
                    "tool",
                    api = %method,
                    // Without the query, as in the request log.
                    path = path.split('?').next(),
                );
                let req = req.method(method).body(Body::from(body))?;
                let res = router.clone().oneshot(req).instrument(span).await?;
                Ok(Reply {
                    status: res.status(),
                    as_of: as_of(res.headers()),
                    body: String::from_utf8(to_bytes(res.into_body(), usize::MAX).await?.into())?,
                })
            }
            Api::Remote { client, url, token } => {
                let res = client
                    .request(method, format!("{url}{path}"))
                    .bearer_auth(token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(body)
                    .send()
                    .await?;
                Ok(Reply {
                    status: res.status(),
                    as_of: as_of(res.headers()),
                    body: res.text().await?,
                })
            }
        }
    }
}

fn as_of(headers: &header::HeaderMap) -> Option<String> {
    Some(headers.get(AS_OF_HEADER)?.to_str().ok()?.to_owned())
}

#[derive(Deserialize, JsonSchema)]
struct AddItem {
    /// The list's id, from list_lists.
    list_id: String,
    #[serde(flatten)]
    item: NewItem,
}

#[derive(Deserialize, JsonSchema)]
struct ListItems {
    /// The list's id, from list_lists.
    list_id: String,
    /// The search, such as `tag:nlp -is:archived "small models"`. Empty for every item.
    q: Option<String>,
    /// The `as_of` of an earlier call: only what changed since then.
    updated_since: Option<String>,
    /// Defaults to `score`.
    sort: Option<Sort>,
    /// Add every member's status, favourite and note to each item.
    #[serde(default)]
    include_states: bool,
}

#[derive(Deserialize, JsonSchema)]
struct GetItem {
    /// The item's id.
    item_id: String,
}

#[derive(Deserialize, JsonSchema)]
struct UpdateItem {
    /// The item's id.
    item_id: String,
    #[serde(flatten)]
    patch: ItemPatch,
}

#[derive(Deserialize, JsonSchema)]
struct SetNote {
    /// The item's id.
    item_id: String,
    #[serde(flatten)]
    change: NoteChange,
}

#[derive(Clone)]
struct Tools {
    api: Api,
}

/// The id as a path segment. Only ULIDs pass, so an argument cannot name another endpoint.
fn id(id: &str) -> Result<Ulid, CallToolResult> {
    Ulid::from_string(id).map_err(|_| failure(format!("not an id: {id}")))
}

fn failure(message: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

fn success(value: &Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
}

impl Tools {
    /// Calls the REST API; its refusals become tool errors the agent can read.
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        call: &Extensions,
    ) -> Result<(Reply, Value), CallToolResult> {
        let reply = self
            .api
            .send(method, path, body, call)
            .await
            .map_err(|err| {
                tracing::warn!(%err, "MCP tool could not reach the API");
                failure(format!("could not reach délire: {err}"))
            })?;
        let value: Option<Value> = serde_json::from_str(&reply.body).ok();
        match value {
            Some(value) if reply.status.is_success() => Ok((reply, value)),
            value => {
                let detail = value
                    .as_ref()
                    .and_then(|v| v["error"].as_str())
                    .unwrap_or(&reply.body);
                Err(failure(
                    format!("{} {detail}", reply.status).trim_end().to_owned(),
                ))
            }
        }
    }
}

#[tool_router]
impl Tools {
    /// The lists you are a member of, with your permission on each (viewer, editor or owner;
    /// adding and updating need editor) and its description: what the list is for, and often
    /// instructions for curators, such as where to look. `focuses` say what to look for at the
    /// moment, on top of the description: they come first, all of them apply, and what the
    /// description leaves out stays out. Each ends on its own (`ends_at`). Read both before
    /// adding anything.
    #[tool(annotations(read_only_hint = true))]
    async fn list_lists(&self, call: Extensions) -> Result<CallToolResult, CallToolResult> {
        let (_, lists) = self.call(Method::GET, "/api/v1/lists", None, &call).await?;
        Ok(success(&lists))
    }

    /// Add an item to a list. Only the URL is required: the title, source, summary, length
    /// (`read_minutes`) and image you leave out are read from the page. Say in `why` why it
    /// matters to this list, in one line.
    ///
    /// Importance sets how high the item ranks and when it expires if nobody reads it (default
    /// durations, which a list can change): `must` (read this, it matters; never expires),
    /// `high` (clearly relevant; 30 days), `normal` (probably interesting; 14 days, the
    /// default), `low` (nice to have; 5 days). Keep `must` rare.
    ///
    /// Returns `created` and `item`. `created: false` means the URL is already in the list:
    /// the item is returned unchanged, with what each member did with it. Do not retry. If it
    /// matters more now, raise its importance with update_item.
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn add_item(
        &self,
        Parameters(args): Parameters<AddItem>,
        call: Extensions,
    ) -> Result<CallToolResult, CallToolResult> {
        let path = format!("/api/v1/lists/{}/items", id(&args.list_id)?);
        let (reply, item) = self
            .call(Method::POST, &path, Some(json!(args.item)), &call)
            .await?;
        let created = reply.status == StatusCode::CREATED;
        Ok(success(&json!({"created": created, "item": item})))
    }

    /// Search a list's items, archived ones included. Items are kept forever, so narrow the
    /// search on a list that has been running for a while.
    ///
    /// `q` words must all match the title, URL, source or tags; quotes keep a phrase; a `-`
    /// before a word or filter excludes it. Filters: `is:unread`, `is:archived`, `is:fav`,
    /// `is:new`, `reason:read`, `reason:not_interesting`, `reason:expired` (all about your own
    /// status, not other members'), `has:note` (your own note), `has:why`, `importance:must`
    /// (or high, normal, low), `type:paper` (or article, post, video, rss, other), `tag:nlp`,
    /// `is:tagged` (has any tag), `title:rust`, `url:github.com` and `source:arxiv` (contain),
    /// `by:alice` (who added it), `age:<7d` or `age:>2w` (time since added, in `h`, `d` or
    /// `w`), `expires:<7d` or `expires:>2w` (unread, and leaves your own queue in less or more than
    /// that), `length:<20` or `length:>20` (minutes, `read_minutes`). `fits:20` picks what to read
    /// in 20 minutes among what the rest finds, best score first, skipping items too long for the
    /// time left or without a length: `is:unread fits:20` for your own queue.
    ///
    /// To learn what members did, set `include_states`: each item then has every member's
    /// status (archived as `read` or `not_interesting`, or `expired` untouched), favourite and
    /// note. Returns `items` and `as_of`: keep `as_of` and pass it as `updated_since` next time
    /// to get only the items added or edited, or whose status, favourite or note changed for
    /// any member, since then. An item may come back twice; none is missed.
    #[tool(annotations(read_only_hint = true))]
    async fn list_items(
        &self,
        Parameters(args): Parameters<ListItems>,
        call: Extensions,
    ) -> Result<CallToolResult, CallToolResult> {
        let path = format!(
            "/api/v1/lists/{}/items?q={}&updated_since={}&sort={}&include={}",
            id(&args.list_id)?,
            encode(args.q.as_deref().unwrap_or_default()),
            encode(args.updated_since.as_deref().unwrap_or_default()),
            args.sort.unwrap_or_default().code(),
            if args.include_states { "states" } else { "" },
        );
        let (reply, items) = self.call(Method::GET, &path, None, &call).await?;
        Ok(success(&json!({"as_of": reply.as_of, "items": items})))
    }

    /// One item, with every member's status, favourite and note. For an item of type paper, `paper`
    /// has its authors, year, venue, whether it was `retracted` and its BibTeX entry, once its
    /// `state` is `found`.
    #[tool(annotations(read_only_hint = true))]
    async fn get_item(
        &self,
        Parameters(args): Parameters<GetItem>,
        call: Extensions,
    ) -> Result<CallToolResult, CallToolResult> {
        let path = format!("/api/v1/items/{}", id(&args.item_id)?);
        let (_, item) = self.call(Method::GET, &path, None, &call).await?;
        Ok(success(&item))
    }

    /// Change an item for every member: importance, title, summary, why, tags, type or source.
    /// Fields you leave out are kept; `tags` replaces them all. Changing the importance
    /// recomputes when it expires. `list_id` moves the item to another list, where you must be
    /// an editor too. It does not bring an archived item back to a member's queue.
    #[tool(annotations(destructive_hint = false, idempotent_hint = true))]
    async fn update_item(
        &self,
        Parameters(args): Parameters<UpdateItem>,
        call: Extensions,
    ) -> Result<CallToolResult, CallToolResult> {
        let path = format!("/api/v1/items/{}", id(&args.item_id)?);
        let (_, item) = self
            .call(Method::PATCH, &path, Some(json!(args.patch)), &call)
            .await?;
        Ok(success(&item))
    }

    /// Set your own note on an item. It replaces your previous note, and an empty one clears
    /// it. Every member of the list sees it.
    #[tool(annotations(destructive_hint = true, idempotent_hint = true))]
    async fn set_note(
        &self,
        Parameters(args): Parameters<SetNote>,
        call: Extensions,
    ) -> Result<CallToolResult, CallToolResult> {
        let path = format!("/api/v1/items/{}/note", id(&args.item_id)?);
        let (_, item) = self
            .call(Method::PUT, &path, Some(json!(args.change)), &call)
            .await?;
        Ok(success(&item))
    }
}

#[tool_handler]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("delire", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// The streamable HTTP endpoint, calling `api` (the REST routes behind [`crate::auth`]).
/// Stateless: every request carries its token, and nothing is kept between two.
pub fn service(api: Router) -> StreamableHttpService<impl ServerHandler, NeverSessionManager> {
    let tools = Tools {
        api: Api::Local(api),
    };
    // Any Host: the instance sits behind a proxy under its own name, and the required token
    // already stops DNS rebinding, since a browser never sends it on its own.
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .disable_allowed_hosts();
    StreamableHttpService::new(move || Ok(tools.clone()), Arc::default(), config)
}

/// Serves the tools on stdin and stdout until stdin closes, calling the instance at `url`.
pub async fn stdio(url: &str, token: String) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        // A followed redirect turns a POST into a GET; better to report the wrong URL.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(60))
        .build()?;
    let tools = Tools {
        api: Api::Remote {
            client,
            url: url.trim_end_matches('/').to_owned(),
            token,
        },
    };
    let running = tools
        .serve(rmcp::transport::stdio())
        .await
        .context("starting the MCP server")?;
    running.waiting().await?;
    Ok(())
}
