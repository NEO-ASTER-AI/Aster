mod inbox_keys;

use crate::*;
use aster_protocol::{
    AgentQuestion, Choice, Field, FieldKind, FlowRun, QuestionAction, QuestionForm,
};
use cpui_test::{Harness, Role, Setup};
use std::collections::BTreeSet;

fn card(id: &str, state: &str, current_task: Option<&str>) -> Card {
    Card {
        session: Session {
            id: id.into(),
            title: format!("Session {id}"),
            agent: "CLI".into(),
            archived: false,
            project: None,
            worktree: None,
        },
        parent: None,
        origin: "user".into(),
        state: state.into(),
        queued: 0,
        pending: 0,
        turns: 1,
        paused: false,
        pinned: false,
        questions: 0,
        question_run: None,
        artifacts: 0,
        active_workflows: 0,
        idle: state == "idle" || state == "completed" || state == "failed" || state == "cancelled",
        current_task: current_task.map(str::to_owned),
        updated: 0,
        preview: "preview".into(),
    }
}

fn overview_app(
    role: aster_protocol::Role,
    online: bool,
    cards: Vec<Card>,
) -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (sender, receiver) = mpsc::channel(16);
    app.actions = sender;
    app.page = Page::Overview;
    app.view.role = role;
    app.view.version = if online { "test".into() } else { String::new() };
    app.view.agents = vec!["CLI".into()];
    app.view.sessions = cards.iter().map(|card| card.session.clone()).collect();
    app.view.cards = cards;
    (app, receiver)
}

/// Mirrors the shared sheet shell: switcher above the page, dialogs on top.
struct OverviewApp(Desktop);

impl cpui::App for OverviewApp {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        self.0.overview_inbox_switcher(ui);
        match self.0.page {
            Page::Overview => self.0.overview(ui),
            Page::Inbox => self.0.inbox(ui),
            _ => (),
        }
        self.0.board_dialogs(ui);
    }
}

fn overview_shell(app: Desktop) -> Harness<OverviewApp> {
    Harness::with(Setup::new().size(1240, 820), OverviewApp(app))
}

fn click_shell_label(window: &mut Harness<OverviewApp>, name: &str) {
    let point = window.get(Role::Label, name).center();
    window.click_at(point);
    window.frame();
}

fn project_card(id: &str, project: Option<&str>) -> Card {
    let mut item = card(id, "completed", None);
    item.session.project = project.map(str::to_owned);
    item
}

#[test]
fn overview_management_requires_runnable_role_online_and_current_task() {
    let running = card("run", "running", Some("task-1"));
    for (role, online, expected) in [
        (aster_protocol::Role::Viewer, true, false),
        (aster_protocol::Role::Operator, false, false),
        (aster_protocol::Role::Operator, true, true),
    ] {
        let (app, _) = overview_app(role, online, vec![running.clone()]);
        let window = Harness::with(Setup::new().size(1240, 820), app);
        assert_eq!(
            window.find(Role::Button, "停止").is_some(),
            expected,
            "{} online={online} stop visibility",
            role.name()
        );
        assert_eq!(
            window.find(Role::Button, "归档").is_some(),
            expected,
            "{} online={online} archive visibility",
            role.name()
        );
    }

    let legacy = card("legacy", "running", None);
    let (app, _) = overview_app(aster_protocol::Role::Operator, true, vec![legacy]);
    let window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(
        window.find(Role::Button, "停止").is_none(),
        "an older Server without current_task must hide stop"
    );
    assert!(window.find(Role::Button, "归档").is_some());
}

#[test]
fn overview_stop_is_only_shown_for_running_with_current_task() {
    for (state, current_task, expected) in [
        ("running", Some("task-1"), true),
        ("running", None, false),
        ("queued", Some("task-1"), false),
        ("cancelling", Some("task-1"), false),
        ("completed", Some("task-1"), false),
        ("idle", None, false),
    ] {
        let (app, _) = overview_app(
            aster_protocol::Role::Operator,
            true,
            vec![card("s", state, current_task)],
        );
        let window = Harness::with(Setup::new().size(1240, 820), app);
        assert_eq!(
            window.find(Role::Button, "停止").is_some(),
            expected,
            "state={state} current_task={current_task:?}"
        );
    }
}

#[test]
fn overview_stop_confirmation_sends_cancel_only_for_the_snapshotted_task() {
    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("s1", "running", Some("task-1"))],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "停止");
    window.frame();
    assert!(window.find(Role::Button, "确认停止").is_some());
    assert!(
        window
            .find(
                Role::Label,
                "将停止“Session s1”当前运行的任务。已产生的文件改动会保留；排队任务会保留，是否继续由队列状态决定。"
            )
            .is_some()
    );
    assert!(actions.try_recv().is_err());
    window.click(Role::Button, "确认停止");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Cancel { id })) if id == "task-1"
    ));
    assert!(actions.try_recv().is_err());
    window.frame();
    assert!(window.find(Role::Button, "确认停止").is_none());
}

#[test]
fn overview_stop_stale_snapshot_does_not_cancel_a_new_task_and_refreshes() {
    for (label, replacement) in [
        ("task changed", vec![card("s1", "running", Some("task-2"))]),
        (
            "session changed",
            vec![card("s2", "running", Some("task-1"))],
        ),
        (
            "task completed",
            vec![card("s1", "completed", Some("task-1"))],
        ),
    ] {
        let (app, mut actions) = overview_app(
            aster_protocol::Role::Operator,
            true,
            vec![card("s1", "running", Some("task-1"))],
        );
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "停止");
        window.frame();
        window.app.view.sessions = replacement
            .iter()
            .map(|card| card.session.clone())
            .collect();
        window.app.view.cards = replacement;
        window.frame();
        assert!(
            window
                .find(
                    Role::Label,
                    "任务或会话状态已变化，无法按原快照停止。请关闭后核对最新状态。"
                )
                .is_some(),
            "{label}"
        );
        window.click(Role::Button, "确认停止");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Refresh)),
            "{label} should refresh"
        );
        assert!(
            actions.try_recv().is_err(),
            "{label} must not cancel a new task"
        );
        assert!(window.app.error.contains("状态已变化"), "{label}");
    }
}

#[test]
fn overview_stop_dialog_blocks_when_role_or_connection_changes() {
    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("s1", "running", Some("task-1"))],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "停止");
    window.frame();
    window.app.view.role = aster_protocol::Role::Viewer;
    window.frame();
    assert!(window.get(Role::Button, "确认停止").node.is_disabled());
    window.click(Role::Button, "确认停止");
    assert!(actions.try_recv().is_err());
    assert!(
        window
            .find(Role::Label, "当前角色或连接状态不允许停止任务。")
            .is_some()
    );

    window.app.view.role = aster_protocol::Role::Operator;
    window.app.view.version.clear();
    window.frame();
    assert!(window.get(Role::Button, "确认停止").node.is_disabled());
    window.click(Role::Button, "确认停止");
    assert!(actions.try_recv().is_err());
}

#[test]
fn overview_archive_confirmation_explains_effects_and_sends_archive_when_idle() {
    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("idle", "completed", None)],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "归档");
    window.frame();
    assert!(
        window
            .find(
                Role::Label,
                "归档后将取消置顶、禁用 routines，并可在归档页恢复。"
            )
            .is_some()
    );
    let confirm = window.get(Role::Button, "确认归档");
    assert!(!confirm.node.is_disabled());
    assert!(actions.try_recv().is_err());
    window.click(Role::Button, "确认归档");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Archive { session, archived: true })) if session == "idle"
    ));
    assert!(actions.try_recv().is_err());
}

#[test]
fn overview_archive_confirmation_is_disabled_unless_clearly_idle() {
    for (state, queued, pending, questions) in [
        ("running", 0, 0, 0),
        ("queued", 1, 0, 0),
        ("cancelling", 0, 0, 0),
        ("completed", 1, 0, 0),
        ("completed", 0, 1, 0),
        ("completed", 0, 0, 1),
    ] {
        let mut busy = card("busy", state, Some("task-1"));
        busy.queued = queued;
        busy.pending = pending;
        busy.questions = questions;
        let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, vec![busy]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "归档");
        window.frame();
        assert!(
            window.get(Role::Button, "确认归档").node.is_disabled(),
            "state={state} queued={queued} pending={pending} questions={questions}"
        );
        window.click(Role::Button, "确认归档");
        assert!(actions.try_recv().is_err());
    }
}

#[test]
fn overview_archive_waits_for_active_or_paused_workflows() {
    let mut busy = card("flow", "completed", None);
    busy.active_workflows = 1;
    let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, vec![busy]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "归档");
    window.frame();
    assert!(window.get(Role::Button, "确认归档").node.is_disabled());
    assert!(
        window
            .find(
                Role::Label,
                "会话仍有任务、审批、提问或进行中/已暂停的工作流，当前不能归档。请先在工作室处理后再试。"
            )
            .is_some()
    );
    window.click(Role::Button, "确认归档");
    assert!(actions.try_recv().is_err());
}

#[test]
fn overview_archive_stale_snapshot_cannot_confirm() {
    for (label, replacement) in [
        ("became busy", vec![card("idle", "running", Some("task-1"))]),
        ("session replaced", vec![card("other", "completed", None)]),
        ("session archived", {
            let mut archived = card("idle", "completed", None);
            archived.session.archived = true;
            vec![archived]
        }),
    ] {
        let (app, mut actions) = overview_app(
            aster_protocol::Role::Operator,
            true,
            vec![card("idle", "completed", None)],
        );
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "归档");
        window.frame();
        window.app.view.sessions = replacement
            .iter()
            .map(|card| card.session.clone())
            .collect();
        window.app.view.cards = replacement;
        window.frame();
        assert!(
            window.get(Role::Button, "确认归档").node.is_disabled(),
            "{label}"
        );
        window.click(Role::Button, "确认归档");
        assert!(actions.try_recv().is_err(), "{label}");
    }
}

#[test]
fn overview_archive_idle_uses_all_filtered_pages_and_dispatches_one_batch() {
    let mut cards: Vec<_> = (0..14)
        .map(|index| {
            let mut item = card(&format!("idle-{index:02}"), "completed", None);
            item.session.project = Some("north".into());
            item.pinned = true;
            item.preview = "needle".into();
            item
        })
        .collect();
    let mut busy = card("busy", "running", Some("task-busy"));
    busy.session.project = Some("north".into());
    busy.pinned = true;
    busy.preview = "needle".into();
    cards.push(busy);

    let mut other_agent = card("other-agent", "completed", None);
    other_agent.session.project = Some("north".into());
    other_agent.session.agent = "Other".into();
    other_agent.pinned = true;
    other_agent.preview = "needle".into();
    cards.push(other_agent);
    let mut other_project = card("other-project", "completed", None);
    other_project.session.project = Some("south".into());
    other_project.pinned = true;
    other_project.preview = "needle".into();
    cards.push(other_project);
    let mut not_pinned = card("not-pinned", "completed", None);
    not_pinned.session.project = Some("north".into());
    not_pinned.preview = "needle".into();
    cards.push(not_pinned);
    let mut wrong_query = card("wrong-query", "completed", None);
    wrong_query.session.project = Some("north".into());
    wrong_query.pinned = true;
    wrong_query.preview = "different".into();
    cards.push(wrong_query);
    let mut archived = card("archived", "completed", None);
    archived.session.project = Some("north".into());
    archived.session.archived = true;
    archived.pinned = true;
    archived.preview = "needle".into();
    cards.push(archived);

    let (mut app, mut actions) = overview_app(aster_protocol::Role::Operator, true, cards);
    app.project = "north".into();
    app.view.agents = vec!["CLI".into(), "Other".into()];
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["CLI".into(), "Other".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["CLI".into()],
        },
    ];
    let mut window = Harness::with(Setup::new().size(1400, 1000), app);
    window.click(Role::Tab, "已置顶");
    let query = window.only(Role::TextInput).center();
    window.click_at(query);
    window.type_text("needle");
    window.frame();
    let agent = window.only(Role::ComboBox).center();
    window.click_at(agent);
    window.click(Role::ListBoxOption, "CLI");
    window.frame();

    window.click(Role::Button, "归档空闲会话");
    window.frame();
    assert!(
        window
            .find(Role::Label, "将归档 14 个空闲会话，排除 1 个非空闲会话。")
            .is_some()
    );
    let titles = (0..5)
        .map(|index| format!("“Session idle-{index:02}”"))
        .collect::<Vec<_>>()
        .join("、");
    let titles = format!("{titles} 等 14 个");
    assert!(window.find(Role::Label, &titles).is_some());
    assert!(actions.try_recv().is_err());

    // A double click must not duplicate the batch after the dialog closes.
    window.double_click(Role::Button, "确认归档");
    let expected = (0..14)
        .map(|index| {
            (
                format!("idle-{index:02}"),
                format!("Session idle-{index:02}"),
            )
        })
        .collect::<Vec<_>>();
    match actions.try_recv() {
        Ok(Action::ArchiveBatch(sessions)) => assert_eq!(sessions, expected),
        _ => panic!("expected one archive batch"),
    }
    // The second click of the double click may land on the row beneath the closed dialog.
    while let Ok(action) = actions.try_recv() {
        assert!(
            !matches!(action, Action::ArchiveBatch(_)),
            "a double click must not duplicate the batch"
        );
    }
    assert!(window.app.notice.is_empty());
}

#[test]
fn overview_archive_idle_over_channel_capacity_still_dispatches_one_exact_batch() {
    for count in [25, 26] {
        let expected = (0..count)
            .map(|index| {
                (
                    format!("idle-{index:02}"),
                    format!("Session idle-{index:02}"),
                )
            })
            .collect::<Vec<_>>();
        let cards = expected
            .iter()
            .map(|(id, _)| card(id, "completed", None))
            .collect();
        let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, cards);
        let width = if count == 26 { 500 } else { 1240 };
        let mut window = Harness::with(Setup::new().size(width, 900), app);
        assert!(window.find(Role::Button, "已归档").is_some());
        window.click(Role::Button, "归档空闲会话");
        window.frame();
        window.click(Role::Button, "确认归档");
        match actions.try_recv() {
            Ok(Action::ArchiveBatch(sessions)) => assert_eq!(sessions, expected),
            _ => panic!("expected one archive batch for {count} sessions"),
        }
        assert!(
            actions.try_recv().is_err(),
            "{count} sessions must produce only one action"
        );
        assert!(window.app.notice.is_empty());
    }
}

#[test]
fn overview_archive_idle_stale_target_aborts_whole_batch_and_refreshes() {
    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![
            card("idle-1", "completed", None),
            card("idle-2", "idle", None),
            card("idle-3", "failed", None),
        ],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "归档空闲会话");
    window.frame();
    assert!(actions.try_recv().is_err());

    window.app.view.cards[1].state = "running".into();
    window.app.view.cards[1].current_task = Some("new-task".into());
    window.frame();
    assert!(
        window
            .find(
                Role::Label,
                "有目标会话已归档、移除或不再空闲；确认将取消整批操作并刷新。"
            )
            .is_some()
    );
    assert!(!window.get(Role::Button, "确认归档").node.is_disabled());
    window.click(Role::Button, "确认归档");
    assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
    assert!(
        actions.try_recv().is_err(),
        "a stale target must prevent every archive request"
    );
    assert!(window.app.error.contains("状态已变化"));
}

#[test]
fn overview_archive_idle_requires_online_runnable_role_at_entry_and_confirmation() {
    for (role, online) in [
        (aster_protocol::Role::Viewer, true),
        (aster_protocol::Role::Operator, false),
    ] {
        let (app, mut actions) = overview_app(role, online, vec![card("idle", "completed", None)]);
        let window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Button, "归档空闲会话").is_none());
        assert!(actions.try_recv().is_err());
    }

    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("idle", "completed", None)],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "归档空闲会话");
    window.frame();
    window.app.view.role = aster_protocol::Role::Viewer;
    window.frame();
    assert!(window.get(Role::Button, "确认归档").node.is_disabled());
    window.click(Role::Button, "确认归档");
    assert!(actions.try_recv().is_err());

    window.app.view.role = aster_protocol::Role::Operator;
    window.app.view.version.clear();
    window.frame();
    assert!(window.get(Role::Button, "确认归档").node.is_disabled());
    window.click(Role::Button, "确认归档");
    assert!(actions.try_recv().is_err());
}

#[test]
fn archive_batch_results_report_actual_counts_and_cap_failed_titles() {
    let Update::Success(message) = background::archive_batch_result(26, &[]) else {
        panic!("an empty failure list must report success")
    };
    assert_eq!(message, "已归档 26 个会话。");

    let failed = ["Alpha", "Beta", "Gamma", "Delta"]
        .map(str::to_owned)
        .to_vec();
    let Update::Error(message) = background::archive_batch_result(22, &failed) else {
        panic!("failures must not produce a success notice")
    };
    assert!(message.contains("成功 22 个，失败 4 个"));
    assert!(message.contains("“Alpha”、“Beta”、“Gamma” 等 4 个"));
    assert!(!message.contains("Delta"));

    let Update::Error(message) = background::archive_batch_result(0, &failed[..1]) else {
        panic!("a wholly failed batch must report an error")
    };
    assert!(message.contains("成功 0 个，失败 1 个"));
    assert!(message.contains("“Alpha”"));
}

