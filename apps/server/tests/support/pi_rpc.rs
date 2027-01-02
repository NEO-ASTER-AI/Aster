use super::*;
use aster_protocol::{QuestionAction, QuestionForm};
use std::path::Path;

const PEER: &str = include_str!("../../../../tests/pi_rpc.py");

struct PiAgent<'a> {
    name: &'a str,
    scenario: &'a str,
    resume: bool,
    model: &'a str,
    provider: &'a str,
    allowlist: &'a [&'a str],
    efforts: &'a [&'a str],
    access: Option<&'a str>,
    extra_env: &'a str,
}

impl Default for PiAgent<'_> {
    fn default() -> Self {
        Self {
            name: "pi_agent",
            scenario: "stream",
            resume: false,
            model: "",
            provider: "fixture",
            allowlist: &[],
            efforts: &[],
            access: None,
            extra_env: "",
        }
    }
}

fn install_peer(dir: &Path) -> String {
    let script = dir.join("pi_rpc.py");
    std::fs::write(&script, PEER).unwrap();
    script.display().to_string()
}

fn log_path(dir: &Path, name: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.log.jsonl"))
}

fn append_agent(dir: &Path, source: &mut String, agent: PiAgent<'_>) -> std::path::PathBuf {
    let script = install_peer(dir);
    let log = log_path(dir, agent.name);
    let project = dir.join("project");
    let mut extra = String::new();
    if !agent.extra_env.is_empty() {
        extra.push_str(", ");
        extra.push_str(agent.extra_env);
    }
    let mut block = format!(
        r#"
[agents.{name}]
program="/usr/bin/python3"
args=["{script}","--mode","rpc"]
protocol="pi-rpc"
provider="{provider}"
cwd="{project}"
timeout_secs=20
resume={resume}
env={{PI_RPC_SCENARIO="{scenario}", PI_RPC_LOG="{log}"{extra}}}
"#,
        name = agent.name,
        script = script,
        provider = agent.provider,
        project = project.display(),
        resume = agent.resume,
        scenario = agent.scenario,
        log = log.display(),
    );
    if !agent.model.is_empty() {
        block.push_str(&format!("model=\"{}\"\n", agent.model));
    }
    if !agent.allowlist.is_empty() {
        let list: Vec<String> = agent
            .allowlist
            .iter()
            .map(|item| format!("\"{item}\""))
            .collect();
        block.push_str(&format!("model_allowlist=[{}]\n", list.join(",")));
    }
    if !agent.efforts.is_empty() {
        let list: Vec<String> = agent
            .efforts
            .iter()
            .map(|item| format!("\"{item}\""))
            .collect();
        block.push_str(&format!("reasoning_efforts=[{}]\n", list.join(",")));
    }
    source.push_str(&block);
    if let Some(access) = agent.access {
        source.push_str(&format!("\n[access.{}]\n{access}\n", agent.name));
    }
    log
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
    timeout(Duration::from_secs(10), async {
        loop {
            let entries = read_log(path);
            if condition(&entries) {
                return entries;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

fn start_entry(entries: &[serde_json::Value], turn_index: usize) -> &serde_json::Value {
    entries
        .iter()
        .filter(|entry| entry["kind"] == "start" && entry["probe"] == false)
        .nth(turn_index)
        .expect("turn start entry")
}

fn arg_value<'a>(argv: &'a [serde_json::Value], flag: &str) -> Option<&'a str> {
    let position = argv.iter().position(|value| value.as_str() == Some(flag))?;
    argv.get(position + 1)?.as_str()
}

fn has_flag(argv: &[serde_json::Value], flag: &str) -> bool {
    argv.iter().any(|value| value.as_str() == Some(flag))
}

fn commands(entries: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    entries
        .iter()
        .filter(|entry| entry["kind"] == "command")
        .map(|entry| &entry["cmd"])
        .collect()
}

fn ui_response<'a>(entries: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    entries
        .iter()
        .find(|entry| entry["kind"] == "ui_response" && entry["frame"]["id"] == id)
        .map(|entry| &entry["frame"])
        .unwrap_or_else(|| panic!("missing ui response for {id}"))
}

async fn events(host: &Host, session: &str) -> Vec<aster_protocol::Event> {
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(session.into()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!("expected events")
    };
    events
}

async fn usage_rows(host: &Host, session: &str) -> Vec<aster_protocol::Usage> {
    let Reply::Usage(rows) = host
        .call(Call::Usage {
            session: Some(session.into()),
            since: 0,
        })
        .await
        .unwrap()
    else {
        panic!("expected usage")
    };
    rows
}

fn prompt(session: &str, text: &str) -> Call {
    Call::Submit {
        session: session.into(),
        id: Uuid::new_v4().to_string(),
        prompt: text.into(),
    }
}

async fn wait_completed(server: &Server, session: &str, index: usize) -> Task {
    server
        .wait(session, |items| {
            items.len() > index && items[index].state == "completed"
        })
        .await[index]
        .clone()
}

async fn wait_finished(server: &Server, session: &str, index: usize) -> Task {
    server
        .wait(session, |items| {
            items.len() > index && matches!(items[index].state.as_str(), "completed" | "failed")
        })
        .await[index]
        .clone()
}

#[tokio::test]
async fn pi_rpc_streams_text_thinking_and_usage() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_stream",
                scenario: "stream",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_stream").await;
    host.call(prompt(&sid, "hello")).await.unwrap();
    let task = wait_completed(&server, &sid, 0).await;
    assert_eq!(task.output, "First line\nSecond");
    assert!(task.progress.tools.is_empty());
    let thinking: Vec<&str> = task
        .progress
        .items
        .iter()
        .filter_map(|item| match item {
            aster_protocol::ProgressItem::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thinking, ["private-thinking"]);
    assert!(!task.output.contains("private-thinking"));
    let events = events(&host, &sid).await;
    let chunks: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "MessageDelta")
        .map(|event| event.text.as_str())
        .collect();
    assert_eq!(chunks, ["First ", "line", "\nSecond"]);
    assert!(events.iter().any(|event| event.kind == "ThinkingDelta"));
    let rows = usage_rows(&host, &sid).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].provider, "fixture");
    assert_eq!(rows[0].model, "fixture-model");
    assert_eq!(rows[0].turns, 1);
    assert_eq!(rows[0].input, 13);
    assert_eq!(rows[0].cached, 2);
    assert_eq!(rows[0].output, 3);
    assert_eq!(rows[0].cost_usd, Some(0.01));
}

