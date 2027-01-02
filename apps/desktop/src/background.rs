use super::{
    View,
    content::{Document, review},
    terminal::{Frame, Grid, Replay, latest_change},
    thread::usage::TurnUsage,
    workspace::{GitQuery, Preview, Target},
};
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, Reply, WorkspaceAction as Op};
use aster_runtime::managed_harness::{Choice, Control, Offer, Phase};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Bitmap, Waker};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

pub enum Action {
    Inspect(Box<super::inspector::Request>),
    SearchMessages(super::thread::palette::Request),
    Collect(String, super::composer::Source),
    Discover {
        agent: String,
        limits: bool,
    },
    SaveAttachment(Call, PathBuf, String),
    Export(PathBuf, Vec<u8>),
    Select(String),
    Attach {
        target: Target,
        id: String,
    },
    DetachProjectTerminal,
    Refresh,
    Rescan,
    HarnessCheck(String),
    HarnessInstall {
        id: String,
        offer: Offer,
    },
    HarnessChoose {
        id: String,
        path: PathBuf,
    },
    HarnessApply {
        id: String,
        choice: Choice,
    },
    HarnessCancel(String),
    Run(Call),
    TurnPreview {
        request: uuid::Uuid,
        session: String,
        task: String,
        direction: aster_protocol::FileChangeDirection,
    },
    /// Studio comparison read tagged with a monotonic request id for reply/failure correlation.
    RunComparison(u64, Call),
    ArchiveBatch(Vec<(String, String)>),
    CancelBatch(Vec<(String, String)>),
    ArchivePickedBatch(Vec<String>),
    Inbox(Box<super::inbox::Request>),
    Upload {
        target: Target,
        directory: String,
        source: PathBuf,
    },
    Download {
        target: Target,
        path: String,
        destination: PathBuf,
    },
}
pub enum Update {
    Inspect(Box<super::inspector::Response>),
    Studio(Box<super::studio::Message>),
    StudioComparisonFailed(u64),
    StudioChanged,
    DevTools(aster_protocol::DevToolAction, Result<Reply, String>),
    Repo(aster_protocol::RepoAction, Result<Reply, String>),
    UsageChanged,
    Usage(Option<String>, Vec<aster_protocol::Usage>),
    Snapshot(Box<View>),
    BotList(Vec<aster_protocol::BotSummary>),
    Workspace(String, Op, Reply),
    TurnPreview(uuid::Uuid, Result<aster_protocol::TurnFiles, String>),
    FileChanges(
        String,
        Option<String>,
        Result<Vec<aster_protocol::FileChange>, String>,
    ),
    Preview(String, String, Preview),
    Git(GitQuery, Result<String, String>),
    Screen(Frame),
    TerminalUnavailable(String),
    Files(String, Vec<super::composer::File>),
    Memory(super::composer::MemoryTarget, Reply),
    MemoryError(super::composer::MemoryTarget, String),
    Sent(Box<aster_protocol::Task>),
    Instruction(String, String),
    Selected,
    Created(String),
    CreateFailed,
    RegistrationFailed(String),
    Reopened(String, aster_protocol::Project),
    ProjectAccess(String, bool, Option<aster_protocol::ProjectAccess>),
    ProjectUpdated(
        String,
        Option<(aster_protocol::Project, aster_protocol::ProjectLocation)>,
    ),
    ProjectRemoved(String, bool),
    ProjectWorktrees(String, String, Option<Vec<aster_protocol::WorktreeOption>>),
    ProjectWorktreeCreated(String, bool),
    Summary(super::metrics::Summary),
    Discovery(String, super::composer::Discovery),
    Search {
        query: String,
        project: Option<String>,
        hits: Vec<aster_protocol::Hit>,
    },
    Data(Reply),
    Inbox(Box<super::inbox::Message>),
    InboxAck,
    InboxFailed(String),
    AcpFailed(String),
    HarnessChecked(String, Result<Offer, String>),
    HarnessChoice(String, Result<Choice, String>),
    HarnessProgress(String, Phase),
    HarnessFinished(String, Result<(), String>),
    Success(String),
    Error(String),
    Offline(String),
}
#[derive(Clone)]
struct Out {
    sender: mpsc::Sender<Update>,
    waker: Waker,
}
impl Out {
    async fn send(&self, message: Update) -> bool {
        if self.sender.send(message).await.is_err() {
            return false;
        }
        self.waker.wake();
        true
    }
}

#[derive(Clone)]
struct HarnessTicket {
    control: Arc<Control>,
    running: Arc<AtomicBool>,
}

struct HarnessActive {
    id: String,
    ticket: HarnessTicket,
}

#[derive(Default)]
struct HarnessSlot {
    active: Option<HarnessActive>,
}

#[derive(Debug, PartialEq, Eq)]
enum HarnessBeginError {
    Duplicate,
    Busy,
}

impl HarnessSlot {
    fn begin(&mut self, id: &str) -> Result<HarnessTicket, HarnessBeginError> {
        if let Some(active) = &self.active
            && active.ticket.running.load(Ordering::Acquire)
        {
            return Err(if active.id == id {
                HarnessBeginError::Duplicate
            } else {
                HarnessBeginError::Busy
            });
        }
        let ticket = HarnessTicket {
            control: Arc::new(Control::default()),
            running: Arc::new(AtomicBool::new(true)),
        };
        self.active = Some(HarnessActive {
            id: id.to_owned(),
            ticket: ticket.clone(),
        });
        Ok(ticket)
    }

    fn cancel(&self, id: &str) -> Option<(bool, Phase)> {
        let active = self
            .active
            .as_ref()
            .filter(|active| active.id == id && active.ticket.running.load(Ordering::Acquire))?;
        let cancelled = active.ticket.control.cancel();
        Some((cancelled, active.ticket.control.phase()))
    }
}

struct HarnessRunningGuard(Arc<AtomicBool>);

impl Drop for HarnessRunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn spawn_harness_job<T: Send + 'static>(
    id: String,
    ticket: HarnessTicket,
    output: Out,
    work: impl FnOnce(&Control) -> anyhow::Result<T> + Send + 'static,
    finish: fn(String, Result<T, String>) -> Update,
) {
    tokio::spawn(async move {
        let _running = HarnessRunningGuard(ticket.running);
        let control = ticket.control.clone();
        let mut job = tokio::task::spawn_blocking(move || work(&control));
        let mut reported = Phase::Checking;
        loop {
            tokio::select! {
                result = &mut job => {
                    let result = match result {
                        Ok(result) => result.map_err(|error| error.to_string()),
                        Err(_) => Err("Harness 后台任务异常终止。".into()),
                    };
                    // The blocking work has returned, including staging cleanup
                    // or rollback. Release before waking the UI so an immediate
                    // retry is not mistaken for a duplicate in-flight request.
                    drop(_running);
                    output.send(finish(id, result)).await;
                    break;
                }
                _ = tokio::time::sleep(Duration::from_millis(50)) => {
                    let phase = ticket.control.phase();
                    if phase != reported {
                        output.send(Update::HarnessProgress(id.clone(), phase)).await;
                        reported = phase;
                    }
                }
            }
        }
    });
}

/// ManagedHarnesses activates through a synchronous refresh callback so a
/// failed scan can restore the old pointer. This already runs on a blocking
/// thread; a separate runtime lets the existing async rescan update its DB
/// roots and publish the catalog without weakening that rollback boundary.
fn rescan_during_activation(agents: &aster_server::DesktopAgents) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| anyhow::anyhow!("无法启动 Harness 目录刷新：{error}"))?;
    runtime.block_on(agents.rescan())
}

pub fn start(
    host: Host,
    waker: Waker,
    initial: Option<String>,
    git: watch::Receiver<Option<GitQuery>>,
    local_agents: Option<aster_server::DesktopAgents>,
) -> (mpsc::Sender<Action>, mpsc::Receiver<Update>) {
    let (tx, rx) = mpsc::channel(24);
    let (sender, out) = mpsc::channel(8);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("desktop runtime");
        rt.block_on(async {
            let out = Out { sender, waker };
            tokio::spawn(watch_git(host.clone(), git, out.clone()));
            worker(host, rx, out, initial, local_agents).await;
        });
    });
    (tx, out)
}