#[test]
fn cancel_and_archive_picked_batch_results_report_actual_counts() {
    let Update::Success(message) = background::cancel_batch_result(2, &[]) else {
        panic!("an empty cancel failure list must report success")
    };
    assert_eq!(message, "已停止 2 个任务。");
    let Update::Error(message) = background::cancel_batch_result(1, &["s2".into()]) else {
        panic!("cancel failures must not produce a success notice")
    };
    assert!(message.contains("成功 1 项，失败 1 项"));
    let Update::Error(message) = background::cancel_batch_result(0, &["s1".into()]) else {
        panic!("a wholly failed cancel batch must report an error")
    };
    assert!(message.contains("成功 0 项，失败 1 项"));

    let Update::Success(message) = background::archive_picked_result(3, &[]) else {
        panic!("an empty archive failure list must report success")
    };
    assert_eq!(message, "已归档 3 个会话。");
    let Update::Error(message) = background::archive_picked_result(2, &["s1".into(), "s3".into()])
    else {
        panic!("archive failures must not produce a success notice")
    };
    assert!(message.contains("成功 2 个，失败 2 个"));
}

#[test]
fn cancel_and_archive_400_errors_are_specific_and_refresh() {
    let (cancel, refresh) = background::action_error(
        &Call::Cancel {
            id: "task-1".into(),
        },
        "HTTP status client error (400 Bad Request)",
    )
    .unwrap();
    assert!(refresh);
    assert!(cancel.contains("停止任务未完成"));
    assert!(cancel.contains("状态已变化"));

    let (archive, refresh) = background::action_error(
        &Call::Archive {
            session: "s1".into(),
            archived: true,
        },
        "HTTP status client error (400 Bad Request)",
    )
    .unwrap();
    assert!(refresh);
    assert!(archive.contains("归档未完成"));
    assert!(archive.contains("worktree 终端"));

    assert!(
        background::action_error(
            &Call::Pin {
                session: "s1".into(),
                pinned: true
            },
            "400 "
        )
        .is_none()
    );
    assert!(
        background::action_error(
            &Call::Cancel {
                id: "task-1".into()
            },
            "500 "
        )
        .is_none()
    );
}

fn notice(seq: i64, title: &str, kind: &str, seen: bool, waiting: bool) -> Notice {
    Notice {
        seq,
        session: format!("session-{seq}"),
        title: title.into(),
        kind: kind.into(),
        created: 0,
        seen,
        waiting,
        reference: None,
        version: None,
        snooze_until: None,
    }
}

fn inbox_snapshot(
    role: aster_protocol::Role,
    online: bool,
    notices: Vec<Notice>,
    cards: Vec<Card>,
) -> View {
    View {
        role,
        version: if online { "test".into() } else { String::new() },
        agents: vec!["CLI".into()],
        sessions: cards.iter().map(|card| card.session.clone()).collect(),
        cards,
        notices,
        ..View::default()
    }
}

fn inbox_app(
    role: aster_protocol::Role,
    online: bool,
    notices: Vec<Notice>,
    cards: Vec<Card>,
) -> (Desktop, mpsc::Receiver<Action>) {
    let (mut app, actions) = overview_app(role, online, cards);
    app.view.notices = notices;
    app.page = Page::Inbox;
    (app, actions)
}

fn inbox_app_with_updates(
    role: aster_protocol::Role,
    online: bool,
    notices: Vec<Notice>,
    cards: Vec<Card>,
) -> (Desktop, mpsc::Receiver<Action>, mpsc::Sender<Update>) {
    let (mut app, actions) = inbox_app(role, online, notices, cards);
    let (tx, rx) = mpsc::channel(16);
    app.updates = rx;
    (app, actions, tx)
}

fn click_label(window: &mut Harness<Desktop>, name: &str) {
    let point = window.get(Role::Label, name).center();
    window.click_at(point);
    window.frame();
}

fn click_top_button(window: &mut Harness<Desktop>, name: &str) {
    let mut buttons: Vec<_> = window
        .all(Role::Button)
        .into_iter()
        .filter(|button| button.name() == Some(name))
        .collect();
    buttons.sort_by(|a, b| a.center().1.total_cmp(&b.center().1));
    let point = buttons.first().expect("button").center();
    window.click_at(point);
    window.frame();
}

fn click_detail_button(window: &mut Harness<Desktop>, name: &str) {
    let target = window
        .all(Role::Button)
        .into_iter()
        .filter(|button| button.name() == Some(name))
        .max_by(|a, b| a.center().0.total_cmp(&b.center().0))
        .expect("detail button");
    window.click_at(target.center());
    window.frame();
}

fn loaded(outcome: inbox::Loaded) -> inbox::Outcome {
    inbox::Outcome::Loaded(Box::new(outcome))
}

fn inbox_update(seq: i64, epoch: u64, outcome: inbox::Outcome) -> Update {
    Update::Inbox(Box::new(inbox::Message {
        seq,
        epoch,
        outcome,
    }))
}

fn recv_inbox(actions: &mut mpsc::Receiver<Action>) -> inbox::Request {
    match actions.try_recv().expect("action") {
        Action::Inbox(request) => *request,
        _ => panic!("expected Inbox"),
    }
}

fn question_form(message: &str, fields: Vec<Field>) -> QuestionForm {
    QuestionForm {
        message: message.into(),
        fields,
    }
}

fn select_field() -> Field {
    Field {
        key: "scope".into(),
        label: "Scope".into(),
        description: String::new(),
        kind: FieldKind::Select,
        required: true,
        free_text: false,
        options: vec![Choice {
            value: "both".into(),
            label: "Both".into(),
            hint: String::new(),
        }],
        min: None,
        max: None,
        initial: vec!["both".into()],
    }
}

fn text_field() -> Field {
    Field {
        key: "answer".into(),
        label: "Answer".into(),
        description: String::new(),
        kind: FieldKind::Text,
        required: true,
        free_text: false,
        options: vec![],
        min: None,
        max: None,
        initial: vec![],
    }
}

fn agent_question(id: &str, message: &str, fields: Vec<Field>) -> AgentQuestion {
    AgentQuestion {
        id: id.into(),
        agent: "CLI".into(),
        form: question_form(message, fields),
        state: "pending".into(),
    }
}

fn flow_run(
    id: &str,
    session: &str,
    state: &str,
    paused: bool,
    node: Option<&str>,
    question: Option<&str>,
) -> FlowRun {
    FlowRun {
        id: id.into(),
        session: session.into(),
        flow: "flow".into(),
        name: "Inbox".into(),
        node: node.map(str::to_owned),
        state: state.into(),
        paused,
        task: None,
        approval: None,
        question: question.map(str::to_owned),
        question_step: None,
        output: String::new(),
        error: None,
        updated: 0,
    }
}

fn pending_approval(id: &str, session: &str, details: &str) -> Approval {
    Approval {
        id: id.into(),
        session: session.into(),
        kind: "file_write".into(),
        details: details.into(),
        state: "pending".into(),
        decision: None,
    }
}

#[test]
fn inbox_direct_agent_question_loads_answers_marks_read_and_advances() {
    let mut first = notice(5, "Question 5", "AgentQuestion", false, true);
    first.reference = Some("q-5".into());
    let mut second = notice(4, "Question 4", "AgentQuestion", false, true);
    second.reference = Some("q-4".into());
    let third = notice(3, "Done 3", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![first, second, third],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 5,
            epoch: 1,
            target: inbox::Target::AgentQuestion { session, reference },
        } => {
            assert_eq!(session, "session-5");
            assert_eq!(reference, "q-5");
        }
        other => panic!("unexpected {other:?}"),
    }

    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            99,
            loaded(inbox::Loaded::AgentQuestion(Ok(view.clone()))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Continue?").is_none());

    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Continue?").is_some());
    assert!(!window.get(Role::Button, "发送回答").node.is_disabled());
    window.click(Role::Button, "发送回答");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion {
            seq: 5,
            epoch: 2,
            session,
            task,
            id,
            action,
            values,
        } => {
            assert_eq!(session, "session-5");
            assert_eq!(task, "task-5");
            assert_eq!(id, "q-5");
            assert_eq!(action, QuestionAction::Accept);
            assert_eq!(values.get("scope"), Some(&vec!["both".to_string()]));
        }
        other => panic!("unexpected {other:?}"),
    }

    updates
        .try_send(inbox_update(5, 1, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(actions.try_recv().is_err());

    updates
        .try_send(inbox_update(5, 2, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(!window.app.board.inbox.question_drafts.contains_key(&5));
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 5, seen: true }))
    ));
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 4,
            epoch: 3,
            target: inbox::Target::AgentQuestion { session, reference },
        } => {
            assert_eq!(session, "session-4");
            assert_eq!(reference, "q-4");
        }
        other => panic!("unexpected {other:?}"),
    }

    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 5,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
}

#[test]
fn later_direct_answer_keeps_item_in_later_instead_of_returning_to_active() {
    let mut question = snoozed(
        5,
        "Question 5",
        "AgentQuestion",
        false,
        true,
        LATER_NOW + 3600,
    );
    question.reference = Some("q-5".into());
    let next = snoozed(
        2,
        "Later 2",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 7200,
    );
    let active = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![active],
        vec![question, next],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 5,
            epoch: 1,
            target: inbox::Target::AgentQuestion { session, reference },
        } => {
            assert_eq!(session, "session-5");
            assert_eq!(reference, "q-5");
        }
        other => panic!("unexpected {other:?}"),
    }
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "发送回答");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion {
            seq: 5, epoch: 2, ..
        } => (),
        other => panic!("unexpected {other:?}"),
    }

    updates
        .try_send(inbox_update(5, 2, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert!(actions.try_recv().is_err());
    assert_eq!(window.app.board.inbox.selected, Some(2));
    assert!(window.app.board.inbox.later_pending.is_empty());
    assert!(window.app.board.inbox.later_undo.is_none());
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    {
        let view = &window.app.view;
        let inbox = &window.app.board.inbox;
        assert!(
            inbox.snoozed_notices(view).iter().any(|n| n.seq == 5),
            "direct answer must keep the notice in Later"
        );
        assert!(
            inbox.active_notices(view).iter().all(|n| n.seq != 5),
            "direct answer must not move the notice back to active"
        );
    }

    // An old snapshot that still has the Later notice unread cannot clear the
    // read state or move it back into the active list.
    let mut stale = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![notice(4, "Done 4", "TaskCompleted", false, false)],
        vec![
            snoozed(
                5,
                "Question 5",
                "AgentQuestion",
                false,
                false,
                LATER_NOW + 3600,
            ),
            snoozed(
                2,
                "Later 2",
                "TaskCompleted",
                false,
                false,
                LATER_NOW + 7200,
            ),
        ],
    );
    stale.cursor = 1;
    updates.try_send(Update::Snapshot(Box::new(stale))).unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.view.snoozed.iter().any(|n| n.seq == 5));
    assert!(window.find(Role::Label, "Question 5").is_some());

    updates.try_send(Update::InboxAck).unwrap();
    let mut handled = snoozed(
        5,
        "Question 5",
        "AgentQuestion",
        true,
        false,
        LATER_NOW + 3600,
    );
    handled.waiting = false;
    let mut fresh = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![notice(4, "Done 4", "TaskCompleted", false, false)],
        vec![
            handled,
            snoozed(
                2,
                "Later 2",
                "TaskCompleted",
                false,
                false,
                LATER_NOW + 7200,
            ),
        ],
    );
    fresh.cursor = 2;
    updates.try_send(Update::Snapshot(Box::new(fresh))).unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));
    {
        let view = &window.app.view;
        let inbox = &window.app.board.inbox;
        assert!(inbox.snoozed_notices(view).iter().any(|n| n.seq == 5));
        assert!(inbox.active_notices(view).iter().all(|n| n.seq != 5));
    }
}

#[test]
fn inbox_direct_agent_question_failure_keeps_draft_and_reconciles() {
    let mut first = notice(5, "Question 5", "AgentQuestion", false, true);
    first.reference = Some("q-5".into());
    let second = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![first, second],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    recv_inbox(&mut actions);
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "What now?", vec![text_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view.clone()))),
        ))
        .unwrap();
    window.frame();
    let input = window.only(Role::TextInput).center();
    window.click_at(input);
    window.type_text("keep me");
    window.frame();
    window.click(Role::Button, "发送回答");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion {
            epoch: 2, values, ..
        } => {
            assert_eq!(values.get("answer"), Some(&vec!["keep me".to_string()]));
        }
        other => panic!("unexpected {other:?}"),
    }

    updates
        .try_send(inbox_update(
            5,
            2,
            inbox::Outcome::Written(Err("回答未提交。".into())),
        ))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(
        window
            .app
            .board
            .inbox
            .handling_errors
            .get(&5)
            .is_some_and(|message| message.contains("回答未提交"))
    );
    assert_eq!(
        window
            .app
            .board
            .inbox
            .question_drafts
            .get(&5)
            .unwrap()
            .answers()
            .get("answer"),
        Some(&vec!["keep me".to_string()])
    );
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 5, epoch: 3, ..
        } => (),
        other => panic!("unexpected {other:?}"),
    }
    assert!(actions.try_recv().is_err());

    updates
        .try_send(inbox_update(
            5,
            3,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    assert_eq!(
        window
            .app
            .board
            .inbox
            .handling_errors
            .get(&5)
            .map(String::as_str),
        Some("回答未提交。")
    );
    assert!(window.find(Role::Label, "回答未提交。").is_some());
    assert!(!window.get(Role::Button, "发送回答").node.is_disabled());
    window.click(Role::Button, "发送回答");
    window.frame();
    assert!(!window.app.board.inbox.handling_errors.contains_key(&5));
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion {
            epoch: 4, values, ..
        } => {
            assert_eq!(values.get("answer"), Some(&vec!["keep me".to_string()]));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn inbox_write_error_survives_reload_and_clears_on_close_or_switch() {
    let mut first = notice(5, "Question 5", "AgentQuestion", false, true);
    first.reference = Some("q-5".into());
    let second = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![first, second],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    let load_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            load_epoch,
            loaded(inbox::Loaded::AgentQuestion(Ok(view.clone()))),
        ))
        .unwrap();
    window.frame();

    window.click(Role::Button, "发送回答");
    window.frame();
    let answer_epoch = match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            answer_epoch,
            inbox::Outcome::Written(Err("回答未提交。".into())),
        ))
        .unwrap();
    window.frame();
    let reload_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            reload_epoch,
            loaded(inbox::Loaded::AgentQuestion(Ok(view.clone()))),
        ))
        .unwrap();
    window.frame();
    assert_eq!(
        window
            .app
            .board
            .inbox
            .handling_errors
            .get(&5)
            .map(String::as_str),
        Some("回答未提交。")
    );
    assert!(window.find(Role::Label, "回答未提交。").is_some());

    window.click(Role::Button, "关闭");
    window.frame();
    assert!(window.app.board.inbox.handling_errors.is_empty());
    assert!(window.find(Role::Label, "回答未提交。").is_none());

    window.click(Role::Button, "发送回答");
    window.frame();
    let answer_epoch = match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            answer_epoch,
            inbox::Outcome::Written(Err("回答未提交。".into())),
        ))
        .unwrap();
    window.frame();
    let reload_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            reload_epoch,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.handling_errors.contains_key(&5));
    assert!(window.find(Role::Label, "回答未提交。").is_some());

    click_label(&mut window, "Done 4");
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.app.board.inbox.handling_errors.is_empty());
    assert!(window.find(Role::Label, "回答未提交。").is_none());
}

#[test]
fn inbox_direct_write_keeps_completed_submission_when_followup_read_dispatch_fails() {
    use super::activity::LoadState;
    for full in [false, true] {
        let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
        question.reference = Some("q-5".into());
        let done = notice(4, "Done 4", "TaskCompleted", false, false);
        let (app, mut actions, updates) = inbox_app_with_updates(
            aster_protocol::Role::Operator,
            true,
            vec![question, done],
            vec![],
        );
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Question 5");
        match recv_inbox(&mut actions) {
            inbox::Request::Load {
                seq: 5, epoch: 1, ..
            } => (),
            other => panic!("unexpected {other:?}"),
        }
        let view = inbox::AgentQuestionView {
            session: "session-5".into(),
            task: "task-5".into(),
            question: agent_question("q-5", "Continue?", vec![select_field()]),
        };
        updates
            .try_send(inbox_update(
                5,
                1,
                loaded(inbox::Loaded::AgentQuestion(Ok(view))),
            ))
            .unwrap();
        window.frame();
        window.click(Role::Button, "发送回答");
        window.frame();
        match recv_inbox(&mut actions) {
            inbox::Request::AnswerQuestion {
                seq: 5, epoch: 2, ..
            } => (),
            other => panic!("unexpected {other:?}"),
        }

        let _hold = break_action_channel(&mut window.app, full);
        updates
            .try_send(inbox_update(5, 2, inbox::Outcome::Written(Ok(()))))
            .unwrap();
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} mark read error"
        );
        assert!(
            window.app.board.inbox.submitting.is_none(),
            "full={full} submitting"
        );
        assert_eq!(window.app.board.inbox.selected, Some(4), "full={full}");
        assert!(
            !window.app.board.inbox.loaded.contains_key(&5),
            "full={full} loaded"
        );
        assert!(
            !matches!(
                window.app.board.inbox.loaded.get(&5),
                Some(LoadState::Ready(_))
            ),
            "full={full}"
        );
        assert!(
            !window.app.board.inbox.question_drafts.contains_key(&5),
            "full={full} draft"
        );
        assert!(
            window.app.board.inbox.handling_errors.is_empty(),
            "full={full}"
        );
        assert!(
            window.app.board.inbox.pending.is_empty(),
            "full={full} pending"
        );
        assert!(window.app.board.inbox.undo.is_none(), "full={full} undo");
        assert_eq!(window.app.board.inbox.writes, 0, "full={full} writes");
        assert!(
            window.find(Role::Label, "正在提交").is_none(),
            "full={full}"
        );
        assert!(
            window.find(Role::Button, "发送回答").is_none(),
            "full={full}"
        );

        // The next Server snapshot after the completed answer reconciles
        // without a stale optimistic read overlay blocking it.
        let mut handled = notice(5, "Question 5", "TaskCompleted", false, false);
        handled.waiting = false;
        let mut fresh = inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![handled, notice(4, "Done 4", "TaskCompleted", false, false)],
            vec![],
        );
        fresh.cursor = 1;
        updates.try_send(Update::Snapshot(Box::new(fresh))).unwrap();
        window.frame();
        assert_eq!(window.app.board.inbox.selected, Some(4), "full={full}");
        assert!(
            window.app.board.inbox.pending.is_empty(),
            "full={full} reconciled pending"
        );
        assert!(has_label(&window, "Done 4"), "full={full}");
    }
}