#[tokio::test]
async fn pi_rpc_tool_progress_records_names_args_and_results() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_tools",
                scenario: "tools",
                access: Some(
                    "read_files=true\nwrite_files=true\nagent_patches=true\nagent_commands=true\n",
                ),
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_tools").await;
    host.call(prompt(&sid, "tools")).await.unwrap();
    let task = wait_completed(&server, &sid, 0).await;
    assert_eq!(task.output, "Start\nDone");
    let expected = [
        ("exec", aster_protocol::ActivityState::Completed),
        ("edit", aster_protocol::ActivityState::Failed),
        ("edit", aster_protocol::ActivityState::Completed),
        ("search", aster_protocol::ActivityState::Completed),
        ("search", aster_protocol::ActivityState::Completed),
        ("read", aster_protocol::ActivityState::Completed),
        ("read", aster_protocol::ActivityState::Completed),
        ("other", aster_protocol::ActivityState::Completed),
    ];
    assert!(!task.output.contains("private-result"));
    assert_eq!(task.progress.tools.len(), expected.len());
    let names = [
        "bash", "edit", "write", "grep", "find", "ls", "read", "mystery",
    ];
    for ((tool, (kind, state)), name) in task.progress.tools.iter().zip(expected).zip(names) {
        assert_eq!(tool.kind, kind);
        assert_eq!(tool.state, state);
        assert_eq!(tool.name.as_deref(), Some(name));
    }
    let timeline_tools: Vec<_> = task
        .progress
        .items
        .iter()
        .filter_map(|item| match item {
            aster_protocol::ProgressItem::Tool {
                name,
                input,
                output,
                ..
            } => Some((name.as_deref(), input.as_deref(), output.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(timeline_tools.len(), expected.len());
    for ((name, input, output), expected_name) in timeline_tools.into_iter().zip(names) {
        assert_eq!(name, Some(expected_name));
        assert!(input.unwrap_or_default().contains("private-args"));
        assert_eq!(output, Some("private-result"));
    }
    let serialized = serde_json::to_string(&task.progress).unwrap();
    assert!(serialized.contains("private-args"));
    assert!(serialized.contains("private-result"));
    let events = events(&host, &sid).await;
    assert!(events.iter().all(|event| event.kind != "PlanUpdated"));
    let tool_events: Vec<_> = events
        .iter()
        .filter(|event| event.kind.starts_with("ToolCall"))
        .map(|event| event.kind.as_str())
        .collect();
    assert_eq!(tool_events.len(), 24);
    assert!(
        tool_events
            .chunks(3)
            .all(|triple| triple == ["ToolCallStarted", "ToolCallUpdated", "ToolCallCompleted"])
    );
    let rows = usage_rows(&host, &sid).await;
    assert_eq!(rows[0].input, 7);
    assert_eq!(rows[0].output, 2);
    assert_eq!(rows[0].cost_usd, Some(0.03));
}

#[tokio::test]
async fn pi_rpc_permission_matrix_controls_argv_and_policy_env() {
    let server = Server::start_with(|dir, source| {
        for (name, access) in [
            ("pi_none", None),
            ("pi_read", Some("read_files=true\n")),
            ("pi_write", Some("read_files=true\nwrite_files=true\n")),
            (
                "pi_patch",
                Some("read_files=true\nwrite_files=true\nagent_patches=true\n"),
            ),
            (
                "pi_cmd",
                Some(
                    "read_files=true\nwrite_files=true\nagent_patches=true\nagent_commands=true\n",
                ),
            ),
        ] {
            append_agent(
                dir,
                source,
                PiAgent {
                    name,
                    scenario: "stream",
                    access,
                    ..Default::default()
                },
            );
        }
    })
    .await;
    let host = server.host();
    let cases = [
        (
            "pi_none",
            Some("read,grep,find,ls,edit,write,bash,mcp__aster__*"),
            "1",
            "1",
            "1",
            "0",
        ),
        (
            "pi_read",
            Some("read,grep,find,ls,mcp__aster__*"),
            "1",
            "0",
            "0",
            "1",
        ),
        (
            "pi_write",
            Some("read,grep,find,ls,mcp__aster__*"),
            "1",
            "0",
            "0",
            "1",
        ),
        (
            "pi_patch",
            Some("read,grep,find,ls,edit,write,mcp__aster__*"),
            "1",
            "1",
            "0",
            "1",
        ),
        (
            "pi_cmd",
            Some("read,grep,find,ls,edit,write,bash,mcp__aster__*"),
            "1",
            "1",
            "1",
            "1",
        ),
    ];
    let project = server.dir.path().join("project").canonicalize().unwrap();
    for (name, tools, read, write, commands, acl) in cases {
        let sid = server.session(name).await;
        host.call(prompt(&sid, "hello")).await.unwrap();
        wait_completed(&server, &sid, 0).await;
        let log = log_path(server.dir.path(), name);
        let entries = wait_log(&log, |entries| {
            entries
                .iter()
                .any(|entry| entry["kind"] == "start" && entry["probe"] == false)
        })
        .await;
        let start = start_entry(&entries, 0);
        let argv = start["argv"].as_array().unwrap();
        assert_eq!(arg_value(argv, "--mode"), Some("rpc"), "{name}");
        assert!(has_flag(argv, "--no-extensions"), "{name}");
        assert!(has_flag(argv, "--no-mcp"), "{name}");
        assert!(has_flag(argv, "--no-session"), "{name}");
        assert!(!has_flag(argv, "--session"), "{name}");
        assert!(has_flag(argv, "-e"), "{name}");
        assert_eq!(arg_value(argv, "--tools"), tools, "{name}");
        assert!(!has_flag(argv, "--no-tools"), "{name}");
        let env = &start["env"];
        assert_eq!(env["ASTER_PI_GUARD"], "1", "{name}");
        assert_eq!(env["ASTER_PI_ACL_ENFORCED"], acl, "{name}");
        assert_eq!(env["ASTER_PI_ALLOW_READ"], read, "{name}");
        assert_eq!(env["ASTER_PI_ALLOW_WRITE"], write, "{name}");
        assert_eq!(env["ASTER_PI_ALLOW_COMMANDS"], commands, "{name}");
        let workspace = Path::new(env["ASTER_PI_WORKSPACE"].as_str().unwrap());
        assert_ne!(workspace, project, "{name}");
        assert!(
            workspace.starts_with(project.parent().unwrap().join("scratch")),
            "{name}: {workspace:?}"
        );
        assert!(workspace.is_dir(), "{name}");
    }
}

#[tokio::test]
async fn pi_rpc_resume_uses_native_session_and_only_sends_new_prompt() {
    let server = Server::start_with(|dir, source| {
        let session = dir.join("session.jsonl");
        let extra = format!("PI_RPC_SESSION_FILE=\"{}\"", session.display());
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_resume",
                scenario: "resume",
                resume: true,
                extra_env: &extra,
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_resume").await;
    host.call(prompt(&sid, "first prompt")).await.unwrap();
    wait_completed(&server, &sid, 0).await;
    host.call(prompt(&sid, "second prompt")).await.unwrap();
    wait_completed(&server, &sid, 1).await;
    let log = log_path(server.dir.path(), "pi_resume");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .filter(|entry| entry["kind"] == "start" && entry["probe"] == false)
            .count()
            >= 2
    })
    .await;
    let first = start_entry(&entries, 0);
    let first_argv = first["argv"].as_array().unwrap();
    assert!(!has_flag(first_argv, "--session"));
    assert!(!has_flag(first_argv, "--no-session"));
    let second = start_entry(&entries, 1);
    let second_argv = second["argv"].as_array().unwrap();
    let session = server.dir.path().join("session.jsonl");
    assert_eq!(
        arg_value(second_argv, "--session"),
        Some(session.to_string_lossy().as_ref())
    );
    assert!(!has_flag(second_argv, "--no-session"));
    let prompts: Vec<_> = commands(&entries)
        .into_iter()
        .filter(|cmd| cmd["type"] == "prompt")
        .map(|cmd| cmd["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts, ["first prompt", "second prompt"]);
}

#[tokio::test]
async fn pi_rpc_approval_allow_and_deny_bridge_confirm_dialogs() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_approval",
                scenario: "approval",
                access: Some(
                    "read_files=true\nwrite_files=true\nagent_patches=true\nagent_commands=true\n",
                ),
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    for allow in [true, false] {
        let sid = server.session("pi_approval").await;
        host.call(prompt(&sid, "approve")).await.unwrap();
        let pending = server.wait(&sid, |rows| rows[0].approval.is_some()).await;
        let details = pending[0].approval_details.clone().unwrap();
        assert!(details.contains("Aster 审批 · 执行命令"));
        assert!(details.contains("printf verified-private"));
        assert!(!details.contains("private-output"));
        host.call(Call::Decide {
            id: pending[0].approval.clone().unwrap(),
            allow,
        })
        .await
        .unwrap();
        let task = wait_completed(&server, &sid, 0).await;
        assert_eq!(task.output, if allow { "approved" } else { "denied" });
        assert_eq!(task.progress.tools.len(), 1);
        assert_eq!(task.progress.tools[0].kind, "exec");
        assert_eq!(
            task.progress.tools[0].state,
            if allow {
                aster_protocol::ActivityState::Completed
            } else {
                aster_protocol::ActivityState::Failed
            }
        );
        let events = events(&host, &sid).await;
        assert!(
            events
                .iter()
                .any(|event| event.kind == "PermissionRequested")
        );
        assert!(
            events
                .iter()
                .any(|event| event.kind == "PermissionConsumed")
        );
        assert!(
            events
                .iter()
                .all(|event| !event.text.contains("private-output"))
        );
    }
    let log = log_path(server.dir.path(), "pi_approval");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .filter(|entry| entry["kind"] == "ui_response")
            .count()
            >= 2
    })
    .await;
    assert_eq!(ui_response(&entries, "d1")["confirmed"], true);
    let deny = entries
        .iter()
        .filter(|entry| entry["kind"] == "ui_response")
        .map(|entry| &entry["frame"])
        .find(|frame| frame["confirmed"] == false)
        .unwrap();
    assert_eq!(deny["id"], "d1");
}

async fn wait_question(
    server: &Server,
    session: &str,
    message: &str,
) -> (String, String, QuestionForm) {
    let items = server
        .wait(session, |items| {
            items[0]
                .questions
                .iter()
                .any(|question| question.state == "pending" && question.form.message == message)
        })
        .await;
    let task = &items[0];
    let question = task
        .questions
        .iter()
        .find(|question| question.state == "pending" && question.form.message == message)
        .unwrap();
    (task.id.clone(), question.id.clone(), question.form.clone())
}

async fn answer(
    host: &Host,
    session: &str,
    task: &str,
    id: &str,
    action: QuestionAction,
    key: Option<(&str, &str)>,
) {
    let mut values = std::collections::BTreeMap::new();
    if let Some((key, value)) = key {
        values.insert(key.to_owned(), vec![value.to_owned()]);
    }
    host.call(Call::AnswerQuestion {
        session: session.into(),
        task: task.into(),
        id: id.into(),
        action,
        values,
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pi_rpc_questions_answer_and_reject_invalid_or_concurrent_dialogs() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_questions",
                scenario: "questions",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_questions").await;
    host.call(prompt(&sid, "ask")).await.unwrap();

    let (task, id, form) = wait_question(&server, &sid, "Pick").await;
    assert_eq!(form.fields[0].kind, aster_protocol::FieldKind::Select);
    assert_eq!(
        form.fields[0]
            .options
            .iter()
            .map(|choice| choice.value.as_str())
            .collect::<Vec<_>>(),
        ["A", "B"]
    );
    answer(
        &host,
        &sid,
        &task,
        &id,
        QuestionAction::Accept,
        Some(("choice", "B")),
    )
    .await;

    let (task, id, form) = wait_question(&server, &sid, "Name").await;
    assert_eq!(form.fields[0].kind, aster_protocol::FieldKind::Text);
    assert_eq!(form.fields[0].description, "hint");
    answer(
        &host,
        &sid,
        &task,
        &id,
        QuestionAction::Accept,
        Some(("value", "Alice")),
    )
    .await;

    let (task, id, form) = wait_question(&server, &sid, "Notes").await;
    assert_eq!(form.fields[0].initial, ["line1\nline2"]);
    answer(
        &host,
        &sid,
        &task,
        &id,
        QuestionAction::Accept,
        Some(("value", "edited")),
    )
    .await;

    let log = log_path(server.dir.path(), "pi_questions");
    let (task, id, _) = wait_question(&server, &sid, "Slow").await;
    wait_log(&log, |entries| {
        entries
            .iter()
            .any(|entry| entry["kind"] == "ui_response" && entry["frame"]["id"] == "second1")
    })
    .await;
    answer(
        &host,
        &sid,
        &task,
        &id,
        QuestionAction::Accept,
        Some(("value", "ok")),
    )
    .await;

    let completed = wait_completed(&server, &sid, 0).await;
    assert_eq!(completed.output, "questions done");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .filter(|entry| entry["kind"] == "ui_response")
            .count()
            >= 11
    })
    .await;
    assert_eq!(ui_response(&entries, "sel1")["value"], "B");
    assert_eq!(ui_response(&entries, "in1")["value"], "Alice");
    assert_eq!(ui_response(&entries, "ed1")["value"], "edited");
    assert_eq!(ui_response(&entries, "slow1")["value"], "ok");
    for id in [
        "to1", "second1", "many1", "dup1", "sec1", "long1", "secpre1", "unk1",
    ] {
        assert_eq!(ui_response(&entries, id)["cancelled"], true, "{id}");
    }
    let events = events(&host, &sid).await;
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "AgentQuestion")
            .count(),
        4
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "AgentQuestionResolved")
            .count(),
        4
    );
}

