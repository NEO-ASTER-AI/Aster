use super::*;
use aster_protocol::{
    McpEndpointInput, McpOAuthStart, McpOAuthState, McpService, SecretString, Tool,
};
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

pub(crate) fn parse_add(
    name: &str,
    endpoint: &str,
    secret: &str,
) -> Result<(String, McpEndpointInput, Option<SecretString>), &'static str> {
    if name.trim().is_empty() {
        return Err("请填写名字");
    }
    if name != name.trim() {
        return Err("名字不能以空白开头或结尾");
    }
    if name.len() > 128 {
        return Err("名字不能超过 128 个字符");
    }
    if name.chars().any(char::is_control) {
        return Err("名字不能包含控制字符");
    }
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        return Err("请填写地址或命令");
    }
    let secret = if secret.is_empty() {
        None
    } else {
        let value = secret.trim_end_matches(['\n', '\r']);
        if value.is_empty()
            || value.len() > 8192
            || !value.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err("密钥只能包含可打印 ASCII 字符，且不能超过 8192 字节");
        }
        Some(SecretString::new(value.to_owned()))
    };
    let lower = endpoint.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if endpoint.len() > 4096 {
            return Err("地址过长");
        }
        if endpoint
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("地址不能包含空白或控制字符");
        }
        return Ok((
            name.to_owned(),
            McpEndpointInput::Http {
                url: endpoint.to_owned(),
            },
            secret,
        ));
    }
    let first = endpoint.split_whitespace().next().unwrap_or_default();
    if first.contains("://") {
        return Err("仅支持 http(s) URL 或本地命令，不支持该协议");
    }
    if endpoint.len() > 4096 {
        return Err("命令过长");
    }
    if endpoint.chars().any(char::is_control) {
        return Err("命令不能包含控制字符");
    }
    if secret.is_some() {
        return Err("命令行服务不支持在界面填写密钥");
    }
    Ok((
        name.to_owned(),
        McpEndpointInput::Stdio {
            command: endpoint.to_owned(),
        },
        None,
    ))
}

fn is_http_endpoint(endpoint: &str) -> bool {
    let lower = endpoint.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn valid_header_name(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn parse_header_lines(input: &str) -> Result<Vec<(String, SecretString)>, String> {
    let mut headers: Vec<(String, SecretString)> = Vec::new();
    for (index, raw) in input.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(format!("Header 第 {} 行格式应为 Name: Value", index + 1));
        };
        let key = key.trim();
        if !valid_header_name(key) {
            return Err(format!("Header 第 {} 行名称不合法", index + 1));
        }
        if headers
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(key))
        {
            return Err(format!("Header 第 {} 行名称重复：{key}", index + 1));
        }
        let value = value.trim();
        if value.is_empty() {
            return Err(format!("Header 第 {} 行缺少值", index + 1));
        }
        if value.len() > 8192
            || !value
                .bytes()
                .all(|byte| byte == b'\t' || (0x20..=0x7e).contains(&byte))
        {
            return Err(format!(
                "Header 第 {} 行的值只能包含可打印 ASCII 字符，且不能超过 8192 字节",
                index + 1
            ));
        }
        headers.push((key.to_owned(), SecretString::new(value.to_owned())));
    }
    Ok(headers)
}

fn parse_env_lines(input: &str) -> Result<Vec<(String, SecretString)>, String> {
    let mut env: Vec<(String, SecretString)> = Vec::new();
    for (index, raw) in input.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("环境变量第 {} 行格式应为 KEY=VALUE", index + 1));
        };
        let key = key.trim();
        if key.is_empty()
            || key.len() > 128
            || key.contains('=')
            || key.contains('\0')
            || key.chars().any(char::is_control)
        {
            return Err(format!("环境变量第 {} 行名称不合法", index + 1));
        }
        if key == "HOME" || key == "npm_config_cache" {
            return Err("环境变量不能覆盖 HOME 或 npm_config_cache".into());
        }
        if env.iter().any(|(existing, _)| existing == key) {
            return Err(format!("环境变量第 {} 行名称重复：{key}", index + 1));
        }
        let value = value.trim();
        if value.contains('\0') || value.len() > 8192 {
            return Err(format!("环境变量第 {} 行的值不合法", index + 1));
        }
        env.push((key.to_owned(), SecretString::new(value.to_owned())));
    }
    Ok(env)
}

type SecretPairs = Vec<(String, SecretString)>;
type AdvancedPairs = (SecretPairs, SecretPairs);

pub(crate) fn parse_advanced_both(
    endpoint: &str,
    has_secret: bool,
    headers: &str,
    env: &str,
) -> Result<AdvancedPairs, String> {
    let parsed_headers = parse_header_lines(headers)?;
    let parsed_env = parse_env_lines(env)?;
    let http = is_http_endpoint(endpoint);
    if !http && !parsed_headers.is_empty() {
        return Err("命令行（stdio）服务不支持自定义 Header".into());
    }
    if http && !parsed_env.is_empty() {
        return Err("HTTP 服务不支持环境变量".into());
    }
    if http
        && has_secret
        && parsed_headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("authorization"))
    {
        return Err("已填写 Bearer 密钥时不能再用 Header 设置 Authorization".into());
    }
    Ok((parsed_headers, parsed_env))
}

