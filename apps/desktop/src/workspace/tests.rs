use super::*;

#[test]
fn previews_markdown_csv_and_search_line_targets() {
    assert!(matches!(
        Preview::from_path_bytes("README.md", b"# Title\n\n**strong**".to_vec()).unwrap(),
        Preview::Markdown(_)
    ));
    let Preview::Table { rows, .. } =
        Preview::from_path_bytes("data.csv", b"name,detail\nA,\"one,two\"\n".to_vec()).unwrap()
    else {
        panic!("CSV should use a table preview")
    };
    assert_eq!(rows, vec![vec!["name", "detail"], vec!["A", "one,two"]]);
    let file = OpenFile::read("source.rs", "first\nsecond\nthird".into(), Some(2));
    assert_eq!(file.line, Some(2));
    assert!(file.show_source && file.reveal);
    assert_eq!(
        file.source.as_deref().unwrap().lines().nth(1),
        Some("second")
    );
}

#[test]
fn extension_dispatch_keeps_text_and_office_previews_on_the_correct_path() {
    assert!(matches!(
        Preview::from_path_bytes("note.md", b"# heading".to_vec()).unwrap(),
        Preview::Markdown(_)
    ));
    assert!(matches!(
        Preview::from_path_bytes("table.csv", b"a,b\n1,2".to_vec()).unwrap(),
        Preview::Table { .. }
    ));
    for (kind, extension, marker) in [
        (aster_artifact::OfficeFormat::Docx, "docx", "paragraph"),
        (aster_artifact::OfficeFormat::Xlsx, "xlsx", "cell"),
        (aster_artifact::OfficeFormat::Pptx, "pptx", "slide"),
    ] {
        let bytes = aster_artifact::office_export(kind, "Title", marker).unwrap();
        let Preview::Text(text) =
            Preview::from_path_bytes(&format!("report.{extension}"), bytes).unwrap()
        else {
            panic!("Office format should create an inert text preview")
        };
        assert!(text.contains(marker));
    }
    for path in ["report.pdf", "report.docx", "report.xlsx", "report.pptx"] {
        assert!(matches!(preview_action(path.into()), Op::Download { .. }));
    }
}

#[test]
fn git_history_pages_and_file_diffs_keep_validated_server_ids() {
    let access = Capabilities {
        git: true,
        ..Default::default()
    };
    let mut panel = Panel {
        tab: Tab::Git,
        git_view: GitView::History,
        ..Default::default()
    };
    let json = r#"{"commits":[{"id":"0123456789abcdef0123456789abcdef01234567","date":"2026-01-01","author":"Ada","subject":"Add preview"}],"next":"fedcba9876543210fedcba9876543210fedcba98"}"#;
    panel.receive_git(Ok(json.into()));
    assert_eq!(panel.history_page.as_ref().unwrap().commits.len(), 1);
    assert_eq!(
        panel.history_page.as_ref().unwrap().commits[0].author,
        "Ada"
    );
    panel.history_before = panel.history_page.as_ref().unwrap().next.clone();
    let query = panel.git_query("session", access).unwrap();
    assert!(matches!(
        query.call(None),
        Call::Workspace {
            action: Op::GitHistoryPage { before: Some(_) },
            ..
        }
    ));
    let commit = "0123456789abcdef0123456789abcdef01234567";
    panel.receive(
        Op::GitCommitDetail {
            commit: commit.into(),
        },
        Reply::Text(
            serde_json::json!({"id":commit,"text":"author detail","files":["src/main.rs"]})
                .to_string(),
        ),
    );
    assert_eq!(
        panel.commit_detail.as_ref().unwrap().files,
        vec!["src/main.rs"]
    );
    panel.receive(
        Op::GitCommitFileDiff {
            commit: commit.into(),
            path: "src/main.rs".into(),
        },
        Reply::Text("+safe".into()),
    );
    assert_eq!(panel.commit_file_diff.as_ref().unwrap().1, "+safe");
}

