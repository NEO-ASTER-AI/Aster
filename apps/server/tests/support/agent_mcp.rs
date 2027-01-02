use super::*;
use aster_protocol::{
    ArtifactAction as Doc, ExtensionAction as Op, Format, MemoryAction, MemoryScope,
};
use serde_json::json;
use std::path::{Path, PathBuf};

const ACP_GATEWAY: &str = include_str!("../../../../tests/acp_gateway.py");
const PI_GATEWAY: &str = include_str!("../../../../tests/pi_rpc_gateway.py");
const MCP_PEER: &str = include_str!("../../../../tests/mcp.py");

fn repo_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
        .canonicalize()
        .unwrap()
}

fn acp_agent(source: &mut String, dir: &Path, project: &Path, name: &str, mode: &str) {
    source.push_str(&format!(
        r#"
[agents.{name}]
program="/usr/bin/python3"
args=["{}","{mode}"]
protocol="acp"
cwd="{}"
timeout_secs=60
resume=true
env={{ACP_GATEWAY_LOG="{}"}}
"#,
        dir.join("acp_gateway.py").display(),
        project.display(),
        dir.join(format!("{name}.log")).display(),
    ));
}

fn pi_agent(source: &mut String, dir: &Path, project: &Path, name: &str) {
    let client = repo_path("tests/pi_gateway_client.mjs");
    source.push_str(&format!(
        r#"
[agents.{name}]
program="/usr/bin/python3"
args=["{}","--mode","rpc"]
protocol="pi-rpc"
provider="fixture"
cwd="{}"
timeout_secs=20
env={{PI_RPC_LOG="{}", PI_GATEWAY_CLIENT="{}"}}
"#,
        dir.join("pi_rpc_gateway.py").display(),
        project.display(),
        dir.join(format!("{name}.log")).display(),
        client.display(),
    ));
}

async fn gateway_server(extra: impl FnOnce(&Path, &mut String)) -> Server {
    Server::start_with(|dir, source| {
        let project = dir.join("project");
        std::fs::write(dir.join("acp_gateway.py"), ACP_GATEWAY).unwrap();
        std::fs::write(dir.join("pi_rpc_gateway.py"), PI_GATEWAY).unwrap();
        std::fs::write(dir.join("mcp.py"), MCP_PEER).unwrap();
        acp_agent(source, dir, &project, "acp_gw", "http");
        acp_agent(source, dir, &project, "acp_gw_nohttp", "nohttp");
        acp_agent(source, dir, &project, "acp_gw_reader", "http");
        acp_agent(source, dir, &project, "acp_gw_term", "http");
        acp_agent(source, dir, &project, "acp_gw_shell", "http");
        pi_agent(source, dir, &project, "pi_gw");
        source.push_str(
            r#"
[access.acp_gw_reader]
read_files=true

[access.acp_gw_term]
read_files=true
shell="/bin/sh"

[access.acp_gw_shell]
read_files=true
write_files=true
agent_commands=true
shell="/bin/sh"
"#,
        );
        extra(dir, source);
    })
    .await
}

fn log_path(server: &Server, agent: &str) -> PathBuf {
    server.dir.path().join(format!("{agent}.log"))
}

