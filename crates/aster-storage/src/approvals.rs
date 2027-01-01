//! One live approval per agent turn. The active gate ID, decision, event and
//! audit trail change in the same transaction. Workspace approvals have their
//! own table and can never be answered with an ACP option.
use super::*;
use aster_protocol::{AcpDecision, AcpPermissionKind, AcpPermissionOption};
use serde_json::{Value, json};

impl Store {
    pub async fn approve(&self, task: &Task, details: String) -> Result<bool> {
        Ok(self.agent_approval(task, details, false).await?.0)
    }

    pub async fn approve_acp(&self, task: &Task, params: &Value) -> Result<AcpDecision> {
        let options = params["options"]
            .as_array()
            .context("missing ACP options")?;
        let options = AcpPermissionOption::parse(options);
        if options.is_empty() {
            return Ok(AcpDecision::Cancel);
        }
        let (allowed, choice) = self.agent_approval(task, params.to_string(), true).await?;
        let choice = choice.context("missing ACP decision")?;
        ensure!(
            choice.matches(&options)
                && allowed == choice.kind().is_some_and(AcpPermissionKind::allows),
            "ACP decision does not match this request"
        );
        Ok(choice)
    }

    async fn agent_approval(
        &self,
        task: &Task,
        details: String,
        acp: bool,
    ) -> Result<(bool, Option<AcpDecision>)> {
        let tid = task.id.clone();
        let sid = task.session.clone();
        let mut changes = self.subscribe();
        let gate = self
            .transaction(move |db| {
                let id = Uuid::new_v4().to_string();
                let changed = db.execute(
                    "UPDATE tasks SET approval=?,decision=NULL
                 WHERE id=? AND session=? AND state='running' AND approval IS NULL",
                    params![id, tid, sid],
                )?;
                ensure!(changed == 1, "turn is not accepting approvals");
                let payload = json!({"id":id,"details":details,"acp":acp});
                emit(
                    db,
                    &sid,
                    Some(&tid),
                    "PermissionRequested",
                    &payload.to_string(),
                )?;
                Ok(id)
            })
            .await?;
        loop {
            let tid = task.id.clone();
            let sid = task.session.clone();
            let id = gate.clone();
            let decision = self
                .transaction(move |db| {
                    let answer: Option<bool> = db.query_row(
                        "SELECT decision FROM tasks WHERE id=? AND approval=? AND state='running'",
                        params![tid, id],
                        |r| r.get(0),
                    )?;
                    let Some(allowed) = answer else {
                        return Ok(None);
                    };
                    let choice = if acp {
                        let raw: String = db.query_row(
                            "SELECT json_extract(text,'$.choice') FROM events
                         WHERE session=? AND task=? AND kind='AcpPermissionDecided'
                         AND json_extract(text,'$.id')=? ORDER BY seq DESC LIMIT 1",
                            params![sid, tid, id],
                            |row| row.get(0),
                        )?;
                        Some(serde_json::from_str(&raw)?)
                    } else {
                        None
                    };
                    db.execute(
                        "UPDATE tasks SET approval=NULL,decision=NULL WHERE id=? AND approval=?",
                        params![tid, id],
                    )?;
                    emit(db, &sid, Some(&tid), "PermissionConsumed", "")?;
                    Ok(Some((allowed, choice)))
                })
                .await?;
            if let Some(answer) = decision {
                return Ok(answer);
            }
            changes.changed().await?;
        }
    }

    pub async fn decide_acp(
        &self,
        actor: String,
        id: String,
        choice: AcpDecision,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            // Recheck mutable device roles at the write boundary. Temporary
            // unregistered relay operators cannot approve.
            if actor != "admin" {
                let role = db.query_row(
                    "SELECT role FROM devices WHERE id=? AND state='active'",
                    [&actor],
                    identity::role,
                )?;
                ensure!(
                    role.can_review() && !choice.kind().is_some_and(AcpPermissionKind::persistent),
                    "device cannot grant this option"
                );
            }
            let allowed = choice.kind().is_some_and(AcpPermissionKind::allows);
            ensure!(
                resolve_agent(db, &id, allowed, Some((&actor, choice)))?,
                "approval has already been handled"
            );
            Ok(Reply::Ok)
        })
        .await
    }
}

/// A legacy boolean decision is projected only to an unambiguous one-time
/// option. An absent/ambiguous option cancels the request at the ACP peer.
pub(super) fn resolve_agent(
    db: &Transaction,
    id: &str,
    mut allow: bool,
    explicit: Option<(&str, AcpDecision)>,
) -> Result<bool> {
    let task = db.query_row(
        "SELECT session,id FROM tasks WHERE approval=? AND state='running' AND decision IS NULL",
        [id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    ).optional()?;
    let Some((sid, tid)) = task else {
        return Ok(false);
    };
    let acp_details: Option<String> = db
        .query_row(
            "SELECT json_extract(text,'$.details') FROM events
         WHERE session=? AND task=? AND kind='PermissionRequested'
         AND json_extract(text,'$.id')=? AND json_extract(text,'$.acp')=1
         ORDER BY seq DESC LIMIT 1",
            params![sid, tid, id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(details) = acp_details {
        let params: Value = serde_json::from_str(&details)?;
        let options = AcpPermissionOption::parse(
            params["options"]
                .as_array()
                .context("invalid ACP options")?,
        );
        let choice = if let Some((actor, choice)) = explicit {
            ensure!(
                choice.matches(&options),
                "option was not offered by this agent"
            );
            let action = match choice.kind() {
                Some(AcpPermissionKind::AllowAlways) => "acp_allow_always",
                Some(AcpPermissionKind::RejectAlways) => "acp_reject_always",
                Some(AcpPermissionKind::AllowOnce) => "acp_allow_once",
                Some(AcpPermissionKind::RejectOnce) => "acp_reject_once",
                None => "acp_cancel",
            };
            identity::audit(db, actor, action, id)?;
            choice
        } else {
            AcpDecision::once(&options, allow)
        };
        allow = choice.kind().is_some_and(AcpPermissionKind::allows);
        emit(
            db,
            &sid,
            Some(&tid),
            "AcpPermissionDecided",
            &json!({"id":id,"choice":choice}).to_string(),
        )?;
    } else {
        ensure!(explicit.is_none(), "this approval is not an ACP request");
    }
    let changed = db.execute(
        "UPDATE tasks SET decision=? WHERE id=? AND approval=? AND state='running' AND decision IS NULL",
        params![allow, tid, id],
    )?;
    ensure!(changed == 1, "approval has already been handled");
    emit(
        db,
        &sid,
        Some(&tid),
        "PermissionResolved",
        &format!("{id}:{allow}"),
    )?;
    Ok(true)
}
