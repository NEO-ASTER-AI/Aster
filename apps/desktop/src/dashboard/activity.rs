mod keyboard;

use super::*;
use crate::design::attention;
use crate::{inbox, question_form};
use aster_protocol::{Answers, QuestionAction};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const SNOOZE_PRESETS: [(i64, &str); 4] = [
    (3600, "1 小时"),
    (14400, "4 小时"),
    (86400, "1 天"),
    (604800, "1 周"),
];

/// Sentinel project filter matching notices whose session belongs to no project.
pub(super) const NO_PROJECT: &str = "\0none";

/// Units the custom "later" dialog counts in; the accepted range stays 1..=720 hours.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum LaterUnit {
    #[default]
    Hours,
    Days,
}

impl LaterUnit {
    pub(super) const ALL: [(LaterUnit, &'static str); 2] =
        [(LaterUnit::Hours, "小时"), (LaterUnit::Days, "天")];

    fn seconds(self) -> i64 {
        match self {
            Self::Hours => 3_600,
            Self::Days => 86_400,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hours => "小时",
            Self::Days => "天",
        }
    }

    /// The range hint under the amount input, in the unit currently chosen.
    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Hours => "请输入 1 到 720 之间的小时数。",
            Self::Days => "请输入 1 到 30 之间的天数。",
        }
    }
}

/// Custom "later" dialog state for one notice, stored on the board.
/// `hours` keeps the typed amount; `unit` says what that amount is counted in.
#[derive(Clone)]
pub(super) struct LaterCustom {
    pub(super) seq: i64,
    pub(super) hours: String,
    pub(super) unit: LaterUnit,
    pub(super) error: String,
}

impl LaterCustom {
    pub(super) fn new(seq: i64) -> Self {
        Self {
            seq,
            hours: String::new(),
            unit: LaterUnit::Hours,
            error: String::new(),
        }
    }

    /// Returns the absolute snooze deadline, or a user-facing validation error.
    pub(super) fn validate(&self, server_now: i64) -> Result<i64, String> {
        let amount = self.amount()?;
        let seconds = amount
            .checked_mul(self.unit.seconds())
            .ok_or_else(|| self.range_error(amount))?;
        if !(1..=720).contains(&(seconds / 3_600)) {
            return Err(self.range_error(amount));
        }
        if server_now <= 0 {
            return Err("服务器时间尚未就绪，请稍后重试。".into());
        }
        Ok(server_now.saturating_add(seconds))
    }

    /// What the dialog echoes while typing: the final deadline, or why there is none yet.
    pub(super) fn preview(&self, server_now: i64) -> Result<String, String> {
        self.validate(server_now)
            .map(|until| until_text(until, server_now))
    }

    fn amount(&self) -> Result<i64, String> {
        let typed = self.hours.trim();
        if typed.is_empty() {
            return Err("请先填写数值。".into());
        }
        typed
            .parse()
            .map_err(|_| format!("「{typed}」不是整数，请填写数字。"))
    }

    fn range_error(&self, amount: i64) -> String {
        if amount < 1 {
            format!("数值至少为 1 {}。", self.unit.label())
        } else {
            format!("{amount} {} 超过 720 小时上限。", self.unit.label())
        }
    }
}

pub(super) fn until_text(until: i64, now: i64) -> String {
    if now <= 0 {
        return format!("时间戳 {until}");
    }
    let left = until.saturating_sub(now);
    if left <= 0 {
        "即将到期".into()
    } else if left < 60 {
        "不到 1 分钟".into()
    } else if left < 3600 {
        format!("{} 分钟后", left / 60)
    } else if left < 86400 {
        format!("{} 小时后", left / 3600)
    } else {
        format!("{} 天后", left / 86400)
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    #[default]
    All,
    Unread,
    Reviews,
    Issues,
}

const FILTERS: [(Filter, &str); 4] = [
    (Filter::All, "全部"),
    (Filter::Unread, "未读"),
    (Filter::Reviews, "审批与提问"),
    (Filter::Issues, "异常"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Group {
    Waiting,
    New,
    Seen,
}

impl Group {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Waiting => "等待处理",
            Self::New => "新通知",
            Self::Seen => "已读",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Task,
    Request,
    Problem,
    Work,
    Comment,
}

fn category(kind: &str) -> (&'static str, I, Category) {
    use Category::*;
    match kind {
        "PermissionRequested" => ("请求审批", I::Shield, Request),
        "TaskCompleted" => ("任务完成", I::Check, Task),
        "FileWriteCompleted" => ("文件已更新", I::File, Task),
        "TaskInterrupted" => ("任务中断", I::Stop, Problem),
        "TaskFailed" => ("执行失败", I::Alert, Problem),
        "FileWriteFailed" => ("文件写入失败", I::FileDiff, Problem),
        "AgentQuestion" => ("Agent 提问", I::Help, Request),
        "WorkflowQuestion" => ("等待回答", I::Help, Request),
        "WorkflowCompleted" => ("工作流完成", I::Layers, Task),
        "WorkflowFailed" => ("工作流失败", I::Layers, Problem),
        "ArtifactCommented" => ("产物有新评论", I::MessageSquare, Comment),
        _ => ("会话动态", I::Bell, Work),
    }
}

pub(super) enum OpenTarget {
    Session,
    Run(String),
    Artifact(String, Option<u32>),
}

impl OpenTarget {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Session => "打开对应会话",
            Self::Run(_) => "打开运行",
            Self::Artifact(..) => "打开产物",
        }
    }
}

pub(super) fn open_target(n: &Notice) -> OpenTarget {
    let Some(reference) = &n.reference else {
        return OpenTarget::Session;
    };
    if n.kind == "ArtifactCommented" {
        OpenTarget::Artifact(reference.clone(), n.version)
    } else if n.kind.starts_with("Workflow") {
        OpenTarget::Run(reference.clone())
    } else {
        OpenTarget::Session
    }
}

impl Filter {
    fn matches(self, n: &Notice, seen: bool) -> bool {
        match self {
            Self::All => true,
            Self::Unread => !seen,
            Self::Reviews => category(&n.kind).2 == Category::Request,
            Self::Issues => category(&n.kind).2 == Category::Problem,
        }
    }
}

pub(super) fn group_of(n: &Notice, seen: bool) -> Group {
    if n.waiting {
        Group::Waiting
    } else if seen {
        Group::Seen
    } else {
        Group::New
    }
}

pub(super) struct Section<'a> {
    pub(super) group: Group,
    pub(super) items: Vec<&'a Notice>,
}

/// Pure inbox projection: Waiting wins over seen state, then New, then Seen.
#[cfg(test)]
pub(super) fn organize<'a>(
    notices: &'a [Notice],
    filter: Filter,
    pending: &BTreeMap<i64, bool>,
) -> Vec<Section<'a>> {
    organize_iter(notices.iter(), filter, pending)
}

fn organize_iter<'a>(
    notices: impl IntoIterator<Item = &'a Notice>,
    filter: Filter,
    pending: &BTreeMap<i64, bool>,
) -> Vec<Section<'a>> {
    let mut waiting = Vec::new();
    let mut new = Vec::new();
    let mut seen = Vec::new();
    for n in notices {
        let shown = pending.get(&n.seq).copied().unwrap_or(n.seen);
        if !filter.matches(n, shown) {
            continue;
        }
        match group_of(n, shown) {
            Group::Waiting => waiting.push(n),
            Group::New => new.push(n),
            Group::Seen => seen.push(n),
        }
    }
    [
        (Group::Waiting, waiting),
        (Group::New, new),
        (Group::Seen, seen),
    ]
    .into_iter()
    .filter(|(_, items)| !items.is_empty())
    .map(|(group, items)| Section { group, items })
    .collect()
}

pub(super) fn find_notice(view: &View, seq: i64) -> Option<&Notice> {
    view.notices
        .iter()
        .find(|notice| notice.seq == seq)
        .or_else(|| {
            view.later
                .then(|| view.snoozed.iter().find(|notice| notice.seq == seq))
                .flatten()
        })
}

fn session_project<'a>(view: &'a View, session: &str) -> Option<Option<&'a str>> {
    view.sessions
        .iter()
        .chain(view.cards.iter().map(|card| &card.session))
        .find(|candidate| candidate.id == session)
        .map(|candidate| candidate.project.as_deref())
}

pub(super) fn project_matches(filter: &str, project: Option<&str>) -> bool {
    if filter.is_empty() {
        true
    } else if filter == NO_PROJECT {
        project.is_none()
    } else {
        project == Some(filter)
    }
}

