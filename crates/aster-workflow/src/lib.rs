//! Definition checks and deterministic, side-effect-free template expansion.
use anyhow::{Result, ensure};
use aster_protocol::{Node, Step, Workflow};
use std::collections::{HashMap, HashSet};

pub fn edges(node: &Node) -> impl Iterator<Item = &String> {
    let alternate = match &node.step {
        Step::Approval { on_deny, .. } => on_deny.as_ref(),
        Step::Condition { otherwise, .. } => Some(otherwise),
        _ => None,
    };
    node.next.iter().chain(alternate)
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
                prompt
            }
            Step::Approval { message, .. } => message,
            Step::Question { question } => question,
            Step::Condition { contains, .. } => contains,
            Step::Artifact { title, .. } => {
                ensure!(title.len() <= 256, "invalid artifact name");
                title
            }
        };
        total += field.len();
        ensure!(
            !field.trim().is_empty() && field.len() <= 65536 && total <= 256 * 1024,
            "invalid node data"
        );
    }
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
        pending.extend(edges(node));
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
        for next in edges(keys[key]) {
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
    )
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
