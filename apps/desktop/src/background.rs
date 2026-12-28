use super::View;
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, Reply};
use cpui::Waker;
use std::time::Duration;
use tokio::sync::mpsc;

pub enum Action {
    Select(String),
    Run(Call),
}
pub enum Update {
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
                    }
                };
                let action = tokio::select! {a=actions.recv()=>a,()=poll=>continue};
                match action {
                    None => break,
                    Some(Action::Select(id)) => selected = Some(id),
                    Some(Action::Run(call)) => {
                        let ack = match host.call(call).await {
                            Ok(Reply::Session(s)) => {
                                selected = Some(s.id);
                                Update::Created
                            }
                            Ok(Reply::Task(t)) => Update::Sent(t.prompt),
                            Ok(_) => Update::Error(String::new()),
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
    let Reply::Status { agents, .. } = host.call(Call::Status).await? else {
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
    let history = if let Some(s) = &active {
        let Reply::History(items) = host
            .call(Call::History {
                session: s.id.clone(),
            })
            .await?
        else {
            anyhow::bail!("invalid history")
        };
        items
    } else {
        Vec::new()
    };
    Ok(View {
        agents,
        sessions,
        active,
        history,
    })
}