fn filter_by_project<'a>(
    view: &'a View,
    notices: Vec<&'a Notice>,
    project: &str,
) -> Vec<&'a Notice> {
    if project.is_empty() {
        return notices;
    }
    notices
        .into_iter()
        .filter(|notice| {
            session_project(view, &notice.session)
                .is_some_and(|session_project| project_matches(project, session_project))
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct Undo {
    pub(super) seq: i64,
    pub(super) previous: bool,
    selected: Option<i64>,
    detail: bool,
}

#[derive(Clone, Copy)]
pub(super) struct LaterUndo {
    pub(super) seq: i64,
    pub(super) previous: Option<i64>,
    pub(super) deadline: i64,
    selected: Option<i64>,
    detail: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteKind {
    Read,
    Later,
}

#[derive(Clone)]
pub(super) enum LoadState {
    Loading,
    Ready(Box<Detail>),
    Failed(String),
}

#[derive(Clone)]
pub(super) enum Detail {
    AgentQuestion(inbox::AgentQuestionView),
    WorkflowQuestion(inbox::WorkflowQuestionView),
    Permission(inbox::PermissionView),
}

#[derive(Clone)]
pub(super) struct Submitted {
    seq: i64,
    epoch: u64,
    order: Vec<i64>,
    later: bool,
    pending_queue: bool,
}

#[derive(Clone)]
struct Checkpoint {
    selected: Option<i64>,
    detail: bool,
    pending: BTreeMap<i64, bool>,
    undo: Option<Undo>,
    writes: usize,
    later_pending: BTreeMap<i64, Option<i64>>,
    later_undo: Option<LaterUndo>,
    later_writes: usize,
    ack_order: VecDeque<WriteKind>,
    order: Vec<i64>,
    later_order: Vec<i64>,
    loading: BTreeMap<i64, u64>,
    loaded: BTreeMap<i64, LoadState>,
    submitting: Option<Submitted>,
    handling_errors: BTreeMap<i64, String>,
    keyboard_order: Option<Vec<i64>>,
}

#[derive(Default)]
pub(super) struct Followup {
    pub(super) call: Option<Call>,
    pub(super) next: Option<i64>,
    pub(super) reload: Option<i64>,
}

type WorkflowDrafts = BTreeMap<(String, Option<i64>), String>;

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) filter: Filter,
    pub(super) selected: Option<i64>,
    pub(super) detail: bool,
    pub(super) pending: BTreeMap<i64, bool>,
    pub(super) undo: Option<Undo>,
    pub(super) writes: usize,
    pub(super) later_pending: BTreeMap<i64, Option<i64>>,
    pub(super) later_undo: Option<LaterUndo>,
    pub(super) later_writes: usize,
    ack_order: VecDeque<WriteKind>,
    role: Option<Role>,
    online: Option<bool>,
    signature: Option<u64>,
    order: Vec<i64>,
    later_order: Vec<i64>,
    epoch: u64,
    pub(super) loading: BTreeMap<i64, u64>,
    pub(super) loaded: BTreeMap<i64, LoadState>,
    pub(super) submitting: Option<Submitted>,
    pub(super) question_drafts: BTreeMap<i64, question_form::Draft>,
    pub(super) workflow_drafts: BTreeMap<i64, WorkflowDrafts>,
    pub(super) handling_errors: BTreeMap<i64, String>,
    keyboard_order: Option<Vec<i64>>,
    technical_open: Option<i64>,
    auto_load_selected: Option<i64>,
    keyboard: keyboard::Keyboard,
    // A successful write can arrive before its authoritative snapshot. Keep the
    // old notice from re-entering the queue or offering another decision.
    completed: BTreeSet<i64>,
}

fn signature(view: &View) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    view.cursor.hash(&mut hash);
    view.version.hash(&mut hash);
    view.role.name().hash(&mut hash);
    view.later.hash(&mut hash);
    view.notices.len().hash(&mut hash);
    for n in &view.notices {
        n.seq.hash(&mut hash);
        n.session.hash(&mut hash);
        n.title.hash(&mut hash);
        n.kind.hash(&mut hash);
        n.created.hash(&mut hash);
        n.seen.hash(&mut hash);
        n.waiting.hash(&mut hash);
        n.reference.hash(&mut hash);
        n.version.hash(&mut hash);
        n.snooze_until.hash(&mut hash);
    }
    view.snoozed.len().hash(&mut hash);
    for n in &view.snoozed {
        n.seq.hash(&mut hash);
        n.session.hash(&mut hash);
        n.title.hash(&mut hash);
        n.kind.hash(&mut hash);
        n.created.hash(&mut hash);
        n.seen.hash(&mut hash);
        n.waiting.hash(&mut hash);
        n.reference.hash(&mut hash);
        n.version.hash(&mut hash);
        n.snooze_until.hash(&mut hash);
    }
    hash.finish()
}

fn adjacent(order: &[i64], seq: i64) -> Option<i64> {
    let index = order.iter().position(|candidate| *candidate == seq)?;
    order
        .get(index + 1)
        .or_else(|| {
            index
                .checked_sub(1)
                .and_then(|previous| order.get(previous))
        })
        .copied()
}

fn fallback(order: &[i64], removed: i64, available: &BTreeSet<i64>) -> Option<i64> {
    if let Some(index) = order.iter().position(|candidate| *candidate == removed) {
        if let Some(next) = order[index + 1..]
            .iter()
            .find(|candidate| available.contains(candidate))
        {
            return Some(*next);
        }
        if let Some(previous) = order[..index]
            .iter()
            .rev()
            .find(|candidate| available.contains(candidate))
        {
            return Some(*previous);
        }
    }
    None
}

