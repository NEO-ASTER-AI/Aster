use super::{View, workspace::Screen};
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, Reply};
use cpui::Waker;
use std::time::Duration;
use tokio::sync::mpsc;

pub enum Action {
    Attach(String),
    Select(String),
    Run(Call),
}
pub enum Update {
    Workspace(aster_protocol::WorkspaceAction, Reply),
    Screen(String, String),
    Snapshot(View),
    Sent(String),
    Created,
    Error(String),
}

pub fn start(host: Host, waker: Waker) -> (mpsc::Sender<Action>, mpsc::Receiver<Update>) {
    let (tx, mut actions) = mpsc::channel(16);
    let (output, rx) = mpsc::channel(4);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async move {
            let mut selected = None;
            let mut cursor = 0;
            let mut failed = false;
            let mut terminal = Screen::default();
            loop {
                let update = match snapshot(&host, &selected).await {
                    Ok(view) => {
                        selected = view.active.as_ref().map(|s| s.id.clone());
                        if failed {
                            let _ = output.send(Update::Error(String::new())).await;
                            failed = false;
                        }
                        Update::Snapshot(view)
                    }
                    Err(e) => {
                        failed = true;
                        Update::Error(e.to_string())
                    }
                };
                if output.send(update).await.is_err() {
                    break;
                }
                waker.wake();
                let poll = async {
                    if failed {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        return;
                    }
                    if let Ok(Reply::Events(events)) = host
                        .call(Call::Events {
                            after: cursor,
                            session: None,
                            wait_ms: 20000,
                        })
                        .await
                        && let Some(last) = events.last()
                    {
                        cursor = last.seq;
                        if !terminal.id.is_empty()
                            && let Some(text) = terminal.consume(&events)
                        {
                            let _ = output.send(Update::Screen(terminal.id.clone(), text)).await;
                            waker.wake();
                        }
                    }
                };
                let action = tokio::select! {a=actions.recv()=>a,()=poll=>continue};
                match action {
                    None => break,
                    Some(Action::Select(id)) => {
                        if selected.as_ref() != Some(&id) {
                            terminal = Screen::default();
                        }
                        selected = Some(id);
                    }
                    Some(Action::Attach(id)) => {
                        terminal = Screen::default();
                        terminal.id = id.clone();
                        cursor = 0;
                        let _ = output
                            .send(Update::Workspace(
                                aster_protocol::WorkspaceAction::Terminals,
                                Reply::Terminal(id),
                            ))
                            .await;
                        waker.wake();
                    }
                    Some(Action::Run(call)) => {
                        let ack = match host.call(call.clone()).await {
                            Ok(Reply::Session(s)) => {
                                terminal = Screen::default();
                                selected = Some(s.id);
                                Update::Created
                            }
                            Ok(Reply::Task(t)) => Update::Sent(t.prompt),
                            Ok(reply) => {
                                if let Call::Workspace { session, action } = call {
                                    if Some(&session) != selected.as_ref() {
                                        continue;
                                    }
                                    if let Reply::Terminal(id) = &reply {
                                        terminal = Screen::default();
                                        terminal.id = id.clone();
                                    }
                                    Update::Workspace(action, reply)
                                } else {
                                    Update::Error(String::new())
                                }
                            }
                            Err(e) => {
                                let _ = output.send(Update::Error(e.to_string())).await;
                                waker.wake();
                                continue;
                            }
                        };
                        if output.send(ack).await.is_err() {
                            break;
                        }
                        let _ = output.send(Update::Error(String::new())).await;
                        waker.wake();
                    }
                }
            }
        });
    });
    (tx, rx)
}
async fn snapshot(host: &Host, selected: &Option<String>) -> anyhow::Result<View> {
    let Reply::Status { agents, access, .. } = host.call(Call::Status).await? else {
        anyhow::bail!("invalid host status")
    };
    let Reply::Sessions(sessions) = host.call(Call::Sessions).await? else {
        anyhow::bail!("invalid session list")
    };
    let active = sessions
        .iter()
        .filter(|s| !s.archived)
        .find(|s| Some(&s.id) == selected.as_ref())
        .or_else(|| sessions.iter().find(|s| !s.archived))
        .cloned();
    let (history, approvals) = if let Some(s) = &active {
        let Reply::History(items) = host
            .call(Call::History {
                session: s.id.clone(),
            })
            .await?
        else {
            anyhow::bail!("invalid history")
        };
        let Reply::Approvals(approvals) = host
            .call(Call::Approvals {
                session: s.id.clone(),
            })
            .await?
        else {
            anyhow::bail!("invalid approvals")
        };
        (items, approvals)
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(View {
        access: active
            .as_ref()
            .and_then(|s| access.get(&s.agent))
            .copied()
            .unwrap_or_default(),
        agents,
        sessions,
        active,
        history,
        approvals,
    })
}
