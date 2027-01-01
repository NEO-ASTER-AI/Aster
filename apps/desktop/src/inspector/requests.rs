use super::*;
use aster_protocol::{ExtensionAction as Op, ModelRequestRecord};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct RequestsPanelState {
    pub(crate) current_session: Option<String>,
    pub(crate) records: Vec<ModelRequestRecord>,
    pub(crate) last_fetch: Option<Instant>,
    pub(crate) expanded: BTreeSet<String>,
    pub(crate) show_details: bool,
}

fn fmt_token(value: Option<i64>) -> String {
    value.map_or_else(|| "—".into(), |value| value.to_string())
}

fn sum_metric(
    records: &[ModelRequestRecord],
    metric: fn(&ModelRequestRecord) -> Option<i64>,
) -> Option<i64> {
    records
        .iter()
        .filter_map(metric)
        .fold(None, |total, value| {
            Some(total.unwrap_or(0).saturating_add(value))
        })
}

fn totals_line(records: &[ModelRequestRecord]) -> String {
    let input = sum_metric(records, |record| record.input);
    let cached = sum_metric(records, |record| record.cached);
    let output = sum_metric(records, |record| record.output);
    let reasoning = sum_metric(records, |record| record.reasoning);
    if input.is_none() && cached.is_none() && output.is_none() && reasoning.is_none() {
        "—".into()
    } else {
        format!(
            "输入 {} · 缓存 {} · 输出 {} · 推理 {}",
            fmt_token(input),
            fmt_token(cached),
            fmt_token(output),
            fmt_token(reasoning)
        )
    }
}

fn message_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    if let Some(blocks) = content.as_array() {
        let parts: Vec<&str> = blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    content.to_string()
}

fn message_lines(messages_json: Option<&str>) -> Vec<(String, String)> {
    let Some(raw) = messages_json else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return vec![("原文".into(), raw.to_owned())];
    };
    items
        .iter()
        .map(|item| {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let content = item.get("content").map(message_text).unwrap_or_default();
            (role, content)
        })
        .collect()
}

fn pretty_tools(tools_json: Option<&str>) -> Option<String> {
    let raw = tools_json?;
    if raw.trim().is_empty() {
        return None;
    }
    Some(
        serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok())
            .unwrap_or_else(|| raw.to_owned()),
    )
}

