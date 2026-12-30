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
            assert!(
                !tx.prepare("SELECT 1 FROM events WHERE instr(text,'private')!=0")?
                    .exists([])?
            );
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