impl Inbox {
    fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            selected: self.selected,
            detail: self.detail,
            pending: self.pending.clone(),
            undo: self.undo,
            writes: self.writes,
            later_pending: self.later_pending.clone(),
            later_undo: self.later_undo,
            later_writes: self.later_writes,
            ack_order: self.ack_order.clone(),
            order: self.order.clone(),
            later_order: self.later_order.clone(),
            loading: self.loading.clone(),
            loaded: self.loaded.clone(),
            submitting: self.submitting.clone(),
            handling_errors: self.handling_errors.clone(),
            keyboard_order: self.keyboard_order.clone(),
        }
    }

    fn restore(&mut self, checkpoint: Checkpoint) {
        self.selected = checkpoint.selected;
        self.detail = checkpoint.detail;
        self.pending = checkpoint.pending;
        self.undo = checkpoint.undo;
        self.writes = checkpoint.writes;
        self.later_pending = checkpoint.later_pending;
        self.later_undo = checkpoint.later_undo;
        self.later_writes = checkpoint.later_writes;
        self.ack_order = checkpoint.ack_order;
        self.order = checkpoint.order;
        self.later_order = checkpoint.later_order;
        self.loading = checkpoint.loading;
        self.loaded = checkpoint.loaded;
        self.submitting = checkpoint.submitting;
        self.handling_errors = checkpoint.handling_errors;
        self.keyboard_order = checkpoint.keyboard_order;
    }

    fn reset(&mut self) {
        self.keyboard = Default::default();
        self.completed.clear();
        self.selected = None;
        self.detail = false;
        self.pending.clear();
        self.undo = None;
        self.writes = 0;
        self.later_pending.clear();
        self.later_undo = None;
        self.later_writes = 0;
        self.ack_order.clear();
        self.signature = None;
        self.order.clear();
        self.later_order.clear();
        self.epoch = self.epoch.wrapping_add(1);
        self.loading.clear();
        self.loaded.clear();
        self.submitting = None;
        self.question_drafts.clear();
        self.workflow_drafts.clear();
        self.handling_errors.clear();
        self.keyboard_order = None;
        self.technical_open = None;
        self.auto_load_selected = None;
    }

    /// Restore only optimistic read state after a completed direct submission.
    /// The submission itself stays completed so its reply is never awaited again,
    /// and clearing `pending`/`writes` lets later snapshots reconcile with Server.
    fn restore_read(&mut self, checkpoint: Checkpoint) {
        self.pending = checkpoint.pending;
        self.undo = checkpoint.undo;
        self.writes = checkpoint.writes;
        self.ack_order = checkpoint.ack_order;
    }

    pub(super) fn effective_seen(&self, n: &Notice) -> bool {
        self.pending.get(&n.seq).copied().unwrap_or(n.seen)
    }

    pub(super) fn effective_later(&self, n: &Notice) -> Option<i64> {
        match self.later_pending.get(&n.seq) {
            Some(target) => *target,
            None => n.snooze_until,
        }
    }

    pub(super) fn active_notices<'a>(&self, view: &'a View) -> Vec<&'a Notice> {
        if !view.later {
            return view.notices.iter().collect();
        }
        let mut active: Vec<&Notice> = view
            .notices
            .iter()
            .filter(|notice| self.effective_later(notice).is_none())
            .collect();
        active.extend(
            view.snoozed
                .iter()
                .filter(|notice| self.effective_later(notice).is_none()),
        );
        active.sort_by_key(|notice| std::cmp::Reverse(notice.seq));
        active.dedup_by(|a, b| a.seq == b.seq);
        active
    }

    pub(super) fn snoozed_notices<'a>(&self, view: &'a View) -> Vec<&'a Notice> {
        if !view.later {
            return Vec::new();
        }
        let mut present = BTreeSet::new();
        let mut later = Vec::new();
        for notice in view.snoozed.iter().chain(view.notices.iter()) {
            if !present.insert(notice.seq) {
                continue;
            }
            if let Some(until) = self.effective_later(notice) {
                later.push((notice, until));
            }
        }
        later.sort_by(|(a, a_until), (b, b_until)| {
            a_until.cmp(b_until).then_with(|| b.seq.cmp(&a.seq))
        });
        later.into_iter().map(|(notice, _)| notice).collect()
    }

    pub(super) fn active_notices_in<'a>(&self, view: &'a View, project: &str) -> Vec<&'a Notice> {
        filter_by_project(view, self.active_notices(view), project)
    }

    pub(super) fn snoozed_notices_in<'a>(&self, view: &'a View, project: &str) -> Vec<&'a Notice> {
        filter_by_project(view, self.snoozed_notices(view), project)
    }

    fn effective_later_for(&self, seq: i64, view: &View) -> Option<Option<i64>> {
        if let Some(target) = self.later_pending.get(&seq) {
            return Some(*target);
        }
        find_notice(view, seq).map(|notice| notice.snooze_until)
    }

    fn record_write(&mut self, kind: WriteKind) {
        match kind {
            WriteKind::Read => self.writes += 1,
            WriteKind::Later => self.later_writes += 1,
        }
        self.ack_order.push_back(kind);
    }

    fn visible_order(&self, view: &View, project: &str) -> Vec<i64> {
        organize_iter(
            self.active_notices_in(view, project),
            self.filter,
            &self.pending,
        )
        .into_iter()
        .flat_map(|section| section.items.into_iter().map(|n| n.seq))
        .collect()
    }

    fn later_visible_order(&self, view: &View, project: &str) -> Vec<i64> {
        self.snoozed_notices_in(view, project)
            .into_iter()
            .map(|notice| notice.seq)
            .collect()
    }

    fn ensure_visible(&mut self, view: &View, project: &str) {
        let visible = self.visible_order(view, project);
        let later = self.later_visible_order(view, project);
        let active_available: BTreeSet<i64> = visible.iter().copied().collect();
        let later_available: BTreeSet<i64> = later.iter().copied().collect();
        if let Some(selected) = self.selected {
            let was_active = self.order.contains(&selected);
            let was_later = self.later_order.contains(&selected);
            let is_active = active_available.contains(&selected);
            let is_later = later_available.contains(&selected);
            if was_later && !is_later {
                self.selected = fallback(&self.later_order, selected, &later_available);
                if self.selected.is_none() {
                    self.detail = false;
                }
            } else if was_active && !is_active {
                self.selected = fallback(&self.order, selected, &active_available);
                if self.selected.is_none() {
                    self.detail = false;
                }
            } else if !was_active && !was_later && !is_active && !is_later {
                self.selected = None;
                self.detail = false;
            }
        } else {
            self.detail = false;
        }
        self.order = visible;
        self.later_order = later;
    }

    pub(super) fn sync(&mut self, view: &View, online: bool, project: &str) {
        let role_changed = self.role.is_some_and(|role| role != view.role);
        let went_offline = self.online == Some(true) && !online;
        if role_changed || went_offline {
            self.reset();
        }
        self.role = Some(view.role);
        self.online = Some(online);
        if self
            .later_undo
            .is_some_and(|undo| view.server_now >= undo.deadline)
        {
            self.later_undo = None;
        }
        let current = signature(view);
        if self.signature == Some(current) {
            return;
        }
        self.signature = Some(current);
        self.apply_snapshot(view, project);
    }

    fn apply_snapshot(&mut self, view: &View, project: &str) {
        let notices = &view.notices;
        let snoozed: &[Notice] = if view.later { &view.snoozed } else { &[] };
        let pooled: Vec<&Notice> = notices.iter().chain(snoozed.iter()).collect();
        let find = |seq: i64| pooled.iter().copied().find(|n| n.seq == seq);
        let snapshot_later = |seq: i64| -> Option<Option<i64>> {
            if let Some(notice) = snoozed.iter().find(|n| n.seq == seq) {
                Some(notice.snooze_until)
            } else {
                notices
                    .iter()
                    .find(|n| n.seq == seq)
                    .map(|notice| notice.snooze_until)
            }
        };
        if self.writes == 0 {
            self.pending
                .retain(|seq, target| find(*seq).is_some_and(|n| n.seen != *target));
        } else {
            self.pending.retain(|seq, _| find(*seq).is_some());
        }
        if self.later_writes == 0 {
            self.later_pending
                .retain(|seq, target| snapshot_later(*seq).is_some_and(|actual| actual != *target));
        } else {
            self.later_pending
                .retain(|seq, _| snapshot_later(*seq).is_some());
        }
        if self.undo.is_some_and(|undo| find(undo.seq).is_none()) {
            self.undo = None;
        }
        if let Some(undo) = self.later_undo
            && (find(undo.seq).is_none()
                || view.server_now >= undo.deadline
                || self.effective_later_for(undo.seq, view) == Some(undo.previous))
        {
            self.later_undo = None;
        }
        let direct: BTreeSet<i64> = pooled
            .iter()
            .filter(|notice| inbox::Target::from_notice(notice).is_some())
            .map(|notice| notice.seq)
            .collect();
        self.completed.retain(|seq| direct.contains(seq));
        self.loaded.retain(|seq, _| direct.contains(seq));
        self.loading.retain(|seq, _| direct.contains(seq));
        let present: BTreeSet<i64> = pooled.iter().map(|notice| notice.seq).collect();
        self.question_drafts.retain(|seq, _| present.contains(seq));
        self.workflow_drafts.retain(|seq, _| present.contains(seq));
        self.handling_errors.retain(|seq, _| present.contains(seq));
        self.ensure_visible(view, project);
    }

    pub(super) fn acknowledge(&mut self) {
        match self.ack_order.pop_front() {
            Some(WriteKind::Read) => self.writes = self.writes.saturating_sub(1),
            Some(WriteKind::Later) => self.later_writes = self.later_writes.saturating_sub(1),
            None => self.writes = self.writes.saturating_sub(1),
        }
    }

    pub(super) fn fail(&mut self, view: &View, project: &str) {
        let failed = self.ack_order.pop_front();
        let restore = match failed {
            Some(WriteKind::Later) => {
                self.later_writes = 0;
                self.later_pending.clear();
                self.later_undo
                    .take()
                    .map(|undo| (undo.selected, undo.detail))
            }
            Some(WriteKind::Read) => {
                self.writes = 0;
                self.pending.clear();
                self.undo.take().map(|undo| (undo.selected, undo.detail))
            }
            None => {
                self.writes = 0;
                self.later_writes = 0;
                self.pending.clear();
                self.later_pending.clear();
                self.undo = None;
                self.later_undo = None;
                self.ack_order.clear();
                None
            }
        };
        if let Some((Some(selected), detail)) = restore
            && find_notice(view, selected).is_some()
        {
            self.selected = Some(selected);
            self.detail = detail;
        }
        self.order = self.visible_order(view, project);
        self.later_order = self.later_visible_order(view, project);
        if let Some(selected) = self.selected
            && !self.order.contains(&selected)
            && !self.later_order.contains(&selected)
        {
            self.selected = None;
            self.detail = false;
        }
    }

    pub(super) fn select(&mut self, seq: i64, narrow: bool) {
        if self.selected != Some(seq) {
            self.loading.clear();
            self.loaded.clear();
            self.handling_errors.clear();
            self.auto_load_selected = None;
        }
        self.selected = Some(seq);
        self.detail = narrow;
        self.keyboard_order = None;
    }

    /// Select a keyboard-targeted card and retain its arrival order for the
    /// post-write focus handoff. Pointer selection keeps the visible grouping.
    pub(super) fn select_in_order(&mut self, seq: i64, order: Vec<i64>) {
        self.select(seq, true);
        self.keyboard_order = Some(order);
        self.keyboard.reveal = Some(seq);
        self.detail = true;
    }

    /// Pick the selected direct-handling notice for one automatic load per selection.
    /// Marks the attempt before dispatch so a failed send never retries every frame.
    pub(super) fn auto_load_candidate(&mut self, view: &View, online: bool) -> Option<Notice> {
        if !online {
            return None;
        }
        let seq = self.selected?;
        if self.completed.contains(&seq)
            || self.auto_load_selected == Some(seq)
            || self.loaded.contains_key(&seq)
            || self.loading.contains_key(&seq)
        {
            return None;
        }
        let notice = find_notice(view, seq)?;
        inbox::Target::from_notice(notice)?;
        if notice.kind == "AgentQuestion" && !view.role.can_run() {
            return None;
        }
        self.auto_load_selected = Some(seq);
        Some(notice.clone())
    }

    pub(super) fn back(&mut self) {
        self.detail = false;
    }

    pub(super) fn mark(
        &mut self,
        seq: i64,
        seen: bool,
        view: &View,
        project: &str,
    ) -> Option<Call> {
        let notice = find_notice(view, seq)?;
        let previous = self.effective_seen(notice);
        if previous == seen {
            return None;
        }
        let snoozed = view.later && self.effective_later(notice).is_some();
        let order = self.visible_order(view, project);
        let selected = self.selected;
        self.pending.insert(seq, seen);
        self.record_write(WriteKind::Read);
        self.undo = Some(Undo {
            seq,
            previous,
            selected,
            detail: self.detail,
        });
        if seen && self.selected == Some(seq) && !snoozed {
            self.selected = adjacent(&order, seq);
            if self.selected.is_none() {
                self.detail = false;
            }
        }
        Some(Call::SetNotice { seq, seen })
    }

    pub(super) fn restore_undo(&mut self, view: &View) -> Option<Call> {
        let undo = self.undo.take()?;
        let notice = find_notice(view, undo.seq)?;
        if self.effective_seen(notice) == undo.previous {
            return None;
        }
        self.pending.insert(undo.seq, undo.previous);
        self.record_write(WriteKind::Read);
        match undo.selected {
            Some(selected) if find_notice(view, selected).is_some() => {
                self.selected = Some(selected);
                self.detail = undo.detail;
            }
            Some(_) => (),
            None => {
                self.selected = None;
                self.detail = false;
            }
        }
        Some(Call::SetNotice {
            seq: undo.seq,
            seen: undo.previous,
        })
    }

    pub(super) fn mark_all(&mut self, through: i64, view: &View, project: &str) -> Option<Call> {
        // MarkRead advances a global read cursor; never use it while a project filter is active.
        if !project.is_empty() {
            return None;
        }
        let unread: Vec<i64> = self
            .active_notices(view)
            .into_iter()
            .filter(|n| n.seq <= through && !self.effective_seen(n))
            .map(|n| n.seq)
            .collect();
        if unread.is_empty() {
            return None;
        }
        for seq in unread {
            self.pending.insert(seq, true);
        }
        self.record_write(WriteKind::Read);
        self.undo = None;
        Some(Call::MarkRead { through })
    }

    pub(super) fn later(
        &mut self,
        seq: i64,
        until: Option<i64>,
        view: &View,
        project: &str,
    ) -> Option<Call> {
        if !view.later {
            return None;
        }
        let current = self.effective_later_for(seq, view)?;
        if current == until {
            return None;
        }
        let active_order = self.visible_order(view, project);
        let later_order = self.later_visible_order(view, project);
        let deadline = until.or(current)?;
        self.later_pending.insert(seq, until);
        self.record_write(WriteKind::Later);
        self.later_undo = Some(LaterUndo {
            seq,
            previous: current,
            deadline,
            selected: self.selected,
            detail: self.detail,
        });
        if self.selected == Some(seq) {
            if current.is_none() && until.is_some() {
                let available: BTreeSet<i64> =
                    self.visible_order(view, project).into_iter().collect();
                self.selected = fallback(&active_order, seq, &available);
                if self.selected.is_none() {
                    self.detail = false;
                }
            } else if current.is_some() && until.is_none() {
                let available: BTreeSet<i64> = self
                    .later_visible_order(view, project)
                    .into_iter()
                    .collect();
                self.selected = fallback(&later_order, seq, &available);
                if self.selected.is_none() {
                    self.detail = false;
                }
            }
        }
        self.order = self.visible_order(view, project);
        self.later_order = self.later_visible_order(view, project);
        Some(Call::Later { seq, until })
    }

    pub(super) fn restore_later_undo(&mut self, view: &View, project: &str) -> Option<Call> {
        if !view.later {
            return None;
        }
        let undo = self.later_undo.take()?;
        let current = self.effective_later_for(undo.seq, view)?;
        if current == undo.previous {
            return None;
        }
        self.later_pending.insert(undo.seq, undo.previous);
        self.record_write(WriteKind::Later);
        match undo.selected {
            Some(selected) if find_notice(view, selected).is_some() => {
                self.selected = Some(selected);
                self.detail = undo.detail;
            }
            Some(_) => (),
            None => {
                self.selected = None;
                self.detail = false;
            }
        }
        self.order = self.visible_order(view, project);
        self.later_order = self.later_visible_order(view, project);
        Some(Call::Later {
            seq: undo.seq,
            until: undo.previous,
        })
    }

    fn next_epoch(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.epoch
    }

    pub(super) fn begin_load(&mut self, notice: &Notice) -> Option<inbox::Request> {
        if self.completed.contains(&notice.seq) {
            return None;
        }
        let target = inbox::Target::from_notice(notice)?;
        let epoch = self.next_epoch();
        self.loading.insert(notice.seq, epoch);
        self.loaded.insert(notice.seq, LoadState::Loading);
        Some(inbox::Request::Load {
            seq: notice.seq,
            epoch,
            target,
        })
    }

    pub(super) fn dismiss_error(&mut self, seq: i64) {
        self.handling_errors.remove(&seq);
    }

    pub(super) fn begin_write(&mut self, seq: i64, view: &View, project: &str) -> Option<u64> {
        if self.submitting.is_some() || self.completed.contains(&seq) {
            return None;
        }
        let notice = find_notice(view, seq)?;
        inbox::Target::from_notice(notice)?;
        if !matches!(self.loaded.get(&seq), Some(LoadState::Ready(_))) {
            return None;
        }
        let later = view.later && self.later_order.contains(&seq);
        let pending_queue = !later
            && self.selected == Some(seq)
            && self
                .keyboard_order
                .as_ref()
                .is_some_and(|order| order.contains(&seq));
        let order = if pending_queue {
            self.pending_order(view, project)
        } else if later {
            self.later_visible_order(view, project)
        } else {
            self.visible_order(view, project)
        };
        let epoch = self.next_epoch();
        self.submitting = Some(Submitted {
            seq,
            epoch,
            order,
            later,
            pending_queue,
        });
        self.handling_errors.remove(&seq);
        Some(epoch)
    }

    /// Resolve a quick keyboard decision from the loaded, selected permission.
    /// No request is built here: submission still goes through the direct Inbox
    /// action, including its notice identity, role and in-flight checks.
    pub(super) fn keyboard_decision(
        &self,
        view: &View,
        allow: bool,
    ) -> Option<(i64, String, crate::thread::approval::Decision)> {
        let seq = self.keyboard_target(view)?;
        let Some(LoadState::Ready(detail)) = self.loaded.get(&seq) else {
            return None;
        };
        let Detail::Permission(permission) = detail.as_ref() else {
            return None;
        };
        let approval = &permission.approval;
        if !view.role.can_review() || approval.state != "pending" {
            return None;
        }
        let decision =
            crate::thread::approval::Actions::new(view, &approval.id, &approval.details, false)
                .once_decision(allow)?;
        Some((seq, approval.id.clone(), decision))
    }

    fn mark_success(&mut self, seq: i64, view: &View) -> Option<Call> {
        let notice = find_notice(view, seq)?;
        let previous = self.effective_seen(notice);
        if previous {
            return None;
        }
        self.pending.insert(seq, true);
        self.record_write(WriteKind::Read);
        self.undo = Some(Undo {
            seq,
            previous,
            selected: self.selected,
            detail: self.detail,
        });
        Some(Call::SetNotice { seq, seen: true })
    }

    pub(super) fn receive(&mut self, message: inbox::Message, view: &View) -> Followup {
        match message.outcome {
            inbox::Outcome::Loaded(loaded) => {
                if self.loading.get(&message.seq) != Some(&message.epoch) {
                    return Followup::default();
                }
                self.loading.remove(&message.seq);
                let state = match *loaded {
                    inbox::Loaded::AgentQuestion(Ok(view)) => {
                        if let std::collections::btree_map::Entry::Vacant(slot) =
                            self.question_drafts.entry(message.seq)
                        {
                            slot.insert(question_form::Draft::new(&view.question.form));
                        }
                        LoadState::Ready(Box::new(Detail::AgentQuestion(view)))
                    }
                    inbox::Loaded::AgentQuestion(Err(error)) => LoadState::Failed(error),
                    inbox::Loaded::WorkflowQuestion(Ok(view)) => {
                        LoadState::Ready(Box::new(Detail::WorkflowQuestion(view)))
                    }
                    inbox::Loaded::WorkflowQuestion(Err(error)) => LoadState::Failed(error),
                    inbox::Loaded::Permission(Ok(view)) => {
                        LoadState::Ready(Box::new(Detail::Permission(view)))
                    }
                    inbox::Loaded::Permission(Err(error)) => LoadState::Failed(error),
                };
                self.loaded.insert(message.seq, state);
                Followup::default()
            }
            inbox::Outcome::Written(result) => {
                let Some(submitted) = self.submitting.as_ref() else {
                    return Followup::default();
                };
                if submitted.seq != message.seq || submitted.epoch != message.epoch {
                    return Followup::default();
                }
                let submitted = self.submitting.take().expect("checked submission");
                match result {
                    Ok(()) => {
                        self.completed.insert(submitted.seq);
                        self.loaded.remove(&submitted.seq);
                        self.loading.remove(&submitted.seq);
                        self.question_drafts.remove(&submitted.seq);
                        self.workflow_drafts.remove(&submitted.seq);
                        self.handling_errors.remove(&submitted.seq);
                        let call = self.mark_success(submitted.seq, view);
                        let available: &[Notice] = if submitted.later {
                            &view.snoozed
                        } else {
                            &view.notices
                        };
                        let next = if self.selected != Some(submitted.seq) {
                            None
                        } else if submitted.pending_queue {
                            self.next_pending_after(&submitted, view)
                        } else {
                            inbox::next_in_order(&submitted.order, submitted.seq, available)
                        };
                        if let Some(next) = next {
                            self.selected = Some(next);
                            self.keyboard.reveal = Some(next);
                        }
                        Followup {
                            call,
                            next,
                            reload: None,
                        }
                    }
                    Err(error) => {
                        self.handling_errors.insert(submitted.seq, error);
                        Followup {
                            call: None,
                            next: None,
                            reload: (self.selected == Some(submitted.seq)).then_some(submitted.seq),
                        }
                    }
                }
            }
        }
    }
}

