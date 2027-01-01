//! Shared controls for the turn card, Inbox and Overview. Quick actions only
//! decide a single unambiguous request. Lasting decisions are separate, with
//! both the agent-supplied scope and the actual ACP kind shown before sending.
use super::*;
use aster_protocol::{AcpDecision, AcpPermissionKind as Kind, AcpPermissionOption as OptionInfo};

pub(crate) enum Decision {
    Once(bool),
    Acp(AcpDecision),
}

impl Decision {
    pub(crate) fn call(self, id: String) -> Call {
        match self {
            Self::Once(allow) => Call::Decide { id, allow },
            Self::Acp(choice) => Call::DecideAcp { id, choice },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct AcpPermissionOptions {
    options: Vec<OptionInfo>,
}

pub(super) fn acp_permission_options(details: &str) -> Option<AcpPermissionOptions> {
    let data: Value = serde_json::from_str(details).ok()?;
    let options = data.get("options")?.as_array()?;
    if !data["toolCall"].is_object() && !options.iter().any(|entry| entry["kind"].is_string()) {
        return None;
    }
    Some(AcpPermissionOptions {
        options: OptionInfo::parse(options),
    })
}

impl AcpPermissionOptions {
    pub(super) fn once(&self, allow: bool) -> Option<&OptionInfo> {
        let mut matching = self
            .options
            .iter()
            .filter(|opt| !opt.kind.persistent() && opt.kind.allows() == allow);
        let first = matching.next()?;
        matching.next().is_none().then_some(first)
    }

    fn is_extra(&self, option: &OptionInfo) -> bool {
        option.kind.persistent() || self.once(option.kind.allows()).is_none()
    }

    pub(super) fn note(&self, explicit: bool, role: Role) -> Option<&'static str> {
        let persistent = self.options.iter().any(|o| o.kind.persistent());
        if !explicit {
            if self.once(true).is_none() && self.options.iter().any(|o| o.kind == Kind::AllowAlways)
            {
                return Some("此主机仅支持单次决定。要选择「始终允许」等持久授权，请升级主机。");
            }
            if self.once(true).is_none() || self.once(false).is_none() {
                return Some("此主机仅支持单次决定。未提供或范围不明确的选项已隐藏。");
            }
            return None;
        }
        if self.options.is_empty() {
            return Some("Agent 未提供有效的权限选项。可以取消本次请求。");
        }
        if persistent && role != Role::Admin {
            return Some("只有主机管理员能确认持久授权或持久拒绝。");
        }
        if persistent {
            return Some("持久决定需要再次确认，作用范围由 Agent 管理。");
        }
        if self.options.iter().any(|option| self.is_extra(option)) {
            return Some("Agent 提供了多个范围，请选择具体选项。");
        }
        None
    }
}

pub(crate) struct Actions<'a> {
    id: &'a str,
    details: &'a str,
    acp: Option<AcpPermissionOptions>,
    explicit: bool,
    role: Role,
    disabled: bool,
}

impl<'a> Actions<'a> {
    pub(crate) fn new(view: &View, id: &'a str, details: &'a str, disabled: bool) -> Self {
        Self {
            id,
            details,
            acp: acp_permission_options(details),
            explicit: view.acp_permission_choices,
            role: view.role,
            disabled: disabled || !view.role.can_review(),
        }
    }

    pub(crate) fn note(&self) -> Option<&'static str> {
        self.acp.as_ref()?.note(self.explicit, self.role)
    }

    fn once(&self, allow: bool) -> Option<Decision> {
        match self.acp.as_ref() {
            None => Some(Decision::Once(allow)),
            Some(acp) => {
                let option = acp.once(allow)?;
                if self.explicit {
                    Some(Decision::Acp(option.select()))
                } else {
                    Some(Decision::Once(allow))
                }
            }
        }
    }

    /// Keyboard quick decisions have exactly the same one-time semantics as
    /// the visible buttons; persistent-only choices stay in the explicit UI.
    pub(crate) fn once_decision(&self, allow: bool) -> Option<Decision> {
        self.once(allow)
    }

    pub(crate) fn buttons(&self, ui: &mut Ui<'_>, in_thread: bool) -> Option<Decision> {
        let t = ui.theme();
        let mut reject_theme = t;
        reject_theme.foreground = t.danger;
        reject_theme.muted = t.surface.mix(t.danger, 0.10);
        let mut decision = None;
        ui.key(("permission", self.id), |ui| {
            let reject = self.once(false);
            let approve = self.once(true);
            if let Some(acp) = &self.acp
                && self.explicit
                && acp.options.iter().any(|option| acp.is_extra(option))
            {
                decision = self.more(ui, acp, approve.is_some());
            }
            if let Some(reject) = reject {
                if ui.with_theme(reject_theme, |ui| {
                    ui.button("拒绝")
                        .small()
                        .ghost()
                        .icon(I::Close)
                        .tooltip(if in_thread {
                            "拒绝一次（Esc）"
                        } else {
                            "拒绝一次"
                        })
                        .disabled(self.disabled)
                        .clicked()
                }) {
                    decision = Some(reject);
                }
            } else if self.explicit
                && ui
                    .button("取消请求")
                    .small()
                    .ghost()
                    .disabled(self.disabled)
                    .tooltip("仅取消本次请求，不保存拒绝规则")
                    .clicked()
            {
                decision = Some(Decision::Acp(AcpDecision::Cancel));
            }
            if let Some(approve) = approve {
                let approve_theme = design::soft_primary_theme(t, !self.disabled, t.is_dark());
                if ui.with_theme(approve_theme, |ui| {
                    ui.button("允许一次")
                        .small()
                        .primary()
                        .icon(I::Check)
                        .disabled(self.disabled)
                        .clicked()
                }) {
                    decision = Some(approve);
                }
            }
        });
        decision.filter(|_| !self.disabled)
    }

