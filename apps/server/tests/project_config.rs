#![cfg(unix)]
#![allow(clippy::field_reassign_with_default)]
use aster_host::{Host, HostRuntime};
use aster_protocol::{
    Call, ExtensionAction as Op, ProjectFeatureConfig, Reply, Task, WorkspaceAction as Action,
    WorktreeOption,
};
use serde_json::json;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const ACP_GATEWAY: &str = include_str!("../../../tests/acp_gateway.py");
const MCP_PEER: &str = include_str!("../../../tests/mcp.py");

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
            .current_dir(dir.path())
            .env("ASTER_TOKEN", token)
            .arg("config.toml")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    async fn start_with(extra: impl FnOnce(&Path, &mut String)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let worktrees = dir.path().join("worktrees");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&worktrees).unwrap();
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        let mut config = format!(
            r#"listen="{addr}"
database="test.sqlite"
parallel=2
allow_project_registration=true
managed_project_access=true
[access.text]
read_files=true
write_files=true
git=true
git_write=true
worktrees_dir="{}"
shell="/bin/sh"
[agents.text]
program="/bin/sh"
args=["-c", "cat; printf done"]
protocol="text"
cwd="{}"
timeout_secs=5
"#,
            worktrees.display(),
            project.display()
        );
        extra(dir.path(), &mut config);
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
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
        timeout(Duration::from_secs(10), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("server did not become ready");
    }

    async fn wait(&self, session: &str, condition: impl Fn(&[Task]) -> bool) -> Vec<Task> {
        let host = self.host();
        timeout(Duration::from_secs(25), async {
            loop {
                if let Ok(Reply::History(items)) = host
                    .call(Call::History {
                        session: session.into(),
                    })
                    .await
                    && condition(&items)
                {
                    return items;
                }
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("task condition timed out")
    }
}

async fn register_project(host: &Host, id: &str, root: &Path) -> Reply {
    register_project_with(host, id, root, vec!["text".into()]).await
}

async fn register_project_with(host: &Host, id: &str, root: &Path, agents: Vec<String>) -> Reply {
    host.call(Call::RegisterProject {
        id: id.into(),
        title: id.into(),
        root: root.display().to_string(),
        agents,
    })
    .await
    .unwrap()
}

async fn create_session(host: &Host, project: &str) -> String {
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "project session".into(),
            agent: "text".into(),
            project: Some(project.into()),
        })
        .await
        .unwrap()
    else {
        panic!("expected session")
    };
    session.id
}

