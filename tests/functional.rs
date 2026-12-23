//! The real binary, run as a user would: its commands, its server and its MCP over stdio, each
//! test in a directory of its own. What the router answers in detail is in `http.rs`.
#![cfg(unix)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use reqwest::{Client, Method, RequestBuilder, header, redirect};
use serde_json::{Value, json};
use ulid::Ulid;

/// Far more than anything here takes, so that only a hang reaches it.
const LIMIT: Duration = Duration::from_secs(60);
const ALICE: &str = "alice@mail.test";
/// Refused before connecting, so nothing leaves the machine.
const PAGE: &str = "http://127.0.0.1:1/page";

/// Waits for `check` to give something.
fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(start.elapsed() < LIMIT, "waited too long for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// A process that does not outlive its test.
struct Process(Child);

impl Process {
    fn wait(&mut self, what: &str) -> ExitStatus {
        wait_for(what, || self.0.try_wait().unwrap())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---------- Commands ----------

/// An instance's directory, where its commands run. Its data goes to `data`, the default.
struct Instance {
    dir: PathBuf,
}

/// What a command that ended left.
struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Output {
    /// Its stdout, which it must have ended well to give.
    #[track_caller]
    fn ok(self) -> String {
        assert_eq!(self.code, Some(0), "{}", self.stderr);
        assert_eq!(self.stderr, "");
        self.stdout
    }

    /// Checks that it failed with `code`, saying `message` on stderr only.
    #[track_caller]
    fn fails(self, code: i32, message: &str) {
        assert_eq!(self.code, Some(code), "{}", self.stderr);
        assert!(self.stderr.contains(message), "{}", self.stderr);
        assert_eq!(self.stdout, "");
    }
}

impl Instance {
    fn new() -> Self {
        let name = format!("functional-{}", Ulid::generate());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir(&dir).unwrap();
        Instance { dir }
    }

    /// `delire` with `args`, and of its settings in the environment only `env`.
    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_delire"));
        for (name, _) in std::env::vars_os() {
            if name == "RUST_LOG" || name.to_string_lossy().starts_with("DELIRE_") {
                command.env_remove(name);
            }
        }
        command
            .args(args)
            .envs(env.iter().copied())
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    /// Runs a command to its end. It prints less than a pipe holds, so it never blocks on that.
    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut process = Process(self.command(args, env).spawn().unwrap());
        let code = process.wait(&format!("{args:?} to end")).code();
        let (mut stdout, mut stderr) = (String::new(), String::new());
        let child = &mut process.0;
        let mut pipe = child.stdout.take().unwrap();
        pipe.read_to_string(&mut stdout).unwrap();
        let mut pipe = child.stderr.take().unwrap();
        pipe.read_to_string(&mut stderr).unwrap();
        Output {
            code,
            stdout,
            stderr,
        }
    }

    /// Creates the admin `alice`, without a password, and gives an API token of hers.
    fn token(&self) -> String {
        self.run(&["admin", "create-user", ALICE]).ok();
        let secret = self
            .run(&["token", "create", "--user", ALICE, "--name", "cli"])
            .ok();
        secret.trim_end().to_owned()
    }

    async fn serve(&self) -> Server {
        let env = [
            ("DELIRE_LISTEN", "127.0.0.1:0"),
            ("DELIRE_LOG_FORMAT", "json"),
        ];
        self.serve_with(&["serve"], &env).await
    }

    /// Starts a server, which must listen on port 0 and log JSON, and waits until it answers.
    async fn serve_with(&self, args: &[&str], env: &[(&str, &str)]) -> Server {
        let mut command = self.command(args, env);
        let mut process = Process(command.stderr(Stdio::inherit()).spawn().unwrap());
        let stdout = BufReader::new(process.0.stdout.take().unwrap());
        let logs = Arc::new(Mutex::new(Vec::new()));
        // Reads to the end, or a full pipe would block the server.
        let reader = thread::spawn({
            let logs = logs.clone();
            move || {
                for line in stdout.lines() {
                    logs.lock().unwrap().push(line.unwrap());
                }
            }
        });
        let addr = wait_for("the server to listen", || {
            if let Some(status) = process.0.try_wait().unwrap() {
                panic!("the server stopped, {status}: {:?}", logs.lock().unwrap());
            }
            logs.lock().unwrap().iter().find_map(|line| {
                let line: Value = serde_json::from_str(line).ok()?;
                let fields = &line["fields"];
                (fields["message"] == "listening")
                    .then(|| fields["addr"].as_str().unwrap().parse().unwrap())
            })
        });
        let http = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(LIMIT)
            .build()
            .unwrap();
        let server = Server {
            process,
            addr,
            logs,
            reader,
            http,
        };
        // It listens a little before it handles SIGTERM; once it answers, it does both.
        let ready = server.request(Method::GET, "/healthz").send().await;
        assert_eq!(ready.unwrap().status(), 200);
        server
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------- Server ----------

struct Server {
    process: Process,
    addr: SocketAddr,
    logs: Arc<Mutex<Vec<String>>>,
    reader: JoinHandle<()>,
    http: Client,
}

impl Server {
    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, self.url() + path)
    }

    /// Calls the REST API: the status, and the JSON answered or null.
    async fn api(&self, token: &str, method: Method, path: &str, body: Value) -> (u16, Value) {
        let mut req = self
            .request(method, &format!("/api/v1{path}"))
            .bearer_auth(token);
        if !body.is_null() {
            req = req
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        let res = req.send().await.unwrap();
        let status = res.status().as_u16();
        let body = res.text().await.unwrap();
        (status, serde_json::from_str(&body).unwrap_or_default())
    }

    /// Creates a list; returns its id.
    async fn new_list(&self, token: &str) -> String {
        let body = json!({"name": "Papers"});
        let (status, list) = self.api(token, Method::POST, "/lists", body).await;
        assert_eq!(status, 201, "{list}");
        list["id"].as_str().unwrap().to_owned()
    }

    /// Posts a form as a new browser: the status, and the session cookie if it logs in.
    async fn post(&self, path: &str, form: &[(&str, &str)]) -> (u16, Option<String>) {
        let page = self.request(Method::GET, path).send().await.unwrap();
        let csrf = cookie(&page, "delire_csrf").unwrap();
        let mut form = form.to_vec();
        form.push(("csrf", &csrf));
        let res = self
            .request(Method::POST, path)
            .header(header::COOKIE, format!("delire_csrf={csrf}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(serde_urlencoded::to_string(form).unwrap())
            .send()
            .await
            .unwrap();
        (res.status().as_u16(), cookie(&res, "delire_session"))
    }

    async fn login(&self, email: &str, password: &str) -> u16 {
        let form = [("email", email), ("password", password)];
        self.post("/login", &form).await.0
    }

    /// The lists of the user logged in with `session`.
    async fn lists(&self, session: &str) -> Value {
        let res = self
            .request(Method::GET, "/api/v1/lists")
            .header(header::COOKIE, format!("delire_session={session}"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        serde_json::from_str(&res.text().await.unwrap()).unwrap()
    }

    /// Stops it as Docker and systemd do, checks that it ends well and returns its logs.
    fn stop(mut self) -> String {
        let pid = self.process.0.id().to_string();
        let sent = Command::new("kill").args(["-TERM", &pid]).status().unwrap();
        assert!(sent.success());
        let status = self.process.wait("the server to stop");
        self.reader.join().unwrap();
        let logs = self.logs.lock().unwrap().join("\n");
        assert_eq!(status.code(), Some(0), "{status}: {logs}");
        logs
    }
}

fn cookie(res: &reqwest::Response, name: &str) -> Option<String> {
    res.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .find_map(|set| {
            let (pair, _) = set.to_str().unwrap().split_once(';')?;
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| value.to_owned())
        })
}

// ---------- Tests ----------

#[tokio::test]
async fn admin_commands_manage_accounts() {
    let delire = Instance::new();
    let first = delire
        .run(&["admin", "create-user", ALICE, "--password"])
        .ok();
    let bob = delire
        .run(&["admin", "create-user", "bob@mail.test", "--password"])
        .ok();
    delire
        .run(&["admin", "create-user", "alice"])
        .fails(1, "That is not an email address.");
    delire
        .run(&["admin", "create-user", ALICE])
        .fails(1, "Another account already has that email.");
    delire
        .run(&["admin", "reset-password", "nobody@mail.test"])
        .fails(1, "no user with the email nobody@mail.test");
    delire
        .run(&["admin", "disable-user", ALICE])
        .fails(1, "This is the only active admin");
    delire.run(&["admin", "nope"]).fails(2, "nope");

    // The commands act on a running server. The password is all they print.
    let server = delire.serve().await;
    assert_eq!(server.login(ALICE, first.trim_end()).await, 303);
    let second = delire.run(&["admin", "reset-password", ALICE]).ok();
    assert_eq!(server.login(ALICE, first.trim_end()).await, 401);
    assert_eq!(server.login(ALICE, second.trim_end()).await, 303);

    assert_eq!(server.login("bob@mail.test", bob.trim_end()).await, 303);
    let disabled = delire.run(&["admin", "disable-user", "bob@mail.test"]).ok();
    assert_eq!(disabled, "");
    assert_eq!(server.login("bob@mail.test", bob.trim_end()).await, 401);
}

#[test]
fn token_commands_manage_tokens() {
    let delire = Instance::new();
    let secret = delire.token();
    assert!(secret.starts_with("tsk_") && !secret.contains(char::is_whitespace));

    let list = ["token", "list", "--user", ALICE];
    let tokens = delire.run(&list).ok();
    let fields: Vec<&str> = tokens.trim_end().split('\t').collect();
    assert_eq!(fields[1], "cli");
    assert!(tokens.contains("last used never\texpires never"));
    assert!(!tokens.contains(&secret));

    let revoke = ["token", "revoke", "--user", ALICE, fields[0]];
    assert_eq!(delire.run(&revoke).ok(), "");
    assert_eq!(delire.run(&list).ok(), "");
    delire.run(&revoke).fails(1, "no live token");
    delire
        .run(&["token", "list", "--user", "nobody@mail.test"])
        .fails(1, "no user with the email nobody@mail.test");
    delire
        .run(&["token", "create", "--user", ALICE])
        .fails(2, "--name");
}

#[test]
fn logs_stay_out_of_what_commands_print() {
    let delire = Instance::new();
    delire.token();
    let args = ["token", "list", "--user", ALICE];
    let output = delire.run_with(&args, &[("RUST_LOG", "debug")]);
    assert_eq!(output.code, Some(0));
    assert_eq!(output.stdout.lines().count(), 1, "{}", output.stdout);
    assert!(output.stderr.contains("DEBUG"), "{}", output.stderr);
}

#[tokio::test]
async fn the_server_logs_who_asks_for_what_and_what_changes() {
    let delire = Instance::new();
    let token = delire.token();
    let server = delire.serve().await;
    let list = server.new_list(&token).await;
    server
        .api(&token, Method::GET, "/lists?private", Value::Null)
        .await;
    Mcp::Http(&server, &token).curate(&list, PAGE).await;
    assert_eq!(server.login("nobody@mail.test", "wrong").await, 401);
    let logs = server.stop();
    let lines: Vec<Value> = logs
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // The lines with this message, each with the request it belongs to.
    let find = |message: &str| -> Vec<(&Value, &Value)> {
        let lines = lines.iter().filter(|l| l["fields"]["message"] == message);
        lines.map(|l| (&l["fields"], &l["spans"][0])).collect()
    };

    assert_eq!(find("starting")[0].0["version"], env!("CARGO_PKG_VERSION"));
    let (created, request) = find("list created")[0];
    assert_eq!(created["list"], list.as_str());
    assert_eq!(request["method"], "POST");
    assert_eq!(request["path"], "/api/v1/lists");
    assert_eq!(request["ip"], "127.0.0.1");
    let user = &request["user"];
    assert!(user.is_string(), "{request}");
    // An MCP tool runs apart from its request, but is logged with it.
    let (added, request) = find("item added")[0];
    assert_eq!(added["list"], list.as_str());
    assert_eq!((&request["path"], &request["user"]), (&json!("/mcp"), user));
    let (_, request) = find("login failed")[0];
    assert_eq!(request["ip"], "127.0.0.1");

    let answered = find("answered");
    let of = |path: &str| answered.iter().filter(|(_, r)| r["path"] == path).count();
    assert_eq!(of("/api/v1/lists"), 2, "{logs}");
    let (get, request) = answered[1];
    assert_eq!((&get["status"], &request["user"]), (&json!(200), user));
    assert!(get["ms"].is_u64());
    // Health checks come every few seconds.
    assert_eq!(of("/healthz"), 0);
    assert!(
        !logs.contains("private") && !logs.contains("rmcp"),
        "{logs}"
    );
}

#[tokio::test]
async fn a_backup_of_a_running_server_can_be_served() {
    let delire = Instance::new();
    delire.run(&["backup", "copy.db"]).fails(1, "delire.db");
    let token = delire.token();
    let server = delire.serve().await;
    assert_eq!(delire.run(&["backup", "copy.db"]).ok(), "");

    let list = server.new_list(&token).await;
    delire
        .run(&["backup", "copy.db"])
        .fails(1, "copy.db already exists; --force replaces it");
    assert_eq!(delire.run(&["backup", "copy.db", "--force"]).ok(), "");
    server.stop();

    let restored = Instance::new();
    fs::create_dir(restored.dir.join("data")).unwrap();
    let to = restored.dir.join("data/delire.db");
    fs::copy(delire.dir.join("copy.db"), to).unwrap();
    let server = restored.serve().await;
    let (status, lists) = server.api(&token, Method::GET, "/lists", Value::Null).await;
    assert_eq!(status, 200, "{lists}");
    assert_eq!(lists[0]["id"], list.as_str());
}

#[tokio::test]
async fn a_server_starts_from_nothing_and_keeps_its_data() {
    let delire = Instance::new();
    let server = delire.serve().await;
    let home = server.request(Method::GET, "/").send().await.unwrap();
    assert_eq!(home.headers()[header::LOCATION], "/setup");
    let form = [
        ("email", ALICE),
        ("password", "correct horse"),
        ("repeat", "correct horse"),
    ];
    let (status, session) = server.post("/setup", &form).await;
    assert_eq!(status, 303);
    let session = session.unwrap();
    let lists = server.lists(&session).await;
    assert_eq!(lists.as_array().unwrap().len(), 1);
    let logs = server.stop();
    assert!(logs.contains("shutting down"), "{logs}");
    assert!(!logs.contains("stopping without them"), "{logs}");

    let server = delire.serve().await;
    assert_eq!(server.lists(&session).await, lists);
    assert_eq!(server.login(ALICE, "correct horse").await, 303);
    server.stop();
}

#[tokio::test]
async fn an_unfinished_request_holds_the_stop_for_five_seconds() {
    let delire = Instance::new();
    let token = delire.token();
    let server = delire.serve().await;
    let mut client = TcpStream::connect(server.addr).unwrap();
    client.set_read_timeout(Some(LIMIT)).unwrap();
    // The server says "continue" once it waits for the body, which never comes whole.
    write!(
        client,
        "POST /api/v1/lists HTTP/1.1\r\nHost: delire.test\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    BufReader::new(client.try_clone().unwrap())
        .read_line(&mut answer)
        .unwrap();
    assert!(answer.contains("100"), "{answer}");
    client.write_all(b"{").unwrap();

    let start = Instant::now();
    let logs = server.stop();
    let took = start.elapsed();
    assert!(logs.contains("stopping without them"), "{logs}");
    // Docker kills after 10 s.
    let expected = Duration::from_secs(5)..Duration::from_secs(9);
    assert!(expected.contains(&took), "{took:?}");
}

#[tokio::test]
async fn a_token_from_the_shell_follows_an_item_through_its_life() {
    let delire = Instance::new();
    let token = delire.token();
    let server = delire.serve().await;
    let list = server.new_list(&token).await;
    let items = format!("/lists/{list}/items");
    let call = |method, path: String, body| {
        let (server, token) = (&server, &token);
        async move { server.api(token, method, &path, body).await }
    };

    let (status, added) = call(Method::POST, items.clone(), json!({"url": PAGE})).await;
    assert_eq!(status, 201, "{added}");
    assert_eq!(added["title"], PAGE, "the page was not read");
    let item = format!("/items/{}", added["id"].as_str().unwrap());

    let patch = json!({"title": "A page", "importance": "high"});
    let (status, edited) = call(Method::PATCH, item.clone(), patch).await;
    assert_eq!(status, 200, "{edited}");
    let note = json!({"note": "Worth it"});
    let (status, noted) = call(Method::PUT, format!("{item}/note"), note).await;
    assert_eq!(status, 200, "{noted}");
    let (_, read) = call(Method::GET, item.clone(), Value::Null).await;
    assert_eq!(read["title"], "A page");
    assert_eq!(read["importance"], "high");
    assert_eq!(read["note"], "Worth it");
    assert_eq!(read["status"], "unread");

    let archive = json!({"status": "archived", "reason": "read"});
    let unarchive = json!({"status": "unread"});
    for (change, unread) in [(archive, 0), (unarchive, 1)] {
        let (status, changed) = call(Method::PUT, format!("{item}/status"), change.clone()).await;
        assert_eq!(status, 200, "{changed}");
        assert_eq!(changed["status"], change["status"]);
        let unread_items = format!("{items}?q=is:unread");
        let (_, queue) = call(Method::GET, unread_items, Value::Null).await;
        assert_eq!(queue.as_array().unwrap().len(), unread, "{queue}");
    }

    let (status, _) = call(Method::DELETE, item.clone(), Value::Null).await;
    assert_eq!(status, 204);
    let (status, _) = call(Method::GET, item, Value::Null).await;
    assert_eq!(status, 404);

    let tokens = delire.run(&["token", "list", "--user", ALICE]).ok();
    let id = tokens.split('\t').next().unwrap();
    delire.run(&["token", "revoke", "--user", ALICE, id]).ok();
    let (status, _) = call(Method::GET, items, Value::Null).await;
    assert_eq!(status, 401);
}

/// An MCP client, over either transport.
enum Mcp<'a> {
    Http(&'a Server, &'a str),
    Stdio(ChildStdin, mpsc::Receiver<String>),
}

impl Mcp<'_> {
    /// Sends one message; the answer, if it is a request.
    async fn send(&mut self, message: Value) -> Value {
        let answer = match self {
            Mcp::Http(server, token) => {
                let res = server
                    .request(Method::POST, "/mcp")
                    .bearer_auth(token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json, text/event-stream")
                    .body(message.to_string())
                    .send()
                    .await
                    .unwrap();
                assert!(res.status().is_success(), "{}", res.status());
                res.text().await.unwrap()
            }
            Mcp::Stdio(stdin, answers) => {
                writeln!(stdin, "{message}").unwrap();
                if message["id"].is_null() {
                    return Value::Null;
                }
                answers.recv_timeout(LIMIT).unwrap()
            }
        };
        if message["id"].is_null() {
            return Value::Null;
        }
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer["id"], message["id"], "{answer}");
        answer["result"].clone()
    }

    async fn tool(&mut self, name: &str, args: Value) -> Value {
        let params = json!({"name": name, "arguments": args});
        let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": params});
        let result = self.send(call).await;
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// What a curator does: looks at its lists, adds `url` to `list` and finds it there.
    async fn curate(&mut self, list: &str, url: &str) {
        let params = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"},
        });
        let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
        let result = self.send(hello).await;
        assert_eq!(result["serverInfo"]["name"], "delire", "{result}");
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;

        let lists = self.tool("list_lists", json!({})).await;
        assert_eq!(lists[0]["id"], list);
        let args = json!({"list_id": list, "url": url, "title": "Found", "tags": ["nlp"]});
        let added = self.tool("add_item", args).await;
        assert_eq!(added["created"], true, "{added}");
        let args = json!({"list_id": list, "q": "tag:nlp"});
        let found = self.tool("list_items", args).await;
        let mut found = found["items"].as_array().unwrap().iter();
        assert!(found.any(|item| item["url"] == url));
    }
}

#[tokio::test]
async fn mcp_works_over_stdio_and_http() {
    let delire = Instance::new();
    let token = delire.token();
    let server = delire.serve().await;
    let list = server.new_list(&token).await;

    let http = format!("{PAGE}/http");
    Mcp::Http(&server, &token).curate(&list, &http).await;

    let url = server.url();
    let args = ["mcp", "--url", &url];
    let mut command = delire.command(&args, &[("DELIRE_TOKEN", &token)]);
    // Its logs are not checked, and nobody would empty the pipe.
    command.stdin(Stdio::piped()).stderr(Stdio::null());
    let mut process = Process(command.spawn().unwrap());
    let stdin = process.0.stdin.take().unwrap();
    let stdout = BufReader::new(process.0.stdout.take().unwrap());
    let (sender, answers) = mpsc::channel();
    thread::spawn(move || {
        for line in stdout.lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let mut stdio = Mcp::Stdio(stdin, answers);
    stdio.curate(&list, &format!("{PAGE}/stdio")).await;
    // Closes its stdin.
    drop(stdio);
    assert_eq!(process.wait("delire mcp to end").code(), Some(0));

    delire.run(&["mcp"]).fails(1, "set DELIRE_TOKEN");
}

#[tokio::test]
async fn the_environment_wins_over_the_file() {
    let delire = Instance::new();
    let write = |name: &str, text: &str| fs::write(delire.dir.join(name), text).unwrap();
    let has_data = |dir: &str| delire.dir.join(dir).join("delire.db").exists();
    let create = ["admin", "create-user", ALICE];
    let with_file = ["--config", "delire.toml", "admin", "create-user", ALICE];
    write("delire.toml", "data_dir = \"from-file\"\n");

    delire.run(&with_file).ok();
    assert!(has_data("from-file"));
    // The file can itself be named in the environment.
    delire
        .run_with(&create, &[("DELIRE_CONFIG", "delire.toml")])
        .fails(1, "Another account already has that email.");
    let env = [("DELIRE_DATA_DIR", "from-env")];
    delire.run_with(&with_file, &env).ok();
    assert!(has_data("from-env"));
    assert!(!has_data("data"));

    // Nested settings, by either way.
    let off = "auth.local is off and auth.oidc is not set";
    delire
        .run_with(&create, &[("DELIRE_AUTH__LOCAL", "false")])
        .fails(1, off);
    write("off.toml", "[auth]\nlocal = false\n");
    let with_off = ["--config", "off.toml", "admin", "create-user", ALICE];
    delire.run(&with_off).fails(1, off);
    delire
        .run_with(&with_off, &[("DELIRE_AUTH__LOCAL", "true")])
        .ok();

    delire
        .run(&["--config", "missing.toml", "serve"])
        .fails(1, "missing.toml");
    delire
        .run_with(&["serve"], &[("DELIRE_LISTEN", "nowhere")])
        .fails(1, "invalid socket address");

    // A server that has everything from its file, but for one setting.
    write(
        "serve.toml",
        "listen = \"127.0.0.1:0\"\nlog_format = \"json\"\ndata_dir = \"unused\"\n",
    );
    let args = ["serve", "--config", "serve.toml"];
    let env = [("DELIRE_DATA_DIR", "served")];
    delire.serve_with(&args, &env).await.stop();
    assert!(has_data("served") && !has_data("unused"));
}