#[test]
fn inbox_direct_workflow_question_shows_paused_and_blocks_changed_node() {
    let mut first = notice(8, "Run 8", "WorkflowQuestion", false, true);
    first.reference = Some("run-8".into());
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, vec![first], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Run 8");
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 8,
            epoch: 1,
            target: inbox::Target::WorkflowQuestion { session, run },
        } => {
            assert_eq!(session, "session-8");
            assert_eq!(run, "run-8");
        }
        other => panic!("unexpected {other:?}"),
    }
    updates
        .try_send(inbox_update(
            8,
            1,
            loaded(inbox::Loaded::WorkflowQuestion(Ok(
                inbox::WorkflowQuestionView {
                    run: flow_run(
                        "run-8",
                        "session-8",
                        "question",
                        true,
                        Some("ask"),
                        Some("Continue?"),
                    ),
                },
            ))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Continue?").is_some());
    assert!(
        window
            .find(Role::Label, "工作流已暂停，继续后才能回答。")
            .is_some()
    );
    assert!(window.find(Role::Button, "提交回答").is_none());

    // Load the unpaused question and submit it.
    let notice = window
        .app
        .view
        .notices
        .iter()
        .find(|n| n.seq == 8)
        .cloned()
        .unwrap();
    window.app.load_inbox(&notice);
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 8, epoch: 2, ..
        } => (),
        other => panic!("unexpected {other:?}"),
    }
    updates
        .try_send(inbox_update(
            8,
            2,
            loaded(inbox::Loaded::WorkflowQuestion(Ok(
                inbox::WorkflowQuestionView {
                    run: flow_run(
                        "run-8",
                        "session-8",
                        "question",
                        false,
                        Some("ask"),
                        Some("Continue?"),
                    ),
                },
            ))),
        ))
        .unwrap();
    window.frame();
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("yes");
    window.frame();
    assert!(!window.get(Role::Button, "提交回答").node.is_disabled());
    window.click(Role::Button, "提交回答");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerWorkflow {
            seq: 8,
            epoch: 3,
            session,
            run,
            node,
            step: None,
            text,
        } => {
            assert_eq!(session, "session-8");
            assert_eq!(run, "run-8");
            assert_eq!(node, "ask");
            assert_eq!(text, "yes");
        }
        other => panic!("unexpected {other:?}"),
    }

    updates
        .try_send(inbox_update(
            8,
            3,
            inbox::Outcome::Written(Err("等待回答的节点已变化，请刷新后重新核对。".into())),
        ))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(8));
    assert_eq!(
        window
            .app
            .board
            .inbox
            .workflow_drafts
            .get(&8)
            .and_then(|nodes| nodes.get(&("ask".into(), None)))
            .map(String::as_str),
        Some("yes")
    );
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 8, epoch: 4, ..
        } => (),
        other => panic!("unexpected {other:?}"),
    }
    updates
        .try_send(inbox_update(
            8,
            4,
            loaded(inbox::Loaded::WorkflowQuestion(Ok(
                inbox::WorkflowQuestionView {
                    run: flow_run(
                        "run-8",
                        "session-8",
                        "question",
                        false,
                        Some("next"),
                        Some("Next?"),
                    ),
                },
            ))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Next?").is_some());
    assert_eq!(
        window
            .app
            .board
            .inbox
            .handling_errors
            .get(&8)
            .map(String::as_str),
        Some("等待回答的节点已变化，请刷新后重新核对。")
    );
    assert!(
        window
            .find(Role::Label, "等待回答的节点已变化，请刷新后重新核对。")
            .is_some()
    );
    assert!(window.get(Role::Button, "提交回答").node.is_disabled());

    // Oversized input for the new node keeps answering disabled.
    window
        .app
        .board
        .inbox
        .workflow_drafts
        .entry(8)
        .or_default()
        .insert(("next".into(), None), "x".repeat(65537));
    window.frame();
    assert!(window.find(Role::Label, "超出 64 KiB 限制").is_some());
    assert!(window.get(Role::Button, "提交回答").node.is_disabled());
    assert!(actions.try_recv().is_err());
}

fn drain_action_queue(actions: &mut mpsc::Receiver<Action>) {
    while actions.try_recv().is_ok() {}
}

fn load_keyboard_permission(
    window: &mut Harness<Desktop>,
    actions: &mut mpsc::Receiver<Action>,
    updates: &mpsc::Sender<Update>,
    seq: i64,
    details: &str,
) {
    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::NextPending,
    ));
    let mut request = std::iter::from_fn(|| actions.try_recv().ok()).find_map(|action| {
        if let Action::Inbox(request) = action {
            Some(*request)
        } else {
            None
        }
    });
    if request.is_none() {
        window.frame();
        request = Some(recv_inbox(actions));
    }
    let epoch = match request.expect("keyboard load request") {
        inbox::Request::Load {
            seq: actual,
            epoch,
            target: inbox::Target::Permission { .. },
        } => {
            assert_eq!(actual, seq);
            epoch
        }
        other => panic!("unexpected keyboard load {other:?}"),
    };
    updates
        .try_send(inbox_update(
            seq,
            epoch,
            loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                approval: pending_approval(
                    &format!("approval-{seq}"),
                    &format!("session-{seq}"),
                    details,
                ),
            }))),
        ))
        .unwrap();
    window.frame();
    drain_action_queue(actions);
}

#[test]
fn pending_keyboard_decisions_reuse_direct_actions_advance_and_block_duplicates() {
    let notices = vec![
        notice(9, "Third", "PermissionRequested", false, true),
        notice(3, "First", "PermissionRequested", false, true),
        notice(6, "Second", "PermissionRequested", false, true),
    ]
    .into_iter()
    .map(|mut notice| {
        notice.reference = Some(format!("approval-{}", notice.seq));
        notice
    })
    .collect();
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Reviewer, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    load_keyboard_permission(&mut window, &mut actions, &updates, 3, "cargo test");

    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::ApprovePending,
    ));
    let epoch = match recv_inbox(&mut actions) {
        inbox::Request::Decide {
            seq: 3,
            epoch,
            id,
            allow: true,
        } => {
            assert_eq!(id, "approval-3");
            epoch
        }
        other => panic!("unexpected keyboard approval {other:?}"),
    };
    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::ApprovePending,
    ));
    assert!(actions.try_recv().is_err(), "repeat must not double-write");

    updates
        .try_send(inbox_update(3, epoch, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(6));
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 3, seen: true }))
    ));
    let epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 6, epoch, .. } => epoch,
        other => panic!("unexpected next-card load {other:?}"),
    };
    updates
        .try_send(inbox_update(
            6,
            epoch,
            loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                approval: pending_approval("approval-6", "session-6", "cargo check"),
            }))),
        ))
        .unwrap();
    window.frame();
    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::RejectPending,
    ));
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Decide {
            seq: 6,
            id,
            allow: false,
            ..
        } if id == "approval-6"
    ));
}

#[test]
fn pending_keyboard_never_upgrades_persistent_only_choices() {
    let details = r#"{"options":[{"kind":"allow_always","optionId":"always"},{"kind":"reject_always","optionId":"never"}]}"#;
    for modern in [false, true] {
        let mut item = notice(3, "Persistent", "PermissionRequested", false, true);
        item.reference = Some("approval-3".into());
        let (mut app, mut actions, updates) =
            inbox_app_with_updates(aster_protocol::Role::Admin, true, vec![item], vec![]);
        app.view.acp_permission_choices = modern;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        load_keyboard_permission(&mut window, &mut actions, &updates, 3, details);
        for action in [
            pages::shortcuts::Action::ApprovePending,
            pages::shortcuts::Action::RejectPending,
        ] {
            window.shortcut(pages::shortcuts::default_shortcut(action));
            assert!(
                actions.try_recv().is_err(),
                "persistent-only choice must stay explicit (modern={modern})"
            );
        }
    }
}

#[test]
fn pending_keyboard_preserves_role_offline_and_input_layer_boundaries() {
    for role in [aster_protocol::Role::Viewer, aster_protocol::Role::Operator] {
        let mut item = notice(3, "Role", "PermissionRequested", false, true);
        item.reference = Some("approval-3".into());
        let (app, mut actions, updates) = inbox_app_with_updates(role, true, vec![item], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        load_keyboard_permission(&mut window, &mut actions, &updates, 3, "cargo test");
        window.shortcut(pages::shortcuts::default_shortcut(
            pages::shortcuts::Action::ApprovePending,
        ));
        assert!(
            actions.try_recv().is_err(),
            "{} must not decide",
            role.name()
        );
    }

    for guard in [
        "offline", "dialog", "popover", "select", "find", "ime", "settings",
    ] {
        let mut item = notice(3, "Guard", "PermissionRequested", false, true);
        item.reference = Some("approval-3".into());
        let (app, mut actions, updates) =
            inbox_app_with_updates(aster_protocol::Role::Reviewer, true, vec![item], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        load_keyboard_permission(&mut window, &mut actions, &updates, 3, "cargo test");
        match guard {
            "offline" => window.app.offline = true,
            "dialog" => {
                window.shortcut(Shortcut::command('k'));
                drain_action_queue(&mut actions);
            }
            "popover" => {
                window.click(Role::Button, "主机菜单");
                drain_action_queue(&mut actions);
            }
            "select" => {
                window.click_at(window.only(Role::ComboBox).center());
                drain_action_queue(&mut actions);
            }
            "find" => window.app.thread_find_open = true,
            "ime" => {
                window.compose("nihao");
            }
            "settings" => {
                window.shortcut(Shortcut::command(','));
                drain_action_queue(&mut actions);
            }
            _ => unreachable!(),
        }
        window.shortcut(pages::shortcuts::default_shortcut(
            pages::shortcuts::Action::ApprovePending,
        ));
        assert!(
            actions.try_recv().is_err(),
            "{guard} must own input before pending approval"
        );
    }
}

#[test]
fn pending_keyboard_uses_the_exact_modern_acp_once_option() {
    let details = r#"{"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}"#;
    let mut item = notice(3, "ACP", "PermissionRequested", false, true);
    item.reference = Some("approval-3".into());
    let (mut app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Reviewer, true, vec![item], vec![]);
    app.view.acp_permission_choices = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    load_keyboard_permission(&mut window, &mut actions, &updates, 3, details);
    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::ApprovePending,
    ));
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::DecideAcp {
            seq: 3,
            id,
            choice: aster_protocol::AcpDecision::Select {
                kind: aster_protocol::AcpPermissionKind::AllowOnce,
                option_id,
            },
            ..
        } if id == "approval-3" && option_id == "yes"
    ));
}

#[test]
fn inbox_direct_permission_reads_for_operator_and_viewer_and_decides_for_reviewer() {
    for role in [aster_protocol::Role::Operator, aster_protocol::Role::Viewer] {
        let mut notice = notice(6, "Approval 6", "PermissionRequested", false, true);
        notice.reference = Some("approval-6".into());
        let (app, mut actions, updates) = inbox_app_with_updates(role, true, vec![notice], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Approval 6");
        match recv_inbox(&mut actions) {
            inbox::Request::Load {
                seq: 6,
                epoch: 1,
                target: inbox::Target::Permission { session, reference },
            } => {
                assert_eq!(session, "session-6");
                assert_eq!(reference, "approval-6");
            }
            other => panic!("unexpected {other:?}"),
        }
        let details = serde_json::json!({
            "path": "file.txt",
            "before": "old\n",
            "after": "new\n"
        })
        .to_string();
        updates
            .try_send(inbox_update(
                6,
                1,
                loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                    approval: pending_approval("approval-6", "session-6", &details),
                }))),
            ))
            .unwrap();
        window.frame();
        assert!(
            window
                .find(Role::Label, "当前角色仅可查看审批，不能决定。")
                .is_some(),
            "{}",
            role.name()
        );
        assert!(window.find(Role::Button, "允许一次").is_none());
        assert!(window.find(Role::Button, "拒绝").is_none());
        assert!(actions.try_recv().is_err());
    }

    let mut notice = notice(6, "Approval 6", "PermissionRequested", false, true);
    notice.reference = Some("approval-6".into());
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Reviewer, true, vec![notice], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Approval 6");
    recv_inbox(&mut actions);
    updates
        .try_send(inbox_update(
            6,
            1,
            loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                approval: pending_approval("approval-6", "session-6", "{\"path\":\"file.txt\"}"),
            }))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Button, "允许一次").is_some());
    window.click(Role::Button, "允许一次");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::Decide {
            seq: 6,
            epoch: 2,
            id,
            allow,
        } => {
            assert_eq!(id, "approval-6");
            assert!(allow);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn inbox_direct_handling_works_narrow_and_old_server_without_reference_only_opens() {
    let mut first = notice(5, "Question 5", "AgentQuestion", false, true);
    first.reference = Some("q-5".into());
    let second = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![first, second],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(640, 820), app);
    click_label(&mut window, "Question 5");
    assert!(window.find(Role::Label, "直接处理").is_some());
    recv_inbox(&mut actions);
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "发送回答");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion { epoch: 2, .. } => (),
        other => panic!("unexpected {other:?}"),
    }
    updates
        .try_send(inbox_update(5, 2, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 5, seen: true }))
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Button, "返回列表").is_some());
    window.click(Role::Button, "返回列表");
    window.frame();
    assert!(!window.app.board.inbox.detail);
    assert!(window.find(Role::Label, "Question 5").is_some());
    assert!(window.find(Role::Label, "Done 4").is_some());

    // An older Server without a reference has no direct-handling form; only
    // the existing open target remains available.
    let old = notice(7, "Old question", "AgentQuestion", false, true);
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, vec![old], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Old question");
    assert!(window.find(Role::Label, "直接处理").is_none());
    assert!(window.find(Role::Button, "开始处理").is_none());
    assert!(window.find(Role::Button, "打开对应会话").is_some());
    window.click(Role::Button, "打开对应会话");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "session-7"
    ));
}

#[test]
fn inbox_direct_agent_question_is_read_only_for_viewer() {
    let mut notice = notice(5, "Question 5", "AgentQuestion", false, true);
    notice.reference = Some("q-5".into());
    let (app, mut actions) = inbox_app(aster_protocol::Role::Viewer, true, vec![notice], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    assert!(
        window
            .find(Role::Label, "当前角色仅可查看，不能回答提问。")
            .is_some()
    );
    assert!(window.find(Role::Button, "开始处理").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn unrelated_ok_does_not_acknowledge_inbox_read_write() {
    let notices = vec![notice(5, "Notice 5", "TaskCompleted", false, false)];
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_top_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    updates.try_send(Update::Data(Reply::Ok)).unwrap();
    let mut seen = notices.clone();
    seen[0].seen = true;
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            seen.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    updates.try_send(Update::InboxAck).unwrap();
    let mut confirmed = inbox_snapshot(aster_protocol::Role::Operator, true, seen, vec![]);
    confirmed.cursor = 1;
    updates
        .try_send(Update::Snapshot(Box::new(confirmed)))
        .unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));
}

fn recv_call(actions: &mut mpsc::Receiver<Action>) -> Call {
    match actions.try_recv().expect("action") {
        Action::Run(call) => call,
        _ => panic!("expected Run"),
    }
}

#[test]
fn inbox_groups_by_waiting_priority_with_type_filters_and_pending_overlay() {
    use super::activity::{self, Filter, Group};
    let empty = std::collections::BTreeMap::new();
    let mut waiting_seen = notice(4, "Waiting seen", "PermissionRequested", true, true);
    waiting_seen.reference = Some("approval-1".into());
    let waiting_new = notice(3, "Waiting new", "AgentQuestion", false, true);
    let new = notice(2, "New task", "TaskCompleted", false, false);
    let seen = notice(1, "Seen failure", "TaskFailed", true, false);
    let notices = vec![waiting_seen, waiting_new, new, seen];

    let summary = |sections: Vec<activity::Section<'_>>| -> Vec<(Group, Vec<i64>)> {
        sections
            .into_iter()
            .map(|section| {
                (
                    section.group,
                    section.items.into_iter().map(|notice| notice.seq).collect(),
                )
            })
            .collect()
    };
    assert_eq!(
        summary(activity::organize(&notices, Filter::All, &empty)),
        vec![
            (Group::Waiting, vec![4, 3]),
            (Group::New, vec![2]),
            (Group::Seen, vec![1]),
        ]
    );
    assert_eq!(
        summary(activity::organize(&notices, Filter::Unread, &empty)),
        vec![(Group::Waiting, vec![3]), (Group::New, vec![2])]
    );
    assert_eq!(
        summary(activity::organize(&notices, Filter::Reviews, &empty)),
        vec![(Group::Waiting, vec![4, 3])]
    );
    assert_eq!(
        summary(activity::organize(&notices, Filter::Issues, &empty)),
        vec![(Group::Seen, vec![1])]
    );

    let mut pending = std::collections::BTreeMap::new();
    pending.insert(2, true);
    pending.insert(1, false);
    assert_eq!(
        summary(activity::organize(&notices, Filter::All, &pending)),
        vec![
            (Group::Waiting, vec![4, 3]),
            (Group::New, vec![1]),
            (Group::Seen, vec![2]),
        ]
    );
}