#[tokio::test]
async fn pi_rpc_steering_maps_injected_rejected_and_unknown() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_steer",
                scenario: "steer",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_steer").await;
    host.call(prompt(&sid, "steer")).await.unwrap();
    let task = server.wait(&sid, |rows| rows[0].steerable).await.remove(0);
    for text in ["first", "second", "third"] {
        host.call(Call::Steer {
            session: sid.clone(),
            task: task.id.clone(),
            id: Uuid::new_v4().to_string(),
            text: text.into(),
        })
        .await
        .unwrap();
    }
    let done = wait_completed(&server, &sid, 0).await;
    assert_eq!(
        done.steering
            .iter()
            .map(|steering| steering.state.as_str())
            .collect::<Vec<_>>(),
        ["injected", "rejected", "unknown"]
    );
    assert_eq!(done.output, "ready+accepted+rejected+unknown");
    let log = log_path(server.dir.path(), "pi_steer");
    let entries = wait_log(&log, |entries| {
        commands(entries)
            .iter()
            .filter(|cmd| cmd["type"] == "steer")
            .count()
            == 3
    })
    .await;
    let messages: Vec<_> = commands(&entries)
        .into_iter()
        .filter(|cmd| cmd["type"] == "steer")
        .map(|cmd| cmd["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["first", "second", "third"]);
}

#[tokio::test]
async fn pi_rpc_cancel_clears_queue_then_aborts() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_cancel",
                scenario: "cancel",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_cancel").await;
    host.call(prompt(&sid, "cancel")).await.unwrap();
    let task = server
        .wait(&sid, |rows| {
            // Live reply chunks stream into timeline Text items, not task.output.
            rows[0].steerable
                && rows[0].progress.items.iter().any(|item| {
                    matches!(item, aster_protocol::ProgressItem::Text { text, .. } if text.contains("working"))
                })
        })
        .await
        .remove(0);
    host.call(Call::Cancel {
        id: task.id.clone(),
    })
    .await
    .unwrap();
    let done = server
        .wait(&sid, |rows| rows[0].state == "cancelled")
        .await
        .remove(0);
    assert_eq!(done.error, None);
    let log = log_path(server.dir.path(), "pi_cancel");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .filter(|entry| entry["kind"] == "cancel_command")
            .count()
            >= 2
    })
    .await;
    let order: Vec<_> = entries
        .iter()
        .filter(|entry| entry["kind"] == "cancel_command")
        .map(|entry| entry["cmd"]["type"].as_str().unwrap())
        .collect();
    assert_eq!(order[..2], ["clear_queue", "abort"]);
}