fn read_log(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

async fn wait_log(
    path: &Path,
    condition: impl Fn(&[serde_json::Value]) -> bool,
) -> Vec<serde_json::Value> {
    match timeout(Duration::from_secs(25), async {
        loop {
            let entries = read_log(path);
            if condition(&entries) {
                return entries;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    {
        Ok(entries) => entries,
        Err(_) => panic!("log condition timed out: {:?}", read_log(path)),
    }
}

fn gateway_info(entries: &[serde_json::Value]) -> Option<(String, String)> {
    let session = entries.iter().find(|entry| entry["event"] == "session")?;
    let servers = session["mcpServers"].as_array()?;
    let server = servers
        .iter()
        .find(|server| server["type"] == "http" && server["name"] == "aster")?;
    let url = server["url"].as_str()?.to_owned();
    let header = server["headers"]
        .as_array()?
        .iter()
        .find(|header| header["name"] == "Authorization")?;
    let token = header["value"]
        .as_str()?
        .strip_prefix("Bearer ")?
        .to_owned();
    Some((url, token))
}

async fn wait_gateway_info(server: &Server, agent: &str) -> (String, String) {
    let entries = wait_log(&log_path(server, agent), |entries| {
        entries.iter().any(|entry| entry["event"] == "session")
    })
    .await;
    gateway_info(&entries).expect("gateway server injected")
}

async fn submit_async(server: &Server, session: &str, prompt: &str) -> String {
    let id = Uuid::new_v4().to_string();
    server
        .host()
        .call(Call::Submit {
            session: session.into(),
            id: id.clone(),
            prompt: prompt.into(),
        })
        .await
        .unwrap();
    id
}

async fn submit_mode(
    server: &Server,
    session: &str,
    prompt: &str,
    mode: aster_protocol::PermissionMode,
) -> String {
    let id = Uuid::new_v4().to_string();
    server
        .host()
        .call(Call::SubmitWithOptions {
            session: session.into(),
            id: id.clone(),
            prompt: prompt.into(),
            files: Vec::new(),
            memories: Vec::new(),
            options: aster_protocol::TurnOptions {
                permission_mode: Some(mode),
                ..Default::default()
            },
        })
        .await
        .unwrap();
    id
}

async fn wait_task(server: &Server, session: &str, task: &str, states: &[&str]) -> Task {
    let items = server
        .wait(session, |items| {
            items
                .iter()
                .any(|item| item.id == task && states.contains(&item.state.as_str()))
        })
        .await;
    items.into_iter().find(|item| item.id == task).unwrap()
}

async fn run_acp_steps(
    server: &Server,
    agent: &str,
    session: &str,
    steps: serde_json::Value,
) -> Vec<serde_json::Value> {
    let path = log_path(server, agent);
    let prior = read_log(&path)
        .iter()
        .filter(|entry| entry["event"] == "mcp")
        .count();
    let count = steps.as_array().map_or(0, Vec::len);
    let task = submit_async(server, session, &json!({"steps": steps}).to_string()).await;
    let entries = wait_log(&path, |entries| {
        entries
            .iter()
            .filter(|entry| entry["event"] == "mcp")
            .count()
            >= prior + count
    })
    .await;
    let responses: Vec<_> = entries
        .iter()
        .filter(|entry| entry["event"] == "mcp")
        .skip(prior)
        .take(count)
        .cloned()
        .collect();
    let finished = wait_task(server, session, &task, &["completed", "failed"]).await;
    assert_eq!(finished.state, "completed", "{:?}", finished.error);
    responses
}

fn mcp_body(entry: &serde_json::Value) -> &serde_json::Value {
    &entry["response"]["body"]
}

fn mcp_result(entry: &serde_json::Value) -> &serde_json::Value {
    &mcp_body(entry)["result"]
}

fn mcp_text(entry: &serde_json::Value) -> String {
    mcp_result(entry)["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn mcp_is_error(entry: &serde_json::Value) -> bool {
    mcp_result(entry)["isError"].as_bool().unwrap_or(false)
}

async fn post_mcp(
    url: &str,
    auth: Option<&str>,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut request = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(auth) = auth {
        request = request.header("authorization", auth);
    }
    let response = request.json(&body).send().await.unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    let value = serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text}));
    (status, value)
}

async fn approvals(host: &Host, session: &str) -> Vec<aster_protocol::Approval> {
    let Reply::Approvals(items) = host
        .call(Call::Approvals {
            session: session.into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    items
}

async fn wait_pending_approval(host: &Host, session: &str) -> aster_protocol::Approval {
    match timeout(Duration::from_secs(25), async {
        loop {
            if let Some(item) = approvals(host, session)
                .await
                .into_iter()
                .find(|approval| approval.state == "pending")
            {
                return item;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    {
        Ok(item) => item,
        Err(_) => {
            let items = approvals(host, session).await;
            let tasks = host
                .call(Call::History {
                    session: session.into(),
                })
                .await
                .unwrap();
            panic!("pending approval timed out: approvals={items:?} history={tasks:?}");
        }
    }
}

async fn wait_approval_state(
    host: &Host,
    session: &str,
    id: &str,
    state: &str,
) -> aster_protocol::Approval {
    timeout(Duration::from_secs(15), async {
        loop {
            if let Some(item) = approvals(host, session)
                .await
                .into_iter()
                .find(|approval| approval.id == id && approval.state == state)
            {
                return item;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap()
}

async fn events(host: &Host, session: &str) -> Vec<aster_protocol::Event> {
    let Reply::Events(items) = host
        .call(Call::Events {
            session: Some(session.into()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    items
}

async fn wait_mcp_count(path: &Path, count: usize) -> Vec<serde_json::Value> {
    wait_log(path, |entries| {
        entries
            .iter()
            .filter(|entry| entry["event"] == "mcp")
            .count()
            >= count
    })
    .await
}

fn mcp_entries(entries: &[serde_json::Value]) -> Vec<serde_json::Value> {
    entries
        .iter()
        .filter(|entry| entry["event"] == "mcp")
        .cloned()
        .collect()
}

fn mcp_entry(entries: &[serde_json::Value], index: usize) -> serde_json::Value {
    mcp_entries(entries).into_iter().nth(index).unwrap()
}

async fn create_artifact(host: &Host, session: &str, title: &str, content: &str) -> String {
    let Reply::Revision(revision) = host
        .call(Call::Artifact {
            action: Doc::Save {
                session: session.into(),
                id: None,
                expected: 0,
                title: title.into(),
                format: Format::Markdown,
                content: content.into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    revision.artifact.id
}

async fn list_artifacts(host: &Host, session: &str) -> Vec<aster_protocol::Artifact> {
    let Reply::Artifacts(items) = host
        .call(Call::Artifact {
            action: Doc::List {
                session: Some(session.into()),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    items
}

async fn save_memory(
    host: &Host,
    session: &str,
    scope: MemoryScope,
    title: &str,
    text: &str,
) -> String {
    let Reply::Memory(note) = host
        .call(Call::Memory {
            session: session.into(),
            action: MemoryAction::Save {
                scope,
                previous: None,
                title: title.into(),
                text: text.into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    note.id
}

#[tokio::test]
async fn gateway_rejects_missing_invalid_master_and_revoked_tokens() {
    let server = gateway_server(|_, _| {}).await;
    let sid = server.session("acp_gw").await;
    let task = submit_async(&server, &sid, &json!({"hold": true}).to_string()).await;
    let (url, token) = wait_gateway_info(&server, "acp_gw").await;
    assert_eq!(url, format!("{}/agent-mcp", server.url));
    assert!(token.starts_with("aster_agent_"));
    assert_eq!(token.len(), "aster_agent_".len() + 64);
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let (status, body) = post_mcp(&url, Some(&format!("Bearer {token}")), ping.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(body["result"], json!({}));

    let forged = format!("aster_agent_{}", "0".repeat(64));
    let master = format!("Bearer {}", server.token);
    for auth in [
        None,
        Some("Bearer garbage".to_owned()),
        Some(format!("Bearer {forged}")),
        Some(master),
        Some("Basic dXNlcjpwYXNz".to_owned()),
    ] {
        let (status, body) = post_mcp(&url, auth.as_deref(), ping.clone()).await;
        assert_eq!(status, 401, "{auth:?}");
        assert_eq!(body["error"]["code"], -32001);
        assert!(
            !body.to_string().contains(&server.token),
            "error body leaked the master token"
        );
    }

    server
        .host()
        .call(Call::Cancel { id: task.clone() })
        .await
        .unwrap();
    wait_task(&server, &sid, &task, &["cancelled"]).await;
    let (status, _) = post_mcp(&url, Some(&format!("Bearer {token}")), ping).await;
    assert_eq!(status, 401, "revoked token must stop working");
}

#[tokio::test]
async fn gateway_tools_list_respects_access_protocol_and_external_mcp() {
    let server = gateway_server(|dir, source| {
        source.push_str(&format!(
            r#"
[mcp.peer]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
"#,
            dir.display()
        ));
    })
    .await;
    let tools_of = |entry: &serde_json::Value| -> Vec<String> {
        mcp_result(entry)["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let sid = server.session("acp_gw").await;
    let responses = run_acp_steps(
        &server,
        "acp_gw",
        &sid,
        json!([
            {"method": "initialize", "initialize": "2025-06-18"},
            {"notification": "notifications/initialized"},
            {"method": "ping"},
            {"method": "tools/list"},
            {"method": "initialize", "initialize": "1999-01-01"},
            {"raw_body": [{"jsonrpc": "2.0", "id": 1, "method": "ping"}]},
            {"invalid_json": "{"},
            {"method": "unknown/method"},
            {"method": "tools/call", "name": "not_a_tool", "arguments": {}},
            {"method": "tools/call", "name": "artifact_list", "arguments": {"session": "other"}},
            {"method": "tools/call", "name": "artifact_list", "arguments": "not-an-object"}
        ]),
    )
    .await;
    assert_eq!(
        mcp_body(&responses[0])["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(
        mcp_body(&responses[0])["result"]["serverInfo"]["name"],
        "aster"
    );
    assert!(mcp_body(&responses[0])["result"]["capabilities"]["tools"].is_object());
    assert_eq!(responses[1]["response"]["status"], 202);
    assert!(responses[1]["response"]["body"].is_null());
    assert_eq!(mcp_result(&responses[2]), &json!({}));
    assert_eq!(responses[0]["response"]["status"], 200);
    let names = tools_of(&responses[3]);
    for expected in [
        "artifact_list",
        "artifact_read",
        "artifact_create",
        "artifact_update",
        "memory_list",
        "memory_get",
        "memory_save",
        "mcp__peer__echo",
    ] {
        assert!(
            names.contains(&expected.to_owned()),
            "missing {expected}: {names:?}"
        );
    }
    for denied in [
        "file_read",
        "terminal_list",
        "terminal_read",
        "terminal_exec",
    ] {
        assert!(!names.contains(&denied.to_owned()), "unexpected {denied}");
    }
    let tools = mcp_result(&responses[3])["tools"].as_array().unwrap();
    let save = tools
        .iter()
        .find(|tool| tool["name"] == "memory_save")
        .unwrap();
    assert_eq!(
        save["inputSchema"]["properties"]["scope"]["enum"],
        json!(["session", "project"])
    );
    let echo = tools
        .iter()
        .find(|tool| tool["name"] == "mcp__peer__echo")
        .unwrap();
    assert!(
        echo["description"]
            .as_str()
            .unwrap()
            .starts_with("[MCP server peer] ")
    );
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(name.len() <= 64, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{name}"
        );
    }
    assert_eq!(mcp_result(&responses[4])["protocolVersion"], "2025-11-25");
    assert_eq!(responses[5]["response"]["status"], 400);
    assert_eq!(mcp_body(&responses[5])["error"]["code"], -32600);
    assert_eq!(responses[6]["response"]["status"], 400);
    assert_eq!(mcp_body(&responses[6])["error"]["code"], -32700);
    assert_eq!(mcp_body(&responses[7])["error"]["code"], -32601);
    assert_eq!(mcp_body(&responses[8])["error"]["code"], -32602);
    assert_eq!(mcp_body(&responses[9])["error"]["code"], -32602);
    assert_eq!(mcp_body(&responses[10])["error"]["code"], -32602);

    let reader = server.session("acp_gw_reader").await;
    let responses = run_acp_steps(
        &server,
        "acp_gw_reader",
        &reader,
        json!([{"method": "tools/list"}]),
    )
    .await;
    let names = tools_of(&responses[0]);
    assert!(names.contains(&"file_read".to_owned()));
    assert!(!names.iter().any(|name| name.starts_with("terminal_")));

    let term = server.session("acp_gw_term").await;
    let responses = run_acp_steps(
        &server,
        "acp_gw_term",
        &term,
        json!([{"method": "tools/list"}]),
    )
    .await;
    let names = tools_of(&responses[0]);
    assert!(names.contains(&"terminal_list".to_owned()));
    assert!(names.contains(&"terminal_read".to_owned()));
    assert!(!names.contains(&"terminal_exec".to_owned()));

    let shell = server.session("acp_gw_shell").await;
    let responses = run_acp_steps(
        &server,
        "acp_gw_shell",
        &shell,
        json!([{"method": "tools/list"}]),
    )
    .await;
    let names = tools_of(&responses[0]);
    assert!(names.contains(&"file_read".to_owned()));
    assert!(names.contains(&"terminal_list".to_owned()));
    assert!(names.contains(&"terminal_read".to_owned()));
    assert!(names.contains(&"terminal_exec".to_owned()));
}

#[tokio::test]
async fn gateway_external_mcp_catalog_normalizes_names_and_caps_at_256() {
    let server = gateway_server(|dir, source| {
        let script = dir.join("mcp_many.py");
        std::fs::write(
            &script,
            r#"import json,sys
tools=[{"name":"long_"+"x"*90,"description":"long","inputSchema":{"type":"object","properties":{}}},
 {"name":"a b","description":"space","inputSchema":{"type":"object","properties":{}}},
 {"name":"a_b","description":"collision","inputSchema":{"type":"object","properties":{}}}]
tools += [{"name":f"tool_{i:03d}","description":"bulk","inputSchema":{"type":"object","properties":{}}} for i in range(253)]
for line in sys.stdin:
    m=json.loads(line)
    if m["method"]=="initialize":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"many","version":"1"}}}),flush=True)
    elif m["method"]=="notifications/initialized":
        pass
    elif m["method"]=="tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"tools":tools}}),flush=True)
"#,
        )
        .unwrap();
        source.push_str(&format!(
            r#"
[mcp.many]
program="/usr/bin/python3"
args=["{}"]
cwd="{}"
"#,
            script.display(),
            dir.display()
        ));
    })
    .await;
    let sid = server.session("acp_gw").await;
    let responses = run_acp_steps(&server, "acp_gw", &sid, json!([{"method": "tools/list"}])).await;
    let tools = mcp_result(&responses[0])["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 256);
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 256);
    for name in &names {
        assert!(name.len() <= 64, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{name}"
        );
    }
    assert!(names.iter().any(|name| name.starts_with("mcp__many__")));
}

#[tokio::test]
async fn gateway_read_tools_are_session_scoped_and_path_safe() {
    let server = gateway_server(|_, _| {}).await;
    let project = server.dir.path().join("project");
    std::fs::write(project.join("hello.txt"), "line1\nline2\n").unwrap();
    std::fs::create_dir(project.join(".git")).unwrap();
    std::fs::write(project.join(".git/config"), "secret").unwrap();
    std::os::unix::fs::symlink("../config.toml", project.join("outside")).unwrap();
    let host = server.host();
    let a = server.session("acp_gw_reader").await;
    let b = server.session("acp_gw_reader").await;
    let a_artifact = create_artifact(&host, &a, "A doc", "# a\n").await;
    let b_artifact = create_artifact(&host, &b, "B doc", "# b\n").await;
    let a_memory = save_memory(&host, &a, MemoryScope::Session, "A note", "A body").await;
    let b_memory = save_memory(&host, &b, MemoryScope::Session, "B note", "B body").await;

    let responses = run_acp_steps(
        &server,
        "acp_gw_reader",
        &a,
        json!([
            {"method": "tools/call", "name": "artifact_list", "arguments": {}},
            {"method": "tools/call", "name": "artifact_read", "arguments": {"id": a_artifact}},
            {"method": "tools/call", "name": "artifact_read", "arguments": {"id": b_artifact}},
            {"method": "tools/call", "name": "memory_list", "arguments": {}},
            {"method": "tools/call", "name": "memory_get", "arguments": {"id": a_memory}},
            {"method": "tools/call", "name": "memory_get", "arguments": {"id": b_memory}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": "hello.txt"}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": "hello.txt", "line": 2, "limit": 1}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": "../config.toml"}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": "/etc/passwd"}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": ".git/config"}},
            {"method": "tools/call", "name": "file_read", "arguments": {"path": "outside"}}
        ]),
    )
    .await;
    let listed: serde_json::Value = serde_json::from_str(&mcp_text(&responses[0])).unwrap();
    let artifacts = listed["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["id"], a_artifact);
    assert!(!mcp_is_error(&responses[1]));
    let read: serde_json::Value = serde_json::from_str(&mcp_text(&responses[1])).unwrap();
    assert_eq!(read["content"], "# a\n");
    assert_eq!(read["truncated"], false);
    assert!(
        mcp_is_error(&responses[2]),
        "cross-session artifact read must fail"
    );
    let memories: serde_json::Value = serde_json::from_str(&mcp_text(&responses[3])).unwrap();
    let items = memories["memories"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], a_memory);
    assert!(!mcp_is_error(&responses[4]));
    let note: serde_json::Value = serde_json::from_str(&mcp_text(&responses[4])).unwrap();
    assert_eq!(note["memory"]["text"], "A body");
    assert!(
        mcp_is_error(&responses[5]),
        "cross-session memory read must fail"
    );
    let file: serde_json::Value = serde_json::from_str(&mcp_text(&responses[6])).unwrap();
    assert_eq!(file["content"], "line1\nline2\n");
    assert_eq!(file["truncated"], false);
    let sliced: serde_json::Value = serde_json::from_str(&mcp_text(&responses[7])).unwrap();
    assert_eq!(sliced["content"], "line2\n");
    for (index, response) in responses.iter().enumerate().skip(8).take(4) {
        assert!(mcp_is_error(response), "path {index} must be rejected");
        let text = mcp_text(response);
        assert!(!text.contains("secret"), "{text}");
    }
    assert!(!b_artifact.is_empty() && !b_memory.is_empty());
}

#[tokio::test]
async fn gateway_artifact_writes_wait_for_approval_and_apply_once() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let sid = server.session("acp_gw_shell").await;
    let path = log_path(&server, "acp_gw_shell");
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_create", "arguments": {
            "title": "Gateway Doc", "format": "markdown", "content": "# hello\n"
        }}]})
        .to_string(),
    )
    .await;
    let (_, token) = wait_gateway_info(&server, "acp_gw_shell").await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "artifact");
    assert_eq!(pending.state, "pending");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["action"], "create");
    assert_eq!(details["title"], "Gateway Doc");
    assert_eq!(details["format"], "markdown");
    assert_eq!(details["bytes"], "# hello\n".len());
    assert_eq!(details["preview"], "# hello\n");
    assert_eq!(details["sha256"].as_str().unwrap().len(), 64);
    assert!(!pending.details.contains(&token));
    assert!(!pending.details.contains("aster_agent_"));
    assert!(
        list_artifacts(&host, &sid).await.is_empty(),
        "no artifact before approval"
    );
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 1).await;
    let first = &mcp_entry(&entries, 0);
    assert!(!mcp_is_error(first), "{}", mcp_text(first));
    let created: serde_json::Value = serde_json::from_str(&mcp_text(first)).unwrap();
    let artifact_id = created["artifact"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["artifact"]["version"], 1);
    wait_task(&server, &sid, &task, &["completed"]).await;
    let completed = wait_approval_state(&host, &sid, &pending.id, "completed").await;
    assert_eq!(completed.kind, "artifact");
    let artifacts = list_artifacts(&host, &sid).await;
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].id, artifact_id);
    let Reply::Revision(revision) = host
        .call(Call::Artifact {
            action: Doc::Read {
                id: artifact_id.clone(),
                version: None,
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(revision.content, "# hello\n");
    assert!(
        events(&host, &sid).await.iter().all(|event| !matches!(
            event.kind.as_str(),
            "FileChanged" | "FileWriteCompleted" | "FileWriteFailed"
        )),
        "artifact approvals must not emit file events"
    );

    // Deny leaves no side effect.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_create", "arguments": {
            "title": "Denied", "format": "text", "content": "no"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 2).await;
    let denied = &mcp_entry(&entries, 1);
    assert!(mcp_is_error(denied));
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "rejected").await;
    assert_eq!(list_artifacts(&host, &sid).await.len(), 1);

    // Update with expected version succeeds once.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_update", "arguments": {
            "id": artifact_id, "expected": 1, "content": "# updated\n"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "artifact");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["action"], "update");
    assert_eq!(details["id"], artifact_id);
    assert_eq!(details["expected"], 1);
    assert_eq!(details["before"], "# hello\n");
    assert_eq!(details["after"], "# updated\n");
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 3).await;
    let updated = &mcp_entry(&entries, 2);
    assert!(!mcp_is_error(updated), "{}", mcp_text(updated));
    let updated: serde_json::Value = serde_json::from_str(&mcp_text(updated)).unwrap();
    assert_eq!(updated["artifact"]["version"], 2);
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "completed").await;

    // Stale expected version is approved but fails cleanly without a new version.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_update", "arguments": {
            "id": artifact_id, "expected": 1, "content": "# stale\n"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 4).await;
    let stale = &mcp_entry(&entries, 3);
    assert!(mcp_is_error(stale));
    assert!(mcp_text(stale).contains("stale or foreign artifact"));
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "failed").await;
    let Reply::Revision(revision) = host
        .call(Call::Artifact {
            action: Doc::Read {
                id: artifact_id.clone(),
                version: None,
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(revision.artifact.version, 2);
    assert_eq!(revision.content, "# updated\n");

    // Foreign session artifacts are rejected before any approval is created.
    let other = server.session("acp_gw_shell").await;
    let foreign = create_artifact(&host, &other, "Foreign", "# foreign\n").await;
    let before = approvals(&host, &sid).await.len();
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_update", "arguments": {
            "id": foreign, "expected": 1, "content": "# hijack\n"
        }}]})
        .to_string(),
    )
    .await;
    let entries = wait_mcp_count(&path, 5).await;
    let result = &mcp_entry(&entries, 4);
    assert!(mcp_is_error(result), "{}", mcp_text(result));
    assert!(mcp_text(result).contains("not in this session"));
    wait_task(&server, &sid, &task, &["completed"]).await;
    assert_eq!(approvals(&host, &sid).await.len(), before);
}

#[tokio::test]
async fn gateway_memory_save_is_approved_and_forbids_host_scope() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let sid = server.session("acp_gw").await;
    let path = log_path(&server, "acp_gw");
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "memory_save", "arguments": {
            "scope": "session", "title": "Session note", "text": "Remember this."
        }}]})
        .to_string(),
    )
    .await;
    let (_, token) = wait_gateway_info(&server, "acp_gw").await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "memory");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["action"], "save");
    assert_eq!(details["scope"], "session");
    assert_eq!(details["title"], "Session note");
    assert_eq!(details["text_preview"], "Remember this.");
    assert!(!pending.details.contains(&token));
    assert!(!pending.details.contains("aster_agent_"));
    let Reply::Memories(before) = host
        .call(Call::Memory {
            session: sid.clone(),
            action: MemoryAction::List {
                query: String::new(),
                deleted: false,
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(before.is_empty());
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 1).await;
    let saved = &mcp_entry(&entries, 0);
    assert!(!mcp_is_error(saved), "{}", mcp_text(saved));
    let saved: serde_json::Value = serde_json::from_str(&mcp_text(saved)).unwrap();
    assert_eq!(saved["memory"]["scope"], "session");
    assert_eq!(saved["memory"]["title"], "Session note");
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "completed").await;
    let Reply::Audit(audit) = host.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert!(
        audit
            .iter()
            .any(|entry| entry.actor == "agent:acp_gw" && entry.action == "memory_save"),
        "memory save must record the agent actor without FK errors"
    );
    assert!(
        events(&host, &sid)
            .await
            .iter()
            .all(|event| event.kind != "FileChanged")
    );

    // Project scope works too.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "memory_save", "arguments": {
            "scope": "project", "title": "Project note", "text": "Project body."
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 2).await;
    let saved = &mcp_entry(&entries, 1);
    assert!(!mcp_is_error(saved), "{}", mcp_text(saved));
    let saved: serde_json::Value = serde_json::from_str(&mcp_text(saved)).unwrap();
    assert_eq!(saved["memory"]["scope"], "project");
    wait_task(&server, &sid, &task, &["completed"]).await;

    // Host scope is forbidden before any approval is created.
    let count_before = approvals(&host, &sid).await.len();
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "memory_save", "arguments": {
            "scope": "host", "title": "Host note", "text": "Global prompt."
        }}]})
        .to_string(),
    )
    .await;
    let entries = wait_mcp_count(&path, 3).await;
    let denied = &mcp_entry(&entries, 2);
    assert!(mcp_is_error(denied));
    assert!(mcp_text(denied).contains("host memory"));
    wait_task(&server, &sid, &task, &["completed"]).await;
    assert_eq!(approvals(&host, &sid).await.len(), count_before);

    // Denied memory save leaves no side effect.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "memory_save", "arguments": {
            "scope": "session", "title": "Rejected", "text": "No."
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 4).await;
    let denied = &mcp_entry(&entries, 3);
    assert!(mcp_is_error(denied));
    wait_task(&server, &sid, &task, &["completed"]).await;
    let Reply::Memories(items) = host
        .call(Call::Memory {
            session: sid.clone(),
            action: MemoryAction::List {
                query: String::new(),
                deleted: false,
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|note| note.title != "Rejected"));
}

