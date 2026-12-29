use super::*;
use cpui_test::{Harness, Role, Setup};

#[test]
fn workspace_tabs_dispatch_session_scoped_requests() {
    use aster_protocol::{Capabilities, WorkspaceAction as Op};
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.view.role = aster_protocol::Role::Admin;
    let (tx, mut actions) = mpsc::channel(8);
    app.actions = tx;
    app.view.active = Some(Session {
        id: "remote".into(),
        title: "Workspace".into(),
        agent: "CLI".into(),
        archived: false,
    });
    app.view.access = Capabilities {
        files: true,
        write_files: true,
        git: true,
        terminal: true,
        ..Default::default()
    };
    let mut window = Harness::with(Setup::new().size(1080, 740), app);
    for name in ["文件", "Git", "终端", "新建终端"] {
        window.click(Role::Button, name);
        let Action::Run(Call::Workspace { session, action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(session, "remote");
        match name {
            "文件" => assert!(matches!(action,Op::List{path} if path==".")),
            "Git" => assert!(matches!(action, Op::GitStatus)),
            "终端" => assert!(matches!(action, Op::Terminals)),
            _ => assert!(matches!(action, Op::OpenTerminal { rows: 24, cols: 80 })),
        }
    }
}

#[test]
fn file_editor_requests_save_and_dispatches_current_approval() {
    use aster_protocol::{Capabilities, FileEntry, Reply, WorkspaceAction as Op};
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.view.role = aster_protocol::Role::Admin;
    let (tx, mut actions) = mpsc::channel(8);
    app.actions = tx;
    app.view.active = Some(Session {
        id: "remote".into(),
        title: "Workspace".into(),
        agent: "CLI".into(),
        archived: false,
    });
    app.view.access = Capabilities {
        files: true,
        write_files: true,
        git: false,
        terminal: false,
        ..Default::default()
    };
    app.panel.receive(
        Op::List { path: ".".into() },
        Reply::Files(vec![FileEntry {
            name: "file.txt".into(),
            directory: false,
        }]),
    );
    let mut window = Harness::with(Setup::new().size(1080, 740), app);
    window.click(Role::Button, "文件");
    actions.try_recv().unwrap();
    window.click(Role::Button, "file.txt");
    let Action::Run(Call::Workspace { action, .. }) = actions.try_recv().unwrap() else {
        panic!()
    };
    window
        .app
        .panel
        .receive(action, Reply::Text("before\n".into()));
    window.frame();
    window.click(Role::Button, "编辑");
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("!");
    window.click(Role::Button, "请求保存");
    let Action::Run(Call::Workspace { action, .. }) = actions.try_recv().unwrap() else {
        panic!()
    };
    let Op::Write {
        path,
        content,
        expected,
    } = action
    else {
        panic!()
    };
    assert_eq!(path, "./file.txt");
    assert_eq!(expected, "before\n");
    assert!(content.contains('!'));
    window.app.review_open = true;
    window.app.view.approvals = vec![Approval {
        id: "approval-1".into(),
        session: "remote".into(),
        kind: "file_write".into(),
        details: "{}".into(),
        state: "pending".into(),
        decision: None,
    }];
    window.frame();
    window.click(Role::Button, "批准一次");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Decide { id, allow: true })) if id == "approval-1"
    ));
}

#[test]
fn theme_virtual_sessions_and_prompt_dispatch() {
    let url = "http://127.0.0.1:8787";
    let mut desktop = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    desktop.host = None;
    desktop.view.role = aster_protocol::Role::Admin;
    let (tx, mut actions) = mpsc::channel(4);
    desktop.actions = tx;
    desktop.view.agents.push("CLI".into());
    desktop.view.sessions = (0..10000)
        .map(|i| Session {
            id: i.to_string(),
            title: format!("Session {i}"),
            agent: "CLI".into(),
            archived: false,
        })
        .collect();
    desktop.view.active = Some(desktop.view.sessions[0].clone());
    desktop.draft = "test message".into();
    let mut window = Harness::with(Setup::new().size(1080, 740), desktop);
    window.click(Role::Button, "深色模式");
    assert!(window.app.dark);
    assert!(window.find(Role::Link, "Session 9999").is_none());
    window.click(Role::Link, "Session 1");
    assert!(matches!(actions.try_recv(),Ok(Action::Select(id)) if id=="1"));
    window.resize(800, 600);
    window.click(Role::Button, "发送");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::Submit{session,prompt,..})) if session=="0" && prompt=="test message")
    );
}