#[test]
fn inbox_uses_two_columns_on_wide_windows_and_switches_with_back_when_narrow() {
    let cards = vec![card("session-5", "running", Some("task-1"))];
    let notices = vec![
        notice(5, "Payment approval", "PermissionRequested", false, true),
        notice(4, "Build finished", "TaskCompleted", false, false),
    ];
    let (app, _actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Label, "Payment approval").is_some());
    assert!(window.find(Role::Label, "Build finished").is_some());
    assert!(window.find(Role::Label, "还没有消息").is_some());

    click_label(&mut window, "Payment approval");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.find(Role::Label, "通知信息").is_some());
    assert!(window.find(Role::Label, "通知编号").is_some());
    assert!(window.find(Role::Label, "session-5").is_none());
    assert!(window.find(Role::Label, "Build finished").is_some());
    assert!(window.find(Role::Button, "打开对应会话").is_some());

    window.resize(640, 480);
    window.frame();
    assert!(window.find(Role::Label, "Payment approval").is_some());
    assert!(window.find(Role::Label, "Build finished").is_some());
    assert!(window.find(Role::Label, "通知信息").is_none());
    assert!(window.find(Role::Button, "返回列表").is_none());

    click_label(&mut window, "Payment approval");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.find(Role::Label, "通知信息").is_some());
    assert!(window.find(Role::Button, "返回列表").is_some());
    assert!(window.find(Role::Label, "Build finished").is_none());

    window.click(Role::Button, "返回列表");
    window.frame();
    assert!(window.find(Role::Label, "Payment approval").is_some());
    assert!(window.find(Role::Label, "Build finished").is_some());
    assert!(window.find(Role::Label, "通知信息").is_none());
}

#[test]
fn selecting_a_notice_only_changes_inbox_state_and_explicit_open_switches_session() {
    let cards = vec![
        card("session-5", "running", Some("task-1")),
        card("session-4", "idle", None),
    ];
    let notices = vec![
        notice(5, "First notice", "TaskCompleted", true, false),
        notice(4, "Second notice", "TaskCompleted", true, false),
    ];
    let (mut app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    app.view.active = Some(app.view.sessions[0].clone());
    app.draft = "main draft".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Second notice");
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.app.page == Page::Inbox);
    assert_eq!(
        window.app.view.active.as_ref().map(|s| s.id.as_str()),
        Some("session-5")
    );
    assert_eq!(window.app.draft, "main draft");
    assert!(actions.try_recv().is_err());

    window.click(Role::Button, "打开对应会话");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "session-4"
    ));
    assert!(window.app.page == Page::Thread);
}

#[test]
fn marking_read_advances_to_adjacent_and_selection_tracks_seq_across_reorder() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
        notice(3, "Notice 3", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());

    // Once seq 5 moves to Seen, seq 4 shifts from index 2 to index 1; selection
    // still follows seq 4 rather than its old row index.
    updates.try_send(Update::InboxAck).unwrap();
    let mut seen_five = notices.clone();
    seen_five[0].seen = true;
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            seen_five.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));
    assert_eq!(window.app.board.inbox.selected, Some(4));

    // Selecting the last row and marking it read moves back to the previous row.
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 3");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 3, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));

    // The only remaining item clears selection instead of wrapping to itself.
    let (app, mut actions) = inbox_app(
        aster_protocol::Role::Operator,
        true,
        vec![notice(7, "Only notice", "TaskCompleted", false, false)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Only notice");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 7, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
}

#[test]
fn single_item_undo_restores_read_state_and_mark_all_offers_no_fake_undo() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions) = inbox_app(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert!(
        window
            .find(Role::Label, "仅恢复阅读状态，不撤销业务操作。")
            .is_some()
    );
    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 5,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));
    assert!(window.app.board.inbox.undo.is_none());
    assert!(window.find(Role::Button, "撤销阅读状态").is_none());
    assert_eq!(window.app.board.inbox.selected, Some(5));

    // Marking all read advances the cursor, so it must not offer an undo.
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_top_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert!(window.app.board.inbox.undo.is_some());
    window.click(Role::Button, "全部标为已读");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::MarkRead { through: 5 }
    ));
    assert!(window.app.board.inbox.undo.is_none());
    assert!(window.find(Role::Button, "撤销阅读状态").is_none());
    assert_eq!(window.app.board.inbox.pending.get(&4), Some(&true));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
}

#[test]
fn inbox_pending_overlay_ignores_stale_snapshots_and_converges_after_ack() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_top_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));

    // A snapshot taken before the write must not clear the pending overlay.
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            notices.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.find(Role::Button, "标为未读").is_some());

    // Rapidly toggle back to unread before any acknowledgement arrives.
    click_top_button(&mut window, "标为未读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 5,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            notices.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));

    // After the first successful reply, a snapshot from that write still cannot
    // override the newer pending target.
    updates.try_send(Update::InboxAck).unwrap();
    window.frame();
    let mut first_seen = notices.clone();
    first_seen[0].seen = true;
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            first_seen,
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));
    assert!(window.find(Role::Button, "标为未读").is_none());

    updates.try_send(Update::InboxAck).unwrap();
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            notices.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));

    // A rejected write falls back to the last server snapshot instead of keeping
    // the optimistic override forever.
    click_top_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    updates
        .try_send(Update::InboxFailed("400 bad request".into()))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert!(window.find(Role::Button, "标为未读").is_none());
}

#[test]
fn inbox_snapshot_invalidation_falls_back_and_permission_or_connection_change_resets_state() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
        notice(3, "Notice 3", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 4");
    assert_eq!(window.app.board.inbox.selected, Some(4));
    let mut without_four = notices.clone();
    without_four.retain(|n| n.seq != 4);
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            without_four.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    // The next adjacent row is selected when the item leaves the snapshot.
    assert_eq!(window.app.board.inbox.selected, Some(3));
    assert!(window.find(Role::Label, "#3").is_some());

    // Removing the last row falls back to the previous adjacent row.
    let only_five: Vec<_> = without_four
        .iter()
        .filter(|n| n.seq != 3)
        .cloned()
        .collect();
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            only_five.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));

    // Mark read to create pending/undo state, then change permissions.
    click_detail_button(&mut window, "标为已读");
    let _ = recv_call(&mut actions);
    assert!(window.app.board.inbox.undo.is_some());
    assert!(!window.app.board.inbox.pending.is_empty());
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Viewer,
            true,
            only_five.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
    assert!(!window.app.board.inbox.detail);
    assert!(actions.try_recv().is_err());

    // Transitioning offline while the inbox is open also clears local selection
    // and pending read state.
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            only_five.clone(),
            vec![],
        ))))
        .unwrap();
    window.frame();
    click_label(&mut window, "Notice 5");
    click_detail_button(&mut window, "标为已读");
    let _ = recv_call(&mut actions);
    assert!(!window.app.board.inbox.pending.is_empty());
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            false,
            only_five,
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
}

#[test]
fn inbox_detail_shows_real_metadata_and_explicit_open_targets() {
    let cards = vec![card("session-5", "running", Some("task-1"))];
    let mut normal = notice(5, "Question notice", "AgentQuestion", true, true);
    normal.reference = Some("question-1".into());
    let mut run = notice(4, "Run notice", "WorkflowQuestion", true, true);
    run.reference = Some("run-7".into());
    let mut artifact = notice(3, "Artifact notice", "ArtifactCommented", true, false);
    artifact.reference = Some("doc-9".into());
    artifact.version = Some(2);
    assert_eq!(
        super::activity::open_target(&normal).label(),
        "打开对应会话"
    );
    assert_eq!(super::activity::open_target(&run).label(), "打开运行");
    assert_eq!(super::activity::open_target(&artifact).label(), "打开产物");

    let (mut app, mut actions) = inbox_app(
        aster_protocol::Role::Operator,
        true,
        vec![normal, run, artifact],
        cards,
    );
    app.view.active = Some(app.view.sessions[0].clone());
    app.draft = "main draft".into();
    let mut window = Harness::with(Setup::new().size(1240, 1100), app);
    click_label(&mut window, "Question notice");
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Load { seq: 5, .. }
    ));
    assert!(window.find(Role::Label, "关联记录").is_none());
    assert!(window.find(Role::Label, "question-1").is_none());
    window.click(Role::Button, "技术详情");
    window.frame();
    assert!(window.find(Role::Label, "关联记录").is_some());
    assert!(window.find(Role::Label, "question-1").is_some());
    assert!(window.find(Role::Label, "执行中").is_some());
    assert!(window.find(Role::Button, "打开对应会话").is_some());
    window.click(Role::Button, "打开对应会话");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "session-5"
    ));
    assert!(window.app.page == Page::Thread);
    assert_eq!(window.app.draft, "main draft");

    let mut run = notice(4, "Run notice", "WorkflowQuestion", true, true);
    run.reference = Some("run-7".into());
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, vec![run], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 1100), app);
    click_label(&mut window, "Run notice");
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Load { seq: 4, .. }
    ));
    assert!(window.find(Role::Label, "运行").is_none());
    window.click(Role::Button, "技术详情");
    window.frame();
    assert!(window.find(Role::Label, "运行").is_some());
    window.click(Role::Button, "打开运行");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Workflow {
            action: aster_protocol::FlowAction::Inspect { run },
        })) if run == "run-7"
    ));
    assert!(window.app.page == Page::Studio);

    let mut artifact = notice(3, "Artifact notice", "ArtifactCommented", true, false);
    artifact.reference = Some("doc-9".into());
    artifact.version = Some(2);
    let (app, mut actions) =
        inbox_app(aster_protocol::Role::Operator, true, vec![artifact], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 1100), app);
    click_label(&mut window, "Artifact notice");
    assert!(window.find(Role::Label, "产物").is_none());
    window.click(Role::Button, "技术详情");
    window.frame();
    assert!(window.find(Role::Label, "产物").is_some());
    assert!(window.find(Role::Label, "v2").is_some());
    window.click(Role::Button, "打开产物");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Artifact {
            action: aster_protocol::ArtifactAction::Read { id, version },
        })) if id == "doc-9" && version == Some(2)
    ));
    assert!(window.app.page == Page::Studio);
}

#[test]
fn marking_unread_does_not_advance_selection() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", true, false),
        notice(4, "Notice 4", "TaskCompleted", true, false),
    ];
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    click_detail_button(&mut window, "标为未读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 5,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.find(Role::Label, "#5").is_some());

    updates.try_send(Update::InboxAck).unwrap();
    let mut unread = notices;
    unread[0].seen = false;
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            unread,
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));
    assert_eq!(window.app.board.inbox.selected, Some(5));
}

#[test]
fn unrelated_error_and_success_do_not_clear_inbox_pending_or_undo() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());

    for unrelated in [
        Update::Error("500 unrelated failure".into()),
        Update::Success("unrelated success".into()),
        Update::Data(Reply::Ok),
    ] {
        updates.try_send(unrelated).unwrap();
        window.frame();
        assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
        assert!(window.app.board.inbox.undo.is_some());
        assert_eq!(window.app.board.inbox.selected, Some(4));
    }
}

#[test]
fn direct_handling_error_keeps_notice_read_pending_and_undo() {
    let mut first = notice(5, "Question 5", "AgentQuestion", false, true);
    first.reference = Some("q-5".into());
    let second = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![first, second],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    recv_inbox(&mut actions);
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());

    click_label(&mut window, "Question 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    let load_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            load_epoch,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "发送回答");
    window.frame();
    let answer_epoch = match recv_inbox(&mut actions) {
        inbox::Request::AnswerQuestion { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            answer_epoch,
            inbox::Outcome::Written(Err("回答未提交。".into())),
        ))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.handling_errors.contains_key(&5));
}

#[test]
fn notification_write_failure_restores_selected_and_detail() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    updates
        .try_send(Update::InboxFailed("400 bad request".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(!window.app.board.inbox.detail);
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());

    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![notice(7, "Only notice", "TaskCompleted", false, false)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(640, 480), app);
    click_label(&mut window, "Only notice");
    assert_eq!(window.app.board.inbox.selected, Some(7));
    assert!(window.app.board.inbox.detail);
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 7, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert_eq!(window.app.board.inbox.pending.get(&7), Some(&true));
    updates
        .try_send(Update::InboxFailed("400 bad request".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(7));
    assert!(window.app.board.inbox.detail);
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
    assert!(window.find(Role::Label, "通知信息").is_some());
}

#[test]
fn opening_unread_notice_marks_it_through_inbox_write() {
    let cards = vec![card("session-5", "running", Some("task-1"))];
    let notices = vec![notice(5, "Notice 5", "TaskCompleted", false, false)];
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    window.click(Role::Button, "打开对应会话");
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "session-5"
    ));
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert!(window.app.board.inbox.undo.is_some());
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
}

#[test]
fn opening_unread_notice_does_not_mark_when_navigation_fails() {
    let mut artifact = notice(3, "Artifact notice", "ArtifactCommented", false, false);
    artifact.reference = Some("doc-9".into());
    artifact.version = Some(2);
    let (mut app, mut actions) =
        inbox_app(aster_protocol::Role::Operator, true, vec![artifact], vec![]);
    app.view.active = Some(Session {
        id: "session-3".into(),
        title: "Session 3".into(),
        agent: "CLI".into(),
        archived: false,
        project: None,
        worktree: None,
    });
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window
        .app
        .open_studio(crate::studio::Destination::Documents);
    window.frame();
    window.frame();
    window.click(Role::Button, "新建产物");
    window.frame();
    while actions.try_recv().is_ok() {}
    window.app.page = Page::Inbox;
    window.frame();
    click_label(&mut window, "Artifact notice");
    window.click(Role::Button, "打开产物");
    window.frame();
    assert!(window.app.page == Page::Inbox);
    assert!(window.app.error.contains("未保存"));
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn selection_falls_back_when_filter_or_snapshot_hides_selected_notice() {
    use super::activity::Filter;
    let notices = vec![
        notice(5, "New task", "TaskCompleted", false, false),
        notice(4, "Failed task", "TaskFailed", true, false),
    ];
    let (app, _actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "New task");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    window.click(Role::Tab, "异常");
    window.frame();
    assert_eq!(window.app.board.inbox.filter, Filter::Issues);
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Label, "#4").is_some());
    assert!(window.find(Role::Label, "#5").is_none());

    window.click(Role::Tab, "审批与提问");
    window.frame();
    assert_eq!(window.app.board.inbox.filter, Filter::Reviews);
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert!(window.find(Role::Label, "还没有消息").is_some());

    let notices = vec![
        notice(5, "Task 5", "TaskCompleted", false, false),
        notice(4, "Task 4", "TaskCompleted", false, false),
    ];
    let (app, _actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Tab, "未读");
    window.frame();
    click_label(&mut window, "Task 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    let mut seen_five = notices.clone();
    seen_five[0].seen = true;
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            seen_five,
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Label, "#4").is_some());
    assert!(window.find(Role::Label, "#5").is_none());

    let mut all_seen = notices;
    for notice in &mut all_seen {
        notice.seen = true;
    }
    updates
        .try_send(Update::Snapshot(Box::new(inbox_snapshot(
            aster_protocol::Role::Operator,
            true,
            all_seen,
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert!(window.find(Role::Label, "#4").is_none());
}

#[test]
fn wide_selection_clears_stale_narrow_detail() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", true, false),
        notice(4, "Notice 4", "TaskCompleted", true, false),
    ];
    let (app, _actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    assert!(!window.app.board.inbox.detail);
    window.resize(640, 480);
    window.frame();
    click_label(&mut window, "Notice 5");
    assert!(window.app.board.inbox.detail);
    window.resize(1240, 820);
    window.frame();
    click_label(&mut window, "Notice 4");
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(!window.app.board.inbox.detail);
    window.resize(640, 480);
    window.frame();
    assert!(window.find(Role::Label, "通知信息").is_none());
    assert!(window.find(Role::Label, "Notice 4").is_some());
}

#[test]
fn undo_restores_the_original_selection_after_mark_read_advance() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, _updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Tab, "未读");
    window.frame();
    click_label(&mut window, "Notice 5");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 5,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&false));
    assert!(window.app.board.inbox.undo.is_none());
}