#[test]
fn git_history_rejects_untrusted_ids_and_mismatched_details() {
    let mut panel = Panel {
        tab: Tab::Git,
        git_view: GitView::History,
        ..Default::default()
    };
    panel.receive_git(Ok(
        r#"{"commits":[{"id":"HEAD","date":"2026-01-01","author":"Ada","subject":"unsafe"}],"next":null}"#.into(),
    ));
    assert!(panel.history_page.is_none());
    assert!(matches!(panel.git, Some(Err(_))));

    let requested = "0123456789abcdef0123456789abcdef01234567";
    panel.receive(
        Op::GitCommitDetail {
            commit: requested.into(),
        },
        Reply::Text(
            serde_json::json!({
                "id":"fedcba9876543210fedcba9876543210fedcba98",
                "text":"unexpected commit",
                "files":["src/main.rs"]
            })
            .to_string(),
        ),
    );
    assert!(panel.commit_detail.is_none());

    panel.receive(
        Op::GitCommitDetail {
            commit: requested.into(),
        },
        Reply::Text(
            serde_json::json!({
                "id":requested,
                "text":"bad path",
                "files":["../outside"]
            })
            .to_string(),
        ),
    );
    assert!(panel.commit_detail.is_none());
}

#[cfg(unix)]
#[test]
fn github_pr_read_uses_validated_argv_and_formats_local_gh_output() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("aster-fake-gh-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let gh = root.join("gh");
    let args = root.join("gh.args");
    std::fs::write(
        &gh,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nprintf '%s' '{\"number\":7,\"title\":\"Fix the build\",\"state\":\"OPEN\",\"url\":\"https://github.com/acme/widget/pull/7\",\"body\":\"Summary text\",\"reviews\":[{\"author\":{\"login\":\"ada\"},\"state\":\"APPROVED\"}],\"statusCheckRollup\":[{\"name\":\"ci\",\"conclusion\":\"SUCCESS\"}]}'\n",
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&gh).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&gh, permissions).unwrap();
    let result = run_gh_pr(&gh, "https://github.com/acme/widget/pull/7").unwrap();
    assert_eq!(result.title, "Fix the build");
    assert_eq!(result.state, "OPEN");
    assert_eq!(result.reviews, vec!["ada · APPROVED"]);
    assert_eq!(result.checks, vec!["ci · SUCCESS"]);
    assert_eq!(result.summary, "Summary text");
    let argv = std::fs::read_to_string(args).unwrap();
    assert!(argv.lines().any(|argument| argument == "7"));
    assert!(
        argv.lines()
            .any(|argument| argument == "github.com/acme/widget")
    );
    assert!(
        argv.lines()
            .any(|argument| argument.starts_with("number,title,state"))
    );
    assert!(parse_github_pr_url("https://evil.example/acme/widget/pull/7").is_none());
    assert!(parse_github_pr_url("https://github.com/acme/widget/pull/7;touch").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn pdf_preview_rejects_invalid_input_before_platform_dispatch() {
    assert!(pdf_preview(b"not a PDF").is_err());
    let mut oversized = vec![0; 16 * 1024 * 1024 + 1];
    oversized[..5].copy_from_slice(b"%PDF-");
    assert!(pdf_preview(&oversized).is_err());
}

#[cfg(not(target_os = "linux"))]
#[test]
fn pdf_preview_explains_why_the_sandbox_is_unavailable() {
    let preview = Preview::from_path_bytes("preview.pdf", b"%PDF-1.4\n".to_vec()).unwrap();
    assert!(
        matches!(preview, Preview::Text(note) if note.contains("Linux") && note.contains("下载"))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn pdf_preview_renders_bounded_pages_when_linux_sandbox_tools_are_present() {
    if std::process::Command::new("prlimit")
        .arg("--version")
        .output()
        .is_err()
        || std::process::Command::new("pdftoppm")
            .arg("-v")
            .output()
            .is_err()
    {
        return;
    }
    let stream = "BT /F1 18 Tf 20 60 Td (Aster PDF preview) Tj ET";
    let mut pdf = String::from("%PDF-1.4\n");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [3 0 R {}] /Count 10 >>", (6..=14).map(|n| format!("{n} 0 R ")).collect::<String>()),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 120] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{}\nendstream", stream.len(), stream),
    ];
    objects.extend(std::iter::repeat_n(objects[2].clone(), 9));
    let mut offsets = vec![0usize];
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, object));
    }
    let xref = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()));
    for offset in offsets.iter().skip(1) {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len()
    ));
    let Preview::PdfPages(pages) =
        Preview::from_path_bytes("preview.pdf", pdf.into_bytes()).unwrap()
    else {
        panic!("valid PDF should be rendered by pdftoppm")
    };
    assert_eq!(pages.len(), 4);
    assert!(pages[0].1 > 0 && pages[0].2 > 0);
}

