//! Per-turn usage comes from the persisted `UsageUpdated` event, not the
//! session-level `Usage` report. The latter is grouped by model and cannot be
//! assigned back to an individual task.
use anyhow::{Result, bail, ensure};
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, ContextUsage, Event, Reply, Task, Usage};
use cpui::{IconName as I, Ui};
use std::collections::BTreeMap;

const EVENT_PAGE_SIZE: usize = 128;

#[derive(Clone, Debug)]
struct Record {
    seq: i64,
    usage: Usage,
}

#[derive(Clone, Debug)]
struct ContextRecord {
    seq: i64,
    context: ContextUsage,
}

/// Usage for one session, keyed by the task on each event. Replaying a page or
/// reconnecting therefore cannot add the same request twice. A newer event for
/// the same task replaces the older record, matching the storage upsert.
#[derive(Clone, Debug)]
pub(crate) struct TurnUsage {
    session: String,
    turns: BTreeMap<String, Record>,
    contexts: BTreeMap<String, ContextRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UsageTotals {
    pub turns: usize,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    /// `None` means at least one included turn did not report a price.
    pub cost_usd: Option<f64>,
}

impl TurnUsage {
    pub fn new(session: impl Into<String>) -> Self {
        Self {
            session: session.into(),
            turns: BTreeMap::new(),
            contexts: BTreeMap::new(),
        }
    }

    /// Load a fresh snapshot. In particular, do not merge this into the map for
    /// a previous host or session: a reconnect is a replacement, not an increment.
    pub async fn load(host: &Host, session: &str) -> Result<Self> {
        let mut result = Self::new(session);
        let mut after = 0_i64;
        loop {
            let reply = host
                .call(Call::Events {
                    session: Some(session.to_owned()),
                    after,
                    wait_ms: 0,
                })
                .await?;
            let Reply::Events(events) = reply else {
                bail!("Server 返回了无效的逐轮用量事件");
            };
            if events.is_empty() {
                break;
            }
            let last = events.last().map(|event| event.seq).unwrap_or(after);
            ensure!(last > after, "逐轮用量事件游标未前进");
            let count = events.len();
            result.extend(&events);
            after = last;
            if count < EVENT_PAGE_SIZE {
                break;
            }
        }
        Ok(result)
    }

    pub fn extend(&mut self, events: &[Event]) {
        for event in events {
            self.apply(event);
        }
    }

