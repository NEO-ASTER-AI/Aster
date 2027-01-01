use super::*;

impl Desktop {
    pub fn welcome(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let (w, h) = ui.window_size();
        let wide = w >= 920. && h >= 540.;
        ui.row().fill().p(16).bg(t.surface).children(|ui| {
            if wide {
                ui.column()
                    .w((w * 0.42).min(620.))
                    .h_fill()
                    .bg(cpui::Color::hex(0x101f36))
                    .rounded(26)
                    .p(34)
                    .gap(14)
                    .children(|ui| {
                        let white = cpui::Color::hex(0xf6f9ff);
                        ui.row().gap(10).items_center().w_fill().children(|ui| {
                            ui.image(logo()).size(37, 37).alt("Aster");
                            ui.text("Aster").font_bold().text_size(26).text_color(white);
                        });
                        crate::design::constellation(ui);
                        ui.text("切换设备，继续工作")
                            .text_size(28)
                            .font_bold()
                            .text_color(white);
                        ui.text(
                            "本机主机随 Aster 退出而下线；独立远程服务器上的任务由该服务继续管理。",
                        )
                        .text_size(15)
                        .line_height(25)
                        .w_fill()
                        .text_color(cpui::Color::hex(0xb1c2da));
                    });
            }
            ui.column().fill().px(18).children(|ui| {
                ui.row()
                    .w_fill()
                    .py(6)
                    .gap(7)
                    .items_center()
                    .children(|ui| {
                        if !wide {
                            ui.image(logo()).size(30, 30).alt("Aster");
                            ui.text("Aster").text_size(19).font_bold();
                        }
                        ui.spacer();
                        if icon(
                            ui,
                            if self.dark {
                                "浅色模式"
                            } else {
                                "深色模式"
                            },
                            if self.dark { I::Sun } else { I::Moon },
                        ) {
                            self.toggle_theme(ui);
                        }
                    });
                let target_h = if self.account.pairing { 550. } else { 440. };
                let top = ((h - target_h - 76.) * 0.47).max(4.);
                ui.scroll().fill().items_center().children(|ui| {
                    ui.column()
                        .w_fill()
                        .max_w(414)
                        .gap(17)
                        .py(top)
                        .children(|ui| {
                            ui.column().gap(8).w_fill().children(|ui| {
                                ui.text(if self.account.pairing {
                                    "配对新设备"
                                } else {
                                    "连接工作区"
                                })
                                .font_bold()
                                .text_size(28);
                                ui.text(if self.account.pairing {
                                    "使用管理员发出的一次性邀请。"
                                } else {
                                    "连接本机或其他 Aster 主机。"
                                })
                                .muted()
                                .w_fill();
                            });
                            self.account.form(ui, &mut self.error, true);
                            if !self.error.is_empty() || !self.notice.is_empty() {
                                let (message, color) = if self.error.is_empty() {
                                    (&self.notice, t.success)
                                } else {
                                    (&self.error, t.danger)
                                };
                                ui.row()
                                    .bg(t.surface.mix(color, 0.085))
                                    .p(12)
                                    .rounded(12)
                                    .w_fill()
                                    .children(|ui| {
                                        ui.text(message)
                                            .text_sm()
                                            .w_fill()
                                            .text_color(color)
                                            .selectable();
                                    });
                            }
                        });
                });
            });
        });
    }
}

