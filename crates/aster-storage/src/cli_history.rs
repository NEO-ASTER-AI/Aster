//! CLI history import persistence helpers (sessions + completed turns + native bindings).
use super::*;
use aster_protocol::{CliImportItem, Session};
use rusqlite::{Transaction, params};
use uuid::Uuid;

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn derive_title(turns: &[(String, String)]) -> String {
    let Some((prompt, _)) = turns.first() else {
        return "导入的会话".into();
    };
    let flat: String = prompt
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let collapsed = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = truncate_chars(collapsed.trim(), 60);
    if title.is_empty() {
        "导入的会话".into()
    } else {
        title
    }
}

fn import_session_tx(
    db: &Transaction,
    item: &CliImportItem,
    external_id: &str,
    updated: i64,
    turns: &[(String, String)],
    native: Option<&(String, String)>,
) -> Result<(Session, bool, String)> {
    ensure!(
        !item.source.trim().is_empty() && !item.path.trim().is_empty(),
        "missing CLI history source or path"
    );
    ensure!(!item.agent.trim().is_empty(), "missing target agent");
    let raw_title = item
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(|title| title.replace(['\r', '\n'], " "))
        .unwrap_or_else(|| derive_title(turns));
    let mut title = truncate_chars(raw_title.trim(), 200);
    while title.len() > 512 {
        title.pop();
    }
    ensure!(!title.trim().is_empty(), "missing imported title");
    let session = create(db, title, item.agent.clone(), item.project.clone(), None)?;

    let mut last_task: Option<String> = None;
    for (prompt, output) in turns {
        if prompt.trim().is_empty() {
            continue;
        }
        let id = Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO tasks(id,session,agent,prompt,output,state) VALUES(?,?,?,?,?,'completed')",
            params![id, session.id, item.agent, prompt, output],
        )?;
        last_task = Some(id);
    }

    let mut native_bound = false;
    let note = if let Some((adapter, external)) = native {
        ensure!(!adapter.is_empty(), "missing native adapter");
        ensure!(
            !external.is_empty()
                && external.len() <= 1024
                && !external.chars().any(char::is_control),
            "invalid native session identifier"
        );
        if let Some(last_task) = &last_task {
            db.execute(
                "INSERT OR REPLACE INTO native_sessions(session,adapter,external_id,last_task) VALUES(?,?,?,?)",
                params![session.id, adapter, external, last_task],
            )?;
            native_bound = true;
            format!(
                "已绑定原生续接（adapter: {adapter}）；续聊时只发送新输入，不重复拼接历史上下文。"
            )
        } else {
            "没有可续接的对话轮次，已作为副本导入且未写入原生续接绑定。".into()
        }
    } else {
        "已作为副本导入，不绑定原生续接。".into()
    };

    emit(
        db,
        &session.id,
        None,
        "ImportedFromCli",
        &serde_json::json!({
            "source": item.source,
            "path": item.path,
            "external_id": external_id,
            "updated": updated,
            "native_bound": native_bound,
        })
        .to_string(),
    )?;
    Ok((session, native_bound, note))
}

impl Store {
    /// Import one parsed CLI history file as a new session with completed
    /// turns. The whole import commits atomically; a failed project foreign key
    /// or native binding rolls the session back.
    pub async fn import_cli_session(
        &self,
        item: CliImportItem,
        external_id: String,
        updated: i64,
        turns: Vec<(String, String)>,
        native: Option<(String, String)>,
    ) -> Result<(Session, bool, String)> {
        self.transaction(move |db| {
            import_session_tx(db, &item, &external_id, updated, &turns, native.as_ref())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Call, Reply};

    async fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, store)
    }

    fn item(source: &str, path: &str, agent: &str) -> CliImportItem {
        CliImportItem {
            source: source.into(),
            path: path.into(),
            title: None,
            agent: agent.into(),
            project: None,
            native: false,
        }
    }

    #[tokio::test]
    async fn import_creates_completed_turns_and_cli_event() {
        let (_dir, store) = store().await;
        let (session, bound, note) = store
            .import_cli_session(
                item("claude", "/tmp/a.jsonl", "cli"),
                "11111111-2222-3333-4444-555555555555".into(),
                1_700_000_000,
                vec![
                    ("first question".into(), "first answer".into()),
                    ("second question".into(), "second answer".into()),
                ],
                None,
            )
            .await
            .unwrap();
        assert!(!bound);
        assert!(note.contains("副本"));
        assert_eq!(session.title, "first question");
        let Reply::History(history) = store
            .call(Call::History {
                session: session.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected history")
        };
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].prompt, "first question");
        assert_eq!(history[0].output, "first answer");
        assert_eq!(history[1].prompt, "second question");
        assert_eq!(history[1].output, "second answer");
        assert!(history.iter().all(|t| t.state == "completed"));
        let sid = session.id.clone();
        let event = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT text FROM events WHERE session=? AND kind='ImportedFromCli'",
                    [&sid],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&event).unwrap();
        assert_eq!(parsed["source"], "claude");
        assert_eq!(parsed["native_bound"], false);
    }

    #[tokio::test]
    async fn native_binding_writes_adapter_and_last_completed_task() {
        let (_dir, store) = store().await;
        let (session, bound, note) = store
            .import_cli_session(
                item("pi", "/tmp/session.jsonl", "pi-agent"),
                "/tmp/session.jsonl".into(),
                1_700_000_100,
                vec![("ask".into(), "reply".into())],
                Some(("adapter-key".into(), "/tmp/session.jsonl".into())),
            )
            .await
            .unwrap();
        assert!(bound);
        assert!(note.contains("已绑定原生续接"));
        let sid = session.id.clone();
        let (adapter, external, last_task, state): (String, String, String, String) = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT n.adapter,n.external_id,n.last_task,t.state FROM native_sessions n \
                     JOIN tasks t ON t.id=n.last_task WHERE n.session=?",
                    [&sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(adapter, "adapter-key");
        assert_eq!(external, "/tmp/session.jsonl");
        assert_eq!(state, "completed");
        let Reply::History(history) = store
            .call(Call::History {
                session: session.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected history")
        };
        assert_eq!(last_task, history[0].id);
    }

    #[tokio::test]
    async fn native_binding_without_turns_degrades_without_writing_row() {
        let (_dir, store) = store().await;
        let (session, bound, note) = store
            .import_cli_session(
                item("codex", "/tmp/empty.jsonl", "codex"),
                "22222222-2222-3333-4444-555555555555".into(),
                1_700_000_200,
                vec![],
                Some((
                    "adapter".into(),
                    "22222222-2222-3333-4444-555555555555".into(),
                )),
            )
            .await
            .unwrap();
        assert!(!bound);
        assert!(note.contains("没有可续接"));
        let sid = session.id.clone();
        let count: i64 = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM native_sessions WHERE session=?",
                    [&sid],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn unknown_project_rolls_back_the_whole_import() {
        let (_dir, store) = store().await;
        let mut bad = item("claude", "/tmp/a.jsonl", "cli");
        bad.project = Some("missing-project".into());
        let error = store
            .import_cli_session(
                bad,
                "id".into(),
                0,
                vec![("ask".into(), "reply".into())],
                None,
            )
            .await;
        assert!(error.is_err());
        let Reply::Sessions(sessions) = store.call(Call::Sessions).await.unwrap() else {
            panic!("expected sessions")
        };
        assert!(sessions.is_empty());
    }
}