async fn watch_git(host: Host, mut queries: watch::Receiver<Option<GitQuery>>, out: Out) {
    let mut target = None;
    let mut revision = None;
    let mut failed = false;
    loop {
        let query = queries.borrow_and_update().clone();
        if target != query {
            target = query.clone();
            revision = None;
            failed = false;
        }
        let Some(query) = query else {
            if queries.changed().await.is_err() {
                return;
            }
            continue;
        };
        let result = tokio::select! {
            biased;
            changed = queries.changed() => {
                if changed.is_err() {
                    return;
                }
                continue;
            }
            reply = host.call(query.call(revision.clone())) => reply,
        };
        let data = match result {
            Ok(Reply::GitSnapshot {
                revision: next,
                text,
            }) => Ok((next, text)),
            Ok(Reply::Text(text)) => {
                let next = aster_context::digest(text.as_bytes());
                let text = (revision.as_ref() != Some(&next)).then_some(text);
                Ok((next, text))
            }
            Ok(_) => Err("Server 返回了无效的 Git 数据。".into()),
            Err(error) => Err(super::connection::user_error(&error.to_string())),
        };
        match data {
            Ok((next, text)) => {
                revision = Some(next);
                failed = false;
                if let Some(text) = text
                    && !out.send(Update::Git(query, Ok(text))).await
                {
                    return;
                }
            }
            Err(error) => {
                revision = None;
                if !failed && !out.send(Update::Git(query, Err(error))).await {
                    return;
                }
                failed = true;
            }
        }
        // Leave the foreground action queue free during repository commands.
        tokio::select! {
            changed = queries.changed() => if changed.is_err() { return; },
            _ = tokio::time::sleep(Duration::from_secs(if failed { 9 } else { 3 })) => (),
        }
    }
}

const COMPARISON_READ_TIMEOUT: Duration = Duration::from_secs(30);

async fn run_host_call(host: &Host, call: Call, comparison: Option<u64>) -> anyhow::Result<Reply> {
    run_timed_call(host, call, comparison.map(|_| COMPARISON_READ_TIMEOUT)).await
}

async fn run_timed_call(
    host: &Host,
    call: Call,
    timeout: Option<Duration>,
) -> anyhow::Result<Reply> {
    if let Some(timeout) = timeout {
        tokio::time::timeout(timeout, host.call(call))
            .await
            .map_err(|_| anyhow::anyhow!("读取对比版本超时，请稍后重试。"))?
    } else {
        host.call(call).await
    }
}

fn comparison_failure_update(comparison: Option<u64>) -> Option<Update> {
    comparison.map(Update::StudioComparisonFailed)
}

#[derive(Clone)]
struct ProjectTerminalFeed {
    target: Target,
    id: String,
    ready: Instant,
}

enum TerminalFeed {
    Replay(Box<Replay>),
    Snapshot {
        id: String,
        captured: i64,
        changed: i64,
        ready: Instant,
    },
}

