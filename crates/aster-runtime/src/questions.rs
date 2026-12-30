//! Translate session-bound, non-sensitive questions. The remote peer never
//! chooses Aster IDs, sees device credentials, or receives our internal form.
use aster_protocol::{Answers, Choice, Field, FieldKind, QuestionAction, QuestionForm, Task};
use aster_storage::Store;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema {
    #[serde(rename = "type")]
    kind: String,
    properties: BTreeMap<String, Property>,
    #[serde(default)]
    required: Vec<String>,
    #[serde(rename = "$schema")]
    _schema: Option<String>,
    #[serde(rename = "additionalProperties")]
    additional: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Property {
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    description: Option<String>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    min_length: Option<u32>,
    max_length: Option<u32>,
    min_items: Option<u32>,
    max_items: Option<u32>,
    #[serde(rename = "enum")]
    choices: Option<Vec<String>>,
    enum_names: Option<Vec<String>>,
    one_of: Option<Vec<Titled>>,
    items: Option<Items>,
    default: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Titled {
    #[serde(rename = "const")]
    value: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Items {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "enum")]
    choices: Option<Vec<String>>,
    #[serde(rename = "anyOf")]
    any_of: Option<Vec<Titled>>,
}

fn choices(
    values: Option<Vec<String>>,
    labels: Option<Vec<String>>,
    titled: Option<Vec<Titled>>,
) -> Option<Vec<Choice>> {
    match (values, labels, titled) {
        (Some(values), labels, None) if labels.as_ref().is_none_or(|l| l.len() == values.len()) => {
            Some(
                values
                    .into_iter()
                    .enumerate()
                    .map(|(i, value)| Choice {
                        label: labels
                            .as_ref()
                            .map_or_else(|| value.clone(), |l| l[i].clone()),
                        value,
                        hint: String::new(),
                    })
                    .collect(),
            )
        }
        (None, None, Some(titled)) => Some(
            titled
                .into_iter()
                .map(|v| Choice {
                    value: v.value,
                    label: v.title,
                    hint: String::new(),
                })
                .collect(),
        ),
        _ => None,
    }
}

impl Property {
    fn field(self, key: String, required: bool) -> Option<Field> {
        use FieldKind::*;
        let kind = match self.kind.as_str() {
            "string" if self.choices.is_some() || self.one_of.is_some() => Select,
            "string" => Text,
            "boolean" => Boolean,
            "integer" => Integer,
            "number" => Number,
            "array" => Multi,
            _ => return None,
        };
        if (kind != Select
            && (self.choices.is_some() || self.enum_names.is_some() || self.one_of.is_some()))
            || (kind != Multi
                && (self.items.is_some() || self.min_items.is_some() || self.max_items.is_some()))
            || (!matches!(kind, Integer | Number)
                && (self.minimum.is_some() || self.maximum.is_some()))
            || (kind != Text && (self.min_length.is_some() || self.max_length.is_some()))
        {
            return None;
        }
        let options = match kind {
            Select => choices(self.choices, self.enum_names, self.one_of)?,
            Multi => {
                let items = self.items?;
                if items.kind != "string" {
                    return None;
                }
                choices(items.choices, None, items.any_of)?
            }
            _ => vec![],
        };
        let initial = match (kind, self.default) {
            (_, None) => vec![],
            (Text | Select, Some(Value::String(s))) => vec![s],
            (Multi, Some(Value::Array(a))) => a
                .into_iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            (Boolean, Some(Value::Bool(b))) => vec![b.to_string()],
            (Integer | Number, Some(Value::Number(n))) => vec![n.to_string()],
            _ => return None,
        };
        Some(Field {
            label: self.title.unwrap_or_else(|| key.clone()),
            key,
            kind,
            description: self.description.unwrap_or_default(),
            required,
            options,
            free_text: false,
            initial,
            min: self
                .minimum
                .or(self.min_items.or(self.min_length).map(Into::into)),
            max: self
                .maximum
                .or(self.max_items.or(self.max_length).map(Into::into)),
        })
    }
}

fn parse_acp(params: &Value) -> Option<QuestionForm> {
    if params["mode"] != "form"
        || params.get("requestId").is_some()
        || params.get("url").is_some()
        || params.get("isSecret").is_some()
    {
        return None;
    }
    let schema: Schema = serde_json::from_value(params["requestedSchema"].clone()).ok()?;
    let required: BTreeSet<_> = schema.required.iter().collect();
    if schema.kind != "object"
        || schema.additional == Some(true)
        || required.len() != schema.required.len()
        || required.iter().any(|k| !schema.properties.contains_key(*k))
    {
        return None;
    }
    let mut fields = vec![];
    for (key, prop) in schema.properties {
        let needed = required.contains(&key);
        fields.push(prop.field(key, needed)?)
    }
    let form = QuestionForm {
        message: params["message"].as_str()?.into(),
        fields,
    };
    form.valid().then_some(form)
}

fn typed(form: &QuestionForm, values: &Answers) -> Option<Value> {
    let mut content = serde_json::Map::new();
    for field in &form.fields {
        let Some(list) = values.get(&field.key).filter(|v| !v.is_empty()) else {
            continue;
        };
        let first = &list[0];
        let value = match field.kind {
            FieldKind::Text | FieldKind::Select => json!(first),
            FieldKind::Multi => json!(list),
            FieldKind::Integer => json!(first.parse::<i64>().ok()?),
            FieldKind::Number => json!(first.parse::<f64>().ok()?),
            FieldKind::Boolean => json!(first.parse::<bool>().ok()?),
        };
        content.insert(field.key.clone(), value);
    }
    Some(Value::Object(content))
}

pub(super) async fn acp(db: &Store, task: &Task, params: &Value) -> Value {
    let Some(form) = parse_acp(params) else {
        return json!({"action":"decline"});
    };
    match db.ask(task, form.clone()).await {
        Ok((QuestionAction::Accept, values)) => match typed(&form, &values) {
            Some(content) => json!({"action":"accept","content":content}),
            None => json!({"action":"cancel"}),
        },
        Ok((action, _)) => json!({"action":action}),
        Err(_) => json!({"action":"cancel"}),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputQuestion {
    id: String,
    header: String,
    question: String,
    #[serde(default)]
    is_other: bool,
    #[serde(default)]
    is_secret: bool,
    options: Option<Vec<InputOption>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputOption {
    label: String,
    description: String,
}

fn parse_codex(params: &Value) -> Option<QuestionForm> {
    if params["isBlocking"] != true
        || params["itemId"]
            .as_str()
            .is_none_or(|s| s.is_empty() || s.len() > 1024)
    {
        return None;
    }
    let questions: Vec<InputQuestion> = serde_json::from_value(params["questions"].clone()).ok()?;
    let mut fields = Vec::new();
    for q in questions {
        if q.is_secret {
            return None;
        }
        let options: Vec<_> = q
            .options
            .unwrap_or_default()
            .into_iter()
            .map(|o| Choice {
                value: o.label.clone(),
                label: o.label,
                hint: o.description,
            })
            .collect();
        fields.push(Field {
            key: q.id,
            label: q.header,
            description: q.question,
            kind: if options.is_empty() {
                FieldKind::Text
            } else {
                FieldKind::Select
            },
            required: true,
            free_text: q.is_other && !options.is_empty(),
            options,
            initial: vec![],
            min: None,
            max: None,
        });
    }
    let form = QuestionForm {
        message: "请确认接下来的方向".into(),
        fields,
    };
    form.valid().then_some(form)
}

pub(super) async fn codex(db: &Store, task: &Task, params: &Value) -> Value {
    let mut answers = serde_json::Map::new();
    if let Some(form) = parse_codex(params)
        && let Ok((QuestionAction::Accept, values)) = db.ask(task, form).await
    {
        for (key, v) in values {
            answers.insert(key, json!({"answers":v}));
        }
    }
    json!({"answers":answers})
}