impl Account {
    pub(super) fn form(&mut self, ui: &mut Ui<'_>, error: &mut String, bookmarks: bool) {
        let t = ui.theme();
        let busy = self.job.is_some();
        if bookmarks && !self.pairing && !self.saved.is_empty() {
            let mut address = self.url.clone();
            let options: Vec<_> = self
                .saved
                .iter()
                .map(|server| (server.address.clone(), server.label()))
                .collect();
            if crate::navigation::popup_select!(
                ui,
                ui.select(&mut address, &options).w_fill().disabled(busy)
            )
            .changed()
            {
                self.choose_origin(address);
                error.clear();
            }
        }
        ui.row()
            .p(4)
            .w_fill()
            .gap(4)
            .bg(t.muted)
            .rounded(13)
            .children(|ui| {
                for (pairing, title, symbol) in [
                    (false, "访问令牌", I::Key),
                    (true, "邀请配对", I::Smartphone),
                ] {
                    let mut tab = t;
                    tab.secondary = t.surface;
                    tab.secondary_foreground = t.foreground;
                    ui.with_theme(tab, |ui| {
                        let button = ui.button(title).icon(symbol).disabled(busy).w_fill();
                        if (if self.pairing == pairing {
                            button
                        } else {
                            button.ghost()
                        })
                        .clicked()
                        {
                            self.pairing = pairing;
                            error.clear();
                        }
                    });
                }
            });
        if self.pairing {
            ui.column().w_fill().gap(7).children(|ui| {
                label(ui, "配对链接");
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.text_input(&mut self.link)
                        .password()
                        .placeholder("粘贴 aster://pair 链接")
                        .w_fill();
                    if ui
                        .button("读取链接")
                        .outline()
                        .disabled(busy || self.link.trim().is_empty())
                        .clicked()
                    {
                        match self.parse() {
                            Ok(()) => error.clear(),
                            Err(e) => *error = e.to_string(),
                        }
                    }
                });
            });
        }
        ui.column().w_fill().gap(7).children(|ui| {
            label(ui, "服务地址");
            if ui
                .text_input(&mut self.url)
                .icon(I::Globe)
                .placeholder("https://host.example.org 或 ssh://dev:8787")
                .disabled(busy)
                .w_fill()
                .changed()
            {
                self.token.clear();
                self.fingerprint.clear();
                if !self.invite_id.is_empty() {
                    self.code.clear();
                    self.invite_id.clear();
                }
                error.clear();
            }
            if self.url.starts_with("ssh://") {
                ui.text("端口指远端 Aster Server，SSH 账号和端口由本机 OpenSSH 配置决定。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            if let Some(hint) = address_hint(&self.url) {
                ui.text(hint).muted().text_sm().w_fill();
            }
        });
        if self.pairing {
            if !self.name_touched && self.name.is_empty() {
                let name = local_name();
                if usable_name(&name) {
                    self.name = name;
                }
            }
            ui.column().w_fill().gap(7).children(|ui| {
                label(ui, "设备名称");
                if ui
                    .text_input(&mut self.name)
                    .placeholder("供主机管理员识别")
                    .disabled(busy)
                    .w_fill()
                    .changed()
                {
                    self.name_touched = true;
                }
            });
            ui.column().w_fill().gap(7).children(|ui| {
                label(ui, "邀请信息");
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text_input(&mut self.invite_id)
                        .placeholder("邀请 ID")
                        .disabled(busy)
                        .w_fill();
                    ui.text_input(&mut self.code)
                        .password()
                        .placeholder("六位码")
                        .disabled(busy)
                        .w(110);
                });
            });
            let ready = !busy
                && self.code.len() == 6
                && self.code.bytes().all(|b| b.is_ascii_digit())
                && Uuid::parse_str(self.invite_id.trim()).is_ok()
                && !self.name.trim().is_empty()
                && !self.url.trim().is_empty();
            if ui
                .button("申请配对")
                .primary()
                .w_fill()
                .large()
                .icon(I::ShieldCheck)
                .disabled(!ready)
                .clicked()
            {
                let url = self.url.trim().to_owned();
                let request = Enrollment {
                    id: self.invite_id.trim().into(),
                    code: self.code.clone(),
                    name: self.name.trim().into(),
                };
                self.start(ui, move || {
                    let host = Host::new(&url, String::new())?;
                    let key = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(host.enroll(request))?;
                    Ok(ConnectionResult::Pair(url, key))
                });
            }
            ui.text("先核对目标地址。申请后还需管理员批准本机指纹。")
                .text_sm()
                .muted()
                .w_fill();
        } else {
            let mut enter = false;
            ui.column().w_fill().gap(7).children(|ui| {
                label(ui, "访问令牌");
                let field = ui
                    .text_input(&mut self.token)
                    .password()
                    .icon(I::Key)
                    .placeholder("输入设备令牌")
                    .disabled(busy)
                    .w_fill()
                    .response();
                if field.changed() {
                    self.fingerprint.clear();
                }
                enter = field.submitted();
                if !self.fingerprint.is_empty() {
                    ui.text(format!("设备指纹  {}", self.fingerprint))
                        .mono()
                        .text_sm()
                        .selectable()
                        .w_fill();
                }
            });
            let ready = !busy && !self.token.is_empty() && !self.url.trim().is_empty();
            if (ui
                .button(if busy {
                    "正在连接…"
                } else {
                    "连接工作区"
                })
                .primary()
                .large()
                .w_fill()
                .icon_end(I::ArrowRight)
                .disabled(!ready)
                .clicked()
                || enter)
                && ready
            {
                let token = self.token.clone();
                let url = self.url.trim().to_owned();
                self.start(ui, move || {
                    let host = Host::new(&url, token)?;
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?
                        .block_on(host.call(Call::Status))?;
                    Ok(ConnectionResult::Connected(url, host))
                });
            }
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                ui.icon(I::Lock).size(14).text_color(t.muted_foreground);
                ui.text("凭据仅保存在当前窗口内存中")
                    .text_sm()
                    .muted()
                    .w_fill();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as Widget, Setup};

    fn welcome_app(url: &str) -> Desktop {
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.account.login_required = true;
        app.account.url = url.into();
        app
    }

    #[test]
    fn connection_pairing_prefills_the_device_name_and_keeps_edits() {
        let mut window = Harness::with(
            Setup::new().size(1240, 820),
            welcome_app("http://127.0.0.1:8787"),
        );
        window.click(Widget::Button, "邀请配对");
        window.frame();
        let expected = local_name();
        let expected = if usable_name(&expected) {
            expected
        } else {
            String::new()
        };
        assert_eq!(window.app.account.name, expected);
        if expected.is_empty() {
            return;
        }
        let field = window
            .all(Widget::TextInput)
            .into_iter()
            .find(|input| input.node.value() == Some(expected.as_str()))
            .expect("the device name is prefilled");
        window.click_at(field.center());
        window.type_text("改");
        window.frame();
        assert!(window.app.account.name.contains("改"));
        assert!(window.app.account.name_touched);
    }

    #[test]
    fn connection_address_hint_leaves_the_typed_address_alone() {
        let mut app = welcome_app("http://127.0.0.1:8787");
        app.account.url = "host:8787".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        let hint = address_hint("host:8787").expect("a bare host and port needs a scheme");
        assert!(window.find(Widget::Label, hint).is_some());
        assert_eq!(window.app.account.url, "host:8787");
    }
}