fn oauth_request(name: &str, url: &str) -> Result<(String, String), &'static str> {
    let name = name.trim();
    let url = url.trim();
    if name.is_empty() {
        return Err("请填写 OAuth 服务名");
    }
    if name.len() > 128 || name.chars().any(char::is_control) {
        return Err("OAuth 服务名不合法");
    }
    if !is_http_endpoint(url) {
        return Err("OAuth 授权需要 HTTP 地址（以 http:// 或 https:// 开头）");
    }
    if url.len() > 4096 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("OAuth 地址不能包含空白或控制字符");
    }
    Ok((name.to_owned(), url.to_owned()))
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
    Added(String, Vec<McpService>),
    Removed(String, Vec<McpService>),
    Catalog(String, Vec<Definition>),
    Result(String, String),
    OAuthStart(McpOAuthStart),
    OAuthState(McpOAuthState),
}

impl Update {
    pub(super) fn prepare(call: &Call, reply: &Reply) -> Option<Self> {
        let Call::Extension { action } = call else {
            return None;
        };
        match (action, reply) {
            (Op::Services, Reply::Services(services)) => Some(Self::Services(services.clone())),
            (Op::AddServer { name, .. }, Reply::Services(services))
            | (Op::AddServerAdvanced { name, .. }, Reply::Services(services)) => {
                Some(Self::Added(name.clone(), services.clone()))
            }
            (Op::StartMcpOAuth { .. }, Reply::McpOAuthStart(start)) => {
                Some(Self::OAuthStart(start.clone()))
            }
            (
                Op::CompleteMcpOAuth { .. } | Op::McpOAuthStatus { .. },
                Reply::McpOAuthState(state),
            ) => Some(Self::OAuthState(state.clone())),
            (Op::RemoveServer { name }, Reply::Services(services)) => {
                Some(Self::Removed(name.clone(), services.clone()))
            }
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
    draft_name: String,
    draft_endpoint: String,
    draft_secret: String,
    draft_headers: String,
    draft_env: String,
    show_advanced: bool,
    pending_add: Option<String>,
    pending_remove: Option<String>,
    remove_target: Option<String>,
    close_add: bool,
    oauth_name: String,
    oauth_url: String,
    oauth_auth_url: String,
    oauth_callback: String,
    oauth_status: String,
    oauth_error: String,
    oauth_completed: bool,
    pending_tools: Option<String>,
    pending_open_oauth: bool,
}

impl Browser {
    pub(crate) fn services(&self) -> &[McpService] {
        &self.services
    }

    pub(crate) fn select_service(&mut self, name: &str) {
        self.server = name.to_owned();
        self.tools.clear();
        self.selected = 0;
        self.filter.clear();
        self.result_id.clear();
        self.result.clear();
        self.discovered = false;
        self.pending_tools = Some(name.to_owned());
    }

    fn clear_add_drafts(&mut self) {
        self.draft_name.clear();
        self.draft_endpoint.clear();
        self.draft_secret.clear();
        self.draft_headers.clear();
        self.draft_env.clear();
        self.pending_add = None;
    }

    fn clear_oauth_state(&mut self) {
        self.oauth_auth_url.clear();
        self.oauth_callback.clear();
        self.oauth_status.clear();
        self.oauth_error.clear();
        self.oauth_completed = false;
    }

    pub(super) fn receive(&mut self, update: Update) -> Vec<Call> {
        match update {
            Update::Services(items) => {
                let same = items
                    .iter()
                    .any(|service| service.name == self.server && self.services.contains(service));
                if !same {
                    self.server.clear();
                    self.tools.clear();
                    self.selected = 0;
                    self.filter.clear();
                    self.discovered = false;
                    self.result_id.clear();
                    self.result.clear();
                }
                if self
                    .pending_add
                    .as_ref()
                    .is_some_and(|name| !items.iter().any(|service| &service.name == name))
                {
                    self.pending_add = None;
                }
                if self
                    .pending_remove
                    .as_ref()
                    .is_some_and(|name| !items.iter().any(|service| &service.name == name))
                {
                    self.pending_remove = None;
                }
                self.services = items;
                if let Some(name) = self.pending_tools.take()
                    && self.services.iter().any(|service| service.name == name)
                {
                    self.server = name.clone();
                    self.tools.clear();
                    self.filter.clear();
                    self.selected = 0;
                    self.discovered = false;
                    return vec![request(Op::Tools { server: name })];
                }
                vec![]
            }
            Update::Added(name, items) => {
                self.services = items;
                self.close_add = true;
                self.clear_add_drafts();
                self.server = name.clone();
                self.tools.clear();
                self.filter.clear();
                self.selected = 0;
                self.discovered = false;
                vec![request(Op::Tools { server: name })]
            }
            Update::Removed(name, items) => {
                self.services = items;
                if self.pending_remove.as_deref() == Some(name.as_str()) {
                    self.pending_remove = None;
                }
                if !self
                    .services
                    .iter()
                    .any(|service| service.name == self.server)
                {
                    self.server.clear();
                    self.tools.clear();
                    self.filter.clear();
                    self.selected = 0;
                    self.discovered = false;
                }
                vec![]
            }
            Update::Catalog(server, items) if server == self.server => {
                self.tools = items;
                self.discovered = true;
                self.selected = 0;
                self.filter.clear();
                vec![]
            }
            Update::Result(id, raw) if id == self.result_id => {
                self.result = raw;
                vec![]
            }
            Update::OAuthStart(start) => {
                self.oauth_name = start.name.clone();
                self.oauth_auth_url = start.auth_url.clone();
                self.oauth_callback.clear();
                self.oauth_completed = false;
                self.oauth_error.clear();
                self.oauth_status = format!(
                    "等待浏览器授权（state: {}），请打开授权链接或粘贴回调地址",
                    start.state
                );
                vec![]
            }
            Update::OAuthState(state) => {
                self.oauth_name = state.name.clone();
                if state.completed {
                    self.oauth_completed = true;
                    self.oauth_error.clear();
                    self.oauth_status = "授权完成，凭据已保存到 Server 的 0600 私有文件".into();
                    self.pending_tools = Some(state.name.clone());
                    return vec![request(Op::Services)];
                }
                if let Some(error) = &state.error {
                    self.oauth_completed = false;
                    self.oauth_error = error.clone();
                    self.oauth_status.clear();
                } else if state.authenticated {
                    self.oauth_completed = true;
                    self.oauth_status = "已授权".into();
                } else {
                    self.oauth_status = "等待授权完成…".into();
                }
                vec![]
            }
            _ => vec![],
        }
    }
    fn oauth_section(&mut self, ui: &mut Ui<'_>, out: &mut Changes) {
        let t = ui.theme();
        label(ui, "服务名");
        ui.text_input(&mut self.oauth_name)
            .w_fill()
            .aria_label("OAuth 服务名")
            .placeholder("例如 github");
        label(ui, "HTTP 地址");
        ui.text_input(&mut self.oauth_url)
            .w_fill()
            .aria_label("OAuth HTTP 地址")
            .placeholder("https://example.com/mcp");
        let check = oauth_request(&self.oauth_name, &self.oauth_url);
        if let Err(message) = &check {
            ui.text(*message).text_color(t.danger).text_sm().w_fill();
        }
        let mut start = false;
        let mut query = false;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            if ui
                .button("开始 OAuth 授权")
                .outline()
                .small()
                .disabled(check.is_err())
                .clicked()
            {
                start = true;
            }
            if ui.button("查询授权状态").ghost().small().clicked() {
                query = true;
            }
        });
        if start && let Ok((name, url)) = check.clone() {
            self.clear_oauth_state();
            self.oauth_status = "正在发现授权服务器并注册客户端…".into();
            out.call(request(Op::StartMcpOAuth { name, url }));
        }
        if query && let Ok((name, _)) = check.clone() {
            out.call(request(Op::McpOAuthStatus { name }));
        }
        if !self.oauth_auth_url.is_empty() {
            label(ui, "授权链接（只读）");
            let auth_url = self.oauth_auth_url.clone();
            let mut copy = false;
            let mut open_browser = false;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.scroll()
                    .w_fill()
                    .h(58)
                    .p(8)
                    .rounded(8)
                    .bg(t.background)
                    .border(1, t.border)
                    .children(|ui| {
                        ui.text(&auth_url).text_sm().mono().w_fill().selectable();
                    });
                if icon(ui, "复制授权链接", I::Copy) {
                    copy = true;
                }
                if ui.button("打开浏览器").small().outline().clicked() {
                    open_browser = true;
                }
            });
            if copy {
                ui.copy_text(&self.oauth_auth_url);
            }
            if open_browser {
                match std::process::Command::new("xdg-open")
                    .arg(&self.oauth_auth_url)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    Ok(_) => {
                        self.oauth_status =
                            "已尝试打开系统浏览器；若未弹出请复制链接手动打开。".into();
                    }
                    Err(error) => {
                        self.oauth_error =
                            format!("无法自动打开浏览器（{error}），请复制链接手动打开。");
                    }
                }
            }
            ui.text("浏览器完成授权后会跳转到本机回环地址并自动回调；若无法自动回调，请把浏览器地址栏里的完整回调地址粘贴到下面。")
                .muted()
                .text_sm()
                .w_fill();
            label(ui, "回调地址");
            ui.text_input(&mut self.oauth_callback)
                .w_fill()
                .aria_label("OAuth 回调地址")
                .placeholder("http://127.0.0.1:.../callback?code=...&state=...");
            let mut complete = false;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.spacer();
                if ui
                    .button("完成授权")
                    .primary()
                    .disabled(self.oauth_callback.trim().is_empty())
                    .clicked()
                {
                    complete = true;
                }
            });
            if complete && let Ok((name, url)) = check.clone() {
                out.call(request(Op::CompleteMcpOAuth {
                    name,
                    url,
                    callback_url: self.oauth_callback.trim().to_owned(),
                }));
            }
        }
        if !self.oauth_status.is_empty() {
            ui.text(&self.oauth_status).muted().text_sm().w_fill();
        }
        if !self.oauth_error.is_empty() {
            ui.text(&self.oauth_error)
                .text_color(t.danger)
                .text_sm()
                .w_fill();
        }
        if self.oauth_completed {
            ui.text("授权已完成，可以关闭此窗口。")
                .text_color(t.success)
                .text_sm()
                .w_fill();
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        let t = ui.theme();
        if self.close_add {
            ui.close_dialog("mcp-add");
            self.close_add = false;
        }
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
            if ui
                .button("公共市场")
                .small()
                .outline()
                .icon(I::Globe)
                .clicked()
            {
                out.open_page = Some(crate::Page::Market);
                out.call(request(Op::RemoteCatalogStatus));
            }
            if view.role == Role::Admin
                && ui
                    .button("添加 MCP 服务器")
                    .small()
                    .outline()
                    .icon(I::Plus)
                    .clicked()
            {
                self.clear_add_drafts();
                ui.open_dialog("mcp-add");
            }
        });
        let add_check = parse_add(&self.draft_name, &self.draft_endpoint, &self.draft_secret);
        let advanced_check = parse_advanced_both(
            &self.draft_endpoint,
            !self.draft_secret.is_empty(),
            &self.draft_headers,
            &self.draft_env,
        );
        ui.dialog("mcp-add")
            .title("添加 MCP 服务器")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                label(ui, "名字");
                ui.text_input(&mut self.draft_name)
                    .w_fill()
                    .aria_label("名字")
                    .placeholder("例如 github");
                label(ui, "地址或命令");
                ui.text_input(&mut self.draft_endpoint)
                    .w_fill()
                    .aria_label("地址或命令")
                    .placeholder("https://example.com/mcp 或 npx my-server");
                label(ui, "密钥（可选，仅 HTTP Bearer）");
                ui.text_input(&mut self.draft_secret)
                    .w_fill()
                    .password()
                    .aria_label("密钥（可选，仅 HTTP Bearer）")
                    .placeholder("仅用于 HTTP Bearer 认证");
                ui.text("密钥仅写入 Server 的 0600 私有 token 文件，不会回传；命令行（stdio）服务不支持密钥。")
                    .muted()
                    .text_sm()
                    .w_fill();
                ui.text("命令会在 Server 机器上解析并执行（不经过 shell），运行在独立私有目录中；只添加可信命令。支持 HTTP 自定义 Header、OAuth 授权与 stdio 自定义环境变量，值只写入 Server 的 0600 私有文件，不会回传。")
                    .muted()
                    .text_sm()
                    .w_fill();
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if ui
                        .button(if self.show_advanced {
                            "收起高级设置"
                        } else {
                            "高级设置（自定义 Header / 环境变量）"
                        })
                        .small()
                        .ghost()
                        .clicked()
                    {
                        self.show_advanced = !self.show_advanced;
                    }
                    if matches!(&add_check, Ok((_, McpEndpointInput::Http { .. }, _)))
                        && ui.button("OAuth 授权").small().outline().clicked()
                        && let Ok((name, McpEndpointInput::Http { url }, _)) = &add_check
                    {
                        self.oauth_name = name.clone();
                        self.oauth_url = url.clone();
                        self.clear_oauth_state();
                        self.pending_open_oauth = true;
                    }
                });
                if self.show_advanced {
                    label(ui, "HTTP 自定义 Header（每行 Name: Value）");
                    ui.textarea(&mut self.draft_headers)
                        .multiline(3)
                        .w_fill()
                        .aria_label("HTTP 自定义 Header")
                        .placeholder("X-Api-Key: ...");
                    label(ui, "stdio 环境变量（每行 KEY=VALUE）");
                    ui.textarea(&mut self.draft_env)
                        .multiline(3)
                        .w_fill()
                        .aria_label("stdio 环境变量")
                        .placeholder("API_KEY=...");
                    ui.text("HTTP 服务仅支持自定义 Header（Bearer 密钥与 Header 中的 Authorization 互斥）；命令行（stdio）服务仅支持环境变量，且不能覆盖 HOME 或 npm_config_cache。")
                        .muted()
                        .text_sm()
                        .w_fill();
                }
                if let Err(message) = &add_check {
                    ui.text(*message)
                        .text_color(t.danger)
                        .text_sm()
                        .w_fill();
                }
                if let Err(message) = &advanced_check {
                    ui.text(message)
                        .text_color(t.danger)
                        .text_sm()
                        .w_fill();
                }
                if let Some(name) = &self.pending_add {
                    ui.text(format!("正在添加 {name}…"))
                        .muted()
                        .text_sm();
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button("取消").outline().clicked() {
                        ui.close_dialog("mcp-add");
                        self.clear_add_drafts();
                    }
                    let pending = self.pending_add.is_some();
                    if ui
                        .button(if pending { "正在添加…" } else { "添加服务" })
                        .primary()
                        .disabled(add_check.is_err() || advanced_check.is_err() || pending)
                        .clicked()
                        && let Ok((name, endpoint, secret)) = add_check.clone()
                        && let Ok((extra_headers, extra_env)) = advanced_check.clone()
                    {
                        if extra_headers.is_empty() && extra_env.is_empty() {
                            out.call(request(Op::AddServer {
                                name: name.clone(),
                                endpoint,
                                secret,
                            }));
                        } else {
                            out.call(request(Op::AddServerAdvanced {
                                name: name.clone(),
                                endpoint,
                                secret,
                                extra_headers,
                                extra_env,
                            }));
                        }
                        self.draft_secret.clear();
                        self.pending_add = Some(name);
                    }
                });
            });
        if ui.dialog_dismissed("mcp-add") {
            self.clear_add_drafts();
        }
        if self.pending_open_oauth {
            self.pending_open_oauth = false;
            ui.close_dialog("mcp-add");
            ui.open_dialog("mcp-oauth");
        }
        ui.dialog("mcp-oauth")
            .title("MCP OAuth 授权")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("通过 OAuth 2.1（PKCE S256 + 动态客户端注册）为 HTTP MCP 服务获取访问令牌；令牌只写入 Server 的 0600 私有文件，不会回传。")
                    .muted()
                    .text_sm()
                    .w_fill();
                self.oauth_section(ui, out);
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button("关闭").outline().clicked() {
                        ui.close_dialog("mcp-oauth");
                    }
                });
            });
        ui.dialog("mcp-remove")
            .title("移除该服务？")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("只移除通过界面添加的动态服务；Server 主机配置中的静态服务会被主机拒绝。")
                    .muted()
                    .text_sm()
                    .w_fill();
                if let Some(name) = &self.remove_target {
                    ui.text(format!("要移除的服务：{name}")).text_sm().w_fill();
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button("取消").outline().clicked() {
                        ui.close_dialog("mcp-remove");
                        self.remove_target = None;
                    }
                    let can_remove = self.remove_target.is_some();
                    if ui
                        .button("确认移除")
                        .primary()
                        .disabled(!can_remove)
                        .clicked()
                        && let Some(name) = self.remove_target.take()
                    {
                        out.call(request(Op::RemoveServer { name: name.clone() }));
                        self.pending_remove = Some(name);
                        ui.close_dialog("mcp-remove");
                    }
                });
            });
        if ui.dialog_dismissed("mcp-remove") {
            self.remove_target = None;
        }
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
                    "由管理员在 Server 中添加 [mcp.名称]，或在管理员设备上点击「添加 MCP 服务器」。",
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
                    let mut remove = false;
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
                            // Keep the primary 发现工具 button rightmost so its anchor position stays stable.
                            if view.role == Role::Admin
                                && remote
                                && ui.button("OAuth 授权").small().outline().clicked()
                            {
                                self.oauth_name = svc.name.clone();
                                self.oauth_url = svc.origin.clone();
                                self.oauth_auth_url.clear();
                                self.oauth_callback.clear();
                                self.oauth_status.clear();
                                self.oauth_error.clear();
                                self.oauth_completed = false;
                                self.pending_open_oauth = true;
                            }
                            if view.role == Role::Admin && icon(ui, "移除", I::Trash) {
                                remove = true;
                            }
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
                    if remove {
                        self.remove_target = Some(svc.name.clone());
                        self.pending_remove = None;
                        ui.open_dialog("mcp-remove");
                    } else {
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
        let _ = browser.receive(Update::Catalog("b".into(), vec![example()]));
        let _ = browser.receive(Update::Result("y".into(), "other".into()));
        assert!(browser.tools.is_empty() && browser.result.is_empty());
        let _ = browser.receive(Update::Catalog("a".into(), vec![example()]));
        let _ = browser.receive(Update::Result("x".into(), "done".into()));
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

    fn service(name: &str, transport: &str, origin: &str, authenticated: bool) -> McpService {
        McpService {
            name: name.into(),
            transport: transport.into(),
            origin: origin.into(),
            protocol: "2025-11-25".into(),
            authenticated,
        }
    }

    fn app(role: Role) -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = role;
        app.page = Page::Studio;
        app.studio.open_mcp();
        let (tx, rx) = mpsc::channel(8);
        app.actions = tx;
        (app, rx)
    }

    #[test]
    fn parse_add_classifies_http_stdio_and_rejects_invalid_drafts() {
        let (name, endpoint, secret) =
            parse_add("remote", "https://example.com/mcp", "tok_secret_123").unwrap();
        assert_eq!(name, "remote");
        assert!(
            matches!(endpoint, McpEndpointInput::Http { ref url } if url == "https://example.com/mcp")
        );
        assert_eq!(
            secret.as_ref().map(|value| value.as_str()),
            Some("tok_secret_123")
        );

        let (_, endpoint, secret) = parse_add("local", "npx -y my-server", "").unwrap();
        assert!(
            matches!(endpoint, McpEndpointInput::Stdio { ref command } if command == "npx -y my-server")
        );
        assert!(secret.is_none());

        assert_eq!(
            parse_add("", "https://example.com", "").unwrap_err(),
            "请填写名字"
        );
        assert_eq!(
            parse_add(" pad", "https://example.com", "").unwrap_err(),
            "名字不能以空白开头或结尾"
        );
        let long_name = "x".repeat(129);
        assert_eq!(
            parse_add(&long_name, "https://example.com", "").unwrap_err(),
            "名字不能超过 128 个字符"
        );
        assert_eq!(
            parse_add("bad\nname", "https://example.com", "").unwrap_err(),
            "名字不能包含控制字符"
        );
        assert_eq!(
            parse_add("local", "  ", "").unwrap_err(),
            "请填写地址或命令"
        );
        assert_eq!(
            parse_add("local", "file:///tmp/mcp", "").unwrap_err(),
            "仅支持 http(s) URL 或本地命令，不支持该协议"
        );
        assert_eq!(
            parse_add("local", "ftp://example.com/mcp", "").unwrap_err(),
            "仅支持 http(s) URL 或本地命令，不支持该协议"
        );
        assert_eq!(
            parse_add("remote", "https://example.com/mcp with space", "").unwrap_err(),
            "地址不能包含空白或控制字符"
        );
        assert_eq!(
            parse_add("remote", "https://example.com/mcp", "tok en").unwrap_err(),
            "密钥只能包含可打印 ASCII 字符，且不能超过 8192 字节"
        );
        assert_eq!(
            parse_add("local", "npx my-server", "tok_secret_123").unwrap_err(),
            "命令行服务不支持在界面填写密钥"
        );
    }

    #[test]
    fn added_update_selects_new_service_and_requests_tools() {
        let mut browser = Browser::default();
        let services = vec![service("remote", "http", "https://example.com", true)];
        let call = request(Op::AddServer {
            name: "remote".into(),
            endpoint: McpEndpointInput::Http {
                url: "https://example.com/mcp".into(),
            },
            secret: None,
        });
        let update = Update::prepare(&call, &Reply::Services(services.clone())).unwrap();
        assert!(matches!(update, Update::Added(ref name, _) if name == "remote"));
        browser.draft_name = "remote".into();
        browser.draft_endpoint = "https://example.com/mcp".into();
        browser.draft_secret = "token-draft".into();
        browser.pending_add = Some("remote".into());
        browser.tools = vec![example()];
        browser.discovered = true;
        browser.filter = "old".into();
        let calls = browser.receive(update);
        assert_eq!(calls.len(), 1);
        assert!(
            matches!(&calls[0], Call::Extension { action: Op::Tools { server } } if server == "remote")
        );
        assert_eq!(browser.server, "remote");
        assert_eq!(browser.services, services);
        assert!(browser.tools.is_empty());
        assert!(!browser.discovered);
        assert!(browser.filter.is_empty());
        assert!(browser.pending_add.is_none());
        assert!(browser.draft_name.is_empty());
        assert!(browser.draft_endpoint.is_empty());
        assert!(browser.draft_secret.is_empty());
        assert!(browser.close_add);
    }

    #[test]
    fn removed_update_updates_services_and_clears_selection() {
        let mut browser = Browser::default();
        let keep = service("keep", "http", "https://example.com", true);
        let gone = service("gone", "http", "https://example.com", false);
        browser.services = vec![keep.clone(), gone];
        browser.server = "gone".into();
        browser.tools = vec![example()];
        browser.discovered = true;
        browser.pending_remove = Some("gone".into());
        let call = request(Op::RemoveServer {
            name: "gone".into(),
        });
        let update = Update::prepare(&call, &Reply::Services(vec![keep.clone()])).unwrap();
        assert!(matches!(update, Update::Removed(ref name, _) if name == "gone"));
        let calls = browser.receive(update);
        assert!(calls.is_empty());
        assert_eq!(browser.services, vec![keep]);
        assert!(browser.server.is_empty());
        assert!(browser.tools.is_empty());
        assert!(browser.filter.is_empty());
        assert!(!browser.discovered);
        assert!(browser.pending_remove.is_none());
    }

    #[test]
    fn services_refresh_clears_stale_pending_actions() {
        let mut browser = Browser {
            pending_add: Some("ghost".into()),
            pending_remove: Some("gone".into()),
            ..Default::default()
        };
        let _ = browser.receive(Update::Services(vec![service(
            "keep", "stdio", "stdio", false,
        )]));
        assert!(browser.pending_add.is_none());
        assert!(browser.pending_remove.is_none());
    }

    #[test]
    fn add_server_action_is_admin_only() {
        use cpui_test::{Harness, Setup};
        for role in [
            Role::Admin,
            Role::Reviewer,
            Role::Maintainer,
            Role::Operator,
            Role::Viewer,
        ] {
            let (app, _actions) = app(role);
            let window = Harness::with(Setup::new().size(1100, 760), app);
            assert_eq!(
                window
                    .find(cpui_test::Role::Button, "添加 MCP 服务器")
                    .is_some(),
                role == Role::Admin,
                "{}",
                role.name()
            );
        }
    }

    #[test]
    fn add_dialog_submits_then_added_update_requests_discovery() {
        use cpui_test::{Harness, Setup};
        let (app, mut actions) = app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 860), app);
        window.click(cpui_test::Role::Button, "添加 MCP 服务器");
        window.frame();
        window.app.studio.mcp.draft_name = "remote".into();
        window.app.studio.mcp.draft_endpoint = "https://example.com/mcp".into();
        window.app.studio.mcp.draft_secret = "tok_secret_123".into();
        window.frame();
        window.click(cpui_test::Role::Button, "添加服务");
        let Action::Run(call) = actions.try_recv().unwrap() else {
            panic!()
        };
        let Call::Extension {
            action:
                Op::AddServer {
                    name,
                    endpoint,
                    secret,
                },
        } = call.clone()
        else {
            panic!()
        };
        assert_eq!(name, "remote");
        assert!(
            matches!(endpoint, McpEndpointInput::Http { ref url } if url == "https://example.com/mcp")
        );
        assert_eq!(
            secret.as_ref().map(|value| value.as_str()),
            Some("tok_secret_123")
        );
        assert!(window.app.studio.mcp.draft_secret.is_empty());
        assert_eq!(window.app.studio.mcp.pending_add.as_deref(), Some("remote"));

        let services = vec![service("remote", "http", "https://example.com", true)];
        let requests = window.app.studio.receive(crate::studio::Message::prepare(
            call,
            Reply::Services(services),
        ));
        assert_eq!(requests.len(), 1);
        assert!(
            matches!(&requests[0], Call::Extension { action: Op::Tools { server } } if server == "remote")
        );
        assert!(window.app.studio.mcp.pending_add.is_none());
        assert!(window.app.studio.mcp.draft_secret.is_empty());
        assert!(window.app.studio.mcp.draft_name.is_empty());
        assert_eq!(window.app.studio.mcp.server, "remote");
        window.frame();
        assert!(
            window.find(cpui_test::Role::Button, "添加服务").is_none(),
            "successful add closes the add dialog"
        );
    }

    #[test]
    fn add_dialog_shows_inline_validation_errors_without_submitting() {
        use cpui_test::{Harness, Setup};
        let (app, mut actions) = app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 900), app);
        window.click(cpui_test::Role::Button, "添加 MCP 服务器");
        window.frame();
        window.app.studio.mcp.draft_name = "local".into();
        window.app.studio.mcp.draft_endpoint = "npx my-server".into();
        window.app.studio.mcp.draft_secret = "tok_secret_123".into();
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "命令行服务不支持在界面填写密钥")
                .is_some()
        );
        window.click(cpui_test::Role::Button, "添加服务");
        assert!(actions.try_recv().is_err());
        window.app.studio.mcp.draft_endpoint = "file:///tmp/mcp".into();
        window.app.studio.mcp.draft_secret.clear();
        window.frame();
        assert!(
            window
                .find(
                    cpui_test::Role::Label,
                    "仅支持 http(s) URL 或本地命令，不支持该协议"
                )
                .is_some()
        );
        window.click(cpui_test::Role::Button, "添加服务");
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn add_dialog_reports_empty_required_fields() {
        use cpui_test::{Harness, Setup};
        let (app, _actions) = app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 860), app);
        window.click(cpui_test::Role::Button, "添加 MCP 服务器");
        window.frame();
        assert!(window.find(cpui_test::Role::Label, "请填写名字").is_some());
        window.app.studio.mcp.draft_name = "remote".into();
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "请填写地址或命令")
                .is_some()
        );
    }

    #[test]
    fn admin_removal_requires_confirmation_and_sends_remove_call() {
        use cpui_test::{Harness, Setup};
        let (mut app, mut actions) = app(Role::Admin);
        app.studio.mcp.services = vec![service("remote", "http", "https://example.com", true)];
        let mut window = Harness::with(Setup::new().size(1100, 800), app);
        window.click(cpui_test::Role::Button, "移除");
        window.frame();
        assert!(window.find(cpui_test::Role::Button, "确认移除").is_some());
        window.click(cpui_test::Role::Button, "确认移除");
        let Action::Run(call) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            matches!(call, Call::Extension { action: Op::RemoveServer { ref name } } if name == "remote")
        );
        assert_eq!(
            window.app.studio.mcp.pending_remove.as_deref(),
            Some("remote")
        );
    }

    #[test]
    fn parse_header_and_env_lines_validate_format_and_transport() {
        let headers = parse_header_lines("X-Api-Key: secret-one\nX-Trace: abc:def\n\n").unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[0].0, "X-Api-Key");
        assert_eq!(headers[0].1.as_str(), "secret-one");
        assert_eq!(headers[1].0, "X-Trace");
        assert_eq!(headers[1].1.as_str(), "abc:def");
        assert!(parse_header_lines("NoColon").is_err());
        assert!(parse_header_lines("Bad Name: value").is_err());
        assert!(parse_header_lines("X-A: one\nx-a: two").is_err());
        assert!(parse_header_lines("X-A: ").is_err());

        let env = parse_env_lines("API_KEY=value=with=equals\nEMPTY=\n").unwrap();
        assert_eq!(env.len(), 2);
        assert_eq!(env[0].0, "API_KEY");
        assert_eq!(env[0].1.as_str(), "value=with=equals");
        assert_eq!(env[1].1.as_str(), "");
        assert!(parse_env_lines("NO_EQUALS").is_err());
        assert!(parse_env_lines("HOME=/tmp").is_err());
        assert!(parse_env_lines("npm_config_cache=/tmp").is_err());
        assert!(parse_env_lines("A=1\nA=2").is_err());

        assert!(parse_advanced_both("https://example.com/mcp", false, "X-A: one", "").is_ok());
        assert!(parse_advanced_both("https://example.com/mcp", false, "", "A=1").is_err());
        assert!(parse_advanced_both("npx server", false, "X-A: one", "").is_err());
        assert!(parse_advanced_both("npx server", false, "", "A=1").is_ok());
        assert!(
            parse_advanced_both(
                "https://example.com/mcp",
                true,
                "Authorization: Bearer x",
                ""
            )
            .is_err()
        );
        assert!(parse_advanced_both("https://example.com/mcp", true, "X-Api-Key: one", "").is_ok());
    }

    #[test]
    fn oauth_request_requires_name_and_http_url() {
        assert_eq!(
            oauth_request("remote", "https://example.com/mcp").unwrap(),
            ("remote".to_owned(), "https://example.com/mcp".to_owned())
        );
        assert!(oauth_request("", "https://example.com/mcp").is_err());
        assert!(oauth_request("remote", "npx server").is_err());
        assert!(oauth_request("remote", "https://example.com/mcp with space").is_err());
    }

    #[test]
    fn add_dialog_sends_advanced_action_when_headers_or_env_present() {
        use cpui_test::{Harness, Setup};
        let (app, mut actions) = app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 900), app);
        window.click(cpui_test::Role::Button, "添加 MCP 服务器");
        window.frame();
        window.app.studio.mcp.draft_name = "remote".into();
        window.app.studio.mcp.draft_endpoint = "https://example.com/mcp".into();
        window.app.studio.mcp.draft_headers = "X-Api-Key: header-secret".into();
        window.frame();
        window.click(cpui_test::Role::Button, "添加服务");
        let Action::Run(call) = actions.try_recv().unwrap() else {
            panic!()
        };
        let Call::Extension {
            action:
                Op::AddServerAdvanced {
                    name,
                    extra_headers,
                    extra_env,
                    ..
                },
        } = call
        else {
            panic!("expected AddServerAdvanced, got {call:?}")
        };
        assert_eq!(name, "remote");
        assert_eq!(extra_headers.len(), 1);
        assert_eq!(extra_headers[0].0, "X-Api-Key");
        assert_eq!(extra_headers[0].1.as_str(), "header-secret");
        assert!(extra_env.is_empty());
    }

    #[test]
    fn add_dialog_blocks_cross_transport_advanced_fields() {
        use cpui_test::{Harness, Setup};
        let (app, mut actions) = app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 900), app);
        window.click(cpui_test::Role::Button, "添加 MCP 服务器");
        window.frame();
        window.app.studio.mcp.draft_name = "local".into();
        window.app.studio.mcp.draft_endpoint = "npx my-server".into();
        window.app.studio.mcp.draft_headers = "X-Api-Key: header-secret".into();
        window.frame();
        assert!(
            window
                .find(
                    cpui_test::Role::Label,
                    "命令行（stdio）服务不支持自定义 Header"
                )
                .is_some()
        );
        window.click(cpui_test::Role::Button, "添加服务");
        assert!(actions.try_recv().is_err());
        window.app.studio.mcp.draft_endpoint = "https://example.com/mcp".into();
        window.app.studio.mcp.draft_headers.clear();
        window.app.studio.mcp.draft_env = "API_KEY=secret".into();
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "HTTP 服务不支持环境变量")
                .is_some()
        );
        window.click(cpui_test::Role::Button, "添加服务");
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn oauth_replies_update_auth_link_and_refresh_services_on_completion() {
        let mut browser = Browser::default();
        let call = request(Op::StartMcpOAuth {
            name: "remote".into(),
            url: "https://example.com/mcp".into(),
        });
        let start = aster_protocol::McpOAuthStart {
            name: "remote".into(),
            auth_url: "https://auth.example.com/authorize?state=abc".into(),
            state: "abc".into(),
            expires_at: 100,
        };
        let update = Update::prepare(&call, &Reply::McpOAuthStart(start)).unwrap();
        let calls = browser.receive(update);
        assert!(calls.is_empty());
        assert_eq!(
            browser.oauth_auth_url,
            "https://auth.example.com/authorize?state=abc"
        );
        assert!(browser.oauth_status.contains("abc"));

        let call = request(Op::CompleteMcpOAuth {
            name: "remote".into(),
            url: "https://example.com/mcp".into(),
            callback_url: "http://127.0.0.1:5555/callback?code=x&state=abc".into(),
        });
        let state = aster_protocol::McpOAuthState {
            name: "remote".into(),
            state: "abc".into(),
            completed: true,
            error: None,
            authenticated: true,
        };
        let update = Update::prepare(&call, &Reply::McpOAuthState(state)).unwrap();
        let calls = browser.receive(update);
        assert!(browser.oauth_completed);
        assert!(matches!(
            calls.as_slice(),
            [Call::Extension {
                action: Op::Services
            }]
        ));
        assert_eq!(browser.pending_tools.as_deref(), Some("remote"));

        // The services reply then triggers tool discovery for the authorized server.
        let calls = browser.receive(Update::Services(vec![service(
            "remote",
            "http",
            "https://example.com",
            true,
        )]));
        assert!(matches!(
            calls.as_slice(),
            [Call::Extension { action: Op::Tools { server } }] if server == "remote"
        ));
        assert_eq!(browser.server, "remote");
    }

    #[test]
    fn oauth_error_is_reported_inline() {
        let mut browser = Browser::default();
        let call = request(Op::McpOAuthStatus {
            name: "remote".into(),
        });
        let state = aster_protocol::McpOAuthState {
            name: "remote".into(),
            state: "abc".into(),
            completed: false,
            error: Some("授权回调 state 不匹配，已拒绝".into()),
            authenticated: false,
        };
        let update = Update::prepare(&call, &Reply::McpOAuthState(state)).unwrap();
        let calls = browser.receive(update);
        assert!(calls.is_empty());
        assert_eq!(browser.oauth_error, "授权回调 state 不匹配，已拒绝");
        assert!(!browser.oauth_completed);
    }
}
