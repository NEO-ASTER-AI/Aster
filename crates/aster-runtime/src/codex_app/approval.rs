//! Translate only scoped, inspectable Codex actions into a single-use
//! decision. No session grants, network grants or policy amendments.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) struct Reviews<'a> {
    pub execution: &'a Execution,
    pub agent: String,
    pub cwd: &'a Path,
    pub pending: BTreeMap<String, Value>,
    pub answered: BTreeSet<String>,
}

fn visible(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 128 * 1024
        && !text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

impl Reviews<'_> {
    pub fn track(&mut self, method: &str, params: &Value) {
        let item = &params["item"];
        if method == "item/fileChange/patchUpdated" {
            if let Some(id) = params["itemId"].as_str()
                && self.pending.contains_key(id)
            {
                self.pending
                    .insert(id.to_owned(), params["changes"].clone());
            }
        } else if let Some(id) = item["id"].as_str() {
            if method == "item/completed" {
                self.pending.remove(id);
            } else if method == "item/started"
                && item["type"] == "fileChange"
                && self.pending.len() < 64
            {
                self.pending.insert(id.to_owned(), item["changes"].clone());
            }
        }
    }

    async fn command(&self, db: &Store, task: &Task, params: &Value) -> Result<bool> {
        if !self.execution.allows_agent_commands(&self.agent)
            || !params["additionalPermissions"].is_null()
            || !params["networkApprovalContext"].is_null()
            || !params["environmentId"].is_null()
            || (!params["kind"].is_null() && params["kind"] != "command")
        {
            return Ok(false);
        }
        let Some(command) = params["command"].as_str().filter(|text| visible(text)) else {
            return Ok(false);
        };
        let Some(cwd) = params["cwd"].as_str().filter(|text| visible(text)) else {
            return Ok(false);
        };
        if Path::new(cwd) != self.cwd {
            return Ok(false);
        }
        let details = format!(
            "Codex  ·  执行一次命令\n允许后可能在只读沙箱外执行。请核对完整命令。\n\n工作目录  {cwd}\n\n{command}"
        );
        db.approve(task, details).await
    }

    async fn patch(&mut self, db: &Store, task: &Task, params: &Value) -> Result<bool> {
        if !params["grantRoot"].is_null() {
            return Ok(false);
        }
        let Some(changes) = params["itemId"]
            .as_str()
            .and_then(|id| self.pending.remove(id))
        else {
            return Ok(false);
        };
        let Some(list) = changes.as_array().filter(|v| (1..=16).contains(&v.len())) else {
            return Ok(false);
        };
        let mut paths = Vec::with_capacity(list.len());
        let mut details =
            String::from("Codex  ·  应用一次补丁\n批准后由外部 Agent 执行，请核对路径和补丁。");
        for change in list {
            let (Some(path), Some(diff), Some(kind)) = (
                change["path"].as_str(),
                change["diff"].as_str(),
                change["kind"]["type"].as_str(),
            ) else {
                return Ok(false);
            };
            if !visible(path)
                || path.contains(['\n', '\t'])
                || !visible(diff)
                || !matches!(kind, "add" | "update" | "delete")
                || !change["kind"]["move_path"].is_null()
                || !change["kind"]["movePath"].is_null()
            {
                return Ok(false);
            }
            let file = Path::new(path);
            let relative = if file.is_absolute() {
                let Ok(relative) = file.strip_prefix(self.cwd) else {
                    return Ok(false);
                };
                relative
            } else {
                file
            };
            let name = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            details.push_str(&format!("\n\n{kind}  {name}\n{diff}"));
            if details.len() > 128 * 1024 {
                return Ok(false);
            }
            paths.push((name, kind == "add"));
        }
        let Ok(review) = self
            .execution
            .review_agent_patch(task.session.clone(), paths)
            .await
        else {
            return Ok(false);
        };
        if !db.approve(task, details).await? {
            return Ok(false);
        }
        Ok(review.recheck().await.is_ok())
    }

    pub async fn decision(&mut self, db: &Store, task: &Task, packet: &Value) -> Result<Value> {
        let params = &packet["params"];
        if params["itemId"]
            .as_str()
            .is_none_or(|id| id.is_empty() || id.len() > 1024)
            || !self.answered.insert(packet["id"].to_string())
        {
            return Ok(json!({"decision":"decline"}));
        }
        let allowed = if packet["method"] == "item/fileChange/requestApproval" {
            self.patch(db, task, params).await?
        } else {
            self.command(db, task, params).await?
        };
        Ok(
            json!({"decision":if allowed && !db.cancelled(task.id.clone()).await? {"accept"} else {"decline"}}),
        )
    }
}
