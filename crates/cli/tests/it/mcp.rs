//! Acceptance tests of US-L0-06 (minimal MCP server). The shipped binary is driven over stdio for
//! the builtin commands; batch and the write lock need commands that change files, so there the
//! server runs in a child (this test binary run again) with the fixture registry, through the same
//! `notecraft_cli::run` entry as the binary. No test asserts a timing.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::{Value, json};

use crate::support::*;

const LIMIT: usize = 1024 * 1024;
const ARGS_ENV: &str = "NOTECRAFT_IT_MCP_ARGS";
const WAIT_ENV: &str = "NOTECRAFT_IT_MCP_WAIT_MS";

/// An MCP client on a child's stdio. Killed and reaped on drop.
pub(crate) struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next: u64,
}

impl Client {
    fn attach(mut child: Child) -> Client {
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = Vec::new();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(String::from_utf8_lossy(&buf).trim().to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Client { child, stdin, lines, next: 1 }
    }

    /// The shipped binary: `notecraft mcp --automation-read-root R --automation-write-root W [--workspace P]`.
    pub(crate) fn binary(root: &Path, workspace: Option<&Path>) -> Client {
        Client::binary_as(root, workspace, "it")
    }

    /// [`Client::binary`] for a client that names itself `name` at `initialize`.
    fn binary_as(root: &Path, workspace: Option<&Path>, name: &str) -> Client {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_notecraft"));
        cmd.arg("mcp").arg("--automation-read-root").arg(root).arg("--automation-write-root").arg(root);
        if let Some(w) = workspace {
            cmd.arg("--workspace").arg(w);
        }
        let child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut c = Client::attach(child);
        c.handshake_as(name);
        c
    }

    /// The server with the fixture commands, on `project`, waiting `wait` for another writer.
    fn fixture(root: &Path, project: &Path, wait: Duration) -> Client {
        Client::fixture_as(root, project, wait, "it")
    }

    /// [`Client::fixture`] for a client that names itself `name` at `initialize`.
    fn fixture_as(root: &Path, project: &Path, wait: Duration, name: &str) -> Client {
        let argv: Vec<String> =
            ["mcp", "--automation-read-root", path_str(root), "--automation-write-root", path_str(root), "--workspace", path_str(project)]
                .iter()
                .map(|s| s.to_string())
                .collect();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "mcp::child_server", "--nocapture", "--test-threads=1"])
            .env(ARGS_ENV, serde_json::to_string(&argv).unwrap())
            .env(WAIT_ENV, wait.as_millis().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut c = Client::attach(child);
        c.handshake_as(name);
        c
    }

    fn handshake_as(&mut self, name: &str) {
        let init = self
            .request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": name, "version": "0" } }));
        assert!(init.get("result").is_some(), "{init}");
        self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    }

