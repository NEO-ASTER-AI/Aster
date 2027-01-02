//! Composer prompt stash lives only in memory, split by pane, host and session scope.
use super::*;
use aster_protocol::TurnOptions;
use std::mem;

pub(super) const STASH_LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StashTarget {
    pub(super) agent: String,
    pub(super) project: String,
}
impl StashTarget {
    fn keeps_project(&self, actual: &Self) -> bool {
        if self.project.is_empty() {
            actual.project.is_empty() && self.agent == actual.agent
        } else {
            actual.project == self.project
        }
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    id: u64,
    text: String,
    basket: Basket,
    options: TurnOptions,
    target: Option<StashTarget>,
}

struct Prompt {
    text: String,
    basket: Basket,
    options: TurnOptions,
}

#[derive(Default)]
pub(super) struct Scope {
    entries: Vec<Entry>,
    undo: Option<Vec<Entry>>,
    next_id: u64,
    // Advanced only when a prompt moves between the composer and the stash, so a
    // late send/steer/reconcile receipt can tell restored content from the request.
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StashOutcome {
    Stashed,
    Empty,
    Full,
}

impl Composer {
    pub(super) fn generation(&self, key: &str) -> u64 {
        self.stashes.get(key).map_or(0, |scope| scope.generation)
    }

    fn scope_mut(&mut self, key: &str) -> &mut Scope {
        self.stashes.entry(key.to_owned()).or_default()
    }

    pub(super) fn record_submission(&mut self, scope: &str, id: &str) {
        let generation = self.generation(scope);
        self.submissions.insert(id.to_owned(), generation);
    }

    pub(super) fn submission_is_current(&self, id: &str, scope: &str) -> bool {
        self.submissions.get(id).copied().unwrap_or(0) == self.generation(scope)
    }

    pub(super) fn consume_submission(&mut self, id: &str, scope: &str) -> bool {
        let fresh = self.submission_is_current(id, scope);
        self.submissions.remove(id);
        fresh
    }

    pub fn any_stashed(&self) -> bool {
        self.stashes
            .values()
            .any(|scope| !scope.entries.is_empty() || scope.undo.is_some())
    }

    pub fn has_stash(&self, key: &str) -> bool {
        self.stashes
            .get(key)
            .is_some_and(|scope| !scope.entries.is_empty())
    }

    pub fn stash_count(&self, key: &str) -> usize {
        self.stashes.get(key).map_or(0, |scope| scope.entries.len())
    }

    #[cfg(test)]
    pub(crate) fn stash_ids(&self, key: &str) -> Vec<u64> {
        self.stashes
            .get(key)
            .map(|scope| scope.entries.iter().map(|entry| entry.id).collect())
            .unwrap_or_default()
    }

    pub(super) fn stash_can_undo(&self, key: &str) -> bool {
        self.stashes
            .get(key)
            .is_some_and(|scope| scope.undo.is_some())
    }

    fn take_prompt(&mut self, key: &str, text: &mut String, agent: &str) -> Prompt {
        let text = mem::take(text);
        let basket = self.drafts.remove(key).unwrap_or_default();
        let options = self.models.selected(key);
        self.models.choose(key, agent, None, None);
        Prompt {
            text,
            basket,
            options,
        }
    }

    fn install_prompt(&mut self, key: &str, text: &mut String, agent: &str, prompt: Prompt) {
        *text = prompt.text;
        if prompt.basket.full() {
            self.drafts.insert(key.to_owned(), prompt.basket);
        } else {
            self.drafts.remove(key);
        }
        self.models.choose(
            key,
            agent,
            prompt.options.model,
            prompt.options.reasoning_effort,
        );
    }

    pub(super) fn stash_current(
        &mut self,
        key: &str,
        text: &mut String,
        agent: &str,
        target: Option<StashTarget>,
    ) -> StashOutcome {
        let options = self.models.selected(key);
        if text.trim().is_empty() && !self.has_context(key) && options == TurnOptions::default() {
            return StashOutcome::Empty;
        }
        if self.stash_count(key) >= STASH_LIMIT {
            return StashOutcome::Full;
        }
        let prompt = self.take_prompt(key, text, agent);
        let scope = self.scope_mut(key);
        let id = scope.next_id;
        scope.next_id = scope.next_id.wrapping_add(1);
        scope.entries.push(Entry {
            id,
            text: prompt.text,
            basket: prompt.basket,
            options: prompt.options,
            target,
        });
        scope.undo = None;
        scope.generation = scope.generation.wrapping_add(1);
        StashOutcome::Stashed
    }

    pub(super) fn peek_stash(&self, key: &str, id: u64) -> Option<Entry> {
        self.stashes
            .get(key)?
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
    }

