use super::*;
use cpui_test::{Harness, Role, Setup};

mod checkpoints;
mod reedit;

fn open_memory_library(window: &mut Harness<Desktop>) {
    window.click(Role::Button, "添加文件、记忆或引用");
    window.click(Role::MenuItem, "记忆库引用…");
    window.frame();
}

fn open_tool_item(window: &mut Harness<Desktop>, item: &str) {
    window.click(Role::Button, "工具");
    window.click(Role::MenuItem, item);
    window.frame();
}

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
        // At narrow main widths the inspector is a modal sheet; close it before using the header menu.
        if matches!(name, "Git" | "终端") && window.find(Role::Button, "返回会话").is_some() {
            window.key(cpui::Key::Escape);
            window.frame();
        }
        if matches!(name, "文件" | "Git" | "终端") {
            open_tool_item(&mut window, name);
        } else {
            window.click(Role::Button, name);
        }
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
fn git_panel_push_button_waits_for_approval_and_refreshes() {
    use aster_protocol::{Capabilities, GitChange, Reply, WorkspaceAction as Op};
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.view.role = aster_protocol::Role::Admin;
    let (tx, mut actions) = mpsc::channel(8);
    app.actions = tx;
    let (tx, mut git) = watch::channel(None);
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
        git_write: true,
        terminal: true,
        ..Default::default()
    };
    let mut window = Harness::with(Setup::new().size(1080, 740), app);
    open_tool_item(&mut window, "Git");
    assert!(git.borrow().is_some());
    window.click(Role::Button, "推送当前分支");
    let Action::Run(Call::Workspace { session, action }) = actions.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(session, "remote");
    assert!(matches!(
        action,
        Op::GitWrite {
            change: GitChange::Push
        }
    ));
    window.app.panel.receive(
        Op::GitWrite {
            change: GitChange::Push,
        },
        Reply::Approval(Approval {
            id: "push-1".into(),
            session: "remote".into(),
            kind: "git".into(),
            details: "{}".into(),
            state: "pending".into(),
            decision: None,
        }),
    );
    window.frame();
    assert!(window.find(Role::Label, "等待审批…").is_some());
    assert!(window.get(Role::Button, "推送当前分支").node.is_disabled());
    window.click(Role::Button, "推送当前分支");
    assert!(actions.try_recv().is_err());
    git.borrow_and_update();
    window.app.panel.sync_git_approval(&[Approval {
        id: "push-1".into(),
        session: "remote".into(),
        kind: "git".into(),
        details: "{}".into(),
        state: "completed".into(),
        decision: Some(true),
    }]);
    window.frame();
    assert!(!window.get(Role::Button, "推送当前分支").node.is_disabled());
    assert!(window.find(Role::Label, "Git 变更已应用。").is_some());
    assert!(git.has_changed().unwrap());
}

#[test]
fn git_panel_pending_approval_blocks_all_requests_and_refreshes_on_failure_or_rejection() {
    use aster_protocol::{Capabilities, GitChange, Reply, WorkspaceAction as Op};
    for (state, expected_notice) in [
        ("failed", "Git 变更失败。请查看审批历史。"),
        ("rejected", "Git 变更请求已拒绝。"),
    ] {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        let (tx, mut git) = watch::channel(None);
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
            git_write: true,
            terminal: true,
            ..Default::default()
        };
        let mut window = Harness::with(Setup::new().size(1080, 740), app);
        open_tool_item(&mut window, "Git");
        assert!(git.borrow().is_some());
        window
            .app
            .panel
            .receive_git(Ok(" M a.txt\nM  b.txt\n".into()));
        window.frame();
        let branch_input = window.only(Role::TextInput).center();
        window.click_at(branch_input);
        window.type_text("feat/test-branch");
        window.frame();
        let write_buttons = [
            "暂存 a.txt",
            "取消暂存 b.txt",
            "新建分支",
            "推送当前分支",
        ];
        for name in write_buttons {
            assert!(
                !window.get(Role::Button, name).node.is_disabled(),
                "{name} must be enabled before an approval is pending"
            );
        }
        let id = format!("git-{state}");
        window.app.panel.receive(
            Op::GitWrite {
                change: GitChange::Stage {
                    path: "a.txt".into(),
                },
            },
            Reply::Approval(Approval {
                id: id.clone(),
                session: "remote".into(),
                kind: "git".into(),
                details: "{}".into(),
                state: "pending".into(),
                decision: None,
            }),
        );
        window.frame();
        for name in write_buttons {
            assert!(
                window.get(Role::Button, name).node.is_disabled(),
                "{name} stayed enabled while pending"
            );
            window.click(Role::Button, name);
        }
        assert!(actions.try_recv().is_err());
        git.borrow_and_update();
        window.app.panel.sync_git_approval(&[Approval {
            id,
            session: "remote".into(),
            kind: "git".into(),
            details: "{}".into(),
            state: state.into(),
            decision: Some(state == "failed"),
        }]);
        window
            .app
            .panel
            .receive_git(Ok(" M a.txt\nM  b.txt\n".into()));
        window.frame();
        assert!(window.find(Role::Label, expected_notice).is_some());
        assert!(git.has_changed().unwrap());
        for name in write_buttons {
            assert!(!window.get(Role::Button, name).node.is_disabled(), "{name}");
        }
        window.click(Role::Button, "暂存 a.txt");
        assert!(
            matches!(
                actions.try_recv(),
                Ok(Action::Run(Call::Workspace { session, action: Op::GitWrite { change: GitChange::Stage { path } } }))
                    if session == "remote" && path == "a.txt"
            ),
            "{state} should clear pending tracking and allow a new request"
        );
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
    window.frame();
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.agent, "cli");
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    while actions.try_recv().is_ok() {}
    window.app.view.active = None;
    window.app.draft.clear();
    window.app.panel.activate_chat();
    window.frame();
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("Project work");
    window.click(Role::Button, "发送");
    let create = std::iter::from_fn(|| actions.try_recv().ok())
        .find(|action| matches!(action, Action::Run(Call::Create { .. })));
    assert!(
        matches!(
            create,
            Some(Action::Run(Call::Create { project: Some(id), agent, .. })) if id == "north" && agent == "cli"
        ),
        "expected project-scoped Create action"
    );
    window.app.project = "north".into();
    window.app.open(Page::Search);
    window.frame();
    assert!(window.find(Role::Link, "south-session").is_none());
    let search_box = window.only(Role::TextInput).center();
    window.click_at(search_box);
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
    assert!(window.app.reveal_turn.is_none());
    window.shortcut(Shortcut::command('k'));
    window.type_text("workspace");
    window.key(cpui::Key::Enter);
    assert!(
        std::iter::from_fn(|| actions.try_recv().ok())
            .any(|action| matches!(action, Action::Select(id) if id == session.id))
    );
    window.app.open(Page::Search);
    window.app.query = "Answer 3".into();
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
fn appended_followup_turn_after_tall_turn_is_mounted() {
    let (mut app, _actions) = chat_pane("workspace");
    let session = app.view.active.clone().unwrap();
    let tall_output = (0..40)
        .map(|i| format!("- bullet line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let make_turn = |id: &str, prompt: &str, output: &str| {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": session.id,
            "prompt": prompt,
            "output": output,
            "state": "completed"
        }))
        .unwrap()
    };
    app.view.history = vec![make_turn("t1", "Initial tall question", &tall_output)];
    app.view.formatted = app
        .view
        .history
        .iter()
        .map(|t| content::Document::parse(&t.output))
        .collect();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    window.app.view.history.push(make_turn(
        "t2",
        "Follow-up question after tall turn",
        "Follow-up answer body",
    ));
    window
        .app
        .view
        .formatted
        .push(content::Document::parse("Follow-up answer body"));
    window.frame();
    window.frame();
    assert!(
        window
            .find(Role::Label, "Follow-up question after tall turn")
            .is_some()
    );
    let answer = window
        .find(Role::Label, "Follow-up answer body")
        .expect("follow-up answer label mounted");
    let r = answer.rect();
    assert!(
        r.y > 0.0 && r.y < 800.0,
        "follow-up answer should be in view, rect={r:?}"
    );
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
    open_tool_item(&mut window, "文件");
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
    open_tool_item(&mut window, "文件");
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
    if window.find(Role::Button, "返回会话").is_some() {
        window.key(cpui::Key::Escape);
        window.frame();
    }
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
    open_tool_item(&mut window, "深色模式");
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
    // The sidebar folds by its own width, so the 284px sheet keeps the same links as a wide
    // one; the inbox entry is the tool icon in both shapes.
    window.click(Role::Button, "打开收件箱");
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
fn split_adjacent_session_shortcut_targets_keyboard_focus_pane() {
    let (mut first, mut left) = chat_pane("left");
    let (mut second, mut right) = chat_pane("right");
    first.collapsed = true;
    first.view.sessions.push(Session {
        id: "left-next".into(),
        title: "left-next".into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    });
    second.pane = 1;
    second.view.sessions.push(Session {
        id: "right-next".into(),
        title: "right-next".into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    });
    first.companions.push(second);
    let mut window = Harness::with(Setup::new().size(1240, 820), first);
    let mut inputs: Vec<_> = window
        .all(Role::MultilineTextInput)
        .iter()
        .map(|node| node.center())
        .collect();
    inputs.sort_by(|a, b| a.0.total_cmp(&b.0));
    window.click_at(inputs[1]);
    assert_eq!(window.focused().map(|node| node.center()), Some(inputs[1]));

    window.shortcut(Shortcut::command(']').shift());
    assert!(matches!(
        right.try_recv(),
        Ok(Action::Select(id)) if id == "right-next"
    ));
    assert!(left.try_recv().is_err());
    assert!(right.try_recv().is_err());
}

#[test]
fn select_note_preview_remove_and_send() {
    use aster_protocol::{Memory, MemoryScope};
    let (app, mut items) = chat_pane("notes");
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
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
    window.app.composer.receive_target(
        &composer::MemoryTarget::Session("notes".into()),
        Reply::Memories(vec![note.clone()]),
    );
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

fn draft_target(agent: &str, project: Option<&str>) -> composer::MemoryTarget {
    composer::MemoryTarget::Draft {
        agent: agent.to_owned(),
        project: project.map(str::to_owned),
    }
}

#[test]
fn new_session_memory_library_uses_draft_scope_and_blocks_session_notes() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            action: aster_protocol::MemoryAction::List { .. },
        })) if agent == "cli" && project == "north"
    ));
    assert!(actions.try_recv().is_err());
    let note = Memory {
        scope: MemoryScope::Session,
        id: "session-note".into(),
        revision: 1,
        title: "Session only".into(),
        text: "Not before creation".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![note]),
        ))
        .unwrap();
    window.frame();
    assert!(
        window
            .find(
                Role::Label,
                "新会话尚未创建：仅可引用全局和当前项目（或 Agent 默认目录）记忆；会话级记忆需创建会话后添加或选择。"
            )
            .is_some()
    );
    assert!(window.find(Role::Button, "创建后可引用").is_some());
    assert!(window.find(Role::Button, "引用").is_none());
    assert!(!window.app.composer.has_context(composer::NEW_SESSION));
}

#[test]
fn new_session_memories_follow_created_session_and_failures_keep_draft() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory { .. }))
    ));
    let host = Memory {
        scope: MemoryScope::Host,
        id: "host-note".into(),
        revision: 2,
        title: "Host note".into(),
        text: "shared".into(),
        deleted: false,
        updated: 2,
    };
    let project = Memory {
        scope: MemoryScope::Project,
        id: "project-note".into(),
        revision: 3,
        title: "Project note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![host.clone(), project.clone()]),
        ))
        .unwrap();
    window.frame();
    for _ in 0..2 {
        let button = window
            .all(Role::Button)
            .into_iter()
            .find(|node| node.name() == Some("引用"))
            .expect("quote button");
        window.click_at(button.center());
        window.frame();
    }
    window.click(Role::Button, "返回对话");
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("First task");
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { project: Some(id), .. })) if id == "north"
    ));
    assert!(actions.try_recv().is_err());
    updates.try_send(Update::CreateFailed).unwrap();
    window.frame();
    assert_eq!(window.app.launch_prompt, None);
    assert_eq!(window.app.draft, "First task");
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { .. }))
    ));
    updates.try_send(Update::Created("target".into())).unwrap();
    window.frame();
    assert_eq!(window.app.launch_session.as_deref(), Some("target"));
    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: Some("north".into()),
        worktree: None,
    };
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        projects: vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        }],
        sessions: vec![session("other"), session("target")],
        active: Some(session("target")),
        ..View::default()
    });
    let Ok(Action::Run(Call::Compose {
        session, memories, ..
    })) = actions.try_recv()
    else {
        panic!()
    };
    assert_eq!(session, "target");
    assert_eq!(memories, vec![host.reference(), project.reference()]);
    assert_eq!(window.app.draft, "First task");
    updates
        .try_send(Update::Error("400 bad request".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.draft, "First task");
    assert!(window.app.composer.has_context("target"));
    assert!(matches!(window.app.pending, Some(Call::Compose { .. })));
}

#[test]
fn stale_draft_memory_reply_does_not_cross_project_switch() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            ..
        })) if agent == "cli" && project == "north"
    ));
    window.click(Role::Button, "关闭记忆库");
    window.app.new_project = "south".into();
    window.frame();
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            ..
        })) if agent == "cli" && project == "south"
    ));
    let north = draft_target("cli", Some("north"));
    let old = Memory {
        scope: MemoryScope::Project,
        id: "north-note".into(),
        revision: 1,
        title: "Old north note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(north.clone(), Reply::Memories(vec![old])))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Old north note").is_none());
    assert!(window.find(Role::Button, "引用").is_none());
    assert!(actions.try_recv().is_err());
    let south = Memory {
        scope: MemoryScope::Project,
        id: "south-note".into(),
        revision: 1,
        title: "South note".into(),
        text: "south".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("south")),
            Reply::Memories(vec![south]),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "South note").is_some());
    assert!(window.find(Role::Button, "引用").is_some());
    let stale = Memory {
        scope: MemoryScope::Project,
        id: "north-note-2".into(),
        revision: 2,
        title: "Stale north note".into(),
        text: "north".into(),
        deleted: false,
        updated: 2,
    };
    updates
        .try_send(Update::Memory(north.clone(), Reply::Memories(vec![stale])))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "South note").is_some());
    assert!(window.find(Role::Label, "Stale north note").is_none());
    assert!(actions.try_recv().is_err());
    updates
        .try_send(Update::Memory(
            north,
            Reply::Memory(Memory {
                scope: MemoryScope::Project,
                id: "north-note".into(),
                revision: 2,
                title: "Old north note".into(),
                text: "north".into(),
                deleted: true,
                updated: 2,
            }),
        ))
        .unwrap();
    window.frame();
    assert!(actions.try_recv().is_err());
}

