//! Host selection and in-place content for the lower settings sidebar.

use super::*;

#[derive(Default)]
pub(crate) struct Scope {
    pub(in crate::pages) other: Option<Box<Desktop>>,
    pub(crate) fleet: crate::agents::Fleet,
    pub(crate) viewer: crate::remote::Viewer,
    rendered: String,
    picker_open: bool,
}

impl Desktop {
    pub(in crate::pages) fn settings_picker(&mut self, ui: &mut Ui<'_>, width: f32) -> bool {
        if self
            .settings_scope
            .other
            .as_ref()
            .is_some_and(|other| self.account.connected_host(&other.address).is_none())
        {
            self.settings_scope = Scope::default();
        }
        let selected = self
            .settings_scope
            .other
            .as_deref()
            .map_or(self.address.as_str(), |target| target.address.as_str());
        let local = self.managed_address.as_deref();
        let label = |address: &str| {
            self.account
                .name(address)
                .unwrap_or(if local == Some(address) {
                    "本机"
                } else {
                    address
                })
                .to_owned()
        };
        let icon = |address: &str| {
            if local == Some(address) {
                I::Laptop
            } else {
                I::Monitor
            }
        };
        let t = ui.theme();
        let name = if local == Some(selected) && self.account.name(selected) == Some("这台电脑")
        {
            "本机".to_owned()
        } else {
            label(selected)
        };
        let trigger = ui
            .stack()
            .w_fill()
            .rounded(9.)
            .focus_within(|style| style.border(2., design::blue(self.dark)))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(34.)
                    .items_center()
                    .gap(8.)
                    .px(10.)
                    .bg(t.surface)
                    .rounded(9.)
                    .border(1., t.border)
                    .children(|ui| {
                        ui.icon(icon(selected))
                            .size(15)
                            .text_color(t.muted_foreground);
                        ui.text(&name).w_fill().truncate();
                        ui.icon(I::ChevronDown)
                            .size(14)
                            .text_color(t.muted_foreground);
                    });
                ui.button("")
                    .link()
                    .w_fill()
                    .aria_label("设置对象")
                    .aria_description(&name)
                    .response()
            });
        let mut choice = None;
        let open = ui
            .popover(&trigger)
            .align(cpui::Align::Start)
            .w(width)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.scroll().w_fill().max_h(260.).children(|ui| {
                    let mut addresses = self
                        .account
                        .saved
                        .iter()
                        .map(|s| s.address.as_str())
                        .collect::<Vec<_>>();
                    if !addresses.contains(&self.address.as_str()) {
                        addresses.push(&self.address);
                    }
                    addresses.sort_by_key(|address| Some(*address) != local);
                    for address in addresses {
                        let connected = if address == self.address {
                            !self.offline
                        } else {
                            self.account.connected_host(address).is_some()
                        };
                        let state = if !connected {
                            "未连接"
                        } else if Some(address) == local {
                            "本机"
                        } else {
                            "已连接"
                        };
                        if ui
                            .menu_item(label(address))
                            .icon(icon(address))
                            .description(state)
                            .checked(address == selected)
                            .disabled(!connected)
                            .clicked()
                        {
                            ui.close_popover();
                            choice = Some(address.to_owned());
                        }
                    }
                });
            })
            .is_some();
        // cpui dismisses a popover on Escape but leaves the key available
        // to the surrounding settings overlay.
        if self.settings_scope.picker_open && !open {
            ui.take_key(cpui::Key::Escape);
        }
        self.settings_scope.picker_open = open && choice.is_none();
        let Some(address) = choice.filter(|address| address != selected) else {
            return false;
        };
        // A settings target never parks or switches the active workspace.
        let other = if address == self.address {
            None
        } else {
            let Some(host) = self.account.connected_host(&address) else {
                return false;
            };
            let mut other = Desktop::new(host.clone(), address);
            other.managed_address.clone_from(&self.managed_address);
            other.local_agents.clone_from(&self.local_agents);
            other.account.saved.clone_from(&self.account.saved);
            other.settings_open = true;
            Some(Box::new(other))
        };
        self.settings_scope = Scope {
            other,
            ..Default::default()
        };
        true
    }

    pub(in crate::pages) fn settings_host_content(
        &mut self,
        ui: &mut Ui<'_>,
        changed: bool,
    ) -> bool {
        let scoped = self.settings_query.trim().is_empty()
            && HOST_TABS
                .iter()
                .any(|(key, _, _)| *key == self.settings_tab);
        if let Some(target) = self.settings_scope.other.as_deref_mut() {
            target.dark = self.dark;
            // Defer fetching until a host-specific section is actually visible.
            if scoped || target.host.is_none() {
                target.update(ui);
            }
            if !scoped {
                target.settings_scope.viewer = Default::default();
                target.settings_scope.rendered.clear();
                return false;
            }
            target.settings_tab.clone_from(&self.settings_tab);
            if target.view.version.is_empty() {
                if target.offline || !target.error.is_empty() {
                    empty(
                        ui,
                        I::Alert,
                        "无法读取这台电脑的设置",
                        "请在「电脑」中检查连接。",
                    );
                } else {
                    ui.text("正在读取设置…").muted();
                }
                return true;
            }
            target.render_host_tab(ui, changed);
            self.settings_tab.clone_from(&target.settings_tab);
        } else if scoped {
            self.render_host_tab(ui, changed);
        } else {
            self.settings_scope.viewer = Default::default();
            self.settings_scope.rendered.clear();
        }
        scoped
    }

    fn render_host_tab(&mut self, ui: &mut Ui<'_>, changed: bool) {
        use crate::agents::FleetView;
        let entering = changed || self.settings_scope.rendered != self.settings_tab;
        if self.settings_tab != "remote" || self.offline || !self.view.role.can_shell() {
            self.settings_scope.viewer = Default::default();
        }
        let tab = self.settings_tab.clone();
        ui.key(
            ("settings-content", &tab, self.address.clone()),
            |ui| match tab.as_str() {
                "fleet" | "harness" => {
                    let view = if tab == "fleet" {
                        FleetView::Agents
                    } else {
                        FleetView::Harness
                    };
                    self.settings_fleet(ui, view, entering);
                    if self.settings_tab == tab {
                        self.settings_tab = match self.settings_scope.fleet.view {
                            FleetView::Agents => "fleet",
                            FleetView::Harness => "harness",
                        }
                        .into();
                    }
                }
                "remote" => self.remote_content(ui, true),
                "providers" => settings_list(ui, |ui| providers_tab(self, ui)),
                "devtools" => devtools_tab(self, ui),
                _ => unreachable!(),
            },
        );
        self.settings_scope.rendered.clone_from(&self.settings_tab);
    }
}

fn providers_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "模型服务商", "管理智能体可用的模型服务和 API 地址。");
    let Some(local) = app.provider_access() else {
        ui.text(app.local_form_denied("模型服务商"))
            .w_fill()
            .muted();
        return;
    };
    let names = local.provider_summaries();
    if ui
        .button("添加模型服务商")
        .icon(I::Plus)
        .outline()
        .clicked()
    {
        app.provider_settings(ui, None);
    }
    if names.is_empty() {
        ui.text("还没有配置模型服务商。").muted();
    } else {
        group(ui, "已配置", |ui| {
            let mut first = true;
            for (name, count) in names {
                row(ui, &mut first, &name, &format!("{count} 个模型"), |ui| {
                    if ui.button("编辑").outline().small().clicked() {
                        app.provider_settings(ui, Some(&name));
                    }
                });
            }
        });
    }
}