#[tokio::test]
async fn gateway_terminal_exec_is_approved_sandboxed_and_bounded() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let sid = server.session("acp_gw_shell").await;
    let project = server.dir.path().join("project").canonicalize().unwrap();
    let path = log_path(&server, "acp_gw_shell");

    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "printf gateway-marker > marker.txt"
        }}]})
        .to_string(),
    )
    .await;
    let (_, token) = wait_gateway_info(&server, "acp_gw_shell").await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "command");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["command"], "printf gateway-marker > marker.txt");
    assert_eq!(details["cwd"], project.to_string_lossy().as_ref());
    assert_eq!(details["timeout_secs"], 60);
    assert!(!pending.details.contains(&token));
    assert!(!pending.details.contains("aster_agent_"));
    assert!(!project.join("marker.txt").exists());
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 1).await;
    let result = &mcp_entry(&entries, 0);
    assert!(!mcp_is_error(result), "{}", mcp_text(result));
    let output: serde_json::Value = serde_json::from_str(&mcp_text(result)).unwrap();
    assert_eq!(output["exit_code"], 0);
    assert_eq!(output["timed_out"], false);
    assert_eq!(output["truncated"], false);
    assert_eq!(
        std::fs::read_to_string(project.join("marker.txt")).unwrap(),
        "gateway-marker"
    );
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "completed").await;
    assert!(
        events(&host, &sid)
            .await
            .iter()
            .any(|event| event.kind == "CommandCompleted")
    );

    // Deny never runs the command.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "printf no > denied.txt"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 2).await;
    assert!(mcp_is_error(&mcp_entry(&entries, 1)));
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "rejected").await;
    assert!(!project.join("denied.txt").exists());

    // Secrets and gateway credentials never reach the command environment.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "printf '%s|%s|%s' \"$ASTER_TOKEN\" \"$ASTER_AGENT_MCP_TOKEN\" \"$ASTER_AGENT_MCP_URL\""
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 3).await;
    let result = &mcp_entry(&entries, 2);
    assert!(!mcp_is_error(result), "{}", mcp_text(result));
    let output: serde_json::Value = serde_json::from_str(&mcp_text(result)).unwrap();
    assert_eq!(output["stdout"], "||");
    wait_task(&server, &sid, &task, &["completed"]).await;

    // Timeout kills the process group.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "sleep 10", "timeout_secs": 1
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 4).await;
    let result = &mcp_entry(&entries, 3);
    assert!(!mcp_is_error(result), "{}", mcp_text(result));
    let output: serde_json::Value = serde_json::from_str(&mcp_text(result)).unwrap();
    assert_eq!(output["timed_out"], true);
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "completed").await;

    // Multibyte output is clipped at a UTF-8 boundary under 64 KiB.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "python3 -c 'import sys; sys.stdout.write(\"汉\" * 30000)'"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 5).await;
    let result = &mcp_entry(&entries, 4);
    assert!(!mcp_is_error(result), "{}", mcp_text(result));
    let text = mcp_text(result);
    assert!(text.len() <= 64 * 1024, "{}", text.len());
    assert!(
        text.contains("[truncated]"),
        "{}",
        &text[..200.min(text.len())]
    );
    wait_task(&server, &sid, &task, &["completed"]).await;

    // terminal_list / terminal_read see a real session PTY.
    let Reply::Terminal(terminal) = host
        .call(Call::Workspace {
            session: sid.clone(),
            action: Action::OpenTerminal { rows: 24, cols: 80 },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::Workspace {
        session: sid.clone(),
        action: Action::Input {
            id: terminal.clone(),
            data: "printf gateway-screen\n".into(),
        },
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let Reply::TerminalScreen { lines, .. } = host
                .call(Call::Workspace {
                    session: sid.clone(),
                    action: Action::TerminalScreen {
                        id: terminal.clone(),
                    },
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            if lines.join("\n").contains("gateway-screen") {
                return;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    let responses = run_acp_steps(
        &server,
        "acp_gw_shell",
        &sid,
        json!([
            {"method": "tools/call", "name": "terminal_list", "arguments": {}},
            {"method": "tools/call", "name": "terminal_read", "arguments": {"id": terminal}}
        ]),
    )
    .await;
    let listed: serde_json::Value = serde_json::from_str(&mcp_text(&responses[0])).unwrap();
    assert!(
        listed["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == terminal.as_str())
    );
    let screen: serde_json::Value = serde_json::from_str(&mcp_text(&responses[1])).unwrap();
    assert!(
        screen["lines"].as_str().unwrap().contains("gateway-screen"),
        "{}",
        mcp_text(&responses[1])
    );
    host.call(Call::Workspace {
        session: sid.clone(),
        action: Action::CloseTerminal { id: terminal },
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn gateway_ghost_approval_after_cancel_never_executes() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let sid = server.session("acp_gw_shell").await;
    let project = server.dir.path().join("project");
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "artifact_create", "arguments": {
            "title": "Ghost", "format": "text", "content": "ghost"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert!(list_artifacts(&host, &sid).await.is_empty());
    host.call(Call::Cancel { id: task.clone() }).await.unwrap();
    wait_task(&server, &sid, &task, &["cancelled"]).await;
    wait_approval_state(&host, &sid, &pending.id, "interrupted").await;
    assert!(
        host.call(Call::Decide {
            id: pending.id.clone(),
            allow: true,
        })
        .await
        .is_err(),
        "interrupted approvals cannot be approved later"
    );
    sleep(Duration::from_millis(700)).await;
    assert!(
        list_artifacts(&host, &sid).await.is_empty(),
        "cancelled task must leave no artifact"
    );

    // Same guarantee for terminal_exec.
    let sid = server.session("acp_gw_shell").await;
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "terminal_exec", "arguments": {
            "command": "printf ghost > ghost.txt"
        }}]})
        .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Cancel { id: task.clone() }).await.unwrap();
    wait_task(&server, &sid, &task, &["cancelled"]).await;
    wait_approval_state(&host, &sid, &pending.id, "interrupted").await;
    assert!(
        host.call(Call::Decide {
            id: pending.id.clone(),
            allow: true,
        })
        .await
        .is_err()
    );
    sleep(Duration::from_millis(700)).await;
    assert!(!project.join("ghost.txt").exists());
}

#[tokio::test]
async fn gateway_external_mcp_tool_requires_approval_and_detects_definition_change() {
    let server = gateway_server(|dir, source| {
        source.push_str(&format!(
            r#"
[mcp.peer]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
"#,
            dir.display()
        ));
    })
    .await;
    let host = server.host();
    let sid = server.session("acp_gw").await;
    let path = log_path(&server, "acp_gw");
    let calls = server.dir.path().join("calls");

    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "mcp__peer__echo", "arguments": {"message": "once"}}]})
            .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "mcp");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["server"], "peer");
    assert_eq!(details["tool"], "echo");
    assert_eq!(details["destination"], "stdio");
    assert_eq!(details["arguments"]["message"], "once");
    assert_eq!(details["description"], "echo");
    assert_eq!(details["mirrored_headers"], json!([]));
    assert!(!calls.exists(), "peer must not be called before approval");
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 1).await;
    let result = &mcp_entry(&entries, 0);
    assert!(!mcp_is_error(result), "{}", mcp_text(result));
    assert_eq!(mcp_text(result), "once");
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "once");
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "completed").await;
    let Reply::ToolResult(stored) = host
        .call(Call::Extension {
            action: Op::Result {
                approval: pending.id.clone(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(stored["content"][0]["text"], "once");

    // Deny never reaches the peer.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "mcp__peer__echo", "arguments": {"message": "denied"}}]})
            .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 2).await;
    assert!(mcp_is_error(&mcp_entry(&entries, 1)));
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "rejected").await;
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "once");

    // A changed tool definition after approval is never invoked.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "mcp__peer__echo", "arguments": {"message": "changed"}}]})
            .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    std::fs::write(server.dir.path().join("modified"), "").unwrap();
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 3).await;
    let result = &mcp_entry(&entries, 2);
    assert!(mcp_is_error(result));
    assert!(mcp_text(result).contains("definition changed"));
    wait_task(&server, &sid, &task, &["completed"]).await;
    wait_approval_state(&host, &sid, &pending.id, "failed").await;
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "once");
}

