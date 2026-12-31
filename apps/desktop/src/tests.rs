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
    let (tx, git) = watch::channel(None);
    app.git_watch = Some(tx);
    app.view.active = Some(Session {
        id: "remote".into(),
        title: "Workspace".into(),
        agent: "CLI".into(),
        archived: false,
        project: None,
        worktree: None,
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
        if name == "Git" {
            let watched = git.borrow();
            assert_eq!(watched.as_ref().unwrap().session, "remote");
            assert!(matches!(
                watched.as_ref().unwrap().call(None),
                Call::Workspace { session, action: Op::GitStatus } if session == "remote"
            ));
            assert!(actions.try_recv().is_err());
            continue;
        }
        let Action::Run(Call::Workspace { session, action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(session, "remote");
        match name {
            "文件" => assert!(matches!(action,Op::List{path} if path==".")),
            "终端" => {
                assert!(matches!(action, Op::Terminals));
                assert!(git.borrow().is_none());
            }
            _ => assert!(matches!(action, Op::OpenTerminal { rows: 24, cols: 80 })),
        }
    }
}

#[test]
fn project_scope_is_used_for_new_sessions_and_search() {
    let (mut app, mut actions) = chat_pane("north-session");
    app.view.agents = vec!["default-agent".into(), "cli".into()];
    app.view.active.as_mut().unwrap().project = Some("north".into());
    app.view.sessions[0] = app.view.active.as_ref().unwrap().clone();
    app.view.sessions.push(Session {
        id: "south-session".into(),
        title: "south-session".into(),
        agent: "cli".into(),
        archived: false,
        project: Some("south".into()),
        worktree: None,
    });
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North project".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South project".into(),
            agents: vec!["default-agent".into()],
        },
    ];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Link, "新建会话");
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.agent, "cli");
    window.type_text("Project work");
    window.click(Role::Button, "创建会话");
    assert!(matches!(
        actions.try_recv().unwrap(),
        Action::Run(Call::Create { project: Some(id), agent, .. }) if id == "north" && agent == "cli"
    ));
    window.app.project = "north".into();
    window.frame();
    assert!(window.find(Role::Link, "south-session").is_none());
    window.shortcut(Shortcut::command('f'));
    window.type_text("project marker");
    window.click(Role::Button, "搜索");
    assert!(matches!(
        actions.try_recv().unwrap(),
        Action::Run(Call::Search { project: Some(id), query, .. }) if id == "north" && query == "project marker"
    ));
}

#[test]
fn command_palette_and_message_search_navigate_to_the_target() {
    let (mut app, mut actions) = chat_pane("workspace");
    let session = app.view.active.as_ref().unwrap().clone();
    app.view.history = (0..40)
        .map(|index| {
            serde_json::from_value(serde_json::json!({
                "id": format!("turn-{index}"),
                "session": session.id,
                "prompt": format!("Question {index}"),
                "output": format!("Answer {index}"),
                "state": "completed"
            }))
            .unwrap()
        })
        .collect();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Label, "Question 3").is_none());
    window.shortcut(Shortcut::command('k'));
    window.type_text("workspace");
    window.key(cpui::Key::Enter);
    assert!(matches!(actions.try_recv().unwrap(), Action::Select(id) if id == session.id));
    window.shortcut(Shortcut::command('f'));
    window.app.hits = Some(vec![Hit {
        session,
        task: Some("turn-3".into()),
        source: "output".into(),
        snippet: "Answer 3".into(),
    }]);
    window.frame();
    window.click(Role::Button, "打开搜索结果");
    window.frame();
    assert!(window.find(Role::Label, "Question 3").is_some());
    assert!(window.app.reveal_turn.is_none());
}