#[test]
fn stale_draft_memory_reply_does_not_cross_agent_switch() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.agents = vec!["cli".into(), "other".into()];
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into(), "other".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            ..
        })) if agent == "cli" && project == "north"
    ));
    window.click(Role::Button, "关闭记忆库");
    window.app.agent = "other".into();
    window.frame();
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            ..
        })) if agent == "other" && project == "north"
    ));
    let stale = draft_target("cli", Some("north"));
    let old = Memory {
        scope: MemoryScope::Project,
        id: "cli-note".into(),
        revision: 1,
        title: "Old agent note".into(),
        text: "cli".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(stale.clone(), Reply::Memories(vec![old])))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Old agent note").is_none());
    assert!(window.find(Role::Button, "引用").is_none());
    assert!(actions.try_recv().is_err());
    let current = Memory {
        scope: MemoryScope::Project,
        id: "other-note".into(),
        revision: 1,
        title: "Current agent note".into(),
        text: "other".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("other", Some("north")),
            Reply::Memories(vec![current]),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Current agent note").is_some());
    assert!(window.find(Role::Button, "引用").is_some());
    updates
        .try_send(Update::Memory(
            stale,
            Reply::Memory(Memory {
                scope: MemoryScope::Project,
                id: "cli-note".into(),
                revision: 2,
                title: "Old agent note".into(),
                text: "cli".into(),
                deleted: false,
                updated: 2,
            }),
        ))
        .unwrap();
    window.frame();
    assert!(actions.try_recv().is_err());
}

#[test]
fn stale_session_memory_reply_is_ignored_after_session_switch() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    app.view.sessions = vec![session("notes"), session("other")];
    app.view.active = Some(session("notes"));
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Memory { session, .. })) if session == "notes"
    ));
    window.click(Role::Button, "关闭记忆库");
    window.frame();
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("notes"), session("other")],
        active: Some(session("other")),
        ..View::default()
    });
    window.frame();
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Memory { session, .. })) if session == "other"
    ));
    let stale = composer::MemoryTarget::Session("notes".into());
    let old = Memory {
        scope: MemoryScope::Session,
        id: "notes-note".into(),
        revision: 1,
        title: "Old notes note".into(),
        text: "notes".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(stale.clone(), Reply::Memories(vec![old])))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Old notes note").is_none());
    assert!(window.find(Role::Button, "引用").is_none());
    assert!(actions.try_recv().is_err());
    let current = Memory {
        scope: MemoryScope::Session,
        id: "other-note".into(),
        revision: 1,
        title: "Other session note".into(),
        text: "other".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            composer::MemoryTarget::Session("other".into()),
            Reply::Memories(vec![current]),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "Other session note").is_some());
    assert!(window.find(Role::Button, "引用").is_some());
    updates
        .try_send(Update::Memory(
            stale,
            Reply::Memory(Memory {
                scope: MemoryScope::Session,
                id: "notes-note".into(),
                revision: 2,
                title: "Old notes note".into(),
                text: "notes".into(),
                deleted: false,
                updated: 2,
            }),
        ))
        .unwrap();
    window.frame();
    assert!(actions.try_recv().is_err());
}

#[test]
fn welcome_switches_pairing_and_supports_compact_windows() {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.account.login_required = true;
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
        .find(|node| node.name() == Some("添加文件、记忆或引用") && node.center().0 > 600.)
        .expect("right memory button");
    window.click_at(target.center());
    window.click(Role::MenuItem, "记忆库引用…");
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
    window.click(Role::Link, "市场");
    assert!(window.app.page == Page::Market);
    let destinations = [
        ("产物", Destination::Documents),
        ("定时任务", Destination::Automations),
        ("工作流", Destination::Workflows),
    ];
    for (label, destination) in destinations {
        if label == "工作流" {
            window.app.open_studio(Destination::Extensions);
            window.frame();
            window.click(Role::Button, "工作流模板");
        } else {
            window.click(Role::Link, label);
        }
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
    struct NewSessionAccess(Desktop, bool);
    impl cpui::App for NewSessionAccess {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            if !self.1 {
                self.1 = true;
                self.0.open_new_session_dialog(ui, Some("work"));
            }
            cpui::App::ui(&mut self.0, ui);
        }
    }
    let mut window = Harness::with(Setup::new().size(1240, 820), NewSessionAccess(app, false));
    window.click(Role::Button, "项目权限");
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
    assert!(window.app.0.access_editor.is_none());
    window.app.0.view.role = aster_protocol::Role::Maintainer;
    assert!(!window.app.0.can_edit_access("work"));
    assert_eq!(window.app.0.draft, "draft access-test");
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

#[test]
fn operator_new_session_memory_library_is_read_only() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.role = aster_protocol::Role::Operator;
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            agent,
            project: Some(project),
            action: aster_protocol::MemoryAction::List { .. },
        })) if agent == "cli" && project == "north"
    ));
    let notes = vec![
        Memory {
            scope: MemoryScope::Host,
            id: "host-note".into(),
            revision: 2,
            title: "Host note".into(),
            text: "shared".into(),
            deleted: false,
            updated: 2,
        },
        Memory {
            scope: MemoryScope::Project,
            id: "project-note".into(),
            revision: 2,
            title: "Project note".into(),
            text: "north".into(),
            deleted: false,
            updated: 2,
        },
        Memory {
            scope: MemoryScope::Session,
            id: "session-note".into(),
            revision: 1,
            title: "Session note".into(),
            text: "later".into(),
            deleted: false,
            updated: 1,
        },
    ];
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(notes),
        ))
        .unwrap();
    window.frame();
    assert!(window.get(Role::Button, "添加记忆").node.is_disabled());
    assert!(
        window
            .get(Role::Button, "添加记忆")
            .node
            .description()
            .is_some_and(|text| text.contains("维护权限"))
    );
    assert!(window.find(Role::Button, "编辑记忆").is_none());
    assert!(window.find(Role::Button, "移到回收站").is_none());
    assert!(window.find(Role::Button, "撤销上次修改").is_none());
    assert!(window.find(Role::Button, "创建后可引用").is_some());
    for _ in 0..2 {
        let quote = window
            .all(Role::Button)
            .into_iter()
            .find(|node| node.name() == Some("引用"))
            .expect("quote button");
        window.click_at(quote.center());
        window.frame();
    }
    assert!(window.find(Role::Button, "引用").is_none());
    assert_eq!(
        window
            .all(Role::Button)
            .iter()
            .filter(|node| node.name() == Some("已选用"))
            .count(),
        2
    );
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    window.click(Role::Button, "添加记忆");
    assert!(window.find(Role::Button, "保存记忆").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn draft_project_switch_drops_project_reference_and_keeps_host() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            project: Some(project),
            ..
        })) if project == "north"
    ));
    let host = Memory {
        scope: MemoryScope::Host,
        id: "host-note".into(),
        revision: 2,
        title: "Host note".into(),
        text: "shared".into(),
        deleted: false,
        updated: 2,
    };
    let project = Memory {
        scope: MemoryScope::Project,
        id: "north-note".into(),
        revision: 1,
        title: "North project note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![host.clone(), project]),
        ))
        .unwrap();
    window.frame();
    for _ in 0..2 {
        let quote = window
            .all(Role::Button)
            .into_iter()
            .find(|node| node.name() == Some("引用"))
            .expect("quote button");
        window.click_at(quote.center());
        window.frame();
    }
    window.click(Role::Button, "关闭记忆库");
    window.click(Role::Button, "North");
    window.click(Role::MenuItem, "South");
    window.frame();
    assert_eq!(window.app.new_project, "south");
    assert!(
        window
            .find(Role::Label, composer::DRAFT_TARGET_CHANGED_HINT)
            .is_some()
    );
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            project: Some(project),
            ..
        })) if project == "south"
    ));
    assert!(window.find(Role::Label, "North project note").is_none());
    window.click(Role::Button, "关闭记忆库");
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("South task");
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create {
            project: Some(project),
            ..
        })) if project == "south"
    ));
    updates.try_send(Update::Created("target".into())).unwrap();
    window.frame();
    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: Some("south".into()),
        worktree: None,
    };
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        projects: vec![
            Project {
                id: "north".into(),
                title: "North".into(),
                agents: vec!["cli".into()],
            },
            Project {
                id: "south".into(),
                title: "South".into(),
                agents: vec!["cli".into()],
            },
        ],
        sessions: vec![session("other"), session("target")],
        active: Some(session("target")),
        ..View::default()
    });
    let Ok(Action::Run(Call::Compose {
        session, memories, ..
    })) = actions.try_recv()
    else {
        panic!()
    };
    assert_eq!(session, "target");
    assert_eq!(memories, vec![host.reference()]);
}

#[test]
fn draft_target_change_clears_open_library_items_and_edit() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    actions.try_recv().unwrap();
    let note = Memory {
        scope: MemoryScope::Project,
        id: "north-note".into(),
        revision: 1,
        title: "Old north note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![note]),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "编辑记忆");
    assert!(window.find(Role::Button, "保存记忆").is_some());
    window.app.new_project = "south".into();
    window.frame();
    assert!(window.find(Role::Button, "保存记忆").is_none());
    assert!(window.find(Role::Label, "Old north note").is_none());
    assert!(window.find(Role::Label, "还没有匹配的记忆").is_some());
    assert!(actions.try_recv().is_err());
}

#[test]
fn memory_errors_reset_loading_and_ignore_stale_targets() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory { .. }))
    ));
    assert!(window.find(Role::Label, "正在载入…").is_some());
    let old_server = background::memory_error(
        "HTTP status client error (422 Unprocessable Entity) for url (http://127.0.0.1:8787/v1/call)",
    );
    assert!(old_server.contains("Server") && old_server.contains("不支持"));
    updates
        .try_send(Update::MemoryError(
            draft_target("cli", Some("north")),
            old_server.clone(),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "正在载入…").is_none());
    assert!(window.find(Role::Label, &old_server).is_some());
    let note = Memory {
        scope: MemoryScope::Project,
        id: "north-note".into(),
        revision: 1,
        title: "North note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![note]),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, &old_server).is_none());
    assert!(window.find(Role::Label, "North note").is_some());
    window.click(Role::Button, "关闭记忆库");
    window.app.new_project = "south".into();
    window.frame();
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory {
            project: Some(project),
            ..
        })) if project == "south"
    ));
    assert!(window.find(Role::Label, "正在载入…").is_some());
    updates
        .try_send(Update::MemoryError(
            draft_target("cli", Some("north")),
            "stale north error".into(),
        ))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Label, "正在载入…").is_some());
    assert!(window.find(Role::Label, "stale north error").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn new_session_memory_button_disabled_without_available_agent() {
    let (mut app, mut actions, _) = home_app();
    app.view.projects = vec![Project {
        id: "empty".into(),
        title: "Empty".into(),
        agents: vec![],
    }];
    app.new_project = "empty".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "添加文件、记忆或引用");
    window.frame();
    let item = window.get(Role::MenuItem, "记忆库引用…");
    assert!(item.node.is_disabled());
    window.click_at(item.center());
    window.frame();
    assert!(actions.try_recv().is_err());
}

fn stash_task(
    id: &str,
    session: &str,
    prompt: &str,
    memories: Vec<aster_protocol::MemoryRef>,
) -> Task {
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
fn stash_menu_restores_swaps_deletes_clears_and_undoes() {
    let (mut app, _) = chat_pane("notes");
    app.draft = "alpha".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.composer.stash_count("notes"), 1);

    window.click(Role::Button, "暂存");
    window.click(Role::Button, "恢复");
    window.frame();
    assert_eq!(window.app.draft, "alpha");
    assert_eq!(window.app.composer.stash_count("notes"), 0);

    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    window.app.draft = "beta".into();
    window.frame();
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "交换");
    window.frame();
    assert_eq!(window.app.draft, "alpha");
    assert_eq!(window.app.composer.stash_count("notes"), 1);
    window.click(Role::Button, "暂存");
    assert!(window.find(Role::Label, "beta").is_some());
    window.click(Role::Button, "删除暂存");
    window.frame();
    assert_eq!(window.app.composer.stash_count("notes"), 0);
    assert_eq!(window.app.draft, "alpha");

    window.app.draft = "one".into();
    window.frame();
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    window.app.draft = "two".into();
    window.frame();
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.composer.stash_count("notes"), 2);
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "清空暂存");
    window.frame();
    assert_eq!(window.app.composer.stash_count("notes"), 0);
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "撤销清空");
    window.frame();
    assert_eq!(window.app.composer.stash_count("notes"), 2);
    window.click(Role::Button, "暂存");
    assert!(window.find(Role::MenuItem, "撤销清空").is_none());
}

fn stash_shortcut() -> Shortcut {
    pages::shortcuts::default_shortcut(pages::shortcuts::Action::StashPrompt)
}

#[test]
fn existing_session_stash_shortcut_ignores_empty_input_and_viewers() {
    let (mut app, _) = chat_pane("notes");
    app.draft = "alpha".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(stash_shortcut());
    window.frame();
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.composer.stash_count("notes"), 1);
    assert_eq!(window.app.notice, "已暂存当前输入。");

    window.app.notice.clear();
    window.frame();
    window.shortcut(stash_shortcut());
    window.frame();
    assert_eq!(window.app.composer.stash_count("notes"), 1);
    assert!(window.app.notice.is_empty());

    window.app.draft = "read only".into();
    window.app.view.role = aster_protocol::Role::Viewer;
    window.frame();
    window.shortcut(stash_shortcut());
    window.frame();
    assert_eq!(window.app.draft, "read only");
    assert_eq!(window.app.composer.stash_count("notes"), 1);
    assert!(window.app.notice.is_empty());
}

#[test]
fn settings_list_stash_shortcut() {
    let (mut app, _, _) = home_app();
    app.page = Page::Settings;
    app.settings_tab = "shortcuts".into();
    let window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Label, "暂存当前输入").is_some());
    let label = if cfg!(target_os = "macos") {
        "⇧⌘S"
    } else {
        "Alt+Shift+S"
    };
    assert!(window.find(Role::Button, label).is_some());
}

#[test]
fn settings_search_ctrl_f_filters_empty_state_and_clears() {
    let (mut app, _, _) = home_app();
    app.page = Page::Settings;
    app.view.version = "0.2.1".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command('f'));
    window.frame();
    assert!(window.app.page == Page::Settings);
    let focused = window.focused().expect("settings search should have focus");
    assert_eq!(focused.id, window.only(Role::TextInput).id);
    window.type_text("配色");
    assert_eq!(window.app.settings_query, "配色");
    assert!(window.find(Role::Label, "配色方案").is_some());
    assert!(window.find(Role::Label, "侧栏宽度").is_none());

    window.click_at(window.get(Role::Label, "配色方案").center());
    window.frame();
    assert!(window.app.settings_query.is_empty());
    assert_eq!(window.app.settings_tab, "appearance");
    assert!(window.find(Role::Label, "颜色模式").is_some());

    window.shortcut(Shortcut::command('f'));
    window.frame();
    window.type_text("不存在的设置动作");
    assert!(window.find(Role::Label, "没有匹配的设置").is_some());
    window.click(Role::Button, "清除搜索");
    assert!(window.app.settings_query.is_empty());

    window.shortcut(Shortcut::command('f'));
    window.frame();
    window.type_text("快捷键");
    assert!(window.find(Role::Label, "搜索与命令面板").is_some());
    assert!(
        window
            .all(Role::Label)
            .iter()
            .any(|label| label.name() == Some("暂存当前输入"))
    );
    let target = window
        .all(Role::Label)
        .into_iter()
        .find(|label| label.name() == Some("暂存当前输入"))
        .expect("stash search result");
    window.click_at(target.center());
    window.frame();
    assert!(window.app.settings_query.is_empty());
    assert_eq!(window.app.settings_tab, "shortcuts");
    assert!(
        window
            .find(Role::Button, &stash_shortcut().to_string())
            .is_some()
    );
}

