use super::*;
use aster_protocol::{McpService, Tool};
use cpui::CursorIcon;
use serde_json::{Map, Value};

fn chip(ui: &mut Ui<'_>, text: &str) {
    let t = ui.theme();
    ui.row().px(6).py(2).rounded(5).bg(t.muted).children(|ui| {
        ui.text(text).text_size(11).text_color(t.muted_foreground);
    });
}
fn matches_service(svc: &McpService, query: &str) -> bool {
    query.is_empty()
        || svc.name.to_lowercase().contains(query)
        || svc.origin.to_lowercase().contains(query)
        || svc.protocol.to_lowercase().contains(query)
        || svc.transport.to_lowercase().contains(query)
}

fn request(action: Op) -> Call {
    Call::Extension { action }
}

struct Field {
    key: String,
    kind: String,
    required: bool,
    help: String,
    input: String,
}
pub(super) struct Definition {
    name: String,
    search: String,
    description: String,
    schema: String,
    fields: Option<Vec<Field>>,
    raw: String,
    show_schema: bool,
    json: bool,
}

fn clipped(text: &str, n: usize) -> String {
    if text.len() <= n {
        return text.to_owned();
    }
    format!("{}\n… 已截断", &text[..text.floor_char_boundary(n)])
}

fn fields(schema: &Value) -> Option<Vec<Field>> {
    if ["allOf", "anyOf", "oneOf", "if", "$ref", "dependentSchemas"]
        .iter()
        .any(|k| schema.get(k).is_some())
    {
        return None;
    }
    let props = schema.get("properties")?.as_object()?;
    if props.is_empty() || props.len() > 12 {
        return None;
    }
    let mut out = Vec::new();
    for (key, spec) in props {
        let kind = spec["type"].as_str()?;
        if !matches!(kind, "string" | "boolean" | "integer" | "number")
            || key.len() > 96
            || spec.get("writeOnly").and_then(Value::as_bool) == Some(true)
        {
            return None;
        }
        let required = schema["required"]
            .as_array()
            .is_some_and(|v| v.iter().any(|n| n == key));
        let help = spec["description"]
            .as_str()
            .map(|s| clipped(s, 150))
            .or_else(|| spec.get("enum").map(|v| clipped(&v.to_string(), 160)))
            .unwrap_or_else(|| {
                match kind {
                    "integer" => "整数",
                    "number" => "数字",
                    "boolean" => "true 或 false",
                    _ => "文本",
                }
                .to_string()
            });
        out.push(Field {
            key: key.clone(),
            kind: kind.to_string(),
            required,
            help,
            input: String::new(),
        });
    }
    Some(out)
}

impl Definition {
    fn prepare(tool: &Tool) -> Self {
        let fields = fields(&tool.schema);
        let description = clipped(&tool.description, 1500);
        Self {
            search: format!("{} {}", tool.name, description).to_lowercase(),
            name: tool.name.clone(),
            description,
            schema: clipped(
                &serde_json::to_string_pretty(&tool.schema).unwrap_or_default(),
                12288,
            ),
            json: fields.is_none(),
            fields,
            raw: "{}".into(),
            show_schema: false,
        }
    }
    fn args(&self) -> Result<Value, String> {
        self.arguments(true)
    }

    fn arguments(&self, check_required: bool) -> Result<Value, String> {
        if self.json {
            let value = serde_json::from_str::<Value>(&self.raw).map_err(|_| "请检查 JSON 格式")?;
            return value
                .is_object()
                .then_some(value)
                .ok_or("请填写 JSON 对象".into());
        }
        let mut obj = Map::new();
        for f in self.fields.iter().flatten() {
            let raw = &f.input;
            if raw.is_empty() {
                if check_required && f.required {
                    return Err(format!("请填写 {}", f.key));
                }
                continue;
            }
            let invalid = || format!("{} 需要 {} 类型的值", f.key, f.kind);
            let value = match f.kind.as_str() {
                "string" => Value::String(raw.to_string()),
                "integer" => Value::from(raw.trim().parse::<i64>().map_err(|_| invalid())?),
                "number" => serde_json::from_str::<Value>(raw.trim())
                    .ok()
                    .filter(Value::is_number)
                    .ok_or_else(invalid)?,
                "boolean" => Value::Bool(raw.trim().parse::<bool>().map_err(|_| invalid())?),
                _ => return Err(invalid()),
            };
            obj.insert(f.key.clone(), value);
        }
        Ok(Value::Object(obj))
    }
    fn switch_editor(&mut self) -> Result<(), String> {
        let current = self.arguments(false)?;
        if self.json {
            let fields = self.fields.as_mut().ok_or("无法转换此参数结构")?;
            let values = current.as_object().ok_or("请填写 JSON 对象")?;
            let mut inputs = vec![String::new(); fields.len()];
            for (key, value) in values {
                let Some(i) = fields.iter().position(|f| f.key == *key) else {
                    return Err(format!("表单不包含 {key}，请继续使用 JSON 编辑"));
                };
                inputs[i] = match fields[i].kind.as_str() {
                    "integer" if value.is_i64() => value.to_string(),
                    "number" if value.is_number() => value.to_string(),
                    "boolean" if value.is_boolean() => value.to_string(),
                    "string" if value.as_str().is_some_and(|v| !v.is_empty()) => {
                        value.as_str().unwrap().into()
                    }
                    _ => return Err(format!("表单无法完整保留 {key} 的值，请继续使用 JSON 编辑")),
                };
            }
            for (field, input) in fields.iter_mut().zip(inputs) {
                field.input = input;
            }
        } else {
            self.raw = serde_json::to_string_pretty(&current).map_err(|_| "无法编码参数")?;
        }
        self.json = !self.json;
        Ok(())
    }

