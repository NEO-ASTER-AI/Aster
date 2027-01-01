//! Per-request / per-turn model call audit persistence (migration v24 `model_requests`).
use anyhow::{Result, ensure};
use aster_protocol::{ModelRequestRecord, Task, Usage};
use rusqlite::{Transaction, params};
use uuid::Uuid;

pub(crate) fn record_turn_usage(db: &Transaction, task: &Task, usage: &Usage) -> Result<()> {
    db.execute(
        "INSERT INTO model_requests(id,session,task,granularity,provider,model,status,input,cached,output) \
         VALUES(?1,?2,?3,'turn',?4,?5,'completed',?6,?7,?8)",
        params![Uuid::new_v4().to_string(), task.session, task.id, usage.provider, usage.model, usage.input, usage.cached, usage.output],
    )?;
    Ok(())
}

fn row_to_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<ModelRequestRecord> {
    Ok(ModelRequestRecord {
        id: r.get(0)?,
        session: r.get(1)?,
        task: r.get(2)?,
        granularity: r.get(3)?,
        provider: r.get(4)?,
        model: r.get(5)?,
        status: r.get(6)?,
        http_status: r.get::<_, Option<i64>>(7)?.map(|v| v as u16),
        duration_ms: r.get(8)?,
        input: r.get(9)?,
        cached: r.get(10)?,
        output: r.get(11)?,
        reasoning: r.get(12)?,
        system_prompt: r.get(13)?,
        messages_json: r.get(14)?,
        tools_json: r.get(15)?,
        error: r.get(16)?,
        created: r.get(17)?,
    })
}

const COLS: &str = "id,session,task,granularity,provider,model,status,http_status,duration_ms,input,cached,output,reasoning,system_prompt,messages_json,tools_json,error,created";

impl crate::Store {
    pub async fn model_requests_for_session(
        &self,
        session: String,
        limit: u32,
    ) -> Result<Vec<ModelRequestRecord>> {
        let limit = limit.clamp(1, 500) as i64;
        self.transaction(move |db| {
            let mut stmt = db.prepare(&format!(
                "SELECT {COLS} FROM model_requests WHERE session=?1 ORDER BY rowid DESC LIMIT ?2"
            ))?;
            let rows = stmt.query_map(params![session, limit], row_to_record)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Persist one host-issued OpenAI Chat HTTP request audit row
    /// (`granularity='http'`). `id` and `created` are filled in when the caller
    /// leaves them empty/zero. A failed write never changes the caller's task.
    pub async fn record_http_request(&self, record: ModelRequestRecord) -> Result<()> {
        ensure!(!record.session.trim().is_empty(), "missing session");
        ensure!(
            matches!(record.status.as_str(), "completed" | "failed"),
            "invalid request status"
        );
        self.transaction(move |db| {
            let id = if record.id.trim().is_empty() {
                Uuid::new_v4().to_string()
            } else {
                record.id
            };
            let created = if record.created > 0 {
                record.created
            } else {
                db.query_row("SELECT unixepoch()", [], |r| r.get(0))?
            };
            db.execute(
                "INSERT INTO model_requests(id,session,task,granularity,provider,model,status,http_status,duration_ms,input,cached,output,reasoning,system_prompt,messages_json,tools_json,error,created) \
                 VALUES(?1,?2,?3,'http',?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![
                    id,
                    record.session,
                    record.task,
                    record.provider,
                    record.model,
                    record.status,
                    record.http_status.map(i64::from),
                    record.duration_ms,
                    record.input,
                    record.cached,
                    record.output,
                    record.reasoning,
                    record.system_prompt,
                    record.messages_json,
                    record.tools_json,
                    record.error,
                    created,
                ],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Call;

    async fn setup() -> (tempfile::TempDir, crate::Store, Task) {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::open(&dir.path().join("test.sqlite")).unwrap();
        let reply = store
            .call(Call::Create {
                title: "audit".into(),
                agent: "chat".into(),
                project: None,
            })
            .await
            .unwrap();
        let aster_protocol::Reply::Session(session) = reply else {
            panic!("expected session")
        };
        let id = Uuid::new_v4().to_string();
        let reply = store
            .call(Call::Submit {
                session: session.id,
                id,
                prompt: "hello".into(),
            })
            .await
            .unwrap();
        let aster_protocol::Reply::Task(task) = reply else {
            panic!("expected task")
        };
        (dir, store, task)
    }

    #[tokio::test]
    async fn http_and_turn_rows_coexist_for_the_same_task() {
        let (_dir, store, task) = setup().await;
        let usage = Usage {
            agent: "chat".into(),
            provider: "test".into(),
            model: "mock".into(),
            turns: 1,
            input: 12,
            cached: 3,
            output: 5,
            cost_usd: None,
        };
        store.record_usage(&task, usage).await.unwrap();
        store
            .record_http_request(ModelRequestRecord {
                id: String::new(),
                session: task.session.clone(),
                task: Some(task.id.clone()),
                granularity: "http".into(),
                provider: "test".into(),
                model: "mock".into(),
                status: "completed".into(),
                http_status: Some(200),
                duration_ms: Some(42),
                input: Some(12),
                cached: Some(3),
                output: Some(5),
                reasoning: Some(2),
                system_prompt: Some("be brief".into()),
                messages_json: Some("[{\"role\":\"user\",\"content\":\"hello\"}]".into()),
                tools_json: None,
                error: None,
                created: 0,
            })
            .await
            .unwrap();
        let rows = store
            .model_requests_for_session(task.session.clone(), 50)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        let http = rows.iter().find(|r| r.granularity == "http").unwrap();
        assert_eq!(http.status, "completed");
        assert_eq!(http.http_status, Some(200));
        assert_eq!(http.duration_ms, Some(42));
        assert_eq!(http.reasoning, Some(2));
        assert_eq!(http.system_prompt.as_deref(), Some("be brief"));
        assert!(http.tools_json.is_none());
        assert!(!http.id.is_empty());
        assert!(http.created > 0);
        let turn = rows.iter().find(|r| r.granularity == "turn").unwrap();
        assert_eq!(turn.task.as_deref(), Some(task.id.as_str()));
        assert_eq!(turn.input, Some(12));
        assert_eq!(turn.cached, Some(3));
        assert_eq!(turn.output, Some(5));
        assert!(turn.reasoning.is_none());
        assert!(turn.duration_ms.is_none());
        assert!(turn.http_status.is_none());
    }

    #[tokio::test]
    async fn failed_http_row_keeps_status_and_error_without_faking_tokens() {
        let (_dir, store, task) = setup().await;
        store
            .record_http_request(ModelRequestRecord {
                id: String::new(),
                session: task.session.clone(),
                task: Some(task.id.clone()),
                granularity: "http".into(),
                provider: "test".into(),
                model: "mock".into(),
                status: "failed".into(),
                http_status: Some(500),
                duration_ms: Some(7),
                input: None,
                cached: None,
                output: None,
                reasoning: None,
                system_prompt: None,
                messages_json: Some("[]".into()),
                tools_json: None,
                error: Some("HTTP 500".into()),
                created: 0,
            })
            .await
            .unwrap();
        let rows = store
            .model_requests_for_session(task.session.clone(), 50)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.status, "failed");
        assert_eq!(row.http_status, Some(500));
        assert!(row.input.is_none());
        assert!(row.cached.is_none());
        assert!(row.output.is_none());
        assert!(row.reasoning.is_none());
        assert_eq!(row.error.as_deref(), Some("HTTP 500"));
    }
}