#[test]
fn registration_shortcut_checks_permissions_and_uses_real_directory() {
    let (mut app, mut actions, _) = home_app();
    app.view.project_registration = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.shortcut(Shortcut::command('o'));
    assert!(window.find(Role::Button, "打开项目").is_some());
    let path = window.all(Role::TextInput)[0].center();
    window.click_at(path);
    window.type_text("/srv/real-project");
    window.click(Role::Button, "打开项目");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::RegisterProject { root, .. })) if root == "/srv/real-project"
    ));

    for (role, offline, enabled) in [
        (aster_protocol::Role::Viewer, false, true),
        (aster_protocol::Role::Admin, true, true),
        (aster_protocol::Role::Admin, false, false),
    ] {
        let (mut app, mut actions, _) = home_app();
        app.view.role = role;
        app.view.project_registration = enabled;
        app.offline = offline;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('o'));
        assert!(window.find(Role::Button, "打开项目").is_none());
        assert!(actions.try_recv().is_err());
    }
}

#[test]
fn unscoped_new_session_shortcut_preserves_project_draft_and_target() {
    let (mut app, mut actions) = chat_pane("project-session");
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.active.as_mut().unwrap().project = Some("north".into());
    app.view.sessions[0] = app.view.active.clone().unwrap();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.project = "north".into();
    app.draft = "keep the project draft".into();
    let view = |active| View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        projects: vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        }],
        sessions: vec![Session {
            id: "project-session".into(),
            title: "project-session".into(),
            agent: "cli".into(),
            archived: false,
            project: Some("north".into()),
            worktree: None,
        }],
        active,
        ..View::default()
    };
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command('n').shift());
    window.frame();
    assert!(window.app.new_project.is_empty());
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    window.app.pick(view(None));
    window.frame();
    assert_eq!(
        window.app.drafts.get("project-session").map(String::as_str),
        Some("keep the project draft")
    );
    assert!(window.app.draft.is_empty());
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("unscoped task");
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { project: None, title, .. })) if title == "unscoped task"
    ));
    assert_eq!(
        window.app.drafts.get("project-session").map(String::as_str),
        Some("keep the project draft")
    );
}

#[test]
fn unscoped_shortcut_reuses_project_draft_and_is_inert_while_creating() {
    use aster_protocol::{Memory, MemoryScope};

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
    window.type_text("North draft");
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory { .. }))
    ));
    let target = composer::MemoryTarget::Draft {
        agent: "cli".into(),
        project: Some("north".into()),
    };
    window.app.composer.receive_target(
        &target,
        Reply::Memories(vec![Memory {
            scope: MemoryScope::Host,
            id: "north-note".into(),
            revision: 1,
            title: "North note".into(),
            text: "remember north".into(),
            deleted: false,
            updated: 1,
        }]),
    );
    window.frame();
    window.click(Role::Button, "引用");
    window.click(Role::Button, "返回对话");
    assert!(window.app.composer.has_context(composer::NEW_SESSION));

    window.shortcut(Shortcut::command('n').shift());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.agent, "cli");
    assert_eq!(window.app.draft, "North draft");
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(actions.try_recv().is_err());

    window.app.launch_prompt = Some("waiting for create".into());
    window.app.launch_session = Some("created-id".into());
    window.shortcut(Shortcut::command('n').shift());
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.agent, "cli");
    assert_eq!(window.app.draft, "North draft");
    assert_eq!(
        window.app.launch_prompt.as_deref(),
        Some("waiting for create")
    );
    assert_eq!(window.app.launch_session.as_deref(), Some("created-id"));
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn adjacent_session_shortcuts_follow_scope_order_and_preserve_drafts() {
    let (mut app, mut actions) = chat_pane("second");
    app.project = "north".into();
    app.view.active.as_mut().unwrap().project = Some("north".into());
    let session = |id: &str, project: Option<&str>, archived| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived,
        project: project.map(str::to_owned),
        worktree: None,
    };
    let first = session("first", Some("north"), false);
    let second = app.view.active.clone().unwrap();
    let third = session("third", Some("north"), false);
    app.view.sessions = vec![
        first.clone(),
        session("archived", Some("north"), true),
        second.clone(),
        session("south", Some("south"), false),
        third.clone(),
    ];
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.drafts.insert(first.id.clone(), "draft first".into());
    app.drafts.insert(third.id.clone(), "draft third".into());
    let sessions = app.view.sessions.clone();
    let projects = app.view.projects.clone();
    let view = |active| View {
        role: aster_protocol::Role::Admin,
        sessions: sessions.clone(),
        projects: projects.clone(),
        active,
        ..View::default()
    };
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command(']').shift());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "third"
    ));
    window.app.pick(view(Some(third.clone())));
    assert_eq!(window.app.draft, "draft third");
    assert_eq!(
        window.app.drafts.get("second").map(String::as_str),
        Some("draft second")
    );
    window.shortcut(Shortcut::command(']').shift());
    assert!(actions.try_recv().is_err());

    window.shortcut(Shortcut::command('[').shift());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "second"
    ));
    window.app.pick(view(Some(second.clone())));
    assert_eq!(window.app.draft, "draft second");
    assert_eq!(
        window.app.drafts.get("third").map(String::as_str),
        Some("draft third")
    );
    window.shortcut(Shortcut::command('[').shift());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "first"
    ));
    window.app.pick(view(Some(first.clone())));
    assert_eq!(window.app.draft, "draft first");
    window.shortcut(Shortcut::command('[').shift());
    assert!(actions.try_recv().is_err());

    window.app.pick(view(None));
    window.shortcut(Shortcut::command(']').shift());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == "first"
    ));
    assert!(actions.try_recv().is_err());
}

#[test]
fn new_session_stash_shortcut_restores_target_before_memory_context() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions, updates) = home_app();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    app.new_project = "north".into();
    let _ = app;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::DraftMemory { .. }))
    ));
    let note = Memory {
        scope: MemoryScope::Project,
        id: "north-note".into(),
        revision: 1,
        title: "North note".into(),
        text: "north".into(),
        deleted: false,
        updated: 1,
    };
    updates
        .try_send(Update::Memory(
            draft_target("cli", Some("north")),
            Reply::Memories(vec![note.clone()]),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "引用");
    window.click(Role::Button, "返回对话");
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("North task");
    window.shortcut(stash_shortcut());
    window.frame();
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.composer.stash_count(composer::NEW_SESSION), 1);
    assert!(!window.app.composer.has_context(composer::NEW_SESSION));

    window.app.new_project = "south".into();
    window.frame();
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "恢复");
    window.frame();
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.agent, "cli");
    assert_eq!(window.app.draft, "North task");
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    assert_eq!(window.app.composer.stash_count(composer::NEW_SESSION), 0);

    // Creating the first session disables the composer. The shortcut must not
    // move the still-pending first turn's memory and draft into the stash.
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { .. }))
    ));
    assert!(window.app.launch_prompt.is_some());
    let draft = window.app.draft.clone();
    window.shortcut(stash_shortcut());
    window.frame();
    assert_eq!(window.app.draft, draft);
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    assert_eq!(window.app.composer.stash_count(composer::NEW_SESSION), 0);
    assert!(window.app.launch_prompt.is_some());
}

#[test]
fn new_session_stash_rejects_missing_target_without_losing_entry() {
    let (mut app, _) = chat_pane("placeholder");
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.active = None;
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    app.draft = "saved".into();
    assert_eq!(
        app.stash_current_prompt(composer::NEW_SESSION, "cli"),
        composer::StashOutcome::Stashed
    );
    let id = app.composer.stash_ids(composer::NEW_SESSION)[0];
    app.new_project.clear();
    app.view.projects.clear();
    assert!(!app.restore_stash_entry(composer::NEW_SESSION, id, "cli"));
    assert!(app.draft.is_empty());
    assert_eq!(app.composer.stash_count(composer::NEW_SESSION), 1);
    assert!(app.error.contains("不可用"));
}

#[test]
fn new_session_stash_migrates_when_session_is_created() {
    let (app, mut actions, updates) = home_app();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("Saved later");
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert_eq!(window.app.composer.stash_count(composer::NEW_SESSION), 1);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("First task");
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Create { .. }))
    ));
    updates.try_send(Update::Created("target".into())).unwrap();
    window.frame();
    let session = Session {
        id: "target".into(),
        title: "target".into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    window.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session.clone()],
        active: Some(session),
        ..View::default()
    });
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Submit { .. }))
    ));
    assert_eq!(window.app.composer.stash_count(composer::NEW_SESSION), 0);
    assert_eq!(window.app.composer.stash_count("target"), 1);
    window.frame();
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "交换");
    window.frame();
    assert_eq!(window.app.draft, "Saved later");
    assert_eq!(window.app.composer.stash_count("target"), 1);
}

#[test]
fn composer_stash_is_isolated_by_host_pane_and_session() {
    let (mut app, _) = chat_pane("same");
    let first = app.address.clone();
    let second = "http://127.0.0.1:8791".to_owned();
    let second_host = Host::new(&second, "fixture-key".into()).unwrap();
    app.account.remember(&first, &app.current);
    app.account.remember(&second, &second_host);
    app.draft = "first prompt".into();
    assert_eq!(
        app.stash_current_prompt("same", "cli"),
        composer::StashOutcome::Stashed
    );
    assert!(app.draft.is_empty());
    app.choose_server(second.clone());
    assert_eq!(app.composer.stash_count("same"), 0);
    app.choose_server(first.clone());
    assert_eq!(app.composer.stash_count("same"), 1);
    assert!(app.draft.is_empty());

    let session = |id: &str| Session {
        id: id.into(),
        title: id.into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("one"), session("two")],
        active: Some(session("one")),
        ..View::default()
    });
    app.draft = "one prompt".into();
    app.stash_current_prompt("one", "cli");
    app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session("one"), session("two")],
        active: Some(session("two")),
        ..View::default()
    });
    assert_eq!(app.composer.stash_count("one"), 1);
    assert_eq!(app.composer.stash_count("two"), 0);
    assert!(app.draft.is_empty());

    let (mut left, _) = chat_pane("left");
    let (mut right, _) = chat_pane("right");
    left.collapsed = true;
    right.pane = 1;
    left.companions.push(right);
    left.draft = "left prompt".into();
    left.stash_current_prompt("left", "cli");
    let companion = left.companions.first_mut().unwrap();
    assert_eq!(companion.composer.stash_count("left"), 0);
    companion.draft = "right prompt".into();
    companion.stash_current_prompt("right", "cli");
    assert_eq!(left.composer.stash_count("left"), 1);
    assert_eq!(left.companions[0].composer.stash_count("right"), 1);
}

#[test]
fn late_sent_receipt_preserves_stashed_then_restored_prompt_and_context() {
    use aster_protocol::{Memory, MemoryScope};
    let (mut app, mut actions) = chat_pane("late");
    app.draft = "same".into();
    let (tx, rx) = mpsc::channel(8);
    app.updates = rx;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    open_memory_library(&mut window);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Memory { .. }))
    ));
    let note = Memory {
        scope: MemoryScope::Session,
        id: "late-note".into(),
        revision: 1,
        title: "Late note".into(),
        text: "remember".into(),
        deleted: false,
        updated: 1,
    };
    tx.try_send(Update::Memory(
        composer::MemoryTarget::Session("late".into()),
        Reply::Memories(vec![note.clone()]),
    ))
    .unwrap();
    window.frame();
    window.click(Role::Button, "引用");
    window.click(Role::Button, "返回对话");
    window.click(Role::Button, "发送");
    let Ok(Action::Run(Call::Compose { id, .. })) = actions.try_recv() else {
        panic!()
    };
    assert!(window.app.pending.is_some());
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert!(window.app.draft.is_empty());
    assert!(!window.app.composer.has_context("late"));
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "恢复");
    window.frame();
    assert_eq!(window.app.draft, "same");
    assert!(window.app.composer.has_context("late"));
    tx.try_send(Update::Sent(Box::new(stash_task(
        &id,
        "late",
        "same",
        vec![note.reference()],
    ))))
    .unwrap();
    window.frame();
    assert_eq!(window.app.draft, "same");
    assert!(window.app.composer.has_context("late"));
    assert!(window.app.pending.is_none());
}

#[test]
fn late_reconcile_submission_preserves_restored_prompt() {
    let (mut app, _) = chat_pane("s");
    app.draft = "same".into();
    let call = app.composer.submission("s".into(), "same", None);
    assert!(matches!(call, Call::Submit { .. }));
    assert_eq!(
        app.stash_current_prompt("s", "cli"),
        composer::StashOutcome::Stashed
    );
    let id = app.composer.stash_ids("s")[0];
    assert!(app.restore_stash_entry("s", id, "cli"));
    assert_eq!(app.draft, "same");
    let Call::Submit { id: call_id, .. } = &call else {
        panic!()
    };
    let call_id = call_id.clone();
    app.resume_submission = Some(call);
    let session = app.view.active.clone().unwrap();
    app.reconcile_submission(&View {
        role: aster_protocol::Role::Admin,
        active: Some(session.clone()),
        history: vec![stash_task(&call_id, "s", "same", Vec::new())],
        ..View::default()
    });
    assert_eq!(app.draft, "same");
    assert!(app.resume_submission.is_none());

    let (mut fresh, _) = chat_pane("s");
    fresh.draft = "same".into();
    let call = fresh.composer.submission("s".into(), "same", None);
    let Call::Submit { id: fresh_id, .. } = &call else {
        panic!()
    };
    let fresh_id = fresh_id.clone();
    fresh.resume_submission = Some(call);
    fresh.reconcile_submission(&View {
        role: aster_protocol::Role::Admin,
        active: Some(session),
        history: vec![stash_task(&fresh_id, "s", "same", Vec::new())],
        ..View::default()
    });
    assert!(fresh.draft.is_empty());
}

