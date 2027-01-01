use super::*;
use crate::design::{empty, heading, page, panel};

pub(crate) mod settings_ui;
pub(crate) mod shortcuts;

impl Desktop {
    pub fn search_messages(&mut self) {
        let query = self.query.trim();
        if !query.is_empty() {
            self.run(Call::Search {
                query: query.to_owned(),
                archived: true,
                session: None,
                project: (!self.project.is_empty()).then(|| self.project.clone()),
            });
        }
    }

    pub fn search(&mut self, ui: &mut Ui<'_>) {
        let mut selected = None;
        ui.column().fill().p(22).gap(14).children(|ui| {
            if !self.view.projects.is_empty()
                && (self.collapsed || self.pane != 0 || ui.window_size().0 < 875.)
            {
                self.project_picker(ui);
            }
            ui.row().w_fill().gap(8).children(|ui| {
                let entry = ui
                    .text_input(&mut self.query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .autofocus()
                    .placeholder("搜索会话标题、消息和回复")
                    .response();
                if entry.changed() {
                    self.hits = None;
                }
                if ui.button("搜索").primary().clicked() || entry.submitted() {
                    self.search_messages();
                }
            });
            let hits = self.hits.as_deref().unwrap_or_default();
            if hits.is_empty() {
                empty(
                    ui,
                    I::Search,
                    if self.hits.is_some() {
                        "暂无匹配结果"
                    } else {
                        "搜索会话和消息"
                    },
                    "可使用多个关键词，搜索范围包含已归档的会话。",
                );
            }
            ui.list(hits.len())
                .estimated_row_height(126)
                .fill()
                .show(|ui, i| {
                    let hit = &hits[i];
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(&hit.session.title)
                                .font_semibold()
                                .truncate()
                                .w_fill();
                            if icon(ui, "打开搜索结果", I::ArrowUpRight) {
                                selected = Some((
                                    hit.session.id.clone(),
                                    hit.task.clone(),
                                    hit.source == "output",
                                ));
                            }
                        });
                        let source = match hit.source.as_str() {
                            "prompt" => "提问",
                            "output" => "回复",
                            "steering" => "补充指令",
                            _ => "会话标题",
                        };
                        let project = hit
                            .session
                            .project
                            .as_deref()
                            .map(|id| self.view.project(id).map_or(id, |p| p.title.as_str()));
                        label(
                            ui,
                            &project.map_or_else(
                                || source.to_owned(),
                                |title| format!("{title} · {source}"),
                            ),
                        );
                        ui.text(&hit.snippet)
                            .w_fill()
                            .line_clamp(3)
                            .muted()
                            .selectable();
                    });
                });
        });
        if let Some((id, task, reply)) = selected {
            self.open_search_result(None, id, task, reply);
        }
    }
    pub fn archive(&mut self, ui: &mut Ui<'_>) {
        let mut action = None;
        let mut selected = None;
        let mut confirm = None;
        page(ui, |ui| {
            if !self.view.projects.is_empty()
                && (self.collapsed || self.pane != 0 || ui.window_size().0 < 875.)
            {
                self.project_picker(ui);
            }
            heading(ui, "已归档", "归档的会话可随时恢复，也可移入回收站。");
            let archived = self
                .view
                .sessions
                .iter()
                .filter(|s| s.archived && projects::includes(&self.project, s));
            if archived.clone().next().is_none() {
                ui.text("暂无归档会话").muted();
            }
            for s in archived {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(&s.title).w_fill().truncate().font_medium();
                        if icon(ui, "查看归档", I::Eye) {
                            selected = Some(s.id.clone());
                        }
                        if self.view.role.can_run() {
                            if icon(ui, "恢复归档", I::RotateCcw) {
                                action = Some(Call::Archive {
                                    session: s.id.clone(),
                                    archived: false,
                                });
                            }
                            if ui
                                .button("移入回收站")
                                .small()
                                .danger()
                                .icon(I::Trash)
                                .clicked()
                            {
                                confirm = Some(s.id.clone());
                            }
                        }
                    })
                });
            }
            ui.text("回收站").font_semibold().text_size(18);
            let trash = self
                .archive
                .iter()
                .filter(|s| projects::includes(&self.project, s));
            if trash.clone().next().is_none() {
                ui.text("回收站为空").muted();
            }
            for s in trash {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(&s.title).truncate().w_fill();
                    if self.view.role.can_run()
                        && ui.button("还原").small().icon(I::Rollback).clicked()
                    {
                        action = Some(Call::Restore {
                            session: s.id.clone(),
                        });
                    }
                });
            }
        });
        if let Some(id) = confirm {
            self.trash_confirm = Some(id);
        }
        self.trash_dialog(ui, &mut action);
        if let Some(action) = action {
            self.run(action);
        }
        if let Some(id) = selected {
            self.select(id);
        }
    }

    /// Moving an archived session to the trash is destructive, so the row button
    /// only arms this confirmation. The dialog uses the fixed pane-scoped id
    /// `archive-trash` so the pending shortcuts stay blocked while it is open.
    fn trash_dialog(&mut self, ui: &mut Ui<'_>, action: &mut Option<Call>) {
        let key = ("archive-trash", self.pane);
        let armed = self.trash_confirm.as_deref().and_then(|id| {
            self.view
                .sessions
                .iter()
                .find(|s| s.id == id && s.archived)
                .map(|s| (id.to_owned(), s.title.clone()))
        });
        let Some((id, title)) = armed else {
            // Nothing armed, or the session left the archive list meanwhile.
            self.trash_confirm = None;
            if ui.is_dialog_open(key) {
                ui.close_dialog(key);
            }
            return;
        };
        ui.open_dialog(key);
        let mut decided = None;
        ui.dialog(key).title("移入回收站？").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.text(format!("“{title}”将移入回收站。")).w_fill();
            ui.text("移入后可在下方“回收站”列表中随时还原；确认前不会发出删除请求。")
                .w_fill()
                .text_sm()
                .muted();
            ui.row().w_fill().justify_end().gap(8).children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    decided = Some(false);
                }
                if ui.button("确认移入回收站").danger().clicked() {
                    decided = Some(true);
                }
            });
        });
        if ui.dialog_dismissed(key) {
            decided = Some(false);
        }
        if let Some(confirmed) = decided {
            self.trash_confirm = None;
            ui.close_dialog(key);
            if confirmed && self.view.role.can_run() {
                *action = Some(Call::Delete { session: id });
            }
        }
    }
    pub fn settings_modal(&mut self, ui: &mut Ui<'_>) {
        if !(self.settings_open || self.page == Page::Settings) {
            return;
        }
        let (ww, wh) = ui.window_size();
        let width = (ww - 32.).clamp(240., 1060.);
        let height = (wh - 40.).clamp(240., 780.);
        let scrim = ui.theme().scrim;
        ui.overlay(cpui::Place::Fill)
            .w_fill()
            .h_fill()
            .bg(scrim)
            .items_center()
            .justify_center()
            .children(|ui| {
                ui.add(SettingsDialogFrame {
                    app: self,
                    width,
                    height,
                })
                .aria_role(cpui::accesskit::Role::Dialog)
                .aria_label("设置")
                .response();
            });
    }

    fn settings_panel(&mut self, ui: &mut Ui<'_>, width: f32, height: f32) -> cpui::Response {
        if self.shortcut_recording.is_some() {
            let keys = ui.input().shortcuts.clone();
            if ui.take_key(cpui::Key::Escape) {
                self.shortcut_recording = None;
                self.shortcut_feedback = "已取消录制".into();
            } else if let Some(recording) = self.shortcut_recording.clone()
                && let Some(action) = shortcuts::Action::from_key(&recording)
            {
                for candidate in keys {
                    if shortcuts::is_modifier_only(candidate) {
                        continue;
                    }
                    let overrides = self
                        .changes
                        .as_ref()
                        .map(|saver| saver.last.shortcut_overrides.clone())
                        .unwrap_or_default();
                    match shortcuts::apply_recording(&overrides, action, candidate) {
                        Ok(next) => {
                            if let Some(saver) = &mut self.changes {
                                let mut prefs = saver.last.clone();
                                prefs.shortcut_overrides = next;
                                saver.update(prefs);
                            }
                            self.shortcut_recording = None;
                            self.shortcut_feedback =
                                format!("已更新「{}」的快捷键", action.label());
                        }
                        Err(reason) => self.shortcut_feedback = reason,
                    }
                    break;
                }
            } else {
                self.shortcut_recording = None;
                self.shortcut_feedback = "已取消录制".into();
            }
        }
        let dark = self.dark;
        let t = ui.theme();
        let mut tab = self.settings_tab.clone();
        let mut nav_clicked = None;
        let mut jump = None;
        let mut close = false;
        let nav_width = if width < 620. {
            156.
        } else if width < 820. {
            188.
        } else {
            236.
        };
        let (_, response) = ui
            .column()
            .w(width)
            .h(height)
            .bg(t.surface)
            .rounded(16.)
            .border(1., t.border)
            .overflow_hidden()
            .children_with_response(|ui| {
                ui.row().fill().children(|ui| {
                    let mut nav_theme = t;
                    nav_theme.row_height = 30.;
                    nav_theme.radius_sm = 8.;
                    nav_theme.muted = t.surface.mix(t.foreground, 0.07);
                    ui.column()
                        .w(nav_width)
                        .h_fill()
                        .bg(crate::design::sidebar_bg(dark))
                        .p(12.)
                        .children(|ui| {
                            ui.row().w_fill().pb(8.).children(|ui| {
                                ui.text("设置").text_size(14.).font_semibold();
                            });
                            let input = ui
                                .text_input(&mut self.settings_query)
                                .icon(I::Search)
                                .small()
                                .clearable()
                                .placeholder("搜索设置")
                                .w_fill()
                                .response();
                            if mem::take(&mut self.settings_search_focus) {
                                ui.focus(&input);
                            }
                            if input.changed() && self.shortcut_recording.is_some() {
                                self.shortcut_recording = None;
                                self.shortcut_feedback = "已取消录制".into();
                            }
                            let can_provider = self.provider_access().is_some();
                            ui.scroll().fill().children(|ui| {
                                ui.column().w_fill().pt(10.).gap(2.).children(|ui| {
                                    ui.with_theme(nav_theme, |ui| {
                                        for (key, label, symbol) in settings_ui::TABS {
                                            let response = ui
                                                .sidebar_item(&mut tab, key.to_owned(), label)
                                                .icon(symbol)
                                                .response();
                                            if response.clicked() {
                                                nav_clicked = Some(key);
                                            }
                                        }
                                    });
                                });
                                ui.column().w_fill().pt(12.).pb(2.).children(|ui| {
                                    ui.text("设置对象").text_size(11.).muted();
                                });
                                let mut jump_value: Option<settings_ui::Jump> = None;
                                ui.column().w_fill().gap(2.).children(|ui| {
                                    ui.with_theme(nav_theme, |ui| {
                                        for (value, label, symbol) in settings_ui::JUMPS {
                                            let item = ui
                                                .sidebar_item(&mut jump_value, Some(value), label)
                                                .icon(symbol);
                                            if value == settings_ui::Jump::Providers
                                                && !can_provider
                                            {
                                                item.tooltip(
                                                "需要在本机以管理员身份连接后才能配置模型服务商",
                                            )
                                            .response();
                                            } else {
                                                item.response();
                                            }
                                        }
                                    });
                                });
                                jump = jump_value;
                            });
                        });
                    if let Some(key) = nav_clicked {
                        self.settings_tab = key.to_owned();
                        self.settings_query.clear();
                        self.shortcut_feedback.clear();
                        if key != "shortcuts" {
                            self.shortcut_recording = None;
                        }
                    } else {
                        self.settings_tab = tab;
                    }
                    ui.column().w_fill().h_fill().children(|ui| {
                        ui.row()
                            .w_fill()
                            .justify_end()
                            .px(16.)
                            .pt(10.)
                            .children(|ui| {
                                if crate::design::icon(ui, "关闭设置", I::Close) {
                                    close = true;
                                }
                            });
                        if let Some(recording) = self.shortcut_recording.as_deref() {
                            let name = shortcuts::Action::from_key(recording)
                                .map_or(recording, |action| action.label());
                            ui.column().w_fill().px(20.).pb(4.).children(|ui| {
                                ui.column()
                                    .w_fill()
                                    .bg(crate::design::blue_soft(dark))
                                    .rounded(10.)
                                    .px(14.)
                                    .py(10.)
                                    .gap(4.)
                                    .children(|ui| {
                                        ui.text(format!(
                                            "正在录制「{name}」：请按新快捷键，Esc 取消"
                                        ))
                                        .text_sm()
                                        .font_medium()
                                        .text_color(crate::design::blue_ink(dark));
                                        if !self.shortcut_feedback.is_empty() {
                                            ui.text(&self.shortcut_feedback)
                                                .text_sm()
                                                .text_color(t.danger);
                                        }
                                    });
                            });
                        }
                        ui.scroll().fill().children(|ui| {
                            ui.column()
                                .w_fill()
                                .p(20.)
                                .pt(4.)
                                .items_center()
                                .children(|ui| {
                                    ui.column().w_fill().max_w(576.).gap(18.).children(|ui| {
                                        let query = self.settings_query.trim().to_lowercase();
                                        if !query.is_empty() {
                                            settings_ui::search_results(self, ui, &query);
                                        } else {
                                            match self.settings_tab.as_str() {
                                                "layout" => settings_ui::layout_tab(self, ui),
                                                "notifications" => {
                                                    settings_ui::notifications_tab(self, ui)
                                                }
                                                "browser" => settings_ui::browser_tab(self, ui),

                                                "appearance" => {
                                                    settings_ui::appearance_tab(self, ui)
                                                }
                                                "conversation" => {
                                                    settings_ui::conversation_tab(self, ui)
                                                }
                                                "shortcuts" => settings_ui::shortcuts_tab(self, ui),
                                                "agents" => settings_ui::agents_tab(self, ui),
                                                "hosts" => settings_ui::hosts_tab(self, ui),
                                                _ => settings_ui::general_tab(self, ui),
                                            }
                                        }
                                    });
                                });
                        });
                    });
                });
            });
        if !close && ui.key_pressed(cpui::Key::Escape) {
            ui.take_key(cpui::Key::Escape);
            close = true;
        }
        if let Some(jump) = jump {
            match jump {
                settings_ui::Jump::Agents => self.open_fleet_view(crate::agents::FleetView::Agents),
                settings_ui::Jump::Harness => {
                    self.open_fleet_view(crate::agents::FleetView::Harness)
                }
                settings_ui::Jump::Providers => self.open_providers_from_settings(ui),
                settings_ui::Jump::Remote => self.open(Page::Remote),
            }
            self.shortcut_recording = None;
            self.shortcut_feedback.clear();
        }
        if close {
            self.settings_open = false;
            self.shortcut_recording = None;
            self.shortcut_feedback.clear();
            if self.page == Page::Settings {
                // Prefer the page settings was opened from; an empty history
                // would otherwise strand the user on the overview.
                match self.settings_source.take() {
                    Some(source) => self.open(source),
                    None => {
                        self.travel(false);
                        if self.page == Page::Settings {
                            self.open(Page::Overview);
                        }
                    }
                }
            } else {
                self.settings_source = None;
                ui.clear_focus();
                if self.page == Page::Thread {
                    let key = self
                        .view
                        .active
                        .as_ref()
                        .map_or(composer::NEW_SESSION, |session| session.id.as_str())
                        .to_owned();
                    self.request_composer_focus(&key);
                }
            }
        }
        response
    }

    fn leave_settings_for_local_form(&mut self) {
        self.settings_open = false;
        self.settings_source = None;
        self.shortcut_recording = None;
        self.shortcut_feedback.clear();
        if self.page == Page::Settings {
            self.open(Page::Agents);
        }
    }

    fn open_providers_from_settings(&mut self, ui: &mut Ui<'_>) {
        if self.provider_access().is_none() {
            self.provider_settings(ui, None);
            return;
        }
        self.leave_settings_for_local_form();
        self.provider_settings(ui, None);
    }

    fn open_local_agents_from_settings(&mut self, ui: &mut Ui<'_>) {
        if self.provider_access().is_none() {
            self.local_agent_settings(ui, None);
            return;
        }
        self.leave_settings_for_local_form();
        self.local_agent_settings(ui, None);
    }
}