/// Selectable inbox row.
fn selectable(
    ui: &mut Ui<'_>,
    n: &Notice,
    seen: bool,
    selected: bool,
    controls: bool,
    reveal: bool,
    action: &mut Intent,
) {
    let t = ui.theme();
    let dark = t.is_dark();
    let (title, symbol, category) = category(&n.kind);
    let icon_tone = if n.waiting {
        attention(dark)
    } else if category == Category::Problem {
        t.danger
    } else {
        t.muted_foreground
    };
    let dot_color = if n.waiting { attention(dark) } else { t.accent };
    let label_tone = if n.waiting {
        attention(dark)
    } else {
        t.muted_foreground
    };
    let row_bg = t.foreground.alpha(if selected { 0.07 } else { 0.0 });
    let hover_c = t.foreground.alpha(0.045);
    let strong_title = selected || n.waiting || !seen;
    let mut clicked_control = false;
    ui.key(n.seq, |ui| {
        let (_, response) = ui
            .row()
            .w_fill()
            .h(58.)
            .px(10.)
            .rounded(10.)
            .gap(10.)
            .items_center()
            .bg(row_bg)
            .hover(move |s| s.bg(hover_c))
            .children_with_response(|ui| {
                ui.row()
                    .w(32.)
                    .h(32.)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        ui.icon(symbol).size(17.).text_color(icon_tone);
                    });
                ui.column().w_fill().gap(3.).children(|ui| {
                    ui.row().w_fill().gap(8.).items_center().children(|ui| {
                        if strong_title {
                            ui.text(&n.title)
                                .text_size(13.5)
                                .font_semibold()
                                .truncate()
                                .w_fill();
                        } else {
                            ui.text(&n.title).text_size(13.5).truncate().w_fill();
                        }
                        ui.text(age(n.created)).text_size(11.5).muted();
                    });
                    ui.row().w_fill().gap(6.).items_center().children(|ui| {
                        ui.text(title)
                            .text_size(12.)
                            .text_color(label_tone)
                            .truncate()
                            .w_fill();
                        if !seen {
                            ui.canvas(7, 7).aria_label("未读").paint(move |p| {
                                p.rounded(Rect::new(0., 0., 7., 7.), 3.5, dot_color);
                            });
                        }
                    });
                });
                if controls {
                    let toggle = if seen {
                        ("标为未读", I::Mail)
                    } else {
                        ("标为已读", I::Check)
                    };
                    if icon(ui, toggle.0, toggle.1) {
                        *action = Intent::Read(n.seq, !seen);
                        clicked_control = true;
                    }
                }
            });
        if reveal && selected {
            ui.scroll_into_view(&response);
        }
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        if response.clicked() && !clicked_control {
            *action = Intent::SelectNotice(n.seq);
        }
    });
}

fn meta(ui: &mut Ui<'_>, name: &str, value: impl Into<String>) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(name).muted().text_size(12).w(78);
        ui.text(value.into()).text_size(12).w_fill().truncate();
    });
}

fn group_color(group: Group, t: &cpui::Theme) -> Color {
    match group {
        Group::Waiting => attention(t.is_dark()),
        Group::New | Group::Seen => t.muted_foreground,
    }
}

