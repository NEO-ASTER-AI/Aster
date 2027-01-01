//! Each search owns its result channel. Closing the palette, changing a
//! filter or switching hosts drops the receiver and cancels outstanding reads.
use super::*;
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_millis(160);
const TIMEOUT: Duration = Duration::from_secs(12);

type HostHits = Result<Vec<Hit>, &'static str>;
type Batch = (Option<String>, HostHits);

pub(crate) struct Request {
    query: String,
    archived: bool,
    others: Vec<(String, Host)>,
    sender: mpsc::Sender<Batch>,
}

impl Request {
    pub(crate) async fn run(self, current: Host, waker: cpui::Waker) {
        let mut targets = std::iter::once((None, current))
            .chain(self.others.into_iter().map(|(key, host)| (Some(key), host)));
        let mut pending = tokio::task::JoinSet::new();
        loop {
            while pending.len() < 4 {
                let Some((key, host)) = targets.next() else {
                    break;
                };
                let call = Call::Search {
                    query: self.query.clone(),
                    archived: self.archived,
                    session: None,
                    project: None,
                };
                pending.spawn(async move {
                    let result = match tokio::time::timeout(TIMEOUT, host.call(call)).await {
                        Ok(Ok(Reply::Hits(hits))) => Ok(hits),
                        Ok(_) => Err("未能读取消息"),
                        Err(_) => Err("搜索超时"),
                    };
                    (key, result)
                });
            }
            tokio::select! {
                biased;
                _ = self.sender.closed() => return,
                result = pending.join_next() => match result {
                    Some(Ok(batch)) => {
                        if self.sender.send(batch).await.is_err() {
                            return;
                        }
                        waker.wake();
                    }
                    Some(Err(_)) => continue,
                    None => break,
                }
            }
        }
        drop(self.sender);
        waker.wake();
    }
}

pub(super) struct Round {
    query: String,
    archived: bool,
    // None is the current host. Other entries are explicitly opted-in live
    // connections, never saved credentials or guessed network addresses.
    results: BTreeMap<Option<String>, Option<HostHits>>,
    ready_at: Instant,
    receiver: Option<mpsc::Receiver<Batch>>,
}

impl Round {
    fn new(query: &str, archived: bool, others: &[String]) -> Self {
        let mut results = BTreeMap::from([(None, None)]);
        results.extend(others.iter().map(|key| (Some(key.clone()), None)));
        Self {
            query: query.into(),
            archived,
            results,
            ready_at: Instant::now() + DEBOUNCE,
            receiver: None,
        }
    }

    fn matches(&self, query: &str, archived: bool, others: &[String]) -> bool {
        self.query.eq_ignore_ascii_case(query)
            && self.archived == archived
            && self.results.keys().flatten().eq(others.iter())
    }

    pub(super) fn pending(&self) -> bool {
        self.results.values().any(Option::is_none)
    }

    fn fail_remaining(&mut self) {
        for status in self.results.values_mut() {
            if status.is_none() {
                *status = Some(Err("请求未完成"));
            }
        }
    }

    fn receive(&mut self) {
        let Some(rx) = &mut self.receiver else { return };
        loop {
            match rx.try_recv() {
                Ok((host, result)) => {
                    if let Some(slot) = self.results.get_mut(&host) {
                        *slot = Some(result);
                    }
                }
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.fail_remaining();
                    return;
                }
                Err(mpsc::error::TryRecvError::Empty) => return,
            }
        }
    }
}

fn label(account: &connection::Account, address: Option<&str>) -> String {
    match address {
        Some(address) => account.name(address).unwrap_or(address).to_owned(),
        None => "当前主机".into(),
    }
}

pub(super) fn invalid_query(query: &str) -> Option<&'static str> {
    if query.len() > 512 || query.split_whitespace().count() > 12 {
        Some("请精简至 12 个关键词、512 字节以内")
    } else if query.chars().filter(|c| !c.is_whitespace()).take(2).count() < 2 {
        Some("输入至少两个字符以搜索其他会话")
    } else {
        None
    }
}

impl Desktop {
    pub(super) fn sync_conversations(&mut self, ui: &mut Ui<'_>, query: &str) {
        if !in_scope(self.command_scope, SCOPE_MESSAGES)
            || invalid_query(query).is_some()
            || self.command_scope == SCOPE_ALL && Filter::present(query)
            || !ui.input().preedit.is_empty()
        {
            self.palette.round = None;
            return;
        }
        let others: Vec<String> = if self.palette.cross_host {
            self.account
                .search_targets(&self.address)
                .map(|(address, _)| address.to_owned())
                .collect()
        } else {
            Vec::new()
        };
        if !self
            .palette
            .round
            .as_ref()
            .is_some_and(|round| round.matches(query, self.command_archived, &others))
        {
            self.palette.round = Some(Round::new(query, self.command_archived, &others));
        }
        let round = self.palette.round.as_mut().expect("active search");
        round.receive();
        if round.receiver.is_some() || !round.pending() {
            return;
        }
        if let Some(wait) = round.ready_at.checked_duration_since(Instant::now()) {
            ui.request_repaint_after(wait);
            return;
        }
        let others = self
            .account
            .search_targets(&self.address)
            .filter(|_| self.palette.cross_host)
            .map(|(address, host)| (address.to_owned(), host.clone()))
            .collect();
        let (sender, receiver) = mpsc::channel(round.results.len());
        let request = Request {
            query: query.into(),
            archived: self.command_archived,
            others,
            sender,
        };
        if self
            .actions
            .try_send(Action::SearchMessages(request))
            .is_err()
        {
            round.fail_remaining();
        } else {
            round.receiver = Some(receiver);
        }
    }

