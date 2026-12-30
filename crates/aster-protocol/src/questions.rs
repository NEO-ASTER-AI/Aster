//! Shared non-secret form vocabulary. Keys and option values are stable wire
//! identifiers. Labels are for display and must never be used as field keys.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Answers = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAction {
    Accept,
    Decline,
    Cancel,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Boolean,
    Integer,
    Number,
    Select,
    Multi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: FieldKind,
    pub required: bool,
    pub free_text: bool,
    pub options: Vec<Choice>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub initial: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionForm {
    pub message: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentQuestion {
    pub id: String,
    #[serde(default)]
    pub agent: String,
    pub form: QuestionForm,
    pub state: String,
}

fn safe(value: &str, limit: usize) -> bool {
    value.len() <= limit
        && !value.chars().any(|ch| {
            (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
                || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

fn sensitive(value: &str) -> bool {
    let key: String = value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    [
        "password",
        "passwd",
        "secret",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "privatekey",
        "recoverycode",
        "credential",
        "creditcard",
        "cvv",
        "authorizationcode",
        "onetimecode",
        "密码",
        "口令",
        "私钥",
        "密钥",
        "访问令牌",
        "验证码",
        "支付卡",
        "银行卡",
        "恢复码",
    ]
    .iter()
    .any(|word| key.contains(word))
}

impl Field {
    fn in_range(&self, v: f64) -> bool {
        v.is_finite() && self.min.is_none_or(|min| v >= min) && self.max.is_none_or(|max| v <= max)
    }

    pub fn accepts(&self, values: &[String]) -> bool {
        if values.is_empty() {
            return !self.required;
        }
        if values.len() > 32 || (self.kind != FieldKind::Multi && values.len() != 1) {
            return false;
        }
        let mut seen = BTreeSet::new();
        if !values
            .iter()
            .all(|v| safe(v, 4096) && !v.trim().is_empty() && seen.insert(v))
        {
            return false;
        }
        let first = &values[0];
        match self.kind {
            FieldKind::Text => self.in_range(first.chars().count() as f64),
            FieldKind::Integer => first.parse::<i64>().is_ok_and(|v| {
                v.unsigned_abs() <= 9_007_199_254_740_991 && self.in_range(v as f64)
            }),
            FieldKind::Number => first.parse::<f64>().is_ok_and(|v| self.in_range(v)),
            FieldKind::Boolean => matches!(first.as_str(), "true" | "false"),
            FieldKind::Select | FieldKind::Multi => {
                self.in_range(values.len() as f64)
                    && values
                        .iter()
                        .all(|v| self.free_text || self.options.iter().any(|o| o.value == *v))
            }
        }
    }

    fn valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        !self.key.trim().is_empty()
            && !matches!(self.key.as_str(), "__proto__" | "constructor" | "prototype")
            && safe(&self.key, 128)
            && !self.key.chars().any(char::is_control)
            && !self.label.trim().is_empty()
            && safe(&self.label, 1024)
            && safe(&self.description, 2048)
            && ![&self.key, &self.label, &self.description]
                .iter()
                .any(|s| sensitive(s))
            && self.min.is_none_or(f64::is_finite)
            && self.max.is_none_or(f64::is_finite)
            && self.min.zip(self.max).is_none_or(|(a, b)| a <= b)
            && self.min.is_none_or(|n| match self.kind {
                FieldKind::Text => (0.0..=4096.0).contains(&n),
                FieldKind::Multi => (0.0..=self.options.len() as f64).contains(&n),
                _ => true,
            })
            && !(self.required
                && matches!(self.kind, FieldKind::Multi | FieldKind::Text)
                && self.max == Some(0.0))
            && (!self.free_text || self.kind == FieldKind::Select)
            && (matches!(self.kind, FieldKind::Select | FieldKind::Multi)
                == !self.options.is_empty())
            && self.options.len() <= 32
            && self.options.iter().all(|o| {
                !o.value.trim().is_empty()
                    && !o.label.trim().is_empty()
                    && safe(&o.value, 512)
                    && safe(&o.label, 512)
                    && safe(&o.hint, 1024)
                    && ![&o.value, &o.label, &o.hint].iter().any(|s| sensitive(s))
                    && seen.insert(&o.value)
            })
            && (self.initial.is_empty() || self.accepts(&self.initial))
    }
}

impl QuestionForm {
    pub fn valid(&self) -> bool {
        let mut keys = BTreeSet::new();
        !self.message.trim().is_empty()
            && safe(&self.message, 4096)
            && !sensitive(&self.message)
            && (1..=16).contains(&self.fields.len())
            && self.fields.iter().all(|f| keys.insert(&f.key) && f.valid())
            && serde_json::to_vec(self).is_ok_and(|v| v.len() <= 32768)
    }
    pub fn accepts(&self, action: QuestionAction, values: &Answers) -> bool {
        if action != QuestionAction::Accept {
            return values.is_empty();
        }
        values
            .keys()
            .all(|key| self.fields.iter().any(|f| &f.key == key))
            && self
                .fields
                .iter()
                .all(|f| f.accepts(values.get(&f.key).map_or(&[], Vec::as_slice)))
            && serde_json::to_vec(values).is_ok_and(|v| v.len() <= 16384)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single() -> Field {
        Field {
            key: "choice".into(),
            label: "Scope".into(),
            description: String::new(),
            kind: FieldKind::Select,
            required: true,
            free_text: false,
            options: vec![Choice {
                value: "docs".into(),
                label: "README".into(),
                hint: String::new(),
            }],
            initial: vec!["docs".into()],
            min: None,
            max: None,
        }
    }

    #[test]
    fn stable_ids_and_bounded_input() {
        let mut f = single();
        assert!(f.valid() && f.accepts(&["docs".into()]));
        assert!(!f.accepts(&["README".into()]));
        f.free_text = true;
        assert!(f.accepts(&["other".into()]));
        let huge = "a".repeat(4097);
        assert!(!f.accepts(&[huge]));
        f.options.push(f.options[0].clone());
        assert!(!f.valid());
    }

    #[test]
    fn malformed_or_sensitive_form_is_refused_as_a_whole() {
        let mut form = QuestionForm {
            message: "Confirm".into(),
            fields: vec![single()],
        };
        assert!(form.valid());
        for secret in ["API key", "访问令牌", "Pass_word", "\u{202e}Input"] {
            form.fields[0].description = secret.into();
            assert!(!form.valid());
        }
        form.fields[0].description.clear();
        form.fields.push(single());
        assert!(!form.valid());
    }
}