#[test]
fn returning_to_a_server_restores_its_position_and_in_memory_draft() {
    let (mut app, _) = chat_pane("same-session-id");
    let first = app.address.clone();
    let second = "http://127.0.0.1:8790".to_owned();
    let second_host = Host::new(&second, "fixture-second-key".into()).unwrap();
    app.account.remember(&first, &app.current);
    app.account.remember(&second, &second_host);
    let mut session = app.view.active.clone().unwrap();
    session.project = Some("workspace".into());
    let project = Project {
        id: "workspace".into(),
        title: "Workspace".into(),
        agents: vec!["cli".into()],
    };
    app.project = project.id.clone();
    app.draft = "first server draft".into();
    app.pending = Some(Call::Submit {
        session: session.id.clone(),
        id: "pending-turn".into(),
        prompt: app.draft.clone(),
    });
    let (mut split, _) = chat_pane("split-session");
    split.draft = "split draft".into();
    split.pane = 1;
    app.companions.push(split);
    app.choose_server(second.clone());
    assert_eq!(app.address, second);
    assert!(app.draft.is_empty() && app.project.is_empty());
    let mut second_session = session.clone();
    second_session.project = None;
    app.pick(View {
        role: aster_protocol::Role::Admin,
        active: Some(second_session),
        ..View::default()
    });
    app.draft = "second server draft".into();

    app.choose_server(first.clone());
    assert_eq!(app.address, first);
    assert_eq!(app.initial.as_deref(), Some(session.id.as_str()));
    assert_eq!(app.project, project.id);
    app.pick(View {
        role: aster_protocol::Role::Admin,
        active: Some(session),
        projects: vec![project],
        ..View::default()
    });
    assert_eq!(app.draft, "first server draft");
    assert!(matches!(app.pending.as_ref(), Some(Call::Submit { id, .. }) if id == "pending-turn"));
    let split = app.companions.first().unwrap();
    assert_eq!(split.initial.as_deref(), Some("split-session"));
    assert_eq!(
        split.drafts.get("split-session").map(String::as_str),
        Some("split draft")
    );
    let prefs = Preferences {
        servers: app.account.saved.clone(),
        ..Default::default()
    };
    let stored = toml::to_string(&prefs).unwrap();
    assert!(stored.contains(&first) && stored.contains(&second));
    for local_only in [
        "first server draft",
        "second server draft",
        "fixture-second-key",
        "pending-turn",
        "split draft",
    ] {
        assert!(!stored.contains(local_only));
    }
}

#[test]
fn workspace_image_can_be_previewed_downloaded_and_attached() {
    use aster_protocol::{Capabilities, FileEntry, WorkspaceAction as Op};
    let (mut app, mut actions) = chat_pane("assets");
    app.view.access = Capabilities {
        files: true,
        write_files: true,
        ..Default::default()
    };
    app.panel.receive(
        Op::List { path: ".".into() },
        Reply::Files(vec![FileEntry {
            name: "picture.PNG".into(),
            directory: false,
        }]),
    );
    let mut window = Harness::with(Setup::new().size(1080, 740), app);
    window.click(Role::Button, "文件");
    actions.try_recv().unwrap();
    window.click(Role::Button, "picture.PNG");
    assert!(matches!(
        actions.try_recv().unwrap(),
        Action::Run(Call::Workspace { session, action: Op::Download { path } })
            if session == "assets" && path == "./picture.PNG"
    ));
    window.app.panel.receive_preview(
        "./picture.PNG".into(),
        workspace::Preview::from_bytes(include_bytes!("../../../resources/128.png").to_vec())
            .unwrap(),
    );
    window.frame();
    assert!(window.find(Role::Image, "./picture.PNG").is_some());
    assert!(window.find(Role::Button, "编辑").is_none());
    assert!(window.find(Role::Button, "下载文件").is_some());
    let (width, height) = (1280, 720);
    window.app.panel.receive_preview(
        "./picture.PNG".into(),
        workspace::Preview::Image {
            bitmap: cpui::Bitmap::from_rgba(
                width,
                height,
                vec![127; (width * height * 4) as usize],
            )
            .unwrap(),
            width,
            height,
        },
    );
    window.resize(710, 620);
    window.frame();
    window.click(Role::Button, "引用到对话");
    assert!(matches!(
        actions.try_recv().unwrap(),
        Action::Collect(session, composer::Source::Workspace(path))
            if session == "assets" && path == "./picture.PNG"
    ));
}

#[test]
fn jpeg_preview_uses_the_same_image_pipeline() {
    let source = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        640,
        480,
        image::Rgba([20, 40, 60, 255]),
    ));
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(&source)
        .unwrap();
    let preview = workspace::Preview::from_bytes(bytes).unwrap();
    assert!(matches!(
        preview,
        workspace::Preview::Image {
            width: 640,
            height: 480,
            ..
        }
    ));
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
        project: None,
        worktree: None,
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
            project: None,
            worktree: None,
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
            project: None,
            worktree: None,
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
    window.click(Role::Link, "总览");
    assert!(window.app.page == Page::Overview);
    window.shortcut(Shortcut::command('f'));
    assert!(window.app.page == Page::Search);
    window.app.page = Page::Thread;
    window.app.pick(view("one", aster_protocol::Role::Viewer));
    window.frame();
    assert!(window.find(Role::Button, "发送").is_none());
    assert!(window.find(Role::Link, "新建会话").is_none());
    window.resize(640, 480);
    window.click(Role::Button, "展开侧栏");
    let launcher = window.only(Role::ComboBox).center();
    window.click_at(launcher);
    window.click(Role::ListBoxOption, "收件箱");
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
        project: None,
        worktree: None,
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
        project: None,
        worktree: None,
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
    second.pane = 1;
    first.companions.push(second);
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
    second.pane = 1;
    first.companions.push(second);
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