    fn form(&mut self, ui: &mut Ui<'_>, out: &mut Changes) {
        let t = ui.theme();
        if !self.description.is_empty() {
            ui.text(&self.description).muted().w_fill().line_clamp(4);
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text("调用参数").font_semibold().w_fill();
            if self.fields.is_some()
                && ui
                    .button(if self.json {
                        "填写表单"
                    } else {
                        "编辑 JSON"
                    })
                    .small()
                    .ghost()
                    .clicked()
                && let Err(e) = self.switch_editor()
            {
                out.error = Some(e);
            }
            if ui
                .button(if self.show_schema {
                    "收起约束"
                } else {
                    "查看约束"
                })
                .small()
                .outline()
                .clicked()
            {
                self.show_schema = !self.show_schema;
            }
        });
        if self.show_schema {
            ui.scroll()
                .h(115)
                .w_fill()
                .p(10)
                .rounded(10)
                .bg(t.background)
                .children(|ui| {
                    ui.text(&self.schema).text_sm().w_fill().selectable();
                });
        }
        if self.json {
            ui.textarea(&mut self.raw)
                .multiline(3)
                .w_fill()
                .placeholder("JSON 对象");
        } else {
            for field in self.fields.iter_mut().flatten() {
                ui.key(&field.key, |ui| {
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        ui.text(&field.key).font_medium().line_clamp(1).w_fill();
                        label(ui, if field.required { "必填" } else { "可选" });
                    });
                    ui.text_input(&mut field.input)
                        .w_fill()
                        .placeholder(&field.help);
                });
            }
        }
    }
}

pub(super) enum Update {
    Services(Vec<McpService>),
    Catalog(String, Vec<Definition>),
    Result(String, String),
}

