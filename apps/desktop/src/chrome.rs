//! Window controls and the conversation inspector share the active session.
use super::*;
use crate::studio::Destination;
use crate::workspace::Tab;

impl Desktop {
    pub(crate) fn heading(&mut self, ui: &mut Ui<'_>, small: bool) {
        if self.split_active && self.page == Page::Thread {
            self.pane_header(ui, small);
            return;
        }
        let t = ui.theme();
        let insets = ui.title_bar_insets();
        let pad = if small { insets.left } else { 0. };
        ui.row()
            .w_fill()
            .h(insets.height.max(44.))
            .pl(pad + 12.)
            .pr(insets.right + 11.)
            .gap(5)
            .bg(t.background)
            .items_center()
            .drag_window()
            .children(|ui| {
                if small && self.pane == 0 && icon(ui, "展开侧栏", I::Sidebar) {
                    if ui.window_size().0 < 875. {
                        ui.open_dialog("nav");
                    } else {
                        self.collapsed = false;
                    }
                }
                if self.page == Page::Thread {
                    ui.image(logo()).size(17, 17).alt("Aster");
                    let title = self.view.active.as_ref().map_or("新会话", |s| &s.title);
                    ui.text(title)
                        .font_medium()
                        .w_fill()
                        .truncate()
                        .tooltip(title);
                    if self.view.active.is_some() && icon(ui, "更多操作", I::ChevronDown) {
                        ui.open_dialog(("session-actions", self.pane));
                    }
                } else {
                    if icon(ui, "返回会话", I::ArrowLeft) {
                        self.open(Page::Thread);
                    }
                    let title = if self.page == Page::Studio {
                        match self.studio.destination() {
                            Destination::Workflows => "工作流",
                            Destination::Documents => "产物",
                            Destination::Extensions => "市场",
                            Destination::Automations => "定时任务",
                        }
                    } else {
                        self.page.caption()
                    };
                    ui.text(title).font_semibold().w_fill().truncate();
                    if icon(ui, "刷新", I::Refresh) {
                        self.dispatch(Action::Refresh);
                        self.open(self.page);
                    }
                }
                if self.pane == 0 && !self.split_active {
                    let tools = ui
                        .button("工具")
                        .small()
                        .ghost()
                        .icon(I::Layers)
                        .icon_only()
                        .tooltip("工作台工具")
                        .response();
                    ui.popover(&tools)
                        .side(cpui::Side::Bottom)
                        .align(cpui::Align::End)
                        .w(195)
                        .children(|ui| {
                            if ui.menu_item("浏览器").icon(I::Globe).clicked() {
                                self.open_browser();
                            }
                            if ui.menu_item("手机投屏").icon(I::Smartphone).clicked() {
                                self.open(Page::Phone);
                            }
                            if ui.menu_item("远程桌面").icon(I::Monitor).clicked() {
                                self.open(Page::Remote);
                            }
                            ui.menu_separator();
                            if ui.menu_item("设备与授权").icon(I::Shield).clicked() {
                                self.open(Page::Devices);
                            }
                            if ui.menu_item("Agent 管理").icon(I::Cpu).clicked() {
                                self.open(Page::Agents);
                            }
                            if self.page == Page::Thread && self.view.active.is_some() {
                                for (tab, name, symbol) in [
                                    (Tab::Tasks, "任务面板", I::Layers),
                                    (Tab::Side, "侧聊", I::MessageSquare),
                                    (Tab::Artifacts, "本会话产物", I::Files),
                                ] {
                                    if ui.menu_item(name).icon(symbol).clicked() {
                                        self.open_tab(tab);
                                    }
                                }
                            }
                            if ui.menu_item("新窗口").icon(I::FloatingWindow).clicked() {
                                self.detached = true;
                            }
                            if ui.menu_item("偏好设置").icon(I::Settings).clicked() {
                                self.open(Page::Settings);
                            }
                        });
                    if icon(ui, "工作流", I::Diagram) {
                        self.open_studio(Destination::Workflows);
                    }
                    ui.row().w(1).h(16).bg(t.border).children(|_| {});
                }
                if self.page == Page::Thread {
                    self.inspector_tools(ui);
                    if !self.split_active
                        && self.pane == 0
                        && ui.window_size().0 >= 1060.
                        && self.view.active.is_some()
                        && icon(ui, "分屏", I::SplitView)
                    {
                        self.add_pane(None);
                    }
                }
                if self.pane == 0 && icon(ui, "命令面板", I::Keyboard) {
                    self.command.clear();
                    ui.open_dialog(("commands", self.pane));
                }
                if !self.split_active && self.pane == 0 {
                    if self.page == Page::Thread && self.view.active.is_some() {
                        if icon(ui, "会话面板", I::PanelRightCollapsed) {
                            self.toggle_inspector();
                        }
                    } else if icon(ui, "新窗口", I::FloatingWindow) {
                        self.detached = true;
                    }
                }
            });
    }

    pub(crate) fn inspector_tools(&mut self, ui: &mut Ui<'_>) {
        if self.browser.side || !self.panel.chat() {
            if self.split_active && icon(ui, "关闭工作区面板", I::PanelRightCollapsed) {
                self.toggle_inspector();
            }
            return;
        }
        let Some(session) = self.view.active.as_ref() else {
            return;
        };
        let access = self.view.access;
        let mut requested = None;
        for (tab, name, symbol, allowed) in [
            (Tab::Files, "文件", I::Folder, access.files),
            (Tab::Git, "Git", I::GitBranch, access.git),
            (Tab::Terminal, "终端", I::Terminal, access.terminal),
        ] {
            if allowed && icon(ui, name, symbol) {
                requested = Some(tab);
            }
        }
        if let Some(tab) = requested
            && let Some(action) = self.panel.activate(tab, &session.id)
        {
            self.dispatch(action);
        }
    }
}