#[test]
fn account_roles_keyboard_board_and_drafts() {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (sender, mut actions) = mpsc::channel(16);
    app.actions = sender;
    let view = |id: &str, role| View {
        version: "test".into(),
        role,
        agents: vec!["CLI".into()],
        active: Some(Session {
            id: id.into(),
            title: id.into(),
            agent: "CLI".into(),
            archived: false,
        }),
        ..View::default()
    };
    app.pick(view("one", aster_protocol::Role::Operator));
    app.draft = "first draft".into();
    app.pick(view("two", aster_protocol::Role::Operator));
    assert!(app.draft.is_empty());
    app.draft = "another draft".into();
    app.pick(view("one", aster_protocol::Role::Operator));
    assert_eq!(app.draft, "first draft");
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::Submit{session,..})) if session=="one")
    );
    window.click(Role::Link, "工作台");
    assert!(window.app.page == Page::Overview);
    window.shortcut(Shortcut::command('f'));
    assert!(window.app.page == Page::Search);
    window.app.page = Page::Thread;
    window.app.pick(view("one", aster_protocol::Role::Viewer));
    window.frame();
    assert!(window.find(Role::Button, "发送").is_none());
    assert!(window.find(Role::Button, "新建会话").is_none());
    window.resize(640, 480);
    window.click(Role::Button, "展开侧栏");
    window.click(Role::Link, "收件箱");
    assert!(window.app.page == Page::Inbox);
}

#[test]
fn approval_preview_preserves_diff_and_markdown_is_bounded() {
    let a = Approval {
        id: "a".into(),
        session: "s".into(),
        kind: "file_write".into(),
        details: serde_json::json!({"path":"a","before":"old line\n","after":"新行\n"}).to_string(),
        state: "pending".into(),
        decision: None,
    };
    let text = content::review(&a);
    assert!(text.contains("-old line") && text.contains("+新行"));
    assert!(content::Document::parse(&"🌿".repeat(20000)).clipped);
}

#[test]
fn studio_template_saves_then_launches_on_current_session() {
    use aster_protocol::{FlowAction as Flow, Step};
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["alpha".into(), "beta".into()];
    app.view.active = Some(Session {
        id: "active".into(),
        title: "project".into(),
        agent: "beta".into(),
        archived: false,
    });
    app.page = Page::Studio;
    let (tx, mut queue) = mpsc::channel(8);
    app.actions = tx;
    let mut window = Harness::with(Setup::new().size(1100, 760), app);
    window.click(Role::Button, "从模板创建");
    window.click(Role::Button, "保存工作流");
    let Action::Run(call) = queue.try_recv().unwrap() else {
        panic!()
    };
    let Call::Workflow {
        action: Flow::Save { mut workflow },
    } = call.clone()
    else {
        panic!()
    };
    assert!(matches!(&workflow.nodes[0].step,Step::Agent{agent,..} if agent=="beta"));
    workflow.revision = 1;
    let id = workflow.id.clone();
    let requests = window.app.studio.receive(studio::Message::prepare(
        call,
        Reply::Workflow(workflow.clone()),
    ));
    window.app.studio.receive(studio::Message::prepare(
        requests[0].clone(),
        Reply::Workflows(vec![workflow]),
    ));
    window.frame();
    window.click(Role::Button, "运行工作流");
    let Action::Run(Call::Workflow {
        action: Flow::Start {
            id: actual,
            session,
            ..
        },
    }) = queue.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(actual, id);
    assert_eq!(session, "active");
}

fn chat_pane(id: &str) -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (sender, receiver) = mpsc::channel(12);
    app.actions = sender;
    app.view.role = aster_protocol::Role::Admin;
    let session = Session {
        id: id.into(),
        agent: "cli".into(),
        title: id.into(),
        archived: false,
    };
    app.view.active = Some(session.clone());
    app.view.sessions = vec![session];
    app.draft = format!("draft {id}");
    (app, receiver)
}

