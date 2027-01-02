//! This catalog belongs to the local desktop user. A connected host cannot
//! select a package, run a plugin or see its input or output.
use super::*;
use anyhow::{Context, Result};
use aster_plugin::{Entry, MAX_INPUT, Package, Registry};
use cpui::FileDialog;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

fn registry() -> Result<Registry> {
    let path = std::env::var_os("ASTER_PLUGIN_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("ASTER_DATA_DIR").map(|root| PathBuf::from(root).join("plugins"))
        })
        .or_else(|| {
            directories::ProjectDirs::from("io.github", "NEO-ASTER-AI", "Aster")
                .map(|d| d.data_local_dir().join("plugins"))
        })
        .context("无法定位本机插件目录")?;
    Ok(Registry::new(path))
}

enum Job {
    List,
    Inspect(PathBuf),
    Install(Package, Option<Entry>),
    Remove(Entry),
    Run(Entry, String),
}
enum Finished {
    Catalog(Vec<Entry>, Option<String>),
    Review(Package),
    Output(String),
}
impl Job {
    fn execute(self, registry: &Registry) -> Result<Finished> {
        let selected = match self {
            Job::Inspect(path) => return Ok(Finished::Review(Package::inspect(&path)?)),
            Job::Run(entry, input) => return Ok(Finished::Output(registry.run(&entry, &input)?)),
            Job::List => None,
            Job::Install(package, prior) => {
                registry.install(&package, prior.as_ref())?;
                Some(package.entry().id.clone())
            }
            Job::Remove(entry) => {
                registry.remove(&entry)?;
                None
            }
        };
        Ok(Finished::Catalog(registry.list()?, selected))
    }
}

#[derive(Default)]
pub(crate) struct Plugins {
    loaded: bool,
    receiver: Option<Receiver<Result<Finished>>>,
    problem: String,
    installed: Vec<Entry>,
    review: Option<Package>,
    selected: String,
    removing: bool,
    input: String,
    output: Option<String>,
}
impl Plugins {
    fn submit(&mut self, ui: &mut Ui<'_>, job: Job) {
        if self.receiver.is_some() {
            return;
        }
        self.problem.clear();
        let (tx, rx) = mpsc::sync_channel(1);
        let waker = ui.waker();
        match std::thread::Builder::new()
            .name("aster-plugin".into())
            .spawn(move || {
                let _ = tx.send(registry().and_then(|reg| job.execute(&reg)));
                waker.wake();
            }) {
            Ok(_) => self.receiver = Some(rx),
            Err(_) => self.problem = "无法启动插件，请稍后重试。".into(),
        }
    }

    pub(crate) fn market_sync(&mut self, ui: &mut Ui<'_>) {
        if !self.loaded {
            self.loaded = true;
            self.submit(ui, Job::List);
        }
        self.poll();
    }

    pub(crate) fn market_entries(&self) -> &[Entry] {
        &self.installed
    }

    pub(crate) fn market_review(&self) -> Option<&Package> {
        self.review.as_ref()
    }

    pub(crate) fn market_problem(&self) -> &str {
        &self.problem
    }

    pub(crate) fn market_output(&self) -> Option<&str> {
        self.output.as_deref()
    }

    pub(crate) fn market_busy(&self) -> bool {
        self.receiver.is_some()
    }

    pub(crate) fn market_inspect(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        self.output = None;
        self.submit(ui, Job::Inspect(path));
    }

    pub(crate) fn market_review_example(&mut self) {
        self.problem.clear();
        self.output = None;
        self.review = Some(Package::example());
    }

    pub(crate) fn market_confirm_review(&mut self, ui: &mut Ui<'_>) {
        if self.receiver.is_some() {
            return;
        }
        if let Some(package) = self.review.take() {
            let prior = self
                .installed
                .iter()
                .find(|entry| entry.id == package.entry().id)
                .cloned();
            self.submit(ui, Job::Install(package, prior));
        }
    }

    pub(crate) fn market_cancel_review(&mut self) {
        self.review = None;
    }

    pub(crate) fn market_remove(&mut self, ui: &mut Ui<'_>, entry: Entry) {
        self.submit(ui, Job::Remove(entry));
    }

