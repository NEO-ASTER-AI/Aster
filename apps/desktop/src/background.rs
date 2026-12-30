use super::{
    View,
    content::{Document, review},
    workspace::Screen,
};
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, Reply, WorkspaceAction as Op};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Bitmap, Waker};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tokio::sync::mpsc;

pub enum Action {
    Collect(String, super::composer::Source),
    SaveAttachment(Call, PathBuf, String),
    Export(PathBuf, String),
    Select(String),
    Attach(String),
    Refresh,
    Run(Call),
    Upload {
        session: String,
        directory: String,
        source: PathBuf,
    },
    Download {
        session: String,
        path: String,
        destination: PathBuf,
    },
}
pub enum Update {
    Studio(Box<super::studio::Message>),
    StudioChanged,
    UsageChanged,
    Usage(Option<String>, Vec<aster_protocol::Usage>),
    Snapshot(Box<View>),
    Workspace(String, Op, Reply),
    Screen(String, String),
    Files(String, Vec<super::composer::File>),
    Memory(String, Reply),
    Sent(Box<aster_protocol::Task>),
    Instruction(String, String),
    Selected,
    Data(Reply),
    Success(String),
    Error(String),
    Offline(String),
}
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
pub fn start(
    host: Host,
    waker: Waker,
    initial: Option<String>,
) -> (mpsc::Sender<Action>, mpsc::Receiver<Update>) {
    let (tx, rx) = mpsc::channel(24);
    let (sender, out) = mpsc::channel(8);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("desktop runtime");
        rt.block_on(worker(host, rx, Out { sender, waker }, initial));
    });
    (tx, out)
}