/// Both inbox counts folded into one title line, so narrow windows never hide them.
fn inbox_counts_title(unread: usize, later: usize) -> String {
    let mut parts = Vec::new();
    if unread > 0 {
        parts.push(format!("{unread} 未读"));
    }
    if later > 0 {
        parts.push(format!("{later} 稍后"));
    }
    parts.join(" · ")
}

fn filters(
    ui: &mut Ui<'_>,
    filter: &mut Filter,
    project: &mut String,
    projects: &[Project],
) -> bool {
    let mut options: Vec<(String, String)> = vec![(String::new(), "全部项目".to_owned())];
    options.extend(
        projects
            .iter()
            .map(|project| (project.id.clone(), project.title.clone())),
    );
    options.push((NO_PROJECT.to_owned(), "无项目".to_owned()));
    if !options.iter().any(|(key, _)| key == project) {
        project.clear();
    }
    let width = ui.available_width();
    let mut changed = false;
    if width < 520. {
        if width < 365. {
            changed |= crate::navigation::popup_select!(ui, ui.select(filter, &FILTERS).w_fill())
                .changed();
        } else {
            changed |= ui.tabs(filter, &FILTERS).changed();
        }
        changed |=
            crate::navigation::popup_select!(ui, ui.select(project, &options).w_fill()).changed();
        return changed;
    }
    ui.row().w_fill().gap(8.).items_center().children(|ui| {
        changed |= if width < 365. {
            crate::navigation::popup_select!(ui, ui.select(filter, &FILTERS).w_fill()).changed()
        } else {
            ui.tabs(filter, &FILTERS).changed()
        };
        ui.spacer();
        changed |=
            crate::navigation::popup_select!(ui, ui.select(project, &options).w(150.)).changed();
    });
    changed
}

fn filter_empty_state(ui: &mut Ui<'_>, title: &str, description: &str) -> bool {
    let t = ui.theme();
    let mut clicked = false;
    ui.column()
        .fill()
        .gap(8)
        .p(24)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.row().bg(t.muted).rounded(11).p(10).children(|ui| {
                ui.icon(I::Search).size(18).text_color(t.muted_foreground);
            });
            ui.text(title).text_size(14).font_semibold();
            ui.text(description).muted().text_sm().line_height(20);
            clicked = ui.button("清除筛选").small().outline().clicked();
        });
    clicked
}

fn notice_list(
    ui: &mut Ui<'_>,
    view: &View,
    inbox: &mut Inbox,
    online: bool,
    project: &mut String,
    action: &mut Intent,
) {
    let reveal = inbox.keyboard.reveal.take();
    let sections = organize_iter(
        inbox.active_notices_in(view, project.as_str()),
        inbox.filter,
        &inbox.pending,
    );
    let later = inbox.snoozed_notices_in(view, project.as_str());
    if sections.is_empty() && later.is_empty() {
        if !project.is_empty() {
            let description = if inbox.filter == Filter::All {
                "当前项目筛选下没有匹配的通知。"
            } else {
                "当前类型和项目筛选下没有匹配的通知。"
            };
            if filter_empty_state(ui, "没有匹配的通知", description) {
                project.clear();
                inbox.filter = Filter::All;
                inbox.ensure_visible(view, "");
            }
        } else {
            empty(
                ui,
                I::Check,
                if inbox.filter == Filter::Unread {
                    "都已读完"
                } else {
                    "没有匹配的通知"
                },
                "可切换到「全部」查看最近的动态。",
            );
        }
        return;
    }
    let t = ui.theme();
    ui.scroll().fill().gap(4.).p(4.).children(|ui| {
        if sections.is_empty() && !later.is_empty() {
            ui.row().w_fill().px(4).pt(4).children(|ui| {
                ui.text(if inbox.filter == Filter::Unread {
                    "没有未读的活跃通知"
                } else {
                    "没有匹配的活跃通知"
                })
                .muted()
                .text_size(12);
            });
        }
        for section in sections {
            let tone = group_color(section.group, &t);
            ui.row()
                .w_fill()
                .gap(7)
                .items_center()
                .px(4)
                .pt(4)
                .children(|ui| {
                    ui.text(section.group.label())
                        .text_size(12.5)
                        .font_semibold()
                        .text_color(tone);
                    ui.text(section.items.len().to_string())
                        .text_size(12.)
                        .text_color(t.muted_foreground);
                });
            for n in section.items {
                selectable(
                    ui,
                    n,
                    inbox.effective_seen(n),
                    inbox.selected == Some(n.seq),
                    online,
                    reveal == Some(n.seq),
                    action,
                );
            }
        }
        if !later.is_empty() {
            ui.row()
                .w_fill()
                .gap(7)
                .items_center()
                .px(4)
                .pt(8)
                .children(|ui| {
                    ui.text("稍后")
                        .text_size(12.5)
                        .font_semibold()
                        .text_color(t.muted_foreground);
                    ui.text(later.len().to_string())
                        .text_size(12.)
                        .text_color(t.muted_foreground);
                });
            for n in later {
                let until = inbox.effective_later(n).unwrap_or_default();
                let response = later_entry(
                    ui,
                    n,
                    until,
                    view.server_now,
                    inbox.effective_seen(n),
                    inbox.selected == Some(n.seq),
                    action,
                );
                if reveal == Some(n.seq) && inbox.selected == reveal {
                    ui.scroll_into_view(&response);
                }
            }
        }
    });
}

fn later_entry(
    ui: &mut Ui<'_>,
    n: &Notice,
    until: i64,
    now: i64,
    seen: bool,
    selected: bool,
    action: &mut Intent,
) -> cpui::Response {
    let t = ui.theme();
    let (title, symbol, category) = category(&n.kind);
    let tone = match category {
        Category::Task => t.success,
        Category::Request => t.warning,
        Category::Problem => t.danger,
        Category::Comment | Category::Work => t.accent,
    };
    ui.key(n.seq, |ui| {
        let (_, response) = ui
            .row()
            .w_fill()
            .px(13)
            .h(70)
            .rounded(12)
            .gap(12)
            .items_center()
            .bg(if selected {
                t.surface.mix(t.accent, 0.09)
            } else {
                t.surface
            })
            .border(1, if selected { t.accent } else { t.border })
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                tile(ui, symbol, tone);
                ui.column().gap(5).w_fill().children(|ui| {
                    ui.row().gap(7).w_fill().items_center().children(|ui| {
                        ui.text(&n.title).font_semibold().truncate().w_fill();
                        if !seen {
                            ui.canvas(7, 7)
                                .aria_label("未读")
                                .paint(|p| p.rounded(Rect::new(0., 0., 7., 7.), 3.5, t.accent));
                        }
                    });
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(title).text_color(tone).text_size(12);
                        ui.text(format!("稍后至 {}", until_text(until, now)))
                            .text_size(12)
                            .w_fill()
                            .truncate();
                        if n.waiting {
                            ui.text("仍在等待处理").text_size(12).text_color(t.warning);
                        }
                    });
                });
            });
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        if response.clicked() {
            *action = Intent::SelectNotice(n.seq);
        }
        response
    })
}

#[allow(clippy::too_many_arguments)]
fn notice_detail(
    ui: &mut Ui<'_>,
    inbox: &mut Inbox,
    view: &View,
    n: &Notice,
    online: bool,
    narrow: bool,
    later_custom: &mut Option<LaterCustom>,
    action: &mut Intent,
) {
    let t = ui.theme();
    let (kind, symbol, category) = category(&n.kind);
    let tone = match category {
        Category::Task => t.success,
        Category::Request => t.warning,
        Category::Problem => t.danger,
        Category::Comment | Category::Work => t.accent,
    };
    let seen = inbox.effective_seen(n);
    let group = group_of(n, seen);
    let snoozed = inbox.effective_later(n);
    let target = open_target(n);
    let card = view.cards.iter().find(|c| c.session.id == n.session);
    let session = card
        .map(|c| &c.session)
        .or_else(|| view.sessions.iter().find(|s| s.id == n.session));
    ui.scroll()
        .fill()
        .gap(14)
        .px(if narrow { 0. } else { 32. })
        .pt(if narrow { 0. } else { 20. })
        .pb(if narrow { 0. } else { 32. })
        .children(|ui| {
            if narrow
                && ui
                    .button("返回列表")
                    .small()
                    .outline()
                    .icon(I::ArrowLeft)
                    .clicked()
            {
                *action = Intent::Back;
            }
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                tile(ui, symbol, tone);
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(&n.title)
                        .font_bold()
                        .text_size(20)
                        .w_fill()
                        .truncate()
                        .tooltip(&n.title);
                    ui.row().gap(7).items_center().children(|ui| {
                        ui.text(kind).text_color(tone).text_size(12);
                        if snoozed.is_some() {
                            badge(ui, "稍后处理", t.accent);
                            if n.waiting {
                                badge(ui, "仍在等待处理", t.warning);
                            }
                        } else {
                            badge(ui, group.label(), group_color(group, &t));
                        }
                    });
                });
            });
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let toggle = if seen { "标为未读" } else { "标为已读" };
                if ui
                    .button(toggle)
                    .small()
                    .outline()
                    .disabled(!online)
                    .clicked()
                {
                    *action = Intent::Read(n.seq, !seen);
                }
                if ui
                    .button(target.label())
                    .small()
                    .outline()
                    .icon_end(I::ArrowUpRight)
                    .clicked()
                {
                    *action = Intent::Open(n.clone());
                }
            });
            ui.key(("inbox-request", n.seq), |ui| {
                direct_handling(ui, inbox, n, online, view, action);
            });
            later_handling(ui, inbox, n, view, online, later_custom, action);
            ui.column()
                .w_fill()
                .gap(8)
                .p(12)
                .rounded(10)
                .border(1, t.border)
                .children(|ui| {
                    ui.text("通知信息").font_semibold().text_size(14);
                    meta(ui, "通知编号", format!("#{}", n.seq));
                    meta(ui, "类型", kind);
                    meta(ui, "时间", age(n.created));
                    let status = if snoozed.is_some() {
                        "稍后处理"
                    } else {
                        group.label()
                    };
                    meta(ui, "状态", status);
                    if let Some(until) = snoozed {
                        meta(ui, "稍后至", until_text(until, view.server_now));
                        if n.waiting {
                            meta(ui, "等待", "仍在等待处理");
                        }
                    }
                    if let Some(version) = n.version {
                        meta(ui, "版本", format!("v{version}"));
                    }
                });
            ui.column()
                .w_fill()
                .gap(8)
                .p(12)
                .rounded(10)
                .border(1, t.border)
                .children(|ui| {
                    ui.text("对应会话").font_semibold().text_size(14);
                    if let Some(session) = session {
                        meta(ui, "标题", session.title.clone());
                        meta(ui, "Agent", session.agent.clone());
                        if let Some(card) = card {
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.text("状态").muted().text_size(12).w(78);
                                state(ui, &card.state);
                            });
                        }
                        if let Some(project) = &session.project {
                            meta(ui, "项目", project.clone());
                        }
                        if let Some(worktree) = &session.worktree {
                            meta(ui, "工作树", worktree.clone());
                        }
                    } else {
                        ui.text("会话不在当前快照中，仍可尝试打开对应会话。")
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                });
            ui.column()
                .w_fill()
                .gap(8)
                .p(12)
                .rounded(10)
                .border(1, t.border)
                .children(|ui| {
                    let open = inbox.technical_open == Some(n.seq);
                    if ui
                        .button("技术详情")
                        .small()
                        .ghost()
                        .icon(if open { I::ChevronUp } else { I::ChevronDown })
                        .clicked()
                    {
                        inbox.technical_open = if open { None } else { Some(n.seq) };
                    }
                    if open {
                        technical_meta(ui, "原始类型", &n.kind, "复制原始类型");
                        let session_id = session.map_or(n.session.as_str(), |s| s.id.as_str());
                        technical_meta(ui, "会话 ID", session_id, "复制会话 ID");
                        if let Some(reference) = &n.reference {
                            let name = match target {
                                OpenTarget::Artifact(..) => "产物",
                                OpenTarget::Run(_) => "运行",
                                OpenTarget::Session => "关联记录",
                            };
                            technical_meta(ui, name, reference, &format!("复制{name}"));
                        }
                    }
                });
        });
}