    pub(super) fn restore_stash(
        &mut self,
        key: &str,
        id: u64,
        text: &mut String,
        agent: &str,
        current_target: Option<StashTarget>,
    ) -> Option<(Entry, bool)> {
        let index = self
            .stashes
            .get(key)?
            .entries
            .iter()
            .position(|entry| entry.id == id)?;
        let swapping = !text.trim().is_empty()
            || self.has_context(key)
            || self.models.selected(key) != TurnOptions::default();
        let current = swapping.then(|| self.take_prompt(key, text, agent));
        let scope = self.stashes.get_mut(key)?;
        let incoming = if let Some(prompt) = current {
            let outgoing = Entry {
                id,
                text: prompt.text,
                basket: prompt.basket,
                options: prompt.options,
                target: current_target,
            };
            mem::replace(&mut scope.entries[index], outgoing)
        } else {
            scope.entries.remove(index)
        };
        scope.undo = None;
        scope.generation = scope.generation.wrapping_add(1);
        Some((incoming, swapping))
    }

    pub(super) fn install_entry(
        &mut self,
        key: &str,
        text: &mut String,
        agent: &str,
        entry: Entry,
    ) {
        self.install_prompt(
            key,
            text,
            agent,
            Prompt {
                text: entry.text,
                basket: entry.basket,
                options: entry.options,
            },
        );
    }

    #[cfg(test)]
    pub(super) fn restore_plain(
        &mut self,
        key: &str,
        id: u64,
        text: &mut String,
        agent: &str,
    ) -> Option<bool> {
        let (entry, swapped) = self.restore_stash(key, id, text, agent, None)?;
        self.install_entry(key, text, agent, entry);
        Some(swapped)
    }

    pub(super) fn delete_stash(&mut self, key: &str, id: u64) -> bool {
        let Some(scope) = self.stashes.get_mut(key) else {
            return false;
        };
        let before = scope.entries.len();
        scope.entries.retain(|entry| entry.id != id);
        if scope.entries.len() == before {
            return false;
        }
        scope.undo = None;
        true
    }

    pub(super) fn clear_stash(&mut self, key: &str) -> bool {
        let Some(scope) = self.stashes.get_mut(key) else {
            return false;
        };
        if scope.entries.is_empty() {
            return false;
        }
        scope.undo = Some(mem::take(&mut scope.entries));
        true
    }

    pub(super) fn undo_clear_stash(&mut self, key: &str) -> bool {
        let Some(scope) = self.stashes.get_mut(key) else {
            return false;
        };
        let Some(entries) = scope.undo.take() else {
            return false;
        };
        scope.entries = entries;
        true
    }

    fn stash_rows(&self, key: &str) -> Vec<(u64, String, String)> {
        let Some(scope) = self.stashes.get(key) else {
            return Vec::new();
        };
        scope
            .entries
            .iter()
            .rev()
            .map(|entry| (entry.id, stash_title(entry), stash_meta(entry, key)))
            .collect()
    }
}

fn stash_title(entry: &Entry) -> String {
    let line = entry
        .text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        return "仅附件或记忆".into();
    }
    let mut title: String = line.chars().take(30).collect();
    if line.chars().count() > 30 {
        title.push('…');
    }
    title
}

fn stash_meta(entry: &Entry, key: &str) -> String {
    let mut parts = Vec::new();
    let chars = entry.text.chars().count();
    if chars > 0 {
        parts.push(format!("{chars} 字"));
    }
    if !entry.basket.files.is_empty() {
        parts.push(format!("{} 个附件", entry.basket.files.len()));
    }
    if !entry.basket.notes.is_empty() {
        parts.push(format!("{} 条记忆", entry.basket.notes.len()));
    }
    if let Some(model) = &entry.options.model {
        parts.push(model.clone());
    }
    if let Some(effort) = &entry.options.reasoning_effort {
        parts.push(format!("推理 {effort}"));
    }
    if key == NEW_SESSION
        && let Some(target) = &entry.target
    {
        let project = if target.project.is_empty() {
            "Agent 默认目录"
        } else {
            &target.project
        };
        parts.push(format!("目标 {} · {project}", target.agent));
    }
    if parts.is_empty() {
        "暂存内容".into()
    } else {
        parts.join(" · ")
    }
}

enum StashAction {
    Stash,
    Restore(u64),
    Delete(u64),
    Clear,
    Undo,
}

fn filter_restored_stash(mut entry: Entry, actual: &StashTarget) -> (Entry, bool) {
    let Some(target) = entry.target.take() else {
        return (entry, false);
    };
    let agent_changed = target.agent != actual.agent;
    let target_changed = agent_changed || target.project != actual.project;
    let mut adjusted = false;
    if agent_changed && entry.options != TurnOptions::default() {
        entry.options = TurnOptions::default();
        adjusted = true;
    }
    let keep_project = target.keeps_project(actual);
    let before = entry.basket.notes.len();
    entry.basket.notes.retain(|note| match note.scope {
        aster_protocol::MemoryScope::Host => true,
        aster_protocol::MemoryScope::Project => keep_project,
        _ => false,
    });
    if entry.basket.notes.len() != before {
        adjusted = true;
    }
    (entry, adjusted || target_changed)
}

impl Desktop {
    fn stash_target(&self) -> StashTarget {
        StashTarget {
            agent: self.agent.clone(),
            project: self.new_project.clone(),
        }
    }