    fn more(&self, ui: &mut Ui<'_>, acp: &AcpPermissionOptions, compact: bool) -> Option<Decision> {
        let button = ui
            .button(if compact {
                "更多审批选项"
            } else {
                "选择权限"
            })
            .small()
            .ghost()
            .disabled(self.disabled)
            .tooltip("查看 Agent 提供的权限选项");
        let trigger = if compact {
            button.icon(I::More).icon_only()
        } else {
            button.icon_end(I::ChevronDown)
        }
        .response();
        let key = ("confirm-acp", self.id, trigger.id());
        let mut selected = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(318)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.menu_label("Agent 提供的选项");
                let mut show = |ui: &mut Ui<'_>| {
                    for option in acp.options.iter().filter(|o| acp.is_extra(o)) {
                        let disabled =
                            self.disabled || (option.kind.persistent() && self.role != Role::Admin);
                        let label = if option.name.is_empty() {
                            kind_name(option.kind).to_owned()
                        } else {
                            format!(
                                "{} · {}",
                                kind_name(option.kind),
                                truncate(&option.name, 26)
                            )
                        };
                        let hint = if disabled && option.kind.persistent() {
                            "仅主机管理员可确认".to_owned()
                        } else {
                            format!("ID  {}", truncate(&option.id, 32))
                        };
                        if ui
                            .menu_item(label)
                            .description(hint)
                            .disabled(disabled)
                            .tooltip(scope(option))
                            .clicked()
                            && !disabled
                        {
                            selected = Some(option);
                        }
                    }
                };
                if acp.options.iter().filter(|o| acp.is_extra(o)).count() > 5 {
                    ui.scroll().w_fill().max_h(242.).children(&mut show);
                } else {
                    show(ui);
                }
            });
        if let Some(option) = selected {
            if !option.kind.persistent() {
                return Some(Decision::Acp(option.select()));
            }
            ui.local_mut(
                key,
                || None::<OptionInfo>,
                |slot| *slot = Some(option.clone()),
            );
            ui.open_dialog(key);
        }
        let option = ui.local(key, || None::<OptionInfo>)?;
        let focus_key = ("confirm-acp-focus", self.id, trigger.id());
        if self.disabled
            || self.role != Role::Admin
            || !acp.options.contains(&option)
            || !ui.is_dialog_open(key)
        {
            ui.close_dialog(key);
            ui.local_mut(key, || None::<OptionInfo>, |slot| *slot = None);
            ui.local_mut(focus_key, || false, |focused| *focused = false);
            return None;
        }
        let mut confirmed = false;
        ui.dialog(key).title("确认持久决定").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let t = ui.theme();
            ui.text(kind_name(option.kind))
                .font_semibold()
                .text_color(t.warning);
            ui.text("Agent 可能将此规则用于之后的请求。请核对作用范围，撤销方式由 Agent 提供。")
                .text_sm()
                .w_fill();
            ui.scroll()
                .w_fill()
                .max_h(170.)
                .bg(t.muted)
                .rounded(8)
                .p(10)
                .gap(6)
                .children(|ui| {
                    ui.text(summary("agent", self.details))
                        .w_fill()
                        .selectable()
                        .text_sm();
                    ui.text(scope(&option)).w_fill().selectable().text_sm();
                });
            ui.row().gap(8).w_fill().justify_end().children(|ui| {
                let cancel = ui.button("返回").ghost().response();
                // Opening from a menu can leave CPUI's entry-focus nomination without
                // a target. Request it once per opening instead; subsequent frames
                // must remain free to Tab to the destructive confirmation.
                if !ui.local(focus_key, || false) {
                    ui.focus(&cancel);
                    ui.local_mut(focus_key, || false, |focused| *focused = true);
                }
                if cancel.clicked() {
                    ui.close_dialog(key);
                }
                let label = if option.kind.allows() {
                    "确认始终允许"
                } else {
                    "确认始终拒绝"
                };
                if ui.button(label).danger().clicked() {
                    confirmed = true;
                    ui.close_dialog(key);
                }
            });
        });
        if !ui.is_dialog_open(key) || ui.dialog_dismissed(key) {
            ui.local_mut(key, || None::<OptionInfo>, |slot| *slot = None);
            ui.local_mut(focus_key, || false, |focused| *focused = false);
        }
        confirmed.then(|| Decision::Acp(option.select()))
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::AllowOnce => "允许一次",
        Kind::RejectOnce => "拒绝一次",
        Kind::AllowAlways => "始终允许",
        Kind::RejectAlways => "始终拒绝",
    }
}

fn scope(option: &OptionInfo) -> String {
    let mut parts = vec![format!("选项 ID  {}", option.id)];
    if !option.name.is_empty() {
        parts.push(format!("Agent 名称说明  {}", option.name));
    }
    if !option.description.is_empty() {
        parts.push(option.description.clone());
    }
    parts.join("\n")
}