fn technical_meta(ui: &mut Ui<'_>, name: &str, value: &str, copy_label: &str) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(name).muted().text_size(12).w(78);
        ui.text(value).mono().text_size(12).w_fill().selectable();
        if icon(ui, copy_label, I::Copy) {
            ui.copy_text(value);
        }
    });
}

fn later_handling(
    ui: &mut Ui<'_>,
    inbox: &Inbox,
    n: &Notice,
    view: &View,
    online: bool,
    later_custom: &mut Option<LaterCustom>,
    action: &mut Intent,
) {
    if !view.later {
        return;
    }
    let until = inbox.effective_later(n);
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(8)
        .p(12)
        .rounded(10)
        .border(1, t.border)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(if until.is_some() {
                    "稍后处理 · 改期"
                } else {
                    "稍后处理"
                })
                .font_semibold()
                .text_size(14)
                .w_fill();
                if n.waiting {
                    badge(ui, "仍在等待处理", t.warning);
                }
            });
            if let Some(until) = until {
                ui.text(format!(
                    "当前稍后至：{}",
                    until_text(until, view.server_now)
                ))
                .text_size(12)
                .muted()
                .w_fill();
            }
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                for (seconds, label) in SNOOZE_PRESETS {
                    if ui
                        .button(label)
                        .small()
                        .outline()
                        .disabled(!online || view.server_now <= 0)
                        .clicked()
                    {
                        *action = Intent::Later {
                            seq: n.seq,
                            until: Some(view.server_now.saturating_add(seconds)),
                        };
                    }
                }
                if ui
                    .button("自定义…")
                    .small()
                    .outline()
                    .disabled(!online || view.server_now <= 0)
                    .clicked()
                {
                    *later_custom = Some(LaterCustom::new(n.seq));
                }
                if until.is_some() {
                    ui.spacer();
                    if ui
                        .button("取消稍后")
                        .small()
                        .ghost()
                        .disabled(!online)
                        .clicked()
                    {
                        *action = Intent::Later {
                            seq: n.seq,
                            until: None,
                        };
                    }
                }
            });
            ui.text("稍后只从活跃收件箱移到稍后列表，不改变阅读状态，也不替代回答或审批。")
                .text_size(11)
                .muted()
                .w_fill();
        });
}

pub(super) fn direct_handling(
    ui: &mut Ui<'_>,
    inbox: &mut Inbox,
    n: &Notice,
    online: bool,
    server: &View,
    action: &mut Intent,
) {
    let role = server.role;
    let Some(target) = inbox::Target::from_notice(n) else {
        return;
    };
    if inbox.completed.contains(&n.seq) {
        ui.text("已提交，正在同步通知…").text_sm().muted();
        return;
    }
    let t = ui.theme();
    let error = inbox.handling_errors.get(&n.seq).cloned();
    let busy = inbox.submitting.is_some();
    ui.column()
        .w_fill()
        .gap(10)
        .p(12)
        .rounded(10)
        .border(1, t.border)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text("直接处理").font_semibold().text_size(14).w_fill();
                if busy {
                    label(ui, "正在提交");
                }
            });
            if let Some(error) = &error {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(error)
                        .text_size(12)
                        .text_color(t.danger)
                        .w_fill()
                        .selectable();
                    if ui.button("关闭").small().ghost().clicked() {
                        *action = Intent::InboxDismissError(n.seq);
                    }
                });
            }
            if matches!(target, inbox::Target::AgentQuestion { .. }) && !role.can_run() {
                ui.text("当前角色仅可查看，不能回答提问。")
                    .muted()
                    .text_size(12)
                    .w_fill();
                return;
            }
            let state = inbox.loaded.remove(&n.seq);
            match state {
                None => {
                    let label = match &target {
                        inbox::Target::AgentQuestion { .. } => "开始处理",
                        inbox::Target::WorkflowQuestion { .. } => "开始处理",
                        inbox::Target::Permission { .. } => "查看审批",
                    };
                    if ui
                        .button(label)
                        .small()
                        .outline()
                        .disabled(!online)
                        .clicked()
                    {
                        *action = Intent::InboxLoad(n.clone());
                    }
                }
                Some(LoadState::Loading) => {
                    ui.text("正在读取最新状态…").muted().text_size(12).w_fill();
                    inbox.loaded.insert(n.seq, LoadState::Loading);
                }
                Some(LoadState::Failed(message)) => {
                    ui.text(&message)
                        .text_size(12)
                        .text_color(t.danger)
                        .w_fill()
                        .selectable();
                    if ui
                        .button("重新加载")
                        .small()
                        .outline()
                        .disabled(!online)
                        .clicked()
                    {
                        *action = Intent::InboxLoad(n.clone());
                    }
                    inbox.loaded.insert(n.seq, LoadState::Failed(message));
                }
                Some(LoadState::Ready(detail)) => {
                    render_direct_detail(ui, inbox, n, &detail, !online || busy, server, action);
                    inbox.loaded.insert(n.seq, LoadState::Ready(detail));
                }
            }
        });
}