#[test]
fn losing_run_permission_clears_composer_stash() {
    let (mut app, _) = chat_pane("s");
    let (tx, rx) = mpsc::channel(8);
    app.updates = rx;
    app.draft = "alpha".into();
    app.stash_current_prompt("s", "cli");
    assert_eq!(app.composer.stash_count("s"), 1);
    let session = app.view.active.clone().unwrap();
    app.pick(View {
        role: aster_protocol::Role::Viewer,
        agents: vec!["cli".into()],
        sessions: vec![session.clone()],
        active: Some(session.clone()),
        ..View::default()
    });
    assert_eq!(app.composer.stash_count("s"), 0);
    assert!(!app.composer.any_stashed());

    app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into()],
        sessions: vec![session.clone()],
        active: Some(session),
        ..View::default()
    });
    app.draft = "beta".into();
    app.stash_current_prompt("s", "cli");
    assert_eq!(app.composer.stash_count("s"), 1);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    tx.try_send(Update::Offline("HTTP 401 Unauthorized".into()))
        .unwrap();
    window.frame();
    assert_eq!(window.app.composer.stash_count("s"), 0);
    assert!(!window.app.composer.any_stashed());
}

#[test]
fn narrow_composer_stash_button_remains_usable() {
    let (mut app, _) = chat_pane("narrow");
    app.draft = "alpha".into();
    let mut window = Harness::with(Setup::new().size(700, 700), app);
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.composer.stash_count("narrow"), 1);
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "恢复");
    window.frame();
    assert_eq!(window.app.draft, "alpha");
}

#[test]
fn late_instruction_receipt_preserves_stashed_then_restored_prompt() {
    let (mut app, mut actions) = chat_pane("s");
    app.draft = "same".into();
    let (tx, rx) = mpsc::channel(8);
    app.updates = rx;
    let mut task = stash_task("turn", "s", "old", Vec::new());
    task.steerable = true;
    task.state = "running".into();
    app.view.history = vec![task];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "补充本轮");
    let Ok(Action::Run(Call::Steer { id, .. })) = actions.try_recv() else {
        panic!()
    };
    window.click(Role::Button, "暂存");
    window.click(Role::MenuItem, "暂存当前输入");
    window.frame();
    assert!(window.app.draft.is_empty());
    window.click(Role::Button, "暂存");
    window.click(Role::Button, "恢复");
    window.frame();
    assert_eq!(window.app.draft, "same");
    tx.try_send(Update::Instruction("s".into(), id)).unwrap();
    window.frame();
    assert_eq!(window.app.draft, "same");
}

fn side_child_card(child: &str) -> Card {
    Card {
        session: Session {
            id: child.into(),
            title: "Side child".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        },
        parent: Some("main".into()),
        origin: "side".into(),
        state: "idle".into(),
        queued: 0,
        pending: 0,
        turns: 0,
        paused: false,
        pinned: false,
        questions: 0,
        question_run: None,
        artifacts: 0,
        active_workflows: 0,
        idle: true,
        current_task: None,
        updated: 1,
        preview: String::new(),
    }
}

fn side_pane(child: &str) -> (Desktop, mpsc::Receiver<Action>) {
    let (mut app, actions) = chat_pane("main");
    app.view.cards = vec![side_child_card(child)];
    app.open_tab(workspace::Tab::Side);
    app.select_side_child(child);
    (app, actions)
}

#[test]
fn slash_side_and_btw_create_side_branches_without_main_submission() {
    use aster_protocol::BranchKind;
    for command in ["/side", "/btw"] {
        let (mut app, mut actions) = chat_pane("main");
        let content = format!("explain {command}");
        app.draft = format!("{command} {content}");
        app.pending = Some(Call::Submit {
            session: "main".into(),
            id: "existing-main-turn".into(),
            prompt: "existing task".into(),
        });
        app.shelf
            .drafts
            .insert("old-side".into(), "keep child draft".into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "发送");
        let Ok(Action::Inspect(request)) = actions.try_recv() else {
            panic!("{command} should use an independent inspect request");
        };
        assert_eq!(request.parent, "main");
        assert!(matches!(
            &request.call,
            Call::Branch {
                session,
                agent,
                title,
                kind: BranchKind::Side,
                prompt: Some(prompt),
            } if session == "main"
                && agent == "cli"
                && prompt == &content
                && title.starts_with("侧聊 · ")
        ));
        assert!(
            actions.try_recv().is_err(),
            "{command} must not submit to main"
        );
        assert!(
            window.app.draft.is_empty(),
            "{command} clears main draft after dispatch"
        );
        assert_eq!(window.app.panel.tab(), workspace::Tab::Side);
        assert!(matches!(
            &window.app.pending,
            Some(Call::Submit { id, .. }) if id == "existing-main-turn"
        ));
        assert_eq!(
            window.app.shelf.drafts.get("new:main").map(String::as_str),
            Some(content.as_str())
        );
        assert_eq!(
            window.app.shelf.drafts.get("old-side").map(String::as_str),
            Some("keep child draft")
        );
    }
}

#[test]
fn slash_side_opens_new_side_and_preserves_drafts() {
    let (mut app, mut actions) = side_pane("old-side");
    app.shelf
        .drafts
        .insert("new:main".into(), "keep new draft".into());
    app.shelf
        .drafts
        .insert("old-side".into(), "keep child draft".into());
    app.draft = "/side".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(actions.try_recv().is_err());
    assert!(window.app.draft.is_empty());
    assert_eq!(window.app.panel.tab(), workspace::Tab::Side);
    assert!(window.find(Role::Label, "在旁边追问").is_some());
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("keep new draft")
    );
    assert_eq!(
        window.app.shelf.drafts.get("old-side").map(String::as_str),
        Some("keep child draft")
    );
}

#[test]
fn slash_side_existing_draft_opens_side_without_overwriting_or_dispatch() {
    let (mut app, mut actions) = chat_pane("main");
    app.shelf
        .drafts
        .insert("new:main".into(), "existing side draft".into());
    app.draft = "/side new slash question".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(
        actions.try_recv().is_err(),
        "existing side draft must block dispatch"
    );
    assert_eq!(window.app.draft, "/side new slash question");
    assert_eq!(window.app.panel.tab(), workspace::Tab::Side);
    assert!(!window.app.error.is_empty());
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("existing side draft")
    );
    window.frame();
    assert!(
        window
            .find(Role::Label, "侧聊已有未发送草稿，请先发送或清空后再试。")
            .is_some()
    );
}

#[test]
fn slash_side_server_error_preserves_draft_and_retries() {
    let (mut app, mut actions) = chat_pane("main");
    app.draft = "/side explain failure".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("slash side should dispatch an inspect request");
    };
    assert!(matches!(
        &request.call,
        Call::Branch {
            prompt: Some(prompt),
            ..
        } if prompt == "explain failure"
    ));
    assert!(actions.try_recv().is_err());
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("explain failure")
    );
    assert!(window.app.draft.is_empty());
    window.app.shelf.receive_error("host failed");
    window.frame();
    assert!(
        window.find(Role::Label, "host failed").is_some(),
        "server failure should be shown"
    );
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("explain failure")
    );
    assert!(actions.try_recv().is_err());
    window.click(Role::Button, "发送侧聊");
    let Ok(Action::Inspect(retry)) = actions.try_recv() else {
        panic!("preserved side draft should retry");
    };
    assert!(matches!(
        &retry.call,
        Call::Branch {
            prompt: Some(prompt),
            ..
        } if prompt == "explain failure"
    ));
    assert!(actions.try_recv().is_err());
}

#[test]
fn slash_side_success_clears_dispatched_draft_and_preserves_child_draft() {
    let (mut app, mut actions) = chat_pane("main");
    app.shelf
        .drafts
        .insert("old-side".into(), "keep child draft".into());
    app.draft = "/side create child".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Inspect(request)) if matches!(request.call, Call::Branch { .. })
    ));
    assert!(actions.try_recv().is_err());
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("create child")
    );
    window.app.shelf.receive_child("side-child");
    window.frame();
    assert!(!window.app.shelf.drafts.contains_key("new:main"));
    assert_eq!(
        window.app.shelf.drafts.get("old-side").map(String::as_str),
        Some("keep child draft")
    );
    assert!(window.app.draft.is_empty());
    while let Ok(action) = actions.try_recv() {
        assert!(
            !matches!(action, Action::Run(_)),
            "slash side must not submit to main"
        );
    }
}

#[test]
fn slash_side_guards_pending_queue_empty_length_and_permissions() {
    let (mut app, mut actions) = chat_pane("main");
    app.draft = "/side first question".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Inspect(request)) if matches!(request.call, Call::Branch { .. })
    ));
    assert!(window.app.draft.is_empty());
    window.app.draft = "/btw second question".into();
    window.frame();
    window.click(Role::Button, "发送");
    assert!(
        actions.try_recv().is_err(),
        "pending side request blocks another"
    );
    assert_eq!(window.app.draft, "/btw second question");

    let (mut app, _) = chat_pane("main");
    let (tx, mut queue) = mpsc::channel(1);
    tx.try_send(Action::Refresh).unwrap();
    app.actions = tx;
    app.draft = "/side queue full".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(matches!(queue.try_recv(), Ok(Action::Refresh)));
    assert!(queue.try_recv().is_err());
    assert_eq!(window.app.draft, "/side queue full");
    assert_eq!(window.app.panel.tab(), workspace::Tab::Chat);
    assert_eq!(
        window.app.shelf.drafts.get("new:main").map(String::as_str),
        Some("queue full")
    );

    let (mut app, mut actions) = chat_pane("main");
    app.draft = "/btw".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "发送");
    assert!(actions.try_recv().is_err());
    assert_eq!(window.app.draft, "/btw");
    assert!(!window.app.error.is_empty());

    let (mut app, mut actions) = chat_pane("main");
    app.draft = format!("/side {}", "x".repeat(65536));
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.get(Role::Button, "发送").node.is_disabled());
    window.click(Role::Button, "发送");
    assert!(actions.try_recv().is_err());
    assert!(window.app.draft.starts_with("/side "));

    for offline in [true, false] {
        let (mut app, mut actions) = chat_pane("main");
        app.draft = "/side blocked by state".into();
        if offline {
            app.offline = true;
        } else {
            app.view.active.as_mut().unwrap().archived = true;
        }
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        if offline {
            assert!(window.get(Role::Button, "发送").node.is_disabled());
        } else {
            assert!(window.find(Role::Button, "发送").is_none());
        }
        window.shortcut(Shortcut::command(cpui::Key::Enter));
        assert!(actions.try_recv().is_err());
        assert_eq!(window.app.draft, "/side blocked by state");
    }

    let (mut app, mut actions) = chat_pane("main");
    app.view.role = aster_protocol::Role::Viewer;
    app.draft = "/side viewer".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Button, "发送").is_none());
    window.shortcut(Shortcut::command(cpui::Key::Enter));
    assert!(actions.try_recv().is_err());
    assert_eq!(window.app.draft, "/side viewer");
}

#[test]
fn side_chat_model_and_effort_submit_with_options_without_handoff() {
    use aster_protocol::{TurnChoices, TurnModel};
    let (mut app, mut actions) = side_pane("side-child");
    app.composer.discovered(
        "cli".into(),
        composer::Discovery::Models(Some(TurnChoices {
            agent: "cli".into(),
            provider: "fixture".into(),
            protocol: "text".into(),
            models: vec![TurnModel {
                model: "demo".into(),
                display_name: "Demo".into(),
                is_default: true,
                default_reasoning_effort: None,
                reasoning_efforts: vec!["low".into(), "high".into()],
            }],
        })),
    );
    let mut window = Harness::with(Setup::new().size(800, 760), app);
    window.click(Role::Button, "Demo");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Discover { agent, limits: false }) if agent == "cli"
    ));
    assert!(window.find(Role::Label, "交接给其他 Agent").is_none());
    assert!(!any_value_contains(&window, "Kettu 0.2.1 Release Notes"));
    assert!(
        window
            .find(Role::Label, "切换模型可能影响提示缓存。")
            .is_some()
    );
    window.click(Role::MenuItemCheckBox, "Demo");
    window.frame();
    window.click(Role::Button, "默认");
    window.click(Role::MenuItem, "高");
    window.frame();
    assert!(window.find(Role::Button, "推理 · 高").is_some());
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("side with options");
    window.click(Role::Button, "发送侧聊");
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("side send should use inspect");
    };
    assert_eq!(request.parent, "main");
    let Call::SubmitWithOptions {
        session,
        id,
        prompt,
        files,
        memories,
        options,
    } = &request.call
    else {
        panic!("expected SubmitWithOptions");
    };
    assert_eq!(session, "side-child");
    assert!(!id.is_empty());
    assert_eq!(prompt, "side with options");
    assert!(files.is_empty() && memories.is_empty());
    assert_eq!(options.model.as_deref(), Some("demo"));
    assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
    assert!(actions.try_recv().is_err());
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("side with options")
    );
}

#[test]
fn side_chat_default_model_still_submits_without_options() {
    let (app, mut actions) = side_pane("side-child");
    let mut window = Harness::with(Setup::new().size(800, 760), app);
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("side default");
    window.click(Role::Button, "发送侧聊");
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("side send should use inspect");
    };
    assert!(matches!(
        &request.call,
        Call::Submit { session, prompt, .. } if session == "side-child" && prompt == "side default"
    ));
    assert!(actions.try_recv().is_err());
}

fn harness_installed(
    id: &str,
    label: &str,
    protocol: &str,
    provider: &str,
    version: &str,
    path: &str,
    install_hint: &str,
) -> HarnessInfo {
    HarnessInfo {
        id: id.into(),
        label: label.into(),
        command: id.into(),
        protocol: protocol.into(),
        provider: provider.into(),
        supported: true,
        installed: true,
        version: version.into(),
        path: path.into(),
        install_hint: install_hint.into(),
    }
}

fn harness_missing(
    id: &str,
    label: &str,
    protocol: &str,
    provider: &str,
    install_hint: &str,
) -> HarnessInfo {
    HarnessInfo {
        id: id.into(),
        label: label.into(),
        command: id.into(),
        protocol: protocol.into(),
        provider: provider.into(),
        supported: true,
        installed: false,
        version: String::new(),
        path: String::new(),
        install_hint: install_hint.into(),
    }
}

fn harness_agent_fixture(name: &str, protocol: &str) -> AgentInfo {
    AgentInfo {
        name: name.into(),
        protocol: protocol.into(),
        discovered: true,
        runtime: Some(aster_protocol::AgentState {
            revision: 1,
            enabled: true,
            concurrency: None,
            workers: 4,
            sessions: 2,
            queued: 0,
            active: Vec::new(),
            cancelling: 0,
            approvals: 0,
        }),
        model: "gpt-5".into(),
        provider: "OpenAI".into(),
    }
}

fn harness_page_app() -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (sender, receiver) = mpsc::channel(12);
    app.actions = sender;
    app.view.role = aster_protocol::Role::Admin;
    app.page = Page::Agents;
    (app, receiver)
}

fn has_label(window: &Harness<Desktop>, name: &str) -> bool {
    window
        .all(Role::Label)
        .iter()
        .any(|label| label.name() == Some(name))
}