fn break_action_channel(app: &mut Desktop, full: bool) -> Option<mpsc::Receiver<Action>> {
    let (sender, receiver) = mpsc::channel(1);
    let hold = if full {
        assert!(sender.try_send(Action::Refresh).is_ok());
        Some(receiver)
    } else {
        drop(receiver);
        None
    };
    app.actions = sender;
    hold
}

#[test]
fn closed_and_full_action_channels_roll_back_load_read_and_mark_all() {
    use super::activity::LoadState;
    for full in [false, true] {
        let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
        question.reference = Some("q-5".into());
        let done = notice(4, "Done 4", "TaskCompleted", false, false);
        let (mut app, _actions) = inbox_app(
            aster_protocol::Role::Operator,
            true,
            vec![question, done],
            vec![],
        );
        let _hold = break_action_channel(&mut app, full);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        click_label(&mut window, "Question 5");
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} load error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(5), "full={full}");
        assert!(
            window.app.board.inbox.loading.is_empty(),
            "full={full} load loading"
        );
        assert!(
            !window.app.board.inbox.loaded.contains_key(&5),
            "full={full} load state"
        );
        assert!(window.find(Role::Label, "正在读取最新状态…").is_none());
        assert!(window.find(Role::Button, "开始处理").is_some());

        click_detail_button(&mut window, "标为已读");
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} read error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(5), "full={full}");
        assert!(!window.app.board.inbox.detail, "full={full}");
        assert!(
            window.app.board.inbox.pending.is_empty(),
            "full={full} read pending"
        );
        assert!(
            window.app.board.inbox.undo.is_none(),
            "full={full} read undo"
        );
        assert_eq!(window.app.board.inbox.writes, 0, "full={full} read writes");
        assert!(
            !matches!(
                window.app.board.inbox.loaded.get(&5),
                Some(LoadState::Loading)
            ),
            "full={full}"
        );

        window.click(Role::Button, "全部标为已读");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} mark_all error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(5), "full={full}");
        assert!(
            window.app.board.inbox.pending.is_empty(),
            "full={full} mark_all pending"
        );
        assert!(
            window.app.board.inbox.undo.is_none(),
            "full={full} mark_all undo"
        );
        assert_eq!(
            window.app.board.inbox.writes, 0,
            "full={full} mark_all writes"
        );
    }
}

#[test]
fn closed_and_full_action_channels_roll_back_undo() {
    for full in [false, true] {
        let notices = vec![
            notice(5, "Notice 5", "TaskCompleted", false, false),
            notice(4, "Notice 4", "TaskCompleted", false, false),
        ];
        let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Notice 5");
        click_detail_button(&mut window, "标为已读");
        assert!(matches!(
            recv_call(&mut actions),
            Call::SetNotice { seq: 5, seen: true }
        ));
        assert_eq!(window.app.board.inbox.selected, Some(4));
        assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
        assert!(window.app.board.inbox.undo.is_some());
        assert_eq!(window.app.board.inbox.writes, 1);

        let _hold = break_action_channel(&mut window.app, full);
        window.click(Role::Button, "撤销阅读状态");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} undo error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(4), "full={full}");
        assert_eq!(
            window.app.board.inbox.pending.get(&5),
            Some(&true),
            "full={full} undo pending"
        );
        assert!(
            window.app.board.inbox.undo.is_some(),
            "full={full} undo state"
        );
        assert_eq!(window.app.board.inbox.writes, 1, "full={full} undo writes");
        assert!(
            window.find(Role::Button, "撤销阅读状态").is_some(),
            "full={full}"
        );
    }
}

#[test]
fn closed_and_full_action_channels_roll_back_direct_submit() {
    use super::activity::LoadState;
    for full in [false, true] {
        let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
        question.reference = Some("q-5".into());
        let (app, mut actions, updates) =
            inbox_app_with_updates(aster_protocol::Role::Operator, true, vec![question], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Question 5");
        match recv_inbox(&mut actions) {
            inbox::Request::Load {
                seq: 5, epoch: 1, ..
            } => (),
            other => panic!("unexpected {other:?}"),
        }
        let view = inbox::AgentQuestionView {
            session: "session-5".into(),
            task: "task-5".into(),
            question: agent_question("q-5", "Continue?", vec![select_field()]),
        };
        updates
            .try_send(inbox_update(
                5,
                1,
                loaded(inbox::Loaded::AgentQuestion(Ok(view))),
            ))
            .unwrap();
        window.frame();

        let _hold = break_action_channel(&mut window.app, full);
        window.click(Role::Button, "发送回答");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} answer error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(5), "full={full}");
        assert!(
            window.app.board.inbox.submitting.is_none(),
            "full={full} answer submitting"
        );
        assert!(
            matches!(
                window.app.board.inbox.loaded.get(&5),
                Some(LoadState::Ready(_))
            ),
            "full={full} answer loaded"
        );
        assert!(
            window.app.board.inbox.handling_errors.is_empty(),
            "full={full}"
        );
        assert!(window.find(Role::Label, "正在提交").is_none());
        assert!(!window.get(Role::Button, "发送回答").node.is_disabled());

        let mut approval = notice(6, "Approval 6", "PermissionRequested", false, true);
        approval.reference = Some("approval-6".into());
        let (app, mut actions, updates) =
            inbox_app_with_updates(aster_protocol::Role::Reviewer, true, vec![approval], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Approval 6");
        match recv_inbox(&mut actions) {
            inbox::Request::Load {
                seq: 6, epoch: 1, ..
            } => (),
            other => panic!("unexpected {other:?}"),
        }
        updates
            .try_send(inbox_update(
                6,
                1,
                loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                    approval: pending_approval("approval-6", "session-6", "{}"),
                }))),
            ))
            .unwrap();
        window.frame();
        let _hold = break_action_channel(&mut window.app, full);
        window.click(Role::Button, "允许一次");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} decide error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(6), "full={full}");
        assert!(
            window.app.board.inbox.submitting.is_none(),
            "full={full} decide submitting"
        );
        assert!(
            matches!(
                window.app.board.inbox.loaded.get(&6),
                Some(LoadState::Ready(_))
            ),
            "full={full} decide loaded"
        );
        assert!(window.find(Role::Label, "正在提交").is_none());
        assert!(!window.get(Role::Button, "允许一次").node.is_disabled());

        let mut run = notice(8, "Run 8", "WorkflowQuestion", false, true);
        run.reference = Some("run-8".into());
        let (app, mut actions, updates) =
            inbox_app_with_updates(aster_protocol::Role::Operator, true, vec![run], vec![]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Run 8");
        match recv_inbox(&mut actions) {
            inbox::Request::Load {
                seq: 8, epoch: 1, ..
            } => (),
            other => panic!("unexpected {other:?}"),
        }
        updates
            .try_send(inbox_update(
                8,
                1,
                loaded(inbox::Loaded::WorkflowQuestion(Ok(
                    inbox::WorkflowQuestionView {
                        run: flow_run(
                            "run-8",
                            "session-8",
                            "question",
                            false,
                            Some("ask"),
                            Some("Continue?"),
                        ),
                    },
                ))),
            ))
            .unwrap();
        window.frame();
        let editor = window.only(Role::MultilineTextInput).center();
        window.click_at(editor);
        window.type_text("yes");
        window.frame();
        let _hold = break_action_channel(&mut window.app, full);
        window.click(Role::Button, "提交回答");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} flow error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(8), "full={full}");
        assert!(
            window.app.board.inbox.submitting.is_none(),
            "full={full} flow submitting"
        );
        assert!(
            matches!(
                window.app.board.inbox.loaded.get(&8),
                Some(LoadState::Ready(_))
            ),
            "full={full} flow loaded"
        );
        assert_eq!(
            window
                .app
                .board
                .inbox
                .workflow_drafts
                .get(&8)
                .and_then(|nodes| nodes.get(&("ask".into(), None)))
                .map(String::as_str),
            Some("yes"),
            "full={full}"
        );
        assert!(window.find(Role::Label, "正在提交").is_none());
        assert!(!window.get(Role::Button, "提交回答").node.is_disabled());
    }
}

#[test]
fn load_reply_consumes_loading_after_selection_changes_and_discards_old_epoch() {
    use super::activity::LoadState;
    let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
    question.reference = Some("q-5".into());
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![question, done],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    match recv_inbox(&mut actions) {
        inbox::Request::Load {
            seq: 5, epoch: 1, ..
        } => (),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        window.app.board.inbox.loaded.get(&5),
        Some(LoadState::Loading)
    ));
    assert_eq!(window.app.board.inbox.loading.get(&5), Some(&1));

    // Marking read advances selection without going through `select`, so the
    // in-flight load entry is still tracked for seq 5 while seq 4 is selected.
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(window.app.board.inbox.loading.get(&5), Some(&1));

    updates
        .try_send(inbox_update(
            5,
            99,
            loaded(inbox::Loaded::AgentQuestion(Err("stale".into()))),
        ))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.loading.get(&5), Some(&1));
    assert!(matches!(
        window.app.board.inbox.loaded.get(&5),
        Some(LoadState::Loading)
    ));

    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.loading.is_empty());
    assert!(matches!(
        window.app.board.inbox.loaded.get(&5),
        Some(LoadState::Ready(_))
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Label, "Continue?").is_none());
}

#[test]
fn narrow_undo_restores_original_detail() {
    let notices = vec![notice(7, "Only notice", "TaskCompleted", false, false)];
    let (app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(640, 480), app);
    click_label(&mut window, "Only notice");
    assert_eq!(window.app.board.inbox.selected, Some(7));
    assert!(window.app.board.inbox.detail);
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 7, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 7,
            seen: false
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(7));
    assert!(window.app.board.inbox.detail);
    assert!(window.find(Role::Label, "通知信息").is_some());
    assert!(window.find(Role::Button, "返回列表").is_some());
}

#[test]
fn inbox_failure_with_no_original_selection_keeps_later_selection() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert_eq!(window.app.board.inbox.selected, None);
    click_top_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(window.app.board.inbox.undo.is_some());

    click_label(&mut window, "Notice 4");
    assert_eq!(window.app.board.inbox.selected, Some(4));
    updates
        .try_send(Update::InboxFailed("400 bad request".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.app.board.inbox.pending.is_empty());
    assert!(window.app.board.inbox.undo.is_none());
}

const LATER_NOW: i64 = 1_700_000_000;

fn snoozed(seq: i64, title: &str, kind: &str, seen: bool, waiting: bool, until: i64) -> Notice {
    let mut notice = notice(seq, title, kind, seen, waiting);
    notice.snooze_until = Some(until);
    notice
}

fn later_snapshot(
    role: aster_protocol::Role,
    online: bool,
    notices: Vec<Notice>,
    snoozed: Vec<Notice>,
) -> View {
    let mut view = inbox_snapshot(role, online, notices, vec![]);
    view.later = true;
    view.later_loaded = true;
    view.server_now = LATER_NOW;
    view.snoozed = snoozed;
    view
}

fn later_app_with_updates(
    role: aster_protocol::Role,
    online: bool,
    notices: Vec<Notice>,
    snoozed: Vec<Notice>,
) -> (Desktop, mpsc::Receiver<Action>, mpsc::Sender<Update>) {
    let (mut app, actions, updates) = inbox_app_with_updates(role, online, notices, vec![]);
    app.view.later = true;
    app.view.later_loaded = true;
    app.view.server_now = LATER_NOW;
    app.view.snoozed = snoozed;
    (app, actions, updates)
}

fn has_label(window: &Harness<Desktop>, name: &str) -> bool {
    window
        .all(Role::Label)
        .iter()
        .any(|label| label.name() == Some(name))
}

#[test]
fn later_presets_snooze_active_item_moves_to_later_group_and_advances_selection() {
    let mut waiting = notice(5, "Question 5", "AgentQuestion", false, true);
    waiting.reference = Some("q-5".into());
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (mut app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![waiting.clone(), done.clone()],
        vec![],
    );
    app.view.later = true;
    app.view.server_now = LATER_NOW;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    recv_inbox(&mut actions);
    assert!(window.find(Role::Button, "1 小时").is_some());
    assert!(window.find(Role::Button, "1 天").is_some());
    assert!(window.find(Role::Button, "1 周").is_some());
    assert!(window.find(Role::Button, "取消稍后").is_none());
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == LATER_NOW + 3600
    ));
    assert!(actions.try_recv().is_err());
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 3600))
    );
    assert_eq!(window.app.board.inbox.later_writes, 1);
    assert!(window.find(Role::Label, "稍后").is_some());
    assert!(has_label(&window, "Question 5"));
    assert!(window.find(Role::Label, "稍后至 1 小时后").is_some());
    assert!(window.find(Role::Label, "仍在等待处理").is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_some());
    assert!(window.find(Role::Button, "撤销阅读状态").is_none());

    // A stale snapshot cannot clear the optimistic snooze before acknowledgement.
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![waiting.clone(), done.clone()],
            vec![],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 3600))
    );
    assert_eq!(window.app.board.inbox.later_writes, 1);
    assert_eq!(window.app.board.inbox.selected, Some(4));

    updates.try_send(Update::InboxAck).unwrap();
    let snoozed_five = snoozed(
        5,
        "Question 5",
        "AgentQuestion",
        false,
        true,
        LATER_NOW + 3600,
    );
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![done],
            vec![snoozed_five],
        ))))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_pending.is_empty());
    assert_eq!(window.app.board.inbox.later_writes, 0);
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Label, "稍后至 1 小时后").is_some());
    assert!(window.find(Role::Label, "仍在等待处理").is_some());
}

#[test]
fn later_list_failure_preserves_inbox_state_until_recovery() {
    let first = LATER_NOW + 3600;
    let rescheduled = LATER_NOW + 86400;
    let mut question = snoozed(5, "Question 5", "AgentQuestion", false, true, first);
    question.reference = Some("q-5".into());
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![done.clone()],
        vec![question.clone()],
    );
    let mut window = Harness::with(Setup::new().size(640, 820), app);
    click_label(&mut window, "Question 5");
    recv_inbox(&mut actions);
    let detail = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![text_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(detail))),
        ))
        .unwrap();
    window.frame();
    let input = window.only(Role::TextInput).center();
    window.click_at(input);
    window.type_text("keep me");
    window.frame();
    window.click(Role::Button, "1 天");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == rescheduled
    ));
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.detail);
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(rescheduled))
    );
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert_eq!(
        window
            .app
            .board
            .inbox
            .question_drafts
            .get(&5)
            .unwrap()
            .answers()
            .get("answer"),
        Some(&vec!["keep me".to_string()])
    );

    let mut failed = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![notice(4, "Done 4", "TaskCompleted", true, false)],
        vec![],
    );
    failed.later_loaded = false;
    failed.cursor = 1;
    updates
        .try_send(Update::Snapshot(Box::new(failed)))
        .unwrap();
    window.frame();
    assert_eq!(window.app.view.cursor, 1);
    assert!(!window.app.view.later_loaded);
    assert!(window.app.view.snoozed.iter().any(|n| n.seq == 5));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.detail);
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(rescheduled))
    );
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.app.board.inbox.loaded.contains_key(&5));
    assert_eq!(
        window
            .app
            .board
            .inbox
            .question_drafts
            .get(&5)
            .unwrap()
            .answers()
            .get("answer"),
        Some(&vec!["keep me".to_string()])
    );
    assert!(window.find(Role::Label, "Continue?").is_some());
    window.frame();
    assert!(actions.try_recv().is_err());

    let mut recovered = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![done.clone()],
        vec![question],
    );
    recovered.cursor = 2;
    updates
        .try_send(Update::Snapshot(Box::new(recovered)))
        .unwrap();
    window.frame();
    assert!(window.app.view.later_loaded);
    assert_eq!(window.app.view.cursor, 2);
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.detail);
    assert!(window.app.board.inbox.question_drafts.contains_key(&5));
    assert!(actions.try_recv().is_err());

    let mut cleared = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![done, notice(3, "Done 3", "TaskCompleted", false, false)],
        vec![],
    );
    cleared.cursor = 3;
    updates
        .try_send(Update::Snapshot(Box::new(cleared)))
        .unwrap();
    window.frame();
    assert!(window.app.view.later_loaded);
    assert!(window.app.view.snoozed.is_empty());
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert!(!window.app.board.inbox.question_drafts.contains_key(&5));
    assert!(!window.app.board.inbox.pending.contains_key(&5));
    assert!(!window.app.board.inbox.later_pending.contains_key(&5));
    assert!(window.app.board.inbox.undo.is_none());
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(!window.app.board.inbox.loaded.contains_key(&5));
    assert!(actions.try_recv().is_err());
}