#[tokio::test]
async fn pi_rpc_turn_choices_and_turn_options_round_trip() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_options",
                scenario: "stream",
                model: "fixture/fixture-small",
                provider: "fixture",
                allowlist: &["fixture/fixture-small", "fixture/fixture-large"],
                efforts: &["low", "high"],
                ..Default::default()
            },
        );
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_models",
                scenario: "stream",
                provider: "Pi",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let Reply::TurnChoices(choices) = host
        .call(Call::TurnChoices {
            agent: "pi_options".into(),
        })
        .await
        .unwrap()
    else {
        panic!("expected turn choices")
    };
    assert_eq!(choices.protocol, "pi-rpc");
    assert_eq!(choices.provider, "fixture");
    assert_eq!(choices.models.len(), 2);
    let small = choices
        .models
        .iter()
        .find(|model| model.model == "fixture/fixture-small")
        .unwrap();
    assert!(small.is_default);
    assert_eq!(small.display_name, "Fixture Small");
    assert_eq!(small.reasoning_efforts, ["low", "high"]);
    let large = choices
        .models
        .iter()
        .find(|model| model.model == "fixture/fixture-large")
        .unwrap();
    assert!(!large.is_default);
    assert_eq!(large.reasoning_efforts, ["low", "high"]);

    let Reply::TurnChoices(all) = host
        .call(Call::TurnChoices {
            agent: "pi_models".into(),
        })
        .await
        .unwrap()
    else {
        panic!("expected turn choices")
    };
    let models: Vec<_> = all
        .models
        .iter()
        .map(|model| model.model.as_str())
        .collect();
    assert_eq!(
        models,
        [
            "fixture/fixture-small",
            "fixture/fixture-large",
            "fixture-a/shared",
            "fixture-b/shared",
            "fixture-a/plain",
        ]
    );
    let shared_a = all
        .models
        .iter()
        .find(|model| model.model == "fixture-a/shared")
        .unwrap();
    assert_eq!(
        shared_a.reasoning_efforts,
        ["low", "medium", "high", "xhigh"]
    );
    let shared_b = all
        .models
        .iter()
        .find(|model| model.model == "fixture-b/shared")
        .unwrap();
    assert_eq!(shared_b.reasoning_efforts, ["off", "low", "high"]);
    let plain = all
        .models
        .iter()
        .find(|model| model.model == "fixture-a/plain")
        .unwrap();
    assert!(plain.reasoning_efforts.is_empty());

    let sid = server.session("pi_options").await;
    for options in [
        aster_protocol::TurnOptions {
            model: Some("unlisted-model".into()),
            reasoning_effort: None,
            permission_mode: None,
        },
        aster_protocol::TurnOptions {
            model: Some("fixture/fixture-large".into()),
            reasoning_effort: Some("max".into()),
            permission_mode: None,
        },
    ] {
        assert!(
            host.call(Call::SubmitWithOptions {
                session: sid.clone(),
                id: Uuid::new_v4().to_string(),
                prompt: "options".into(),
                files: Vec::new(),
                memories: Vec::new(),
                options,
            })
            .await
            .is_err()
        );
    }
    let id = Uuid::new_v4().to_string();
    host.call(Call::SubmitWithOptions {
        session: sid.clone(),
        id: id.clone(),
        prompt: "options".into(),
        files: Vec::new(),
        memories: Vec::new(),
        options: aster_protocol::TurnOptions {
            model: Some("fixture/fixture-large".into()),
            reasoning_effort: Some("high".into()),
            permission_mode: None,
        },
    })
    .await
    .unwrap();
    let task = wait_completed(&server, &sid, 0).await;
    assert_eq!(task.id, id);
    let log = log_path(server.dir.path(), "pi_options");
    let entries = wait_log(&log, |entries| {
        commands(entries)
            .iter()
            .any(|cmd| cmd["type"] == "set_model")
            && commands(entries)
                .iter()
                .any(|cmd| cmd["type"] == "set_thinking_level")
    })
    .await;
    let set_model = commands(&entries)
        .into_iter()
        .find(|cmd| cmd["type"] == "set_model")
        .unwrap();
    assert_eq!(set_model["provider"], "fixture");
    assert_eq!(set_model["modelId"], "fixture-large");
    let level = commands(&entries)
        .into_iter()
        .find(|cmd| cmd["type"] == "set_thinking_level")
        .unwrap();
    assert_eq!(level["level"], "high");
    let start = start_entry(&entries, 0);
    let argv = start["argv"].as_array().unwrap();
    assert_eq!(arg_value(argv, "--model"), Some("fixture/fixture-large"));
    let rows = usage_rows(&host, &sid).await;
    assert_eq!(rows[0].model, "fixture/fixture-large");
    assert_eq!(rows[0].provider, "fixture");
}

