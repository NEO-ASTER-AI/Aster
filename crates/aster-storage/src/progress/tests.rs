use super::*;
use serde_json::json;

#[test]
fn replaces_plans_bounds_growth_and_removes_unsafe_fields() {
    let mut p = Progress::default();
    let mut entries = vec![
        json!({"content":" \u{202e}\t"}),
        json!({"text":"审\u{202e}核\n 工作区", "completed":true,"priority":"private"}),
        json!({"step": format!("{} token=private", "甲".repeat(275)), "status":"inProgress"}),
        json!({"content":format!("aster_{}", "a".repeat(64))}),
        json!({"step":"🧩".repeat(400),"status":"future","rawOutput":"private"}),
    ];
    entries.extend((0..80).map(|i| json!({"content":i.to_string(),"status":"pending"})));
    let event = fold(&mut p, "t", "PlanUpdated", &json!({"entries":entries}), 1).unwrap();
    assert!(p.more_steps);
    assert_eq!(p.plan.len(), PLAN_LIMIT);
    assert_eq!(p.plan[0].text, "审核 工作区");
    assert_eq!(p.plan[0].state, State::Completed);
    assert_eq!(p.plan[1].state, State::Running);
    assert_eq!(p.plan[1].text, "[redacted]");
    assert_eq!(p.plan[2].text, "[redacted]");
    assert_eq!(p.plan[3].text.chars().count(), LINE_LIMIT + 1);
    assert_eq!(p.plan[3].state, State::Unconfirmed);
    assert!(!event.contains("private"));
    assert!(fold(&mut p, "t", "PlanUpdated", &json!([{}]), 2).is_none());
    assert_eq!(p.plan.len(), PLAN_LIMIT);
    assert_eq!(
        fold(&mut p, "t", "PlanUpdated", &json!([]), 3).as_deref(),
        Some("[]")
    );
    assert!(p.is_empty() && !p.more_steps);
}

#[test]
fn monotonic_calls_and_no_fabricated_start_times() {
    let mut p = Progress::default();
    assert!(
        fold(
            &mut p,
            "t",
            "ToolCallCompleted",
            &json!({"title":"no ID"}),
            1
        )
        .is_none()
    );
    for i in 0..40 {
        let clean = fold(
            &mut p,
            "t",
            "ToolCallStarted",
            &json!({"id":format!("private{i}"),"name":"Read","rawInput":"private"}),
            i,
        )
        .unwrap();
        assert!(!clean.contains("private"));
    }
    assert!(p.more_tools);
    assert_eq!(p.tools.len(), TOOL_LIMIT);
    assert_eq!(p.tools[0].started, Some(8));
    assert_eq!(p.tools[0].name.as_deref(), Some("Read"));
    for (event, status, ts) in [
        ("ToolCallUpdated", "pending", 40),
        ("ToolCallCompleted", "failed", 41),
        ("ToolCallStarted", "in_progress", 42),
    ] {
        fold(
            &mut p,
            "t",
            event,
            &json!({"toolCallId":"private8","status":status}),
            ts,
        )
        .unwrap();
        if ts == 40 {
            assert_eq!(p.tools[0].state, State::Running);
        }
    }
    assert_eq!(p.tools[0].kind, "read");
    assert_eq!(p.tools[0].updated, 41);
    assert_eq!(p.tools[0].state, State::Failed);
    fold(
        &mut p,
        "t",
        "ToolCallCompleted",
        &json!({"id":"late","type":"mcp_tool_call"}),
        45,
    )
    .unwrap();
    assert_eq!(p.tools.last().unwrap().started, None);
    assert_eq!(p.tools.last().unwrap().kind, "mcp");
    p.close();
    assert_eq!(p.tools[0].state, State::Unconfirmed);
    assert_eq!(p.tools.last().unwrap().state, State::Completed);
}

