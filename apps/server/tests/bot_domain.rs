#![cfg(unix)]
use aster_host::{Host, HostRuntime};
use aster_protocol::{BotAction, Call, Reply};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

struct Server {
    dir: tempfile::TempDir,
    process: Child,
    url: String,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Server {
    fn spawn(dir: &tempfile::TempDir, token: &str) -> Child {
        Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(dir)
            .env("ASTER_TOKEN", token)
            .arg("config.toml")
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        std::fs::write(
            dir.path().join("config.toml"),
            format!(
                r#"listen="{addr}"
database="bots.sqlite"
parallel=2

[agents.echo]
program="/bin/sh"
args=["-c", "cat"]
protocol="text"
cwd="{}"
timeout_secs=10
"#,
                project.display()
            ),
        )
        .unwrap();
        let process = Self::spawn(&dir, &token);
        let server = Self {
            dir,
            process,
            url: format!("http://{addr}"),
            token,
        };
        server.ready().await;
        server
    }

    fn host(&self) -> Host {
        Host::new(&self.url, self.token.clone()).unwrap()
    }

    async fn ready(&self) {
        let host = self.host();
        timeout(Duration::from_secs(5), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
}

async fn bot_call(host: &Host, action: BotAction) -> Reply {
    host.call(Call::Bot { action }).await.unwrap()
}

#[tokio::test]
async fn bot_domain_crud_send_memory_webhook_export_delete_round_trip() {
    let server = Server::start().await;
    let host = server.host();

    let Reply::BotDetail(created) = bot_call(
        &host,
        BotAction::Create {
            name: "研究员".into(),
            role_md: "# 角色\n认真研究任务并汇报事实。".into(),
            agent: "echo".into(),
            model: None,
            avatar: None,
            options: None,
        },
    )
    .await
    else {
        panic!("expected BotDetail")
    };
    let id = created.bot.id.clone();
    assert_eq!(created.bot.name, "研究员");
    assert!(created.bot.alias.starts_with("bot-"));
    assert!(std::path::Path::new(&created.bot.workspace).is_dir());
    assert!(
        std::path::Path::new(&created.bot.workspace)
            .join("ROLE.md")
            .is_file()
    );

    let Reply::Bots(list) = bot_call(&host, BotAction::List).await else {
        panic!("expected Bots")
    };
    assert!(
        list.iter()
            .any(|bot| bot.id == id && bot.session_count == 1)
    );

    let Reply::BotDetail(fetched) = bot_call(&host, BotAction::Get { id: id.clone() }).await else {
        panic!("expected BotDetail")
    };
    assert!(fetched.role_md.contains("认真研究任务"));

    let mut settings = fetched.settings.clone();
    settings.max_concurrent = 2;
    settings.max_daily = 20;
    settings.notify_done = true;
    let Reply::BotDetail(saved) = bot_call(
        &host,
        BotAction::SaveSettings {
            id: id.clone(),
            settings,
        },
    )
    .await
    else {
        panic!("expected BotDetail")
    };
    assert_eq!(saved.settings.max_daily, 20);

    let Reply::BotTasks(runs) = bot_call(
        &host,
        BotAction::Send {
            id: id.clone(),
            text: "请整理进展".into(),
            request_id: Uuid::new_v4().to_string(),
            session: None,
        },
    )
    .await
    else {
        panic!("expected BotTasks")
    };
    assert_eq!(runs.len(), 1);
    let first_task = runs[0].task.clone();
    let first_session = runs[0].session.clone();
    timeout(Duration::from_secs(20), async {
        loop {
            let Reply::BotTasks(items) = bot_call(&host, BotAction::Tasks { id: id.clone() }).await
            else {
                panic!()
            };
            if let Some(run) = items.iter().find(|run| run.task == first_task)
                && run.state == "completed"
                && !run.output.is_empty()
            {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let Reply::History(history) = host
        .call(Call::History {
            session: first_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(history[0].prompt.contains("认真研究任务"));
    assert!(history[0].prompt.contains("请整理进展"));

    let Reply::BotMemories(memories) = bot_call(
        &host,
        BotAction::MemorySave {
            id: id.clone(),
            key: "偏好".into(),
            body: "第一版记忆".into(),
        },
    )
    .await
    else {
        panic!()
    };
    assert_eq!(memories.len(), 1);
    let memory_id = memories[0].id.clone();
    let Reply::BotMemories(memories) = bot_call(
        &host,
        BotAction::MemorySave {
            id: id.clone(),
            key: "偏好".into(),
            body: "第二版记忆".into(),
        },
    )
    .await
    else {
        panic!()
    };
    assert_eq!(memories[0].body, "第二版记忆");
    assert!(memories[0].can_undo);
    let Reply::BotMemories(memories) = bot_call(
        &host,
        BotAction::MemoryUndo {
            id: id.clone(),
            memory_id,
        },
    )
    .await
    else {
        panic!()
    };
    assert_eq!(memories[0].body, "第一版记忆");

    let Reply::BotWebhook { key, enabled, .. } = bot_call(
        &host,
        BotAction::Webhook {
            id: id.clone(),
            enabled: true,
            rotate: false,
        },
    )
    .await
    else {
        panic!("expected BotWebhook")
    };
    assert!(enabled);
    let key = key.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let webhook_id = Uuid::new_v4().to_string();
    let response = client
        .post(format!("{}/v1/bot-hook", server.url))
        .bearer_auth(&key)
        .json(&serde_json::json!({"request_id": webhook_id, "text": "webhook 触发"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let Reply::BotActionResult {
        ok,
        message: hook_task,
    } = response.json().await.unwrap()
    else {
        panic!("expected BotActionResult")
    };
    assert!(ok);
    let Reply::BotTasks(after_hook) = bot_call(&host, BotAction::Tasks { id: id.clone() }).await
    else {
        panic!()
    };
    let hook_count = after_hook.len();
    assert!(hook_count >= 2);
    assert!(
        after_hook
            .iter()
            .any(|run| run.id == webhook_id && run.source == "webhook")
    );

    // Same request id is idempotent even within the rate-limit window.
    let replay = client
        .post(format!("{}/v1/bot-hook", server.url))
        .bearer_auth(&key)
        .json(&serde_json::json!({"request_id": webhook_id, "text": "webhook 触发"}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 200);
    let Reply::BotActionResult {
        ok: replay_ok,
        message: replay_task,
    } = replay.json().await.unwrap()
    else {
        panic!()
    };
    assert!(replay_ok);
    assert_eq!(replay_task, hook_task);
    let Reply::BotTasks(unchanged) = bot_call(&host, BotAction::Tasks { id: id.clone() }).await
    else {
        panic!()
    };
    assert_eq!(unchanged.len(), hook_count);

    // A different request within 60 seconds is rate limited.
    let limited = client
        .post(format!("{}/v1/bot-hook", server.url))
        .bearer_auth(&key)
        .json(&serde_json::json!({"request_id": Uuid::new_v4().to_string()}))
        .send()
        .await
        .unwrap();
    assert_eq!(limited.status(), 429);

    // A wrong bearer key is rejected.
    let wrong = client
        .post(format!("{}/v1/bot-hook", server.url))
        .bearer_auth(format!("bhook_{}", "0".repeat(48)))
        .json(&serde_json::json!({"request_id": Uuid::new_v4().to_string()}))
        .send()
        .await
        .unwrap();
    assert!(matches!(wrong.status().as_u16(), 401 | 403));

    let Reply::BotExport {
        filename,
        base64,
        sha256,
    } = bot_call(&host, BotAction::Export { id: id.clone() }).await
    else {
        panic!("expected BotExport")
    };
    assert!(filename.starts_with("bot-"));
    assert!(filename.ends_with(".zip"));
    let bytes = STANDARD.decode(&base64).unwrap();
    assert_eq!(aster_context::digest(&bytes), sha256);
    let zip_path = server.dir.path().join("export.zip");
    std::fs::write(&zip_path, &bytes).unwrap();
    let script = r#"
import json, sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
names = z.namelist()
for expected in ["bot.json", "ROLE.md", "memories.json", "sessions.json"]:
    assert expected in names, names
bot = json.loads(z.read("bot.json"))
assert bot["id"] == sys.argv[2], bot
assert "认真研究任务" in z.read("ROLE.md").decode("utf-8")
memories = json.loads(z.read("memories.json"))
assert any(m["body"] == "第一版记忆" for m in memories), memories
sessions = json.loads(z.read("sessions.json"))
assert any("请整理进展" in t["prompt"] for s in sessions for t in s["tasks"]), sessions
print("ZIP_OK")
"#;
    let output = Command::new("/usr/bin/python3")
        .arg("-c")
        .arg(script)
        .arg(&zip_path)
        .arg(&id)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "zip verification failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let Reply::BotAudit(audit) = bot_call(&host, BotAction::AuditLog { id: id.clone() }).await
    else {
        panic!()
    };
    assert!(audit.iter().any(|item| item.action == "bot_export"));
    assert!(audit.iter().any(|item| item.action == "bot_create"));

    let Reply::BotActionResult { ok, message } =
        bot_call(&host, BotAction::Delete { id: id.clone() }).await
    else {
        panic!()
    };
    assert!(ok);
    assert_eq!(message, id);
    let Reply::Bots(list) = bot_call(&host, BotAction::List).await else {
        panic!()
    };
    assert!(!list.iter().any(|bot| bot.id == id));
    assert!(
        host.call(Call::Bot {
            action: BotAction::Get { id: id.clone() },
        })
        .await
        .is_err()
    );
    assert!(
        host.call(Call::Bot {
            action: BotAction::Tasks { id: id.clone() },
        })
        .await
        .is_err()
    );
    assert!(!std::path::Path::new(&created.bot.workspace).exists());
}

#[tokio::test]
async fn local_only_bot_rejects_webhook_and_ssh_requires_host() {
    let server = Server::start().await;
    let host = server.host();
    let Reply::BotDetail(created) = bot_call(
        &host,
        BotAction::Create {
            name: "本机专属".into(),
            role_md: "仅本机".into(),
            agent: "echo".into(),
            model: None,
            avatar: None,
            options: None,
        },
    )
    .await
    else {
        panic!()
    };
    let id = created.bot.id.clone();
    let mut settings = created.settings.clone();
    settings.local_only = true;
    bot_call(
        &host,
        BotAction::SaveSettings {
            id: id.clone(),
            settings,
        },
    )
    .await;
    let Reply::BotWebhook { key, .. } = bot_call(
        &host,
        BotAction::Webhook {
            id: id.clone(),
            enabled: true,
            rotate: false,
        },
    )
    .await
    else {
        panic!()
    };
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let response = client
        .post(format!("{}/v1/bot-hook", server.url))
        .bearer_auth(key.unwrap())
        .json(&serde_json::json!({"request_id": Uuid::new_v4().to_string()}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);

    // TestSsh validates the host before attempting to spawn ssh.
    assert!(
        host.call(Call::Bot {
            action: BotAction::TestSsh { id },
        })
        .await
        .is_err()
    );
}

#[tokio::test]
async fn bot_workspace_browse_rpc_lists_server_directories() {
    let server = Server::start().await;
    let host = server.host();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::create_dir_all(dir.path().join(".private")).unwrap();
    std::fs::write(dir.path().join("note.txt"), b"x").unwrap();
    let canonical = dir.path().canonicalize().unwrap();

    let reply = bot_call(
        &host,
        BotAction::BrowseWorkspace {
            path: format!("{}/", canonical.display()),
        },
    )
    .await;
    let Reply::BotWorkspaceBrowse(browse) = reply else {
        panic!("expected BotWorkspaceBrowse, got {reply:?}")
    };
    assert_eq!(browse.error, None);
    assert_eq!(browse.entries.len(), 1);
    assert_eq!(browse.entries[0].name, "docs");
    assert_eq!(browse.target.as_deref(), canonical.to_str());
    assert!(browse.exact_dir);

    let invalid = bot_call(
        &host,
        BotAction::BrowseWorkspace {
            path: "relative-only".into(),
        },
    )
    .await;
    let Reply::BotWorkspaceBrowse(invalid) = invalid else {
        panic!("expected BotWorkspaceBrowse for invalid path")
    };
    assert!(invalid.target.is_none());
    assert!(invalid.error.is_some());
}

#[tokio::test]
async fn bot_create_options_custom_handle_description_and_validation_round_trip() {
    let server = Server::start().await;
    let host = server.host();
    let Reply::BotDetail(created) = bot_call(
        &host,
        BotAction::Create {
            name: "选项审查员".into(),
            role_md: "# 角色\n你负责逐项核对发布证据。其余内容作为补充。".into(),
            agent: "echo".into(),
            model: Some("review-model".into()),
            avatar: Some("🦉".into()),
            options: Some(aster_protocol::BotCreateOptions {
                handle: Some("Release_Reviewer".into()),
                description: None,
                reasoning_effort: Some("high".into()),
                authorized_projects: Vec::new(),
                workspace_path: None,
                ssh_host: "example.internal".into(),
                ssh_user: "dev".into(),
                ssh_port: 2222,
            }),
        },
    )
    .await
    else {
        panic!("expected BotDetail")
    };
    assert_eq!(created.bot.alias, "release_reviewer");
    assert_eq!(created.bot.avatar, "🦉");
    assert_eq!(created.settings.description, "你负责逐项核对发布证据。");
    assert_eq!(created.settings.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(created.settings.ssh_port, 2222);

    // Explicit handle collision and invalid handle are rejected over the real RPC boundary.
    for handle in ["release_reviewer", "bad handle"] {
        assert!(
            host.call(Call::Bot {
                action: BotAction::Create {
                    name: format!("候选-{handle}"),
                    role_md: "职责".into(),
                    agent: "echo".into(),
                    model: None,
                    avatar: None,
                    options: Some(aster_protocol::BotCreateOptions {
                        handle: Some(handle.into()),
                        ..Default::default()
                    }),
                },
            })
            .await
            .is_err()
        );
    }

    assert!(
        host.call(Call::Bot {
            action: BotAction::NewSession {
                id: created.bot.id.clone(),
                title: "未授权项目会话".into(),
                project: Some("missing-project".into()),
            },
        })
        .await
        .is_err()
    );

    let custom_parent = tempfile::tempdir().unwrap();
    let custom_dir = custom_parent.path().join("release-workspace");
    std::fs::create_dir_all(&custom_dir).unwrap();
    let custom_canon = custom_dir.canonicalize().unwrap();
    let mut custom_settings = created.settings.clone();
    custom_settings.workspace_path = Some(custom_canon.to_string_lossy().into_owned());
    let Reply::BotDetail(updated) = bot_call(
        &host,
        BotAction::SaveSettings {
            id: created.bot.id.clone(),
            settings: custom_settings,
        },
    )
    .await
    else {
        panic!("expected BotDetail after custom workspace save")
    };
    assert_eq!(updated.bot.workspace, custom_canon.to_string_lossy());
    assert_eq!(
        updated.settings.workspace_path.as_deref(),
        custom_canon.to_str()
    );
    assert!(custom_canon.join("ROLE.md").is_file());

    let mut relative = updated.settings.clone();
    relative.workspace_path = Some("not-absolute".into());
    assert!(
        host.call(Call::Bot {
            action: BotAction::SaveSettings {
                id: created.bot.id,
                settings: relative,
            },
        })
        .await
        .is_err()
    );
}