#[tokio::test]
async fn pi_rpc_prompt_includes_base64_images() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_images",
                scenario: "stream",
                ..Default::default()
            },
        );
    })
    .await;
    let image = aster_context::prepare(
        "photo.png".into(),
        include_bytes!("../../../../resources/128.png"),
    )
    .unwrap();
    let host = server.host();
    let sid = server.session("pi_images").await;
    host.call(Call::Compose {
        session: sid.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "look".into(),
        files: vec![image],
        memories: Vec::new(),
    })
    .await
    .unwrap();
    wait_completed(&server, &sid, 0).await;
    let log = log_path(server.dir.path(), "pi_images");
    let entries = wait_log(&log, |entries| {
        commands(entries).iter().any(|cmd| cmd["type"] == "prompt")
    })
    .await;
    let prompt = commands(&entries)
        .into_iter()
        .find(|cmd| cmd["type"] == "prompt")
        .unwrap();
    let images = prompt["images"].as_array().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0]["type"], "image");
    assert_eq!(images[0]["mimeType"], "image/png");
    assert!(!images[0]["data"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn pi_rpc_failures_do_not_hang() {
    let server = Server::start_with(|dir, source| {
        for (name, scenario, resume, model, allowlist) in [
            ("pi_eof", "eof", false, "", &[][..]),
            ("pi_badjson", "badjson", false, "", &[][..]),
            ("pi_prompt_fail", "prompt_fail", false, "", &[][..]),
            (
                "pi_set_model_fail",
                "set_model_fail",
                false,
                "fixture/fixture-small",
                &["fixture/fixture-small"][..],
            ),
            ("pi_eof_resume", "eof", true, "", &[][..]),
        ] {
            append_agent(
                dir,
                source,
                PiAgent {
                    name,
                    scenario,
                    resume,
                    model,
                    provider: "fixture",
                    allowlist,
                    ..Default::default()
                },
            );
        }
    })
    .await;
    let host = server.host();
    for (name, expected) in [
        ("pi_eof", "Pi exited without settling"),
        ("pi_badjson", "invalid Pi JSON frame"),
        ("pi_prompt_fail", "Pi command failed: model unavailable"),
    ] {
        let sid = server.session(name).await;
        host.call(prompt(&sid, "fail")).await.unwrap();
        let task = wait_finished(&server, &sid, 0).await;
        assert_eq!(task.state, "failed", "{name}");
        assert!(
            task.error.as_deref().unwrap_or_default().contains(expected),
            "{name}: {:?}",
            task.error
        );
    }
    let sid = server.session("pi_set_model_fail").await;
    host.call(Call::SubmitWithOptions {
        session: sid.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "options".into(),
        files: Vec::new(),
        memories: Vec::new(),
        options: aster_protocol::TurnOptions {
            model: Some("fixture/fixture-small".into()),
            reasoning_effort: None,
            permission_mode: None,
        },
    })
    .await
    .unwrap();
    let task = wait_finished(&server, &sid, 0).await;
    assert_eq!(task.state, "failed");
    assert!(
        task.error
            .as_deref()
            .unwrap_or_default()
            .contains("Pi command failed: Model not found")
    );

    let sid = server.session("pi_eof_resume").await;
    host.call(prompt(&sid, "first")).await.unwrap();
    assert_eq!(wait_finished(&server, &sid, 0).await.state, "failed");
    host.call(prompt(&sid, "second")).await.unwrap();
    assert_eq!(wait_finished(&server, &sid, 1).await.state, "failed");
    let log = log_path(server.dir.path(), "pi_eof_resume");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .filter(|entry| entry["kind"] == "start" && entry["probe"] == false)
            .count()
            >= 2
    })
    .await;
    for index in 0..2 {
        let argv = start_entry(&entries, index)["argv"].as_array().unwrap();
        assert!(!has_flag(argv, "--session"));
    }
    assert!(host.call(Call::Status).await.is_ok());
}