#[test]
fn later_mark_read_keeps_pending_and_undo_under_stale_snapshot_before_and_after_ack() {
    let first = LATER_NOW + 3600;
    let item = snoozed(5, "Later 5", "TaskCompleted", false, false, first);
    let (app, mut actions, updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, vec![], vec![item]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    window.click(Role::Button, "1 天");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == LATER_NOW + 86400
    ));
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 86400))
    );
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());

    let stale_snapshot = |cursor: i64| {
        let mut stale = later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![],
            vec![snoozed(5, "Later 5", "TaskCompleted", false, false, first)],
        );
        stale.cursor = cursor;
        stale
    };

    // Before acknowledgement a stale snapshot still shows the Later item
    // unread and must not clear the optimistic read overlay.
    updates
        .try_send(Update::Snapshot(Box::new(stale_snapshot(1))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.view.cursor, 1);
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 86400))
    );
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.find(Role::Button, "标为未读").is_some());
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_some());

    updates.try_send(Update::InboxAck).unwrap();
    updates.try_send(Update::InboxAck).unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.writes, 0);
    assert_eq!(window.app.board.inbox.later_writes, 0);

    // After acknowledgement, the same stale Server snapshot still cannot
    // override the pending read target on a Later item.
    updates
        .try_send(Update::Snapshot(Box::new(stale_snapshot(2))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.view.cursor, 2);
    assert_eq!(window.app.board.inbox.pending.get(&5), Some(&true));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 86400))
    );
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.find(Role::Button, "标为未读").is_some());

    let mut fresh = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![],
        vec![snoozed(
            5,
            "Later 5",
            "TaskCompleted",
            true,
            false,
            LATER_NOW + 86400,
        )],
    );
    fresh.cursor = 3;
    updates.try_send(Update::Snapshot(Box::new(fresh))).unwrap();
    window.frame();
    assert!(!window.app.board.inbox.pending.contains_key(&5));
    assert!(!window.app.board.inbox.later_pending.contains_key(&5));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.find(Role::Button, "标为未读").is_some());
}

#[test]
fn later_reschedule_and_undo_restore_the_previous_until() {
    let first = LATER_NOW + 3600;
    let item = snoozed(5, "Later 5", "TaskCompleted", false, false, first);
    let (app, mut actions, _updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![],
        vec![item.clone()],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.find(Role::Label, "稍后处理 · 改期").is_some());
    assert!(window.find(Role::Button, "取消稍后").is_some());

    window.click(Role::Button, "1 天");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == LATER_NOW + 86400
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(LATER_NOW + 86400))
    );
    assert_eq!(
        window.app.board.inbox.later_undo.map(|undo| undo.previous),
        Some(Some(first))
    );
    assert!(window.find(Role::Label, "当前稍后至：1 天后").is_some());

    window.click(Role::Button, "撤销稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == first
    ));
    assert!(window.app.board.inbox.later_undo.is_none());
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(first))
    );
    assert_eq!(window.app.board.inbox.selected, Some(5));
}

#[test]
fn later_cancel_uses_later_call_falls_back_by_seq_and_undo_restores_snooze() {
    let first = LATER_NOW + 3600;
    let second = LATER_NOW + 7200;
    let item5 = snoozed(5, "Later 5", "TaskCompleted", false, false, first);
    let item2 = snoozed(2, "Later 2", "TaskCompleted", false, false, second);
    let (app, mut actions, _updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![],
        vec![item5, item2],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    window.click(Role::Button, "取消稍后");
    window.frame();
    let call = recv_call(&mut actions);
    assert!(matches!(
        call,
        Call::Later {
            seq: 5,
            until: None
        }
    ));
    assert!(
        !matches!(call, Call::SetNotice { .. }),
        "cancelling Later must not be sent as SetNotice"
    );
    assert_eq!(window.app.board.inbox.selected, Some(2));
    assert_eq!(window.app.board.inbox.later_pending.get(&5), Some(&None));
    assert_eq!(
        window.app.board.inbox.later_undo.map(|undo| undo.previous),
        Some(Some(first))
    );
    assert!(has_label(&window, "Later 2"));
    {
        let view = &window.app.view;
        let inbox = &window.app.board.inbox;
        assert!(
            inbox
                .snoozed_notices(view)
                .iter()
                .all(|notice| notice.seq != 5)
        );
        assert!(
            inbox
                .active_notices(view)
                .iter()
                .any(|notice| notice.seq == 5)
        );
    }

    window.click(Role::Button, "撤销稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == first
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert_eq!(
        window.app.board.inbox.later_pending.get(&5),
        Some(&Some(first))
    );
    assert!(has_label(&window, "Later 5"));
    assert!(has_label(&window, "Later 2"));
}

#[test]
fn later_and_read_undo_are_independent() {
    let notices = vec![
        notice(6, "Notice 6", "TaskCompleted", false, false),
        notice(5, "Notice 5", "TaskCompleted", false, false),
    ];
    let (app, mut actions, _updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 6");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 6, seen: true }
    ));
    assert!(window.app.board.inbox.undo.is_some());
    assert_eq!(window.app.board.inbox.selected, Some(5));

    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == LATER_NOW + 3600
    ));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_some());

    window.click(Role::Button, "撤销稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: None
        }
    ));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_none());

    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 6,
            seen: false
        }
    ));
    assert!(window.app.board.inbox.undo.is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn natural_later_expiry_clears_later_undo_and_keeps_notice_active() {
    let first = LATER_NOW + 3600;
    let notice5 = notice(5, "Notice 5", "TaskCompleted", false, false);
    let done4 = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![notice5.clone(), done4.clone()],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == first
    ));
    assert_eq!(
        window.app.board.inbox.later_undo.map(|undo| undo.deadline),
        Some(first)
    );
    assert!(window.find(Role::Button, "撤销稍后").is_some());

    updates.try_send(Update::InboxAck).unwrap();
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![done4.clone()],
            vec![snoozed(5, "Notice 5", "TaskCompleted", false, false, first)],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(
        window.app.board.inbox.later_undo.map(|undo| undo.deadline),
        Some(first)
    );

    let mut expired = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![notice5, done4],
        vec![],
    );
    expired.cursor = 2;
    expired.server_now = first;
    updates
        .try_send(Update::Snapshot(Box::new(expired)))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
    assert!(has_label(&window, "Notice 5"));
    assert!(
        window
            .app
            .board
            .inbox
            .active_notices(&window.app.view)
            .iter()
            .any(|notice| notice.seq == 5),
        "expiry must restore the notice to the active list"
    );
    assert!(
        window
            .app
            .board
            .inbox
            .snoozed_notices(&window.app.view)
            .iter()
            .all(|notice| notice.seq != 5),
        "expiry must not keep the notice hidden in Later"
    );
}

#[test]
fn active_later_cancel_keeps_undo_before_previous_deadline() {
    let first = LATER_NOW + 3600;
    let item = snoozed(5, "Later 5", "TaskCompleted", false, false, first);
    let (app, mut actions, updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, vec![], vec![item]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    window.click(Role::Button, "取消稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: None
        }
    ));
    assert_eq!(
        window.app.board.inbox.later_undo.map(|undo| undo.deadline),
        Some(first)
    );
    assert!(window.find(Role::Button, "撤销稍后").is_some());

    updates.try_send(Update::InboxAck).unwrap();
    let active = notice(5, "Later 5", "TaskCompleted", false, false);
    let mut cancelled = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![active.clone()],
        vec![],
    );
    cancelled.cursor = 1;
    cancelled.server_now = first - 1;
    updates
        .try_send(Update::Snapshot(Box::new(cancelled)))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_some());
    assert!(
        window
            .app
            .board
            .inbox
            .active_notices(&window.app.view)
            .iter()
            .any(|notice| notice.seq == 5)
    );

    let mut due = later_snapshot(aster_protocol::Role::Operator, true, vec![active], vec![]);
    due.cursor = 2;
    due.server_now = first;
    updates.try_send(Update::Snapshot(Box::new(due))).unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
}

#[test]
fn later_expiry_clears_only_later_undo_not_read_undo() {
    let first = LATER_NOW + 3600;
    let notices = vec![
        notice(6, "Notice 6", "TaskCompleted", false, false),
        notice(5, "Notice 5", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 6");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 6, seen: true }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == first
    ));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());

    updates.try_send(Update::InboxAck).unwrap();
    updates.try_send(Update::InboxAck).unwrap();
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![notice(6, "Notice 6", "TaskCompleted", true, false)],
            vec![snoozed(5, "Notice 5", "TaskCompleted", false, false, first)],
        ))))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_some());

    let mut expired = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![
            notice(6, "Notice 6", "TaskCompleted", true, false),
            notice(5, "Notice 5", "TaskCompleted", false, false),
        ],
        vec![],
    );
    expired.cursor = 2;
    expired.server_now = first;
    updates
        .try_send(Update::Snapshot(Box::new(expired)))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
    assert!(
        window
            .all(Role::Button)
            .iter()
            .any(|button| button.name() == Some("标为未读"))
    );

    window.click(Role::Button, "撤销阅读状态");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice {
            seq: 6,
            seen: false
        }
    ));
    assert!(window.app.board.inbox.undo.is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn natural_later_expiry_clears_later_undo_and_falls_back_selected_by_seq() {
    let first = LATER_NOW + 3600;
    let second = LATER_NOW + 7200;
    let notice5 = notice(5, "Notice 5", "TaskCompleted", false, false);
    let done4 = notice(4, "Done 4", "TaskCompleted", false, false);
    let item2 = snoozed(2, "Later 2", "TaskCompleted", false, false, second);
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![notice5.clone(), done4.clone()],
        vec![item2.clone()],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(until)
        } if until == first
    ));
    assert!(window.app.board.inbox.later_undo.is_some());

    updates.try_send(Update::InboxAck).unwrap();
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![done4.clone()],
            vec![
                snoozed(5, "Notice 5", "TaskCompleted", false, false, first),
                item2.clone(),
            ],
        ))))
        .unwrap();
    window.frame();
    click_label(&mut window, "Notice 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));

    let mut expired = later_snapshot(
        aster_protocol::Role::Operator,
        true,
        vec![notice5, done4],
        vec![item2],
    );
    expired.cursor = 2;
    expired.server_now = first;
    updates
        .try_send(Update::Snapshot(Box::new(expired)))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
    assert_eq!(window.app.board.inbox.selected, Some(2));
    assert!(has_label(&window, "Notice 5"));
    assert!(has_label(&window, "Later 2"));
}

#[test]
fn old_server_hides_later_list_and_controls_even_with_stale_fields() {
    let hidden = snoozed(
        9,
        "Hidden later",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 3600,
    );
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (mut app, mut actions) =
        inbox_app(aster_protocol::Role::Operator, true, vec![done], vec![]);
    app.view.snoozed = vec![hidden];
    assert!(!app.view.later);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Done 4");
    assert!(window.find(Role::Label, "Hidden later").is_none());
    assert!(window.find(Role::Label, "稍后处理").is_none());
    assert!(window.find(Role::Label, "稍后").is_none());
    assert!(window.find(Role::Button, "1 小时").is_none());
    assert!(window.find(Role::Button, "1 天").is_none());
    assert!(window.find(Role::Button, "1 周").is_none());
    assert!(window.find(Role::Button, "取消稍后").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn later_dispatch_failure_rolls_back_optimistic_state() {
    for full in [false, true] {
        let done5 = notice(5, "Done 5", "TaskCompleted", false, false);
        let done4 = notice(4, "Done 4", "TaskCompleted", false, false);
        let (mut app, _actions) = inbox_app(
            aster_protocol::Role::Operator,
            true,
            vec![done5, done4],
            vec![],
        );
        app.view.later = true;
        app.view.server_now = LATER_NOW;
        let _hold = break_action_channel(&mut app, full);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Done 5");
        window.click(Role::Button, "1 小时");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} later error"
        );
        assert_eq!(window.app.board.inbox.selected, Some(5), "full={full}");
        assert!(
            window.app.board.inbox.later_pending.is_empty(),
            "full={full} later pending"
        );
        assert_eq!(
            window.app.board.inbox.later_writes, 0,
            "full={full} later writes"
        );
        assert!(
            window.app.board.inbox.later_undo.is_none(),
            "full={full} later undo"
        );
        assert!(window.find(Role::Button, "撤销稍后").is_none());
    }
}

#[test]
fn later_undo_dispatch_failure_rolls_back_undo_and_pending() {
    for full in [false, true] {
        let item = snoozed(
            5,
            "Later 5",
            "TaskCompleted",
            false,
            false,
            LATER_NOW + 3600,
        );
        let (app, mut actions, _updates) =
            later_app_with_updates(aster_protocol::Role::Operator, true, vec![], vec![item]);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        click_label(&mut window, "Later 5");
        window.click(Role::Button, "取消稍后");
        window.frame();
        assert!(matches!(
            recv_call(&mut actions),
            Call::Later {
                seq: 5,
                until: None
            }
        ));
        assert!(window.app.board.inbox.later_undo.is_some());
        assert_eq!(window.app.board.inbox.later_writes, 1);
        let _hold = break_action_channel(&mut window.app, full);
        window.click(Role::Button, "撤销稍后");
        window.frame();
        assert!(
            window.app.error.contains("请求队列暂不可用"),
            "full={full} undo later error"
        );
        assert!(
            window.app.board.inbox.later_undo.is_some(),
            "full={full} undo later state"
        );
        assert_eq!(
            window.app.board.inbox.later_pending.get(&5),
            Some(&None),
            "full={full} undo later pending"
        );
        assert_eq!(
            window.app.board.inbox.later_writes, 1,
            "full={full} undo later writes"
        );
        assert!(window.find(Role::Button, "撤销稍后").is_some());
    }
}

#[test]
fn later_failure_restores_selection_and_clears_later_state() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(_)
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.app.board.inbox.later_undo.is_some());

    updates
        .try_send(Update::InboxFailed("400 invalid snooze time".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(window.app.board.inbox.later_pending.is_empty());
    assert_eq!(window.app.board.inbox.later_writes, 0);
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
    assert!(window.app.error.contains("服务器拒绝"));
}

#[test]
fn later_failure_preserves_unrelated_read_undo_and_vice_versa() {
    let notices = vec![
        notice(6, "Notice 6", "TaskCompleted", false, false),
        notice(5, "Notice 5", "TaskCompleted", false, false),
    ];
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 6");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 6, seen: true }
    ));
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(_)
        }
    ));
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_some());

    updates.try_send(Update::InboxAck).unwrap();
    window.frame();
    assert!(window.app.board.inbox.undo.is_some());
    updates
        .try_send(Update::InboxFailed("400 invalid snooze time".into()))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.undo.is_some());
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
    assert!(window.find(Role::Button, "撤销稍后").is_none());

    let (app, mut actions, updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, notices, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 6");
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 6,
            until: Some(_)
        }
    ));
    assert_eq!(window.app.board.inbox.selected, Some(5));
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 5, seen: true }
    ));
    updates.try_send(Update::InboxAck).unwrap();
    window.frame();
    updates
        .try_send(Update::InboxFailed("400 bad request".into()))
        .unwrap();
    window.frame();
    assert!(window.app.board.inbox.later_undo.is_some());
    assert!(window.app.board.inbox.undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_some());
    assert!(window.find(Role::Button, "撤销阅读状态").is_none());
}

#[test]
fn later_role_change_resets_selection_pending_and_undo() {
    let item = snoozed(
        5,
        "Later 5",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 3600,
    );
    let (app, mut actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![],
        vec![item.clone()],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));
    window.click(Role::Button, "1 天");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(_)
        }
    ));
    assert!(!window.app.board.inbox.later_pending.is_empty());
    assert!(window.app.board.inbox.later_undo.is_some());

    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Reviewer,
            true,
            vec![],
            vec![item],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, None);
    assert!(!window.app.board.inbox.detail);
    assert!(window.app.board.inbox.later_pending.is_empty());
    assert_eq!(window.app.board.inbox.later_writes, 0);
    assert!(window.app.board.inbox.later_undo.is_none());
    assert!(window.find(Role::Button, "撤销稍后").is_none());
}

#[test]
fn selected_snoozed_item_falls_back_by_seq_when_restored_or_expired() {
    let item5 = snoozed(
        5,
        "Later 5",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 3600,
    );
    let item2 = snoozed(
        2,
        "Later 2",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 7200,
    );
    let (app, _actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![],
        vec![item5, item2.clone()],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Later 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));

    let restored = notice(5, "Later 5", "TaskCompleted", false, false);
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![restored],
            vec![item2],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(2));
    assert!(has_label(&window, "Later 5"));
    assert!(has_label(&window, "Later 2"));
    assert!(window.app.board.inbox.later_pending.is_empty());
}

#[test]
fn snapshot_applies_selected_active_to_snooze_fallback_by_seq() {
    let notices = vec![
        notice(5, "Notice 5", "TaskCompleted", false, false),
        notice(4, "Notice 4", "TaskCompleted", false, false),
    ];
    let (app, _actions, updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        notices.clone(),
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Notice 5");
    assert_eq!(window.app.board.inbox.selected, Some(5));

    let snoozed_five = snoozed(
        5,
        "Notice 5",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 3600,
    );
    updates
        .try_send(Update::Snapshot(Box::new(later_snapshot(
            aster_protocol::Role::Operator,
            true,
            vec![notices[1].clone()],
            vec![snoozed_five],
        ))))
        .unwrap();
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(4));
    assert!(window.find(Role::Label, "Notice 5").is_some());
}

#[test]
fn active_snoozes_do_not_count_as_active_unread_and_navigation_shows_later_count() {
    let notice5 = notice(5, "Notice 5", "TaskCompleted", false, false);
    let (mut app, mut actions) =
        inbox_app(aster_protocol::Role::Operator, true, vec![notice5], vec![]);
    app.view.later = true;
    app.view.server_now = LATER_NOW;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert_eq!(window.app.inbox_counts(), (1, 0));

    click_label(&mut window, "Notice 5");
    window.click(Role::Button, "1 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 5,
            until: Some(_)
        }
    ));
    assert_eq!(window.app.inbox_counts(), (0, 1));
    assert!(window.find(Role::Label, "1 稍后").is_some());
    assert!(window.find(Role::Label, "1 未读").is_none());
}