async fn worker(
    host: Host,
    mut actions: mpsc::Receiver<Action>,
    output: Out,
    mut selected: Option<String>,
    local_agents: Option<aster_server::DesktopAgents>,
) {
    let mut cursor = None;
    let mut terminal = None;
    let mut next_screen = None;
    let mut project_terminal: Option<ProjectTerminalFeed> = None;
    let mut next_project_screen: Option<
        std::pin::Pin<
            Box<
                dyn std::future::Future<Output = (String, anyhow::Result<Reply>)> + Send,
            >,
        >,
    > = None;
    let mut terminal_snapshots = false;
    let mut refresh = true;
    let mut failed = false;
    let mut pending = None;
    let mut next_summary = Instant::now();
    let mut next_bots_poll = Instant::now();
    let bot_poll_busy = Arc::new(AtomicBool::new(false));
    let mut turn_usage = None;
    let (summarize, mut requests) = mpsc::channel::<()>(1);
    let mut harness = HarnessSlot::default();
    let metrics_host = host.clone();
    let metrics_output = output.clone();
    tokio::spawn(async move {
        while requests.recv().await.is_some() {
            let summary = super::metrics::read(&metrics_host).await;
            if !metrics_output.send(Update::Summary(summary)).await {
                break;
            }
        }
    });
    loop {
        if refresh {
            match snapshot(
                &host,
                selected.as_deref(),
                turn_usage.as_ref().map(|(cursor, usage)| (*cursor, usage)),
            )
            .await
            {
                Ok(view) => {
                    cursor.get_or_insert(view.cursor);
                    let next = view.active.as_ref().map(|s| s.id.clone());
                    if next != selected || !view.access.terminal {
                        terminal = None;
                        next_screen = None;
                        project_terminal = None;
                        next_project_screen = None;
                    }
                    terminal_snapshots = view.access.terminal_snapshots;
                    if !(view.active.is_none()
                        && selected.as_deref() == Some(super::composer::NEW_SESSION))
                    {
                        selected = next;
                    }
                    turn_usage = view.turn_usage.clone().map(|usage| (view.cursor, usage));
                    if !output.send(Update::Snapshot(Box::new(view))).await {
                        break;
                    }
                    failed = false;
                    if Instant::now() >= next_summary {
                        next_summary = Instant::now() + Duration::from_secs(60);
                        let _ = summarize.try_send(());
                    }
                }
                Err(e) => {
                    failed = true;
                    if !output.send(Update::Offline(e.to_string())).await {
                        break;
                    }
                }
            }
            refresh = false;
        }
        if next_screen.is_none()
            && let Some(TerminalFeed::Snapshot {
                id,
                captured,
                changed,
                ready,
            }) = &terminal
            && captured < changed
            && let Some(session) = selected.clone()
        {
            let host = &host;
            let id = id.clone();
            let ready = *ready;
            next_screen = Some(Box::pin(async move {
                tokio::time::sleep_until(ready).await;
                host.call(Call::Workspace {
                    session,
                    action: Op::ObserveTerminal { id },
                })
                .await
            }));
        }
        if next_project_screen.is_none()
            && let Some(feed) = &project_terminal
            && Instant::now() >= feed.ready
        {
            let host = host.clone();
            let feed = feed.clone();
            let id = feed.id.clone();
            let key = feed.target.key();
            next_project_screen = Some(Box::pin(async move {
                let reply = host
                    .call(feed.target.call(Op::ObserveTerminal { id }))
                    .await;
                (key, reply)
            }));
        }
        // Keep the in-flight long poll when a UI action wins the select. Dropping
        // the future would tear down an HTTP/1 channel on every interaction.
        let poll = pending.get_or_insert_with(|| {
            let host = &host;
            let after = cursor.unwrap_or_default();
            Box::pin(async move {
                if failed {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    return Ok(Reply::Events(Vec::new()));
                }
                host.call(Call::Events {
                    session: None,
                    after,
                    wait_ms: 12000,
                })
                .await
            })
        });
        let action = tokio::select! {
            biased;
            item=actions.recv()=>match item{Some(action)=>action,None=>break},
            result = async {
                match &mut next_screen {
                    Some(request) => request.await,
                    None => std::future::pending().await,
                }
            } => {
                next_screen = None;
                if let Some(TerminalFeed::Snapshot { id, captured, ready, .. }) = &mut terminal {
                    match result {
                        Ok(reply) => {
                            if let Some((after, frame)) = Frame::from_snapshot(reply, id) {
                                *captured = after;
                                *ready = Instant::now() + Duration::from_millis(100);
                                if frame.closed {
                                    terminal = None;
                                }
                                if !output.send(Update::Screen(frame)).await { break; }
                            } else {
                                output.send(Update::TerminalUnavailable(id.clone())).await;
                                terminal = None;
                            }
                        }
                        Err(error) => {
                            let message = error.to_string();
                            if ["400 ", "401 ", "403 "].iter().any(|status| message.contains(status)) {
                                output.send(Update::TerminalUnavailable(id.clone())).await;
                                terminal = None;
                            } else {
                                *ready = Instant::now() + Duration::from_secs(2);
                            }
                        }
                    }
                }
                continue;
            },
            result = async {
                match &mut next_project_screen {
                    Some(request) => request.await,
                    None => std::future::pending().await,
                }
            } => {
                next_project_screen = None;
                if let Some(feed) = &mut project_terminal
                    && feed.target.key() == result.0
                {
                    match result.1 {
                        Ok(reply) => {
                            if let Some((_, frame)) = Frame::from_snapshot(reply, &feed.id) {
                                feed.ready = Instant::now() + Duration::from_millis(120);
                                let closed = frame.closed;
                                if closed {
                                    project_terminal = None;
                                }
                                if !output.send(Update::Screen(frame)).await { break; }
                            } else {
                                feed.ready = Instant::now() + Duration::from_secs(1);
                            }
                        }
                        Err(_) => {
                            feed.ready = Instant::now() + Duration::from_secs(2);
                        }
                    }
                }
                continue;
            },
            _ = tokio::time::sleep_until(next_bots_poll) => {
                next_bots_poll = Instant::now() + Duration::from_secs(5);
                if !failed && !bot_poll_busy.swap(true, Ordering::AcqRel) {
                    let bot_host = host.clone();
                    let bot_output = output.clone();
                    let busy = bot_poll_busy.clone();
                    tokio::spawn(async move {
                        if let Ok(Reply::Bots(items)) = bot_host
                            .call(Call::Bot {
                                action: aster_protocol::BotAction::List,
                            })
                            .await
                        {
                            bot_output.send(Update::BotList(items)).await;
                        }
                        busy.store(false, Ordering::Release);
                    });
                }
                continue;
            }
            result=poll=>{
                pending=None;
                match result{
                    Ok(Reply::Events(events))=>{
                        if let Some(last)=events.last(){
                            cursor=Some(last.seq);
                            match &mut terminal {
                                Some(TerminalFeed::Replay(screen)) => {
                                    if let Some(frame) = screen.consume(&events) {
                                        if frame.closed { terminal = None; }
                                        if !output.send(Update::Screen(frame)).await { break; }
                                    }
                                }
                                Some(TerminalFeed::Snapshot { id, changed, .. }) => {
                                    if let Some(seq) = latest_change(&events, id) {
                                        *changed = (*changed).max(seq);
                                    }
                                }
                                None => (),
                            }
                            if events.iter().any(|e|e.kind.starts_with("Workflow") || e.kind.starts_with("Artifact") || e.kind=="PermissionRequested" || e.kind=="ShareRevoked" || e.kind.starts_with("Routine") || e.kind.starts_with("Task")){
                                output.send(Update::StudioChanged).await;
                            }
                            if events.iter().any(|e| e.kind=="UsageUpdated") {
                                next_summary = Instant::now();
                                output.send(Update::UsageChanged).await;
                            }
                            refresh=events.iter().any(|e|e.kind!="TerminalOutput");
                            if refresh{tokio::time::sleep(Duration::from_millis(60)).await;}
                        }else{refresh=true}
                    }
                    _=>{failed=true;refresh=true;}
                }
                continue;
            }
        };
        match action {
            Action::TurnPreview {
                request,
                session,
                task,
                direction,
            } => {
                let host = host.clone();
                let output = output.clone();
                tokio::spawn(async move {
                    let call = Call::Workspace {
                        session,
                        action: Op::PreviewTurnFiles { task, direction },
                    };
                    let result = match tokio::time::timeout(
                        Duration::from_secs(20),
                        host.call(call),
                    )
                    .await
                    {
                        Ok(Ok(Reply::TurnFiles(preview))) => Ok(preview),
                        Err(_) => Err("核对文件超时，请检查主机连接后重试。".into()),
                        _ => Err(
                            "无法核对整轮文件。请先结束任务和审批，并检查项目权限及主机版本。"
                                .into(),
                        ),
                    };
                    output.send(Update::TurnPreview(request, result)).await;
                });
            }
            Action::SearchMessages(request) => {
                tokio::spawn(request.run(host.clone(), output.waker.clone()));
            }
            Action::Discover { agent, limits } => {
                let host = host.clone();
                let output = output.clone();
                tokio::spawn(async move {
                    let data = super::composer::Discovery::query(&host, &agent, limits).await;
                    output.send(Update::Discovery(agent, data)).await;
                });
            }
            Action::Export(path, body) => {
                let result = async {
                    use tokio::io::AsyncWriteExt;
                    let mut out = tokio::fs::File::create_new(path).await?;
                    out.write_all(&body).await?;
                    out.sync_all().await
                }
                .await;
                output
                    .send(match result {
                        Ok(()) => Update::Success("已导出到本地文件".into()),
                        Err(error) => Update::Error(error.to_string()),
                    })
                    .await;
            }
            Action::Select(id) => {
                if selected.as_ref() != Some(&id) {
                    project_terminal = None;
                    next_project_screen = None;
                    terminal = None;
                    next_screen = None;
                }
                selected = Some(id);
                refresh = true;
            }
            Action::Refresh => refresh = true,
            Action::Rescan => {
                if let Some(agents) = &local_agents {
                    let update = match agents.rescan().await {
                        Ok(()) => Update::Success("已重新扫描本机 Harness 目录。".into()),
                        Err(error) => Update::Error(format!("重新扫描失败：{error}")),
                    };
                    if !output.send(update).await {
                        break;
                    }
                }
                refresh = true;
            }
            Action::HarnessCheck(id) => {
                let target = local_agents
                    .as_ref()
                    .and_then(|agents| agents.managed_harness(&id))
                    .map(|(managed, package, _)| (managed, package));
                let Some((managed, package)) = target else {
                    output
                        .send(Update::HarnessChecked(
                            id,
                            Err("仅本机内嵌主机的管理员可以安装或更新 Harness。".into()),
                        ))
                        .await;
                    continue;
                };
                match harness.begin(&id) {
                    Ok(ticket) => spawn_harness_job(
                        id,
                        ticket,
                        output.clone(),
                        move |control| managed.check(package, control),
                        Update::HarnessChecked,
                    ),
                    Err(HarnessBeginError::Duplicate) => {}
                    Err(HarnessBeginError::Busy) => {
                        output
                            .send(Update::HarnessChecked(
                                id,
                                Err("另一个 Harness 操作仍在进行，请等待其完成。".into()),
                            ))
                            .await;
                    }
                }
            }
            Action::HarnessInstall { id, offer } => {
                let target = local_agents.as_ref().and_then(|agents| {
                    agents
                        .managed_harness(&id)
                        .map(|(managed, package, _)| (agents.clone(), managed, package))
                });
                let Some((agents, managed, package)) = target else {
                    output
                        .send(Update::HarnessFinished(
                            id,
                            Err("仅本机内嵌主机的管理员可以安装或更新 Harness。".into()),
                        ))
                        .await;
                    continue;
                };
                if offer.package() != package {
                    output
                        .send(Update::HarnessFinished(
                            id,
                            Err("确认的包与当前 Harness 不一致，请重新检查。".into()),
                        ))
                        .await;
                    continue;
                }
                match harness.begin(&id) {
                    Ok(ticket) => spawn_harness_job(
                        id,
                        ticket,
                        output.clone(),
                        move |control| {
                            managed.install(&offer, control, || rescan_during_activation(&agents))
                        },
                        Update::HarnessFinished,
                    ),
                    Err(HarnessBeginError::Duplicate) => {}
                    Err(HarnessBeginError::Busy) => {
                        output
                            .send(Update::HarnessFinished(
                                id,
                                Err("另一个 Harness 操作仍在进行，请等待其完成。".into()),
                            ))
                            .await;
                    }
                }
            }
            Action::HarnessChoose { id, path } => {
                let target = local_agents
                    .as_ref()
                    .and_then(|agents| agents.managed_harness(&id))
                    .map(|(managed, package, _)| (managed, package));
                let Some((managed, package)) = target else {
                    output
                        .send(Update::HarnessChoice(
                            id,
                            Err("仅本机内嵌主机的管理员可以选择本机 Harness 程序。".into()),
                        ))
                        .await;
                    continue;
                };
                match harness.begin(&id) {
                    Ok(ticket) => spawn_harness_job(
                        id,
                        ticket,
                        output.clone(),
                        move |control| {
                            anyhow::ensure!(control.phase() != Phase::Cancelled, "操作已取消。");
                            let choice = managed.choose(package, Some(path))?;
                            anyhow::ensure!(control.phase() != Phase::Cancelled, "操作已取消。");
                            Ok(choice)
                        },
                        Update::HarnessChoice,
                    ),
                    Err(HarnessBeginError::Duplicate) => {}
                    Err(HarnessBeginError::Busy) => {
                        output
                            .send(Update::HarnessChoice(
                                id,
                                Err("另一个 Harness 操作仍在进行，请等待其完成。".into()),
                            ))
                            .await;
                    }
                }
            }
            Action::HarnessApply { id, choice } => {
                let target = local_agents.as_ref().and_then(|agents| {
                    agents
                        .managed_harness(&id)
                        .map(|(managed, package, _)| (agents.clone(), managed, package))
                });
                let Some((agents, managed, package)) = target else {
                    output
                        .send(Update::HarnessFinished(
                            id,
                            Err("仅本机内嵌主机的管理员可以选择本机 Harness 程序。".into()),
                        ))
                        .await;
                    continue;
                };
                if choice.package() != package {
                    output
                        .send(Update::HarnessFinished(
                            id,
                            Err("确认的程序与当前 Harness 不一致，请重新选择。".into()),
                        ))
                        .await;
                    continue;
                }
                match harness.begin(&id) {
                    Ok(ticket) => spawn_harness_job(
                        id,
                        ticket,
                        output.clone(),
                        move |control| {
                            managed.apply_choice(&choice, control, || {
                                rescan_during_activation(&agents)
                            })
                        },
                        Update::HarnessFinished,
                    ),
                    Err(HarnessBeginError::Duplicate) => {}
                    Err(HarnessBeginError::Busy) => {
                        output
                            .send(Update::HarnessFinished(
                                id,
                                Err("另一个 Harness 操作仍在进行，请等待其完成。".into()),
                            ))
                            .await;
                    }
                }
            }
            Action::HarnessCancel(id) => {
                if let Some((_, phase)) = harness.cancel(&id) {
                    output.send(Update::HarnessProgress(id, phase)).await;
                }
            }
            Action::Inspect(request) => {
                if selected.as_ref() == Some(&request.parent) {
                    let (answer, changed) = request.execute(&host).await;
                    refresh |= changed;
                    output.send(Update::Inspect(Box::new(answer))).await;
                }
            }
            Action::Collect(id, source) => {
                let result = super::composer::collect(&host, id, source)
                    .await
                    .unwrap_or_else(|e| Update::Error(e.to_string()));
                output.send(result).await;
            }
            Action::SaveAttachment(call, dest, expected) => {
                let result = super::composer::save(&host, call, dest, expected)
                    .await
                    .unwrap_or_else(|e| Update::Error(e.to_string()));
                output.send(result).await;
            }
            Action::DetachProjectTerminal => {
                project_terminal = None;
                next_project_screen = None;
                continue;
            }
            Action::Attach { target, id } => {
                let Target::Session(session) = target else {
                    terminal = None;
                    next_screen = None;
                    project_terminal = Some(ProjectTerminalFeed {
                        target: target.clone(),
                        id: id.clone(),
                        ready: Instant::now(),
                    });
                    next_project_screen = None;
                    output
                        .send(Update::Workspace(
                            target.key(),
                            Op::Terminals,
                            Reply::Terminal(id),
                        ))
                        .await;
                    continue;
                };
                project_terminal = None;
                next_project_screen = None;
                if selected.as_ref() != Some(&session) {
                    continue;
                }
                next_screen = None;
                output
                    .send(Update::Workspace(
                        session.clone(),
                        Op::Terminals,
                        Reply::Terminal(id.clone()),
                    ))
                    .await;
                if terminal_snapshots {
                    terminal = Some(TerminalFeed::Snapshot {
                        id,
                        captured: -1,
                        changed: 0,
                        ready: Instant::now(),
                    });
                } else {
                    // Use a session-filtered cursor for replay. Never advance the global poll here.
                    let mut screen = Replay::new(id, Grid::STANDARD);
                    let mut after = 0;
                    let end = cursor.unwrap_or_default();
                    while after < end {
                        let Ok(Reply::Events(events)) = host
                            .call(Call::Events {
                                session: Some(session.clone()),
                                after,
                                wait_ms: 0,
                            })
                            .await
                        else {
                            break;
                        };
                        if let Some(last) = events.last() {
                            after = last.seq;
                        } else {
                            break;
                        }
                        let range = events.partition_point(|e| e.seq <= end);
                        if let Some(frame) = screen.consume(&events[..range]) {
                            output.send(Update::Screen(frame)).await;
                        }
                    }
                    terminal = Some(TerminalFeed::Replay(Box::new(screen)));
                }
            }
            Action::Inbox(request) => {
                let write = request.write();
                let message = super::inbox::execute(&host, *request).await;
                if write {
                    refresh = true;
                }
                if !output.send(Update::Inbox(Box::new(message))).await {
                    break;
                }
            }
            Action::ArchiveBatch(sessions) => {
                let mut succeeded = 0;
                let mut failed = Vec::new();
                for (session, title) in sessions {
                    let result = host
                        .call(Call::Archive {
                            session,
                            archived: true,
                        })
                        .await;
                    if matches!(result, Ok(Reply::Session(_))) {
                        succeeded += 1;
                    } else {
                        failed.push(title);
                    }
                }
                refresh = true;
                if !output.send(archive_batch_result(succeeded, &failed)).await {
                    break;
                }
            }
            Action::CancelBatch(targets) => {
                let mut succeeded = 0;
                let mut failed = Vec::new();
                for (session, task) in targets {
                    let result = host.call(Call::Cancel { id: task }).await;
                    if matches!(result, Ok(Reply::Ok)) {
                        succeeded += 1;
                    } else {
                        failed.push(session);
                    }
                }
                refresh = true;
                if !output.send(cancel_batch_result(succeeded, &failed)).await {
                    break;
                }
            }
            Action::ArchivePickedBatch(sessions) => {
                let mut succeeded = 0;
                let mut failed = Vec::new();
                for session in sessions {
                    let result = host
                        .call(Call::Archive {
                            session: session.clone(),
                            archived: true,
                        })
                        .await;
                    if matches!(result, Ok(Reply::Session(_))) {
                        succeeded += 1;
                    } else {
                        failed.push(session);
                    }
                }
                refresh = true;
                if !output.send(archive_picked_result(succeeded, &failed)).await {
                    break;
                }
            }
            Action::Run(call @ Call::DevTools { .. }) => {
                let action = match call {
                    Call::DevTools { action } => action,
                    _ => continue,
                };
                let host = host.clone();
                let output = output.clone();
                tokio::spawn(async move {
                    let result = tokio::time::timeout(
                        Duration::from_secs(30),
                        host.call(Call::DevTools {
                            action: action.clone(),
                        }),
                    )
                    .await
                    .map_err(|_| "开发工具请求超时，请检查主机连接。".to_owned())
                    .and_then(|reply| {
                        reply.map_err(|error| super::connection::user_error(&error.to_string()))
                    });
                    output.send(Update::DevTools(action, result)).await;
                });
                continue;
            }
            Action::Run(call @ Call::Repo { .. }) => {
                let action = match call {
                    Call::Repo { action } => action,
                    _ => continue,
                };
                let host = host.clone();
                let output = output.clone();
                tokio::spawn(async move {
                    let result = tokio::time::timeout(
                        Duration::from_secs(30),
                        host.call(Call::Repo {
                            action: action.clone(),
                        }),
                    )
                    .await
                    .map_err(|_| "仓库请求超时，请检查主机连接。".to_owned())
                    .and_then(|reply| {
                        reply.map_err(|error| super::connection::user_error(&error.to_string()))
                    });
                    output.send(Update::Repo(action, result)).await;
                });
                continue;
            }
            action @ (Action::Run(_) | Action::RunComparison(..)) => {
                let (call, comparison) = match action {
                    Action::Run(call) => (call, None),
                    Action::RunComparison(request, call) => (call, Some(request)),
                    _ => unreachable!(),
                };
                match run_host_call(&host, call.clone(), comparison).await {
                    Ok(Reply::Download { base64, sha256 }) => {
                        let preview_target = match &call {
                            Call::Workspace {
                                session,
                                action: Op::Download { path },
                            } if selected.as_ref() == Some(session) => {
                                Some((session.clone(), path.clone()))
                            }
                            Call::ProjectWorkspace {
                                project,
                                agent,
                                action: Op::Download { path },
                            } => Some((
                                Target::Project {
                                    project: project.clone(),
                                    agent: agent.clone(),
                                }
                                .key(),
                                path.clone(),
                            )),
                            _ => None,
                        };
                        if let Some((session, path)) = preview_target {
                            let preview_path = path.clone();
                            let decoded = tokio::task::spawn_blocking(move || {
                                anyhow::ensure!(
                                    base64.len() <= 24 * 1024 * 1024,
                                    "文件预览下载上限为 16 MiB"
                                );
                                Preview::from_path_bytes(
                                    &preview_path,
                                    verified_download(base64, &sha256)?,
                                )
                            })
                            .await;
                            let update = match decoded {
                                Ok(Ok(preview)) => Update::Preview(session, path, preview),
                                Ok(Err(error)) => Update::Error(error.to_string()),
                                Err(error) => Update::Error(error.to_string()),
                            };
                            output.send(update).await;
                        }
                    }
                    Ok(Reply::ProjectUpdated { project, location }) => {
                        refresh = true;
                        output
                            .send(Update::ProjectUpdated(
                                project.id.clone(),
                                Some((project, location)),
                            ))
                            .await;
                    }
                    Ok(Reply::ProjectRemoved { project }) => {
                        refresh = true;
                        output.send(Update::ProjectRemoved(project, true)).await;
                    }
                    Ok(Reply::WorktreeOptions {
                        agent,
                        project: Some(project),
                        items,
                    }) => {
                        output
                            .send(Update::ProjectWorktrees(
                                project.clone(),
                                agent.clone(),
                                Some(items.clone()),
                            ))
                            .await;
                        output
                            .send(Update::Data(Reply::WorktreeOptions {
                                agent,
                                project: Some(project),
                                items,
                            }))
                            .await;
                    }
                    Ok(Reply::ProjectAccess { project, access }) => {
                        let saving = matches!(call, Call::SetProjectAccess { .. });
                        refresh = saving;
                        output
                            .send(Update::ProjectAccess(project, saving, Some(access)))
                            .await;
                    }
                    Ok(Reply::FileChanges(changes)) => {
                        if let Call::ListFileChanges { session, task } = call {
                            output
                                .send(Update::FileChanges(session, task, Ok(changes)))
                                .await;
                        }
                    }
                    Ok(Reply::Hits(hits)) => {
                        if let Call::Search { query, project, .. } = call {
                            output
                                .send(Update::Search {
                                    query,
                                    project,
                                    hits,
                                })
                                .await;
                        }
                    }
                    Ok(Reply::Session(_))
                        if matches!(
                            call,
                            Call::Rename { .. } | Call::Archive { archived: true, .. }
                        ) =>
                    {
                        refresh = true;
                    }
                    Ok(Reply::Session(s)) => {
                        if matches!(call, Call::Create { .. }) {
                            output.send(Update::Created(s.id.clone())).await;
                        }
                        if let Call::CreateInWorktree {
                            project: Some(project),
                            ..
                        } = &call
                        {
                            output
                                .send(Update::ProjectWorktreeCreated(project.clone(), true))
                                .await;
                        }
                        if selected.as_ref() != Some(&s.id) {
                            terminal = None;
                            next_screen = None;
                        }
                        selected = Some(s.id);
                        output.send(Update::Selected).await;
                        refresh = true;
                    }
                    Ok(Reply::Task(task)) if matches!(call, Call::Extension { .. }) => {
                        if selected.as_ref() != Some(&task.session) {
                            terminal = None;
                            next_screen = None;
                        }
                        selected = Some(task.session);
                        output.send(Update::Selected).await;
                        refresh = true;
                    }
                    Ok(Reply::Ok) if matches!(call, Call::Steer { .. }) => {
                        if let Call::Steer { session, id, .. } = call {
                            output.send(Update::Instruction(session, id)).await;
                            refresh = true;
                        }
                    }
                    Ok(Reply::Usage(rows)) => {
                        if let Call::Usage { session, .. } = call {
                            output.send(Update::Usage(session, rows)).await;
                        }
                    }
                    Ok(Reply::Task(task)) => {
                        output.send(Update::Sent(Box::new(task))).await;
                        refresh = true;
                    }
                    Ok(reply) if matches!(call, Call::Memory { .. } | Call::DraftMemory { .. }) => {
                        if let Some(target) = super::composer::MemoryTarget::from_call(&call) {
                            output.send(Update::Memory(target, reply)).await;
                        }
                    }
                    Ok(reply) => {
                        if matches!(
                            call,
                            Call::Workflow { .. } | Call::Artifact { .. } | Call::Extension { .. }
                        ) {
                            if matches!(reply, Reply::Approval(_)) {
                                refresh = true;
                                output.send(Update::Selected).await;
                            }
                            let message = match comparison {
                                Some(request) => {
                                    super::studio::Message::prepare_comparison(request, call, reply)
                                }
                                None => super::studio::Message::prepare(call, reply),
                            };
                            output.send(Update::Studio(Box::new(message))).await;
                        } else if let Call::Workspace { session, action } = call {
                            if selected.as_ref() != Some(&session) {
                                continue;
                            }
                            if let (Op::OpenTerminal { rows, cols }, Reply::Terminal(id)) =
                                (&action, &reply)
                            {
                                project_terminal = None;
                                next_project_screen = None;
                                terminal = Some(TerminalFeed::Replay(Box::new(Replay::new(
                                    id.clone(),
                                    Grid {
                                        rows: *rows,
                                        cols: *cols,
                                    },
                                ))));
                                next_screen = None;
                            }
                            if let Op::Resize { id, rows, cols } = &action
                                && !terminal_snapshots
                                && let Some(TerminalFeed::Replay(screen)) = &mut terminal
                                && screen.id == *id
                            {
                                screen.resize(Grid {
                                    rows: *rows,
                                    cols: *cols,
                                });
                            }
                            refresh = matches!(&reply, Reply::Approval(_));
                            output.send(Update::Workspace(session, action, reply)).await;
                        } else if let Call::ProjectWorkspace {
                            project,
                            agent,
                            action,
                        } = call
                        {
                            let target = Target::Project { project, agent };
                            if let (Op::OpenTerminal { .. }, Reply::Terminal(id)) = (&action, &reply)
                            {
                                terminal = None;
                                next_screen = None;
                                project_terminal = Some(ProjectTerminalFeed {
                                    target: target.clone(),
                                    id: id.clone(),
                                    ready: Instant::now(),
                                });
                                next_project_screen = None;
                            }
                            if let Op::CloseTerminal { id } = &action
                                && project_terminal.as_ref().is_some_and(|f| &f.id == id)
                            {
                                project_terminal = None;
                                next_project_screen = None;
                            }
                            refresh = false;
                            output.send(Update::Workspace(target.key(), action, reply)).await;
                        } else if matches!(
                            &call,
                            Call::SetNotice { .. } | Call::MarkRead { .. } | Call::Later { .. }
                        ) {
                            refresh = true;
                            if matches!(reply, Reply::Ok) {
                                output.send(Update::InboxAck).await;
                            } else {
                                output.send(Update::Data(reply)).await;
                            }
                        } else {
                            refresh = matches!(
                                &call,
                                Call::RegisterProject { .. }
                                    | Call::SetSideAgent { .. }
                                    | Call::Rewind { .. }
                                    | Call::RewindTurns { .. }
                                    | Call::Redo { .. }
                                    | Call::RedoTurns { .. }
                                    | Call::Cancel { .. }
                                    | Call::ControlAgent { .. }
                                    | Call::PauseQueue { .. }
                                    | Call::Prioritize { .. }
                                    | Call::EditQueued { .. }
                                    | Call::Delete { .. }
                                    | Call::Purge { .. }
                                    | Call::AnswerQuestion { .. }
                                    | Call::Decide { .. }
                                    | Call::DecideAcp { .. }
                                    | Call::Pin { .. }
                            );
                            output.send(Update::Data(reply)).await;
                        }
                    }
                    Err(e) => {
                        if let Call::DecideAcp { id, .. } = &call {
                            refresh = true;
                            output.send(Update::AcpFailed(id.clone())).await;
                        }
                        if let Some(update) = comparison_failure_update(comparison) {
                            output.send(update).await;
                        }
                        if matches!(
                            &call,
                            Call::SetNotice { .. } | Call::MarkRead { .. } | Call::Later { .. }
                        ) {
                            refresh = true;
                        }
                        if let Call::UpdateProject { project, .. } = &call {
                            output
                                .send(Update::ProjectUpdated(project.clone(), None))
                                .await;
                            continue;
                        }
                        if let Call::RemoveProject { project, .. } = &call {
                            output
                                .send(Update::ProjectRemoved(project.clone(), false))
                                .await;
                            continue;
                        }
                        if let Call::WorktreeOptions {
                            agent,
                            project: Some(project),
                        } = &call
                        {
                            output
                                .send(Update::ProjectWorktrees(
                                    project.clone(),
                                    agent.clone(),
                                    None,
                                ))
                                .await;
                        }
                        if let Call::CreateInWorktree {
                            project: Some(project),
                            ..
                        } = &call
                        {
                            output
                                .send(Update::ProjectWorktreeCreated(project.clone(), false))
                                .await;
                        }
                        if let Call::SetProjectAccess { project, .. }
                        | Call::ProjectAccess { project } = &call
                        {
                            let saving = matches!(call, Call::SetProjectAccess { .. });
                            output
                                .send(Update::ProjectAccess(project.clone(), saving, None))
                                .await;
                            continue;
                        }
                        if let Call::ListFileChanges { session, task } = call {
                            output
                                .send(Update::FileChanges(
                                    session,
                                    task,
                                    Err("没有取到文件记录。请检查连接、权限和主机版本。".into()),
                                ))
                                .await;
                            continue;
                        }
                        if let Call::RegisterProject { id, root, .. } = call {
                            // Keep RegisterProject create-only, including on older hosts.
                            if let Ok(Reply::ProjectLocated(project)) =
                                host.call(Call::FindProject { root }).await
                            {
                                output.send(Update::Reopened(id, project)).await;
                            } else {
                                output.send(Update::RegistrationFailed(id)).await;
                            }
                            continue;
                        }
                        if matches!(call, Call::Create { .. }) {
                            output.send(Update::CreateFailed).await;
                        }
                        if let Some(target) = super::composer::MemoryTarget::from_call(&call) {
                            output
                                .send(Update::MemoryError(target, memory_error(&e.to_string())))
                                .await;
                            continue;
                        }
                        let detail = e.to_string();
                        let message = if let Some((message, refresh_now)) =
                            action_error(&call, &detail)
                        {
                            refresh = refresh_now;
                            message
                        } else if matches!(
                            call,
                            Call::Workspace {
                                action: Op::RestoreFileChange { .. }
                                    | Op::RestoreTurnFiles { .. }
                                    | Op::RestoreTurnWithConversation { .. },
                                ..
                            }
                        ) && e.to_string().contains("400 ")
                        {
                            refresh = true;
                            "恢复请求未提交。文件或记录可能已变化，请刷新变更历史并核对文件内容。"
                                .into()
                        } else if matches!(
                            call,
                            Call::Rewind { .. }
                                | Call::RewindTurns { .. }
                                | Call::Redo { .. }
                                | Call::RedoTurns { .. }
                        ) {
                            refresh = true;
                            "当前会话已变化或仍有任务、审批待处理，请检查最新回合再试。".into()
                        } else if matches!(call, Call::Steer { .. })
                            && e.to_string().contains("400 ")
                        {
                            refresh = true;
                            "本轮没有接受补充指令。内容已保留，请检查任务状态和审批。".into()
                        } else if matches!(call, Call::AnswerQuestion { .. })
                            && e.to_string().contains("400 ")
                        {
                            refresh = true;
                            "回答未提交。请检查问题是否仍在等待，确认填写范围并移除敏感内容。"
                                .into()
                        } else if matches!(call, Call::Later { .. }) && detail.contains("400 ") {
                            refresh = true;
                            "稍后设置未提交。请检查通知状态和允许的时间范围。".into()
                        } else if matches!(call, Call::ControlAgent { .. })
                            && e.to_string().contains("400 ")
                        {
                            refresh = true;
                            "Agent 设置或运行中的任务已变化，请核对最新状态后重试。".into()
                        } else if matches!(call, Call::SubmitWithOptions { .. })
                            && e.to_string().contains("400 ")
                        {
                            "本轮模型或引用不可用，请刷新模型列表并检查附件和记忆版本。".into()
                        } else if e.to_string().contains("400 ")
                            && matches!(call, Call::Compose { .. })
                        {
                            "请检查文件格式或重新选择最新的记忆版本。".into()
                        } else {
                            e.to_string()
                        };
                        if matches!(
                            &call,
                            Call::SetNotice { .. } | Call::MarkRead { .. } | Call::Later { .. }
                        ) {
                            output.send(Update::InboxFailed(message)).await;
                        } else {
                            output.send(Update::Error(message)).await;
                        }
                    }
                }
            }
            action @ (Action::Upload { .. } | Action::Download { .. }) => {
                let update = transfer(&host, action)
                    .await
                    .unwrap_or_else(|e| Update::Error(e.to_string()));
                output.send(update).await;
                refresh = true;
            }
        }
    }
}