fn has_label_containing(window: &Harness<Desktop>, needle: &str) -> bool {
    window
        .all(Role::Label)
        .iter()
        .any(|label| label.name().is_some_and(|name| name.contains(needle)))
}

const PI_HINT: &str =
    "安装 pi 并确保其在 PATH 中；使用 RPC（--mode rpc）驱动，工具与会话由 Aster 权限和运行时管理";

use crate::agents::{FleetDetail, FleetView};

fn focus_by_tab(window: &mut Harness<Desktop>, target: &cpui_test::Element) {
    for _ in 0..40 {
        window.key(cpui::Key::Tab);
        if window
            .focused()
            .as_ref()
            .is_some_and(|node| node.id == target.id)
        {
            return;
        }
    }
    panic!("widget {:?} did not receive Tab focus", target.name());
}

fn policy_note_count(window: &Harness<Desktop>) -> usize {
    window
        .all(Role::Label)
        .iter()
        .filter(|label| {
            label
                .name()
                .is_some_and(|name| name.contains("不会执行包管理器"))
        })
        .count()
}

#[test]
fn harness_page_groups_agents_and_catalog_with_registry_metadata() {
    let (mut app, _actions) = harness_page_app();
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    app.view.harnesses = vec![
        // Deliberately unsorted input: catalog sorts each group stably by label.
        harness_installed(
            "codex-cli",
            "Codex CLI",
            "codex",
            "OpenAI",
            "1.2.3",
            "/opt/aster/bin/codex",
            "安装 Codex CLI 并确保其在 PATH 中",
        ),
        harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT),
        harness_installed(
            "claude",
            "Claude Code ACP",
            "acp",
            "",
            "2.0.1",
            "/usr/local/bin/claude-code-acp",
            "安装 claude-code-acp 并确保其在 PATH 中",
        ),
    ];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();

    // Original management entry lands on the registered-agent instance view by default.
    assert_eq!(window.app.fleet.view, FleetView::Agents);
    assert!(window.app.fleet.detail.is_none());
    assert!(has_label(&window, "智能体实例"));
    assert!(has_label(&window, "智能体"));
    assert!(has_label(
        &window,
        "OpenAI / gpt-5 · Codex CLI JSON · 自动发现"
    ));
    assert!(has_label(&window, "1 个已注册智能体实例 · 0 个暂停调度"));
    assert!(
        !has_label(&window, "Pi"),
        "catalog cards are not mixed into the instance list"
    );
    assert!(
        !has_label(&window, "1.2.3"),
        "compact rows do not repeat version/path blocks"
    );

    let row = window.get(Role::Button, "Codex");
    assert!(
        (54.0..=64.0).contains(&row.rect().h) && row.rect().w > 500.0,
        "compact full-width row geometry: {:?}",
        row.rect()
    );
    assert!(window.find(Role::Button, "新建会话").is_some());
    assert!(window.find(Role::Button, "暂停").is_none());
    assert_eq!(
        policy_note_count(&window),
        1,
        "policy note lives once in the footer"
    );

    window.click(Role::Tab, "Harness");
    window.frame();
    assert_eq!(window.app.fleet.view, FleetView::Harness);
    assert!(has_label_containing(&window, "已安装 ·"));
    assert!(has_label_containing(&window, "未安装 ·"));
    assert!(!has_label(&window, "智能体实例"));
    assert!(!has_label(&window, "已接入 Agent"));

    let buttons = window.all(Role::Button);
    let position = |name: &str| {
        buttons
            .iter()
            .position(|button| button.name() == Some(name))
            .unwrap_or_else(|| panic!("missing harness card {name}"))
    };
    assert!(
        position("Claude Code") < position("Codex"),
        "installed group sorted by label"
    );
    for label in ["Claude Code", "Codex", "Pi"] {
        let card = window.get(Role::Button, label);
        assert!(card.rect().w > 200.0 && card.rect().h > 50.0);
    }
    assert!(has_label_containing(&window, "1.2.3 · 你自己装的"));
    assert!(has_label_containing(&window, "1 个智能体"));
    assert!(has_label_containing(&window, "2.0.1 · 你自己装的"));
    assert!(has_label(&window, "未安装"));
    assert!(
        window.find(Role::Button, "安装方式").is_none(),
        "no primary Install-method button on installed cards"
    );
    assert!(
        has_label(&window, "安装方式"),
        "uninstalled card keeps install-method label"
    );
    assert_eq!(policy_note_count(&window), 1);
}

#[test]
fn harness_catalog_shows_one_concise_card_per_product() {
    let (mut app, _actions) = harness_page_app();
    app.fleet.view = FleetView::Harness;
    let legacy_labels = [
        ("claude", "Claude Code ACP"),
        ("codex", "Codex ACP"),
        ("gemini", "Gemini ACP"),
        ("codex-app", "Codex App Server"),
        ("codex-cli", "Codex CLI"),
        ("claude-cli", "Claude Code CLI"),
        ("pi", "Pi（RPC）"),
    ];
    app.view.harnesses = aster_runtime::HARNESSES
        .iter()
        .map(|profile| {
            let installed = profile.id == "pi";
            HarnessInfo {
                id: profile.id.into(),
                label: legacy_labels
                    .iter()
                    .find(|(id, _)| *id == profile.id)
                    .unwrap()
                    .1
                    .into(),
                command: profile.command.into(),
                protocol: profile.protocol.into(),
                provider: profile.provider.into(),
                supported: profile.supported,
                installed,
                version: if installed {
                    "1.12.0".into()
                } else {
                    String::new()
                },
                path: if installed {
                    "/usr/local/bin/pi".into()
                } else {
                    String::new()
                },
                install_hint: profile.install_hint.into(),
            }
        })
        .collect();
    app.view.agents = vec!["codex".into(), "codex-app".into(), "pi".into()];
    app.view.agent_details = vec![
        harness_agent_fixture("codex", "acp"),
        harness_agent_fixture("codex-app", "codex-app-server"),
        harness_agent_fixture("pi", "pi-rpc"),
    ];

    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(has_label(&window, "已安装 · 1"));
    assert!(has_label(&window, "未安装 · 3"));
    for label in ["Pi", "Claude Code", "Codex", "Gemini"] {
        assert!(
            window.find(Role::Button, label).is_some(),
            "missing {label}"
        );
    }
    for legacy in [
        "Pi（RPC）",
        "Claude Code ACP",
        "Claude Code CLI",
        "Codex ACP",
        "Codex App Server",
        "Codex CLI",
        "Gemini ACP",
    ] {
        assert!(
            window.find(Role::Button, legacy).is_none(),
            "unexpected {legacy}"
        );
    }
    assert!(has_label_containing(&window, "1.12.0 · 你自己装的"));
    assert!(has_label_containing(&window, "1 个智能体"));

    window.click(Role::Button, "Codex");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("codex".into()))
    );
    assert!(has_label_containing(&window, "Codex App Server"));
    assert!(has_label_containing(&window, "ACP（acp）"));
    assert!(has_label_containing(&window, "Codex CLI JSON"));
    assert!(window.find(Role::Button, "Codex · codex").is_some());
    assert!(window.find(Role::Button, "Codex · codex-app").is_some());

    window.app.fleet.detail = None;
    window.app.fleet.view = FleetView::Agents;
    window.frame();
    let codex_rows = window
        .all(Role::Button)
        .iter()
        .filter(|button| button.name() == Some("Codex"))
        .count();
    assert_eq!(codex_rows, 2, "instance names drop transport suffixes");
    assert!(window.find(Role::Button, "Codex ACP").is_none());
    assert!(window.find(Role::Button, "Pi").is_some());
    assert!(window.find(Role::Button, "Pi（RPC）").is_none());
}

#[test]
fn harness_rows_cards_keyboard_open_detail_back_and_focus_restore() {
    let (mut app, mut actions) = harness_page_app();
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    app.view.harnesses = vec![
        harness_installed(
            "codex-cli",
            "Codex CLI",
            "codex",
            "OpenAI",
            "1.2.3",
            "/opt/aster/bin/codex",
            "安装 Codex CLI 并确保其在 PATH 中",
        ),
        harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT),
    ];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();

    let row = window.get(Role::Button, "Codex");
    focus_by_tab(&mut window, &row);
    window.key(cpui::Key::Enter);
    window.frame();
    assert_eq!(window.app.page, Page::Agents);
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Agent("codex-cli".into()))
    );
    assert!(has_label(&window, "运行指标"));
    assert!(has_label(&window, "版本"));
    assert!(has_label(&window, "1.2.3"));
    assert!(has_label(&window, "/opt/aster/bin/codex"));
    assert!(has_label(&window, "同时执行的任务数"));
    assert!(window.find(Role::Button, "新建会话").is_some());
    assert!(window.find(Role::Button, "返回").is_some());

    window.click(Role::Button, "暂停");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::ControlAgent {
            agent,
            revision: 1,
            action: aster_protocol::AgentAction::Drain,
        })) if agent == "codex-cli"
    ));

    // Selection keeps revision/active guards and snapshot confirmation.
    {
        let state = window.app.view.agent_details[0].runtime.as_mut().unwrap();
        state.revision = 2;
        state.active = vec!["task-active".into()];
    }
    window.frame();
    assert!(has_label(
        &window,
        "服务器上的设置或运行任务已变化。请重新核对后操作。"
    ));
    assert!(window.find(Role::Button, "应用").is_none());
    window.click(Role::Button, "读取当前状态");
    window.frame();
    assert!(window.find(Role::Button, "应用").is_some());
    assert!(!has_label(
        &window,
        "服务器上的设置或运行任务已变化。请重新核对后操作。"
    ));

    window.click(Role::Button, "停止");
    window.frame();
    assert!(has_label(&window, "确认停止此 Agent？"));
    assert!(window.find(Role::Button, "确认停止").is_some());
    window.click(Role::Button, "取消");
    window.frame();
    assert!(!has_label(&window, "确认停止此 Agent？"));
    assert!(window.find(Role::Button, "确认停止").is_none());

    let copied = window.click(Role::Button, "复制路径");
    assert_eq!(copied.clipboard.as_deref(), Some("/opt/aster/bin/codex"));

    window.click(Role::Button, "返回");
    window.frame();
    assert!(window.app.fleet.detail.is_none());
    let row_again = window.get(Role::Button, "Codex");
    assert_eq!(
        window.focused().map(|node| node.id),
        Some(row_again.id),
        "back from detail restores focus to originating row"
    );
    window.key(cpui::Key::Space);
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Agent("codex-cli".into())),
        "Space reopens focused row detail"
    );
    window.click(Role::Button, "返回");
    window.frame();

    window.click(Role::Tab, "Harness");
    window.frame();
    let card = window.get(Role::Button, "Pi");
    focus_by_tab(&mut window, &card);
    window.key(cpui::Key::Space);
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("pi".into()))
    );
    assert!(window.find(Role::Dialog, "安装方式").is_none());
    window.click(Role::Button, "返回");
    window.frame();
    assert!(window.app.fleet.detail.is_none());
    assert_eq!(
        window.focused().map(|node| node.id),
        Some(window.get(Role::Button, "Pi").id),
        "back from Harness detail restores card focus"
    );
}

#[test]
fn harness_agent_row_new_session_button_and_footer_link_do_not_open_row_detail() {
    let (mut app, mut actions) = harness_page_app();
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();

    window.click(Role::Button, "新建会话");
    window.frame();
    assert_eq!(window.app.page, Page::Thread);
    assert!(window.app.fleet.detail.is_none());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));

    window.app.open(Page::Agents);
    window.frame();
    assert_eq!(window.app.page, Page::Agents);
    window.click(Role::Button, "要用别的程序，到 Harness 里查看");
    window.frame();
    assert_eq!(window.app.page, Page::Agents);
    assert_eq!(window.app.fleet.view, FleetView::Harness);
    assert!(window.app.fleet.detail.is_none());
}

#[test]
fn harness_search_filters_agents_and_catalog_and_offers_clear() {
    let (mut app, _actions) = harness_page_app();
    app.fleet.view = FleetView::Harness;
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    app.view.harnesses = vec![
        harness_installed(
            "codex-cli",
            "Codex CLI",
            "codex",
            "OpenAI",
            "1.2.3",
            "/opt/aster/bin/codex",
            "安装 Codex CLI 并确保其在 PATH 中",
        ),
        harness_installed(
            "claude",
            "Claude Code ACP",
            "acp",
            "",
            "2.0.1",
            "/usr/local/bin/claude",
            "安装 Claude",
        ),
        harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT),
        harness_missing("gemini", "Gemini ACP", "acp", "Google", "安装 Gemini CLI"),
    ];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    let search = window.only(Role::TextInput);
    window.click_at(search.center());
    window.type_text("pi");
    window.frame();
    assert_eq!(window.app.fleet.query, "pi");
    assert!(has_label(&window, "Pi"));
    assert!(
        !has_label(&window, "Gemini"),
        "uninstalled group is filtered"
    );
    assert!(
        has_label(&window, "Codex") && has_label(&window, "Claude Code"),
        "installed group is never filtered by the uninstalled search"
    );
    assert!(has_label(&window, "匹配 1 / 2"), "match / total count");
    assert!(
        has_label_containing(&window, "已安装 · 2"),
        "installed count stays unfiltered"
    );

    window.app.fleet.query = "no-match".into();
    window.frame();
    assert!(has_label(&window, "没有匹配的 Harness"));
    assert!(has_label(&window, "匹配 0 / 2"));
    assert!(window.find(Role::Button, "清除搜索").is_some());
    assert!(
        has_label(&window, "Codex"),
        "installed group still visible at zero match"
    );
    assert!(window.find(Role::Button, "Pi").is_none());
    window.click(Role::Button, "清除搜索");
    window.frame();
    assert!(window.app.fleet.query.is_empty());
    assert!(has_label(&window, "Gemini"));
    assert_eq!(
        window.focused().map(|node| node.id),
        Some(window.only(Role::TextInput).id)
    );

    // Escape clears committed text first, but leaves active IME composition alone.
    window.type_text("pi");
    window.frame();
    assert_eq!(window.app.fleet.query, "pi");
    window.compose("zhong");
    window.key(cpui::Key::Escape);
    window.frame();
    assert_eq!(window.app.fleet.query, "pi", "IME preedit consumes Escape");
    assert_eq!(window.app.page, Page::Agents);
    window.compose("");
    window.key(cpui::Key::Escape);
    assert!(
        window.app.fleet.query.is_empty(),
        "Escape clears query first"
    );
    assert_eq!(window.app.page, Page::Agents);
    assert_eq!(window.app.fleet.view, FleetView::Harness);

    // Switching views or leaving the page clears the query.
    window.type_text("pi");
    assert_eq!(window.app.fleet.query, "pi");
    window.click(Role::Tab, "智能体");
    window.frame();
    assert_eq!(window.app.fleet.view, FleetView::Agents);
    assert!(window.app.fleet.query.is_empty());
    window.click(Role::Tab, "Harness");
    window.frame();
    window.click_at(window.only(Role::TextInput).center());
    window.type_text("gemini");
    assert_eq!(window.app.fleet.query, "gemini");
    window.app.open(Page::Overview);
    window.frame();
    assert!(
        window.app.fleet.query.is_empty(),
        "leaving page clears query"
    );
}

