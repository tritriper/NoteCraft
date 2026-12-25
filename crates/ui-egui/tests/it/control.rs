//! Acceptance tests of US-L0-09 (control channel). Real TCP on 127.0.0.1, port 0, no window: the
//! test thread plays the UI thread (it owns the `ControlHost` and polls it) and a client thread
//! plays the agent. Nothing here asserts a timing; waits are upper guards only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui_kittest::Harness;
use notecraft_engine::{CmdResult, CommandSpec, Ctx, Field, Handler, Kind, ParamsSchema, Registry, Session};
use notecraft_ui_egui::{ControlConfig, ControlHost, NotecraftApp, register_commands};
use serde_json::{Map, Value, json};

const GUARD: Duration = Duration::from_secs(30);

// ---- fixtures ----

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("nc-us09-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn dir(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn enabled(_: &Session) -> Option<&'static str> {
    None
}

static WRITE_FIELDS: [Field; 2] = [
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "workspace path" },
    Field { name: "text", kind: Kind::String { max_len: 4096 }, required: true, description: "content" },
];
static APPEND_FIELDS: [Field; 1] =
    [Field { name: "line", kind: Kind::String { max_len: 256 }, required: true, description: "line appended to pages/log.md" }];

fn text(p: &Map<String, Value>, key: &str) -> String {
    p.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn write_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    ctx.write(&text(p, "path"), text(p, "text").as_bytes());
    Ok(json!({ "written": true }))
}

/// Stages a write, then fails: the staged write must never reach the disk.
fn fail_after_write(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    ctx.write(&text(p, "path"), text(p, "text").as_bytes());
    Err(notecraft_engine::CmdError::new(notecraft_engine::ErrorCode::Io, "fixture failure").with_detail("why", "fixture"))
}

fn append_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut bytes = ctx.read("pages/log.md")?.unwrap_or_default();
    bytes.extend_from_slice(text(p, "line").as_bytes());
    bytes.push(b'\n');
    ctx.write("pages/log.md", &bytes);
    Ok(json!({}))
}

fn fixture(id: &'static str, fields: &'static [Field], run: fn(&mut Ctx<'_>, &Map<String, Value>) -> CmdResult) -> CommandSpec {
    CommandSpec {
        id,
        label: "Test fixture",
        location: "Test",
        shortcut: None,
        params: ParamsSchema(fields),
        mutates: true,
        enabled,
        run: Handler::Apply(run),
    }
}

fn registry() -> Registry {
    let mut r = Registry::builtin();
    register_commands(&mut r).unwrap();
    r.register(fixture("test.write", &WRITE_FIELDS, write_handler)).unwrap();
    r.register(fixture("test.failAfterWrite", &WRITE_FIELDS, fail_after_write)).unwrap();
    r.register(fixture("test.appendLine", &APPEND_FIELDS, append_handler)).unwrap();
    r
}

/// The app's window state and session, listening on loopback port 0, tokens below `tokens`.
fn host(tokens: &Path, write_root: Option<&Path>) -> ControlHost {
    let mut app = NotecraftApp::new(registry());
    if let Some(root) = write_root {
        app = app.with_write_root(root.to_path_buf());
    }
    let mut host = ControlHost::new(app, Session::new(registry()));
    host.listen(&ControlConfig { port: 0, token_dir: tokens.to_path_buf() }).unwrap();
    host
}

/// Runs `client` on its own thread while this thread, the UI thread, polls the host.
fn drive<T: Send>(host: &mut ControlHost, client: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let handle = s.spawn(client);
        while !handle.is_finished() {
            host.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        handle.join().unwrap()
    })
}

struct Client {
    reader: BufReader<TcpStream>,
    out: TcpStream,
    next: u64,
}

impl Client {
    fn connect(port: u16) -> Client {
        let out = TcpStream::connect(("127.0.0.1", port)).unwrap();
        out.set_read_timeout(Some(GUARD)).unwrap();
        Client { reader: BufReader::new(out.try_clone().unwrap()), out, next: 1 }
    }

    fn send_raw(&mut self, line: &str) {
        self.out.write_all(line.as_bytes()).unwrap();
        self.out.write_all(b"\n").unwrap();
    }