fn render_direct_detail(
    ui: &mut Ui<'_>,
    inbox: &mut Inbox,
    n: &Notice,
    detail: &Detail,
    disabled: bool,
    server: &View,
    action: &mut Intent,
) {
    let role = server.role;
    let t = ui.theme();
    match detail {
        Detail::AgentQuestion(view) => {
            let agent = if view.question.agent.is_empty() {
                n.title.as_str()
            } else {
                view.question.agent.as_str()
            };
            ui.text(format!("{agent} 正在等待回答"))
                .text_size(12)
                .muted()
                .w_fill();
            ui.text(&view.question.form.message)
                .font_medium()
                .w_fill()
                .selectable();
            let draft = inbox
                .question_drafts
                .entry(n.seq)
                .or_insert_with(|| question_form::Draft::new(&view.question.form));
            draft.begin_reply(inbox.keyboard.focus_reply.take() == Some(n.seq) && !disabled);
            for (i, f) in view.question.form.fields.iter().enumerate() {
                ui.key(&f.key, |ui| draft.field(ui, f, i));
            }
            inbox.keyboard.focused_reply = draft.focused_reply();
            let valid = draft.valid(&view.question.form);
            ui.text("回答将发给对应会话的 Agent。请勿填写密码、密钥或验证码。")
                .text_size(12)
                .muted()
                .w_fill();
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                if ui.button("拒绝").ghost().disabled(disabled).clicked() {
                    *action = Intent::InboxAnswer {
                        seq: n.seq,
                        session: view.session.clone(),
                        task: view.task.clone(),
                        id: view.question.id.clone(),
                        action: QuestionAction::Decline,
                        values: Answers::new(),
                    };
                }
                ui.spacer();
                if ui.button("取消提问").outline().disabled(disabled).clicked() {
                    *action = Intent::InboxAnswer {
                        seq: n.seq,
                        session: view.session.clone(),
                        task: view.task.clone(),
                        id: view.question.id.clone(),
                        action: QuestionAction::Cancel,
                        values: Answers::new(),
                    };
                }
                if ui
                    .button("发送回答")
                    .primary()
                    .disabled(!valid || disabled)
                    .clicked()
                    && valid
                {
                    *action = Intent::InboxAnswer {
                        seq: n.seq,
                        session: view.session.clone(),
                        task: view.task.clone(),
                        id: view.question.id.clone(),
                        action: QuestionAction::Accept,
                        values: draft.answers().clone(),
                    };
                }
            });
        }
        Detail::WorkflowQuestion(view) => {
            let run = &view.run;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(&run.name).font_medium().w_fill().truncate();
                state(ui, &run.state);
                if run.paused {
                    label(ui, "已暂停");
                }
            });
            if let Some(node) = view.node() {
                meta(ui, "等待节点", node.to_string());
            }
            if let Some(question) = view.question() {
                ui.text(question).w_fill().selectable();
            } else {
                ui.text("当前没有等待回答的问题。")
                    .muted()
                    .text_size(12)
                    .w_fill();
            }
            if run.paused {
                ui.text("工作流已暂停，继续后才能回答。")
                    .text_size(12)
                    .muted()
                    .w_fill();
            }
            if !role.can_run() {
                ui.text("当前角色仅可查看，不能回答。")
                    .text_size(12)
                    .muted()
                    .w_fill();
                return;
            }
            if !view.answerable() {
                if !run.paused {
                    ui.text("当前运行没有可回答的等待问题。")
                        .text_size(12)
                        .muted()
                        .w_fill();
                }
                return;
            }
            let node = view.node().unwrap_or_default().to_string();
            let draft = inbox
                .workflow_drafts
                .entry(n.seq)
                .or_default()
                .entry((node.clone(), run.question_step))
                .or_default();
            let editor = ui
                .textarea(draft)
                .multiline(2)
                .w_fill()
                .aria_label("工作流回答")
                .placeholder("输入回答后提交")
                .disabled(disabled)
                .response();
            if inbox.keyboard.focus_reply.take() == Some(n.seq) && !disabled {
                ui.focus(&editor);
            }
            inbox.keyboard.focused_reply = editor.focused().then_some(editor);
            let length = draft.len();
            let valid = !draft.trim().is_empty() && length <= 65536;
            if length > 65536 {
                ui.text("超出 64 KiB 限制")
                    .text_size(12)
                    .text_color(t.danger)
                    .w_fill();
            }
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(format!("等待节点 {node}"))
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate();
                if ui
                    .button("提交回答")
                    .primary()
                    .disabled(!valid || disabled)
                    .clicked()
                    && valid
                {
                    *action = Intent::InboxFlowAnswer {
                        seq: n.seq,
                        session: run.session.clone(),
                        run: run.id.clone(),
                        node: node.clone(),
                        step: run.question_step,
                        text: draft.clone(),
                    };
                }
            });
        }
        Detail::Permission(view) => {
            let approval = &view.approval;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let kind = match approval.kind.as_str() {
                    "git" => "Git 操作",
                    "file_restore" => "恢复文件",
                    "turn_restore" => "恢复整轮文件",
                    "turn_checkpoint" => "同时恢复对话与文件",
                    "command" => "命令",
                    "workflow" => "工作流",
                    "mcp" => "MCP 工具调用",
                    "agent" => "Agent 授权",
                    "artifact" => "产物写入",
                    "memory" => "记忆变更",
                    _ => "文件变更",
                };
                ui.text(kind).font_medium().w_fill();
                state(ui, &approval.state);
            });
            let details = crate::content::review(approval);
            if matches!(approval.kind.as_str(), "turn_restore" | "turn_checkpoint")
                && !details.trim().is_empty()
            {
                ui.key(("turn-diff", &approval.id), |ui| {
                    ui.scroll().w_fill().max_h(260.).children(|ui| {
                        for line in details.lines() {
                            crate::content::diff_line(ui, line);
                        }
                    });
                });
            } else if details.trim().is_empty() {
                ui.text("审批详情已由服务器隐藏。")
                    .text_size(12)
                    .muted()
                    .w_fill();
            } else {
                ui.text(&details)
                    .text_size(13)
                    .w_fill()
                    .line_clamp(24)
                    .selectable();
            }
            if role.can_review() {
                let controls = crate::thread::approval::Actions::new(
                    server,
                    &approval.id,
                    &approval.details,
                    disabled,
                );
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.spacer();
                    if let Some(decision) = controls.buttons(ui, false) {
                        *action = Intent::InboxDecide {
                            seq: n.seq,
                            id: approval.id.clone(),
                            decision,
                        };
                    }
                });
                if let Some(note) = controls.note() {
                    ui.text(note).text_size(12).text_color(t.warning).w_fill();
                }
            } else {
                ui.text("当前角色仅可查看审批，不能决定。")
                    .text_size(12)
                    .muted()
                    .w_fill();
            }
        }
    }
}