pub(super) fn archive_batch_result(succeeded: usize, failed: &[String]) -> Update {
    if failed.is_empty() {
        return Update::Success(format!("已归档 {succeeded} 个会话。"));
    }
    let mut titles = failed
        .iter()
        .take(3)
        .map(|title| format!("“{title}”"))
        .collect::<Vec<_>>()
        .join("、");
    if failed.len() > 3 {
        titles.push_str(&format!(" 等 {} 个", failed.len()));
    }
    Update::Error(format!(
        "批量归档：成功 {succeeded} 个，失败 {} 个。失败会话：{titles}。",
        failed.len()
    ))
}

pub(super) fn cancel_batch_result(succeeded: usize, failed: &[String]) -> Update {
    if failed.is_empty() {
        return Update::Success(format!("已停止 {succeeded} 个任务。"));
    }
    Update::Error(format!(
        "批量停止：成功 {succeeded} 项，失败 {} 项。已刷新最新状态，请核对失败项。",
        failed.len()
    ))
}

pub(super) fn archive_picked_result(succeeded: usize, failed: &[String]) -> Update {
    if failed.is_empty() {
        return Update::Success(format!("已归档 {succeeded} 个会话。"));
    }
    Update::Error(format!(
        "批量归档：成功 {succeeded} 个，失败 {} 个。已刷新最新状态，请核对失败项。",
        failed.len()
    ))
}

