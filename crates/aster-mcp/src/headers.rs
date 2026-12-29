//! MCP 2026-07-28 request metadata. Only literal object-property chains
//! are addressable. Never turn a user-controlled name into an HTTP header.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::collections::HashSet;

pub(super) fn encode(value: &str) -> Result<HeaderValue> {
    let needs_encoding = value.trim() != value
        || (value.starts_with("=?base64?") && value.ends_with("?="))
        || !value.bytes().all(|v| matches!(v, b'\t' | b' '..=b'~'));
    let mut header = if needs_encoding {
        HeaderValue::from_str(&format!("=?base64?{}?=", STANDARD.encode(value)))?
    } else {
        HeaderValue::from_str(value)?
    };
    header.set_sensitive(true);
    Ok(header)
}

#[derive(Default)]
struct Parameters {
    names: HashSet<HeaderName>,
    map: HeaderMap,
    bytes: usize,
}

impl Parameters {
    fn visit(
        &mut self,
        schema: &Value,
        arg: Option<&Value>,
        reachable: bool,
        root: bool,
    ) -> Result<()> {
        if let Some(items) = schema.as_array() {
            for item in items {
                self.visit(item, None, false, false)?;
            }
        }
        let Some(node) = schema.as_object() else {
            return Ok(());
        };
        if let Some(name) = node.get("x-mcp-header") {
            let raw = name.as_str().context("invalid MCP header name")?;
            ensure!(
                reachable && !root && !raw.is_empty() && raw.len() <= 128,
                "invalid MCP header path"
            );
            let name = HeaderName::from_bytes(format!("Mcp-Param-{raw}").as_bytes())?;
            ensure!(
                self.names.len() < 32 && self.names.insert(name.clone()),
                "invalid MCP parameter headers"
            );
            let kind = schema["type"]
                .as_str()
                .context("missing MCP parameter type")?;
            ensure!(
                matches!(kind, "integer" | "string" | "boolean"),
                "invalid MCP parameter type"
            );
            if let Some(arg) = arg {
                let text = match kind {
                    "integer" => arg
                        .as_i64()
                        .filter(|v| v.unsigned_abs() <= 9_007_199_254_740_991)
                        .context("MCP header integer is out of range")?
                        .to_string(),
                    "boolean" => arg.as_bool().context("invalid boolean")?.to_string(),
                    _ => arg.as_str().context("invalid text")?.to_string(),
                };
                let value = encode(&text)?;
                self.bytes += name.as_str().len() + value.len() + 4;
                ensure!(self.bytes <= 8192, "MCP parameter headers too large");
                self.map.insert(name, value);
            }
        }
        for (key, sub) in node {
            if key == "properties"
                && let Some(properties) = sub.as_object()
            {
                for (name, child) in properties {
                    self.visit(child, arg.and_then(|obj| obj.get(name)), reachable, false)?;
                }
            } else if sub.is_object() || sub.is_array() {
                self.visit(sub, None, false, false)?;
            }
        }
        Ok(())
    }
}

pub(super) fn parameters(schema: &Value, args: Option<&Value>) -> Result<HeaderMap> {
    let mut headers = Parameters::default();
    headers.visit(schema, args, true, true)?;
    Ok(headers.map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_values_and_explicit_properties_only() {
        let schema = json!({"type":"object","properties":{
            "group":{"type":"object","properties":{"region":{"type":"string","x-mcp-header":"Zone"}}},
            "id":{"type":"integer","x-mcp-header":"Id"},
            "item":{"type":"boolean","x-mcp-header":"Present"}
        }});
        let args = json!({"id":-7,"group":{"region":"Hello, 世界"},"key":"hidden"});
        let map = parameters(&schema, Some(&args)).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["mcp-param-zone"], "=?base64?SGVsbG8sIOS4lueVjA==?=");
        assert!(map["mcp-param-zone"].is_sensitive());
        assert_eq!(map["mcp-param-id"], "-7");
        assert!(parameters(&schema, Some(&json!({"id":9_007_199_254_740_992_i64}))).is_err());
        for raw in [" padded ", "=?base64?abcd?=", "a\r\nb", "hi\u{7f}"] {
            let encoded = encode(raw).unwrap();
            assert_ne!(encoded, raw);
            assert!(encoded.as_bytes().starts_with(b"=?base64?"));
        }
    }

    #[test]
    fn invalid_annotation_is_not_a_header() {
        for schema in [
            json!({"properties":{"a":{"x-mcp-header":"Foo","type":"string"},"b":{"x-mcp-header":"foo","type":"string"}}}),
            json!({"properties":{"a":{"x-mcp-header":"a:b","type":"string"}}}),
            json!({"properties":{"a":{"x-mcp-header":"a","type":"number"}}}),
            json!({"allOf":[{"properties":{"a":{"x-mcp-header":"a","type":"string"}}}]}),
            json!({"items":{"x-mcp-header":"a","type":"string"}}),
        ] {
            assert!(parameters(&schema, None).is_err());
        }
    }
}