impl Update {
    pub(super) fn prepare(call: &Call, reply: &Reply) -> Option<Self> {
        let Call::Extension { action } = call else {
            return None;
        };
        match (action, reply) {
            (Op::Services, Reply::Services(services)) => Some(Self::Services(services.clone())),
            (Op::Tools { server }, Reply::Tools(tools)) => Some(Self::Catalog(
                server.clone(),
                tools.iter().map(Definition::prepare).collect(),
            )),
            (Op::Result { approval }, Reply::ToolResult(result)) => Some(Self::Result(
                approval.clone(),
                serde_json::to_string_pretty(&result).unwrap_or_default(),
            )),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Browser {
    services: Vec<McpService>,
    server: String,
    tools: Vec<Definition>,
    selected: usize,
    filter: String,
    service_filter: String,
    discovered: bool,
    result_id: String,
    result: String,
}

impl Browser {
    pub(super) fn receive(&mut self, update: Update) {
        match update {
            Update::Services(items) => {
                let same = items
                    .iter()
                    .any(|service| service.name == self.server && self.services.contains(service));
                if !same {
                    *self = Self::default();
                }
                self.services = items;
            }
            Update::Catalog(server, items) if server == self.server => {
                self.tools = items;
                self.discovered = true;
                self.selected = 0;
                self.filter.clear();
            }
            Update::Result(id, raw) if id == self.result_id => self.result = raw,
            _ => (),
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        let t = ui.theme();
        ui.row().w_fill().items_end().gap(10).children(|ui| {
            ui.column().gap(3).w_fill().children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.text("MCP 服务器").text_size(16).font_semibold();
                    ui.text(format!("{} 个服务", self.services.len()))
                        .text_sm()
                        .muted();
                });
                ui.text("配置在主机上的 MCP 服务与工具；从已连接的服务选择工具，核对参数后提交给当前会话审批。")
                    .muted()
                    .text_sm()
                    .w_fill()
                    .line_height(18);
            });
            if icon(ui, "刷新服务", I::Refresh) {
                out.call(request(Op::Services));
            }
        });
        if !view.role.can_review() {
            label(ui, "当前设备没有工具访问权限");
            return;
        }
        panel(ui, |ui| {
            if self.services.len() > 3 {
                ui.text_input(&mut self.service_filter)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .placeholder("搜索服务名称、地址或协议");
            }
            if self.services.is_empty() {
                named(
                    ui,
                    "尚未配置服务",
                    "由管理员在 Server 中添加 [mcp.名称] 后刷新。",
                    I::Modules,
                );
            }
            let query = self.service_filter.trim().to_lowercase();
            let mut shown = 0;
            for svc in self
                .services
                .iter()
                .filter(|svc| matches_service(svc, &query))
            {
                shown += 1;
                ui.key(&svc.name, |ui| {
                    let remote = svc.transport == "http";
                    let active = self.server == svc.name;
                    let subtitle = if remote {
                        format!("{}  ·  {}", svc.origin, svc.protocol)
                    } else {
                        format!("本机进程  ·  stdio  ·  {}", svc.protocol)
                    };
                    let mut discover = false;
                    let (_, row) = ui
                        .row()
                        .w_fill()
                        .gap(10)
                        .items_center()
                        .bg(t.background)
                        .border(1, t.border)
                        .rounded(10)
                        .p(10)
                        .hover(|s| s.border(1, t.border_strong))
                        .children_with_response(|ui| {
                            ui.row().p(8).rounded(9).bg(t.muted).children(|ui| {
                                ui.icon(if remote { I::Globe } else { I::Prompt })
                                    .size(16)
                                    .text_color(t.muted_foreground);
                            });
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.row().w_fill().gap(6).items_center().children(|ui| {
                                    ui.text(&svc.name).font_medium().line_clamp(1);
                                    chip(ui, if remote { "HTTP" } else { "stdio" });
                                    if svc.authenticated {
                                        badge(ui, "已配置凭据", t.success);
                                    }
                                });
                                ui.text(&subtitle).muted().text_sm().w_fill().line_clamp(1);
                            });
                            let button = ui.button(if active {
                                "重新发现"
                            } else {
                                "发现工具"
                            });
                            if (if active {
                                button.outline()
                            } else {
                                button.primary()
                            })
                            .clicked()
                            {
                                discover = true;
                            }
                        });
                    if row.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if row.clicked() {
                        discover = true;
                    }
                    if discover {
                        self.server = svc.name.clone();
                        self.tools.clear();
                        self.filter.clear();
                        self.selected = 0;
                        self.discovered = false;
                        out.call(request(Op::Tools {
                            server: svc.name.clone(),
                        }));
                    }
                });
            }
            if shown == 0 && !query.is_empty() {
                label(ui, "没有匹配的服务");
            }
        });
        if self.discovered && self.tools.is_empty() {
            label(ui, "服务未提供可调用工具。");
        } else if !self.tools.is_empty() {
            panel(ui, |ui| {
                ui.row().gap(10).w_fill().items_center().children(|ui| {
                    ui.text(&self.server).font_semibold().w_fill();
                    badge(ui, &format!("{} 个工具", self.tools.len()), t.accent);
                });
                if self.tools.len() > 5 {
                    ui.text_input(&mut self.filter)
                        .placeholder("搜索名称或功能")
                        .w_fill();
                }
                let query = self.filter.trim().to_lowercase();
                let options: Vec<_> = self
                    .tools
                    .iter()
                    .enumerate()
                    .filter(|(_, tool)| tool.search.contains(&query))
                    .map(|(i, tool)| (i, tool.name.as_str()))
                    .collect();
                if options.is_empty() {
                    label(ui, "未找到匹配的工具");
                    return;
                }
                if !options.iter().any(|(n, _)| *n == self.selected) {
                    self.selected = options[0].0;
                }
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.selected, &options).w_fill()
                );
                let tool = &mut self.tools[self.selected];
                ui.key((&self.server, self.selected), |ui| tool.form(ui, out));
                let session = view.active.as_ref().filter(|s| !s.archived);
                ui.row().w_fill().gap(9).items_center().children(|ui| {
                    ui.icon(I::ShieldCheck).size(17).text_color(t.accent);
                    ui.text(
                        session
                            .map(|s| format!("审批会话   {}", s.title))
                            .unwrap_or_else(|| "请先打开一个未归档会话".into()),
                    )
                    .muted()
                    .w_fill()
                    .line_clamp(1);
                    if ui
                        .button("提交审批")
                        .primary()
                        .disabled(session.is_none())
                        .clicked()
                        && let Some(s) = session
                    {
                        match tool.args() {
                            Ok(arguments) => out.call(request(Op::Invoke {
                                server: self.server.clone(),
                                tool: tool.name.clone(),
                                arguments,
                                session: s.id.clone(),
                            })),
                            Err(e) => out.error = Some(e),
                        }
                    }
                });
            });
        }
        let mut history = view.approvals.iter().filter(|a| a.kind == "mcp").peekable();
        if history.peek().is_some() {
            ui.text("当前会话 · 调用记录").font_semibold();
        }
        for a in history {
            ui.key(&a.id, |ui| {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(9).items_center().children(|ui| {
                        state(ui, &a.state);
                        let title = view
                            .reviews
                            .get(&a.id)
                            .and_then(|v| v.lines().next())
                            .unwrap_or(&a.kind);
                        ui.text(title).w_fill().line_clamp(1);
                        if a.state == "pending" && ui.button("查看审批").outline().clicked() {
                            out.session = Some(a.session.clone());
                        }
                        if matches!(a.state.as_str(), "completed" | "failed")
                            && ui.button("读取结果").outline().clicked()
                        {
                            self.result_id = a.id.clone();
                            self.result.clear();
                            ui.open_dialog(("mcp-output", &a.id));
                            out.call(request(Op::Result {
                                approval: a.id.clone(),
                            }));
                        }
                    });
                });
            });
            if self.result_id == a.id {
                let title = view
                    .reviews
                    .get(&a.id)
                    .and_then(|v| v.lines().next())
                    .unwrap_or("MCP");
                ui.dialog(("mcp-output", &a.id))
                    .title("工具返回的内容")
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            state(ui, &a.state);
                            ui.text(title).w_fill().font_medium().line_clamp(1);
                            if !self.result.is_empty() && icon(ui, "复制完整结果", I::Copy) {
                                ui.copy_text(&self.result);
                            }
                        });
                        let height = (ui.window_size().1 * 0.42).clamp(110., 370.);
                        ui.scroll()
                            .w_fill()
                            .h(height)
                            .p(12)
                            .rounded(10)
                            .bg(t.background)
                            .children(|ui| {
                                if self.result.is_empty() {
                                    label(ui, "正在获取结果…");
                                } else {
                                    ui.text(clipped(&self.result, 32768))
                                        .text_sm()
                                        .w_fill()
                                        .selectable();
                                }
                            });
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            if ui.button("重新获取").ghost().clicked() {
                                out.call(request(Op::Result {
                                    approval: a.id.clone(),
                                }));
                            }
                            ui.spacer();
                            if ui.button("完成").primary().clicked() {
                                ui.close_dialog(("mcp-output", &a.id));
                                self.result.clear();
                                self.result_id.clear();
                            }
                        });
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Definition {
        Definition::prepare(&Tool {
            name: "probe".into(),
            description: "analysis".into(),
            schema: json!({
            "type":"object","properties":{"message":{"type":"string"},"limit":{"type":"integer"},
                "safe":{"type":"boolean"}},"required":["message"]}),
        })
    }

    #[test]
    fn editing_modes_do_not_silently_discard_parameters() {
        let mut entry = example();
        assert!(entry.args().is_err());
        entry.switch_editor().unwrap();
        entry.raw = r#"{"message":"line 1\nline 2","limit":12,"safe":false}"#.into();
        let wanted = entry.args().unwrap();
        entry.switch_editor().unwrap();
        assert_eq!(entry.args().unwrap(), wanted);
        entry.switch_editor().unwrap();
        let old = entry.raw.clone();
        entry.raw = r#"{"message":"test","extra":123}"#.into();
        assert!(entry.switch_editor().is_err());
        assert!(entry.json && entry.raw.contains("extra"));
        entry.raw = old;
        assert_eq!(entry.args().unwrap(), wanted);
    }

    #[test]
    fn ignore_results_for_other_services_or_approvals() {
        let mut browser = Browser {
            server: "a".into(),
            result_id: "x".into(),
            ..Default::default()
        };
        browser.receive(Update::Catalog("b".into(), vec![example()]));
        browser.receive(Update::Result("y".into(), "other".into()));
        assert!(browser.tools.is_empty() && browser.result.is_empty());
        browser.receive(Update::Catalog("a".into(), vec![example()]));
        browser.receive(Update::Result("x".into(), "done".into()));
        assert_eq!(browser.tools.len(), 1);
        assert_eq!(browser.result, "done");
    }

    #[test]
    fn service_filter_matches_name_origin_protocol_and_transport() {
        let service = McpService {
            name: "Review".into(),
            transport: "http".into(),
            origin: "https://mcp.example.test".into(),
            protocol: "2025-06-18".into(),
            authenticated: true,
        };
        assert!(matches_service(&service, ""));
        assert!(matches_service(&service, "review"));
        assert!(matches_service(&service, "mcp.example"));
        assert!(matches_service(&service, "http"));
        assert!(matches_service(&service, "2025-06-18"));
        assert!(!matches_service(&service, "stdio"));
    }
}