pub(super) fn action_error(call: &Call, message: &str) -> Option<(String, bool)> {
    if matches!(call, Call::Purge { .. }) {
        if message.contains("403 ") {
            return Some((
                "永久删除未完成：仅管理员角色可以永久删除会话。已刷新最新状态。".into(),
                true,
            ));
        }
        if message.contains("400 ") {
            return Some((
                "永久删除未完成：会话可能仍有运行/排队任务、审批、活动工作流或未关闭的终端，或会话已变化。已刷新最新状态。"
                    .into(),
                true,
            ));
        }
    }
    if !message.contains("400 ") {
        return None;
    }
    match call {
        Call::DecideAcp { .. } => Some(("审批未提交。请求或授权范围可能已变化，请核对最新状态。".into(), true)),
        Call::Cancel { .. } => Some((
            "停止任务未完成：任务可能已结束或状态已变化。已刷新最新状态，请核对后再试。".into(),
            true,
        )),
        Call::Archive { archived: true, .. } => Some((
            "归档未完成：会话可能仍有任务、审批、提问、进行中或已暂停的工作流，或打开的 worktree 终端。已刷新最新状态，请处理后重试。".into(),
            true,
        )),
        Call::Archive { archived: false, .. } => Some((
            "恢复归档未完成：会话可能已被删除或状态已变化。已刷新最新状态，请核对后再试。".into(),
            true,
        )),
        _ => None,
    }
}