    fn stash_session_target(&self, key: &str, agent: &str) -> StashTarget {
        let project = self
            .view
            .active
            .as_ref()
            .filter(|session| session.id == key)
            .or_else(|| self.view.sessions.iter().find(|session| session.id == key))
            .and_then(|session| session.project.clone())
            .unwrap_or_default();
        StashTarget {
            agent: agent.to_owned(),
            project,
        }
    }

    fn valid_stash_target(&self, target: &StashTarget) -> bool {
        if !target.project.is_empty() && self.view.project(&target.project).is_none() {
            return false;
        }
        !target.agent.is_empty()
            && self
                .view
                .project_agents(&target.project)
                .contains(&target.agent)
    }

    fn stash_unavailable(&self, key: &str, agent: &str) -> bool {
        key == NEW_SESSION
            && (agent.is_empty() || self.view.project_agents(&self.new_project).is_empty())
    }

    pub(crate) fn stash_current_prompt(&mut self, key: &str, agent: &str) -> StashOutcome {
        if self.stash_unavailable(key, agent) {
            return StashOutcome::Empty;
        }
        let target = (key == NEW_SESSION).then(|| self.stash_target());
        let outcome = self
            .composer
            .stash_current(key, &mut self.draft, agent, target);
        match outcome {
            StashOutcome::Stashed => {
                self.error.clear();
                self.notice = "已暂存当前输入。".into();
            }
            StashOutcome::Empty => (),
            StashOutcome::Full => {
                self.error = "暂存箱已满（每处最多 8 条），请先删除或清空。".into()
            }
        }
        outcome
    }

    pub(crate) fn restore_stash_entry(&mut self, key: &str, id: u64, agent: &str) -> bool {
        let Some(entry) = self.composer.peek_stash(key, id) else {
            return false;
        };
        if key == NEW_SESSION
            && let Some(target) = &entry.target
            && !self.valid_stash_target(target)
        {
            self.error = "暂存时选择的项目或 Agent 已不可用，未恢复该暂存内容。".into();
            return false;
        }
        let (incoming, swapped, filtered) = if key == NEW_SESSION {
            let current_target = self.stash_target();
            let Some((incoming, swapped)) =
                self.composer
                    .restore_stash(key, id, &mut self.draft, agent, Some(current_target))
            else {
                return false;
            };
            (incoming, swapped, false)
        } else {
            let Some((incoming, swapped)) =
                self.composer
                    .restore_stash(key, id, &mut self.draft, agent, None)
            else {
                return false;
            };
            let actual = self.stash_session_target(key, agent);
            let (incoming, filtered) = filter_restored_stash(incoming, &actual);
            (incoming, swapped, filtered)
        };
        let restored_agent = if key == NEW_SESSION {
            if let Some(target) = &incoming.target {
                self.agent.clone_from(&target.agent);
                self.new_project.clone_from(&target.project);
                self.sync_draft_memory();
                target.agent.clone()
            } else {
                agent.to_owned()
            }
        } else {
            agent.to_owned()
        };
        self.composer
            .install_entry(key, &mut self.draft, &restored_agent, incoming);
        self.error.clear();
        let mut notice = if swapped {
            "已与暂存内容交换。".to_owned()
        } else {
            "已恢复暂存内容。".to_owned()
        };
        if filtered {
            notice.push_str(
                "已忽略暂存时的旧项目或 Agent 配置，并按当前会话过滤不兼容的记忆与模型设置。",
            );
        }
        self.notice = notice;
        true
    }

    pub(crate) fn delete_stash_entry(&mut self, key: &str, id: u64) -> bool {
        let removed = self.composer.delete_stash(key, id);
        if removed {
            self.error.clear();
            self.notice = "已删除暂存内容。".into();
        }
        removed
    }

    pub(crate) fn clear_stash_entries(&mut self, key: &str) -> bool {
        let cleared = self.composer.clear_stash(key);
        if cleared {
            self.error.clear();
            self.notice = "已清空暂存箱，可撤销一次。".into();
        }
        cleared
    }

    pub(crate) fn undo_clear_stash_entries(&mut self, key: &str) -> bool {
        let undone = self.composer.undo_clear_stash(key);
        if undone {
            self.error.clear();
            self.notice = "已撤销清空。".into();
        }
        undone
    }