struct SettingsDialogFrame<'a> {
    app: &'a mut Desktop,
    width: f32,
    height: f32,
}

impl cpui::Widget for SettingsDialogFrame<'_> {
    fn show(self, ui: &mut Ui<'_>) -> cpui::Response {
        self.app.settings_panel(ui, self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role, Setup};

    fn archive_app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, rx) = mpsc::channel(12);
        app.actions = actions;
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "0.2.1".into();
        app.view.sessions = vec![Session {
            id: "archived".into(),
            title: "Archived session".into(),
            agent: "cli".into(),
            archived: true,
            project: None,
            worktree: None,
        }];
        app.changes = Some(Saver::detached(Preferences::default()));
        (app, rx)
    }

    #[test]
    fn trash_button_only_arms_a_confirmation_and_cancel_sends_nothing() {
        let (mut app, mut rx) = archive_app();
        app.page = Page::Archive;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "移入回收站");
        window.frame();
        assert!(
            rx.try_recv().is_err(),
            "arming the button must not delete anything"
        );
        assert!(window.find(Role::Dialog, "移入回收站？").is_some());
        assert!(
            window
                .find(
                    Role::Label,
                    "移入后可在下方“回收站”列表中随时还原；确认前不会发出删除请求。"
                )
                .is_some()
        );
        window.click(Role::Button, "取消");
        window.frame();
        assert!(rx.try_recv().is_err());
        assert!(window.app.trash_confirm.is_none());

        window.click(Role::Button, "移入回收站");
        window.frame();
        assert!(rx.try_recv().is_err());
        window.click(Role::Button, "确认移入回收站");
        window.frame();
        assert!(
            matches!(rx.try_recv(), Ok(Action::Run(Call::Delete { session })) if session == "archived")
        );
        assert!(window.app.trash_confirm.is_none());
    }

    #[test]
    fn closing_settings_restores_the_page_it_was_opened_from() {
        let (mut app, _rx) = archive_app();
        app.page = Page::Archive;
        app.open(Page::Settings);
        app.page = Page::Settings;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(Role::Button, "关闭设置");
        window.frame();
        assert!(window.app.page == Page::Archive);
        assert!(!window.app.settings_open);
    }

    #[test]
    fn closing_settings_without_a_recorded_source_still_falls_back() {
        let (mut app, _rx) = archive_app();
        app.page = Page::Settings;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(Role::Button, "关闭设置");
        window.frame();
        assert!(window.app.page == Page::Overview);
    }
}