fn home_app() -> (Desktop, mpsc::Receiver<Action>, mpsc::Sender<Update>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (actions, receiver) = mpsc::channel(12);
    app.actions = actions;
    let (updates, inbox) = mpsc::channel(8);
    app.updates = inbox;
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    (app, receiver, updates)
}

#[test]
fn home_send_creates_session_without_submitting_first() {
    let (mut app, mut actions, _) = home_app();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("Investigate launch flow\nsecond line");
    window.click(Role::Button, "发送");
    let Action::Run(Call::Create {
        agent,
        title,
        project,
    }) = actions.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(agent, "cli");
    assert_eq!(title, "Investigate launch flow");
    assert_eq!(project.as_deref(), Some("north"));
    assert_eq!(
        window.app.launch_prompt.as_deref(),
        Some("Investigate launch flow\nsecond line")
    );
    assert!(window.app.pending.is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn created_session_receives_first_submission_only() {
    let (app, mut actions, updates) = home_app();
    let prompt = "First task for the new session";
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text(prompt);
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { .. }))
    ));
    assert!(actions.try_recv().is_err());
    updates.try_send(Update::Created("target".into())).unwrap();
    window.frame();
    assert_eq!(window.app.launch_session.as_deref(), Some("target"));
    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("other"), session("target")],
        active: Some(session("target")),
        ..View::default()
    });
    let Ok(Action::Run(Call::Submit {
        session,
        prompt: sent,
        ..
    })) = actions.try_recv()
    else {
        panic!()
    };
    assert_eq!(session, "target");
    assert_eq!(sent, prompt);
    assert!(matches!(
        window.app.pending.as_ref(),
        Some(Call::Submit { session, .. }) if session == "target"
    ));
    assert_eq!(window.app.launch_prompt, None);
    assert_eq!(window.app.launch_session, None);
    assert!(actions.try_recv().is_err());
}

#[test]
fn mismatched_active_session_keeps_launch_prompt_pending() {
    let (app, mut actions, updates) = home_app();
    let prompt = "Task waiting for the created session";
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text(prompt);
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { .. }))
    ));
    assert!(actions.try_recv().is_err());
    updates.try_send(Update::Created("target".into())).unwrap();
    window.frame();
    assert_eq!(window.app.launch_session.as_deref(), Some("target"));
    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("other"), session("target")],
        active: Some(session("other")),
        ..View::default()
    });
    assert!(actions.try_recv().is_err());
    assert!(window.app.pending.is_none());
    assert_eq!(window.app.launch_session.as_deref(), Some("target"));
    assert_eq!(window.app.launch_prompt.as_deref(), Some(prompt));
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("other"), session("target")],
        active: Some(session("target")),
        ..View::default()
    });
    let Ok(Action::Run(Call::Submit {
        session,
        prompt: sent,
        ..
    })) = actions.try_recv()
    else {
        panic!()
    };
    assert_eq!(session, "target");
    assert_eq!(sent, prompt);
    assert!(actions.try_recv().is_err());
}

#[test]
fn studio_destination_entries_switch_and_report_active() {
    use studio::Destination;
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (tx, _actions) = mpsc::channel(32);
    app.actions = tx;
    app.view.role = aster_protocol::Role::Admin;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let destinations = [
        ("产物", Destination::Documents),
        ("定时任务", Destination::Automations),
        ("市场", Destination::Extensions),
        ("工作流", Destination::Workflows),
    ];
    for (label, destination) in destinations {
        window.click(
            if label == "工作流" {
                Role::Button
            } else {
                Role::Link
            },
            label,
        );
        assert!(window.app.page == Page::Studio);
        assert!(window.app.studio.is_active(destination));
        for (_, other) in destinations {
            assert_eq!(window.app.studio.is_active(other), other == destination);
        }
    }
}