#[test]
fn harness_empty_states_distinguish_offline_connected_and_filtered() {
    let (mut app, mut actions) = harness_page_app();
    app.offline = true;
    app.view.harnesses = vec![harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT)];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(has_label(&window, "连接已断开"));
    assert!(has_label_containing(&window, "离线快照"));
    assert!(!has_label(&window, "还没有智能体"));
    assert!(window.find(Role::Button, "立即重新扫描").is_none());
    assert!(window.find(Role::Button, "刷新状态").is_none());
    assert!(window.find(Role::Button, "重新加载环境").is_none());
    window.click(Role::Button, "连接设置");
    window.frame();
    assert_eq!(window.app.page, Page::Agents);
    assert!(window.app.settings_open);
    assert_eq!(window.app.settings_tab, "hosts");
    assert!(actions.try_recv().is_err());

    // Old cached runtime state is labelled as a neutral snapshot, never green live "就绪".
    let (mut app, _actions) = harness_page_app();
    app.offline = true;
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(has_label(&window, "离线快照"));
    assert!(!has_label(&window, "就绪"));
    assert!(window.get(Role::Button, "新建会话").node.is_disabled());
    window.click(Role::Button, "codex-cli");
    window.frame();
    assert!(has_label(&window, "离线快照"));
    assert!(!has_label(&window, "就绪"));
    assert!(window.find(Role::Button, "暂停").is_none());
    assert!(window.find(Role::Button, "停止").is_none());

    let (mut app, mut actions) = harness_page_app();
    app.view.harnesses = vec![harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT)];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(has_label(&window, "还没有智能体"));
    assert!(has_label_containing(
        &window,
        "此服务器还没有可调度的 Agent"
    ));
    assert!(!has_label_containing(
        &window,
        "这台电脑还没有可调度的 Agent"
    ));
    assert!(!has_label(&window, "连接已断开"));
    assert!(window.find(Role::Button, "重新扫描").is_none());
    window.click(Role::Button, "刷新状态");
    assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
    assert!(actions.try_recv().is_err());

    window.click(Role::Tab, "Harness");
    window.frame();
    window.click(Role::Button, "Pi");
    window.frame();
    assert!(
        has_label(&window, PI_HINT),
        "install hint is preserved in Harness detail"
    );
}

#[test]
fn harness_install_dialog_explains_hint_without_faking_installation() {
    let (mut app, _actions) = harness_page_app();
    app.fleet.view = FleetView::Harness;
    app.view.harnesses = vec![
        harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT),
        {
            let mut legacy = harness_installed(
                "legacy",
                "Legacy Tool",
                "acp",
                "Vendor",
                "0.9.0",
                "/opt/legacy/bin",
                "Legacy install",
            );
            legacy.supported = false;
            legacy
        },
    ];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(
        has_label(&window, "不受支持"),
        "installed supported=false card shows warning badge"
    );

    window.click(Role::Button, "Pi");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("pi".into()))
    );
    assert!(window.find(Role::Dialog, "安装方式").is_none());
    assert!(has_label(&window, PI_HINT));
    assert!(has_label(&window, "Pi RPC（pi-rpc）"));
    assert!(has_label(&window, "受支持（supported=true）"));
    assert!(has_label_containing(&window, "不会执行包管理器"));
    assert!(has_label_containing(&window, "下一阶段"));
    assert_eq!(policy_note_count(&window), 1);
    assert!(window.find(Role::Button, "安装").is_none());
    assert!(window.find(Role::Button, "更新").is_none());
    assert!(window.find(Role::Button, "检查更新").is_none());
    assert!(window.find(Role::Button, "安装方式").is_none());
    assert!(!has_label(&window, "已是最新"));

    window.click(Role::Button, "返回");
    window.frame();
    window.click(Role::Button, "Legacy Tool");
    window.frame();
    assert!(has_label(&window, "不受支持（supported=false）"));
    assert!(has_label_containing(&window, "此 Harness 当前不受支持"));
    let copied = window.click(Role::Button, "复制路径");
    assert_eq!(copied.clipboard.as_deref(), Some("/opt/legacy/bin"));
}

#[test]
fn harness_rescan_refreshes_remote_and_uses_desktop_agents_locally() {
    let (app, mut actions) = harness_page_app();
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    assert!(window.find(Role::Button, "重新扫描").is_none());
    window.click(Role::Button, "刷新状态");
    assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
    assert!(actions.try_recv().is_err());

    let temp = tempfile::tempdir().unwrap();
    let host_root = temp.path().join("host");
    crate::managed::create_private_directory(&host_root).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let database =
        toml::Value::String(host_root.join("aster.sqlite3").to_str().unwrap().to_owned())
            .to_string();
    std::fs::write(
        host_root.join("host.toml"),
        format!("listen = \"127.0.0.1:{port}\"\ndatabase = {database}\nparallel = 2\n"),
    )
    .unwrap();
    let managed =
        crate::managed::ManagedHost::start_in(host_root, temp.path().to_path_buf()).unwrap();
    let url = managed.address().to_owned();
    let mut app = Desktop::new(managed.host().unwrap(), url.clone());
    app.host = None;
    let (sender, mut actions) = mpsc::channel(12);
    app.actions = sender;
    app.view.role = aster_protocol::Role::Admin;
    app.page = Page::Agents;
    app.managed_address = Some(url);
    app.local_agents = Some(managed.profiles.clone());
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    assert!(has_label(&window, "还没有智能体"));
    assert!(has_label_containing(
        &window,
        "这台电脑还没有可调度的 Agent"
    ));
    assert!(!has_label_containing(
        &window,
        "此服务器还没有可调度的 Agent"
    ));
    assert!(window.find(Role::Button, "重新加载环境").is_some());
    assert!(window.find(Role::Button, "添加 Agent").is_some());
    window.click(Role::Button, "重新加载环境");
    assert!(matches!(actions.try_recv(), Ok(Action::Rescan)));
    assert!(actions.try_recv().is_err());

    // Local addable empty state offers Add Agent directly.
    window.click(Role::Button, "添加 Agent");
    window.frame();
    assert!(window.find(Role::Dialog, "添加本机 Agent").is_some());
}

#[test]
fn harness_metadata_and_pi_notice_only_apply_to_discovered_agents() {
    let (mut app, _actions) = harness_page_app();
    let mut manual = harness_agent_fixture("pi", "pi-rpc");
    manual.discovered = false;
    manual.provider = "Custom".into();
    manual.model = "custom-model".into();
    // Old snapshot: discovered flag from cache, but no matching catalog Harness.
    let stale = harness_agent_fixture("stale-agent", "acp");
    app.view.agents = vec!["pi".into(), "stale-agent".into()];
    app.view.agent_details = vec![manual, stale];
    app.view.harnesses = vec![harness_installed(
        "pi",
        "Pi（RPC）",
        "pi-rpc",
        "Pi",
        "9.9.9",
        "/opt/pi",
        PI_HINT,
    )];
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    // Manual profile keeps its own name rather than borrowing the catalog label.
    assert!(window.find(Role::Button, "pi").is_some());
    assert!(window.find(Role::Button, "stale-agent").is_some());

    window.click(Role::Button, "pi");
    window.frame();
    assert!(has_label(&window, "Custom / custom-model"));
    assert!(
        !has_label(&window, "9.9.9"),
        "manual Profile must not borrow Harness version"
    );
    assert!(
        !has_label(&window, "/opt/pi"),
        "manual Profile must not borrow Harness path"
    );
    assert!(window.find(Role::Button, "复制路径").is_none());
    window.click(Role::Button, "返回");
    window.frame();

    window.click(Role::Button, "stale-agent");
    window.frame();
    assert!(!has_label(&window, "9.9.9"));
    assert!(!has_label(&window, "/opt/pi"));
    window.click(Role::Button, "返回");
    window.frame();

    window.click(Role::Tab, "Harness");
    window.frame();
    assert!(
        has_label_containing(&window, "9.9.9 · 你自己装的"),
        "manual profile is not counted as an associated instance of the Harness"
    );
    window.click(Role::Button, "Pi");
    window.frame();
    assert!(has_label(
        &window,
        "暂无关联的已注册智能体实例。手工 Profile 不会自动关联到此程序。"
    ));
}

#[test]
fn harness_associated_agents_jump_to_instance_detail_and_back() {
    let (mut app, _actions) = harness_page_app();
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    app.view.harnesses = vec![harness_installed(
        "codex-cli",
        "Codex CLI",
        "codex",
        "OpenAI",
        "1.2.3",
        "/opt/aster/bin/codex",
        "安装 Codex CLI",
    )];
    app.fleet.view = FleetView::Harness;
    app.fleet.query = "codex".into();
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    window.click(Role::Button, "Codex");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("codex".into()))
    );
    window.click(Role::Button, "Codex");
    window.frame();
    assert_eq!(window.app.fleet.view, FleetView::Agents);
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Agent("codex-cli".into()))
    );
    assert!(has_label(&window, "1.2.3"));
    window.click(Role::Button, "查看 Harness：Codex");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("codex".into()))
    );
    assert_eq!(window.app.fleet.back_len(), 2);
    window.click(Role::Button, "返回");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Agent("codex-cli".into()))
    );
    assert_eq!(window.app.fleet.back_len(), 1);
    window.click(Role::Button, "返回");
    window.frame();
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("codex".into()))
    );
    assert_eq!(window.app.fleet.query, "codex");
}

fn drain_actions(actions: &mut mpsc::Receiver<Action>) -> Vec<Action> {
    let mut out = Vec::new();
    while let Ok(action) = actions.try_recv() {
        out.push(action);
    }
    out
}

#[test]
fn harness_settings_tabs_defaults_and_chrome_refresh_are_single_and_semantic() {
    // Settings "设置对象" has separate 智能体 and Harness entries next to 模型服务商.
    let (mut app, _old_rx) = harness_page_app();
    app.page = Page::Overview;
    let (tx, mut actions) = mpsc::channel(32);
    app.actions = tx;
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    window.shortcut(Shortcut::command(','));
    window.frame();
    assert!(window.find(Role::Link, "智能体").is_some());
    assert!(window.find(Role::Link, "Harness").is_some());
    assert!(window.find(Role::Link, "模型服务商").is_some());

    window.click(Role::Link, "智能体");
    window.frame();
    assert!(window.app.settings_open);
    assert_eq!(window.app.page, Page::Overview);
    assert_eq!(window.app.settings_scope.fleet.view, FleetView::Agents);
    assert_eq!(
        drain_actions(&mut actions)
            .iter()
            .filter(|a| matches!(a, Action::Refresh))
            .count(),
        1
    );

    window.click(Role::Link, "Harness");
    window.frame();
    assert_eq!(window.app.page, Page::Overview);
    assert_eq!(window.app.settings_scope.fleet.view, FleetView::Harness);
    assert_eq!(
        drain_actions(&mut actions)
            .iter()
            .filter(|a| matches!(a, Action::Refresh))
            .count(),
        1
    );

    window.click(Role::Button, "关闭设置");
    window.frame();
    assert_eq!(window.app.page, Page::Overview);
    assert_eq!(window.app.fleet.view, FleetView::Agents);

    // Original open(Page::Agents) entry resets to compatible default Agents view.
    window.app.fleet.query = "stale query".into();
    window.app.fleet.detail = Some(FleetDetail::Harness("pi".into()));
    window.app.open(Page::Agents);
    assert_eq!(window.app.fleet.view, FleetView::Agents);
    assert!(window.app.fleet.detail.is_none());
    assert!(window.app.fleet.query.is_empty());
    drain_actions(&mut actions);
    window.frame();

    // Ctrl+F stays on Page::Agents and focuses the uninstalled Harness search.
    window.shortcut(Shortcut::command('f'));
    window.frame();
    assert_eq!(window.app.page, Page::Agents);
    assert_eq!(window.app.fleet.view, FleetView::Harness);
    assert!(window.app.fleet.detail.is_none());
    assert_eq!(
        window.focused().map(|node| node.id),
        Some(window.only(Role::TextInput).id)
    );
    assert!(drain_actions(&mut actions).is_empty());

    // Tools menu offers semantic 智能体 and Harness entries.
    window.click(Role::Button, "工具");
    assert!(window.find(Role::MenuItem, "智能体").is_some());
    window.click(Role::MenuItem, "智能体");
    window.frame();
    assert_eq!(window.app.fleet.view, FleetView::Agents);
    drain_actions(&mut actions);
    window.click(Role::Button, "工具");
    window.click(Role::MenuItem, "Harness");
    window.frame();
    assert_eq!(window.app.fleet.view, FleetView::Harness);
    drain_actions(&mut actions);

    // Top-bar chrome refresh dispatches one Refresh without resetting view or detail.
    window.click(Role::Button, "刷新");
    window.frame();
    assert_eq!(
        drain_actions(&mut actions)
            .iter()
            .filter(|a| matches!(a, Action::Refresh))
            .count(),
        1,
        "chrome refresh on Harness list sends exactly one Refresh"
    );
    assert_eq!(window.app.fleet.view, FleetView::Harness);

    window.app.open_harness_detail("pi");
    window.frame();
    drain_actions(&mut actions);
    window.click(Role::Button, "刷新");
    window.frame();
    assert_eq!(
        drain_actions(&mut actions)
            .iter()
            .filter(|a| matches!(a, Action::Refresh))
            .count(),
        1,
        "chrome refresh on Page::Agents sends exactly one Refresh"
    );
    assert_eq!(window.app.page, Page::Agents);
    assert_eq!(
        window.app.fleet.detail,
        Some(FleetDetail::Harness("pi".into()))
    );
}

#[test]
fn settings_provider_jump_without_access_keeps_modal_open() {
    let (mut app, _actions) = harness_page_app();
    app.view.role = aster_protocol::Role::Viewer;
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.shortcut(Shortcut::command(','));
    window.frame();
    window.click(Role::Link, "模型服务商");
    window.frame();
    assert!(window.app.settings_open);
    assert_eq!(window.app.page, Page::Overview);
    assert!(window.find(Role::Dialog, "添加模型服务商").is_none());
    assert!(window.find(Role::Dialog, "添加本机 Agent").is_none());
}