pub(super) fn memory_error(message: &str) -> String {
    if message.contains("422") {
        "当前 Server 版本不支持新会话记忆操作。请升级 Server，或先创建会话后再管理记忆。".into()
    } else if message.contains("401 ") {
        "凭据未获授权或已失效，无法读取或管理记忆。".into()
    } else if message.contains("403 ") {
        "当前设备没有查看或管理这些记忆的权限。".into()
    } else if message.contains("400 ") {
        "记忆请求未完成。请检查记忆版本、权限或重新选择后重试。".into()
    } else if message.contains("error sending request") || message.contains("SSH") {
        super::connection::user_error(message)
    } else {
        format!("记忆请求未完成：{message}")
    }
}

async fn transfer(host: &Host, action: Action) -> anyhow::Result<Update> {
    match action {
        Action::Upload {
            target,
            directory,
            source,
        } => {
            use tokio::io::AsyncReadExt;
            let file = tokio::fs::File::open(&source).await?;
            anyhow::ensure!(file.metadata().await?.is_file(), "请选择常规文件");
            let mut bytes = Vec::new();
            file.take(1024 * 1024 + 1).read_to_end(&mut bytes).await?;
            anyhow::ensure!(bytes.len() <= 1024 * 1024, "文件不能超过 1 MiB");
            let Some(name) = source.file_name().and_then(|s| s.to_str()) else {
                anyhow::bail!("文件名需要 UTF-8")
            };
            let action = Op::Upload {
                path: format!("{directory}/{name}"),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
                base64: STANDARD.encode(bytes),
            };
            let reply = host.call(target.call(action.clone())).await?;
            Ok(Update::Workspace(target.key(), action, reply))
        }
        Action::Download {
            target,
            path,
            destination,
        } => {
            let Reply::Download { sha256, base64 } = host
                .call(target.call(Op::Download { path }))
                .await?
            else {
                anyhow::bail!("无效下载")
            };
            let bytes = verified_download(base64, &sha256)?;
            tokio::fs::write(destination, bytes).await?;
            Ok(Update::Success("文件已下载并完成校验".into()))
        }
        _ => anyhow::bail!("不支持的文件操作"),
    }
}

