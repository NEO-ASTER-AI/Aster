use super::*;
use aster_protocol::{
    ArtifactAction as Doc, FlowAction as Flow, FlowRun, Format, Node, ParallelBranch, RunStep,
    RunTarget, Step, Workflow,
};
use std::path::{Path, PathBuf};

const AGENT_SCRIPT: &str = r#"import os
import sys
import time

args = sys.argv[1:]
mode = args[0]


def consume_prompt():
    sys.stdin.read()


def log_run(path):
    if path != "-":
        with open(path, "a", encoding="utf-8") as file:
            file.write("run\n")


def wait_for_file(path):
    deadline = time.time() + 20
    while not os.path.exists(path):
        if time.time() > deadline:
            sys.exit(3)
        time.sleep(0.01)


if mode == "print":
    consume_prompt()
    path, output = args[1], args[2]
    log_run(path)
    sys.stdout.write(output)
elif mode == "gate":
    consume_prompt()
    release, path, output = args[1], args[2], args[3]
    wait_for_file(release)
    log_run(path)
    sys.stdout.write(output)
elif mode == "fail_once":
    consume_prompt()
    once, release, path, failed, succeeded = args[1], args[2], args[3], args[4], args[5]
    if not os.path.exists(once):
        open(once, "w", encoding="utf-8").close()
        log_run(path)
        sys.stdout.write(failed)
        sys.exit(1)
    if release != "-":
        wait_for_file(release)
    log_run(path)
    sys.stdout.write(succeeded)
elif mode == "counter":
    consume_prompt()
    counter, prefix = args[1], args[2]
    count = 0
    if os.path.exists(counter):
        with open(counter, "r", encoding="utf-8") as file:
            count = int(file.read().strip() or "0")
    count += 1
    with open(counter, "w", encoding="utf-8") as file:
        file.write(str(count))
    sys.stdout.write(f"{prefix}{count}")
else:
    sys.exit(2)
"#;

#[derive(Debug, Clone)]
struct BranchView {
    index: usize,
    agent: String,
    session: String,
    state: String,
    worktree: Option<String>,
    reused: bool,
}

fn write_agent_script(dir: &Path) -> PathBuf {
    let script = dir.join("workflow_agent.py");
    std::fs::write(&script, AGENT_SCRIPT).unwrap();
    script
}

fn add_agent(
    source: &mut String,
    dir: &Path,
    script: &Path,
    name: &str,
    args: &[&str],
    read: bool,
) {
    let mut all = vec![script.display().to_string()];
    all.extend(args.iter().map(|arg| (*arg).to_string()));
    let args = all
        .iter()
        .map(|arg| serde_json::to_string(arg).unwrap())
        .collect::<Vec<_>>()
        .join(", ");
    source.push_str(&format!(
        r#"
[agents.{name}]
program="/usr/bin/python3"
args=[{args}]
protocol="text"
cwd="{}"
timeout_secs=20
"#,
        dir.join("project").display()
    ));
    if read {
        source.push_str(&format!(
            r#"
[access.{name}]
read_files=true
write_files=true
"#
        ));
    }
}

fn node(key: &str, next: Option<&str>, step: Step) -> Node {
    Node {
        key: key.into(),
        next: next.map(str::to_owned),
        step,
    }
}

fn branch(agent: &str, prompt: &str) -> ParallelBranch {
    ParallelBranch {
        agent: agent.into(),
        prompt: prompt.into(),
        worktree_session: None,
    }
}

fn flow(action: Flow) -> Call {
    Call::Workflow { action }
}

async fn save_flow(host: &Host, workflow: Workflow) -> Workflow {
    let Reply::Workflow(saved) = host.call(flow(Flow::Save { workflow })).await.unwrap() else {
        panic!("expected saved workflow")
    };
    saved
}

async fn start_flow(host: &Host, workflow: &Workflow, session: &str, input: &str) -> String {
    let run = Uuid::new_v4().to_string();
    host.call(flow(Flow::Start {
        id: workflow.id.clone(),
        session: session.into(),
        input: input.into(),
        request_id: run.clone(),
    }))
    .await
    .unwrap();
    run
}