#[test]
fn git_status_parses_each_stage_and_rename_state() {
    let lines = [
        "## main".to_owned(),
        " M src/main.rs".to_owned(),
        "M  staged.rs".to_owned(),
        "AM both.rs".to_owned(),
        "?? new file.txt".to_owned(),
        "R  old.rs -> src/new.rs".to_owned(),
    ];
    assert_eq!(
        parse_git_status(&lines),
        vec![
            GitFile {
                path: "src/main.rs".into(),
                staged: false,
                unstaged: true,
            },
            GitFile {
                path: "staged.rs".into(),
                staged: true,
                unstaged: false,
            },
            GitFile {
                path: "both.rs".into(),
                staged: true,
                unstaged: true,
            },
            GitFile {
                path: "new file.txt".into(),
                staged: false,
                unstaged: true,
            },
            GitFile {
                path: "src/new.rs".into(),
                staged: true,
                unstaged: false,
            },
        ]
    );
}

#[test]
fn git_status_summary_surfaces_upstream_and_change_counts() {
    let lines = [
        "## feature/ui...origin/feature/ui [ahead 2, behind 1]".to_owned(),
        " M src/main.rs".to_owned(),
        "M  staged.rs".to_owned(),
        "AM both.rs".to_owned(),
        "?? new file.txt".to_owned(),
    ];
    assert_eq!(
        git_status_summary(&lines).as_deref(),
        Some(
            "feature/ui...origin/feature/ui [ahead 2, behind 1]  ·  4 个变更文件（2 已暂存，3 未暂存）"
        )
    );
    assert_eq!(
        git_status_summary(&["## main".to_owned()]).as_deref(),
        Some("main  ·  工作区干净")
    );
}

#[test]
fn recent_files_move_to_front_and_stay_bounded() {
    let mut panel = Panel::default();
    for index in 0..10 {
        panel.remember_file(&format!("src/file-{index}.rs"));
    }
    panel.remember_file("src/file-7.rs");
    assert_eq!(panel.recent_files.len(), 8);
    assert_eq!(
        panel.recent_files.first().map(String::as_str),
        Some("src/file-7.rs")
    );
    assert_eq!(
        panel
            .recent_files
            .iter()
            .filter(|path| *path == "src/file-7.rs")
            .count(),
        1
    );
    assert!(
        !panel
            .recent_files
            .iter()
            .any(|path| path == "src/file-0.rs")
    );
}

#[test]
fn recent_files_are_isolated_between_sessions() {
    let mut panel = Panel::default();
    panel.scope_recent_to("session-a");
    panel.remember_file("src/private.rs");
    panel.show_recent = true;
    panel.scope_recent_to("session-b");
    assert!(panel.recent_files.is_empty());
    assert!(!panel.show_recent);
    assert_eq!(panel.recent_session, "session-b");
}

#[test]
fn incoming_terminal_output_does_not_force_a_scrolled_view_to_bottom() {
    let mut panel = Panel {
        terminal: "term-1".into(),
        screen: "older output".into(),
        terminal_scroll_bottom: false,
        ..Panel::default()
    };
    panel.receive_terminal(Frame {
        id: "term-1".into(),
        size: Grid { rows: 24, cols: 80 },
        text: "older output\nnew output".into(),
        closed: false,
    });
    assert!(!panel.terminal_scroll_bottom);
    assert_eq!(panel.screen, "older output\nnew output");
}