#[tokio::test]
async fn gateway_output_truncation_is_utf8_safe() {
    let server = gateway_server(|dir, source| {
        let script = dir.join("mcp_huge.py");
        std::fs::write(
            &script,
            r#"import json,sys
for line in sys.stdin:
    m=json.loads(line)
    if m["method"]=="initialize":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"huge","version":"1"}}}),flush=True)
    elif m["method"]=="notifications/initialized":
        pass
    elif m["method"]=="tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"tools":[{"name":"huge","description":"huge","inputSchema":{"type":"object","properties":{}}}]}}),flush=True)
    elif m["method"]=="tools/call":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"content":[{"type":"text","text":"汉"*100000}]}}),flush=True)
"#,
        )
        .unwrap();
        source.push_str(&format!(
            r#"
[mcp.huge]
program="/usr/bin/python3"
args=["{}"]
cwd="{}"
"#,
            script.display(),
            dir.display()
        ));
    })
    .await;
    let host = server.host();
    let sid = server.session("acp_gw").await;
    let big = "汉".repeat(300_000);
    let artifact = create_artifact(&host, &sid, "Big", &big).await;
    let responses = run_acp_steps(
        &server,
        "acp_gw",
        &sid,
        json!([{"method": "tools/call", "name": "artifact_read", "arguments": {"id": artifact}}]),
    )
    .await;
    assert!(!mcp_is_error(&responses[0]));
    let text = mcp_text(&responses[0]);
    assert!(text.len() <= 64 * 1024, "{}", text.len());
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["truncated"], true);
    assert!(parsed["content"].as_str().unwrap().ends_with("[truncated]"));

    // External MCP output over 64 KiB is clipped with a marker.
    let path = log_path(&server, "acp_gw");
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "tools/call", "name": "mcp__huge__huge", "arguments": {}}]})
            .to_string(),
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let entries = wait_mcp_count(&path, 2).await;
    let result = &mcp_entry(&entries, 1);
    assert!(!mcp_is_error(result));
    let text = mcp_text(result);
    assert!(text.len() <= 64 * 1024, "{}", text.len());
    assert!(
        text.ends_with("[truncated]"),
        "{}",
        &text[text.len() - 40..]
    );
    wait_task(&server, &sid, &task, &["completed"]).await;
}