#[test]
fn overview_answers_in_place_without_changing_inbox_selection() {
    let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
    question.reference = Some("q-5".into());
    let mut running = card("session-5", "running", Some("task-5"));
    running.questions = 1;
    let (mut app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![question],
        vec![running],
    );
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 950), app);
    window.click(Role::Tab, "待处理");
    window.frame();
    window.click(Role::Button, "开始处理");
    window.frame();
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Load {
            seq: 5,
            epoch: 1,
            ..
        }
    ));
    let view = inbox::AgentQuestionView {
        session: "session-5".into(),
        task: "task-5".into(),
        question: agent_question("q-5", "Continue?", vec![select_field()]),
    };
    updates
        .try_send(inbox_update(
            5,
            1,
            loaded(inbox::Loaded::AgentQuestion(Ok(view))),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "发送回答");
    window.frame();
    assert!(
        matches!(recv_inbox(&mut actions),inbox::Request::AnswerQuestion{seq:5,epoch:2,session,task,id,..} if session=="session-5" && task=="task-5" && id=="q-5")
    );
    updates
        .try_send(inbox_update(5, 2, inbox::Outcome::Written(Ok(()))))
        .unwrap();
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 5, seen: true }))
    ));
    assert!(window.app.page == Page::Overview);
    assert_eq!(window.app.board.inbox.selected, None);
}

#[test]
fn overview_only_offers_current_scoped_actionable_notices() {
    for (session, waiting, reference, expected) in [
        ("session-5", true, Some("approval"), true),
        ("session-6", true, Some("approval"), false),
        ("session-5", false, Some("approval"), false),
        ("session-5", true, None, false),
    ] {
        let mut n = notice(5, "Review", "PermissionRequested", false, waiting);
        n.reference = reference.map(str::to_owned);
        let mut item = card(session, "running", None);
        item.questions = 1;
        let (mut app, _actions) = overview_app(aster_protocol::Role::Viewer, true, vec![item]);
        app.view.notices = vec![n];
        let mut window = Harness::with(Setup::new().size(660, 800), app);
        window.click(Role::Tab, "待处理");
        window.frame();
        assert_eq!(window.find(Role::Button, "查看审批").is_some(), expected);
        assert!(window.find(Role::Button, "允许").is_none());
    }
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn overview_groups_by_project_prioritizes_waiting_and_collapses() {
    use super::overview::{Row, group_rows, priority};
    let mut waiting = card("n-wait", "running", Some("t"));
    waiting.session.project = Some("north".into());
    waiting.pending = 1;
    waiting.updated = 10;
    let mut running = card("n-run", "running", Some("t"));
    running.session.project = Some("north".into());
    running.updated = 30;
    let mut running_newer = card("n-run2", "running", Some("t"));
    running_newer.session.project = Some("north".into());
    running_newer.updated = 80;
    let mut idle = card("n-idle", "idle", None);
    idle.session.project = Some("north".into());
    idle.updated = 50;
    let mut failed = card("s-fail", "failed", None);
    failed.session.project = Some("south".into());
    failed.updated = 20;
    let mut loose = card("loose", "completed", None);
    loose.updated = 40;
    let mut view = View::default();
    view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["CLI".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["CLI".into()],
        },
    ];
    let cards = vec![&idle, &running, &running_newer, &waiting, &failed, &loose];
    let labels: Vec<String> = group_rows(&view, cards.clone(), &BTreeSet::new(), false)
        .iter()
        .map(|row| match row {
            Row::Group {
                title,
                count,
                waiting,
                collapsed,
                ..
            } => format!("group:{title}:{count}:{waiting}:{collapsed}"),
            Row::Session(card) => format!("session:{}", card.session.id),
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            "group:North:4:1:false".to_string(),
            "session:n-wait".to_string(),
            "session:n-run2".to_string(),
            "session:n-run".to_string(),
            "session:n-idle".to_string(),
            "group:South:1:0:false".to_string(),
            "session:s-fail".to_string(),
            "group:不在项目里:1:0:false".to_string(),
            "session:loose".to_string(),
        ]
    );
    assert_eq!(priority(&waiting), 0);
    assert_eq!(priority(&running), 1);
    assert_eq!(priority(&failed), 2);
    assert_eq!(priority(&idle), 3);

    let collapsed = BTreeSet::from(["north".to_string()]);
    let rows = group_rows(&view, cards.clone(), &collapsed, false);
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::Group { key, collapsed: true, waiting: 1, count: 4, .. } if key == "north"
    )));
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, Row::Session(card) if card.session.id == "n-wait"))
    );
    // Active search or filters force matching rows to stay expanded.
    let rows = group_rows(&view, cards, &collapsed, true);
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::Group { key, collapsed: false, .. } if key == "north"
    )));
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::Session(card) if card.session.id == "n-wait"))
    );
}

#[test]
fn overview_preview_line_uses_first_line_and_falls_back_to_agent_state() {
    use super::overview::{preview_line, relative_time, status_text};
    let mut item = card("s", "running", Some("t"));
    item.preview = "first line\nsecond line".into();
    assert_eq!(preview_line(&item), "first line");
    item.preview = "  \nsecond line".into();
    assert_eq!(preview_line(&item), "CLI · 执行中");
    item.state = "completed".into();
    item.preview.clear();
    assert_eq!(preview_line(&item), "CLI · 已完成");
    item.pending = 1;
    assert_eq!(status_text(&item), "待审批");
    assert_eq!(preview_line(&item), "CLI · 待审批");
    assert_eq!(relative_time(0, 1_700_000_000), "刚刚");
    assert_eq!(relative_time(1_700_000_000 - 30, 1_700_000_000), "刚刚");
    assert_eq!(relative_time(1_700_000_000 - 300, 1_700_000_000), "5m");
    assert_eq!(relative_time(1_700_000_000 - 7200, 1_700_000_000), "2h");
    assert_eq!(
        relative_time(1_700_000_000 - 3 * 86400, 1_700_000_000),
        "3d"
    );
}

#[test]
fn overview_collapses_project_groups_and_expands_on_search() {
    let mut north = card("n1", "idle", None);
    north.session.project = Some("north".into());
    let mut south = card("s1", "idle", None);
    south.session.project = Some("south".into());
    let (mut app, _actions) =
        overview_app(aster_protocol::Role::Operator, true, vec![north, south]);
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["CLI".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["CLI".into()],
        },
    ];
    app.board.collapsed_groups.insert("north".into());
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Label, "Session n1").is_none());
    assert!(window.find(Role::Label, "Session s1").is_some());
    assert!(window.find(Role::Label, "North").is_some());

    click_label(&mut window, "North");
    assert!(window.find(Role::Label, "Session n1").is_some());
    click_label(&mut window, "North");
    assert!(window.find(Role::Label, "Session n1").is_none());

    let input = window.only(Role::TextInput).center();
    window.click_at(input);
    window.type_text("n1");
    window.frame();
    assert!(window.find(Role::Label, "Session n1").is_some());
}

#[test]
fn overview_empty_states_distinguish_quiet_and_filtered() {
    let (app, _actions) = overview_app(aster_protocol::Role::Operator, true, vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Label, "现在都很安静").is_some());
    assert!(
        window
            .find(Role::Label, "当前没有运行中或等待处理的会话")
            .is_some()
    );
    let input = window.only(Role::TextInput).center();
    window.click_at(input);
    window.type_text("nothing");
    window.frame();
    assert!(window.find(Role::Label, "没有匹配的会话").is_some());
    window.click(Role::Button, "清除筛选");
    window.frame();
    assert!(window.find(Role::Label, "现在都很安静").is_some());
}

#[test]
fn overview_inbox_switcher_switches_pages_and_shows_real_counts() {
    let waiting = notice(5, "Waiting", "AgentQuestion", false, true);
    let (mut app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("session-5", "running", Some("task-5"))],
    );
    app.view.notices = vec![waiting];
    app.page = Page::Overview;
    let mut window = overview_shell(app);
    assert!(window.find(Role::Label, "1 件等待处理").is_some());
    window.click(Role::Button, "收件箱");
    window.frame();
    assert!(window.app.0.page == Page::Inbox);
    assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
    assert!(window.find(Role::Button, "全部标为已读").is_some());
    window.click(Role::Button, "总览");
    window.frame();
    assert!(window.app.0.page == Page::Overview);
}

#[test]
fn overview_inbox_switcher_shows_unread_dot_without_waiting() {
    let done = notice(4, "Done", "TaskCompleted", false, false);
    let (mut app, _actions) = overview_app(aster_protocol::Role::Operator, true, vec![]);
    app.view.notices = vec![done];
    let window = overview_shell(app);
    assert!(window.find(Role::Image, "有未读通知").is_some());
    assert!(window.find(Role::Label, "1 件等待处理").is_none());
}

#[test]
fn overview_selection_toggles_pick_select_all_and_exit_clears() {
    let cards = vec![
        card("a", "running", Some("task-a")),
        card("b", "completed", None),
    ];
    let (app, _actions) = overview_app(aster_protocol::Role::Operator, true, cards);
    let mut window = overview_shell(app);
    window.click(Role::Button, "选择");
    window.frame();
    assert!(window.app.0.board.overview_selecting);

    click_shell_label(&mut window, "Session a");
    assert!(window.app.0.board.picked.contains("a"));
    assert!(window.app.0.page == Page::Overview);

    window.click(Role::Button, "全选当前结果");
    window.frame();
    assert_eq!(window.app.0.board.picked.len(), 2);
    window.click(Role::Button, "清空");
    window.frame();
    assert!(window.app.0.board.picked.is_empty());

    click_shell_label(&mut window, "Session b");
    assert!(window.app.0.board.picked.contains("b"));
    window.click(Role::Button, "完成");
    window.frame();
    assert!(!window.app.0.board.overview_selecting);
    assert!(window.app.0.board.picked.is_empty());

    window.click(Role::Button, "选择");
    window.frame();
    click_shell_label(&mut window, "Session a");
    window.click(Role::Button, "取消");
    window.frame();
    assert!(!window.app.0.board.overview_selecting);
    assert!(window.app.0.board.picked.is_empty());
}

#[test]
fn overview_batch_stop_freezes_targets_and_skips_changed_current_task() {
    let cards = vec![
        card("s1", "running", Some("task-1")),
        card("s2", "running", Some("task-2")),
        card("s3", "completed", None),
    ];
    let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, cards);
    let mut window = overview_shell(app);
    window.click(Role::Button, "选择");
    window.frame();
    window.click(Role::Button, "全选当前结果");
    window.frame();
    assert!(window.find(Role::Button, "停止 2 件").is_some());
    window.click(Role::Button, "停止 2 件");
    window.frame();
    assert!(
        window
            .find(Role::Label, "将停止 2 个运行中的任务。")
            .is_some()
    );
    assert!(
        window
            .find(Role::Label, "已跳过 1 个非运行会话。")
            .is_some()
    );
    assert!(actions.try_recv().is_err());

    // s2 moved on to a new task before confirmation: it must be skipped, never cancelled.
    window.app.0.view.cards[1].current_task = Some("task-3".into());
    window.frame();
    assert!(
        window
            .find(Role::Label, "有 1 个任务已变化或结束，确认时将跳过这些项。")
            .is_some()
    );
    window.click(Role::Button, "确认停止");
    match actions.try_recv() {
        Ok(Action::CancelBatch(targets)) => {
            assert_eq!(targets, vec![("s1".to_string(), "task-1".to_string())])
        }
        _ => panic!("expected one cancel batch"),
    }
    assert!(actions.try_recv().is_err());
    assert!(window.app.0.notice.contains("跳过 2"));
    assert!(window.find(Role::Button, "确认停止").is_none());
}

#[test]
fn overview_batch_stop_all_stale_refreshes_without_cancelling() {
    let (app, mut actions) = overview_app(
        aster_protocol::Role::Operator,
        true,
        vec![card("s1", "running", Some("task-1"))],
    );
    let mut window = overview_shell(app);
    window.click(Role::Button, "选择");
    window.frame();
    window.click(Role::Button, "全选当前结果");
    window.frame();
    window.click(Role::Button, "停止 1 件");
    window.frame();
    window.app.0.view.cards[0].state = "completed".into();
    window.frame();
    window.click(Role::Button, "确认停止");
    assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
    assert!(actions.try_recv().is_err());
    assert!(window.app.0.error.contains("已跳过全部 1 项"));
}

#[test]
fn overview_batch_actions_require_online_runnable_role() {
    for (role, online) in [
        (aster_protocol::Role::Viewer, true),
        (aster_protocol::Role::Operator, false),
    ] {
        let (app, mut actions) =
            overview_app(role, online, vec![card("s1", "running", Some("task-1"))]);
        let mut window = overview_shell(app);
        window.click(Role::Button, "选择");
        window.frame();
        window.click(Role::Button, "全选当前结果");
        window.frame();
        assert!(
            window.get(Role::Button, "停止 1 件").node.is_disabled(),
            "{} online={online} stop",
            role.name()
        );
        assert!(
            window.get(Role::Button, "归档 1 件").node.is_disabled(),
            "{} online={online} archive",
            role.name()
        );
        window.click(Role::Button, "停止 1 件");
        window.click(Role::Button, "归档 1 件");
        assert!(actions.try_recv().is_err());
        assert!(window.find(Role::Button, "确认停止").is_none());
        assert!(window.find(Role::Button, "确认归档").is_none());
    }
}

#[test]
fn overview_batch_archive_freezes_targets_and_excludes_active_workflows() {
    let mut flow = card("b", "completed", None);
    flow.active_workflows = 1;
    let cards = vec![
        card("a", "completed", None),
        flow,
        card("c", "running", Some("task-c")),
    ];
    let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, cards);
    let mut window = overview_shell(app);
    window.click(Role::Button, "选择");
    window.frame();
    window.click(Role::Button, "全选当前结果");
    window.frame();
    assert!(window.find(Role::Button, "归档 3 件").is_some());
    window.click(Role::Button, "归档 3 件");
    window.frame();
    assert!(
        window
            .find(
                Role::Label,
                "将归档 2 个会话，排除 1 个仍有活动工作流的会话。"
            )
            .is_some()
    );
    assert!(actions.try_recv().is_err());

    // Changing the selection while the dialog is open must not change the frozen targets.
    window.app.0.board.picked.clear();
    window.frame();
    window.click(Role::Button, "确认归档");
    match actions.try_recv() {
        Ok(Action::ArchivePickedBatch(sessions)) => {
            assert_eq!(sessions, vec!["a".to_string(), "c".to_string()])
        }
        _ => panic!("expected one picked archive batch"),
    }
    assert!(actions.try_recv().is_err());
    assert!(window.app.0.notice.is_empty());
}

#[test]
fn overview_batch_archive_skips_targets_that_gained_active_workflows() {
    let cards = vec![card("a", "completed", None), card("c", "completed", None)];
    let (app, mut actions) = overview_app(aster_protocol::Role::Operator, true, cards);
    let mut window = overview_shell(app);
    window.click(Role::Button, "选择");
    window.frame();
    window.click(Role::Button, "全选当前结果");
    window.frame();
    window.click(Role::Button, "归档 2 件");
    window.frame();
    window.app.0.view.cards[1].active_workflows = 1;
    window.frame();
    assert!(
        window
            .find(Role::Label, "有 1 个目标会话状态已变化，确认时将跳过。")
            .is_some()
    );
    window.click(Role::Button, "确认归档");
    match actions.try_recv() {
        Ok(Action::ArchivePickedBatch(sessions)) => {
            assert_eq!(sessions, vec!["a".to_string()])
        }
        _ => panic!("expected one picked archive batch"),
    }
    assert!(actions.try_recv().is_err());
    assert!(window.app.0.notice.contains("跳过 1"));
}

#[test]
fn inbox_project_filter_scopes_visible_notices_and_never_marks_other_projects_read() {
    let cards = vec![
        project_card("session-4", None),
        project_card("session-3", Some("north")),
        project_card("session-2", Some("south")),
        project_card("session-1", Some("north")),
    ];
    let notices = vec![
        notice(4, "Loose task", "TaskCompleted", false, false),
        notice(3, "North task", "TaskCompleted", false, false),
        notice(2, "South task", "TaskCompleted", false, false),
        notice(1, "North approval", "PermissionRequested", false, true),
    ];
    let (mut app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["CLI".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["CLI".into()],
        },
    ];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Button, "全部标为已读").is_some());

    let combo = window.only(Role::ComboBox).center();
    window.click_at(combo);
    window.click(Role::ListBoxOption, "North");
    window.frame();
    assert_eq!(window.app.board.inbox_project, "north");
    assert!(has_label(&window, "North task"));
    assert!(has_label(&window, "North approval"));
    assert!(!has_label(&window, "South task"));
    assert!(!has_label(&window, "Loose task"));
    assert!(window.find(Role::Button, "全部标为已读").is_none());
    assert!(
        window
            .find(Role::Label, "项目筛选中，请逐条标为已读")
            .is_some()
    );

    click_label(&mut window, "North task");
    click_detail_button(&mut window, "标为已读");
    assert!(matches!(
        recv_call(&mut actions),
        Call::SetNotice { seq: 3, seen: true }
    ));
    assert!(actions.try_recv().is_err());

    let combo = window.only(Role::ComboBox).center();
    window.click_at(combo);
    window.click(Role::ListBoxOption, "全部项目");
    window.frame();
    assert_eq!(window.app.board.inbox_project, "");
    assert!(has_label(&window, "South task"));
    assert!(has_label(&window, "Loose task"));
    window.click(Role::Button, "全部标为已读");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::MarkRead { through: 4 }
    ));
    assert!(
        !window
            .app
            .view
            .notices
            .iter()
            .find(|n| n.seq == 2)
            .unwrap()
            .seen
    );

    let combo = window.only(Role::ComboBox).center();
    window.click_at(combo);
    window.click(Role::ListBoxOption, "无项目");
    window.frame();
    assert!(has_label(&window, "Loose task"));
    assert!(!has_label(&window, "South task"));
}