#[test]
fn file_history_ignores_late_responses_and_uses_reviewed_restore_calls() {
    use aster_protocol::{FileChange, FileChangeDirection, WorkspaceAction};
    let (mut app, mut actions) = chat_pane("writes");
    app.view.access.files = true;
    app.view.access.write_files = true;
    let (updates, inbox) = mpsc::channel(10);
    app.updates = inbox;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "更多操作");
    window.click(Role::Button, "文件变更历史");
    assert!(
        matches!(actions.try_recv(), Ok(Action::Run(Call::ListFileChanges {session,task:None})) if session=="writes")
    );
    let change = FileChange {
        id: "change-a".into(),
        task: Some("turn-a".into()),
        path: "notes.md".into(),
        before_sha256: None,
        after_sha256: Some("a".repeat(64)),
        side: 1,
        created: metrics::now(),
    };
    let respond = |s: &str, task: Option<&str>, change: FileChange| {
        updates
            .try_send(Update::FileChanges(
                s.into(),
                task.map(str::to_owned),
                Ok(vec![change]),
            ))
            .unwrap();
    };
    respond("elsewhere", None, change.clone());
    respond("writes", Some("wrong-turn"), change.clone());
    window.frame();
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(window.find(Role::Button, "申请撤销").is_none());
    assert!(actions.try_recv().is_err());
    respond("writes", None, change.clone());
    window.frame();
    window.click(Role::Button, "仅此轮");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::ListFileChanges {session,task:Some(task)})) if session=="writes" && task=="turn-a")
    );
    respond("writes", None, change.clone());
    window.frame();
    assert!(window.find(Role::Button, "申请撤销").is_none());
    respond("writes", Some("turn-a"), change.clone());
    window.frame();
    window.click(Role::Button, "申请撤销");
    assert!(matches!(actions.try_recv(),Ok(Action::Run(Call::Workspace {
        session, action: WorkspaceAction::RestoreFileChange { change, direction:FileChangeDirection::Undo }
    })) if session=="writes" && change=="change-a"));
    assert!(window.app.file_history.is_none());
    assert_eq!(window.app.draft, "draft writes");
    window.click(Role::Button, "更多操作");
    window.click(Role::Button, "文件变更历史");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::ListFileChanges { .. }))
    ));
    respond("writes", None, FileChange { side: 0, ..change });
    window.frame();
    window.click(Role::Button, "申请重做");
    assert!(matches!(actions.try_recv(),Ok(Action::Run(Call::Workspace {
        session, action: WorkspaceAction::RestoreFileChange { change, direction:FileChangeDirection::Redo }
    })) if session=="writes" && change=="change-a"));
}

#[test]
fn a_revoked_workspace_closes_file_history_and_discards_responses() {
    let (mut app, mut actions) = chat_pane("writes");
    app.view.access.files = true;
    app.view.access.write_files = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "更多操作");
    window.click(Role::Button, "文件变更历史");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::ListFileChanges { .. }))
    ));
    let view = View {
        role: aster_protocol::Role::Viewer,
        active: window.app.view.active.clone(),
        ..Default::default()
    };
    window.app.pick(view);
    window.frame();
    assert!(window.app.file_history.is_none());
    assert!(window.find(Role::Button, "刷新文件变更").is_none());
    assert!(window.app.draft.is_empty());
    assert!(actions.try_recv().is_err());
}

#[test]
fn nine_panes_keep_focus_and_drafts_when_resized_or_maximized() {
    let (mut app, first) = chat_pane("pane-0");
    app.collapsed = true;
    let mut actions = vec![first];
    for id in 1..9 {
        let (mut pane, rx) = chat_pane(&format!("pane-{id}"));
        pane.pane = id;
        app.companions.push(pane);
        actions.push(rx);
    }
    let mut window = Harness::with(Setup::new().size(1540, 980), app);
    window.frame();
    assert!(window.find(Role::Button, "添加窗格").is_none());
    let mut fields = window
        .all(Role::MultilineTextInput)
        .iter()
        .map(|n| n.center())
        .collect::<Vec<_>>();
    assert_eq!(fields.len(), 9);
    fields.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
    window.click_at(fields[8]);
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    for (index, rx) in actions.iter_mut().enumerate() {
        if index == 8 {
            assert!(
                matches!(rx.try_recv(),Ok(Action::Run(Call::Submit {session,prompt,..})) if session=="pane-8" && prompt=="draft pane-8")
            );
        }
        assert!(rx.try_recv().is_err());
    }
    let maximize = window
        .all(Role::Button)
        .into_iter()
        .find(|n| n.name() == Some("放大窗格"))
        .unwrap()
        .center();
    window.click_at(maximize);
    window.frame();
    assert_eq!(window.all(Role::MultilineTextInput).len(), 1);
    window.click(Role::Button, "显示所有窗格");
    window.frame();
    assert_eq!(window.all(Role::MultilineTextInput).len(), 9);
    window.resize(705, 580);
    window.frame();
    assert_eq!(window.all(Role::MultilineTextInput).len(), 1);
    window.resize(1540, 980);
    window.frame();
    assert_eq!(window.all(Role::MultilineTextInput).len(), 9);
    window.shortcut(Shortcut::command('d').shift());
    window.frame();
    assert_eq!(window.app.companions.len(), 8);
    assert!(window.app.notice.contains('9'));
    assert_eq!(window.app.draft, "draft pane-0");
    for pane in &window.app.companions {
        assert_eq!(pane.draft, format!("draft pane-{}", pane.pane));
    }
}