    fn send_bytes(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(bytes).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn send(&mut self, v: &Value) {
        self.send_bytes(v.to_string().as_bytes());
    }

    /// The next JSON object the server wrote (the child's test harness may print other lines).
    fn recv(&mut self) -> Value {
        loop {
            let line = self.lines.recv_timeout(LONG).expect("the server answered");
            if line.starts_with('{')
                && let Ok(v) = serde_json::from_str::<Value>(&line)
            {
                return v;
            }
        }
    }

    /// Sends a request without waiting; returns its id.
    fn start(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.start(method, params);
        let reply = self.recv();
        assert_eq!(reply["id"], json!(id), "{reply}");
        reply
    }

    /// A `tools/call` result (the call itself must succeed at the protocol level).
    pub(crate) fn tool(&mut self, name: &str, args: Value) -> Value {
        let reply = self.request("tools/call", json!({ "name": name, "arguments": args }));
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    pub(crate) fn execute(&mut self, command: &str, params: Value) -> Value {
        self.tool("execute", json!({ "command": command, "params": params }))
    }

    fn ping_works(&mut self) {
        let reply = self.request("ping", json!({}));
        assert_eq!(reply["result"], json!({}), "{reply}");
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Closes stdin and returns the exit code.
    fn finish(&mut self) -> i32 {
        drop(self.stdin.take());
        let deadline = std::time::Instant::now() + LONG;
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                return s.code().expect("the server ended by a signal");
            }
            assert!(std::time::Instant::now() < deadline, "the server did not stop at end of input");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Not a test on its own: the child of `Client::fixture`. It runs the CLI entry with the fixture
/// registry on the real stdin, writing the protocol to stdout, and exits with its code.
#[test]
fn child_server() {
    let Some(args) = std::env::var_os(ARGS_ENV) else { return };
    let argv: Vec<String> = serde_json::from_str(args.to_str().unwrap()).unwrap();
    let argv: Vec<OsString> = argv.into_iter().map(OsString::from).collect();
    let wait: u64 = std::env::var(WAIT_ENV).unwrap().parse().unwrap();
    // The harness has just printed `test ... ` without a newline: the protocol starts on a fresh line.
    println!();
    let code = notecraft_cli::run(fixtures_config(Duration::from_millis(wait)), &argv, &mut std::io::stdout(), &mut std::io::stderr());
    std::process::exit(i32::from(code));
}

fn structured(result: &Value) -> &Value {
    &result["structuredContent"]
}

fn is_error(result: &Value) -> bool {
    result["isError"] == json!(true)
}

fn is_crockford_id(id: &str) -> bool {
    id.len() == 26 && id.chars().all(|c| "0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(c))
}

fn log_lines(project: &Path) -> Vec<String> {
    std::fs::read_to_string(project.join("notecraft/pages/log.md")).unwrap_or_default().lines().map(str::to_string).collect()
}

fn page(project: &Path, name: &str) -> PathBuf {
    project.join("notecraft/pages").join(name)
}

fn wait_for(marker: &Path) {
    let deadline = std::time::Instant::now() + LONG;
    while !marker.exists() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {}", marker.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}

// AT-L0-06-a
#[test]
fn at_l0_06_a_mcp_without_both_roots_exits_with_an_error_naming_both_flags() {
    let s = Scratch::new();
    let root = s.dir("root");
    let cases: Vec<Vec<OsString>> = vec![
        os(&[&"mcp"]),
        os(&[&"mcp", &"--automation-read-root", &root]),
        os(&[&"mcp", &"--automation-write-root", &root]),
        os(&[&"mcp", &"--workspace", &root]),
    ];
    for args in cases {
        let out = bin(&args);
        assert_ne!(out.code, 0, "{args:?}");
        assert!(out.stdout.is_empty(), "nothing is served without both roots: {args:?}");
        let text = out.stderr_text();
        assert!(text.contains("--automation-read-root") && text.contains("--automation-write-root"), "{args:?}: {text}");
    }
}

// AT-L0-06-b
#[test]
fn at_l0_06_b_tools_list_has_the_generic_tools_and_list_commands_returns_every_command() {
    let s = Scratch::new();
    let root = s.dir("root");
    let mut c = Client::binary(&root, None);
    let listed = c.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    for name in ["list_commands", "execute", "batch"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("{name} is listed"));
        assert_eq!(tool["inputSchema"]["type"], json!("object"), "{name}");
    }

    let cli = bin(&os(&[&"commands", &"--json"])).json();
    let expected: Vec<&Value> = cli.as_array().unwrap().iter().collect();
    assert!(!expected.is_empty());
    let all = c.tool("list_commands", json!({}));
    assert!(!is_error(&all), "{all}");
    let got = structured(&all)["commands"].as_array().unwrap();
    assert_eq!(got.len(), expected.len(), "every registered command is listed");
    for want in expected {
        let found = got.iter().find(|g| g["id"] == want["id"]).unwrap_or_else(|| panic!("{} is listed", want["id"]));
        assert_eq!(found["params"], want["params"], "{}: its schema", want["id"]);
        assert_eq!(found["mutates"], want["mutates"]);
    }
    let some = c.tool("list_commands", json!({ "query": "undo" }));
    let some = structured(&some)["commands"].as_array().unwrap();
    assert!(!some.is_empty() && some.len() < got.len(), "the query narrows the list");
}

// AT-L0-06-c
#[test]
fn at_l0_06_c_execute_workspace_create_makes_the_workspace_the_cli_then_reports() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = root.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let mut c = Client::binary(&root, None);
    let made = c.execute("workspace.create", json!({ "path": path_str(&project) }));
    assert!(!is_error(&made), "{made}");
    let id = structured(&made)["workspace"].as_str().unwrap().to_string();
    assert!(is_crockford_id(&id), "{id}");
    assert!(project.join("notecraft/workspace.json").is_file());
    assert_eq!(c.finish(), 0);

    let info = bin(&run_args("workspace.info", &json!({}), &project)).json();
    assert_eq!(info["workspace"], json!(id));
}

// AT-L0-06-d
#[test]
fn at_l0_06_d_a_command_error_is_a_tool_result_with_the_error_object() {
    let s = Scratch::new();
    let root = s.dir("root");
    let mut c = Client::binary(&root, None);
    let cases = [
        ("workspace.open", json!({ "path": path_str(&root.join("missing")) }), "not_found"),
        ("workspace.open", json!({}), "invalid_params"),
        ("no.such", json!({}), "unknown_command"),
    ];
    for (command, params, code) in cases {
        let result = c.execute(command, params);
        assert!(is_error(&result), "{command}: {result}");
        let error = structured(&result);
        assert_eq!(error["code"], json!(code), "{command}: {result}");
        assert!(error["message"].is_string() && error["details"].is_object(), "{result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(&format!("{code}: ")), "{text}");
    }
    c.ping_works();
}

// AT-L0-06-e
#[test]
fn at_l0_06_e_a_path_outside_the_roots_is_outside_roots() {
    let s = Scratch::new();
    let root = s.dir("root");
    let outside = s.dir("outside");
    let escape = root.join("..").join("outside").join("sneaky");
    let mut c = Client::binary(&root, None);
    for path in [outside.join("proj"), escape] {
        let result = c.execute("workspace.create", json!({ "path": path_str(&path) }));
        assert!(is_error(&result), "{result}");
        assert_eq!(structured(&result)["code"], json!("outside_roots"), "{result}");
    }
    let result = c.execute("workspace.open", json!({ "path": path_str(&outside) }));
    assert_eq!(structured(&result)["code"], json!("outside_roots"), "{result}");
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "nothing was made outside the roots");
    c.ping_works();
}

#[test]
fn a_request_over_one_mib_is_refused_and_the_server_keeps_serving() {
    let s = Scratch::new();
    let mut c = Client::binary(&s.dir("root"), None);
    let big = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping", "params": { "pad": "x".repeat(LIMIT + 16) } });
    c.send(&big);
    let reply = c.recv();
    assert_eq!(reply["error"]["code"], json!(-32600), "{reply}");
    c.ping_works();
}

#[test]
fn input_that_is_not_utf8_is_a_parse_error_and_the_server_keeps_serving() {
    let s = Scratch::new();
    let mut c = Client::binary(&s.dir("root"), None);
    c.send_bytes(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"\xff\xfe\"}");
    let reply = c.recv();
    assert_eq!(reply["error"]["code"], json!(-32700), "{reply}");
    c.send_bytes(b"{not json");
    assert_eq!(c.recv()["error"]["code"], json!(-32700));
    c.ping_works();
    assert_eq!(c.finish(), 0, "end of input is a clean stop");
}

#[test]
fn a_batch_is_one_undo_step() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let mut c = Client::fixture(&root, &project, LONG);
    let commands = json!([
        { "command": "test.write", "params": { "path": "pages/a.md", "text": "A" } },
        { "command": "test.write", "params": { "path": "pages/b.md", "text": "B" } },
    ]);
    let done = c.tool("batch", json!({ "commands": commands }));
    assert!(!is_error(&done), "{done}");
    assert_eq!(structured(&done)["results"].as_array().unwrap().len(), 2);
    assert!(page(&project, "a.md").is_file() && page(&project, "b.md").is_file());

    let undone = c.execute("edit.undo", json!({}));
    assert!(!is_error(&undone), "{undone}");
    assert!(!page(&project, "a.md").exists() && !page(&project, "b.md").exists(), "one undo took back the whole batch");
    let again = c.execute("edit.undo", json!({}));
    assert!(is_error(&again), "the batch was one step, nothing else to undo: {again}");
    let redone = c.execute("edit.redo", json!({}));
    assert!(!is_error(&redone), "{redone}");
    assert!(page(&project, "a.md").is_file() && page(&project, "b.md").is_file());
}

#[test]
fn a_batch_is_all_or_nothing_and_names_the_command_that_failed() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let mut c = Client::fixture(&root, &project, LONG);
    let cases = [
        // refused when validated, before anything runs
        json!([
            { "command": "test.write", "params": { "path": "pages/a.md", "text": "A" } },
            { "command": "test.write", "params": { "path": "pages/b.md" } },
        ]),
        // refused only when run: the second write targets a reserved folder
        json!([
            { "command": "test.write", "params": { "path": "pages/a.md", "text": "A" } },
            { "command": "test.write", "params": { "path": ".local/evil", "text": "B" } },
        ]),
    ];
    for commands in cases {
        let result = c.tool("batch", json!({ "commands": commands }));
        assert!(is_error(&result), "{result}");
        let error = structured(&result);
        assert!(error["code"].is_string(), "{result}");
        assert_eq!(error["details"]["index"], json!(1), "{result}");
        assert_eq!(error["details"]["command"], json!("test.write"), "{result}");
        assert!(!page(&project, "a.md").exists(), "the first command was not kept: {result}");
        let undo = c.execute("edit.undo", json!({}));
        assert!(is_error(&undo), "a failed batch leaves no undo step: {undo}");
    }
    c.ping_works();
}

#[test]
fn a_failed_batch_reports_the_failed_index_and_the_error_object_and_writes_nothing() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let mut c = Client::fixture(&root, &project, LONG);
    let commands = json!([
        { "command": "test.write", "params": { "path": "pages/a.md", "text": "A" } },
        { "command": "test.write", "params": { "path": "pages/b.md", "text": "B" } },
        { "command": "test.write", "params": { "path": ".local/evil", "text": "C" } },
    ]);
    let result = c.tool("batch", json!({ "commands": commands }));
    assert!(is_error(&result), "{result}");
    let error = structured(&result);
    assert!(error["code"].is_string() && error["message"].is_string(), "the error object of the failing command: {result}");
    assert_eq!(error["details"]["failedIndex"], json!(2), "{result}");
    assert_eq!(error["details"]["index"], json!(2), "{result}");
    assert!(!page(&project, "a.md").exists() && !page(&project, "b.md").exists(), "nothing was written: {result}");
    let undo = c.execute("edit.undo", json!({}));
    assert!(is_error(&undo), "a failed batch leaves no undo step: {undo}");
}

#[test]
fn the_mcp_server_holds_the_write_lock_as_an_mcp_process() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let ready = s.path().join("ready");
    let mut a = Client::fixture(&root, &project, LONG);
    a.start(
        "tools/call",
        json!({ "name": "execute", "arguments": { "command": "test.hold", "params": { "ready": path_str(&ready), "ms": 600_000, "line": "A" } } }),
    );
    wait_for(&ready);
    let record: Value = serde_json::from_slice(&std::fs::read(project.join("notecraft/.local/lock.json")).unwrap()).unwrap();
    assert_eq!(record["process"], json!("mcp"));
    assert_eq!(record["pid"], json!(a.pid()));