impl Desktop {
    pub(super) fn write_notice(&mut self, seq: i64, seen: bool) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(call) = self.board.inbox.mark(seq, seen, &self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Run(call)) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(super) fn undo_notice_read(&mut self) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let Some(call) = self.board.inbox.restore_undo(&self.view) else {
            return;
        };
        if !self.dispatch(Action::Run(call)) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(super) fn mark_all_notices_read(&mut self, through: i64) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(call) = self.board.inbox.mark_all(through, &self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Run(call)) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(super) fn write_notice_later(&mut self, seq: i64, until: Option<i64>) {
        if self.offline || self.view.version.is_empty() || !self.view.later {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(call) = self.board.inbox.later(seq, until, &self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Run(call)) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(super) fn undo_notice_later(&mut self) {
        if self.offline || self.view.version.is_empty() || !self.view.later {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(call) = self.board.inbox.restore_later_undo(&self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Run(call)) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(crate) fn inbox_counts(&self) -> (usize, usize) {
        let inbox = &self.board.inbox;
        let active = inbox.active_notices(&self.view);
        let unread = active
            .iter()
            .filter(|notice| !inbox.effective_seen(notice))
            .count();
        let later = inbox.snoozed_notices(&self.view).len();
        (unread, later)
    }

    pub(super) fn load_inbox(&mut self, notice: &Notice) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        if notice.kind == "AgentQuestion" && !self.view.role.can_run() {
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let Some(request) = self.board.inbox.begin_load(notice) else {
            return;
        };
        if !self.dispatch(Action::Inbox(Box::new(request))) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(crate) fn receive_inbox(&mut self, message: inbox::Message) {
        let checkpoint = self.board.inbox.checkpoint();
        let followup = self.board.inbox.receive(message, &self.view);
        if let Some(call) = followup.call
            && !self.dispatch(Action::Run(call))
        {
            self.board.inbox.restore_read(checkpoint);
            return;
        }
        if let Some(seq) = followup.reload
            && let Some(notice) = find_notice(&self.view, seq).cloned()
        {
            self.load_inbox(&notice);
        }
        if let Some(next) = followup.next
            && let Some(notice) = find_notice(&self.view, next).cloned()
            && inbox::Target::from_notice(&notice).is_some()
        {
            self.load_inbox(&notice);
        }
    }

    fn submit_inbox_answer(
        &mut self,
        seq: i64,
        session: String,
        task: String,
        id: String,
        action: QuestionAction,
        values: Answers,
    ) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        if !self.view.role.can_run() {
            self.error = "当前角色仅可查看，不能回答提问。".into();
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(epoch) = self.board.inbox.begin_write(seq, &self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Inbox(Box::new(inbox::Request::AnswerQuestion {
            seq,
            epoch,
            session,
            task,
            id,
            action,
            values,
        }))) {
            self.board.inbox.restore(checkpoint);
        }
    }

    fn submit_inbox_flow_answer(
        &mut self,
        seq: i64,
        session: String,
        run: String,
        node: String,
        step: Option<i64>,
        text: String,
    ) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        if !self.view.role.can_run() {
            self.error = "当前角色仅可查看，不能回答。".into();
            return;
        }
        if let Err(message) = inbox::validate_workflow_answer(&node, &text) {
            self.error = message;
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(epoch) = self.board.inbox.begin_write(seq, &self.view, &project) else {
            return;
        };
        if !self.dispatch(Action::Inbox(Box::new(inbox::Request::AnswerWorkflow {
            seq,
            epoch,
            session,
            run,
            node,
            step,
            text,
        }))) {
            self.board.inbox.restore(checkpoint);
        }
    }

    pub(crate) fn submit_inbox_decide(
        &mut self,
        seq: i64,
        id: String,
        decision: crate::thread::approval::Decision,
    ) {
        if self.offline || self.view.version.is_empty() {
            return;
        }
        let call = decision.call(id.clone());
        if !self.view.role.permits(&call) {
            self.error = "当前角色无法执行该审批操作。".into();
            return;
        }
        let Some(notice) = find_notice(&self.view, seq) else {
            return;
        };
        if notice.kind != "PermissionRequested"
            || !notice.waiting
            || notice.reference.as_ref() != Some(&id)
        {
            self.error = "审批请求已变化，请核对最新状态。".into();
            return;
        }
        let checkpoint = self.board.inbox.checkpoint();
        let project = self.board.inbox_project.clone();
        let Some(epoch) = self.board.inbox.begin_write(seq, &self.view, &project) else {
            return;
        };
        let request = match call {
            Call::DecideAcp { id, choice } => inbox::Request::DecideAcp {
                seq,
                epoch,
                id,
                choice,
            },
            Call::Decide { id, allow } => inbox::Request::Decide {
                seq,
                epoch,
                id,
                allow,
            },
            _ => unreachable!("decision only builds an approval call"),
        };
        if !self.dispatch(Action::Inbox(Box::new(request))) {
            self.board.inbox.restore(checkpoint);
        }
    }

    fn auto_load_inbox_selection(&mut self, narrow: bool) {
        if narrow && !self.board.inbox.detail {
            return;
        }
        let online = !self.offline && !self.view.version.is_empty();
        let Some(notice) = self.board.inbox.auto_load_candidate(&self.view, online) else {
            return;
        };
        self.load_inbox(&notice);
    }

    pub fn inbox(&mut self, ui: &mut Ui<'_>) {
        navigation::PopupScope::enter(ui, self.pane);
        let online = !self.offline && !self.view.version.is_empty();
        let project = self.board.inbox_project.clone();
        let narrow = ui.available_width() < 700.;
        self.board.inbox.sync(&self.view, online, &project);
        self.board.inbox.ensure_visible(&self.view, &project);
        self.board.inbox.prepare_keyboard(ui, narrow);
        self.auto_load_inbox_selection(narrow);
        let view = &self.view;
        let t = ui.theme();
        let inbox = &mut self.board.inbox;
        let inbox_project = &mut self.board.inbox_project;
        let later_custom = &mut self.board.later_custom;
        let active = inbox.active_notices_in(view, &project);
        let later = inbox.snoozed_notices_in(view, &project);
        let active_count = active.len();
        let later_count = later.len();
        let notice_count = active_count + later_count;
        let latest = view
            .notices
            .iter()
            .map(|n| n.seq)
            .chain(view.snoozed.iter().map(|n| n.seq))
            .max()
            .unwrap_or(0);
        let unread = active.iter().filter(|n| !inbox.effective_seen(n)).count();
        let project_filtered = !project.is_empty();
        let compact = ui.available_width() < 470.;
        let detail_open = narrow && inbox.detail && inbox.selected.is_some();
        let defaults = BTreeMap::new();
        let bindings = (self.pane == 0).then(|| {
            self.changes
                .as_ref()
                .map_or(&defaults, |saver| &saver.last.shortcut_overrides)
        });
        let mut intent = Intent::None;
        ui.column()
            .fill()
            .px(if compact { 12 } else { 16 })
            .pt(12.)
            .pb(12.)
            .gap(10.)
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    if compact {
                        let title = inbox_counts_title(unread, later_count);
                        if !title.is_empty() {
                            ui.text(title).text_size(12.).muted();
                        }
                    } else {
                        if unread > 0 {
                            ui.text(format!("{unread} 未读")).text_size(12.).muted();
                        }
                        if later_count > 0 {
                            ui.text(format!("{later_count} 稍后"))
                                .text_size(12.)
                                .text_color(t.muted_foreground);
                        }
                    }
                    ui.spacer();
                    if notice_count > 0 {
                        keyboard::help(ui, view, narrow, bindings);
                    }
                    if project_filtered {
                        if !compact {
                            ui.text("项目筛选中，请逐条标为已读").text_size(11).muted();
                        }
                    } else if ui
                        .button("全部标为已读")
                        .small()
                        .ghost()
                        .disabled(unread == 0 || !online)
                        .icon(I::Check)
                        .clicked()
                    {
                        intent = Intent::ReadThrough(latest);
                    }
                });
                if project_filtered && compact {
                    ui.text("项目筛选中，请逐条标为已读")
                        .text_size(11)
                        .muted()
                        .w_fill();
                }
                if let Some(undo) = inbox.undo {
                    ui.row()
                        .w_fill()
                        .gap(8)
                        .items_center()
                        .px(12)
                        .py(8)
                        .rounded(9)
                        .bg(t.surface)
                        .border(1, t.border)
                        .children(|ui| {
                            ui.icon(I::Mail).size(15).text_color(t.accent);
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.text(format!("已更新通知 #{} 的阅读状态", undo.seq))
                                    .text_sm()
                                    .font_medium();
                                ui.text("仅恢复阅读状态，不撤销业务操作。")
                                    .text_size(11)
                                    .muted();
                            });
                            if ui
                                .button("撤销阅读状态")
                                .small()
                                .outline()
                                .disabled(!online)
                                .clicked()
                            {
                                intent = Intent::UndoRead;
                            }
                        });
                }
                if view.later
                    && let Some(undo) = inbox.later_undo
                {
                    let restore = match undo.previous {
                        Some(until) => {
                            format!("将恢复为稍后至：{}", until_text(until, view.server_now))
                        }
                        None => "将恢复为活跃通知。".into(),
                    };
                    ui.row()
                        .w_fill()
                        .gap(8)
                        .items_center()
                        .px(12)
                        .py(8)
                        .rounded(9)
                        .bg(t.surface)
                        .border(1, t.border)
                        .children(|ui| {
                            ui.icon(I::Clock).size(15).text_color(t.warning);
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.text(format!("已调整通知 #{} 的稍后处理", undo.seq))
                                    .text_sm()
                                    .font_medium();
                                ui.text(format!("仅恢复稍后时间，不改变阅读状态。{restore}"))
                                    .text_size(11)
                                    .muted();
                            });
                            if ui
                                .button("撤销稍后")
                                .small()
                                .outline()
                                .disabled(!online)
                                .clicked()
                            {
                                intent = Intent::UndoLater;
                            }
                        });
                }
                if notice_count == 0 && !project_filtered {
                    empty(
                        ui,
                        I::Bell,
                        "还没有通知",
                        "任务进展、审批请求和评论会出现在这里。",
                    );
                    return;
                }
                if detail_open {
                    let selected = inbox.selected;
                    if let Some(n) = selected.and_then(|seq| find_notice(view, seq)) {
                        notice_detail(ui, inbox, view, n, online, true, later_custom, &mut intent);
                    }
                } else if narrow {
                    if filters(ui, &mut inbox.filter, inbox_project, &view.projects) {
                        inbox.ensure_visible(view, inbox_project.as_str());
                    }
                    notice_list(ui, view, inbox, online, inbox_project, &mut intent);
                } else {
                    if filters(ui, &mut inbox.filter, inbox_project, &view.projects) {
                        inbox.ensure_visible(view, inbox_project.as_str());
                    }
                    let pane_bg = crate::design::app_bg(t.is_dark());
                    let line_c = t.border;
                    ui.row().fill().gap(0).children(|ui| {
                        ui.column().w(344.).h_fill().children(|ui| {
                            notice_list(ui, view, inbox, online, inbox_project, &mut intent);
                        });
                        ui.column().w(1.).h_fill().bg(line_c).children(|_| {});
                        ui.column()
                            .w_fill()
                            .h_fill()
                            .bg(pane_bg)
                            .overflow_hidden()
                            .children(|ui| {
                                if let Some(n) =
                                    inbox.selected.and_then(|seq| find_notice(view, seq))
                                {
                                    notice_detail(
                                        ui,
                                        inbox,
                                        view,
                                        n,
                                        online,
                                        false,
                                        later_custom,
                                        &mut intent,
                                    );
                                } else {
                                    empty(
                                        ui,
                                        I::Mail,
                                        "还没有消息",
                                        "智能体有事要你定，或者做完了给你发总结，都会到这里。",
                                    );
                                }
                            });
                    });
                }
            });
        self.handle_activity(intent, narrow);
        self.auto_load_inbox_selection(narrow);
    }

    pub(super) fn handle_activity(&mut self, intent: Intent, narrow: bool) {
        match intent {
            Intent::SelectNotice(seq) => self.board.inbox.select(seq, narrow),
            Intent::Back => self.board.inbox.back(),
            Intent::UndoRead => self.undo_notice_read(),
            Intent::UndoLater => self.undo_notice_later(),
            Intent::Later { seq, until } => self.write_notice_later(seq, until),
            Intent::InboxLoad(notice) => self.load_inbox(&notice),
            Intent::InboxAnswer {
                seq,
                session,
                task,
                id,
                action,
                values,
            } => self.submit_inbox_answer(seq, session, task, id, action, values),
            Intent::InboxFlowAnswer {
                seq,
                session,
                run,
                node,
                step,
                text,
            } => self.submit_inbox_flow_answer(seq, session, run, node, step, text),
            Intent::InboxDecide { seq, id, decision } => {
                self.submit_inbox_decide(seq, id, decision)
            }
            Intent::InboxDismissError(seq) => self.board.inbox.dismiss_error(seq),
            intent => self.navigate_board(intent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_work_and_new_comments_are_not_failures() {
        for kind in [
            "WorkflowCompleted",
            "WorkflowQuestion",
            "ArtifactCommented",
            "unknown",
        ] {
            assert!(category(kind).2 != Category::Problem);
        }
        for kind in [
            "TaskFailed",
            "TaskInterrupted",
            "WorkflowFailed",
            "FileWriteFailed",
        ] {
            assert!(category(kind).2 == Category::Problem);
        }
    }

    const NOW: i64 = 1_700_000_000;

    fn custom(amount: &str, unit: LaterUnit) -> LaterCustom {
        LaterCustom {
            seq: 4,
            hours: amount.into(),
            unit,
            error: String::new(),
        }
    }

    #[test]
    fn later_custom_counts_the_amount_in_the_chosen_unit() {
        assert_eq!(
            custom("4", LaterUnit::Hours).validate(NOW),
            Ok(NOW + 4 * 3_600)
        );
        assert_eq!(
            custom("2", LaterUnit::Days).validate(NOW),
            Ok(NOW + 2 * 86_400)
        );
        assert_eq!(
            custom("30", LaterUnit::Days).validate(NOW),
            Ok(NOW + 720 * 3_600)
        );
        assert_eq!(
            custom("720", LaterUnit::Hours).validate(NOW),
            Ok(NOW + 720 * 3_600)
        );
    }

    #[test]
    fn later_custom_echoes_the_deadline_and_names_the_reason() {
        assert_eq!(
            custom("4", LaterUnit::Hours).preview(NOW),
            Ok(until_text(NOW + 4 * 3_600, NOW))
        );
        assert_eq!(
            custom("2", LaterUnit::Days).preview(NOW),
            Ok("2 天后".into())
        );
        assert_eq!(
            custom("", LaterUnit::Hours).validate(NOW),
            Err("请先填写数值。".into())
        );
        assert_eq!(
            custom("abc", LaterUnit::Hours).validate(NOW),
            Err("「abc」不是整数，请填写数字。".into())
        );
        assert_eq!(
            custom("0", LaterUnit::Hours).validate(NOW),
            Err("数值至少为 1 小时。".into())
        );
        assert_eq!(
            custom("721", LaterUnit::Hours).validate(NOW),
            Err("721 小时 超过 720 小时上限。".into())
        );
        assert_eq!(
            custom("31", LaterUnit::Days).validate(NOW),
            Err("31 天 超过 720 小时上限。".into())
        );
        assert_eq!(
            custom("4", LaterUnit::Hours).validate(0),
            Err("服务器时间尚未就绪，请稍后重试。".into())
        );
        assert_eq!(LaterUnit::Hours.hint(), "请输入 1 到 720 之间的小时数。");
        assert_eq!(LaterUnit::Days.hint(), "请输入 1 到 30 之间的天数。");
    }

    #[test]
    fn narrow_inbox_title_folds_both_counts() {
        assert_eq!(inbox_counts_title(0, 0), "");
        assert_eq!(inbox_counts_title(3, 0), "3 未读");
        assert_eq!(inbox_counts_title(0, 2), "2 稍后");
        assert_eq!(inbox_counts_title(3, 2), "3 未读 · 2 稍后");
    }
}