    pub(crate) fn stash_menu(&mut self, ui: &mut Ui<'_>, key: &str, agent: &str) {
        let count = self.composer.stash_count(key);
        let current_empty = self.draft.trim().is_empty()
            && !self.composer.has_context(key)
            && self.composer.models.selected(key) == TurnOptions::default();
        let unavailable = self.stash_unavailable(key, agent);
        let can_undo = self.composer.stash_can_undo(key);
        let has_stash = self.composer.has_stash(key);
        let rows = self.composer.stash_rows(key);
        let full = count >= STASH_LIMIT;
        let button = ui
            .button("暂存")
            .icon(I::Archive)
            .small()
            .ghost()
            .icon_only();
        let button = if unavailable {
            button.disabled(true).tooltip(
                "当前项目没有可用 Agent，无法暂存新会话输入。请先配置 Agent 或选择其他项目。",
            )
        } else {
            button.tooltip("提示词暂存箱")
        };
        let trigger = button.response();
        let mut action = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(320)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.menu_label(format!("暂存箱 · {count}/{STASH_LIMIT}"));
                ui.text(if current_empty {
                    "当前输入为空，选择一项可恢复。"
                } else {
                    "暂存当前输入；选择一项会与当前输入交换。"
                })
                .text_sm()
                .muted()
                .w_fill();
                let stash = ui.menu_item("暂存当前输入").icon(I::Archive);
                let stash = if current_empty || full || unavailable {
                    stash.disabled(true)
                } else {
                    stash
                };
                if stash.clicked() && !current_empty && !full && !unavailable {
                    action = Some(StashAction::Stash);
                }
                if full {
                    ui.text("每处最多暂存 8 条，请先删除或清空。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                if can_undo && ui.menu_item("撤销清空").icon(I::Undo).clicked() {
                    action = Some(StashAction::Undo);
                }
                if !has_stash {
                    ui.text("暂无暂存内容").text_sm().muted().w_fill();
                } else {
                    ui.menu_separator();
                    ui.scroll().w_fill().max_h(260).children(|ui| {
                        for (id, title, meta) in rows {
                            ui.key(id, |ui| {
                                ui.row().w_fill().items_center().gap(6).children(|ui| {
                                    let verb = if current_empty { "恢复" } else { "交换" };
                                    if ui.button(verb).small().outline().tooltip(&title).clicked() {
                                        action = Some(StashAction::Restore(id));
                                    }
                                    ui.column().w_fill().gap(1).children(|ui| {
                                        ui.text(&title).text_sm().w_fill().truncate();
                                        ui.text(&meta).muted().text_size(11).w_fill().truncate();
                                    });
                                    if icon(ui, "删除暂存", I::Trash) {
                                        action = Some(StashAction::Delete(id));
                                    }
                                });
                            });
                        }
                    });
                    ui.menu_separator();
                    if ui.menu_item("清空暂存").icon(I::Trash).danger().clicked() {
                        action = Some(StashAction::Clear);
                    }
                }
                if action.is_some() {
                    ui.close_popover();
                }
            });
        if let Some(action) = action {
            match action {
                StashAction::Stash => {
                    self.stash_current_prompt(key, agent);
                }
                StashAction::Restore(id) => {
                    self.restore_stash_entry(key, id, agent);
                }
                StashAction::Delete(id) => {
                    self.delete_stash_entry(key, id);
                }
                StashAction::Clear => {
                    self.clear_stash_entries(key);
                }
                StashAction::Undo => {
                    self.undo_clear_stash_entries(key);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Memory, MemoryRef, MemoryScope, Task};

    fn note(id: &str, scope: MemoryScope) -> Memory {
        Memory {
            scope,
            id: id.into(),
            revision: 1,
            title: format!("Note {id}"),
            text: "text".into(),
            deleted: false,
            updated: 1,
        }
    }

    fn task(id: &str, session: &str, prompt: &str, memories: Vec<MemoryRef>) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: Vec::new(),
            questions: Vec::new(),
            progress: Default::default(),
            session: session.into(),
            prompt: prompt.into(),
            output: String::new(),
            state: "completed".into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: Vec::new(),
            memories,
        }
    }

    #[test]
    fn stash_restore_swap_limit_delete_and_undo_clear() {
        let mut composer = Composer::default();
        let file = validate(vec![
            aster_context::prepare("notes.txt".into(), b"notes").unwrap(),
        ])
        .unwrap();
        composer.stage("s", file).unwrap();
        let first = note("first", MemoryScope::Session);
        composer
            .drafts
            .get_mut("s")
            .unwrap()
            .notes
            .push(first.clone());
        composer
            .models
            .choose("s", "cli", Some("model-a".into()), Some("high".into()));
        let mut text = "alpha".into();
        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Stashed
        );
        assert!(text.is_empty());
        assert!(!composer.has_context("s"));
        assert_eq!(composer.stash_count("s"), 1);
        assert_eq!(composer.models.selected("s"), TurnOptions::default());
        let id = composer.stashes["s"].entries[0].id;

        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Empty
        );
        assert_eq!(composer.stash_count("s"), 1);
        assert_eq!(composer.models.selected("s"), TurnOptions::default());

