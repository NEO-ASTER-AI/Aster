//! Questions are durable. Replies are short-lived inputs for one live agent.
//! The TEMP table belongs to our single connection with temp_store=MEMORY.
use super::*;
use aster_protocol::{AgentQuestion, Answers, QuestionAction, QuestionForm};

pub(super) fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TEMP TABLE question_buffer(id TEXT PRIMARY KEY, task TEXT NOT NULL, response TEXT NOT NULL) STRICT;
        CREATE TEMP TRIGGER clear_answers AFTER UPDATE OF state ON main.tasks
        WHEN NEW.state!='running'
        BEGIN
            DELETE FROM question_buffer WHERE task=NEW.id;
        END;
    ")?;
    Ok(())
}

pub(super) fn hydrate(db: &Connection, session: &str, items: &mut [Task]) -> Result<()> {
    let mut index = std::collections::HashMap::new();
    for (n, item) in items.iter().enumerate() {
        index.insert(item.id.clone(), n);
    }
    let mut stmt=db.prepare("SELECT q.task,q.id,q.form,q.state,s.agent FROM task_questions q JOIN tasks t ON q.task=t.id JOIN sessions s ON s.id=t.session WHERE t.session=? ORDER BY q.seq")?;
    let mut rows = stmt.query([session])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        if let Some(n) = index.get(&key) {
            let question = AgentQuestion {
                id: row.get(1)?,
                agent: row.get(4)?,
                form: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
                state: row.get(3)?,
            };
            let task = &mut items[*n];
            if question.state == "pending" {
                task.steerable = false;
            }
            task.questions.push(question);
        }
    }
    Ok(())
}

impl Store {
    pub async fn ask(&self, task: &Task, form: QuestionForm) -> Result<(QuestionAction, Answers)> {
        ensure!(form.valid(), "invalid agent question");
        aster_context::check_credentials(&serde_json::to_string(&form)?)?;
        let sid = task.session.clone();
        let owner = task.id.clone();
        let mut changes = self.subscribe();
        let id = self
            .transaction(move |db| {
                ensure!(
                    db.prepare(
                        "SELECT 1 FROM tasks WHERE id=?1 AND session=?2 AND state='running'
                AND approval IS NULL AND (SELECT count(*) FROM task_questions WHERE task=?1)<32"
                    )?
                    .exists(params![owner, sid])?,
                    "turn is not accepting new questions"
                );
                let id = Uuid::new_v4().to_string();
                db.execute(
                    "INSERT INTO task_questions(id,task,form,state) VALUES(?,?,?,'pending')",
                    params![id, owner, serde_json::to_string(&form)?],
                )?;
                emit(db, &sid, Some(&owner), "AgentQuestion", &id)?;
                Ok(id)
            })
            .await?;
        loop {
            let request = id.clone();
            let result = self
                .transaction(move |db| {
                    let response: Option<String> = db
                        .query_row(
                            "DELETE FROM temp.question_buffer WHERE id=? RETURNING response",
                            [&request],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(payload) = response {
                        return Ok(Some(serde_json::from_str(&payload)?));
                    }
                    ensure!(
                        db.prepare("SELECT 1 FROM task_questions WHERE id=? AND state='pending'")?
                            .exists([request])?,
                        "question closed"
                    );
                    Ok(None)
                })
                .await?;
            if let Some(answer) = result {
                return Ok(answer);
            }
            changes.changed().await?;
        }
    }

    pub async fn answer_question(&self, actor: String, call: Call) -> Result<Reply> {
        let Call::AnswerQuestion {
            session,
            task,
            id,
            action,
            values,
        } = call
        else {
            bail!("invalid question response")
        };
        ensure!(
            values.len() <= 16 && values.values().all(|v| v.len() <= 32),
            "answer too large"
        );
        self.transaction(move|db|{
            let raw:String=db.query_row("SELECT q.form FROM task_questions q JOIN tasks t ON t.id=q.task
                WHERE q.id=? AND t.id=? AND t.session=? AND q.state='pending' AND t.state='running'",
                params![id,task,session],|row|row.get(0))?;
            let form:QuestionForm=serde_json::from_str(&raw)?;
            ensure!(form.accepts(action,&values),"answer does not match question");
            for text in values.values().flatten(){
                aster_context::check_credentials(text)?;
            }
            let state=match action {
                QuestionAction::Accept=>"accepted",QuestionAction::Decline=>"declined",QuestionAction::Cancel=>"cancelled"
            };
            db.execute("INSERT INTO temp.question_buffer(id,task,response) VALUES(?,?,?)",
                params![id,task,serde_json::to_string(&(action,values))?])?;
            db.execute("UPDATE task_questions SET state=? WHERE id=?",params![state,id])?;
            identity::audit(db,&actor,"question_response",&id)?;
            emit(db,&session,Some(&task),"AgentQuestionResolved",&serde_json::json!({"id":id,"state":state}).to_string())?;
            Ok(Reply::Ok)
        }).await
    }
}