#[tokio::test]
async fn v11_pages_keep_cursors_and_mcp_references_on_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("runtime.db");
    let db = Connection::open(&path)?;
    for schema in [
        include_str!("../schema.sql"),
        include_str!("../migration-v2.sql"),
        include_str!("../migration-v3.sql"),
        include_str!("../migration-v4.sql"),
        include_str!("../migration-v5.sql"),
        include_str!("../migration-v6.sql"),
        include_str!("../migration-v7.sql"),
        include_str!("../migration-v8.sql"),
        include_str!("../migration-v9.sql"),
        include_str!("../migration-v10.sql"),
        include_str!("../migration-v11.sql"),
    ] {
        db.execute_batch(schema)?;
    }
    db.execute_batch("INSERT INTO sessions(id,title,agent) VALUES('s','Project','local');
        INSERT INTO tasks(id,session,prompt,state) VALUES('t','s','hello','running');
        INSERT INTO events(seq,session,kind,text) VALUES(10,'s','ToolCallCompleted','mcp-reference');
        INSERT INTO events(seq,session,task,kind,text) VALUES(21,'s','t','ToolCallStarted','invalid-private-json');")?;
    for i in 0..35 {
        db.execute("INSERT INTO events(session,task,kind,text) VALUES('s','t','PlanUpdated',?)",
            [json!({"entries":[{"content":format!("plan {i}"),"status":"in_progress"}],"hidden":"private"}).to_string()])?;
    }
    db.execute("INSERT INTO events(session,task,kind,text,created) VALUES('s','t','ToolCallStarted',?,900)",
        [json!({"toolCallId":"private","kind":"execute","rawInput":"private","title":"private"}).to_string()])?;
    drop(db);
    let store = Store::open(&path)?;
    store
        .transaction(|tx| {
            let item = history(tx, "s")?.remove(0);
            assert_eq!(item.state, "interrupted");
            assert_eq!(item.progress.plan[0].text, "plan 34");
            assert_eq!(item.progress.plan[0].state, State::Unconfirmed);
            assert_eq!(item.progress.tools[0].state, State::Unconfirmed);
            assert_eq!(item.progress.tools[0].started, Some(900));
            // Option B: events rows are compact normalized notifications, while
            // detailed title/input are retained in the task_progress snapshot.
            assert!(
                !tx.prepare("SELECT 1 FROM events WHERE kind='ToolCallStarted' AND (json_extract(text,'$.rawInput') IS NOT NULL OR json_extract(text,'$.toolCallId') IS NOT NULL)")?
                    .exists([])?
            );
            let tool_item = item.progress.items.iter().find_map(|item| match item {
                ProgressItem::Tool { name, input, .. } => Some((name, input)),
                _ => None,
            });
            let (name, input) = tool_item.expect("legacy tool is in timeline");
            assert_eq!(name.as_deref(), Some("private"));
            assert!(input.as_deref().unwrap_or_default().contains("private"));
            assert!(
                tx.prepare("SELECT 1 FROM events WHERE seq=10 AND text='mcp-reference'")?
                    .exists([])?
            );
            assert!(
                tx.prepare("SELECT 1 FROM events WHERE seq=21 AND text='null'")?
                    .exists([])?
            );
            assert!(
                tx.prepare("SELECT 1 FROM events WHERE seq=57 AND created=900")?
                    .exists([])?
            );
            assert!(
                tx.prepare("SELECT 1 FROM events WHERE seq=58 AND kind='AgentStopped'")?
                    .exists([])?
            );
            assert!(
                tx.prepare("SELECT 1 FROM events WHERE seq=59 AND kind='TaskInterrupted'")?
                    .exists([])?
            );
            assert!(!tx.prepare("PRAGMA foreign_key_check")?.exists([])?);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn timeline_keeps_chronological_order_and_survives_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("timeline.db");
    let store = Store::open(&path)?;
    store
        .transaction(|tx| {
            tx.execute(
                "INSERT INTO sessions(id,title,agent) VALUES('s','Project','pi')",
                [],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('t','s','do work','running')",
                [],
            )?;
            Ok(())
        })
        .await?;
    let task = store
        .transaction(|tx| Ok(history(tx, "s")?.remove(0)))
        .await?;

    let emit = |kind: &'static str, value: Value| {
        let store = store.clone();
        let task = task.clone();
        async move {
            store
                .event(&task, kind, value.to_string())
                .await
                .expect("event stored");
        }
    };
    emit("ThinkingDelta", json!({"delta": "先看代码"})).await;
    emit("ThinkingDelta", json!({"delta": "，再跑测试\n"})).await;
    emit(
        "ToolCallStarted",
        json!({"id":"call-1","kind":"execute","toolName":"bash","status":"in_progress","args":{"command":"cargo test"}}),
    )
    .await;
    emit(
        "ToolCallUpdated",
        json!({"id":"call-1","kind":"execute","toolName":"bash","status":"in_progress","partialResult":{"content":[{"type":"text","text":"running 1"}]}}),
    )
    .await;
    emit("ThinkingDelta", json!({"delta":"并行另一段思考"})).await;
    emit(
        "ToolCallCompleted",
        json!({"id":"call-1","kind":"execute","toolName":"bash","status":"completed","result":{"content":[{"type":"text","text":"test result: ok"}]}}),
    )
    .await;

    // Compact events rows, while task_progress holds the full timeline.
    let stored = store
        .transaction(|tx| {
            let item = history(tx, "s")?.remove(0);
            assert!(!item.progress.is_empty());
            assert_eq!(item.progress.items.len(), 3);
            match &item.progress.items[0] {
                ProgressItem::Thinking { text, .. } => assert_eq!(text, "先看代码，再跑测试\n"),
                other => panic!("expected thinking first: {other:?}"),
            }
            match &item.progress.items[1] {
                ProgressItem::Tool {
                    kind,
                    name,
                    input,
                    output,
                    state,
                    ..
                } => {
                    assert_eq!(kind, "exec");
                    assert_eq!(name.as_deref(), Some("bash"));
                    assert!(input.as_deref().unwrap_or("").contains("cargo test"));
                    assert_eq!(output.as_deref(), Some("test result: ok"));
                    assert_eq!(*state, State::Completed);
                }
                other => panic!("expected tool second: {other:?}"),
            }
            match &item.progress.items[2] {
                ProgressItem::Thinking { text, .. } => assert_eq!(text, "并行另一段思考"),
                other => panic!("expected second thinking block: {other:?}"),
            }
            let thought_events: Vec<String> = {
                let mut q =
                    tx.prepare("SELECT text FROM events WHERE kind='ThinkingDelta' ORDER BY seq")?;
                let rows = q.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            assert_eq!(thought_events.len(), 3);
            Ok(item.progress.clone())
        })
        .await?;

    assert!(stored.items.len() == 3);
    // Non-running task snapshots close any still-active tool states.
    store
        .transaction(|tx| {
            tx.execute("UPDATE tasks SET state='completed' WHERE id='t'", [])?;
            let mut items = history(tx, "s")?;
            items[0].progress.close();
            assert!(matches!(
                items[0].progress.items[1],
                ProgressItem::Tool {
                    state: State::Completed,
                    ..
                }
            ));
            Ok(())
        })
        .await?;
    drop(store);

    // Reopen from disk: persisted task_progress is hydrated into Task.progress.
    let reopened = Store::open(&path)?;
    reopened
        .transaction(|tx| {
            let item = history(tx, "s")?.remove(0);
            assert_eq!(item.progress.items.len(), 3);
            assert!(matches!(
                item.progress.items[1],
                ProgressItem::Tool { ref output, .. } if output.as_deref() == Some("test result: ok")
            ));
            Ok(())
        })
        .await?;
    Ok(())
}

#[test]
fn timeline_respects_char_safe_bounds_and_sets_more_items_flag() {
    let mut p = Progress::default();
    let big = "思".repeat(THINK_LIMIT);
    assert!(fold(&mut p, "t", "ThinkingDelta", &json!({"delta": big}), 1).is_some());
    match &p.items[0] {
        ProgressItem::Thinking { text, .. } => assert!(text.len() <= THINK_LIMIT),
        _ => panic!("thinking item expected"),
    }
    // Appending beyond per-block cap sets more_items and emits nothing.
    assert!(fold(&mut p, "t", "ThinkingDelta", &json!({"delta": "更多"}), 2).is_none());
    assert!(p.more_items);

    // Control and bidi characters are stripped without losing newlines.
    let mut p2 = Progress::default();
    fold(
        &mut p2,
        "t",
        "ThinkingDelta",
        &json!({"delta": "甲\u{202e}乙\u{0007}\n丙"}),
        3,
    );
    assert!(matches!(&p2.items[0], ProgressItem::Thinking { text, .. } if text == "甲乙\n丙"));
}

#[test]
fn turn_text_streams_then_commits_final_reply_out_of_timeline() {
    let mut p = Progress::default();
    fold(
        &mut p,
        "t",
        "TurnText",
        &json!({"msg_id": 1, "delta": "中间"}),
        1,
    );
    fold(
        &mut p,
        "t",
        "TurnText",
        &json!({"msg_id": 1, "delta": "评论"}),
        2,
    );
    fold(&mut p, "t", "ThinkingDelta", &json!({"delta": "再想想"}), 3);
    fold(
        &mut p,
        "t",
        "TurnText",
        &json!({"msg_id": 2, "delta": "最终"}),
        4,
    );
    assert_eq!(p.items.len(), 3);
    // Commit message 2's text out of timeline; message 1 stays in order.
    assert!(
        fold(
            &mut p,
            "t",
            "TurnText",
            &json!({"op": "commit", "msg_id": 2}),
            5
        )
        .is_some()
    );
    assert_eq!(p.items.len(), 2);
    assert!(matches!(&p.items[0], ProgressItem::Text { text, msg_id: 1 } if text == "中间评论"));
    assert!(matches!(&p.items[1], ProgressItem::Thinking { text, .. } if text == "再想想"));
    // Committing again is a no-op.
    assert!(
        fold(
            &mut p,
            "t",
            "TurnText",
            &json!({"op": "commit", "msg_id": 2}),
            6
        )
        .is_none()
    );
}