    // A second writer that waits a little is refused and told who holds the lock.
    let mut b = Client::fixture(&root, &project, Duration::from_millis(300));
    let refused = b.execute("test.appendLine", json!({ "path": "pages/log.md", "line": "B" }));
    assert!(is_error(&refused), "{refused}");
    let error = structured(&refused);
    assert_eq!(error["code"], json!("disabled"), "{refused}");
    assert_eq!(error["details"]["reason"], json!("locked"), "{refused}");
    assert_eq!(error["details"]["holder"]["process"], json!("mcp"), "{refused}");
    assert_eq!(error["details"]["holder"]["pid"], json!(a.pid()), "{refused}");
    assert!(log_lines(&project).is_empty(), "a refused write changes nothing");
    b.ping_works();
}

#[test]
fn a_second_writer_waits_for_the_mcp_holder_then_succeeds() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let ready = s.path().join("ready");
    let mut a = Client::fixture(&root, &project, LONG);
    let held = a.start(
        "tools/call",
        json!({ "name": "execute", "arguments": { "command": "test.hold", "params": { "ready": path_str(&ready), "ms": 1500, "line": "A" } } }),
    );
    wait_for(&ready);
    let mut b = Client::fixture(&root, &project, LONG);
    let appended = b.execute("test.appendLine", json!({ "path": "pages/log.md", "line": "B" }));
    assert!(!is_error(&appended), "B waited for the lock instead of failing: {appended}");
    let reply = a.recv();
    assert_eq!(reply["id"], json!(held));
    assert!(!is_error(&reply["result"]), "{reply}");
    assert_eq!(log_lines(&project), ["A", "B"], "no update was lost, A first");
}