    /// Apply one event idempotently. Malformed, foreign-session and unrelated
    /// events are ignored so missing usage degrades to unknown, never zero.
    pub fn apply(&mut self, event: &Event) -> bool {
        if event.session != self.session {
            return false;
        }
        let Some(task) = event.task.as_deref().filter(|id| !id.is_empty()) else {
            return false;
        };
        match event.kind.as_str() {
            "UsageUpdated" => {
                let Ok(usage) = serde_json::from_str::<Usage>(&event.text) else {
                    return false;
                };
                if self
                    .turns
                    .get(task)
                    .is_some_and(|current| current.seq > event.seq)
                {
                    return false;
                }
                self.turns.insert(
                    task.to_owned(),
                    Record {
                        seq: event.seq,
                        usage,
                    },
                );
                true
            }
            "ContextUpdated" => {
                let Ok(context) = serde_json::from_str::<ContextUsage>(&event.text) else {
                    return false;
                };
                if context.limit <= 0 || context.used.is_some_and(|used| used < 0) {
                    return false;
                }
                if self
                    .contexts
                    .get(task)
                    .is_some_and(|current| current.seq > event.seq)
                {
                    return false;
                }
                self.contexts.insert(
                    task.to_owned(),
                    ContextRecord {
                        seq: event.seq,
                        context,
                    },
                );
                true
            }
            _ => false,
        }
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn get(&self, task: &str) -> Option<&Usage> {
        self.turns.get(task).map(|record| &record.usage)
    }

    #[cfg(test)]
    pub fn context(&self, task: &str) -> Option<&ContextUsage> {
        self.contexts.get(task).map(|record| &record.context)
    }

    pub fn latest(&self) -> Option<&Usage> {
        self.turns
            .values()
            .max_by_key(|record| record.seq)
            .map(|record| &record.usage)
    }

    /// Context occupancy is restricted to tasks still visible in the history,
    /// so rewind cannot resurrect a rolled-back turn's window usage.
    pub fn latest_context(&self, visible_tasks: &[Task]) -> Option<&ContextUsage> {
        self.contexts
            .iter()
            .filter(|(task, _)| visible_tasks.iter().any(|visible| &visible.id == *task))
            .max_by_key(|(_, record)| record.seq)
            .map(|(_, record)| &record.context)
    }

    /// Session totals are available only for this separate aggregate view. The
    /// per-turn lookup above never falls back to this value.
    pub fn total(&self) -> Option<UsageTotals> {
        if self.turns.is_empty() {
            return None;
        }
        let mut total = UsageTotals {
            turns: self.turns.len(),
            input: 0,
            cached: 0,
            output: 0,
            cost_usd: Some(0.0),
        };
        for record in self.turns.values() {
            let usage = &record.usage;
            total.input = total.input.saturating_add(usage.input);
            total.cached = total.cached.saturating_add(usage.cached);
            total.output = total.output.saturating_add(usage.output);
            total.cost_usd = match (total.cost_usd, usage.cost_usd) {
                (Some(left), Some(right)) => Some(left + right),
                _ => None,
            };
        }
        Some(total)
    }
}

pub(crate) fn tokens(usage: &Usage) -> i64 {
    usage.input.saturating_add(usage.output)
}

fn cache_hit_rate(usage: &Usage) -> Option<f64> {
    (usage.input > 0).then(|| (usage.cached.max(0) as f64 / usage.input as f64).clamp(0.0, 1.0))
}

fn money(amount: f64) -> String {
    if amount == 0.0 {
        "$0".into()
    } else if amount.abs() < 0.0001 {
        "< $0.0001".into()
    } else if amount.abs() < 1.0 {
        format!("${amount:.4}")
    } else {
        format!("${amount:.2}")
    }
}

/// Presentational adapter for the thread. `usage` must be looked up by
/// `task.id`; callers must not substitute a session aggregate when it is absent.
pub(crate) fn button(ui: &mut Ui<'_>, task: &Task, usage: Option<&Usage>) {
    if task.state != "completed" {
        return;
    }
    let key = ("turn-usage", &task.id);
    let label = usage.map_or_else(
        || "本轮用量：未知".to_owned(),
        |usage| format!("本轮用量：{} token", tokens(usage)),
    );
    if ui.button(label).small().ghost().icon(I::Receipt).clicked() {
        ui.open_dialog(key);
    }
    ui.dialog(key).title("本轮用量").children(|ui| {
        crate::navigation::PopupScope::open(ui);
        let Some(usage) = usage else {
            ui.text("主机未提供这一轮的真实 Token 明细，以下字段均为未知。")
                .muted()
                .w_fill();
            ui.description_list().children(|list| {
                for name in ["输入（含缓存）", "输出", "缓存读取", "缓存写入", "费用"]
                {
                    list.item(name).text("未知");
                }
            });
            return;
        };
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(tokens(usage).to_string()).text_size(28).font_bold();
            ui.text("总 Token").muted().w_fill();
            ui.text(usage.cost_usd.map_or_else(|| "无价格".to_owned(), money))
                .font_semibold();
        });
        ui.text(if usage.model.is_empty() {
            "模型未知".to_owned()
        } else {
            usage.model.clone()
        })
        .muted()
        .text_sm();
        ui.description_list().children(|list| {
            list.item("输入（含缓存）").text(usage.input);
            list.item("输出").text(usage.output);
            list.item("缓存读取").text(usage.cached);
            // Usage has no cache-write field. Do not infer zero from cache reads.
            list.item("缓存写入").text("未知");
            list.item("缓存命中率").text(
                cache_hit_rate(usage)
                    .map_or_else(|| "未知".to_owned(), |rate| format!("{:.0}%", rate * 100.0)),
            );
            list.item("费用")
                .text(usage.cost_usd.map_or_else(|| "无价格".to_owned(), money));
        });
        if usage.cost_usd.is_none() {
            ui.text("本轮所用模型暂无可用的 API 价格；无价格不等于免费。")
                .muted()
                .text_sm()
                .w_fill();
        }
        ui.row().w_fill().justify_end().children(|ui| {
            if ui.button("关闭").ghost().clicked() {
                ui.close_dialog(key);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn usage(model: &str, input: i64, cached: i64, output: i64, cost: Option<f64>) -> Usage {
        Usage {
            provider: "fixture".into(),
            model: model.into(),
            turns: 1,
            input,
            cached,
            output,
            cost_usd: cost,
            ..Default::default()
        }
    }

    fn event(seq: i64, task: &str, usage: &Usage) -> Event {
        Event {
            seq,
            session: "s1".into(),
            task: Some(task.into()),
            kind: "UsageUpdated".into(),
            text: serde_json::to_string(usage).unwrap(),
        }
    }

    #[test]
    fn pages_replays_and_reconnects_do_not_turn_into_session_sums_per_turn() {
        let first = usage("model-a", 20, 5, 6, None);
        let second = usage("model-b", 32, 4, 10, Some(0.0123));
        let mut map = TurnUsage::new("s1");
        let page = vec![event(1, "t1", &first), event(2, "t2", &second)];
        map.extend(&page);
        map.extend(&page);
        assert_eq!(map.get("t1").unwrap().input, 20);
        assert_eq!(map.get("t2").unwrap().input, 32);
        assert_eq!(map.latest().unwrap().model, "model-b");

        // A stale replay cannot overwrite the newest upsert for a task.
        assert!(!map.apply(&event(1, "t2", &first)));
        assert_eq!(map.get("t2").unwrap().input, 32);
        assert!(!map.apply(&Event {
            session: "other".into(),
            ..event(3, "t3", &first)
        }));
        assert!(map.get("t3").is_none());

        let total = map.total().unwrap();
        assert_eq!((total.turns, total.input, total.output), (2, 52, 16));
        assert_eq!(total.cost_usd, None, "one unpriced turn keeps cost unknown");
        let reloaded = TurnUsage::new("s1");
        assert!(reloaded.total().is_none(), "a fresh reconnect starts empty");
    }

    async fn events_server(
        events: Vec<Event>,
        after_calls: Arc<Mutex<Vec<i64>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let events = Arc::new(events);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let events = events.clone();
                let after_calls = after_calls.clone();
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
                    }
                    let headers = String::from_utf8_lossy(&buffer[..header_end]);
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
                    let Ok(Call::Events { after, .. }) =
                        serde_json::from_slice::<Call>(&buffer[header_end..header_end + length])
                    else {
                        return;
                    };
                    after_calls.lock().unwrap().push(after);
                    let start = after as usize;
                    let end = (start + EVENT_PAGE_SIZE).min(events.len());
                    let page = if start < events.len() {
                        &events[start..end]
                    } else {
                        &[]
                    };
                    let payload = json!({"type":"events","data":page}).to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (format!("http://{address}"), task)
    }

    #[tokio::test]
    async fn load_pages_all_events_and_a_reconnect_replaces_instead_of_accumulating() {
        let first = usage("model-a", 1, 0, 1, Some(0.0));
        let events: Vec<_> = (0..130)
            .map(|index| event(index + 1, &format!("t{index}"), &first))
            .collect();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (url, server) = events_server(events, calls.clone()).await;
        let host = Host::new(&url, String::new()).unwrap();
        let loaded = TurnUsage::load(&host, "s1").await.unwrap();
        assert_eq!(loaded.total().unwrap().turns, 130);
        assert_eq!(&*calls.lock().unwrap(), &[0, 128]);

        let reconnected = TurnUsage::load(&host, "s1").await.unwrap();
        assert_eq!(reconnected.total().unwrap().turns, 130);
        assert_eq!(reconnected.total().unwrap().input, 130);
        server.abort();
    }

    fn task(id: &str) -> Task {
        serde_json::from_value(json!({
            "id": id,
            "session": "s1",
            "prompt": id,
            "output": "done",
            "state": "completed"
        }))
        .unwrap()
    }

    struct Turns(Vec<(Task, Usage)>);

    impl cpui::App for Turns {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            for (task, usage) in &self.0 {
                button(ui, task, Some(usage));
            }
        }
    }

    fn labels(window: &Harness<Turns>) -> Vec<String> {
        window
            .all(TestRole::Label)
            .into_iter()
            .filter_map(|element| element.name().map(str::to_owned))
            .collect()
    }

    #[test]
    fn two_turn_dialogs_use_their_own_values_and_keep_missing_price_honest() {
        let app = Turns(vec![
            (task("t1"), usage("model-a", 20, 5, 6, None)),
            (task("t2"), usage("model-b", 32, 4, 10, Some(0.0123))),
        ]);
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.click(TestRole::Button, "本轮用量：26 token");
        let text = labels(&window);
        assert!(text.iter().any(|value| value == "model-a"));
        assert!(text.iter().any(|value| value == "20"));
        assert!(text.iter().any(|value| value == "6"));
        assert!(text.iter().any(|value| value == "5"));
        assert!(text.iter().any(|value| value == "25%"));
        assert!(text.iter().any(|value| value == "无价格"));
        assert!(text.iter().any(|value| value == "未知"));
        assert!(!text.iter().any(|value| value == "$0"));
        window.click(TestRole::Button, "关闭");
        window.frame();

        window.click(TestRole::Button, "本轮用量：42 token");
        let text = labels(&window);
        assert!(text.iter().any(|value| value == "model-b"));
        assert!(text.iter().any(|value| value == "32"));
        assert!(text.iter().any(|value| value == "10"));
        assert!(text.iter().any(|value| value == "4"));
        assert!(text.iter().any(|value| value == "$0.0123"));
        assert!(!text.iter().any(|value| value == "无价格"));
    }

    #[test]
    fn missing_turn_usage_is_unknown_not_a_zero_valued_session_fallback() {
        struct Missing(Task);
        impl cpui::App for Missing {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                button(ui, &self.0, None);
            }
        }
        let mut window = Harness::with(Setup::new().size(800, 600), Missing(task("missing")));
        window.click(TestRole::Button, "本轮用量：未知");
        let text: Vec<_> = window
            .all(TestRole::Label)
            .into_iter()
            .filter_map(|element| element.name().map(str::to_owned))
            .collect();
        assert!(text.iter().filter(|value| value.as_str() == "未知").count() >= 5);
        assert!(!text.iter().any(|value| value == "0"));
    }

    fn context_event(seq: i64, task: &str, limit: i64, used: Option<i64>) -> Event {
        Event {
            seq,
            session: "s1".into(),
            task: Some(task.into()),
            kind: "ContextUpdated".into(),
            text: serde_json::to_string(&ContextUsage {
                limit,
                used,
                provider: "fixture".into(),
                model: "model-a".into(),
            })
            .unwrap(),
        }
    }

    #[test]
    fn context_events_validate_payload_session_task_and_sequence() {
        let mut map = TurnUsage::new("s1");
        assert!(map.apply(&context_event(1, "t1", 128_000, Some(26_000))));
        assert_eq!(
            map.context("t1"),
            Some(&ContextUsage {
                limit: 128_000,
                used: Some(26_000),
                provider: "fixture".into(),
                model: "model-a".into(),
            })
        );
        assert_eq!(map.context("missing"), None);

        let bad_json = Event {
            kind: "ContextUpdated".into(),
            ..context_event(2, "t1", 128_000, None)
        };
        let bad_json = Event {
            text: "not json".into(),
            ..bad_json
        };
        assert!(!map.apply(&bad_json));

        let foreign = Event {
            session: "other".into(),
            ..context_event(3, "t1", 200_000, None)
        };
        assert!(!map.apply(&foreign));
        assert!(!map.apply(&context_event(4, "", 200_000, None)));
        let no_task = Event {
            task: None,
            ..context_event(5, "t1", 200_000, None)
        };
        assert!(!map.apply(&no_task));
        assert!(!map.apply(&context_event(6, "t1", 0, Some(1))));
        assert!(!map.apply(&context_event(7, "t1", -1, Some(1))));
        assert!(!map.apply(&context_event(8, "t1", 128_000, Some(-1))));
        assert_eq!(map.context("t1").unwrap().limit, 128_000);

        assert!(map.apply(&context_event(10, "t1", 200_000, Some(1))));
        assert!(!map.apply(&context_event(9, "t1", 64_000, Some(2))));
        assert_eq!(map.context("t1").unwrap().limit, 200_000);
        assert!(!map.apply(&Event {
            kind: "Unrelated".into(),
            ..context_event(11, "t1", 64_000, None)
        }));
    }

    #[test]
    fn latest_context_is_limited_to_visible_history_tasks() {
        let mut map = TurnUsage::new("s1");
        assert!(map.apply(&context_event(5, "t1", 128_000, Some(10))));
        assert!(map.apply(&context_event(7, "t2", 200_000, Some(20))));

        assert_eq!(map.latest_context(&[task("t1")]).unwrap().limit, 128_000);
        assert_eq!(
            map.latest_context(&[task("t1"), task("t2")]).unwrap().limit,
            200_000
        );
        assert!(map.latest_context(&[]).is_none());
        assert!(map.latest_context(&[task("t3")]).is_none());
    }

    #[test]
    fn context_events_do_not_affect_usage_totals_or_latest_turn() {
        let mut map = TurnUsage::new("s1");
        assert!(map.apply(&event(1, "t1", &usage("model-a", 20, 5, 6, None))));
        assert!(map.apply(&context_event(2, "t1", 128_000, Some(26_000))));
        assert!(map.apply(&context_event(3, "t2", 200_000, Some(10))));

        let total = map.total().unwrap();
        assert_eq!((total.turns, total.input, total.output), (1, 20, 6));
        assert_eq!(map.latest().unwrap().model, "model-a");
        assert!(map.get("t2").is_none());
        assert_eq!(map.context("t2").unwrap().limit, 200_000);
    }
}