    pub(super) fn conversation_status(&mut self, ui: &mut Ui<'_>) {
        let Some(round) = self.palette.round.as_ref() else {
            return;
        };
        let mut failures = Vec::new();
        let mut waiting = Vec::new();
        for (host, status) in &round.results {
            match status {
                None => waiting.push(label(&self.account, host.as_deref())),
                Some(Err(reason)) => failures.push(format!(
                    "{} · {reason}",
                    label(&self.account, host.as_deref())
                )),
                Some(Ok(_)) => {}
            }
        }
        if !waiting.is_empty() {
            ui.text(format!("正在搜索消息 · {}", waiting.join("、")))
                .w_fill()
                .muted()
                .text_size(11.)
                .truncate();
        }
        if !failures.is_empty() {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(failures.join("、"))
                    .w_fill()
                    .truncate()
                    .text_size(11.)
                    .muted();
                if ui.button("重试搜索").small().outline().clicked() {
                    self.palette.round = None;
                    ui.request_repaint_after(Duration::ZERO);
                }
            });
        }
    }
}

impl Desktop {
    pub(super) fn message_entries(&self, query: &str, entries: &mut Vec<PaletteEntry>) {
        if query.is_empty() {
            return;
        }
        let mut rendered = std::collections::BTreeSet::new();
        let mut add = |host: Option<&str>,
                       session: &Session,
                       task: Option<&str>,
                       source: &str,
                       text: &str| {
            if (session.archived && !self.command_archived)
                || !rendered.insert((
                    host.map(str::to_owned),
                    session.id.clone(),
                    task.map(str::to_owned),
                ))
            {
                return;
            }
            let source_name = match source {
                "prompt" => "提问",
                "output" => "回复",
                "steering" => "补充指令",
                "title" => "会话标题",
                _ => "消息",
            };
            let location = if self.palette.cross_host {
                format!("{} · ", label(&self.account, host))
            } else {
                String::new()
            };
            let archived = if session.archived {
                " · 已归档"
            } else {
                ""
            };
            entries.push(PaletteEntry {
                group: "消息",
                label: snippet(text, query, 68),
                hint: source_name.into(),
                detail: format!("{location}{}{archived}", session.title),
                icon: I::MessageSquare,
                action: PaletteAction::SelectMessage {
                    host: host.map(str::to_owned),
                    session: session.id.clone(),
                    task: task.map(str::to_owned),
                    reply: source == "output",
                },
            });
        };
        if let Some(round) = &self.palette.round
            && round.query.eq_ignore_ascii_case(query)
            && round.archived == self.command_archived
        {
            for (host, result) in &round.results {
                if host.is_some() && !self.palette.cross_host {
                    continue;
                }
                if let Some(Ok(hits)) = result {
                    for hit in hits {
                        // Current-host titles already have a dedicated group in All.
                        if self.command_scope == SCOPE_ALL && host.is_none() && hit.task.is_none() {
                            continue;
                        }
                        add(
                            host.as_deref(),
                            &hit.session,
                            hit.task.as_deref(),
                            &hit.source,
                            &hit.snippet,
                        );
                    }
                }
            }
        }
        if let Some(session) = self
            .view
            .active
            .as_ref()
            .filter(|s| self.command_archived || !s.archived)
        {
            for task in self
                .view
                .history
                .iter()
                .rev()
                .filter(|t| turn_matches(t, query))
                .take(5)
            {
                let (source, text) = if text_matches(&task.prompt, query) {
                    ("prompt", task.prompt.as_str())
                } else if text_matches(&task.output, query) {
                    ("output", task.output.as_str())
                } else {
                    ("message", task.output.as_str())
                };
                add(None, session, Some(&task.id), source, text);
            }
        }
    }

    pub(crate) fn open_search_result(
        &mut self,
        host: Option<String>,
        session: String,
        task: Option<String>,
        reply: bool,
    ) {
        if let Some(address) = host {
            if !self
                .account
                .search_targets(&self.address)
                .any(|(known, _)| known == address)
            {
                self.error = "主机已断开，请重新连接后再搜索。".into();
                return;
            }
            self.choose_server(address);
            self.initial = Some(session.clone());
            self.show_main_pane();
            self.track_selection(&session);
            self.project.clear();
        } else {
            if !self.project.is_empty()
                && self
                    .view
                    .sessions
                    .iter()
                    .find(|s| s.id == session)
                    .is_some_and(|s| !projects::includes(&self.project, s))
            {
                self.select_project(String::new());
            }
            self.select(session.clone());
        }
        self.thread_find_open = false;
        self.reveal_turn = task.map(|task| (session, task));
        self.search_marker = self.reveal_turn.clone().map(|(session, task)| Marker {
            session,
            task,
            reply,
            until: None,
        });
    }

    pub(in crate::thread) fn highlighted_search(
        &mut self,
        ui: &mut Ui<'_>,
        session: &str,
    ) -> Option<find::MessageMatch> {
        let marker = self.search_marker.as_mut()?;
        if marker.session != session {
            return None;
        }
        let index = self
            .view
            .history
            .iter()
            .position(|task| task.id == marker.task);
        let until = marker
            .until
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(4));
        if let Some(turn_index) = index
            && let Some(remaining) = until.checked_duration_since(Instant::now())
            && !self.thread_find_open
        {
            ui.request_repaint_after(remaining);
            return Some(find::MessageMatch {
                turn_index,
                reply: marker.reply,
            });
        }
        self.search_marker = None;
        None
    }
}

pub(crate) struct Marker {
    session: String,
    task: String,
    reply: bool,
    until: Option<Instant>,
}