fn verified_download(base64: String, sha256: &str) -> anyhow::Result<Vec<u8>> {
    let bytes = STANDARD.decode(base64)?;
    anyhow::ensure!(aster_context::digest(&bytes) == sha256, "文件校验失败");
    Ok(bytes)
}

async fn snapshot(
    host: &Host,
    selected: Option<&str>,
    previous_usage: Option<(i64, &TurnUsage)>,
) -> anyhow::Result<View> {
    // Read the cursor first, so events committed during the remaining calls cannot be lost.
    let Reply::Status {
        version,
        platform,
        agents,
        agent_details,
        access,
        role,
        cursor,
        projects,
        project_locations,
        project_registration,
        side_agent_switch,
        fork_at,
        managed_project_access,
        project_access,
        project_grants,
        configured_projects,
        acp_permission_choices,
        later,
        now,
        terminal_ctrl_copy_paste,
        harnesses,
    } = host.call(Call::Status).await?
    else {
        anyhow::bail!("Server 状态无效")
    };
    let (board, inbox) = tokio::try_join!(host.call(Call::Board), host.call(Call::Inbox))?;
    let (Reply::Board(cards), Reply::Inbox(notices)) = (board, inbox) else {
        anyhow::bail!("请检查 Server 版本")
    };
    // Only servers that advertise Later are queried. A later-list failure
    // degrades to an empty list without invalidating the main snapshot, and
    // leaves later_loaded false so clients can retain their last loaded list.
    let (snoozed, later_loaded) = if later {
        match host.call(Call::LaterList).await {
            Ok(Reply::Snoozed(items)) => (items, true),
            Ok(_) | Err(_) => (Vec::new(), false),
        }
    } else {
        (Vec::new(), false)
    };
    let sessions: Vec<_> = cards.iter().map(|c| c.session.clone()).collect();
    let active = sessions
        .iter()
        .find(|s| Some(s.id.as_str()) == selected)
        .or_else(|| {
            if selected == Some(super::composer::NEW_SESSION) {
                None
            } else {
                sessions.iter().find(|s| !s.archived)
            }
        })
        .cloned();
    let (history, approvals, rewind) = if let Some(s) = &active {
        let (a, b, rewind) = tokio::try_join!(
            host.call(Call::History {
                session: s.id.clone()
            }),
            host.call(Call::Approvals {
                session: s.id.clone()
            }),
            async {
                // Older servers can still display the full conversation.
                Ok(
                    if role.can_run()
                        && !s.archived
                        && let Ok(Reply::Rewound(state)) = host
                            .call(Call::Rewound {
                                session: s.id.clone(),
                            })
                            .await
                        && state.session == s.id
                    {
                        Some(state)
                    } else {
                        None
                    },
                )
            }
        )?;
        let (Reply::History(history), Reply::Approvals(approvals)) = (a, b) else {
            anyhow::bail!("会话历史无效")
        };
        (history, approvals, rewind)
    } else {
        (Vec::new(), Vec::new(), None)
    };
    let mut reviews = BTreeMap::new();
    for approval in approvals
        .iter()
        .filter(|a| (a.state == "pending" || a.kind == "mcp") && role.can_review())
    {
        reviews.insert(approval.id.clone(), review(approval));
    }
    let formatted = history.iter().map(|t| Document::parse(&t.output)).collect();
    let turn_usage = match (&active, previous_usage) {
        (Some(session), Some((previous_cursor, previous)))
            if previous.session() == session.id.as_str() =>
        {
            if previous_cursor == cursor {
                Some(previous.clone())
            } else {
                // A failed refresh must not erase known values or turn them into zero.
                TurnUsage::load(host, &session.id)
                    .await
                    .ok()
                    .or_else(|| Some(previous.clone()))
            }
        }
        (Some(session), _) => TurnUsage::load(host, &session.id).await.ok(),
        _ => None,
    };
    let permissions = access;
    let mut view = View {
        version,
        platform,
        terminal_ctrl_copy_paste,
        cursor,
        agents,
        agent_details,
        harnesses,
        projects,
        project_locations,
        project_registration,
        side_agent_switch,
        fork_at,
        managed_project_access,
        project_access,
        project_grants,
        configured_projects: configured_projects.into_iter().collect(),
        role,
        sessions,
        history,
        approvals,
        notices,
        cards,
        formatted,
        turn_usage,
        acp_permission_choices,
        later,
        later_loaded,
        server_now: now,
        snoozed,
        reviews,
        rewind,
        permissions,
        access: Default::default(),
        active,
    };
    if let Some(session) = view
        .active
        .as_ref()
        .filter(|s| !s.archived && view.workspace_available(s))
    {
        view.access = view.project_capabilities(
            session.project.as_deref().unwrap_or_default(),
            &session.agent,
        );
    }
    Ok(view)
}