#[tokio::test]
async fn pi_rpc_restore_rejects_missing_mismatched_or_unexpected_session_files() {
    let server = Server::start_with(|dir, source| {
        for name in ["pi_bad_cwd", "pi_missing", "pi_other"] {
            let session = dir.join(format!("{name}.jsonl"));
            let mut extra = format!("PI_RPC_SESSION_FILE=\"{}\"", session.display());
            if name == "pi_other" {
                extra.push_str(", PI_RPC_REPORT_OTHER_SESSION=\"1\"");
            }
            append_agent(
                dir,
                source,
                PiAgent {
                    name,
                    scenario: "resume",
                    resume: true,
                    extra_env: &extra,
                    ..Default::default()
                },
            );
        }
    })
    .await;
    let host = server.host();

    let sid = server.session("pi_bad_cwd").await;
    host.call(prompt(&sid, "first")).await.unwrap();
    wait_completed(&server, &sid, 0).await;
    std::fs::write(
        server.dir.path().join("pi_bad_cwd.jsonl"),
        "{\"type\":\"session\",\"version\":3,\"id\":\"x\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\"/\"}\n",
    )
    .unwrap();
    host.call(prompt(&sid, "second")).await.unwrap();
    let failed = wait_finished(&server, &sid, 1).await;
    assert_eq!(failed.state, "failed");
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("cwd does not match")
    );
    let entries = read_log(&log_path(server.dir.path(), "pi_bad_cwd"));
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["kind"] == "start" && entry["probe"] == false)
            .count(),
        1
    );

    let sid = server.session("pi_missing").await;
    host.call(prompt(&sid, "first")).await.unwrap();
    wait_completed(&server, &sid, 0).await;
    std::fs::remove_file(server.dir.path().join("pi_missing.jsonl")).unwrap();
    host.call(prompt(&sid, "second")).await.unwrap();
    let failed = wait_finished(&server, &sid, 1).await;
    assert_eq!(failed.state, "failed");
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("missing")
    );

    let sid = server.session("pi_other").await;
    host.call(prompt(&sid, "first")).await.unwrap();
    wait_completed(&server, &sid, 0).await;
    host.call(prompt(&sid, "second")).await.unwrap();
    let failed = wait_finished(&server, &sid, 1).await;
    assert_eq!(failed.state, "failed");
    assert!(
        failed
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("different session file")
    );
}

