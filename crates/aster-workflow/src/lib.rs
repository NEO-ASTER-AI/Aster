//! Definition checks and deterministic, side-effect-free template expansion.
use anyhow::{Result, ensure};
use aster_protocol::{Node, Step, Workflow};
use std::collections::{HashMap, HashSet};

pub mod yaml;

pub const MAX_BRANCHES: usize = 8;
pub const MAX_ROUNDS: u8 = 20;

fn forward(node: &Node) -> impl Iterator<Item = &String> {
    let alternate = match &node.step {
        Step::Approval { on_deny, .. } => on_deny.as_ref(),
        Step::Condition { otherwise, .. } => Some(otherwise),
        _ => None,
    };
    node.next.iter().chain(alternate)
}

pub fn edges(node: &Node) -> impl Iterator<Item = &String> {
    forward(node).chain(match &node.step {
        Step::Repeat { target, .. } => Some(target),
        _ => None,
    })
}

fn check_field(value: &str, total: &mut usize) -> Result<()> {
    *total += value.len();
    ensure!(
        !value.trim().is_empty() && value.len() <= 65536 && *total <= 256 * 1024,
        "invalid node data"
    );
    Ok(())
}

pub fn validate(flow: &Workflow, agents: &[String]) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(&flow.id)?.to_string() == flow.id,
        "invalid workflow id"
    );
    ensure!(
        !flow.name.trim().is_empty() && flow.name.len() <= 256,
        "invalid workflow name"
    );
    ensure!((1..=64).contains(&flow.nodes.len()), "invalid node count");
    let mut keys = HashMap::new();
    let mut total = 0;
    let mut passes = 1;
    let mut tasks = 0;
    for node in &flow.nodes {
        ensure!(
            !node.key.trim().is_empty()
                && node.key.len() <= 96
                && !node.key.chars().any(char::is_control)
                && keys.insert(&node.key, node).is_none(),
            "invalid or duplicate node"
        );
        let field = match &node.step {
            Step::Agent { agent, prompt } => {
                ensure!(agents.contains(agent), "unregistered agent");
                tasks += 1;
                prompt
            }
            Step::BoundAgent {
                agent,
                prompt,
                model,
                reasoning_effort,
                host,
            } => {
                ensure!(agents.contains(agent), "unregistered agent");
                tasks += 1;
                if let Some(model) = model {
                    ensure!(
                        !model.trim().is_empty() && model.len() <= 128,
                        "invalid node model"
                    );
                }
                if let Some(effort) = reasoning_effort {
                    ensure!(
                        !effort.trim().is_empty()
                            && effort.len() <= 32
                            && effort
                                .chars()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
                        "invalid node reasoning effort"
                    );
                }
                if let Some(host) = host {
                    ensure!(
                        !host.trim().is_empty()
                            && host.len() <= 128
                            && !host.chars().any(char::is_control),
                        "invalid node host"
                    );
                }
                prompt
            }
            Step::Parallel { branches } => {
                ensure!(
                    (2..=MAX_BRANCHES).contains(&branches.len()),
                    "invalid parallel branch count"
                );
                tasks += branches.len();
                let mut sessions = HashSet::new();
                for branch in branches {
                    ensure!(
                        agents.contains(&branch.agent),
                        "unregistered parallel agent"
                    );
                    check_field(&branch.prompt, &mut total)?;
                    if let Some(sid) = &branch.worktree_session {
                        ensure!(
                            uuid::Uuid::parse_str(sid)?.to_string() == *sid && sessions.insert(sid),
                            "invalid or duplicate worktree session"
                        );
                    }
                }
                continue;
            }
            Step::Repeat {
                target,
                rounds,
                until,
            } => {
                ensure!(
                    (2..=MAX_ROUNDS).contains(rounds)
                        && target != &node.key
                        && !target.trim().is_empty(),
                    "invalid repeat target or round limit"
                );
                if let Some(marker) = until {
                    check_field(marker, &mut total)?;
                }
                passes += usize::from(*rounds - 1);
                continue;
            }
            Step::Approval { message, .. } => message,
            Step::Question { question } => question,
            Step::Condition { contains, .. } => contains,
            Step::Artifact { title, .. } => {
                ensure!(title.len() <= 256, "invalid artifact name");
                title
            }
        };
        check_field(field, &mut total)?;
    }
    // Each repeat controller has a per-run budget. One forward DAG segment
    // runs before the first jump and at most one after each possible jump.
    ensure!(
        passes * flow.nodes.len() <= 1024 && passes * tasks <= 256,
        "workflow round budget exceeds 1024 steps or 256 agent tasks"
    );
    let mut reachable = HashSet::new();
    let mut pending = vec![&flow.nodes[0].key];
    let mut exit = false;
    while let Some(key) = pending.pop() {
        if !reachable.insert(key) {
            continue;
        }
        let Some(node) = keys.get(key) else {
            anyhow::bail!("missing target node")
        };
        if node.next.is_none() {
            exit = true
        }
        pending.extend(forward(node));
    }
    ensure!(reachable.len() == keys.len(), "unreachable workflow node");
    ensure!(exit, "no workflow exit");
    // Forbid non-terminating paths even when another branch has an exit.
    fn visit<'a>(
        key: &'a String,
        keys: &HashMap<&'a String, &'a Node>,
        stack: &mut HashSet<&'a String>,
        done: &mut HashSet<&'a String>,
    ) -> Result<()> {
        if done.contains(key) {
            return Ok(());
        }
        ensure!(stack.insert(key), "workflow cycle");
        for next in forward(keys[key]) {
            visit(next, keys, stack, done)?;
        }
        stack.remove(key);
        done.insert(key);
        Ok(())
    }
    visit(
        &flow.nodes[0].key,
        &keys,
        &mut HashSet::new(),
        &mut HashSet::new(),
    )?;
    // Do not let a repeat jump to a sibling path (e.g. around an approval).
    // Every forward path to the controller must include its target.
    for node in &flow.nodes {
        if let Step::Repeat { target, .. } = &node.step {
            ensure!(keys.contains_key(target), "missing repeat target");
            let mut seen = HashSet::new();
            let mut pending = vec![&flow.nodes[0].key];
            while let Some(key) = pending.pop() {
                if key == target || !seen.insert(key) {
                    continue;
                }
                ensure!(
                    key != &node.key,
                    "repeat target must precede the loop on every path"
                );
                pending.extend(forward(keys[key]));
            }
        }
    }
    Ok(())
}
pub fn render(template: &str, input: &str, output: &str) -> Result<String> {
    let mut rendered = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once("{{") {
        rendered.push_str(before);
        rest = if let Some(after) = after.strip_prefix("input}}") {
            rendered.push_str(input);
            after
        } else if let Some(after) = after.strip_prefix("output}}") {
            rendered.push_str(output);
            after
        } else {
            rendered.push_str("{{");
            after
        };
        ensure!(rendered.len() <= 65536, "expanded prompt exceeds limit");
    }
    rendered.push_str(rest);
    ensure!(
        !rendered.trim().is_empty() && rendered.len() <= 65536,
        "invalid expanded prompt"
    );
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gates_cycles_and_templates() {
        let mut flow = Workflow {
            id: uuid::Uuid::new_v4().to_string(),
            name: "review".into(),
            revision: 0,
            nodes: vec![
                Node {
                    key: "a".into(),
                    next: Some("b".into()),
                    step: Step::Approval {
                        message: "review?".into(),
                        on_deny: None,
                    },
                },
                Node {
                    key: "b".into(),
                    next: None,
                    step: Step::Question {
                        question: "next?".into(),
                    },
                },
            ],
        };
        validate(&flow, &[]).unwrap();
        flow.nodes[1].next = Some("a".into());
        assert!(validate(&flow, &[]).is_err());
        flow.nodes[1].next = Some("missing".into());
        assert!(validate(&flow, &[]).is_err());
        assert_eq!(
            render("{{input}} + {{output}}", "a{{output}}", "b").unwrap(),
            "a{{output}} + b"
        );
        assert!(render("{{input}}{{input}}", &"a".repeat(40000), "").is_err());
    }
}