    /// The next line, parsed; `None` at the end of the stream.
    fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(&line).unwrap()),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send_raw(&json!({ "id": id, "method": method, "params": params }).to_string());
        let reply = self.read().expect("a reply");
        assert_eq!(reply["id"], json!(id), "the reply names its request");
        reply
    }

    fn authed(port: u16, token: &str) -> Client {
        let mut c = Client::connect(port);
        let reply = c.call("auth", json!({ "token": token }));
        assert_eq!(reply["ok"], json!(true), "{reply}");
        c
    }

    fn execute(&mut self, command: &str, params: Value) -> Value {
        self.call("engine.execute", json!({ "command": command, "params": params }))
    }

    /// True when the server has closed this connection (end of stream, not a reply).
    fn closed(&mut self) -> bool {
        self.read().is_none()
    }
}

fn token_of(host: &ControlHost) -> String {
    std::fs::read_to_string(host.token_path().unwrap()).unwrap().trim().to_string()
}

fn create_workspace(host: &mut ControlHost, project: &Path) {
    host.execute("workspace.create", &json!({ "path": project.to_str().unwrap() })).unwrap();
}

/// Relative path and bytes of every file under `notecraft/` except `.cache` and `.local`.
fn tree(project: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for p in entries {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == ".cache" || rel == ".local" {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let root = project.join("notecraft");
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    out
}

// ---- AT-L0-09-a ----

#[test]
fn at_l0_09_a_a_client_with_the_token_file_runs_a_command_through_engine_execute() {
    let s = Scratch::new("a");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    assert!(token.len() >= 32, "a token file written by the server");
    let project = s.dir("proj");
    let path = project.to_str().unwrap().to_string();
    let (created, info, commands) = drive(&mut host, || {
        let mut c = Client::authed(port, &token);
        let created = c.execute("workspace.create", json!({ "path": path }));
        // Any other method name that is a command id runs as that command.
        let info = c.call("workspace.info", json!({}));
        (created, info, c.call("engine.commands", json!({})))
    });
    assert_eq!(created["ok"], json!(true), "{created}");
    assert!(created["result"].is_object());
    assert!(project.join("notecraft").is_dir(), "the command ran in the app's session");
    assert_eq!(info["ok"], json!(true), "{info}");
    let listed: Vec<&str> = commands["result"]["commands"].as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
    for id in ["workspace.create", "ui.screenshot", "ui.inspect", "test.write"] {
        assert!(listed.contains(&id), "{id} is listed: {listed:?}");
    }
}

#[test]
fn at_l0_09_a_the_session_is_the_apps_own_so_the_window_sees_what_the_client_did() {
    let s = Scratch::new("a2");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let path = s.dir("proj").to_str().unwrap().to_string();
    drive(&mut host, || {
        Client::authed(port, &token).execute("workspace.create", json!({ "path": path }));
    });
    let info = host.execute("workspace.info", &json!({})).unwrap();
    assert!(info.to_string().contains("notecraft"), "{info}");
}

#[test]
fn at_l0_09_a_the_server_listens_on_loopback_only_and_removes_its_token_file_when_dropped() {
    let s = Scratch::new("a3");
    let host = host(&s.dir("tokens"), None);
    let token_file = host.token_path().unwrap();
    assert!(token_file.is_file());
    assert!(TcpStream::connect(("127.0.0.1", host.port().unwrap())).is_ok());
    drop(host);
    assert!(!token_file.exists(), "a stale token must not outlive the app");
}

#[test]
fn ui_screenshot_and_ui_inspect_work_through_the_channel() {
    let s = Scratch::new("shot");
    let shots = s.dir("shots");
    let mut host = host(&s.dir("tokens"), Some(&shots));
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let (shot, outside, inspect) = drive(&mut host, || {
        let mut c = Client::authed(port, &token);
        let shot = c.call("ui.screenshot", json!({ "path": "w.png", "width": 320, "height": 200 }));
        let outside = c.call("ui.screenshot", json!({ "path": "../w.png" }));
        (shot, outside, c.call("ui.inspect", json!({})))
    });
    assert_eq!(shot["ok"], json!(true), "{shot}");
    assert!(std::fs::metadata(shots.join("w.png")).unwrap().len() > 100);
    assert_eq!(outside["ok"], json!(false));
    assert_eq!(outside["error"]["code"], json!("outside_roots"));
    assert_eq!(inspect["ok"], json!(true), "{inspect}");
    assert!(inspect["result"].to_string().contains("Open or create a workspace"), "the window's text is in the tree: {inspect}");
}

// ---- AT-L0-09-b ----

#[test]
fn at_l0_09_b_a_first_line_that_is_not_a_valid_auth_is_refused_and_the_connection_closed() {
    let s = Scratch::new("b");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let project = s.dir("proj");
    let path = project.to_str().unwrap().to_string();
    let wrong = "0".repeat(token.len());
    let lines = [
        json!({ "id": 1, "method": "engine.execute", "params": { "command": "workspace.create", "params": { "path": path } } }).to_string(),
        json!({ "id": 2, "method": "auth", "params": { "token": wrong } }).to_string(),
        json!({ "id": 3, "method": "auth", "params": {} }).to_string(),
        json!({ "id": 4, "method": "auth", "params": { "token": 7 } }).to_string(),
        "not json".to_string(),
        "[]".to_string(),
        String::new(),
    ];
    let replies = drive(&mut host, || {
        lines
            .iter()
            .map(|line| {
                let mut c = Client::connect(port);
                c.send_raw(line);
                let reply = c.read();
                (reply, c.closed())
            })
            .collect::<Vec<_>>()
    });
    for (line, (reply, closed)) in lines.iter().zip(replies) {
        let reply = reply.unwrap_or_else(|| panic!("an answer to {line:?}"));
        assert_eq!(reply["ok"], json!(false), "{line:?}");
        assert!(reply["error"]["message"].as_str().unwrap().contains("authentication required"), "{line:?}: {reply}");
        assert!(closed, "{line:?}: the connection is closed after the answer");
    }
    assert!(!project.join("notecraft").exists(), "nothing ran before authentication");
}

#[test]
fn at_l0_09_b_a_connection_that_sends_nothing_does_not_block_other_clients() {
    let s = Scratch::new("b2");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let reply = drive(&mut host, || {
        let idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let reply = Client::authed(port, &token).call("engine.commands", json!({}));
        let _ = idle.shutdown(Shutdown::Both);
        reply
    });
    assert_eq!(reply["ok"], json!(true), "another client is served while one is silent");
}

#[test]
fn a_line_longer_than_the_limit_is_refused_and_the_connection_closed() {
    let s = Scratch::new("long");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let reply = drive(&mut host, || {
        let mut c = Client::authed(port, &token);
        let big = "x".repeat(2 * 1024 * 1024);
        let _ = c.out.write_all(big.as_bytes());
        let _ = c.out.write_all(b"\n");
        let reply = c.read();
        let mut rest = Vec::new();
        let _ = c.reader.read_to_end(&mut rest);
        reply
    });
    assert_eq!(reply.map(|r| r["ok"].clone()), Some(json!(false)));
}

// ---- AT-L0-09-c ----

#[test]
fn at_l0_09_c_a_failed_command_replies_with_the_error_object_and_leaves_the_workspace_unchanged() {
    let s = Scratch::new("c");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let project = s.dir("proj");
    create_workspace(&mut host, &project);
    let before = tree(&project);
    let replies = drive(&mut host, || {
        let mut c = Client::authed(port, &token);
        [
            c.execute("test.failAfterWrite", json!({ "path": "pages/x.md", "text": "partial" })),
            c.execute("test.write", json!({ "path": "pages/x.md" })),
            c.execute("test.write", json!({ "path": "pages/x.md", "text": "t", "extra": 1 })),
            c.execute("no.such", json!({})),
            c.call("engine.execute", json!({ "params": {} })),
            c.call("engine.execute", json!([])),
        ]
    });
    for reply in &replies {
        assert_eq!(reply["ok"], json!(false), "{reply}");
        let e = &reply["error"];
        assert!(e["code"].is_string() && e["message"].is_string() && e["details"].is_object(), "{reply}");
    }
    assert_eq!(replies[0]["error"]["code"], json!("io"));
    assert_eq!(replies[3]["error"]["code"], json!("unknown_command"));
    assert_eq!(before, tree(&project), "no file changed");
}

// ---- AT-L1-29-a ----

/// As `drive`, with a window: `client` talks to an app that is drawn frame after frame.
fn drive_window<T: Send>(h: &mut Harness<'static, ControlHost>, client: impl FnOnce(Client) -> T + Send) -> T {
    let (port, token) = (h.state().port().unwrap(), token_of(h.state()));
    std::thread::scope(|s| {
        let handle = s.spawn(move || client(Client::authed(port, &token)));
        while !handle.is_finished() {
            h.step();
        }
        handle.join().unwrap()
    })
}

fn window(tokens: &Path, project: &Path) -> Harness<'static, ControlHost> {
    let mut host = host(tokens, None);
    create_workspace(&mut host, project);
    Harness::builder().with_size(egui::vec2(1000.0, 640.0)).build_ui_state(|ui, host: &mut ControlHost| host.ui(ui), host)
}

/// The nodes of `ui.inspect` with this role and a label that holds `label`.
fn nodes(c: &mut Client, role: &str, label: &str) -> Vec<Value> {
    let tree = c.call("ui.inspect", json!({}));
    let all = tree["result"]["nodes"].as_array().unwrap();
    all.iter().filter(|n| n["role"] == role && n["label"].as_str().unwrap_or("").contains(label)).cloned().collect()
}

fn reason(reply: &Value) -> &str {
    assert_eq!(reply["ok"], json!(false), "{reply}");
    reply["error"]["details"]["reason"].as_str().unwrap_or("")
}

#[test]
fn at_l1_29_a_an_agent_clicks_types_and_presses_keys_on_what_it_finds() {
    let s = Scratch::new("drive");
    let mut h = window(&s.dir("tokens"), &s.dir("project"));
    drive_window(&mut h, |mut c| {
        let button = nodes(&mut c, "Button", "New page").remove(0);
        let clicked = c.call("ui.click", json!({ "id": button["id"] }));
        assert_eq!(clicked["result"]["element"]["label"], "New page", "{clicked}");
        // The next request sees what the click did, with no wait of the client's own.
        let pages = c.call("page.list", json!({}));
        assert_eq!(pages["result"]["items"].as_array().unwrap().len(), 1, "{pages}");
        let page = pages["result"]["items"][0]["id"].clone();
        c.call("ui.openPage", json!({ "page": page }));
        let line = nodes(&mut c, "Paragraph", "Empty page").remove(0);
        c.call("ui.click", json!({ "id": line["id"] }));
        let long = "x".repeat(120);
        for (method, params) in [
            ("ui.text", json!({ "text": "# Plan" })),
            ("ui.key", json!({ "key": "Enter" })),
            ("ui.text", json!({ "text": long })),
            ("ui.key", json!({ "key": "Mod+Shift+Home" })),
            ("ui.key", json!({ "key": "Mod+B" })),
        ] {
            let reply = c.call(method, params);
            assert_eq!(reply["ok"], json!(true), "{reply}");
        }
        let body = c.call("page.get", json!({ "page": page, "format": "markdown" }));
        assert!(body["result"]["markdown"].as_str().unwrap().ends_with(&format!("# Plan\n\n**{long}**\n")), "{body}");
        c.call("engine.execute", json!({ "command": "ui.key", "params": { "key": "Mod+Z" } }));
        let body = c.call("page.get", json!({ "page": page, "format": "markdown" }));
        assert!(!body["result"]["markdown"].as_str().unwrap().contains("**"), "{body}");
        let state = c.call("workspace.inspect", json!({}));
        let state = &state["result"];
        assert_eq!((&state["open"], &state["page"]["page"], &state["canRedo"]), (&json!(true), &page, &json!(true)), "{state}");
        assert_eq!((&state["selection"]["page"], &state["workspace"]["pages"]), (&page, &json!(1)), "{state}");
        // A panel is there for the request after the key that opens it, and takes the text.
        c.call("ui.key", json!({ "key": "Mod+Shift+P" }));
        c.call("ui.text", json!({ "text": "open trash" }));
        c.call("ui.key", json!({ "key": "Enter" }));
        assert!(!nodes(&mut c, "Heading", "Trash").is_empty());
    });
}

#[test]
fn an_element_that_cannot_be_reached_is_refused_and_nothing_happens() {
    let s = Scratch::new("reach");
    let mut h = window(&s.dir("tokens"), &s.dir("project"));
    drive_window(&mut h, |mut c| {
        assert_eq!(reason(&c.call("ui.text", json!({ "text": "a" }))), "noFocus");
        assert_eq!(reason(&c.call("ui.click", json!({ "id": "12" }))), "noElement");
        assert_eq!(c.call("ui.click", json!({}))["error"]["code"], "invalid_params");
        assert_eq!(c.call("ui.key", json!({ "key": "Mod+" }))["error"]["code"], "invalid_params");
        assert_eq!(c.call("ui.text", json!({ "text": "a\nb" }))["error"]["code"], "invalid_params");
        assert_eq!(reason(&c.call("ui.key", json!({ "key": "Mod+V" }))), "emptyClipboard");
        for title in ["Same", "Same"] {
            c.call("page.create", json!({ "title": title }));
        }
        assert_eq!(reason(&c.call("ui.click", json!({ "role": "TreeItem", "label": "Same" }))), "ambiguous");
        for n in 0..40 {
            c.call("page.create", json!({ "title": format!("P{n}") }));
        }
        assert_eq!(reason(&c.call("ui.click", json!({ "role": "TreeItem", "label": "P39" }))), "notVisible");
        // Under the shortcut sheet, a button is there for no one.
        c.call("ui.shortcuts", json!({}));
        assert_eq!(reason(&c.call("ui.click", json!({ "role": "Button", "label": "New page" }))), "covered");
        assert_eq!(c.call("ui.click", json!({ "role": "Button", "label": "Close" }))["ok"], json!(true));
        assert_eq!(c.call("ui.click", json!({ "role": "Button", "label": "New page" }))["ok"], json!(true));
        assert_eq!(c.call("workspace.info", json!({}))["result"]["pages"], json!(43));
    });
}

#[test]
fn without_a_window_the_input_methods_are_refused() {
    let s = Scratch::new("d");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let replies = drive(&mut host, || {
        let mut c = Client::authed(port, &token);
        [("ui.click", json!({ "id": "1" })), ("ui.key", json!({ "key": "A" })), ("ui.text", json!({ "text": "a" }))].map(|(m, p)| c.call(m, p))
    });
    for reply in &replies {
        assert_eq!(reason(reply), "noWindow");
    }
}

// ---- startup error ----

#[test]
fn a_port_in_use_is_a_startup_error_naming_the_port_and_no_other_port_is_taken() {
    let s = Scratch::new("busy");
    let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let tokens = s.dir("tokens");
    let mut host = ControlHost::new(NotecraftApp::new(registry()), Session::new(registry()));
    let err = host.listen(&ControlConfig { port, token_dir: tokens.clone() }).unwrap_err();
    assert!(err.message().contains(&port.to_string()), "{err}");
    assert!(host.port().is_none(), "no fallback to another port");
    assert_eq!(std::fs::read_dir(&tokens).map(|d| d.count()).unwrap_or(0), 0, "no token file for a server that did not start");
}

// ---- AT-L0-11-a through the app's engine ----

#[test]
fn at_l0_11_a_writes_from_the_app_and_from_a_control_client_are_serialised_and_none_is_lost() {
    let s = Scratch::new("l11");
    let mut host = host(&s.dir("tokens"), None);
    let (port, token) = (host.port().unwrap(), token_of(&host));
    let project = s.dir("proj");
    create_workspace(&mut host, &project);
    const N: usize = 20;
    std::thread::scope(|scope| {
        let client = scope.spawn(|| {
            let mut c = Client::authed(port, &token);
            for i in 0..N {
                let reply = c.execute("test.appendLine", json!({ "line": format!("client-{i}") }));
                assert_eq!(reply["ok"], json!(true), "{reply}");
            }
        });
        // The window writes too, between the client's requests.
        for i in 0..N {
            host.execute("test.appendLine", &json!({ "line": format!("app-{i}") })).unwrap();
            host.poll();
        }
        while !client.is_finished() {
            host.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        client.join().unwrap();
    });
    let log = std::fs::read_to_string(project.join("notecraft/pages/log.md")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2 * N, "an update was lost: {lines:?}");
    for who in ["app", "client"] {
        let mine: Vec<&str> = lines.iter().copied().filter(|l| l.starts_with(who)).collect();
        let expected: Vec<String> = (0..N).map(|i| format!("{who}-{i}")).collect();
        assert_eq!(mine, expected.iter().map(String::as_str).collect::<Vec<_>>(), "{who}: each line once, in its own order");
    }
}