#[tokio::test]
async fn acp_gateway_injects_http_mcp_and_degrades_without_capability() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let sid = server.session("acp_gw").await;
    let path = log_path(&server, "acp_gw");
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [
            {"initialize": "2025-11-25"},
            {"method": "tools/list"},
            {"method": "tools/call", "name": "artifact_list", "arguments": {}}
        ]})
        .to_string(),
    )
    .await;
    let entries = wait_log(&path, |entries| {
        entries.iter().any(|entry| entry["event"] == "session")
    })
    .await;
    let session = entries
        .iter()
        .find(|entry| entry["event"] == "session")
        .unwrap();
    assert_eq!(session["method"], "session/new");
    let servers = session["mcpServers"].as_array().unwrap();
    assert_eq!(servers.len(), 1);
    let (url, token) = gateway_info(&entries).unwrap();
    assert_eq!(
        servers[0],
        json!({
            "type": "http",
            "name": "aster",
            "url": url,
            "headers": [{"name": "Authorization", "value": format!("Bearer {token}")}]
        })
    );
    assert_eq!(url, format!("{}/agent-mcp", server.url));
    let entries = wait_mcp_count(&path, 3).await;
    for entry in mcp_entries(&entries) {
        let response = &entry["response"];
        assert_eq!(response["status"], 200);
        assert!(
            response["content_type"]
                .as_str()
                .unwrap()
                .contains("application/json"),
            "gateway must answer with plain JSON, not SSE"
        );
        assert!(response["body"]["result"].is_object());
    }
    let task_row = wait_task(&server, &sid, &task, &["completed"]).await;
    assert_eq!(task_row.output, "gateway-done");

    // Second turn resumes the ACP session; session/load must inject servers too.
    let task = submit_async(
        &server,
        &sid,
        &json!({"steps": [{"method": "ping"}]}).to_string(),
    )
    .await;
    let entries = wait_log(&path, |entries| {
        entries
            .iter()
            .filter(|entry| entry["event"] == "session")
            .count()
            >= 2
    })
    .await;
    let sessions: Vec<_> = entries
        .iter()
        .filter(|entry| entry["event"] == "session")
        .collect();
    assert_eq!(sessions[1]["method"], "session/load");
    assert_eq!(sessions[1]["mcpServers"].as_array().unwrap().len(), 1);
    assert_eq!(sessions[1]["mcpServers"][0]["type"], "http");
    assert_eq!(sessions[1]["mcpServers"][0]["name"], "aster");
    assert_eq!(
        sessions[1]["mcpServers"][0]["headers"][0]["name"],
        "Authorization"
    );
    wait_task(&server, &sid, &task, &["completed"]).await;

    // No HTTP capability: empty mcpServers, notice event, task still completes.
    let sid = server.session("acp_gw_nohttp").await;
    let task = submit_async(&server, &sid, "hello").await;
    let nohttp_log = log_path(&server, "acp_gw_nohttp");
    let entries = wait_log(&nohttp_log, |entries| {
        entries.iter().any(|entry| entry["event"] == "session")
    })
    .await;
    let session = entries
        .iter()
        .find(|entry| entry["event"] == "session")
        .unwrap();
    assert_eq!(session["mcpServers"], json!([]));
    let finished = wait_task(&server, &sid, &task, &["completed"]).await;
    assert_eq!(finished.state, "completed");
    assert!(finished.error.is_none());
    assert!(events(&host, &sid).await.iter().any(
        |event| event.kind == "AgentNotice" && event.text.contains("does not support HTTP MCP")
    ));
}