    pub(crate) fn market_run(&mut self, ui: &mut Ui<'_>, entry: Entry, input: String) {
        self.output = None;
        self.submit(ui, Job::Run(entry, input));
    }

    pub(crate) fn market_clear_output(&mut self) {
        self.output = None;
    }

    fn poll(&mut self) {
        let Some(rx) = self.receiver.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.problem = "插件执行意外中断。".into(),
            Ok(Err(err)) => self.problem = format!("{err:#}"),
            Ok(Ok(Finished::Output(result))) => self.output = Some(result),
            Ok(Ok(Finished::Review(package))) => self.review = Some(package),
            Ok(Ok(Finished::Catalog(entries, id))) => {
                let old = self.installed.iter().find(|e| e.id == self.selected);
                let selected = id.as_ref().unwrap_or(&self.selected);
                let new = entries
                    .iter()
                    .find(|e| &e.id == selected)
                    .or_else(|| entries.first());
                if old != new {
                    self.output = None;
                }
                self.selected = new.map(|e| e.id.clone()).unwrap_or_default();
                self.installed = entries;
                self.removing = false;
            }
        }
        self.receiver = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        if !self.loaded {
            self.loaded = true;
            self.submit(ui, Job::List);
        }
        self.poll();
        if let Some([path]) = ui.file_dialog_result("plugin-import") {
            self.submit(ui, Job::Inspect(path.clone()));
        }
        if let Some([path]) = ui.file_dialog_result("plugin-example") {
            changes
                .actions
                .push(Action::Export(path.clone(), Package::example().encode()));
        }
        let t = ui.theme();
        ui.row().w_fill().items_end().gap(10).children(|ui| {
            ui.column().gap(3).w_fill().children(|ui| {
                ui.text("本地插件").text_size(16).font_semibold();
                ui.text("本机沙箱里的离线 WebAssembly 文本过滤器；只有你在下方输入的内容会交给插件，插件无权访问网络、文件、命令或会话。")
                    .muted()
                    .text_sm()
                    .w_fill()
                    .line_height(18);
            });
            if icon(ui, "刷新本地插件", I::Refresh) && self.review.is_none() && !self.removing {
                self.submit(ui, Job::List);
            }
        });
        if !self.problem.is_empty() {
            ui.text(&self.problem)
                .text_sm()
                .text_color(t.danger)
                .w_fill()
                .line_clamp(4);
        }
        if self.receiver.is_some() {
            ui.text("正在处理…").muted();
            return;
        }
        if let Some(package) = self.review.as_ref() {
            let item = package.entry();
            let prior = self.installed.iter().find(|e| e.id == item.id).cloned();
            let mut install = false;
            let mut cancel = false;
            panel(ui, |ui| {
                ui.text("检查插件包").text_size(15).font_semibold();
                ui.text(&item.description).muted().text_sm().w_fill();
                ui.text(format!(
                    "{}   ·   v{}   ·   {} B",
                    item.name, item.version, item.size
                ))
                .font_semibold()
                .w_fill();
                ui.text(&item.id).text_sm().mono().muted().w_fill();
                ui.text(format!("SHA-256  {}", item.digest))
                    .mono()
                    .text_sm()
                    .selectable()
                    .w_fill();
                ui.text("仅允许文本输入和输出。插件无权访问网络、文件、系统命令或会话。运行内存上限为 8 MiB。").text_sm().w_fill();
                let newer = prior.as_ref().is_none_or(|e| item.version > e.version);
                if let Some(old) = &prior {
                    ui.text(if newer {
                        format!("将更新已安装的 {} v{}，请核对来源。", old.name, old.version)
                    } else {
                        "已安装相同或更新的版本。".into()
                    })
                    .text_sm()
                    .text_color(t.warning)
                    .w_fill();
                }
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    cancel = ui.button("取消").ghost().clicked();
                    install = ui
                        .button(if prior.is_none() {
                            "确认安装"
                        } else {
                            "确认更新"
                        })
                        .primary()
                        .disabled(!newer)
                        .clicked();
                });
            });
            if install && let Some(package) = self.review.take() {
                self.submit(ui, Job::Install(package, prior));
            } else if cancel {
                self.review = None;
            }
            return;
        }
        let narrow = ui.available_width() < 485.;
        if !self.removing {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                if ui
                    .button("导入插件包")
                    .icon(I::Upload)
                    .small()
                    .outline()
                    .clicked()
                {
                    ui.show_file_dialog(
                        "plugin-import",
                        FileDialog::open_file().title("选择 Aster 插件包 · .aster-plugin.json"),
                    );
                }
                if ui.button("导出示例包").small().ghost().clicked() {
                    ui.show_file_dialog(
                        "plugin-example",
                        FileDialog::save_file().file_name("markdown-quote.aster-plugin.json"),
                    );
                }
            });
        }
        let entry = self
            .installed
            .iter()
            .find(|e| e.id == self.selected)
            .cloned();
        if let Some(item) = entry {
            panel(ui, |ui| {
                if self.removing {
                    ui.text("卸载本地插件").text_size(15).font_semibold();
                    ui.text(format!(
                        "将从本机移除 {} v{}。已加入会话的内容会保留。",
                        item.name, item.version
                    ))
                    .text_sm()
                    .muted()
                    .w_fill();
                    ui.row().gap(8).children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            self.removing = false;
                        }
                        if ui.button("确认卸载").danger().clicked() {
                            self.removing = false;
                            self.submit(ui, Job::Remove(item));
                        }
                    });
                    return;
                }
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.row().p(8).rounded(10).bg(t.muted).children(|ui| {
                        ui.icon(I::Code).size(16).text_color(t.muted_foreground);
                    });
                    ui.column().w_fill().gap(3).children(|ui| {
                        let names = self
                            .installed
                            .iter()
                            .map(|e| (e.id.clone(), e.name.as_str()))
                            .collect::<Vec<_>>();
                        if crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut self.selected, &names).w_fill()
                        )
                        .changed()
                        {
                            self.output = None;
                        }
                        ui.text(&item.description)
                            .muted()
                            .text_sm()
                            .w_fill()
                            .line_clamp(2);
                    });
                    badge(ui, &format!("v{}", item.version), t.accent);
                    if ui.button("卸载").small().ghost().clicked() {
                        self.removing = true;
                    }
                });
                if ui
                    .textarea(&mut self.input)
                    .w_fill()
                    .multiline(3)
                    .placeholder("输入要处理的文本")
                    .changed()
                {
                    self.output = None;
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let length = self.input.len();
                    ui.text(format!("{} / {} B", length, MAX_INPUT))
                        .text_sm()
                        .muted()
                        .w_fill();
                    if ui
                        .button("运行插件")
                        .icon(I::Play)
                        .primary()
                        .disabled(length > MAX_INPUT || length == 0)
                        .clicked()
                    {
                        self.output = None;
                        self.submit(ui, Job::Run(item, self.input.clone()));
                    }
                });
                if let Some(output) = &self.output {
                    label(ui, "运行结果");
                    ui.text(output).mono().selectable().w_fill().line_clamp(14);
                    ui.row().items_center().gap(8).w_fill().children(|ui| {
                        if ui.button("复制结果").small().outline().clicked() {
                            ui.copy_text(output);
                        }
                        let ready = view.role.can_run()
                            && view.active.as_ref().is_some_and(|s| !s.archived)
                            && !output.trim().is_empty()
                            && output.len() <= MAX_INPUT;
                        if ui
                            .button("加入当前草稿")
                            .small()
                            .primary()
                            .disabled(!ready)
                            .clicked()
                        {
                            changes.draft = Some(output.clone());
                        }
                    });
                }
            });
        }
        if !self
            .installed
            .iter()
            .any(|e| e.id == "aster-markdown-quote")
            && !self.removing
        {
            panel(ui, |ui| {
                let example = Package::example();
                named(ui, &example.entry().name, "Aster 示例插件  ·  v1", I::Code);
                ui.text(&example.entry().description)
                    .muted()
                    .text_sm()
                    .w_fill();
                if ui
                    .button("查看并安装")
                    .primary()
                    .w(if narrow { 108 } else { 126 })
                    .clicked()
                {
                    self.problem.clear();
                    self.review = Some(example);
                }
            });
        }
    }
}