async fn save_config(
    host: &Host,
    project: &str,
    expected_updated: i64,
    config: ProjectFeatureConfig,
) -> (i64, ProjectFeatureConfig) {
    let Reply::ProjectFeatureConfig(info) = host
        .call(Call::Extension {
            action: Op::SaveProjectConfig {
                project: project.into(),
                expected_updated,
                config,
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected project config reply")
    };
    (info.updated, info.config)
}

fn workspace(session: &str, action: Action) -> Call {
    Call::Workspace {
        session: session.into(),
        action,
    }
}

#[tokio::test]
async fn project_extra_roots_allow_read_only_access_and_reject_writes_and_other_paths() {
    let server = Server::start_with(|_, _| {}).await;
    let host = server.host();
    let root = server.dir.path().join("north");
    let extra = server.dir.path().join("extra");
    let other = server.dir.path().join("other");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&extra).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(root.join("main.txt"), "main").unwrap();
    std::fs::write(extra.join("outside.txt"), "extra").unwrap();
    std::fs::write(other.join("secret.txt"), "secret").unwrap();
    register_project(&host, "north", &root).await;
    let session = create_session(&host, "north").await;

    let mut config = ProjectFeatureConfig::default();
    config.extra_roots = vec![extra.display().to_string()];
    let (updated, saved) = save_config(&host, "north", 0, config).await;
    assert!(updated > 0);
    assert_eq!(
        saved.extra_roots[0],
        extra.canonicalize().unwrap().to_string_lossy()
    );

    let extra_file = extra.join("outside.txt").display().to_string();
    let Reply::Text(text) = host
        .call(workspace(&session, Action::Read { path: extra_file }))
        .await
        .unwrap()
    else {
        panic!("expected extra root text")
    };
    assert_eq!(text, "extra");
    let Reply::Text(text) = host
        .call(workspace(
            &session,
            Action::Read {
                path: "../extra/outside.txt".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!("expected relative extra root text")
    };
    assert_eq!(text, "extra");
    let Reply::Files(items) = host
        .call(workspace(
            &session,
            Action::List {
                path: extra.display().to_string(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!("expected extra root listing")
    };
    assert!(items.iter().any(|item| item.name == "outside.txt"));

    assert!(
        host.call(workspace(
            &session,
            Action::Write {
                path: format!("{}/outside.txt", extra.display()),
                content: "changed".into(),
                expected: "extra".into(),
            },
        ))
        .await
        .is_err()
    );
    assert!(
        host.call(workspace(
            &session,
            Action::CreateFile {
                path: "../extra/created.txt".into(),
                content: "changed".into(),
            },
        ))
        .await
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(extra.join("outside.txt")).unwrap(),
        "extra"
    );
    assert!(!extra.join("created.txt").exists());
    assert!(
        host.call(workspace(
            &session,
            Action::Read {
                path: other.join("secret.txt").display().to_string(),
            },
        ))
        .await
        .is_err()
    );
    let Reply::Text(text) = host
        .call(workspace(
            &session,
            Action::Read {
                path: "main.txt".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!("expected main root text")
    };
    assert_eq!(text, "main");
    assert!(
        host.call(workspace(
            &session,
            Action::Write {
                path: "main.txt".into(),
                content: "main changed".into(),
                expected: "main".into(),
            },
        ))
        .await
        .is_ok()
    );

    let (_, _) = save_config(&host, "north", updated, ProjectFeatureConfig::default()).await;
    assert!(
        host.call(workspace(
            &session,
            Action::Read {
                path: extra.join("outside.txt").display().to_string(),
            },
        ))
        .await
        .is_err()
    );
}

fn acp_gateway_config(dir: &Path, config: &mut String) {
    std::fs::write(dir.join("acp_gateway.py"), ACP_GATEWAY).unwrap();
    std::fs::write(dir.join("mcp.py"), MCP_PEER).unwrap();
    let project = dir.join("project");
    config.push_str(&format!(
        r#"
[agents.acp_gw]
program="/usr/bin/python3"
args=["{}","http"]
protocol="acp"
cwd="{}"
timeout_secs=30
resume=true
env={{ACP_GATEWAY_LOG="{}"}}
[access.acp_gw]
read_files=true
[mcp.alpha]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
[mcp.beta]
program="/usr/bin/python3"
args=["mcp.py"]
cwd="{}"
"#,
        dir.join("acp_gateway.py").display(),
        project.display(),
        dir.join("acp.log").display(),
        dir.display(),
        dir.display()
    ));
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
    timeout(Duration::from_secs(25), async {
        loop {
            let entries = read_log(path);
            if condition(&entries) {
                return entries;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("log condition timed out")
}

async fn run_acp_steps(
    server: &Server,
    session: &str,
    steps: serde_json::Value,
) -> Vec<serde_json::Value> {
    let log = server.dir.path().join("acp.log");
    let prior = read_log(&log)
        .iter()
        .filter(|entry| entry["event"] == "mcp")
        .count();
    let count = steps.as_array().map_or(0, Vec::len);
    let host = server.host();
    let task = Uuid::new_v4().to_string();
    host.call(Call::Submit {
        session: session.into(),
        id: task.clone(),
        prompt: json!({"steps": steps}).to_string(),
    })
    .await
    .unwrap();
    let entries = wait_log(&log, |entries| {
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
    let items = server
        .wait(session, |items| {
            items
                .iter()
                .any(|item| item.id == task && item.state == "completed")
        })
        .await;
    assert!(
        items
            .iter()
            .any(|item| item.id == task && item.state == "completed")
    );
    responses
}

#[tokio::test]
async fn project_mcp_restriction_filters_gateway_tools_and_denies_other_servers() {
    let server = Server::start_with(acp_gateway_config).await;
    let host = server.host();
    let root = server.dir.path().join("north");
    std::fs::create_dir(&root).unwrap();
    register_project_with(&host, "north", &root, vec!["text".into(), "acp_gw".into()]).await;
    let mut config = ProjectFeatureConfig::default();
    config.mcp_restricted = true;
    config.mcp_servers = vec!["alpha".into()];
    let (updated, _) = save_config(&host, "north", 0, config).await;
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "restricted mcp".into(),
            agent: "acp_gw".into(),
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!("expected session")
    };
    let responses = run_acp_steps(
        &server,
        &session.id,
        json!([
            {"method": "tools/list"},
            {"method": "tools/call", "name": "mcp__beta__echo", "arguments": {"message": "blocked"}}
        ]),
    )
    .await;
    let tools = responses[0]["response"]["body"]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(tools.contains(&"mcp__alpha__echo".to_owned()), "{tools:?}");
    assert!(!tools.contains(&"mcp__beta__echo".to_owned()), "{tools:?}");
    let error = responses[1]["response"]["body"]["error"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(error.contains("该项目未授权此 MCP 服务"), "{error}");

    let mut open = ProjectFeatureConfig::default();
    open.mcp_restricted = false;
    save_config(&host, "north", updated, open).await;
    let responses = run_acp_steps(&server, &session.id, json!([{"method": "tools/list"}])).await;
    let tools = responses[0]["response"]["body"]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(tools.contains(&"mcp__beta__echo".to_owned()), "{tools:?}");
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_output(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_repo(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.name", "Aster Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(root.join("notes.txt"), "notes").unwrap();
    git(root, &["add", "notes.txt"]);
    git(root, &["commit", "-q", "-m", "fixture"]);
}

async fn worktree_options(host: &Host, project: &str) -> Vec<WorktreeOption> {
    let Reply::WorktreeOptions { items, .. } = host
        .call(Call::WorktreeOptions {
            agent: "text".into(),
            project: Some(project.into()),
        })
        .await
        .unwrap()
    else {
        panic!("expected worktree options")
    };
    items
}

#[tokio::test]
async fn worktree_template_names_branch_copies_files_and_runs_init_when_configured() {
    let server = Server::start_with(|_, _| {}).await;
    let host = server.host();
    let north = server.dir.path().join("north");
    let south = server.dir.path().join("south");
    init_repo(&north);
    init_repo(&south);
    let south_worktree = server.dir.path().join("worktrees/south-review");
    git(
        &south,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "south-review",
            south_worktree.to_str().unwrap(),
            "HEAD",
        ],
    );
    register_project(&host, "north", &north).await;
    register_project(&host, "south", &south).await;

    let mut config = ProjectFeatureConfig::default();
    config.worktree.branch_template = "kettu/{type}-{slug}".into();
    config.worktree.copy_files = vec!["notes.txt".into()];
    config.worktree.init_command = "printf ok > init-marker.txt".into();
    config.worktree.wait_init = true;
    let (updated, _) = save_config(&host, "north", 0, config).await;

    let Reply::Session(session) = host
        .call(Call::CreateInWorktree {
            title: "Fix checkout".into(),
            agent: "text".into(),
            project: Some("north".into()),
            worktree: "template".into(),
        })
        .await
        .unwrap()
    else {
        panic!("expected worktree session")
    };
    assert_eq!(session.project.as_deref(), Some("north"));
    let branches = git_output(&north, &["branch", "--list"]);
    assert!(branches.contains("kettu/fix-fix-checkout"), "{branches}");
    let options = worktree_options(&host, "north").await;
    let created = options
        .iter()
        .find(|option| option.branch.as_deref() == Some("kettu/fix-fix-checkout"))
        .expect("templated worktree option");
    let checkout = server.dir.path().join("worktrees").join(&created.name);
    assert_eq!(
        std::fs::read_to_string(checkout.join("notes.txt")).unwrap(),
        "notes"
    );
    assert_eq!(
        std::fs::read_to_string(checkout.join("init-marker.txt")).unwrap(),
        "ok"
    );

    let mut failing = ProjectFeatureConfig::default();
    failing.worktree.branch_template = "kettu/{type}-{slug}".into();
    failing.worktree.init_command = "exit 7".into();
    failing.worktree.wait_init = true;
    let (updated, _) = save_config(&host, "north", updated, failing).await;
    let before = host.call(Call::Sessions).await.unwrap();
    let Reply::Sessions(before) = before else {
        panic!("expected sessions")
    };
    assert!(
        host.call(Call::CreateInWorktree {
            title: "Broken init".into(),
            agent: "text".into(),
            project: Some("north".into()),
            worktree: "template".into(),
        })
        .await
        .is_err()
    );
    let Reply::Sessions(after) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert_eq!(before.len(), after.len());
    assert!(!after.iter().any(|item| item.title == "Broken init"));

    let south_options = worktree_options(&host, "south").await;
    let choice = south_options
        .iter()
        .find(|option| option.name == "south-review")
        .unwrap();
    let Reply::Session(legacy) = host
        .call(Call::CreateInWorktree {
            title: "Review south".into(),
            agent: "text".into(),
            project: Some("south".into()),
            worktree: choice.id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected legacy worktree session")
    };
    assert_eq!(legacy.worktree.as_deref(), Some("south-review"));
    assert_eq!(
        git_output(&south, &["branch", "--list"]).lines().count(),
        2,
        "unconfigured project keeps default branch behavior"
    );
    let _ = updated;
}