async fn worker(
    host: Host,
    mut actions: mpsc::Receiver<Action>,
    output: Out,
    mut selected: Option<String>,
) {
    let mut cursor = None;
    let mut terminal = Screen::default();
    let mut refresh = true;
    let mut failed = false;
    let mut pending = None;
    loop {
        if refresh {
            match snapshot(&host, selected.as_deref()).await {
                Ok(view) => {
                    cursor.get_or_insert(view.cursor);
                    let next = view.active.as_ref().map(|s| s.id.clone());
                    if next != selected {
                        terminal = Screen::default();
                    }
                    selected = next;
                    if !output.send(Update::Snapshot(Box::new(view))).await {
                        break;
                    }
                    failed = false;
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
            result=poll=>{
                pending=None;
                match result{
                    Ok(Reply::Events(events))=>{
                        if let Some(last)=events.last(){
                            cursor=Some(last.seq);
                            if !terminal.id.is_empty() && let Some(text)=terminal.consume(&events)
                                && !output.send(Update::Screen(terminal.id.clone(),text)).await{break;}
                            if events.iter().any(|e|e.kind.starts_with("Workflow") || e.kind.starts_with("Artifact") || e.kind=="PermissionRequested" || e.kind=="ShareRevoked" || e.kind.starts_with("Routine") || e.kind.starts_with("Task")){
                                output.send(Update::StudioChanged).await;
                            }
                            if events.iter().any(|e| e.kind=="UsageUpdated") {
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
            Action::Export(path, body) => {
                let result = async {
                    use tokio::io::AsyncWriteExt;
                    let mut out = tokio::fs::File::create_new(path).await?;
                    out.write_all(body.as_bytes()).await?;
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
                    terminal = Screen::default();
                }
                selected = Some(id);
                refresh = true;
            }
            Action::Refresh => refresh = true,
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
            Action::Attach(id) => {
                if let Some(session) = selected.as_ref() {
                    terminal = Screen::new(id.clone(), 24, 80);
                    output
                        .send(Update::Workspace(
                            session.clone(),
                            Op::Terminals,
                            Reply::Terminal(id),
                        ))
                        .await;
                    // Use a session-filtered cursor for replay. Never advance the global poll here.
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
                        if let Some(text) = terminal.consume(&events[..range]) {
                            output.send(Update::Screen(terminal.id.clone(), text)).await;
                        }
                    }
                }
            }
            Action::Run(call) => match host.call(call.clone()).await {
                Ok(Reply::Session(s)) => {
                    if selected.as_ref() != Some(&s.id) {
                        terminal = Screen::default();
                    }
                    selected = Some(s.id);
                    output.send(Update::Selected).await;
                    refresh = true;
                }
                Ok(Reply::Task(task)) if matches!(call, Call::Extension { .. }) => {
                    if selected.as_ref() != Some(&task.session) {
                        terminal = Screen::default();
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
                Ok(reply) if matches!(call, Call::Memory { .. }) => {
                    if let Call::Memory { session, .. } = call {
                        output.send(Update::Memory(session, reply)).await;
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
                        let message = super::studio::Message::prepare(call, reply);
                        output.send(Update::Studio(Box::new(message))).await;
                    } else if let Call::Workspace { session, action } = call {
                        if selected.as_ref() != Some(&session) {
                            continue;
                        }
                        if let (Op::OpenTerminal { rows, cols }, Reply::Terminal(id)) =
                            (&action, &reply)
                        {
                            terminal = Screen::new(id.clone(), *rows, *cols);
                        }
                        if let Op::Resize { id, rows, cols } = &action
                            && terminal.id == *id
                        {
                            terminal.resize(*rows, *cols);
                        }
                        refresh = matches!(&reply, Reply::Approval(_));
                        output.send(Update::Workspace(session, action, reply)).await;
                    } else {
                        refresh = matches!(
                            &call,
                            Call::Cancel { .. }
                                | Call::ControlAgent { .. }
                                | Call::PauseQueue { .. }
                                | Call::Prioritize { .. }
                                | Call::EditQueued { .. }
                                | Call::Delete { .. }
                                | Call::AnswerQuestion { .. }
                                | Call::Decide { .. }
                                | Call::Pin { .. }
                                | Call::SetNotice { .. }
                                | Call::MarkRead { .. }
                        );
                        output.send(Update::Data(reply)).await;
                    }
                }
                Err(e) => {
                    let message = if matches!(call, Call::Steer { .. })
                        && e.to_string().contains("400 ")
                    {
                        refresh = true;
                        "本轮没有接受补充指令。内容已保留，请检查任务状态和审批。".into()
                    } else if matches!(call, Call::AnswerQuestion { .. })
                        && e.to_string().contains("400 ")
                    {
                        refresh = true;
                        "回答未提交。请检查问题是否仍在等待，确认填写范围并移除敏感内容。".into()
                    } else if matches!(call, Call::ControlAgent { .. })
                        && e.to_string().contains("400 ")
                    {
                        refresh = true;
                        "Agent 设置或运行中的任务已变化，请核对最新状态后重试。".into()
                    } else if e.to_string().contains("400 ")
                        && matches!(call, Call::Compose { .. } | Call::Memory { .. })
                    {
                        "请检查文件格式或重新选择最新的记忆版本。".into()
                    } else {
                        e.to_string()
                    };
                    output.send(Update::Error(message)).await;
                }
            },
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

async fn transfer(host: &Host, action: Action) -> anyhow::Result<Update> {
    match action {
        Action::Upload {
            session,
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
            let reply = host
                .call(Call::Workspace {
                    session: session.clone(),
                    action: action.clone(),
                })
                .await?;
            Ok(Update::Workspace(session, action, reply))
        }
        Action::Download {
            session,
            path,
            destination,
        } => {
            let Reply::Download { sha256, base64 } = host
                .call(Call::Workspace {
                    session,
                    action: Op::Download { path },
                })
                .await?
            else {
                anyhow::bail!("无效下载")
            };
            let bytes = STANDARD.decode(base64)?;
            anyhow::ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == sha256,
                "校验失败"
            );
            tokio::fs::write(destination, bytes).await?;
            Ok(Update::Success("文件已下载并完成校验".into()))
        }
        _ => anyhow::bail!("不支持的文件操作"),
    }
}

async fn snapshot(host: &Host, selected: Option<&str>) -> anyhow::Result<View> {
    // Read the cursor first, so events committed during the remaining calls cannot be lost.
    let Reply::Status {
        version,
        agents,
        agent_details,
        access,
        role,
        cursor,
    } = host.call(Call::Status).await?
    else {
        anyhow::bail!("Server 状态无效")
    };
    let (board, inbox) = tokio::try_join!(host.call(Call::Board), host.call(Call::Inbox))?;
    let (Reply::Board(cards), Reply::Inbox(notices)) = (board, inbox) else {
        anyhow::bail!("请检查 Server 版本")
    };
    let sessions: Vec<_> = cards.iter().map(|c| c.session.clone()).collect();
    let active = sessions
        .iter()
        .find(|s| Some(s.id.as_str()) == selected)
        .or_else(|| sessions.iter().find(|s| !s.archived))
        .cloned();
    let (history, approvals) = if let Some(s) = &active {
        let (a, b) = tokio::try_join!(
            host.call(Call::History {
                session: s.id.clone()
            }),
            host.call(Call::Approvals {
                session: s.id.clone()
            })
        )?;
        let (Reply::History(history), Reply::Approvals(approvals)) = (a, b) else {
            anyhow::bail!("会话历史无效")
        };
        (history, approvals)
    } else {
        (Vec::new(), Vec::new())
    };
    let mut reviews = BTreeMap::new();
    for approval in approvals
        .iter()
        .filter(|a| (a.state == "pending" || a.kind == "mcp") && role.can_review())
    {
        reviews.insert(approval.id.clone(), review(approval));
    }
    let formatted = history.iter().map(|t| Document::parse(&t.output)).collect();
    Ok(View {
        version,
        cursor,
        agents,
        agent_details,
        role,
        sessions,
        history,
        approvals,
        notices,
        cards,
        formatted,
        reviews,
        access: active
            .as_ref()
            .filter(|s| !s.archived)
            .and_then(|s| access.get(&s.agent))
            .copied()
            .unwrap_or_default(),
        active,
    })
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