// AT-L0-13-a
/// The CLI's `commands --json` and MCP `list_commands` list the same ids with identical entries
/// (params schema included), for the shipped registry and for one with extra fixture commands.
#[test]
fn at_l0_13_a_cli_commands_and_mcp_list_commands_agree_on_ids_and_schemas() {
    fn by_id(list: &Value) -> std::collections::BTreeMap<String, Value> {
        list.as_array().unwrap().iter().map(|c| (c["id"].as_str().unwrap().to_string(), c.clone())).collect()
    }
    let s = Scratch::new();
    let root = s.path().to_path_buf();
    let project = workspace(&s, "proj");

    let cli = by_id(&bin(&os(&[&"commands", &"--json"])).json());
    let mut shipped = Client::binary(&root, None);
    let mcp = by_id(&structured(&shipped.tool("list_commands", json!({})))["commands"]);
    assert!(!cli.is_empty());
    assert_eq!(cli, mcp, "shipped registry: same ids, same params schemas and flags");

    let cli = by_id(&lib_with(fixtures_config(LONG), &os(&[&"commands", &"--json"])).json());
    let mut fixture = Client::fixture(&root, &project, LONG);
    let mcp = by_id(&structured(&fixture.tool("list_commands", json!({})))["commands"]);
    assert!(cli.len() > 1, "the fixture commands are listed");
    assert_eq!(cli, mcp, "fixture registry: same ids, same params schemas and flags");
}