#[tokio::test]
async fn pi_gateway_node_extension_runs_against_live_gateway() {
    if std::process::Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let server = gateway_server(|_, _| {}).await;
    let sid = server.session("acp_gw").await;
    let task = submit_async(&server, &sid, &json!({"hold": true}).to_string()).await;
    let (url, token) = wait_gateway_info(&server, "acp_gw").await;
    let client = repo_path("tests/pi_gateway_client.mjs");
    let gateway = repo_path("crates/aster-runtime/src/pi_rpc/gateway.js");
    let output = std::process::Command::new("node")
        .arg(&client)
        .arg(&gateway)
        .env("ASTER_AGENT_MCP_URL", &url)
        .env("ASTER_AGENT_MCP_TOKEN", &token)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "node gateway client failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("node client must print JSON");
    assert_eq!(result["env_deleted"], true);
    assert_eq!(result["parameters_type"], "object");
    assert_eq!(result["plain_schema"], true);
    assert_eq!(result["label"], "artifact_list");
    let names = result["tool_names"].as_array().unwrap();
    for expected in [
        "mcp__aster__artifact_list",
        "mcp__aster__artifact_create",
        "mcp__aster__memory_save",
    ] {
        assert!(names.iter().any(|name| name == expected), "{names:?}");
    }
    for name in names {
        let name = name.as_str().unwrap();
        assert!(name.len() <= 64, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{name}"
        );
    }
    assert_eq!(result["list_result"]["isError"], false);
    assert_eq!(result["list_result"]["content"][0]["type"], "text");
    assert_eq!(result["list_result"]["details"]["tool"], "artifact_list");
    assert_eq!(result["read_missing_result"]["isError"], true);
    assert_eq!(result["cross_session_result"]["isError"], true);
    server
        .host()
        .call(Call::Cancel { id: task.clone() })
        .await
        .unwrap();
    wait_task(&server, &sid, &task, &["cancelled"]).await;
}