async fn inspect(host: &Host, run: &str) -> (FlowRun, Vec<RunStep>) {
    let Reply::RunDetail { run, steps } = host
        .call(flow(Flow::Inspect { run: run.into() }))
        .await
        .unwrap()
    else {
        panic!("expected run detail")
    };
    (run, steps)
}

async fn wait_for<T>(
    host: &Host,
    run: &str,
    what: &str,
    mut ready: impl FnMut(&FlowRun, &[RunStep]) -> Option<T>,
) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let (current, steps) = inspect(host, run).await;
        if let Some(value) = ready(&current, &steps) {
            return value;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for {what}; run: {current:?}; steps: {steps:?}");
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_state(host: &Host, run: &str, state: &str) -> FlowRun {
    wait_for(host, run, state, |current, _| {
        (current.state == state).then(|| current.clone())
    })
    .await
}

fn branch_views(steps: &[RunStep]) -> Vec<BranchView> {
    steps
        .iter()
        .filter_map(|step| match &step.target {
            Some(RunTarget::Branch {
                index,
                agent,
                session,
                worktree,
                reused,
            }) => Some(BranchView {
                index: *index,
                agent: agent.clone(),
                session: session.clone(),
                state: step.state.clone(),
                worktree: worktree.clone(),
                reused: *reused,
            }),
            _ => None,
        })
        .collect()
}

fn repeat_views(steps: &[RunStep]) -> Vec<(String, u8, u8, String)> {
    steps
        .iter()
        .filter_map(|step| match &step.target {
            Some(RunTarget::Repeat {
                round,
                rounds,
                target,
            }) => Some((step.state.clone(), *round, *rounds, target.clone())),
            _ => None,
        })
        .collect()
}

fn log_lines(path: &Path) -> usize {
    std::fs::read_to_string(path).unwrap().lines().count()
}

async fn artifact_content(host: &Host, session: &str) -> String {
    let Reply::Artifacts(items) = host
        .call(Call::Artifact {
            action: Doc::List {
                session: Some(session.into()),
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected artifacts")
    };
    assert_eq!(items.len(), 1, "{items:?}");
    let Reply::Revision(revision) = host
        .call(Call::Artifact {
            action: Doc::Read {
                id: items[0].id.clone(),
                version: None,
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected artifact revision")
    };
    revision.content
}

#[tokio::test]
async fn parallel_branches_merge_in_definition_order() {
    let server = Server::start_with(|dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "alpha",
            &["print", "-", "alpha output"],
            true,
        );
        add_agent(
            source,
            dir,
            &script,
            "beta",
            &["print", "-", "beta output"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Merge".into(),
        revision: 0,
        nodes: vec![
            node(
                "fan",
                Some("publish"),
                Step::Parallel {
                    branches: vec![branch("alpha", "first"), branch("beta", "second")],
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Merged".into(),
                    format: Format::Markdown,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow.clone()).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    let done = wait_state(&host, &run, "completed").await;
    let output = &done.output;
    let header_one = output
        .find("### 分支 1 · alpha")
        .unwrap_or_else(|| panic!("missing branch 1 header: {output}"));
    let content_one = output
        .find("alpha output")
        .expect("missing branch 1 output");
    let header_two = output
        .find("### 分支 2 · beta")
        .unwrap_or_else(|| panic!("missing branch 2 header: {output}"));
    let content_two = output.find("beta output").expect("missing branch 2 output");
    assert!(
        header_one < content_one && content_one < header_two && header_two < content_two,
        "{output}"
    );
    assert!(done.node.is_none(), "{done:?}");
    let (_, steps) = inspect(&host, &run).await;
    let last = steps.last().unwrap();
    assert_eq!(last.node, "publish");
    assert_eq!(last.state, "completed");
    assert!(matches!(
        &last.target,
        Some(RunTarget::Artifact { title }) if title == "Merged"
    ));
}

#[tokio::test]
async fn parallel_does_not_join_before_all_branches_finish() {
    let scratch = tempfile::tempdir().unwrap();
    let release = scratch.path().join("release");
    let release_arg = release.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "alpha",
            &["print", "-", "fast output"],
            true,
        );
        add_agent(
            source,
            dir,
            &script,
            "beta",
            &["gate", &release_arg, "-", "slow output"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Gate".into(),
        revision: 0,
        nodes: vec![
            node(
                "fan",
                Some("publish"),
                Step::Parallel {
                    branches: vec![branch("alpha", "first"), branch("beta", "second")],
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Gated".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    let (running, views) = wait_for(
        &host,
        &run,
        "branch 1 complete while branch 2 runs",
        |current, steps| {
            let views = branch_views(steps);
            views
                .iter()
                .any(|view| view.index == 1 && view.state == "completed")
                .then(|| (current.clone(), views))
        },
    )
    .await;
    assert_eq!(running.state, "running");
    assert_eq!(running.node.as_deref(), Some("fan"));
    assert!(running.task.is_some());
    assert!(
        views
            .iter()
            .any(|view| view.index == 2 && view.state == "running"),
        "{views:?}"
    );
    let (_, before_release) = inspect(&host, &run).await;
    assert!(
        before_release.iter().all(|step| step.node != "publish"),
        "{before_release:?}"
    );
    std::fs::write(&release, "go").unwrap();
    let done = wait_state(&host, &run, "completed").await;
    assert!(done.output.contains("fast output"), "{}", done.output);
    assert!(done.output.contains("slow output"), "{}", done.output);
    let (_, steps) = inspect(&host, &run).await;
    assert!(
        steps
            .iter()
            .any(|step| step.node == "publish" && step.state == "completed")
    );
}

#[tokio::test]
async fn parallel_failure_retry_reuses_successful_branch_and_keeps_anchor() {
    let scratch = tempfile::tempdir().unwrap();
    let a_log = scratch.path().join("alpha.log");
    let b_log = scratch.path().join("beta.log");
    let once = scratch.path().join("beta.once");
    let release = scratch.path().join("release");
    let a_log_arg = a_log.to_string_lossy().into_owned();
    let b_log_arg = b_log.to_string_lossy().into_owned();
    let once_arg = once.to_string_lossy().into_owned();
    let release_arg = release.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "alpha",
            &["print", &a_log_arg, "alpha ok"],
            true,
        );
        add_agent(
            source,
            dir,
            &script,
            "beta",
            &[
                "fail_once",
                &once_arg,
                &release_arg,
                &b_log_arg,
                "beta failed",
                "beta ok",
            ],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Retry".into(),
        revision: 0,
        nodes: vec![
            node(
                "fan",
                Some("publish"),
                Step::Parallel {
                    branches: vec![branch("alpha", "first"), branch("beta", "second")],
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Final".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    let (failed, failed_steps) = wait_for(&host, &run, "failed", |current, steps| {
        (current.state == "failed").then(|| (current.clone(), steps.to_vec()))
    })
    .await;
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|error| error.contains("beta")),
        "{failed:?}"
    );
    let failed_row = failed_steps.last().unwrap();
    assert_eq!(failed_row.node, "fan");
    assert_eq!(failed_row.state, "failed");
    let failed_seq = failed_row.seq;
    let views = branch_views(&failed_steps);
    assert_eq!(views.len(), 2, "{views:?}");
    assert_eq!(
        (
            views[0].index,
            views[0].agent.as_str(),
            views[0].state.as_str(),
            views[0].reused
        ),
        (1, "alpha", "completed", false)
    );
    assert_eq!(
        (
            views[1].index,
            views[1].agent.as_str(),
            views[1].state.as_str(),
            views[1].reused
        ),
        (2, "beta", "failed", false)
    );
    let anchor = failed.task.clone().expect("missing anchor task");
    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session.title == "Retry · fan · 分支 1")
            .count(),
        1
    );
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session.title == "Retry · fan · 分支 2")
            .count(),
        1
    );

    for wrong in [failed_seq - 1, failed_seq + 1, failed_seq + 10] {
        assert!(
            host.call(flow(Flow::Retry {
                run: run.clone(),
                failed_step: wrong,
            }))
            .await
            .is_err(),
            "wrong failed step {wrong}"
        );
    }
    let (still_failed, still_steps) = inspect(&host, &run).await;
    assert_eq!(still_failed.state, "failed");
    assert_eq!(still_steps.len(), failed_steps.len());

    let Reply::Run(retried) = host
        .call(flow(Flow::Retry {
            run: run.clone(),
            failed_step: failed_seq,
        }))
        .await
        .unwrap()
    else {
        panic!("expected retried run")
    };
    assert_eq!(retried.state, "ready");
    assert_eq!(retried.task.as_deref(), Some(anchor.as_str()));
    assert!(retried.error.is_none());

    let running = wait_for(&host, &run, "retry running", |current, steps| {
        if current.state != "running" {
            return None;
        }
        let views = branch_views(steps);
        let old_failure = views
            .iter()
            .any(|view| view.agent == "beta" && view.state == "failed");
        let rerun = views
            .iter()
            .any(|view| view.agent == "beta" && view.state == "running" && !view.reused);
        (old_failure && rerun).then(|| current.clone())
    })
    .await;
    assert_eq!(running.task.as_deref(), Some(anchor.as_str()));

    std::fs::write(&release, "go").unwrap();
    let done = wait_state(&host, &run, "completed").await;
    assert!(done.output.contains("alpha ok"), "{}", done.output);
    assert!(done.output.contains("beta ok"), "{}", done.output);
    let (_, final_steps) = inspect(&host, &run).await;
    let views = branch_views(&final_steps);
    let alpha: Vec<_> = views.iter().filter(|view| view.agent == "alpha").collect();
    assert_eq!(alpha.len(), 2, "{views:?}");
    assert_eq!(
        (alpha[0].state.as_str(), alpha[0].reused),
        ("completed", false)
    );
    assert_eq!(
        (alpha[1].state.as_str(), alpha[1].reused),
        ("completed", true)
    );
    assert_eq!(alpha[0].session, alpha[1].session);
    let beta: Vec<_> = views.iter().filter(|view| view.agent == "beta").collect();
    assert_eq!(beta.len(), 2, "{views:?}");
    assert_eq!((beta[0].state.as_str(), beta[0].reused), ("failed", false));
    assert_eq!(
        (beta[1].state.as_str(), beta[1].reused),
        ("completed", false)
    );
    assert_ne!(beta[0].session, beta[1].session);

    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session.title == "Retry · fan · 分支 1")
            .count(),
        1
    );
    assert_eq!(
        sessions
            .iter()
            .filter(|session| session.title == "Retry · fan · 分支 2")
            .count(),
        2
    );
    assert_eq!(log_lines(&a_log), 1);
    assert_eq!(log_lines(&b_log), 2);
}

#[tokio::test]
async fn parallel_cancel_terminates_child_tasks() {
    let scratch = tempfile::tempdir().unwrap();
    let release_a = scratch.path().join("release-a");
    let release_b = scratch.path().join("release-b");
    let release_a_arg = release_a.to_string_lossy().into_owned();
    let release_b_arg = release_b.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "hold_a",
            &["gate", &release_a_arg, "-", "a"],
            true,
        );
        add_agent(
            source,
            dir,
            &script,
            "hold_b",
            &["gate", &release_b_arg, "-", "b"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Cancel".into(),
        revision: 0,
        nodes: vec![node(
            "fan",
            None,
            Step::Parallel {
                branches: vec![branch("hold_a", "first"), branch("hold_b", "second")],
            },
        )],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "hold").await;
    let running_views = wait_for(&host, &run, "both branches running", |current, steps| {
        if current.state != "running" {
            return None;
        }
        let views = branch_views(steps);
        (views.len() == 2 && views.iter().all(|view| view.state == "running")).then_some(views)
    })
    .await;
    let child_sessions: Vec<String> = running_views
        .iter()
        .map(|view| view.session.clone())
        .collect();
    let Reply::Run(cancelled) = host
        .call(flow(Flow::Cancel { run: run.clone() }))
        .await
        .unwrap()
    else {
        panic!("expected cancelled run")
    };
    assert_eq!(cancelled.state, "cancelled");
    let final_views = wait_for(&host, &run, "cancelled branches", |current, steps| {
        if current.state != "cancelled" {
            return None;
        }
        let views = branch_views(steps);
        (views.len() == 2
            && views
                .iter()
                .all(|view| !matches!(view.state.as_str(), "queued" | "running" | "cancelling")))
        .then_some(views)
    })
    .await;
    for view in &final_views {
        assert!(
            matches!(view.state.as_str(), "cancelled" | "interrupted"),
            "{view:?}"
        );
        assert!(child_sessions.contains(&view.session));
        let Reply::History(tasks) = host
            .call(Call::History {
                session: view.session.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected child history")
        };
        assert!(!tasks.is_empty());
        assert!(
            tasks
                .iter()
                .all(|task| matches!(task.state.as_str(), "cancelled" | "interrupted"))
        );
    }
}

#[tokio::test]
async fn parallel_default_branch_uses_isolated_private_directory() {
    let server = Server::start_with(|dir, source| {
        let script = write_agent_script(dir);
        std::fs::write(dir.join("project/marker.txt"), "project marker").unwrap();
        add_agent(
            source,
            dir,
            &script,
            "iso_a",
            &["print", "-", "isolated a"],
            true,
        );
        add_agent(
            source,
            dir,
            &script,
            "iso_b",
            &["print", "-", "isolated b"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Isolated".into(),
        revision: 0,
        nodes: vec![
            node(
                "fan",
                Some("publish"),
                Step::Parallel {
                    branches: vec![branch("iso_a", "first"), branch("iso_b", "second")],
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Isolated".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    wait_state(&host, &run, "completed").await;
    let (_, steps) = inspect(&host, &run).await;
    let views = branch_views(&steps);
    assert_eq!(views.len(), 2, "{views:?}");
    assert!(
        views.iter().all(|view| view.worktree.is_none()),
        "isolated branches must not report a Git worktree: {views:?}"
    );

    let Reply::Text(parent_marker) = host
        .call(Call::Workspace {
            session: session.clone(),
            action: Action::Read {
                path: "marker.txt".into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected parent marker")
    };
    assert_eq!(parent_marker, "project marker");

    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    let mut children: Vec<_> = sessions
        .into_iter()
        .filter(|item| item.title.starts_with("Isolated · fan · 分支 "))
        .collect();
    children.sort_by(|left, right| left.title.cmp(&right.title));
    assert_eq!(children.len(), 2, "{children:?}");
    for child in &children {
        let worktree = child
            .worktree
            .as_deref()
            .unwrap_or_else(|| panic!("missing isolated checkout: {child:?}"));
        assert!(worktree.starts_with("并行目录 · "), "{worktree}");
        let Reply::Files(entries) = host
            .call(Call::Workspace {
                session: child.id.clone(),
                action: Action::List { path: ".".into() },
            })
            .await
            .unwrap()
        else {
            panic!("expected child listing")
        };
        assert!(entries.is_empty(), "{entries:?}");
        assert!(
            host.call(Call::Workspace {
                session: child.id.clone(),
                action: Action::Read {
                    path: "marker.txt".into(),
                },
            })
            .await
            .is_err()
        );
    }
    let base = server.dir.path().join("runtime.sqlite.workflows");
    let lanes = std::fs::read_dir(&base)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .count();
    assert_eq!(lanes, 2);
}

#[tokio::test]
async fn workflow_directory_creates_private_0700_directory_and_rejects_non_uuid_lanes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = aster_storage::Store::open(&dir.path().join("runtime.sqlite")).unwrap();
    let lane = Uuid::new_v4().to_string();
    let path = store.workflow_directory(lane.clone()).await.unwrap();
    assert_eq!(
        path.file_name().and_then(|name| name.to_str()),
        Some(lane.as_str())
    );
    assert!(path.is_dir());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode & 0o077, 0, "mode {mode:o}");
    let base = path.parent().unwrap();
    let base_mode = std::fs::metadata(base).unwrap().permissions().mode() & 0o777;
    assert_eq!(base_mode & 0o077, 0, "base mode {base_mode:o}");
    assert_eq!(store.workflow_directory(lane.clone()).await.unwrap(), path);
    for invalid in [
        "not-a-uuid".to_string(),
        String::new(),
        Uuid::new_v4().to_string().to_uppercase(),
        "../escape".to_string(),
    ] {
        assert!(
            store.workflow_directory(invalid.clone()).await.is_err(),
            "lane {invalid:?}"
        );
    }
}

#[tokio::test]
async fn repeat_runs_target_exactly_and_reports_round_targets() {
    let scratch = tempfile::tempdir().unwrap();
    let counter = scratch.path().join("work.count");
    let counter_arg = counter.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "work",
            &["counter", &counter_arg, "step-"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Repeat".into(),
        revision: 0,
        nodes: vec![
            node(
                "work",
                Some("loop"),
                Step::Agent {
                    agent: "work".into(),
                    prompt: "run".into(),
                },
            ),
            node(
                "loop",
                Some("publish"),
                Step::Repeat {
                    target: "work".into(),
                    rounds: 2,
                    until: None,
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Final".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    let done = wait_state(&host, &run, "completed").await;
    assert_eq!(std::fs::read_to_string(&counter).unwrap(), "2");
    assert_eq!(done.output, "step-2");
    let (_, steps) = inspect(&host, &run).await;
    assert_eq!(
        repeat_views(&steps),
        vec![
            ("repeated".into(), 1, 2, "work".into()),
            ("completed".into(), 2, 2, "work".into()),
        ]
    );
    assert_eq!(artifact_content(&host, &session).await, "step-2");
}

#[tokio::test]
async fn repeat_until_first_round_exits_without_jumping_back() {
    let scratch = tempfile::tempdir().unwrap();
    let counter = scratch.path().join("until-first.count");
    let counter_arg = counter.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "work",
            &["counter", &counter_arg, "STOP-"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "UntilFirst".into(),
        revision: 0,
        nodes: vec![
            node(
                "work",
                Some("loop"),
                Step::Agent {
                    agent: "work".into(),
                    prompt: "run".into(),
                },
            ),
            node(
                "loop",
                Some("publish"),
                Step::Repeat {
                    target: "work".into(),
                    rounds: 5,
                    until: Some("STOP".into()),
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Final".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    wait_state(&host, &run, "completed").await;
    assert_eq!(std::fs::read_to_string(&counter).unwrap(), "1");
    let (_, steps) = inspect(&host, &run).await;
    assert_eq!(
        repeat_views(&steps),
        vec![("completed".into(), 1, 5, "work".into())]
    );
    assert_eq!(artifact_content(&host, &session).await, "STOP-1");
}

#[tokio::test]
async fn repeat_until_second_round_jumps_back_once() {
    let scratch = tempfile::tempdir().unwrap();
    let counter = scratch.path().join("until-second.count");
    let counter_arg = counter.to_string_lossy().into_owned();
    let server = Server::start_with(move |dir, source| {
        let script = write_agent_script(dir);
        add_agent(
            source,
            dir,
            &script,
            "work",
            &["counter", &counter_arg, "round-"],
            true,
        );
    })
    .await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "UntilSecond".into(),
        revision: 0,
        nodes: vec![
            node(
                "work",
                Some("loop"),
                Step::Agent {
                    agent: "work".into(),
                    prompt: "run".into(),
                },
            ),
            node(
                "loop",
                Some("publish"),
                Step::Repeat {
                    target: "work".into(),
                    rounds: 5,
                    until: Some("round-2".into()),
                },
            ),
            node(
                "publish",
                None,
                Step::Artifact {
                    title: "Final".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;
    wait_state(&host, &run, "completed").await;
    assert_eq!(std::fs::read_to_string(&counter).unwrap(), "2");
    let (_, steps) = inspect(&host, &run).await;
    assert_eq!(
        repeat_views(&steps),
        vec![
            ("repeated".into(), 1, 5, "work".into()),
            ("completed".into(), 2, 5, "work".into()),
        ]
    );
    assert_eq!(artifact_content(&host, &session).await, "round-2");
}

#[tokio::test]
async fn loop_question_revisit_requires_current_answer_step() {
    let server = Server::start().await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "AskAgain".into(),
        revision: 0,
        nodes: vec![
            node(
                "ask",
                Some("loop"),
                Step::Question {
                    question: "Again?".into(),
                },
            ),
            node(
                "loop",
                None,
                Step::Repeat {
                    target: "ask".into(),
                    rounds: 2,
                    until: None,
                },
            ),
        ],
    };
    let saved = save_flow(&host, workflow).await;
    let run = start_flow(&host, &saved, &session, "go").await;

    let (first, first_steps) = wait_for(&host, &run, "first question", |current, steps| {
        (current.state == "question").then(|| (current.clone(), steps.to_vec()))
    })
    .await;
    assert_eq!(first.node.as_deref(), Some("ask"));
    assert_eq!(first.question.as_deref(), Some("Again?"));
    assert_eq!(first.question_step, None);
    assert!(
        first_steps
            .iter()
            .any(|step| step.node == "ask" && step.state == "question")
    );
    let Reply::Run(answered) = host
        .call(flow(Flow::Answer {
            run: run.clone(),
            node: "ask".into(),
            text: "first".into(),
        }))
        .await
        .unwrap()
    else {
        panic!("expected run after first answer")
    };
    assert_eq!(answered.state, "ready");

    let (second, second_steps) = wait_for(&host, &run, "second question", |current, steps| {
        if current.state == "question" && current.question_step.is_some() {
            Some((current.clone(), steps.to_vec()))
        } else {
            None
        }
    })
    .await;
    assert_eq!(second.node.as_deref(), Some("ask"));
    let question_steps: Vec<_> = second_steps
        .iter()
        .filter(|step| step.node == "ask" && step.state == "question")
        .collect();
    assert_eq!(question_steps.len(), 2, "{second_steps:?}");
    let old_seq = question_steps[0].seq;
    let current_seq = second.question_step.unwrap();
    assert_eq!(question_steps[1].seq, current_seq);
    assert!(old_seq < current_seq);

    assert!(
        host.call(flow(Flow::Answer {
            run: run.clone(),
            node: "ask".into(),
            text: "legacy".into(),
        }))
        .await
        .is_err()
    );
    assert!(
        host.call(flow(Flow::AnswerStep {
            run: run.clone(),
            node: "ask".into(),
            step: old_seq,
            text: "stale".into(),
        }))
        .await
        .is_err()
    );

    let Reply::Run(after_answer) = host
        .call(flow(Flow::AnswerStep {
            run: run.clone(),
            node: "ask".into(),
            step: current_seq,
            text: "second".into(),
        }))
        .await
        .unwrap()
    else {
        panic!("expected current answer step to advance")
    };
    assert_eq!(after_answer.state, "ready");
    assert_eq!(after_answer.node.as_deref(), Some("loop"));
    assert_eq!(after_answer.output, "second");
    assert_eq!(after_answer.question_step, None);

    assert!(
        host.call(flow(Flow::AnswerStep {
            run: run.clone(),
            node: "ask".into(),
            step: current_seq,
            text: "duplicate".into(),
        }))
        .await
        .is_err()
    );
    let done = wait_state(&host, &run, "completed").await;
    assert_eq!(done.output, "second");
    let (_, final_steps) = inspect(&host, &run).await;
    assert_eq!(
        final_steps
            .iter()
            .filter(|step| step.node == "ask" && step.state == "answered")
            .count(),
        2,
        "{final_steps:?}"
    );
}