#[test]
fn harness_page_keeps_cards_inside_narrow_dark_window() {
    let (mut app, _actions) = harness_page_app();
    app.dark = true;
    app.view.agents = vec!["codex-cli".into()];
    app.view.agent_details = vec![harness_agent_fixture("codex-cli", "codex")];
    app.view.harnesses = vec![
        harness_installed(
            "claude",
            "Claude Code ACP",
            "acp",
            "",
            "2.0.1",
            "/usr/local/bin/claude-code-acp",
            "安装 claude-code-acp 并确保其在 PATH 中",
        ),
        harness_installed(
            "codex-cli",
            "Codex CLI",
            "codex",
            "OpenAI",
            "1.2.3",
            "/opt/aster/bin/codex",
            "安装 Codex CLI 并确保其在 PATH 中",
        ),
        harness_missing(
            "gemini",
            "Gemini ACP",
            "acp",
            "",
            "安装 Gemini CLI 并确保其在 PATH 中",
        ),
        harness_missing("pi", "Pi（RPC）", "pi-rpc", "Pi", PI_HINT),
    ];
    let mut window = Harness::with(
        Setup::new()
            .size(560, 700)
            .theme(crate::design::theme(true)),
        app,
    );
    let assert_horizontal_bounds = |window: &Harness<Desktop>| {
        for button in window.all(Role::Button) {
            let rect = button.rect();
            assert!(rect.w > 0.0 && rect.h > 0.0, "button collapsed");
            assert!(
                rect.x >= -0.5 && rect.x + rect.w <= 561.0,
                "button {:?} outside narrow dark window: {rect:?}",
                button.name()
            );
        }
        for label in window.all(Role::Label) {
            let rect = label.rect();
            assert!(
                rect.x >= -0.5 && rect.x + rect.w <= 561.0,
                "label {:?} outside narrow dark window: {rect:?}",
                label.name()
            );
        }
        for input in window.all(Role::TextInput) {
            let rect = input.rect();
            assert!(
                rect.x >= -0.5 && rect.x + rect.w <= 561.0,
                "search input outside narrow dark window: {rect:?}"
            );
        }
    };
    window.frame();
    assert_horizontal_bounds(&window);
    assert!(window.get(Role::Button, "Codex").rect().h >= 54.0);
    assert!(
        window
            .find(Role::Button, "要用别的程序，到 Harness 里查看")
            .is_some()
    );

    window.click(Role::Tab, "Harness");
    window.frame();
    assert_horizontal_bounds(&window);
    assert!(has_label(&window, "Pi"));
    assert!(window.only(Role::TextInput).rect().y < 700.0);

    // Keyboard-open an uninstalled card at narrow width and verify detail bounds.
    let card = window.get(Role::Button, "Pi");
    focus_by_tab(&mut window, &card);
    window.key(cpui::Key::Enter);
    window.frame();
    assert_horizontal_bounds(&window);
    assert!(window.get(Role::Button, "返回").rect().y < 700.0);
    assert!(!has_label(&window, "JSON/RPC 待接入"));
}

async fn provider_edit_app(
    profile: crate::providers::Profile,
    secret: &str,
    protocol: &str,
) -> (
    tempfile::TempDir,
    crate::managed::ManagedHost,
    Desktop,
    mpsc::Receiver<Action>,
) {
    let temp = tempfile::tempdir().unwrap();
    let host_root = temp.path().join("host");
    crate::managed::create_private_directory(&host_root).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let database =
        toml::Value::String(host_root.join("aster.sqlite3").to_str().unwrap().to_owned())
            .to_string();
    std::fs::write(
        host_root.join("host.toml"),
        format!("listen = \"127.0.0.1:{port}\"\ndatabase = {database}\nparallel = 2\n"),
    )
    .unwrap();
    let managed =
        crate::managed::ManagedHost::start_in(host_root, temp.path().to_path_buf()).unwrap();
    let name = profile.name.clone();
    let model = profile.models.first().cloned().unwrap_or_default();
    managed
        .profiles
        .install(profile, secret.to_owned())
        .await
        .unwrap();
    let url = managed.address().to_owned();
    let mut app = Desktop::new(managed.host().unwrap(), url.clone());
    app.host = None;
    let (sender, actions) = mpsc::channel(16);
    app.actions = sender;
    app.view.role = aster_protocol::Role::Admin;
    app.page = Page::Agents;
    app.managed_address = Some(url);
    app.local_agents = Some(managed.profiles.clone());
    app.view.agents = vec![name.clone()];
    app.view.agent_details = vec![AgentInfo {
        name: name.clone(),
        protocol: protocol.into(),
        discovered: false,
        runtime: Some(aster_protocol::AgentState {
            revision: 1,
            enabled: true,
            concurrency: None,
            workers: 4,
            sessions: 0,
            queued: 0,
            active: Vec::new(),
            cancelling: 0,
            approvals: 0,
        }),
        model,
        provider: name,
    }];
    (temp, managed, app, actions)
}

fn input_center(window: &Harness<Desktop>, value: &str) -> (f32, f32) {
    window
        .all(Role::TextInput)
        .into_iter()
        .find(|element| element.node.value() == Some(value))
        .unwrap_or_else(|| panic!("missing input with value {value:?}"))
        .center()
}

fn replace_input(window: &mut Harness<Desktop>, old: &str, new: &str) {
    let center = input_center(window, old);
    window.click_at(center);
    window.shortcut(Shortcut::command('a'));
    window.type_text(new);
    window.frame();
}

fn any_value_contains(window: &Harness<Desktop>, needle: &str) -> bool {
    window
        .all(Role::Label)
        .iter()
        .any(|element| element.name().is_some_and(|name| name.contains(needle)))
        || window.all(Role::TextInput).iter().any(|element| {
            element
                .node
                .value()
                .is_some_and(|value| value.contains(needle))
        })
        || window.all(Role::MultilineTextInput).iter().any(|element| {
            element
                .node
                .value()
                .is_some_and(|value| value.contains(needle))
        })
        || window.all(Role::PasswordInput).iter().any(|element| {
            element
                .node
                .value()
                .is_some_and(|value| value.contains(needle))
        })
}

#[tokio::test]
async fn settings_provider_editor_closes_back_to_the_provider_list() {
    let profile = crate::providers::Profile {
        name: "LocalModel".into(),
        kind: crate::providers::Kind::Chat,
        base_url: "http://127.0.0.1:11434/v1".into(),
        models: vec!["small".into()],
        efforts: vec![],
        stream: true,
        keyed: false,
        program: Default::default(),
        args: vec![],
    };
    let (_temp, _managed, mut app, _actions) = provider_edit_app(profile, "", "openai-chat").await;
    app.page = Page::Overview;
    app.open(Page::Settings);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    window.click(Role::Link, "模型服务商");
    window.frame();
    for (button, title) in [
        ("编辑", "编辑模型服务商"),
        ("添加模型服务商", "添加模型服务商"),
    ] {
        window.click(Role::Button, button);
        window.frame();
        assert!(window.find(Role::Dialog, title).is_some());
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.find(Role::Dialog, title).is_none());
        assert!(window.find(Role::Dialog, "设置").is_some());
        assert!(has_label(&window, "LocalModel"));
        assert_eq!(window.app.page, Page::Overview);
    }
}

#[tokio::test]
async fn provider_edit_prefills_readonly_fields_secret_prompt_and_retains_errors() {
    let profile = crate::providers::Profile {
        name: "LocalModel".into(),
        kind: crate::providers::Kind::Chat,
        base_url: "http://127.0.0.1:11434/v1".into(),
        models: vec!["small".into(), "large".into()],
        efforts: vec!["low".into(), "high".into()],
        stream: true,
        keyed: true,
        program: Default::default(),
        args: vec![],
    };
    let (_temp, _managed, mut app, _actions) =
        provider_edit_app(profile, "fixture-secret", "openai-chat").await;
    app.view.role = aster_protocol::Role::Viewer;
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    window.click(Role::Button, "LocalModel");
    window.frame();
    assert!(window.find(Role::Button, "编辑").is_none());
    window.app.view.role = aster_protocol::Role::Admin;
    window.frame();
    assert!(window.find(Role::Button, "编辑").is_some());
    window.app.offline = true;
    window.frame();
    assert!(window.find(Role::Button, "编辑").is_none());
    window.app.offline = false;
    window.frame();
    window.click(Role::Button, "编辑");
    window.frame();
    assert!(window.find(Role::Dialog, "编辑模型服务商").is_some());
    assert!(has_label(&window, "显示名称"));
    assert!(has_label(&window, "LocalModel"));
    assert!(has_label(&window, "类型"));
    assert!(has_label(&window, "模型服务"));
    assert!(has_label(&window, "名称和类型不可修改。"));
    assert!(has_label(&window, "API 密钥 · 已保存，不会显示"));
    assert!(has_label_containing(&window, "留空默认保留现有密钥"));
    for name in ["保留密钥", "替换密钥", "清除密钥"] {
        assert!(window.find(Role::Tab, name).is_some(), "{name}");
    }
    assert!(window.find(Role::Button, "保存修改").is_some());
    assert!(window.find(Role::Button, "移除此模型服务商…").is_some());
    assert!(window.find(Role::Button, "添加模型服务商").is_none());
    assert!(
        window
            .all(Role::TextInput)
            .iter()
            .all(|element| element.node.value() != Some("LocalModel"))
    );
    assert!(!any_value_contains(&window, "fixture-secret"));
    assert!(input_center(&window, "http://127.0.0.1:11434/v1").0 > 0.);
    assert!(input_center(&window, "small, large").0 > 0.);

    window.click(Role::Button, "更多设置");
    window.frame();
    assert!(input_center(&window, "low, high").0 > 0.);
    assert_eq!(
        window.get(Role::CheckBox, "使用非流式响应").node.toggled(),
        Some(cpui::accesskit::Toggled::False)
    );

    replace_input(
        &mut window,
        "http://127.0.0.1:11434/v1",
        "http://127.0.0.1:11435/v1",
    );
    assert!(has_label_containing(&window, "旧密钥不会发送到新地址"));
    window.click(Role::Button, "读取模型");
    window.frame();
    assert!(has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));
    assert!(!window.app.provider_form.is_pending());
    assert!(!any_value_contains(&window, "fixture-secret"));

    window.click(Role::Tab, "替换密钥");
    window.frame();
    assert!(!has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));
    window.click(Role::Tab, "保留密钥");
    window.frame();
    window.click(Role::Button, "读取模型");
    window.frame();
    assert!(has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));
    replace_input(
        &mut window,
        "http://127.0.0.1:11435/v1",
        "http://127.0.0.1:11434/v1",
    );
    assert!(!has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));

    replace_input(
        &mut window,
        "http://127.0.0.1:11434/v1",
        "http://127.0.0.1:11435/v1",
    );
    window.click(Role::Button, "保存修改");
    let mut retained = false;
    for _ in 0..300 {
        window.frame();
        if has_label_containing(&window, "显式清除旧密钥") && !window.app.provider_form.is_pending()
        {
            retained = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(retained, "edit error should be shown in the form");
    assert!(window.find(Role::Dialog, "编辑模型服务商").is_some());
    assert!(input_center(&window, "http://127.0.0.1:11435/v1").0 > 0.);
    assert!(input_center(&window, "small, large").0 > 0.);
    assert!(!any_value_contains(&window, "fixture-secret"));

    replace_input(
        &mut window,
        "http://127.0.0.1:11435/v1",
        "http://127.0.0.1:11434/v1",
    );
    assert!(!has_label_containing(&window, "显式清除旧密钥"));
    assert!(window.find(Role::Dialog, "编辑模型服务商").is_some());

    assert_eq!(window.all(Role::PasswordInput).len(), 0);
    window.click(Role::Tab, "替换密钥");
    window.frame();
    assert!(has_label(&window, "新 API 密钥"));
    let secret_input = window.only(Role::PasswordInput);
    assert!(
        secret_input
            .node
            .value()
            .is_none_or(|value| value.is_empty())
    );
    assert!(!any_value_contains(&window, "fixture-secret"));
    replace_input(
        &mut window,
        "http://127.0.0.1:11434/v1",
        "http://127.0.0.1:11435/v1",
    );
    window.click(Role::Button, "读取模型");
    window.frame();
    assert!(has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));
    let secret_center = window.only(Role::PasswordInput).center();
    window.click_at(secret_center);
    window.type_text("replacement-fixture-key");
    window.frame();
    assert!(!has_label_containing(
        &window,
        "请先输入新密钥或选择清除密钥后再读取模型"
    ));
    window.click(Role::Tab, "清除密钥");
    window.frame();
    assert!(has_label_containing(&window, "保存后将删除已保存的密钥"));
    assert_eq!(window.all(Role::PasswordInput).len(), 0);
    assert_eq!(window.all(Role::TextInput).len(), 3);

    window.resize(560, 700);
    window.frame();
    for name in ["取消", "保存修改"] {
        let rect = window.get(Role::Button, name).rect();
        assert!(rect.w > 0.0 && rect.h > 0.0, "{name} collapsed");
        assert!(
            rect.x >= -0.5 && rect.x + rect.w <= 561.0,
            "{name} outside compact dialog: {rect:?}"
        );
    }

    window.app.offline = true;
    window.frame();
    assert!(window.find(Role::Dialog, "编辑模型服务商").is_none());
}

#[tokio::test]
async fn provider_edit_prefills_program_and_args() {
    let program = std::env::current_exe().unwrap();
    let profile = crate::providers::Profile {
        name: "本机文本".into(),
        kind: crate::providers::Kind::Text,
        base_url: String::new(),
        models: vec![],
        efforts: vec![],
        stream: true,
        keyed: false,
        program: program.clone(),
        args: vec!["one".into(), "two".into()],
    };
    let (_temp, _managed, app, _actions) = provider_edit_app(profile, "", "text").await;
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    window.click(Role::Button, "本机文本");
    window.frame();
    window.click(Role::Button, "编辑");
    window.frame();
    assert!(window.find(Role::Dialog, "编辑本机 Agent").is_some());
    assert!(has_label(&window, "本机文本"));
    assert!(has_label(&window, "文本 CLI"));
    assert!(!has_label(&window, "API 密钥 · 已保存，不会显示"));
    assert!(input_center(&window, &program.display().to_string()).0 > 0.);
    assert_eq!(
        window.only(Role::MultilineTextInput).node.value(),
        Some("one\ntwo")
    );
    assert_eq!(
        window
            .get(Role::CheckBox, "我信任此程序，并允许它处理会话请求")
            .node
            .toggled(),
        Some(cpui::accesskit::Toggled::True)
    );
}

fn seed_model_caches(app: &mut Desktop, agent: &str) {
    app.composer.discovered(
        agent.to_owned(),
        crate::composer::Discovery::Models(Some(aster_protocol::TurnChoices {
            agent: agent.to_owned(),
            provider: agent.to_owned(),
            protocol: "openai-chat".into(),
            models: vec![aster_protocol::TurnModel {
                model: "old-model".into(),
                display_name: "old-model".into(),
                is_default: true,
                default_reasoning_effort: None,
                reasoning_efforts: vec!["low".into()],
            }],
        })),
    );
    app.composer.discovered(
        agent.to_owned(),
        crate::composer::Discovery::Limits(vec![aster_protocol::RateLimitWindow {
            window_duration_mins: Some(60),
            used_percent: 10,
            resets_at: None,
        }]),
    );
    app.composer
        .choose_for_test(crate::composer::NEW_SESSION, agent, "old-model");
    assert_eq!(app.composer.cache_state_for_test(agent), (true, true, true));
}