        assert_eq!(
            composer.restore_plain("s", id, &mut text, "cli"),
            Some(false)
        );
        assert_eq!(text, "alpha");
        assert!(composer.has_context("s"));
        assert_eq!(composer.drafts["s"].files.len(), 1);
        assert_eq!(composer.drafts["s"].notes, vec![first.clone()]);
        assert_eq!(
            composer.models.selected("s"),
            TurnOptions {
                model: Some("model-a".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            }
        );
        assert_eq!(composer.stash_count("s"), 0);

        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Stashed
        );
        text = "beta".into();
        composer.drafts.insert(
            "s".into(),
            Basket {
                files: Vec::new(),
                notes: vec![note("beta", MemoryScope::Session)],
            },
        );
        composer
            .models
            .choose("s", "cli", Some("model-b".into()), Some("low".into()));
        let stash_id = composer.stashes["s"].entries[0].id;
        assert_eq!(
            composer.restore_plain("s", stash_id, &mut text, "cli"),
            Some(true)
        );
        assert_eq!(text, "alpha");
        assert_eq!(composer.drafts["s"].notes, vec![first.clone()]);
        assert_eq!(
            composer.models.selected("s"),
            TurnOptions {
                model: Some("model-a".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            }
        );
        let swapped = composer.peek_stash("s", stash_id).unwrap();
        assert_eq!(swapped.text, "beta");
        assert_eq!(
            swapped.basket.notes,
            vec![note("beta", MemoryScope::Session)]
        );
        assert_eq!(
            swapped.options,
            TurnOptions {
                model: Some("model-b".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: None,
            }
        );
        assert!(swapped.target.is_none());

        assert!(composer.delete_stash("s", stash_id));
        assert!(!composer.delete_stash("s", stash_id));
        assert_eq!(composer.stash_count("s"), 0);

        for i in 0..STASH_LIMIT {
            text = format!("item-{i}");
            assert_eq!(
                composer.stash_current("s", &mut text, "cli", None),
                StashOutcome::Stashed
            );
        }
        assert_eq!(composer.stash_count("s"), STASH_LIMIT);
        text = "overflow".into();
        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Full
        );
        assert_eq!(text, "overflow");
        assert_eq!(composer.stash_count("s"), STASH_LIMIT);
        assert!(composer.clear_stash("s"));
        assert_eq!(composer.stash_count("s"), 0);
        assert_eq!(text, "overflow");
        assert!(!composer.clear_stash("s"));
        assert!(composer.undo_clear_stash("s"));
        assert_eq!(composer.stash_count("s"), STASH_LIMIT);
        assert!(!composer.undo_clear_stash("s"));

        assert!(composer.clear_stash("s"));
        let mut empty = String::new();
        composer
            .models
            .choose("s", "cli", Some("solo".into()), None);
        assert_eq!(
            composer.stash_current("s", &mut empty, "cli", None),
            StashOutcome::Stashed
        );
        assert_eq!(composer.models.selected("s"), TurnOptions::default());
        assert_eq!(composer.stash_count("s"), 1);
    }