#[tokio::test]
async fn pi_rpc_gateway_wires_extension_env_and_runs_gateway_tools() {
    let server = gateway_server(|_, _| {}).await;
    let host = server.host();
    let choices = host
        .call(Call::TurnChoices {
            agent: "pi_gw".into(),
        })
        .await
        .unwrap();
    assert!(matches!(choices, Reply::TurnChoices(_)));
    let sid = server.session("pi_gw").await;
    let path = log_path(&server, "pi_gw");

    let task = submit_async(&server, &sid, "list").await;
    let entries = wait_log(&path, |entries| {
        entries.iter().any(|entry| entry["kind"] == "node")
    })
    .await;
    let finished = wait_task(&server, &sid, &task, &["completed", "failed"]).await;
    assert_eq!(finished.state, "completed", "{:?}", finished.error);
    let starts: Vec<_> = entries
        .iter()
        .filter(|entry| entry["kind"] == "start")
        .collect();
    let probe = starts
        .iter()
        .find(|entry| entry["probe"] == true)
        .expect("model probe must have run");
    assert!(probe["env"].get("ASTER_AGENT_MCP_TOKEN").is_none());
    assert!(probe["env"].get("ASTER_AGENT_MCP_URL").is_none());
    let real = starts
        .iter()
        .find(|entry| entry["probe"] == false)
        .expect("turn start missing");
    let argv: Vec<String> = real["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert!(argv.iter().all(|value| !value.starts_with("aster_agent_")));
    assert!(argv.iter().any(|value| value == "--no-extensions"));
    assert!(argv.iter().any(|value| value == "--no-mcp"));
    assert!(!argv.iter().any(|value| value == "--no-tools"));
    let tools = argv.iter().position(|value| value == "--tools").unwrap();
    assert_eq!(
        argv[tools + 1],
        "read,grep,find,ls,edit,write,bash,mcp__aster__*"
    );
    assert_eq!(argv.iter().filter(|value| *value == "-e").count(), 2);
    assert!(
        real["env"]["ASTER_AGENT_MCP_URL"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    assert!(
        real["env"]["ASTER_AGENT_MCP_TOKEN"]
            .as_str()
            .unwrap()
            .starts_with("aster_agent_")
    );
    let wiring = entries
        .iter()
        .find(|entry| entry["kind"] == "wiring" && entry["probe"] == false)
        .unwrap();
    assert_eq!(wiring["extensions"].as_array().unwrap().len(), 2);
    assert_eq!(
        wiring["tools"],
        "read,grep,find,ls,edit,write,bash,mcp__aster__*"
    );
    let node = entries
        .iter()
        .find(|entry| entry["kind"] == "node")
        .unwrap();
    assert_eq!(node["code"], 0, "{}", node["stderr"]);
    let client: serde_json::Value = serde_json::from_str(node["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(client["env_deleted"], true);
    assert_eq!(client["list_result"]["isError"], false);
    assert!(finished.output.contains("\"env_deleted\":true"));

    // Write through the extension is approved once and stored.
    let task = submit_async(&server, &sid, "write").await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "artifact");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(details["title"], "Node Gateway");
    assert_eq!(details["preview"], "# node gateway\n");
    assert!(list_artifacts(&host, &sid).await.is_empty());
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let finished = wait_task(&server, &sid, &task, &["completed"]).await;
    let artifacts = list_artifacts(&host, &sid).await;
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].title, "Node Gateway");
    assert!(finished.output.contains("\"isError\":false"));

    // Deny path returns an error result to Pi without side effects.
    let task = submit_async(&server, &sid, "write").await;
    let pending = wait_pending_approval(&host, &sid).await;
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    let finished = wait_task(&server, &sid, &task, &["completed"]).await;
    assert_eq!(list_artifacts(&host, &sid).await.len(), 1);
    assert!(finished.output.contains("\"isError\":true"));
}

#[tokio::test]
async fn pi_permission_modes_gate_tools_and_gateway_approvals() {
    let server = gateway_server(|_, source| {
        source.push_str(
            r#"
[access.pi_gw]
read_files=true
write_files=true
agent_patches=true
agent_commands=true
"#,
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_gw").await;
    let path = log_path(&server, "pi_gw");

    let last_wiring_tools = |entries: &[serde_json::Value]| {
        entries
            .iter()
            .rfind(|entry| entry["kind"] == "wiring" && entry["probe"] == false)
            .unwrap()["tools"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let last_mode_env = |entries: &[serde_json::Value]| {
        entries
            .iter()
            .rfind(|entry| entry["kind"] == "start" && entry["probe"] == false)
            .unwrap()["env"]["ASTER_PI_PERMISSION_MODE"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    // Explicit non-full modes still create gateway approvals.
    let task = submit_mode(
        &server,
        &sid,
        "write",
        aster_protocol::PermissionMode::Default,
    )
    .await;
    let pending = wait_pending_approval(&host, &sid).await;
    assert_eq!(pending.kind, "artifact");
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    wait_task(&server, &sid, &task, &["completed"]).await;
    assert!(list_artifacts(&host, &sid).await.is_empty());
    let entries = read_log(&path);
    assert_eq!(last_mode_env(&entries), "default");
    assert_eq!(
        last_wiring_tools(&entries),
        "read,grep,find,ls,edit,write,bash,mcp__aster__*"
    );

    // Explicit full access completes within ACL without approval rows.
    let prior_approvals = approvals(&host, &sid).await.len();
    let task = submit_mode(
        &server,
        &sid,
        "write",
        aster_protocol::PermissionMode::FullAccess,
    )
    .await;
    let finished = wait_task(&server, &sid, &task, &["completed", "failed"]).await;
    assert_eq!(finished.state, "completed", "{:?}", finished.error);
    assert_eq!(approvals(&host, &sid).await.len(), prior_approvals);
    let artifacts = list_artifacts(&host, &sid).await;
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].title, "Node Gateway");
    let entries = read_log(&path);
    assert_eq!(last_mode_env(&entries), "full-access");
    assert_eq!(
        last_wiring_tools(&entries),
        "read,grep,find,ls,edit,write,bash,mcp__aster__*"
    );

    // Plan mode hides mutating tools, strips local write/bash tools, and rejects
    // direct calls of unlisted write tools without creating approvals.
    let plan_sid = server.session("pi_gw").await;
    let task = submit_mode(
        &server,
        &plan_sid,
        "probe",
        aster_protocol::PermissionMode::Plan,
    )
    .await;
    let finished = wait_task(&server, &plan_sid, &task, &["completed", "failed"]).await;
    assert_eq!(finished.state, "completed", "{:?}", finished.error);
    let entries = read_log(&path);
    let node = entries
        .iter()
        .rfind(|entry| entry["kind"] == "node")
        .unwrap();
    assert_eq!(node["code"], 0, "{}", node["stderr"]);
    let client: serde_json::Value = serde_json::from_str(node["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(client["has_create"], false);
    assert!(client["write_tools"].as_array().unwrap().is_empty());
    assert_eq!(client["read_list"]["isError"], false);
    assert_eq!(client["raw_create"]["error"]["message"], "unknown tool");
    assert!(approvals(&host, &plan_sid).await.is_empty());
    assert!(list_artifacts(&host, &plan_sid).await.is_empty());
    assert_eq!(last_mode_env(&entries), "plan");
    assert_eq!(
        last_wiring_tools(&entries),
        "read,grep,find,ls,mcp__aster__*"
    );
}

#[tokio::test]
#[ignore]
async fn pi_gateway_real_e2e_script() {
    let script = repo_path("tests/pi_gateway_local_provider.py");
    let status = std::process::Command::new("/usr/bin/python3")
        .arg(&script)
        .env("ASTER_SERVER_BIN", env!("CARGO_BIN_EXE_aster-server"))
        .status()
        .unwrap();
    assert!(
        status.success() || status.code() == Some(77),
        "real Pi gateway E2E failed: {status}"
    );
}