#[tokio::test]
async fn provider_edit_success_refreshes_caches_in_main_and_companions() {
    let profile = crate::providers::Profile {
        name: "LocalModel".into(),
        kind: crate::providers::Kind::Chat,
        base_url: "http://127.0.0.1:11434/v1".into(),
        models: vec!["old-model".into()],
        efforts: vec!["low".into()],
        stream: true,
        keyed: true,
        program: Default::default(),
        args: vec![],
    };
    let (_temp, managed, mut app, mut actions) =
        provider_edit_app(profile, "fixture-secret", "openai-chat").await;
    let url = "http://127.0.0.1:8787";
    let mut companion = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    companion.host = None;
    companion.view.role = aster_protocol::Role::Admin;
    let (sender, mut companion_actions) = mpsc::channel(12);
    companion.actions = sender;
    seed_model_caches(&mut app, "LocalModel");
    seed_model_caches(&mut companion, "LocalModel");
    app.companions.push(companion);
    let mut window = Harness::with(Setup::new().size(1380, 1000), app);
    window.frame();
    while actions.try_recv().is_ok() {}
    while companion_actions.try_recv().is_ok() {}
    window.click(Role::Button, "LocalModel");
    window.frame();
    window.click(Role::Button, "编辑");
    window.frame();
    replace_input(&mut window, "old-model", "new-model");
    window.click(Role::Button, "保存修改");
    let mut saved = false;
    for _ in 0..300 {
        window.frame();
        if window.app.notice.contains("已保存模型服务商配置") {
            saved = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(saved, "save notice: {}", window.app.notice);
    assert!(window.find(Role::Dialog, "编辑模型服务商").is_none());
    assert!(window.app.notice.contains("新提交的任务使用新配置"));
    assert!(window.app.notice.contains("正在运行的进程不会重启"));
    assert_eq!(
        window.app.composer.cache_state_for_test("LocalModel"),
        (false, false, false)
    );
    assert_eq!(
        window.app.companions[0]
            .composer
            .cache_state_for_test("LocalModel"),
        (false, false, false)
    );
    assert_eq!(
        window
            .app
            .composer
            .selected_options(crate::composer::NEW_SESSION),
        Default::default()
    );
    assert_eq!(
        managed.profiles.profile("LocalModel").unwrap().models,
        ["new-model"]
    );
    let (mut main_models, mut main_limits, mut refreshed) = (false, false, false);
    while let Ok(action) = actions.try_recv() {
        match action {
            Action::Discover { agent, limits } if agent == "LocalModel" => {
                if limits {
                    main_limits = true;
                } else {
                    main_models = true;
                }
            }
            Action::Refresh => refreshed = true,
            _ => {}
        }
    }
    assert!(main_models && main_limits && refreshed);
    let (mut companion_models, mut companion_limits) = (false, false);
    while let Ok(action) = companion_actions.try_recv() {
        if let Action::Discover { agent, limits } = action
            && agent == "LocalModel"
        {
            if limits {
                companion_limits = true;
            } else {
                companion_models = true;
            }
        }
    }
    assert!(companion_models && companion_limits);
}

fn agent_select(window: &Harness<Desktop>) -> cpui_test::Element {
    window
        .all(Role::ComboBox)
        .into_iter()
        .max_by(|a, b| a.center().1.total_cmp(&b.center().1))
        .expect("agent select")
}

fn side_rebind_pane(child: &str, agent: &str) -> (Desktop, mpsc::Receiver<Action>) {
    let (mut app, actions) = side_pane(child);
    app.view.side_agent_switch = true;
    app.view.agents = vec!["cli".into(), "other".into()];
    app.view.cards[0].session.agent = agent.into();
    app.view.cards[0].idle = true;
    app.view.cards[0].state = "completed".into();
    (app, actions)
}

#[test]
fn side_agent_rebind_keeps_draft_and_models_across_failure_and_success() {
    let (mut app, mut actions) = side_rebind_pane("side-child", "cli");
    app.shelf
        .drafts
        .insert("side-child".into(), "keep side draft".into());
    app.composer
        .choose_for_test("side-child", "cli", "old-model");
    let (tx, rx) = mpsc::channel(8);
    app.updates = rx;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    assert!(window.find(Role::Button, "切回 cli").is_none());
    window.click_at(agent_select(&window).center());
    window.click(Role::ListBoxOption, "other");
    window.frame();
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("agent selection must use the independent inspect channel");
    };
    assert_eq!(request.parent, "main");
    assert!(matches!(
        &request.call,
        Call::SetSideAgent { session, agent, expected_agent }
            if session == "side-child" && agent == "other" && expected_agent == "cli"
    ));
    let request_id = request.id;
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("keep side draft")
    );
    tx.try_send(Update::Inspect(Box::new(inspector::error_response(
        "main",
        request_id,
        "still busy",
    ))))
    .unwrap();
    window.frame();
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("keep side draft")
    );
    assert_eq!(
        window
            .app
            .composer
            .selected_options("side-child")
            .model
            .as_deref(),
        Some("old-model")
    );
    assert!(window.find(Role::Label, "still busy").is_some());

    let request_id = Uuid::new_v4();
    window.app.shelf.queue_pending(request_id);
    tx.try_send(Update::Inspect(Box::new(inspector::rebound_response(
        "main",
        request_id,
        Session {
            id: "side-child".into(),
            title: "Side child".into(),
            agent: "other".into(),
            archived: false,
            project: None,
            worktree: None,
        },
        "cli",
    ))))
    .unwrap();
    window.frame();
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("keep side draft")
    );
    assert_eq!(
        window.app.composer.selected_options("side-child"),
        Default::default()
    );
    assert!(window.app.shelf.previous_agent("side-child") == Some("cli"));
    let mut discovered = false;
    while let Ok(action) = actions.try_recv() {
        if matches!(&action, Action::Discover { agent, limits: false } if agent == "other") {
            discovered = true;
        }
    }
    assert!(discovered, "new agent model choices must be refreshed");
    window.app.view.cards[0].session.agent = "other".into();
    window.frame();
    window.click(Role::Button, "切回 cli");
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("one-click switch back must use inspect");
    };
    assert!(matches!(
        &request.call,
        Call::SetSideAgent { session, agent, expected_agent }
            if session == "side-child" && agent == "cli" && expected_agent == "other"
    ));
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("keep side draft")
    );
}

#[test]
fn side_agent_rebind_disables_busy_roles_and_offline_with_reasons() {
    let (mut app, _) = side_rebind_pane("side-child", "cli");
    app.view.cards[0].idle = false;
    app.view.cards[0].state = "running".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    assert!(agent_select(&window).node.is_disabled());
    assert!(any_value_contains(&window, "任务运行中"));
    window.app.view.cards[0].state = "completed".into();
    window.app.view.cards[0].idle = false;
    window.app.view.cards[0].queued = 2;
    window.frame();
    assert!(agent_select(&window).node.is_disabled());
    assert!(any_value_contains(&window, "有排队任务"));
    window.app.view.cards[0].queued = 0;
    window.app.view.cards[0].idle = true;
    window.app.view.role = aster_protocol::Role::Viewer;
    window.frame();
    assert!(
        window.all(Role::ComboBox).is_empty(),
        "viewer side panel closes instead of exposing agent controls"
    );
    drop(window);
    let (mut offline, _) = side_rebind_pane("side-child", "cli");
    offline.offline = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), offline);
    window.frame();
    assert!(agent_select(&window).node.is_disabled());
    assert!(any_value_contains(&window, "离线"));
}

#[test]
fn side_agent_rebind_compact_layout_and_keyboard_selection_work() {
    let (mut app, mut actions) = side_rebind_pane("side-child", "cli");
    app.shelf
        .drafts
        .insert("side-child".into(), "compact draft".into());
    let mut window = Harness::with(Setup::new().size(600, 720), app);
    window.frame();
    assert!(!agent_select(&window).node.is_disabled());
    assert!(any_value_contains(&window, "Kettu 0.2.1 Release Notes"));
    assert!(any_value_contains(&window, "不跨 Desktop 进程重启持久化"));
    // Click focuses the select; Escape closes it and the arrow keys change the choice.
    window.click_at(agent_select(&window).center());
    window.key(cpui::Key::Escape);
    window.key(cpui::Key::Down);
    window.frame();
    let Ok(Action::Inspect(request)) = actions.try_recv() else {
        panic!("keyboard selection must issue SetSideAgent");
    };
    assert!(matches!(
        &request.call,
        Call::SetSideAgent { session, agent, expected_agent }
            if session == "side-child" && agent == "other" && expected_agent == "cli"
    ));
    assert_eq!(
        window
            .app
            .shelf
            .drafts
            .get("side-child")
            .map(String::as_str),
        Some("compact draft")
    );
}

#[test]
fn side_agent_rebind_refreshes_companion_models_from_snapshot() {
    let (mut main, _) = chat_pane("main");
    main.view.agents = vec!["cli".into(), "other".into()];
    let (mut companion, mut companion_actions) = chat_pane("main");
    companion.view.agents = vec!["cli".into(), "other".into()];
    companion.view.cards = vec![side_child_card("side-child")];
    companion.view.cards[0].session.agent = "cli".into();
    companion
        .composer
        .choose_for_test("side-child", "cli", "old-model");
    companion.view.role = aster_protocol::Role::Admin;
    companion.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into(), "other".into()],
        active: Some(Session {
            id: "main".into(),
            title: "main".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        }),
        cards: vec![{
            let mut card = side_child_card("side-child");
            card.session.agent = "other".into();
            card
        }],
        ..View::default()
    });
    assert_eq!(
        companion.composer.selected_options("side-child"),
        Default::default()
    );
    let mut discovered = false;
    while let Ok(action) = companion_actions.try_recv() {
        if matches!(&action, Action::Discover { agent, limits: false } if agent == "other") {
            discovered = true;
        }
    }
    assert!(discovered);
}

#[test]
fn side_agent_model_discovery_retries_after_failure_without_duplicating_success() {
    use aster_protocol::{RateLimitWindow, TurnChoices, TurnModel};
    let (mut app, mut actions) = side_rebind_pane("side-child", "cli");
    let (tx, rx) = mpsc::channel(8);
    app.updates = rx;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();

    // Failed model query with no cache must allow an immediate retry.
    window.app.rebind_models("side-child", "broken");
    let mut sent_models = false;
    while let Ok(action) = actions.try_recv() {
        if matches!(&action, Action::Discover { agent, limits: false } if agent == "broken") {
            sent_models = true;
        }
    }
    assert!(sent_models);
    tx.try_send(Update::Discovery(
        "broken".into(),
        composer::Discovery::Models(None),
    ))
    .unwrap();
    window.frame();
    window.app.rebind_models("side-child", "broken");
    let mut retried_models = false;
    while let Ok(action) = actions.try_recv() {
        if matches!(&action, Action::Discover { agent, limits: false } if agent == "broken") {
            retried_models = true;
        }
    }
    assert!(
        retried_models,
        "failed model discovery must not wait 5 minutes"
    );

    // Failed limits query likewise clears its timestamp.
    tx.try_send(Update::Discovery(
        "broken".into(),
        composer::Discovery::LimitsUnavailable,
    ))
    .unwrap();
    window.frame();
    window.app.rebind_models("side-child", "broken");
    let mut retried_limits = false;
    while let Ok(action) = actions.try_recv() {
        if matches!(&action, Action::Discover { agent, limits: true } if agent == "broken") {
            retried_limits = true;
        }
    }
    assert!(retried_limits);

    // A successful discovery from the Inspect reply followed by the matching
    // snapshot update must not issue a duplicate Discover pair.
    let mut app2 = side_rebind_pane("side-child", "cli").0;
    let (tx2, rx2) = mpsc::channel(8);
    app2.updates = rx2;
    let mut window2 = Harness::with(Setup::new().size(1240, 820), app2);
    window2.frame();
    let (sender, mut actions2) = mpsc::channel(16);
    window2.app.actions = sender;
    window2.app.rebind_models("side-child", "other");
    while actions2.try_recv().is_ok() {}
    tx2.try_send(Update::Discovery(
        "other".into(),
        composer::Discovery::Models(Some(TurnChoices {
            agent: "other".into(),
            provider: "fixture".into(),
            protocol: "text".into(),
            models: vec![TurnModel {
                model: "other-model".into(),
                display_name: "Other".into(),
                is_default: true,
                default_reasoning_effort: None,
                reasoning_efforts: vec![],
            }],
        })),
    ))
    .unwrap();
    tx2.try_send(Update::Discovery(
        "other".into(),
        composer::Discovery::Limits(vec![RateLimitWindow {
            window_duration_mins: Some(60),
            used_percent: 10,
            resets_at: None,
        }]),
    ))
    .unwrap();
    window2.frame();
    let mut card = side_child_card("side-child");
    card.session.agent = "other".into();
    window2.app.pick(View {
        role: aster_protocol::Role::Admin,
        agents: vec!["cli".into(), "other".into()],
        active: Some(Session {
            id: "main".into(),
            title: "main".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        }),
        cards: vec![card],
        ..View::default()
    });
    let mut duplicate = false;
    while let Ok(action) = actions2.try_recv() {
        if matches!(&action, Action::Discover { agent, .. } if agent == "other") {
            duplicate = true;
        }
    }
    assert!(!duplicate, "success + snapshot must reuse the fresh cache");
}

#[test]
fn overview_header_buttons_clear_window_caption_controls_and_do_not_overlap() {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.page = Page::Overview;
    app.view.role = aster_protocol::Role::Admin;
    app.view.version = "test".into();
    app.view.agents = vec!["cli".into()];
    let (tx, _rx) = mpsc::channel(8);
    app.actions = tx;
    let mut window = Harness::with(Setup::new().size(1400, 820), app);
    // Real Windows integrated title bar: 3 buttons x 46px = 138px on the right.
    window
        .ctx
        .set_title_bar_insets(cpui::TitleBarInsets::new(0.0, 138.0, 32.0));
    window.frame();

    let names = ["归档空闲会话", "已归档", "新建会话", "选择", "工具"];
    let mut rects = Vec::new();
    for name in names {
        let el = window
            .find(Role::Button, name)
            .unwrap_or_else(|| panic!("header button {name} missing"));
        rects.push((name, el.rect()));
    }
    let safe_right = 1400.0 - 138.0;
    for (name, r) in &rects {
        assert!(
            r.right() <= safe_right + 0.5,
            "{name} button overlaps window caption controls: right={} > {safe_right}",
            r.right()
        );
        assert!(r.w > 0.0, "{name} button has zero width: {r:?}");
    }
    for pair in rects.windows(2) {
        let (left_name, a) = pair[0];
        let (right_name, b) = pair[1];
        assert!(
            a.right() <= b.x + 0.5,
            "{left_name} overlaps {right_name}: {:?} vs {:?}",
            a,
            b
        );
    }
}