    #[test]
    fn stash_is_isolated_by_scope_and_moves_with_new_draft() {
        let mut composer = Composer::default();
        let target = StashTarget {
            agent: "cli".into(),
            project: "north".into(),
        };
        let mut draft = "new draft".into();
        composer.models.choose(
            NEW_SESSION,
            "cli",
            Some("new-model".into()),
            Some("high".into()),
        );
        assert_eq!(
            composer.stash_current(NEW_SESSION, &mut draft, "cli", Some(target.clone())),
            StashOutcome::Stashed
        );
        let mut one = "one".into();
        assert_eq!(
            composer.stash_current("one", &mut one, "cli", None),
            StashOutcome::Stashed
        );
        let mut two = "two".into();
        assert_eq!(
            composer.stash_current("two", &mut two, "cli", None),
            StashOutcome::Stashed
        );
        assert_eq!(composer.stash_count(NEW_SESSION), 1);
        assert_eq!(composer.stash_count("one"), 1);
        assert_eq!(composer.stash_count("two"), 1);
        assert_eq!(
            composer
                .peek_stash(NEW_SESSION, composer.stash_ids(NEW_SESSION)[0])
                .unwrap()
                .target,
            Some(target)
        );
        assert_eq!(
            composer
                .peek_stash("one", composer.stash_ids("one")[0])
                .unwrap()
                .text,
            "one"
        );
        assert_eq!(
            composer
                .peek_stash("two", composer.stash_ids("two")[0])
                .unwrap()
                .text,
            "two"
        );

        composer.move_new_draft("created");
        assert_eq!(composer.stash_count(NEW_SESSION), 0);
        assert_eq!(composer.stash_count("created"), 1);
        let moved_id = composer.stash_ids("created")[0];
        assert_eq!(
            composer.restore_plain("created", moved_id, &mut draft, "cli"),
            Some(false)
        );
        assert_eq!(draft, "new draft");
        assert_eq!(
            composer.models.selected("created"),
            TurnOptions {
                model: Some("new-model".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            }
        );
        assert_eq!(composer.stash_count("one"), 1);
        assert_eq!(composer.stash_count("two"), 1);
    }

    #[test]
    fn late_receipts_do_not_clear_restored_prompt_and_context() {
        let mut composer = Composer::default();
        let kept = note("kept", MemoryScope::Session);
        composer.drafts.insert(
            "s".into(),
            Basket {
                files: Vec::new(),
                notes: vec![kept.clone()],
            },
        );
        let mut text = "same".into();
        let Call::Compose { id: sent_id, .. } = composer.submission("s".into(), "same", None)
        else {
            panic!("expected compose");
        };
        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Stashed
        );
        let stash_id = composer.stash_ids("s")[0];
        assert_eq!(
            composer.restore_plain("s", stash_id, &mut text, "cli"),
            Some(false)
        );
        assert_eq!(text, "same");
        assert!(composer.has_context("s"));
        let late = task(&sent_id, "s", "same", vec![kept.reference()]);
        assert!(!composer.sent(&late));
        assert!(composer.has_context("s"));
        assert_eq!(text, "same");
        let Call::Compose { id: next_id, .. } = composer.submission(
            "s".into(),
            "same",
            Some(&Call::Compose {
                session: "s".into(),
                id: sent_id.clone(),
                prompt: "same".into(),
                files: Vec::new(),
                memories: vec![kept.reference()],
            }),
        ) else {
            panic!("expected compose");
        };
        assert_eq!(next_id, sent_id);

        let mut fresh = Composer::default();
        fresh.drafts.insert(
            "s".into(),
            Basket {
                files: Vec::new(),
                notes: vec![kept.clone()],
            },
        );
        let Call::Compose { id: fresh_id, .. } = fresh.submission("s".into(), "same", None) else {
            panic!("expected compose");
        };
        let sent = task(&fresh_id, "s", "same", vec![kept.reference()]);
        assert!(fresh.sent(&sent));
        assert!(!fresh.has_context("s"));
    }

