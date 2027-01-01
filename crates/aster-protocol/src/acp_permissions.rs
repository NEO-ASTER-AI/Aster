//! The opaque option ID identifies the scope offered by the ACP peer. The
//! kind must agree with that exact option, even if several share a kind.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpPermissionKind {
    AllowOnce,
    RejectOnce,
    AllowAlways,
    RejectAlways,
}

impl AcpPermissionKind {
    pub fn persistent(self) -> bool {
        matches!(self, Self::AllowAlways | Self::RejectAlways)
    }

    pub fn allows(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum AcpDecision {
    Select {
        kind: AcpPermissionKind,
        option_id: String,
    },
    Cancel,
}

impl AcpDecision {
    pub fn kind(&self) -> Option<AcpPermissionKind> {
        match self {
            Self::Select { kind, .. } => Some(*kind),
            Self::Cancel => None,
        }
    }

    pub fn matches(&self, options: &[AcpPermissionOption]) -> bool {
        match self {
            Self::Select { kind, option_id } => options
                .iter()
                .any(|option| option.kind == *kind && option.id == *option_id),
            Self::Cancel => true,
        }
    }

    /// Legacy boolean clients never select a persistent or ambiguous option.
    pub fn once(options: &[AcpPermissionOption], allow: bool) -> Self {
        let mut matching = options
            .iter()
            .filter(|option| !option.kind.persistent() && option.kind.allows() == allow);
        match (matching.next(), matching.next()) {
            (Some(option), None) => option.select(),
            _ => Self::Cancel,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpPermissionOption {
    pub id: String,
    pub kind: AcpPermissionKind,
    pub name: String,
    pub description: String,
}

impl AcpPermissionOption {
    pub fn select(&self) -> AcpDecision {
        AcpDecision::Select {
            option_id: self.id.clone(),
            kind: self.kind,
        }
    }

    /// Fail closed for duplicate IDs, including collisions with unknown kinds.
    /// Keep unrelated, well-formed options available in their original order.
    pub fn parse(options: &[Value]) -> Vec<Self> {
        if options.len() > 64 {
            return Vec::new();
        }
        let mut counts = BTreeMap::new();
        for id in options.iter().filter_map(|opt| opt["optionId"].as_str()) {
            *counts.entry(id).or_insert(0) += 1;
        }
        options
            .iter()
            .filter_map(|option| {
                let id = option["optionId"].as_str()?;
                if counts.get(id) != Some(&1) || id.trim().is_empty() || !visible(id, 1024) {
                    return None;
                }
                let kind = serde_json::from_value(option["kind"].clone()).ok()?;
                let name = option["name"].as_str().unwrap_or_default();
                let description = option["description"].as_str().unwrap_or_default();
                if !visible(name, 1024) || !visible(description, 4096) {
                    return None;
                }
                Some(Self {
                    id: id.into(),
                    kind,
                    name: name.trim().to_owned(),
                    description: description.trim().to_owned(),
                })
            })
            .collect()
    }
}

fn visible(value: &str, max: usize) -> bool {
    value.len() <= max
        && !value.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Call, Role};
    use serde_json::json;

    #[test]
    fn acp_option_ids_are_opaque_unique_and_tied_to_the_submitted_kind() {
        let options = AcpPermissionOption::parse(&[
            json!({"kind":"allow_once","optionId":"id"}),
            json!({"kind":"allow_always","optionId":"id"}),
            json!({"kind":"reject_once","optionId":" "}),
            json!({"kind":"allow_once","optionId":"other"}),
            json!({"kind":"unknown","optionId":"other"}),
            json!({"kind":"allow_always","optionId":"bad","name":"A\u{202e}B"}),
            json!({"kind":"allow_always","optionId":"server","name":"Only server A"}),
            json!({"kind":"allow_always","optionId":"tool","name":"Only tool B"}),
            json!({"kind":"reject_once","optionId":"deny"}),
        ]);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].name, "Only server A");
        assert_eq!(options[1].name, "Only tool B");
        assert_eq!(AcpDecision::once(&options, true), AcpDecision::Cancel);
        assert_eq!(AcpDecision::once(&options, false), options[2].select());
        assert!(options[1].select().matches(&options));
        assert!(
            !AcpDecision::Select {
                kind: AcpPermissionKind::AllowOnce,
                option_id: "tool".into(),
            }
            .matches(&options)
        );
        assert!(
            !AcpDecision::Select {
                kind: AcpPermissionKind::AllowAlways,
                option_id: "id".into(),
            }
            .matches(&options)
        );
    }

    #[test]
    fn acp_legacy_never_guesses_a_scope() {
        let options = AcpPermissionOption::parse(&[
            json!({"kind":"allow_once","optionId":"a"}),
            json!({"kind":"allow_once","optionId":"b"}),
            json!({"kind":"reject_always","optionId":"none"}),
        ]);
        assert_eq!(AcpDecision::once(&options, true), AcpDecision::Cancel);
        assert_eq!(AcpDecision::once(&options, false), AcpDecision::Cancel);
    }

    #[test]
    fn acp_choice_wire_and_permissions_are_explicit() {
        for (kind, persistent) in [
            ("allow_once", false),
            ("reject_once", false),
            ("allow_always", true),
            ("reject_always", true),
        ] {
            let wire = json!({"method":"decide_acp","id":"gate",
                "choice":{"action":"select","kind":kind,"option_id":"target"}});
            let call: Call = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&call).unwrap(), wire);
            assert!(!Role::Viewer.permits(&call));
            assert!(!Role::Operator.permits(&call));
            assert_eq!(Role::Reviewer.permits(&call), !persistent);
            assert_eq!(Role::Maintainer.permits(&call), !persistent);
            assert!(Role::Admin.permits(&call));
        }
        assert!(
            serde_json::from_value::<Call>(json!({"method":"decide_acp","id":"gate",
            "choice":{"action":"select","option_id":"target"}}))
            .is_err()
        );
        assert!(
            serde_json::from_value::<Call>(json!({"method":"decide","id":"gate",
            "allow":true,"option_id":"target"}))
            .is_err()
        );
    }
}