#[test]
fn split_send_shortcut_targets_focused_composer_only() {
    let (mut first, mut left) = chat_pane("left");
    let (mut second, mut right) = chat_pane("right");
    first.collapsed = true;
    second.focused = true;
    first.split = Some(Box::new(second));
    let mut window = Harness::with(Setup::new().size(1240, 820), first);
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(left.try_recv().is_err() && right.try_recv().is_err());
    let mut inputs: Vec<_> = window
        .all(Role::MultilineTextInput)
        .iter()
        .map(|node| node.center())
        .collect();
    inputs.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(inputs.len(), 2);
    window.click_at(inputs[1]);
    assert_eq!(window.focused().map(|node| node.center()), Some(inputs[1]));
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(
        matches!(right.try_recv(),Ok(Action::Run(Call::Submit{session,prompt,..})) if session=="right" && prompt=="draft right")
    );
    assert!(left.try_recv().is_err());
    window.click_at(inputs[0]);
    assert_eq!(window.focused().map(|node| node.center()), Some(inputs[0]));
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(
        matches!(left.try_recv(),Ok(Action::Run(Call::Submit{session,prompt,..})) if session=="left" && prompt=="draft left")
    );
    assert!(right.try_recv().is_err());
    window.key(cpui::Key::Enter);
    assert!(left.try_recv().is_err() && right.try_recv().is_err());
    assert!(window.app.draft.contains('\n'));
}

#[test]
fn select_note_preview_remove_and_send() {
    use aster_protocol::{Memory, MemoryScope};
    let (app, mut items) = chat_pane("notes");
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "记忆库");
    assert!(
        matches!(items.try_recv(),Ok(Action::Run(Call::Memory{session,..})) if session=="notes")
    );
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(items.try_recv().is_err());
    let note = Memory {
        scope: MemoryScope::Session,
        id: "note1".into(),
        revision: 4,
        title: "Review scope".into(),
        text: "Only check the API".into(),
        deleted: false,
        updated: 1,
    };
    window
        .app
        .composer
        .receive("notes".into(), Reply::Memories(vec![note.clone()]));
    window.frame();
    window.click(Role::Button, "引用");
    window.click(Role::Button, "返回对话");
    window.click(Role::Button, "查看 1 项");
    window.click(Role::Button, "完成");
    window.click(Role::Button, "发送");
    let Ok(Action::Run(Call::Compose {
        memories,
        files,
        session,
        ..
    })) = items.try_recv()
    else {
        panic!()
    };
    assert_eq!(session, "notes");
    assert_eq!(memories, vec![note.reference()]);
    assert!(files.is_empty());
    window.click(Role::Button, "移除引用");
    window.click(Role::Button, "发送");
    assert!(matches!(
        items.try_recv(),
        Ok(Action::Run(Call::Submit { .. }))
    ));
}

#[test]
fn welcome_switches_pairing_and_supports_compact_windows() {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.page = Page::Hosts;
    app.account.url = url.into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Button, "新建会话").is_none());
    window.click(Role::Button, "邀请配对");
    window.click(Role::Button, "深色模式");
    window.resize(606, 720);
    window.get(Role::Button, "申请配对");
    window.click(Role::Button, "访问令牌");
    window.get(Role::Button, "连接工作区");
}

#[test]
fn split_memory_drawer_only_belongs_to_its_pane() {
    let (mut first, mut left) = chat_pane("primary");
    let (mut second, mut right) = chat_pane("secondary");
    first.collapsed = true;
    second.focused = true;
    first.split = Some(Box::new(second));
    let mut window = Harness::with(Setup::new().size(1240, 820), first);
    let target = window
        .all(Role::Button)
        .into_iter()
        .find(|node| node.name() == Some("记忆库") && node.center().0 > 600.)
        .expect("right memory button");
    window.click_at(target.center());
    assert!(
        matches!(right.try_recv(),Ok(Action::Run(Call::Memory{session,..})) if session=="secondary")
    );
    assert!(left.try_recv().is_err());
    let closers = window
        .all(Role::Button)
        .into_iter()
        .filter(|node| node.name() == Some("关闭记忆库"))
        .count();
    assert_eq!(closers, 1);
    window.click(Role::Button, "关闭记忆库");
    window.frame();
    assert!(window.find(Role::Button, "关闭记忆库").is_none());
}