impl Desktop {
    pub(crate) fn model_requests_panel(&mut self, ui: &mut Ui<'_>, session: &Session) {
        let now = Instant::now();
        let session_changed =
            self.requests_panel.current_session.as_deref() != Some(session.id.as_str());
        let stale = self
            .requests_panel
            .last_fetch
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5));
        if session_changed || stale {
            if session_changed {
                self.requests_panel.records.clear();
                self.requests_panel.expanded.clear();
            }
            self.requests_panel.current_session = Some(session.id.clone());
            self.requests_panel.last_fetch = Some(now);
            self.run(Call::Extension {
                action: Op::ModelRequests {
                    session: session.id.clone(),
                    limit: 200,
                },
            });
        }
        let records = self.requests_panel.records.clone();
        let mut expanded = std::mem::take(&mut self.requests_panel.expanded);
        let show_details = self.requests_panel.show_details;
        let t = ui.theme();
        let mut refresh = false;
        let mut toggle_all = false;
        ui.scroll().fill().p(8).gap(10).children(|ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text("LLM 请求审计").text_size(13.5).font_semibold();
                ui.text("本机记录 · 不伪造未提供的字段")
                    .text_sm()
                    .muted()
                    .w_fill();
                if ui
                    .button(if show_details { "收起全部" } else { "展开全部" })
                    .small()
                    .outline()
                    .clicked()
                {
                    toggle_all = true;
                }
                if ui
                    .button("刷新")
                    .small()
                    .outline()
                    .icon(I::Refresh)
                    .clicked()
                {
                    refresh = true;
                }
            });
            let http_count = records
                .iter()
                .filter(|record| record.granularity == "http")
                .count();
            let turn_count = records
                .iter()
                .filter(|record| record.granularity == "turn")
                .count();
            ui.column()
                .w_fill()
                .bg(t.surface)
                .border(1, t.border)
                .rounded(10)
                .p(10)
                .gap(4)
                .children(|ui| {
                    ui.text(format!(
                        "HTTP 请求 {http_count} 次 · 轮级记录 {turn_count} 条"
                    ))
                    .text_sm()
                    .font_semibold()
                    .w_fill();
                    ui.text(totals_line(&records)).text_sm().muted().w_fill();
                });
            if records.is_empty() {
                ui.text("本会话暂无模型请求记录")
                    .muted()
                    .text_sm()
                    .w_fill();
            } else {
                for record in &records {
                    let expanded_now = expanded.contains(&record.id);
                    ui.column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1, t.border)
                        .rounded(10)
                        .p(8)
                        .gap(4)
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                let model = if record.model.trim().is_empty() {
                                    if record.provider.trim().is_empty() {
                                        "未知模型"
                                    } else {
                                        record.provider.as_str()
                                    }
                                } else {
                                    record.model.as_str()
                                };
                                ui.text(model)
                                    .text_size(13.)
                                    .font_semibold()
                                    .line_clamp(1);
                                crate::design::badge(
                                    ui,
                                    if record.granularity == "http" {
                                        "HTTP 请求"
                                    } else {
                                        "轮级汇总"
                                    },
                                    if record.granularity == "http" {
                                        t.accent
                                    } else {
                                        t.muted_foreground
                                    },
                                );
                                crate::design::badge(
                                    ui,
                                    if record.status == "failed" {
                                        "失败"
                                    } else {
                                        "完成"
                                    },
                                    if record.status == "failed" {
                                        t.danger
                                    } else {
                                        t.success
                                    },
                                );
                                ui.spacer();
                                if ui
                                    .button(if expanded_now { "收起" } else { "展开详情" })
                                    .small()
                                    .ghost()
                                    .clicked()
                                {
                                    if expanded_now {
                                        expanded.remove(&record.id);
                                    } else {
                                        expanded.insert(record.id.clone());
                                    }
                                }
                            });
                            ui.row().w_fill().items_center().gap(8).children(|ui| {
                                ui.text(match record.duration_ms {
                                    Some(ms) => format!("耗时 {ms} ms"),
                                    None => "耗时 —".into(),
                                })
                                .text_sm()
                                .muted();
                                ui.text(match record.http_status {
                                    Some(status) => format!("HTTP {status}"),
                                    None => "HTTP —".into(),
                                })
                                .text_sm()
                                .muted();
                            });
                            ui.text(format!(
                                "输入 {} · 缓存 {} · 输出 {} · 推理 {}",
                                fmt_token(record.input),
                                fmt_token(record.cached),
                                fmt_token(record.output),
                                fmt_token(record.reasoning)
                            ))
                            .text_sm()
                            .muted()
                            .w_fill();
                            if expanded_now {
                                if record.granularity == "turn" {
                                    ui.text("子进程内部模型调用聚合，仅提供轮级汇总用量；单次 HTTP 明细与耗时不可用。")
                                        .text_sm()
                                        .muted()
                                        .w_fill()
                                        .line_height(18);
                                } else {
                                    ui.text("System prompt")
                                        .text_sm()
                                        .font_semibold()
                                        .w_fill();
                                    match record
                                        .system_prompt
                                        .as_deref()
                                        .filter(|text| !text.is_empty())
                                    {
                                        Some(prompt) => {
                                            ui.text(prompt)
                                                .text_sm()
                                                .w_fill()
                                                .selectable()
                                                .line_height(18);
                                        }
                                        None => {
                                            ui.text("该请求未携带 system prompt")
                                                .text_sm()
                                                .muted()
                                                .w_fill();
                                        }
                                    }
                                    ui.text("输入消息")
                                        .text_sm()
                                        .font_semibold()
                                        .w_fill();
                                    if record
                                        .messages_json
                                        .as_deref()
                                        .is_some_and(|raw| !raw.trim().is_empty())
                                    {
                                        let lines =
                                            message_lines(record.messages_json.as_deref());
                                        ui.scroll().w_fill().max_h(180.).gap(4).children(|ui| {
                                            for (role, content) in &lines {
                                                ui.text(format!("{role}：{content}"))
                                                    .text_sm()
                                                    .w_fill()
                                                    .selectable()
                                                    .line_height(18);
                                            }
                                        });
                                    } else {
                                        ui.text("—").text_sm().muted().w_fill();
                                    }
                                    ui.text("工具定义")
                                        .text_sm()
                                        .font_semibold()
                                        .w_fill();
                                    match pretty_tools(record.tools_json.as_deref()) {
                                        Some(tools) => {
                                            ui.scroll().w_fill().max_h(180.).children(|ui| {
                                                ui.text(tools)
                                                    .text_sm()
                                                    .mono()
                                                    .w_fill()
                                                    .selectable();
                                            });
                                        }
                                        None => {
                                            ui.text("该请求未携带工具定义")
                                                .text_sm()
                                                .muted()
                                                .w_fill();
                                        }
                                    }
                                }
                                if let Some(error) = record
                                    .error
                                    .as_deref()
                                    .filter(|text| !text.trim().is_empty())
                                {
                                    ui.text(error)
                                        .text_sm()
                                        .text_color(t.danger)
                                        .w_fill()
                                        .selectable();
                                }
                            }
                        });
                }
            }
        });
        self.requests_panel.expanded = expanded;
        if toggle_all {
            if show_details {
                self.requests_panel.expanded.clear();
                self.requests_panel.show_details = false;
            } else {
                self.requests_panel.expanded = self
                    .requests_panel
                    .records
                    .iter()
                    .map(|record| record.id.clone())
                    .collect();
                self.requests_panel.show_details = true;
            }
        }
        if refresh {
            self.requests_panel.last_fetch = Some(Instant::now());
            self.run(Call::Extension {
                action: Op::ModelRequests {
                    session: session.id.clone(),
                    limit: 200,
                },
            });
        }
    }

    pub(crate) fn model_requests_receive(&mut self, reply: &Reply) {
        if let Reply::ModelRequests(records) = reply {
            if let Some(current) = self.requests_panel.current_session.as_deref()
                && !records.is_empty()
                && records.iter().all(|record| record.session != current)
            {
                return;
            }
            self.requests_panel.records = records.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::Action;
    use aster_host::Host;
    use aster_protocol::Reply;
    use cpui_test::{Harness, Role, Setup};
    use tokio::sync::mpsc;

    fn record(
        id: &str,
        granularity: &str,
        status: &str,
        http_status: Option<u16>,
        duration_ms: Option<i64>,
    ) -> ModelRequestRecord {
        ModelRequestRecord {
            id: id.into(),
            session: "s1".into(),
            task: Some("task-1".into()),
            granularity: granularity.into(),
            provider: "test-provider".into(),
            model: if granularity == "http" {
                "gpt-http".into()
            } else {
                "gpt-turn".into()
            },
            status: status.into(),
            http_status,
            duration_ms,
            input: (granularity == "http").then_some(100),
            cached: (granularity == "http").then_some(20),
            output: (granularity == "http").then_some(50),
            reasoning: None,
            system_prompt: (granularity == "http").then(|| "You are a careful assistant.".into()),
            messages_json: (granularity == "http").then(|| {
                r#"[{"role":"system","content":"You are a careful assistant."},{"role":"user","content":"hello"}]"#
                    .into()
            }),
            tools_json: (granularity == "http")
                .then(|| r#"[{"type":"function","function":{"name":"search"}}]"#.into()),
            error: (status == "failed").then(|| "HTTP 500".into()),
            created: 100,
        }
    }

    fn label_texts(window: &Harness<Desktop>) -> Vec<String> {
        window
            .all(Role::Label)
            .into_iter()
            .filter_map(|node| node.name().map(str::to_owned))
            .collect()
    }

    #[test]
    fn requests_panel_shows_http_details_turn_summary_and_unknown_dashes() {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        let session = Session {
            id: "s1".into(),
            title: "Audit".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        app.requests_panel.records = vec![
            record("http-1", "http", "completed", Some(200), Some(120)),
            record("turn-1", "turn", "failed", None, None),
        ];
        app.requests_panel.current_session = Some("s1".into());
        app.requests_panel.last_fetch = Some(Instant::now());
        app.requests_panel.expanded.insert("http-1".into());
        app.requests_panel.expanded.insert("turn-1".into());
        app.open_tab(crate::workspace::Tab::Requests);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        let labels = label_texts(&window);
        assert!(labels.iter().any(|label| label == "LLM 请求审计"));
        assert!(
            labels
                .iter()
                .any(|label| label == "HTTP 请求 1 次 · 轮级记录 1 条")
        );
        assert!(labels.iter().any(|label| label == "gpt-http"));
        assert!(labels.iter().any(|label| label == "gpt-turn"));
        assert!(labels.iter().any(|label| label.contains("耗时 120 ms")));
        assert!(labels.iter().any(|label| label.contains("耗时 —")));
        assert!(labels.iter().any(|label| label.contains("HTTP 200")));
        assert!(labels.iter().any(|label| label.contains("HTTP —")));
        assert!(
            labels
                .iter()
                .any(|label| label == "输入 100 · 缓存 20 · 输出 50 · 推理 —")
        );
        assert!(
            labels
                .iter()
                .any(|label| label == "输入 — · 缓存 — · 输出 — · 推理 —")
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains("You are a careful assistant."))
        );
        assert!(labels.iter().any(|label| label.contains("user：hello")));
        assert!(
            labels
                .iter()
                .any(|label| label.contains("\"name\": \"search\""))
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains("子进程内部模型调用聚合"))
        );
        assert!(labels.iter().any(|label| label.contains("HTTP 500")));
        assert!(actions.try_recv().is_err());

        window
            .app
            .model_requests_receive(&Reply::ModelRequests(vec![record(
                "http-2",
                "http",
                "failed",
                Some(500),
                Some(8),
            )]));
        window.frame();
        assert_eq!(window.app.requests_panel.records.len(), 1);
        assert_eq!(window.app.requests_panel.records[0].id, "http-2");
        let labels = label_texts(&window);
        assert!(
            labels
                .iter()
                .any(|label| label == "HTTP 请求 1 次 · 轮级记录 0 条")
        );
    }

    #[test]
    fn requests_panel_empty_state_and_manual_refresh() {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        let session = Session {
            id: "s1".into(),
            title: "Audit".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        app.requests_panel.current_session = Some("s1".into());
        app.requests_panel.last_fetch = Some(Instant::now());
        app.open_tab(crate::workspace::Tab::Requests);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        assert!(window.find(Role::Label, "本会话暂无模型请求记录").is_some());
        window.click(Role::Button, "刷新");
        window.frame();
        let sent = std::iter::from_fn(|| actions.try_recv().ok()).collect::<Vec<_>>();
        assert!(sent.iter().any(|action| matches!(
            action,
            Action::Run(Call::Extension {
                action: Op::ModelRequests { session, limit: 200 }
            }) if session == "s1"
        )));
    }
}