#[test]
fn later_custom_hours_validates_and_snoozes() {
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, _updates) = later_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![done.clone()],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Done 4");
    assert!(window.find(Role::Button, "4 小时").is_some());
    assert!(window.find(Role::Button, "自定义…").is_some());
    window.click(Role::Button, "自定义…");
    window.frame();
    assert!(window.find(Role::Label, "将通知 #4 延后处理。").is_some());
    assert!(window.only(Role::TextInput).center().0 > 0.);

    for input in ["0", "721", "abc", ""] {
        window.app.board.later_custom.as_mut().unwrap().hours = input.into();
        window.frame();
        window.click(Role::Button, "确认稍后");
        window.frame();
        assert!(
            window
                .find(Role::Label, "请输入 1 到 720 之间的小时数。")
                .is_some(),
            "input={input:?}"
        );
        assert!(actions.try_recv().is_err(), "input={input:?}");
        assert!(window.app.board.later_custom.is_some(), "input={input:?}");
    }

    window.app.board.later_custom.as_mut().unwrap().hours = "4".into();
    window.frame();
    window.click(Role::Button, "确认稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 4,
            until: Some(until)
        } if until == LATER_NOW + 4 * 3600
    ));
    assert!(window.app.board.later_custom.is_none());
    assert!(window.find(Role::Label, "将通知 #4 延后处理。").is_none());
}

#[test]
fn later_custom_dialog_counts_units_and_echoes_the_deadline_before_confirming() {
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, _updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, vec![done], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Done 4");
    window.click(Role::Button, "自定义…");
    window.frame();
    assert!(window.find(Role::Tab, "小时").is_some());
    assert!(window.find(Role::Tab, "天").is_some());

    // The deadline is echoed while typing, before any click.
    window.app.board.later_custom.as_mut().unwrap().hours = "2".into();
    window.frame();
    assert!(window.find(Role::Label, "到期时间：2 小时后").is_some());
    assert!(actions.try_recv().is_err());

    // The same amount counted in days reads differently, hint included.
    window.click(Role::Tab, "天");
    window.frame();
    assert!(window.find(Role::Label, "到期时间：2 天后").is_some());
    assert!(
        window
            .find(Role::Label, "请输入 1 到 30 之间的天数。")
            .is_some()
    );

    // An out-of-range amount says why before the confirm click, and still blocks it.
    window.app.board.later_custom.as_mut().unwrap().hours = "31".into();
    window.frame();
    assert!(
        window
            .find(Role::Label, "31 天 超过 720 小时上限。")
            .is_some()
    );
    window.click(Role::Button, "确认稍后");
    window.frame();
    assert!(actions.try_recv().is_err());
    assert!(window.app.board.later_custom.is_some());

    window.app.board.later_custom.as_mut().unwrap().hours = "2".into();
    window.frame();
    window.click(Role::Button, "确认稍后");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 4,
            until: Some(until)
        } if until == LATER_NOW + 2 * 86_400
    ));
    assert!(window.app.board.later_custom.is_none());
}

#[test]
fn narrow_inbox_keeps_both_counts_and_the_project_filter_hint_visible() {
    let cards = vec![
        project_card("session-4", None),
        project_card("session-3", Some("north")),
    ];
    let notices = vec![
        notice(4, "Loose task", "TaskCompleted", false, false),
        notice(3, "North task", "TaskCompleted", false, false),
    ];
    let (mut app, _actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    app.view.later = true;
    app.view.later_loaded = true;
    app.view.server_now = LATER_NOW;
    app.view.snoozed = vec![snoozed(
        5,
        "Later 5",
        "TaskCompleted",
        false,
        false,
        LATER_NOW + 3600,
    )];
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec![],
    }];
    let mut window = Harness::with(Setup::new().size(420, 820), app);
    assert!(window.find(Role::Label, "2 未读 · 1 稍后").is_some());

    let combo = window.only(Role::ComboBox).center();
    window.click_at(combo);
    window.click(Role::ListBoxOption, "North");
    window.frame();
    assert_eq!(window.app.board.inbox_project, "north");
    assert!(
        window
            .find(Role::Label, "项目筛选中，请逐条标为已读")
            .is_some()
    );
}

#[test]
fn later_4_hour_preset_snoozes_with_exact_deadline() {
    let done = notice(4, "Done 4", "TaskCompleted", false, false);
    let (app, mut actions, _updates) =
        later_app_with_updates(aster_protocol::Role::Operator, true, vec![done], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Done 4");
    window.click(Role::Button, "4 小时");
    window.frame();
    assert!(matches!(
        recv_call(&mut actions),
        Call::Later {
            seq: 4,
            until: Some(until)
        } if until == LATER_NOW + 4 * 3600
    ));
}

fn top_strip_rgb(window: &Harness<Desktop>, label: &str) -> (i32, i32, i32) {
    let rect = window.get(Role::Button, label).rect();
    assert!(
        rect.w > 24.0 && rect.h >= 20.0,
        "{label} button must be visible"
    );
    let snapshot = window.snapshot();
    let mut sums = (0i32, 0i32, 0i32);
    let points = [-12.0f32, -6.0, 0.0, 6.0, 12.0];
    for dx in points {
        let x = (rect.x + rect.w * 0.5 + dx).round().max(0.0) as u32;
        let y = (rect.y + 2.5).round().max(0.0) as u32;
        let pixel = snapshot.pixels[(y * snapshot.width + x) as usize];
        sums.0 += ((pixel >> 16) & 0xff) as i32;
        sums.1 += ((pixel >> 8) & 0xff) as i32;
        sums.2 += (pixel & 0xff) as i32;
    }
    let n = points.len() as i32;
    (sums.0 / n, sums.1 / n, sums.2 / n)
}

#[test]
fn inbox_selection_auto_loads_direct_item_once_without_frame_resends() {
    let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
    question.reference = Some("q-5".into());
    let mut approval = notice(4, "Approval 4", "PermissionRequested", false, true);
    approval.reference = Some("approval-4".into());
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![question, approval],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(
        actions.try_recv().is_err(),
        "nothing auto-loads before selection"
    );

    click_label(&mut window, "Question 5");
    let first_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected auto-load {other:?}"),
    };
    for _ in 0..4 {
        window.frame();
        assert!(
            actions.try_recv().is_err(),
            "selected item must not reload per frame"
        );
    }
    assert_eq!(window.app.board.inbox.loading.get(&5), Some(&first_epoch));

    updates
        .try_send(inbox_update(
            5,
            first_epoch,
            loaded(inbox::Loaded::AgentQuestion(Ok(inbox::AgentQuestionView {
                session: "session-5".into(),
                task: "task-5".into(),
                question: agent_question("q-5", "Continue directly?", vec![select_field()]),
            }))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Continue directly?").is_some());
    assert!(window.find(Role::Button, "开始处理").is_none());

    click_label(&mut window, "Approval 4");
    let second_epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 4, epoch, .. } => epoch,
        other => panic!("unexpected second auto-load {other:?}"),
    };
    assert_ne!(first_epoch, second_epoch);
    for _ in 0..3 {
        window.frame();
        assert!(
            actions.try_recv().is_err(),
            "second selection also loads once"
        );
    }
}

#[test]
fn inbox_auto_load_failure_does_not_loop_and_manual_retry_recovers() {
    let mut question = notice(5, "Question 5", "AgentQuestion", false, true);
    question.reference = Some("q-5".into());
    let (mut app, _actions, _updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, vec![question], vec![]);
    let _hold = break_action_channel(&mut app, false);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question 5");
    assert!(window.app.error.contains("请求队列暂不可用"));
    assert!(window.app.board.inbox.loading.is_empty());
    assert!(!window.app.board.inbox.loaded.contains_key(&5));

    // Restore a healthy channel: the failed automatic attempt must not retry itself.
    let (sender, mut recovered) = mpsc::channel(16);
    window.app.actions = sender;
    for _ in 0..4 {
        window.frame();
        assert!(
            recovered.try_recv().is_err(),
            "no per-frame retry after failed auto-load"
        );
    }
    assert!(window.find(Role::Button, "开始处理").is_some());

    window.click(Role::Button, "开始处理");
    window.frame();
    assert!(matches!(
        recv_inbox(&mut recovered),
        inbox::Request::Load { seq: 5, .. }
    ));
    window.frame();
    assert!(recovered.try_recv().is_err());
}

#[test]
fn inbox_allows_once_soft_style_and_prioritizes_action_over_later_and_metadata() {
    let mut approval_notice = notice(5, "Approval 5", "PermissionRequested", false, true);
    approval_notice.reference = Some("approval-5".into());
    let (mut app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![approval_notice],
        vec![],
    );
    app.view.later = true;
    app.view.later_loaded = true;
    app.view.server_now = LATER_NOW;
    let mut window = Harness::with(Setup::new().size(1240, 1200), app);
    click_label(&mut window, "Approval 5");
    let epoch = match recv_inbox(&mut actions) {
        inbox::Request::Load { seq: 5, epoch, .. } => epoch,
        other => panic!("unexpected auto-load {other:?}"),
    };
    updates
        .try_send(inbox_update(
            5,
            epoch,
            loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                approval: pending_approval("approval-5", "session-5", "{\"command\":\"ls\"}"),
            }))),
        ))
        .unwrap();
    window.frame();

    assert!(window.find(Role::Button, "批准一次").is_none());
    assert!(window.find(Role::Button, "允许一次").is_some());
    assert!(window.find(Role::Button, "打开对应会话").is_some());
    let allow_y = window.get(Role::Button, "允许一次").center().1;
    let later_y = window.get(Role::Button, "1 小时").center().1;
    let meta_y = window.get(Role::Label, "通知信息").center().1;
    assert!(
        allow_y < later_y,
        "approval action above Later: {allow_y} vs {later_y}"
    );
    assert!(
        later_y < meta_y,
        "Later above metadata: {later_y} vs {meta_y}"
    );

    let (ar, _ag, ab) = top_strip_rgb(&window, "允许一次");
    assert!(
        ar > 200 && ab - ar > 10,
        "允许一次 uses soft blue bg: ({ar}, {ab})"
    );
    let (or, _og, ob) = top_strip_rgb(&window, "打开对应会话");
    assert!(
        or > 220 && (ob - or).abs() <= 4,
        "打开对应会话 is neutral secondary outline, not blue primary: ({or}, {ob})"
    );

    window.click(Role::Button, "允许一次");
    window.frame();
    match recv_inbox(&mut actions) {
        inbox::Request::Decide {
            seq: 5, id, allow, ..
        } => {
            assert_eq!(id, "approval-5");
            assert!(allow);
        }
        other => panic!("unexpected decide {other:?}"),
    }
}

#[test]
fn inbox_technical_details_collapse_uuids_and_raw_kind_with_copy_entries() {
    let session_id = "11111111-2222-4333-8444-555555555555";
    let reference_id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    let mut session_card = card(session_id, "completed", None);
    session_card.session.title = "支付服务会话".into();
    let mut item = notice(5, "构建完成详情", "TaskCompleted", true, false);
    item.session = session_id.into();
    item.reference = Some(reference_id.into());
    let (app, _actions) = inbox_app(
        aster_protocol::Role::Operator,
        true,
        vec![item],
        vec![session_card],
    );
    let mut window = Harness::with(Setup::new().size(1240, 1100), app);
    click_label(&mut window, "构建完成详情");

    assert!(window.find(Role::Label, "通知信息").is_some());
    assert!(window.find(Role::Label, "支付服务会话").is_some());
    assert!(window.find(Role::Label, "TaskCompleted").is_none());
    assert!(window.find(Role::Label, session_id).is_none());
    assert!(window.find(Role::Label, reference_id).is_none());

    window.click(Role::Button, "技术详情");
    window.frame();
    assert!(window.find(Role::Label, "原始类型").is_some());
    assert!(window.find(Role::Label, "TaskCompleted").is_some());
    assert!(window.find(Role::Label, session_id).is_some());
    assert!(window.find(Role::Label, reference_id).is_some());

    let copied_type = window.click(Role::Button, "复制原始类型");
    assert_eq!(copied_type.clipboard.as_deref(), Some("TaskCompleted"));
    let copied_session = window.click(Role::Button, "复制会话 ID");
    assert_eq!(copied_session.clipboard.as_deref(), Some(session_id));
    let copied_ref = window.click(Role::Button, "复制关联记录");
    assert_eq!(copied_ref.clipboard.as_deref(), Some(reference_id));

    window.click(Role::Button, "技术详情");
    window.frame();
    assert!(window.find(Role::Label, session_id).is_none());
    assert!(window.find(Role::Label, "TaskCompleted").is_none());
}

#[test]
fn inbox_all_with_empty_project_filter_offers_clear_filter_without_switch_to_all_hint() {
    use super::activity::Filter;
    let cards = vec![
        project_card("session-s", Some("south")),
        project_card("session-n", Some("north")),
    ];
    let notices = vec![notice(
        2,
        "South only notice",
        "TaskCompleted",
        false,
        false,
    )];
    let (mut app, mut actions) = inbox_app(aster_protocol::Role::Operator, true, notices, cards);
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec![],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec![],
        },
    ];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert_eq!(window.app.board.inbox.filter, Filter::All);

    // Even when the project has zero notices at all (notice_count == 0).
    window.click_at(window.only(Role::ComboBox).center());
    window.click(Role::ListBoxOption, "North");
    window.frame();
    assert_eq!(window.app.board.inbox_project, "north");
    assert!(window.find(Role::Label, "还没有通知").is_none());
    assert!(
        window
            .find(Role::Label, "当前项目筛选下没有匹配的通知。")
            .is_some()
    );
    assert!(
        window
            .find(Role::Label, "可切换到「全部」查看最近的动态。")
            .is_none()
    );
    window.click(Role::Button, "清除筛选");
    window.frame();
    assert!(window.app.board.inbox_project.is_empty());
    assert_eq!(window.app.board.inbox.filter, Filter::All);
    assert!(has_label(&window, "South only notice"));
    assert!(actions.try_recv().is_err());

    // Project has a notice, but the active type filter hides it under Filter != All.
    let mut north_task = notice(3, "North task", "TaskCompleted", false, false);
    north_task.session = "session-n".into();
    window.app.view.notices.push(north_task);
    window.frame();
    window.click_at(window.only(Role::ComboBox).center());
    window.click(Role::ListBoxOption, "North");
    window.click(Role::Tab, "审批与提问");
    window.frame();
    assert!(window.find(Role::Label, "North task").is_none());
    assert!(window.find(Role::Button, "清除筛选").is_some());
    assert!(
        window
            .find(Role::Label, "可切换到「全部」查看最近的动态。")
            .is_none()
    );
    window.click(Role::Button, "清除筛选");
    window.frame();
    assert!(window.app.board.inbox_project.is_empty());
    assert_eq!(window.app.board.inbox.filter, Filter::All);
    assert!(has_label(&window, "North task"));
}

#[test]
fn inbox_acp_deny_always_confirms_the_selected_scope_and_prevents_duplicate_writes() {
    let mut n = notice(6, "Review", "PermissionRequested", false, true);
    n.reference = Some("approval-6".into());
    let (mut app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Admin, true, vec![n], vec![]);
    app.view.acp_permission_choices = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Review");
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Load {
            seq: 6,
            epoch: 1,
            ..
        }
    ));
    let mut approval = pending_approval(
        "approval-6",
        "session-6",
        r#"{"toolCall":{"title":"Read file"},"options":[{"kind":"allow_always","optionId":"yes"},{"kind":"reject_always","optionId":"never","name":"Tool B"}]}"#,
    );
    approval.kind = "agent".into();
    updates
        .try_send(inbox_update(
            6,
            1,
            loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
                approval,
            }))),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Button, "允许一次").is_none());
    window.click(Role::Button, "选择权限");
    window.click(Role::MenuItem, "始终拒绝 · Tool B");
    assert!(actions.try_recv().is_err());
    window.click(Role::Button, "确认始终拒绝");
    assert!(
        matches!(recv_inbox(&mut actions),inbox::Request::DecideAcp {
        seq:6,epoch:2,id,choice:aster_protocol::AcpDecision::Select {
            kind:aster_protocol::AcpPermissionKind::RejectAlways,option_id
        }
    } if id == "approval-6" && option_id == "never")
    );
    assert!(window.get(Role::Button, "选择权限").node.is_disabled());
    assert!(actions.try_recv().is_err());
}