// AT-L1-01-f (the MCP half; the CLI half is in pages.rs; the window listing moves to US-L1-24, G2-12)
#[test]
fn at_l1_01_f_mcp_execute_page_create_writes_the_file_and_returns_the_page_id() {
    let s = Scratch::new();
    let root = s.dir("root");
    let p = root.join("proj");
    std::fs::create_dir_all(&p).unwrap();
    notecraft_engine::Session::new(notecraft_engine::Registry::builtin())
        .run("workspace.create", &json!({ "path": path_str(&p) }), &notecraft_engine::Actor::app())
        .unwrap();
    let cli = bin(&run_args("page.create", &json!({ "title": "Via CLI" }), &p));
    assert_eq!(cli.code, 0, "{}", cli.stderr_text());
    let mut c = Client::binary(&root, Some(&p));
    let r = c.execute("page.create", json!({ "title": "Via MCP" }));
    assert!(!is_error(&r), "{r}");
    let id = structured(&r)["page"].as_str().unwrap();
    assert!(is_crockford_id(id), "{r}");
    let path = p.join("notecraft").join(structured(&r)["path"].as_str().unwrap());
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(&format!("id: {id}")) && text.contains("title: Via MCP"));
    // One workspace, one CLI create and one MCP create: two page files with distinct ids.
    let ids: std::collections::BTreeSet<String> = std::fs::read_dir(p.join("notecraft/pages"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| t.lines().find_map(|l| l.strip_prefix("id: ").map(str::to_string)))
        .collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    // A command error is a tool result with the error object.
    let bad = c.execute("page.restore", json!({ "page": id }));
    assert!(is_error(&bad));
    assert_eq!(structured(&bad)["code"], json!("not_found"));
}