#[tokio::test]
async fn pi_rpc_ignores_startup_notifications_and_cancels_timeout_dialog() {
    let server = Server::start_with(|dir, source| {
        append_agent(
            dir,
            source,
            PiAgent {
                name: "pi_noise",
                scenario: "noise",
                ..Default::default()
            },
        );
    })
    .await;
    let host = server.host();
    let sid = server.session("pi_noise").await;
    host.call(prompt(&sid, "hello")).await.unwrap();
    let task = wait_completed(&server, &sid, 0).await;
    assert_eq!(task.output, "First line\nSecond");
    let log = log_path(server.dir.path(), "pi_noise");
    let entries = wait_log(&log, |entries| {
        entries
            .iter()
            .any(|entry| entry["kind"] == "ui_response" && entry["frame"]["id"] == "to-noise")
    })
    .await;
    assert_eq!(ui_response(&entries, "to-noise")["cancelled"], true);
    let events = events(&host, &sid).await;
    assert!(
        events
            .iter()
            .all(|event| event.kind != "PermissionRequested")
    );
    assert!(events.iter().all(|event| event.kind != "AgentQuestion"));
}

#[test]
#[ignore = "requires a local pi installation and a loopback HTTP provider"]
fn pi_rpc_real_pi_local_provider_end_to_end() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/pi_rpc_local_provider.py"
    );
    let output = std::process::Command::new("/usr/bin/python3")
        .arg(script)
        .env("ASTER_SERVER_BIN", env!("CARGO_BIN_EXE_aster-server"))
        .output()
        .unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stdout));
        return;
    }
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout));
}