#[test]
fn terminal_find_selection_stays_on_selected_match_as_output_scrolls() {
    let mut old_lines = vec!["filler".to_owned(); 26];
    old_lines[0] = "needle alpha".to_owned();
    old_lines[10] = "needle beta".to_owned();
    old_lines[20] = "needle gamma".to_owned();
    let mut panel = Panel {
        terminal: "term-1".into(),
        screen: old_lines.join("\n"),
        terminal_find: "needle".into(),
        terminal_find_index: 1,
        terminal_find_reveal: false,
        terminal_scroll_bottom: false,
        ..Panel::default()
    };
    // Bounded scrollback drops the oldest five rows (including "needle alpha") as new output arrives.
    let new_lines: Vec<_> = old_lines[5..]
        .iter()
        .cloned()
        .chain(std::iter::once("needle delta".to_owned()))
        .collect();
    panel.receive_terminal(Frame {
        id: "term-1".into(),
        size: Grid { rows: 24, cols: 80 },
        text: new_lines.join("\n"),
        closed: false,
    });
    let hits = terminal::matching_lines(&panel.screen, &panel.terminal_find);
    assert_eq!(hits.len(), 3);
    assert_eq!(
        panel
            .screen
            .lines()
            .nth(hits[panel.terminal_find_index])
            .unwrap(),
        "needle beta"
    );
    assert!(!panel.terminal_find_reveal);
}

#[test]
fn git_diff_sections_keep_file_boundaries() {
    let lines = [
        "diff --git a/a.rs b/a.rs".to_owned(),
        "@@ -1 +1 @@".to_owned(),
        "-a".to_owned(),
        "+b".to_owned(),
        "diff --git a/b.rs b/b.rs".to_owned(),
        "@@ -1 +1 @@".to_owned(),
    ];
    let sections = diff_sections(&lines);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].0, "a.rs");
    assert_eq!(sections[0].1.len(), 4);
    assert_eq!(sections[1].0, "b.rs");
}

#[test]
fn worktree_choice_creates_a_real_project_scoped_session_call() {
    let mut panel = Panel {
        agent: "rust".into(),
        project: Some("aster".into()),
        worktree_title: "Review checkout".into(),
        ..Default::default()
    };
    panel.receive_worktrees(vec![WorktreeOption {
        id: "f".repeat(64),
        name: "review".into(),
        branch: Some("review".into()),
    }]);
    assert!(matches!(
        panel.create_selected_worktree(),
        Some(Action::Run(Call::CreateInWorktree {
            title,
            agent,
            project: Some(project),
            worktree,
        })) if title == "Review checkout"
            && agent == "rust"
            && project == "aster"
            && worktree == "f".repeat(64)
    ));
}

#[test]
fn activate_returns_initial_load_and_close_returns_to_chat() {
    let mut panel = Panel::default();
    assert!(matches!(
        panel.activate(Tab::Files, "session-1"),
        Some(Action::Run(Call::Workspace {
            session,
            action: Op::List { path },
        })) if session == "session-1" && path == "."
    ));
    assert_eq!(panel.tab(), Tab::Files);
    panel.close(Tab::Files);
    assert_eq!(panel.tab(), Tab::Chat);
}

#[test]
fn revoked_tools_forget_cached_data_and_ignore_delayed_replies() {
    let mut panel = Panel {
        tab: Tab::Terminal,
        terminal: "pty".into(),
        screen: "old secret".into(),
        input: "unfinished".into(),
        git: Some(Ok(vec!["untracked".into()])),
        edit: Some(Edit {
            path: "notes.txt".into(),
            original: None,
            draft: "unsaved".into(),
        }),
        ..Panel::default()
    };
    let access = Capabilities {
        files: true,
        ..Default::default()
    };
    panel.restrict(access);
    assert!(
        panel.chat() && panel.screen.is_empty() && panel.input.is_empty() && panel.git.is_none()
    );
    assert_eq!(panel.edit.as_ref().unwrap().draft, "unsaved");
    assert!(!Panel::accepts(access, &Op::Terminals));
    assert!(!Panel::accepts(
        access,
        &Op::GitHistoryPage { before: None }
    ));
    assert!(!Panel::accepts(
        access,
        &Op::CreateFile {
            path: "notes.txt".into(),
            content: String::new()
        }
    ));
    assert!(Panel::accepts(
        access,
        &Op::Read {
            path: "notes.txt".into()
        }
    ));
    panel.restrict(Capabilities::default());
    assert!(panel.edit.is_none());
}