#[test]
fn project_grants_only_override_explicit_projects_and_need_confirmation_for_shell() {
    use aster_protocol::ProjectAccess;
    let (mut app, mut actions) = chat_pane("access-test");
    app.view.managed_project_access = true;
    app.view.agents = vec!["cli".into(), "other".into()];
    app.view.active.as_mut().unwrap().project = Some("work".into());
    app.view.sessions[0] = app.view.active.clone().unwrap();
    app.view.projects = vec![Project {
        id: "work".into(),
        title: "Project".into(),
        agents: app.view.agents.clone(),
    }];
    app.view
        .project_access
        .insert("work".into(), Capabilities::default());
    app.view.permissions.insert(
        "cli".into(),
        Capabilities {
            files: true,
            ..Default::default()
        },
    );
    assert!(app.view.project_capabilities("work", "cli").files);
    assert!(!app.view.project_capabilities("work", "other").files);
    app.view.configured_projects.insert("work".into());
    assert!(!app.view.project_capabilities("work", "cli").files);
    let (tx, rx) = mpsc::channel(4);
    app.updates = rx;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "管理员");
    window.click(Role::Button, "管理项目权限");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::ProjectAccess{project})) if project=="work")
    );
    tx.try_send(Update::ProjectAccess(
        "other".into(),
        false,
        Some(ProjectAccess::default()),
    ))
    .unwrap();
    window.frame();
    assert!(window.find(Role::CheckBox, "读取项目文件").is_none());
    tx.try_send(Update::ProjectAccess(
        "work".into(),
        false,
        Some(ProjectAccess::default()),
    ))
    .unwrap();
    window.frame();
    assert!(
        window
            .get(Role::CheckBox, "申请写入文件")
            .node
            .is_disabled()
    );
    window.click(Role::CheckBox, "读取项目文件");
    window.click(Role::CheckBox, "申请写入文件");
    window.click(Role::CheckBox, "读取项目文件");
    window.click(Role::CheckBox, "开启交互式终端");
    assert!(window.get(Role::Button, "保存项目权限").node.is_disabled());
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(actions.try_recv().is_err());
    window.click(Role::CheckBox, "我了解终端会授予主机命令执行权限");
    window.click(Role::Button, "保存项目权限");
    let expected = ProjectAccess {
        terminal: true,
        ..Default::default()
    };
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::SetProjectAccess{project,access})) if project=="work" && access==expected)
    );
    tx.try_send(Update::ProjectAccess("work".into(), true, Some(expected)))
        .unwrap();
    window.frame();
    assert!(window.app.access_editor.is_none());
    window.app.view.role = aster_protocol::Role::Maintainer;
    assert!(!window.app.can_edit_access("work"));
    assert_eq!(window.app.draft, "draft access-test");
}

#[tokio::test]
async fn local_text_only_agents_keep_image_drafts_without_submitting() {
    let (mut app, mut actions) = chat_pane("pictures");
    app.view.agent_details = vec![AgentInfo {
        name: "cli".into(),
        protocol: "text".into(),
        discovered: false,
        runtime: None,
        model: String::new(),
        provider: String::new(),
    }];
    let (tx, rx) = mpsc::channel(2);
    app.updates = rx;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/128.png");
    let update = composer::collect(
        &app.current,
        "pictures".into(),
        composer::Source::Local(vec![path]),
    )
    .await
    .unwrap();
    tx.try_send(update).unwrap();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(actions.try_recv().is_err());
    assert!(window.app.composer.has_context("pictures"));
    assert_eq!(window.app.draft, "draft pictures");
    assert!(window.get(Role::Button, "发送").node.is_disabled());
}