    #[test]
    fn model_only_stash_swaps_without_losing_current_model() {
        let mut composer = Composer::default();
        composer
            .models
            .choose("s", "cli", Some("saved-model".into()), Some("high".into()));
        let mut empty = String::new();
        assert_eq!(
            composer.stash_current("s", &mut empty, "cli", None),
            StashOutcome::Stashed
        );
        assert_eq!(composer.models.selected("s"), TurnOptions::default());
        let stash_id = composer.stash_ids("s")[0];
        composer
            .models
            .choose("s", "cli", Some("current-model".into()), Some("low".into()));
        assert_eq!(
            composer.restore_plain("s", stash_id, &mut empty, "cli"),
            Some(true)
        );
        assert_eq!(
            composer.models.selected("s"),
            TurnOptions {
                model: Some("saved-model".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            }
        );
        let swapped = composer.peek_stash("s", stash_id).unwrap();
        assert_eq!(
            swapped.options,
            TurnOptions {
                model: Some("current-model".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: None,
            }
        );
        assert_eq!(composer.stash_count("s"), 1);
        assert!(empty.is_empty());
    }

    fn desktop() -> Desktop {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into(), "other".into()];
        app
    }

    fn session(id: &str, agent: &str, project: Option<&str>) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: agent.into(),
            archived: false,
            project: project.map(str::to_owned),
            worktree: None,
        }
    }

    #[test]
    fn migrated_new_session_stash_filters_old_target_against_actual_session() {
        let host = note("host", MemoryScope::Host);
        let project = note("north", MemoryScope::Project);
        let other = note("other", MemoryScope::Project);
        let mut app = desktop();
        app.view.projects = vec![
            Project {
                id: "north".into(),
                title: "North".into(),
                agents: vec!["cli".into(), "other".into()],
            },
            Project {
                id: "south".into(),
                title: "South".into(),
                agents: vec!["cli".into(), "other".into()],
            },
        ];
        app.composer
            .drafts
            .entry(NEW_SESSION.into())
            .or_default()
            .notes = vec![host.clone(), project.clone()];
        app.composer.models.choose(
            NEW_SESSION,
            "cli",
            Some("model-a".into()),
            Some("high".into()),
        );
        app.draft = "saved".into();
        app.agent = "cli".into();
        app.new_project = "north".into();
        assert_eq!(
            app.stash_current_prompt(NEW_SESSION, "cli"),
            StashOutcome::Stashed
        );
        app.composer.move_new_draft("real");
        app.view.active = Some(session("real", "other", Some("north")));
        let id = app.composer.stash_ids("real")[0];
        assert!(app.restore_stash_entry("real", id, "other"));
        assert_eq!(app.draft, "saved");
        assert_eq!(
            app.composer.drafts["real"].notes,
            vec![host.clone(), project.clone()]
        );
        assert_eq!(app.composer.models.selected("real"), TurnOptions::default());
        assert!(app.notice.contains("旧项目") && app.notice.contains("Agent"));
        assert_eq!(app.agent, "cli");
        assert_eq!(app.new_project, "north");
        assert_eq!(app.composer.stash_count("real"), 0);

        let mut app = desktop();
        app.composer
            .drafts
            .entry(NEW_SESSION.into())
            .or_default()
            .notes = vec![host.clone(), project.clone()];
        app.composer.models.choose(
            NEW_SESSION,
            "cli",
            Some("model-a".into()),
            Some("high".into()),
        );
        app.draft = "default dir".into();
        app.agent = "cli".into();
        app.new_project.clear();
        assert_eq!(
            app.stash_current_prompt(NEW_SESSION, "cli"),
            StashOutcome::Stashed
        );
        app.composer.move_new_draft("real");
        app.view.active = Some(session("real", "other", None));
        let id = app.composer.stash_ids("real")[0];
        assert!(app.restore_stash_entry("real", id, "other"));
        assert_eq!(app.composer.drafts["real"].notes, vec![host.clone()]);
        assert_eq!(app.composer.models.selected("real"), TurnOptions::default());
        assert!(app.notice.contains("旧项目"));

        let mut app = desktop();
        app.composer
            .drafts
            .entry(NEW_SESSION.into())
            .or_default()
            .notes = vec![host.clone(), project.clone()];
        app.composer.models.choose(
            NEW_SESSION,
            "cli",
            Some("model-a".into()),
            Some("high".into()),
        );
        app.draft = "same default dir".into();
        app.agent = "cli".into();
        app.new_project.clear();
        assert_eq!(
            app.stash_current_prompt(NEW_SESSION, "cli"),
            StashOutcome::Stashed
        );
        app.composer.move_new_draft("real");
        app.view.active = Some(session("real", "cli", None));
        let id = app.composer.stash_ids("real")[0];
        assert!(app.restore_stash_entry("real", id, "cli"));
        assert_eq!(
            app.composer.drafts["real"].notes,
            vec![host.clone(), project.clone()]
        );
        assert_eq!(
            app.composer.models.selected("real"),
            TurnOptions {
                model: Some("model-a".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            }
        );
        assert_eq!(app.notice, "已恢复暂存内容。");

        let mut app = desktop();
        app.view.projects = vec![
            Project {
                id: "north".into(),
                title: "North".into(),
                agents: vec!["cli".into(), "other".into()],
            },
            Project {
                id: "south".into(),
                title: "South".into(),
                agents: vec!["cli".into(), "other".into()],
            },
        ];
        app.composer
            .drafts
            .entry(NEW_SESSION.into())
            .or_default()
            .notes = vec![host.clone(), project.clone(), other];
        app.draft = "wrong project".into();
        app.agent = "cli".into();
        app.new_project = "north".into();
        assert_eq!(
            app.stash_current_prompt(NEW_SESSION, "cli"),
            StashOutcome::Stashed
        );
        app.composer.move_new_draft("real");
        app.view.active = Some(session("real", "cli", Some("south")));
        let id = app.composer.stash_ids("real")[0];
        assert!(app.restore_stash_entry("real", id, "cli"));
        assert_eq!(app.composer.drafts["real"].notes, vec![host]);
        assert!(app.notice.contains("旧项目"));
    }

    #[test]
    fn pending_submission_retry_reuses_id_after_stash_generation_and_checks_context() {
        let mut composer = Composer::default();
        let kept = note("kept", MemoryScope::Host);
        composer
            .drafts
            .entry("s".into())
            .or_default()
            .notes
            .push(kept.clone());
        composer
            .models
            .choose("s", "cli", Some("model".into()), Some("high".into()));
        let mut text = "same".into();
        let Call::SubmitWithOptions { id: first_id, .. } =
            composer.submission("s".into(), "same", None)
        else {
            panic!("expected options");
        };
        assert_eq!(
            composer.stash_current("s", &mut text, "cli", None),
            StashOutcome::Stashed
        );
        let stash_id = composer.stash_ids("s")[0];
        assert_eq!(
            composer.restore_plain("s", stash_id, &mut text, "cli"),
            Some(false)
        );
        let pending = Call::SubmitWithOptions {
            session: "s".into(),
            id: first_id.clone(),
            prompt: "same".into(),
            files: Vec::new(),
            memories: vec![kept.reference()],
            options: TurnOptions {
                model: Some("model".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            },
        };
        let retry = composer.submission("s".into(), "same", Some(&pending));
        assert!(matches!(&retry, Call::SubmitWithOptions { id, .. } if id == &first_id));
        composer.drafts.get_mut("s").unwrap().notes.clear();
        let changed = composer.submission("s".into(), "same", Some(&retry));
        assert!(matches!(&changed, Call::SubmitWithOptions { id, .. } if id != &first_id));
        composer
            .models
            .choose("s", "cli", Some("other".into()), None);
        let changed_options = composer.submission("s".into(), "same", Some(&changed));
        assert!(
            matches!(&changed_options, Call::SubmitWithOptions { id, .. } if id != call_id(&changed).unwrap())
        );

        let mut plain = Composer::default();
        let first = plain.submission("s".into(), "hello", None);
        let mut text = "hello".into();
        assert_eq!(
            plain.stash_current("s", &mut text, "cli", None),
            StashOutcome::Stashed
        );
        let id = plain.stash_ids("s")[0];
        assert_eq!(plain.restore_plain("s", id, &mut text, "cli"), Some(false));
        let retry = plain.submission("s".into(), "hello", Some(&first));
        assert_eq!(call_id(&first), call_id(&retry));
    }

    #[test]
    fn successful_local_stash_operations_clear_previous_error() {
        let mut app = desktop();
        app.view.active = Some(session("s", "cli", None));
        app.draft = "alpha".into();
        app.error = "old error".into();
        assert_eq!(app.stash_current_prompt("s", "cli"), StashOutcome::Stashed);
        assert!(app.error.is_empty());
        let id = app.composer.stash_ids("s")[0];
        app.error = "old error".into();
        assert!(app.restore_stash_entry("s", id, "cli"));
        assert!(app.error.is_empty());

        app.draft = "beta".into();
        assert_eq!(app.stash_current_prompt("s", "cli"), StashOutcome::Stashed);
        let id = app.composer.stash_ids("s")[0];
        app.error = "old error".into();
        assert!(app.delete_stash_entry("s", id));
        assert!(app.error.is_empty());

        app.draft = "gamma".into();
        assert_eq!(app.stash_current_prompt("s", "cli"), StashOutcome::Stashed);
        app.error = "old error".into();
        assert!(app.clear_stash_entries("s"));
        assert!(app.error.is_empty());
        app.error = "old error".into();
        assert!(app.undo_clear_stash_entries("s"));
        assert!(app.error.is_empty());
    }

    #[test]
    fn new_session_without_agent_disables_stash() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, _receiver) = mpsc::channel(4);
        app.actions = actions;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.view.projects = vec![Project {
            id: "empty".into(),
            title: "Empty".into(),
            agents: vec![],
        }];
        app.new_project = "empty".into();
        app.agent.clear();
        app.draft = "saved".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        let button = window.get(TestRole::Button, "暂存");
        assert!(button.node.is_disabled());
        assert!(
            button
                .node
                .description()
                .is_some_and(|text| text.contains("没有可用 Agent"))
        );
        assert_eq!(
            window.app.stash_current_prompt(NEW_SESSION, ""),
            StashOutcome::Empty
        );
        window.click(TestRole::Button, "暂存");
        window.shortcut(pages::shortcuts::default_shortcut(
            pages::shortcuts::Action::StashPrompt,
        ));
        window.frame();
        assert_eq!(window.app.composer.stash_count(NEW_SESSION), 0);
        assert_eq!(window.app.draft, "saved");
        assert!(window.app.notice.is_empty());
    }

    #[test]
    fn pure_text_new_session_swap_closes_popover() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, _receiver) = mpsc::channel(8);
        app.actions = actions;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.view.projects = vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        }];
        app.new_project = "north".into();
        app.agent = "cli".into();
        app.draft = "alpha".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.click(TestRole::Button, "暂存");
        window.click(TestRole::MenuItem, "暂存当前输入");
        window.frame();
        assert_eq!(window.app.composer.stash_count(NEW_SESSION), 1);
        assert!(window.app.draft.is_empty());
        assert!(window.find(TestRole::MenuItem, "暂存当前输入").is_none());

        window.app.draft = "beta".into();
        window.frame();
        window.click(TestRole::Button, "暂存");
        window.click(TestRole::Button, "交换");
        window.frame();
        assert_eq!(window.app.draft, "alpha");
        assert_eq!(window.app.composer.stash_count(NEW_SESSION), 1);
        assert!(window.find(TestRole::Button, "交换").is_none());
        assert!(window.find(TestRole::MenuItem, "清空暂存").is_none());

        window.click(TestRole::Button, "暂存");
        assert!(window.find(TestRole::Label, "beta").is_some());
    }
}