#[derive(Default)]
struct FileHarness {
    panel: Panel,
    action: Option<Op>,
    write: bool,
}

impl cpui::App for FileHarness {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.panel
            .files(ui, "session", &mut self.action, self.write);
    }
}

#[test]
fn rendered_files_toggle_source_and_save_the_exact_original() {
    use cpui_test::{Harness, Role, Setup};
    for (path, source) in [
        ("./notes.md", "# Heading\r\n\r\n**value**\r\n"),
        ("./table.csv", "key,value\r\nA,\"one,two\"\r\n"),
        ("./table.TSV", "key\tvalue\nA\t\"one\ttwo\"\n"),
    ] {
        let mut app = FileHarness::default();
        app.panel.pending_line = Some((path.into(), 2));
        app.panel
            .receive(Op::Read { path: path.into() }, Reply::Text(source.into()));
        let file = app.panel.preview.as_ref().unwrap();
        assert_eq!(file.line, Some(2));
        assert!(file.show_source);
        if path.ends_with("TSV") {
            let Some(Preview::Table { rows, .. }) = &file.rendered else {
                panic!()
            };
            assert_eq!(rows[1], ["A", "one\ttwo"]);
        }
        let mut window = Harness::with(Setup::new().size(480, 360), app);
        assert!(window.find(Role::Button, "编辑").is_none());
        window.click(Role::Button, "预览");
        assert!(!window.app.panel.preview.as_ref().unwrap().show_source);
        window.click(Role::Button, "原文");
        window.app.write = true;
        window.frame();
        window.click(Role::Button, "编辑");
        let edit = window.app.panel.edit.as_mut().unwrap();
        assert_eq!(edit.draft, source);
        edit.draft.push_str("next");
        window.frame();
        window.click(Role::Button, "请求保存");
        assert!(matches!(
            window.app.action.as_ref(),
            Some(Op::Write {path: p, content, expected}) if p == path && expected == source && content == &format!("{source}next")
        ));
    }
}

#[test]
fn binary_download_text_is_readonly_and_search_lines_are_path_scoped() {
    use cpui_test::{Harness, Role, Setup};
    let mut app = FileHarness {
        write: true,
        ..Default::default()
    };
    app.panel.pending_line = Some(("other.md".into(), 1));
    app.panel.receive(
        Op::Read {
            path: "notes.md".into(),
        },
        Reply::Text("# Hello".into()),
    );
    assert!(!app.panel.preview.as_ref().unwrap().show_source);
    app.panel
        .receive_preview("doc.docx".into(), Preview::Text("extracted".into()));
    let window = Harness::with(Setup::new().size(480, 360), app);
    for button in ["编辑", "申请删除文件", "原文"] {
        assert!(window.find(Role::Button, button).is_none());
    }
}

#[test]
fn table_limits_never_truncate_editable_source() {
    for text in ["cell\n".repeat(2001), "cell,".repeat(64)] {
        let file = OpenFile::read("test.csv", text.clone(), None);
        assert!(matches!(
            file.rendered,
            Some(Preview::Table {
                truncated: true,
                ..
            })
        ));
        assert_eq!(file.source, Some(text));
    }
}

#[test]
fn search_result_scrolls_the_matching_source_line_into_view() {
    use cpui_test::{Harness, Role, Setup};
    let mut app = FileHarness::default();
    app.panel.pending_line = Some(("log.md".into(), 90));
    app.panel.receive(
        Op::Read {
            path: "log.md".into(),
        },
        Reply::Text("line\n".repeat(120)),
    );
    let mut window = Harness::with(Setup::new().size(480, 360), app);
    window.frame();
    let (_, y) = window.get(Role::Label, "90").center();
    assert!((0.0..360.0).contains(&y), "target row at y={y}");
}