// AT-L0-10-d (MCP half): the actor is `{kind: "mcp", name}` with the client's name from `initialize`,
// or the name a request carries in its `_meta` (SPEC §5.0.2, gate-2.4); a batch has one actor for all its commands.
#[test]
fn the_mcp_actor_is_the_client_name_and_a_request_can_name_its_own() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let mut c = Client::fixture_as(&root, &project, LONG, "agent-x");
    let r = c.execute("test.whoami", json!({}));
    // The client chose the name, so it is marked as data (SPEC §10.2).
    assert_eq!(structured(&r), &json!({ "kind": "mcp", "name": "agent-x", "untrusted": ["name"] }), "{r}");

    // A name sent with the request in `_meta["io.modelcontextprotocol/clientInfo"]` (revision
    // 2026-07-28) wins for that request only.
    let reply = c.request(
        "tools/call",
        json!({ "name": "execute", "arguments": { "command": "test.whoami" }, "_meta": { "io.modelcontextprotocol/clientInfo": { "name": "agent-y", "version": "1" } } }),
    );
    assert_eq!(structured(&reply["result"]), &json!({ "kind": "mcp", "name": "agent-y", "untrusted": ["name"] }), "{reply}");
    // No revision puts it in `params.clientInfo` or `_meta.clientInfo`: those are not read.
    for stray in [
        json!({ "name": "execute", "arguments": { "command": "test.whoami" }, "clientInfo": { "name": "agent-z", "version": "1" } }),
        json!({ "name": "execute", "arguments": { "command": "test.whoami" }, "_meta": { "clientInfo": { "name": "agent-z", "version": "1" } } }),
    ] {
        let reply = c.request("tools/call", stray);
        assert_eq!(structured(&reply["result"])["name"], json!("agent-x"), "{reply}");
    }
    let again = c.execute("test.whoami", json!({}));
    assert_eq!(structured(&again)["name"], json!("agent-x"));

    let commands = json!([{ "command": "test.whoami" }, { "command": "test.whoami" }]);
    let done = c.tool("batch", json!({ "commands": commands }));
    let results = structured(&done)["results"].as_array().unwrap().clone();
    assert!(results.len() == 2 && results.iter().all(|r| r == &json!({ "kind": "mcp", "name": "agent-x" })), "{done}");
}

// AT-L0-10-d: a client that names no one, or a hostile name, still gets a clean actor.
#[test]
fn an_mcp_client_without_a_usable_name_is_an_actor_without_a_name() {
    let s = Scratch::new();
    let root = s.dir("root");
    let project = workspace(&s, "root/proj");
    let mut c = Client::fixture_as(&root, &project, LONG, "");
    assert_eq!(structured(&c.execute("test.whoami", json!({}))), &json!({ "kind": "mcp" }));
    let mut c = Client::fixture_as(&root, &project, LONG, &format!("x\u{7}y{}", "é".repeat(400)));
    let name = structured(&c.execute("test.whoami", json!({})))["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("xy") && name.len() <= 256 && !name.chars().any(char::is_control));
}

// AT-L0-10-d: A3, with the shipped binary and real writes.
#[test]
fn an_mcp_write_by_an_actor_leaves_its_name_out_of_every_item_file() {
    let s = Scratch::new();
    let root = s.dir("root");
    let p = workspace(&s, "root/proj");
    let mut c = Client::binary_as(&root, Some(&p), "agent-x");
    let made = c.execute("page.create", json!({ "title": "Via MCP" }));
    assert!(!is_error(&made), "{made}");
    let batch = c.tool(
        "batch",
        json!({ "commands": [{ "command": "page.create", "params": { "title": "B1" } }, { "command": "page.create", "params": { "title": "B2" } }] }),
    );
    assert!(!is_error(&batch), "{batch}");
    assert!(crate::actor::items_contain(&p, "B2"), "the pages were written");
    assert!(!crate::actor::items_contain(&p, "agent-x") && !crate::actor::items_contain(&p, "actor"));
}