pub fn qr(link: &str) -> anyhow::Result<Bitmap> {
    let code = qrcode::QrCode::new(link.as_bytes())?;
    let width = code.width() + 8;
    let scale = (248 / width).max(1);
    let mut rgba = vec![255; 4 * width * width * scale * scale];
    for (index, module) in code.to_colors().into_iter().enumerate() {
        if module == qrcode::Color::Light {
            continue;
        }
        let x = (index % code.width() + 4) * scale;
        let y = (index / code.width() + 4) * scale;
        for row in y..y + scale {
            for col in x..x + scale {
                let i = (row * width * scale + col) * 4;
                rgba[i..i + 3].fill(0);
            }
        }
    }
    let size = (width * scale) as u32;
    Bitmap::from_rgba(size, size, rgba).ok_or_else(|| anyhow::anyhow!("无法生成二维码"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Notice, Reply};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    struct Fake {
        url: String,
        calls: Arc<Mutex<Vec<Call>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn fake(responses: impl Fn(&Call) -> (u16, Value) + Send + Sync + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let responses = Arc::new(responses);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let recorded = recorded.clone();
                let responses = responses.clone();
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end;
                    loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buffer.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                        if buffer.len() > 1024 * 1024 {
                            return;
                        }
                    }
                    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buffer.len() < header_end + length {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buffer.extend_from_slice(&chunk[..n]);
                    }
                    let body = &buffer[header_end..header_end + length];
                    let Ok(call) = serde_json::from_slice::<Call>(body) else {
                        return;
                    };
                    recorded.lock().unwrap().push(call.clone());
                    let (status, reply) = responses(&call);
                    let payload = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        Fake {
            url: format!("http://{address}"),
            calls,
            task,
        }
    }

    fn board() -> Value {
        json!({"type": "board", "data": []})
    }

    fn inbox(notices: Value) -> Value {
        json!({"type": "inbox", "data": notices})
    }

    fn legacy_notice(seq: i64) -> Value {
        json!({
            "seq": seq,
            "session": "s1",
            "title": "Legacy notice",
            "kind": "TaskCompleted",
            "created": 1,
            "seen": false
        })
    }

    fn snoozed_notice(seq: i64, until: i64) -> Value {
        json!({
            "seq": seq,
            "session": "s1",
            "title": "Waiting later",
            "kind": "AgentQuestion",
            "created": 1,
            "seen": false,
            "waiting": true,
            "reference": "q-1",
            "snooze_until": until
        })
    }

    #[tokio::test]
    async fn legacy_status_hides_later_and_never_requests_later_list() {
        let server = fake(|call| match call {
            Call::Status => (
                200,
                json!({"type": "status", "data": {"version": "0.1.0", "agents": [], "cursor": 7}}),
            ),
            Call::Board => (200, board()),
            Call::Inbox => (200, inbox(json!([legacy_notice(3)]))),
            other => panic!("unexpected call {other:?}"),
        })
        .await;
        let host = Host::new(&server.url, "token".into()).unwrap();
        let view = snapshot(&host, None, None).await.unwrap();
        assert!(!view.later);
        assert!(!view.later_loaded);
        assert_eq!(view.server_now, 0);
        assert!(view.snoozed.is_empty());
        assert_eq!(view.notices.len(), 1);
        assert_eq!(view.notices[0].snooze_until, None);
        let calls = server.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| matches!(call, Call::Status)));
        assert!(!calls.iter().any(|call| matches!(call, Call::LaterList)));
        assert!(!calls.iter().any(|call| matches!(call, Call::Later { .. })));
    }

    #[tokio::test]
    async fn snapshot_reads_later_list_only_when_advertised() {
        let until = 1_700_003_600;
        let server = fake(move |call| match call {
            Call::Status => (
                200,
                json!({
                    "type": "status",
                    "data": {
                        "version": "0.1.0",
                        "cursor": 7,
                        "agents": [],
                        "later": true,
                        "now": 1_700_000_000
                    }
                }),
            ),
            Call::Board => (200, board()),
            Call::Inbox => (200, inbox(json!([legacy_notice(3)]))),
            Call::LaterList => (
                200,
                json!({"type": "snoozed", "data": [snoozed_notice(5, until)]}),
            ),
            other => panic!("unexpected call {other:?}"),
        })
        .await;
        let host = Host::new(&server.url, "token".into()).unwrap();
        let view = snapshot(&host, None, None).await.unwrap();
        assert!(view.later);
        assert!(view.later_loaded);
        assert_eq!(view.server_now, 1_700_000_000);
        assert_eq!(view.snoozed.len(), 1);
        assert_eq!(view.snoozed[0].seq, 5);
        assert_eq!(view.snoozed[0].snooze_until, Some(until));
        assert!(view.snoozed[0].waiting);
        assert_eq!(view.snoozed[0].reference.as_deref(), Some("q-1"));
        assert_eq!(view.notices.len(), 1);
        let calls = server.calls.lock().unwrap().clone();
        assert!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::LaterList))
                .count()
                == 1
        );
    }

    #[tokio::test]
    async fn later_list_failure_degrades_without_failing_the_snapshot() {
        let server = fake(|call| match call {
            Call::Status => (
                200,
                json!({
                    "type": "status",
                    "data": {
                        "version": "0.1.0",
                        "cursor": 7,
                        "agents": [],
                        "later": true,
                        "now": 1_700_000_000
                    }
                }),
            ),
            Call::Board => (200, board()),
            Call::Inbox => (200, inbox(json!([legacy_notice(3)]))),
            Call::LaterList => (500, json!({"error": "later down"})),
            other => panic!("unexpected call {other:?}"),
        })
        .await;
        let host = Host::new(&server.url, "token".into()).unwrap();
        let view = snapshot(&host, None, None).await.unwrap();
        assert!(view.later);
        assert!(!view.later_loaded);
        assert_eq!(view.server_now, 1_700_000_000);
        assert!(view.snoozed.is_empty());
        assert_eq!(view.notices.len(), 1);
        assert_eq!(view.notices[0].seq, 3);
        let calls = server.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| matches!(call, Call::LaterList)));
        assert_eq!(view.version, "0.1.0");
        assert!(matches!(view.role, aster_protocol::Role::Viewer));
    }

    #[tokio::test]
    async fn later_list_failure_recovers_on_next_snapshot_without_extra_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let until = 1_700_003_600;
        let attempts = Arc::new(AtomicUsize::new(0));
        let counter = attempts.clone();
        let server = fake(move |call| match call {
            Call::Status => (
                200,
                json!({
                    "type": "status",
                    "data": {
                        "version": "0.1.0",
                        "cursor": 7,
                        "agents": [],
                        "later": true,
                        "now": 1_700_000_000
                    }
                }),
            ),
            Call::Board => (200, board()),
            Call::Inbox => (200, inbox(json!([legacy_notice(3)]))),
            Call::LaterList => {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    (500, json!({"error": "later down"}))
                } else {
                    (
                        200,
                        json!({"type": "snoozed", "data": [snoozed_notice(5, until)]}),
                    )
                }
            }
            other => panic!("unexpected call {other:?}"),
        })
        .await;
        let host = Host::new(&server.url, "token".into()).unwrap();

        let failed = snapshot(&host, None, None).await.unwrap();
        assert!(failed.later);
        assert!(!failed.later_loaded);
        assert!(failed.snoozed.is_empty());

        let recovered = snapshot(&host, None, None).await.unwrap();
        assert!(recovered.later);
        assert!(recovered.later_loaded);
        assert_eq!(recovered.snoozed.len(), 1);
        assert_eq!(recovered.snoozed[0].seq, 5);
        assert_eq!(recovered.snoozed[0].snooze_until, Some(until));

        let calls = server.calls.lock().unwrap().clone();
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::LaterList))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Status))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Board))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Inbox))
                .count(),
            2
        );
    }

    #[test]
    fn later_notice_round_trip_keeps_waiting_and_target() {
        let notice: Notice = serde_json::from_value(snoozed_notice(5, 1_700_003_600)).unwrap();
        assert_eq!(notice.snooze_until, Some(1_700_003_600));
        assert!(notice.waiting);
        assert_eq!(notice.reference.as_deref(), Some("q-1"));
        let Reply::Snoozed(items) = serde_json::from_value::<Reply>(
            json!({"type": "snoozed", "data": [snoozed_notice(5, 1_700_003_600)]}),
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].seq, 5);
        assert_eq!(items[0].snooze_until, Some(1_700_003_600));
    }

    fn artifact_read(id: &str, version: u32) -> Call {
        Call::Artifact {
            action: aster_protocol::ArtifactAction::Read {
                id: id.into(),
                version: Some(version),
            },
        }
    }

    #[tokio::test]
    async fn artifact_read_errors_only_report_tagged_comparisons() {
        let server = fake(|call| match call {
            Call::Artifact { .. } => (500, json!({"error": "boom"})),
            other => panic!("unexpected call {other:?}"),
        })
        .await;
        let host = Host::new(&server.url, "token".into()).unwrap();

        let normal = run_host_call(&host, artifact_read("a", 1), None).await;
        assert!(normal.is_err());
        assert!(comparison_failure_update(None).is_none());

        let untagged_versioned = run_host_call(&host, artifact_read("a", 2), None).await;
        assert!(untagged_versioned.is_err());
        assert!(comparison_failure_update(None).is_none());

        let tagged = run_host_call(&host, artifact_read("a", 1), Some(7)).await;
        assert!(tagged.is_err());
        assert!(matches!(
            comparison_failure_update(Some(7)),
            Some(Update::StudioComparisonFailed(7))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn harness_activation_refresh_rescans_from_blocking_job() {
        let temp = tempfile::tempdir().unwrap();
        let host_root = temp.path().join("host");
        crate::managed::create_private_directory(&host_root).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let database =
            toml::Value::String(host_root.join("aster.sqlite3").to_str().unwrap().to_owned())
                .to_string();
        let cwd = toml::Value::String(temp.path().to_str().unwrap().to_owned()).to_string();
        std::fs::write(
            host_root.join("host.toml"),
            format!(
                "listen = \"127.0.0.1:{port}\"\ndatabase = {database}\nparallel = 2\n\n[discovery]\ncwd = {cwd}\nagents = [\"pi\"]\n"
            ),
        )
        .unwrap();
        let managed =
            crate::managed::ManagedHost::start_in(host_root, temp.path().to_path_buf()).unwrap();
        let agents = managed.profiles.desktop_agents();
        tokio::task::spawn_blocking(move || rescan_during_activation(&agents))
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn harness_slot_rejects_duplicate_submission_until_cancel_finishes() {
        let mut slot = HarnessSlot::default();
        let ticket = slot.begin("pi").unwrap();
        assert!(matches!(
            slot.begin("pi"),
            Err(HarnessBeginError::Duplicate)
        ));
        assert!(matches!(slot.begin("gemini"), Err(HarnessBeginError::Busy)));
        assert!(slot.cancel("gemini").is_none());
        assert_eq!(slot.cancel("pi"), Some((true, Phase::Cancelled)));
        assert_eq!(slot.cancel("pi"), Some((false, Phase::Cancelled)));
        assert!(
            matches!(slot.begin("pi"), Err(HarnessBeginError::Duplicate)),
            "cancellation does not release the slot before staging cleanup finishes"
        );
        ticket.running.store(false, Ordering::Release);
        assert!(slot.begin("pi").is_ok());
    }

    #[tokio::test]
    async fn comparison_timeout_returns_err_with_failure_update() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let host = Host::new(&url, "token".into()).unwrap();

        let result = run_timed_call(
            &host,
            artifact_read("a", 1),
            Some(Duration::from_millis(50)),
        )
        .await;
        assert!(result.is_err());
        assert!(matches!(
            comparison_failure_update(Some(42)),
            Some(Update::StudioComparisonFailed(42))
        ));
        drop(listener);
    }
}
