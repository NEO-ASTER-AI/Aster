//! Brand icons for model families and matching by model identifier.

use cpui::{Bitmap, IconName, IconSource};
use std::sync::OnceLock;

struct Brand {
    key: &'static str,
    light_png: &'static [u8],
    dark_png: &'static [u8],
    light: OnceLock<Bitmap>,
    dark: OnceLock<Bitmap>,
}

const fn brand(key: &'static str, light_png: &'static [u8], dark_png: &'static [u8]) -> Brand {
    Brand {
        key,
        light_png,
        dark_png,
        light: OnceLock::new(),
        dark: OnceLock::new(),
    }
}

static BRANDS: [Brand; 25] = [
    brand(
        "openai",
        include_bytes!("../../../../resources/model-brands/openai-light.png"),
        include_bytes!("../../../../resources/model-brands/openai-dark.png"),
    ),
    brand(
        "claude",
        include_bytes!("../../../../resources/model-brands/claude.png"),
        include_bytes!("../../../../resources/model-brands/claude.png"),
    ),
    brand(
        "anthropic",
        include_bytes!("../../../../resources/model-brands/anthropic-light.png"),
        include_bytes!("../../../../resources/model-brands/anthropic-dark.png"),
    ),
    brand(
        "deepseek",
        include_bytes!("../../../../resources/model-brands/deepseek.png"),
        include_bytes!("../../../../resources/model-brands/deepseek.png"),
    ),
    brand(
        "kimi",
        include_bytes!("../../../../resources/model-brands/kimi-light.png"),
        include_bytes!("../../../../resources/model-brands/kimi-dark.png"),
    ),
    brand(
        "zhipu",
        include_bytes!("../../../../resources/model-brands/zhipu.png"),
        include_bytes!("../../../../resources/model-brands/zhipu.png"),
    ),
    brand(
        "qwen",
        include_bytes!("../../../../resources/model-brands/qwen.png"),
        include_bytes!("../../../../resources/model-brands/qwen.png"),
    ),
    brand(
        "minimax",
        include_bytes!("../../../../resources/model-brands/minimax.png"),
        include_bytes!("../../../../resources/model-brands/minimax.png"),
    ),
    brand(
        "hunyuan",
        include_bytes!("../../../../resources/model-brands/hunyuan.png"),
        include_bytes!("../../../../resources/model-brands/hunyuan.png"),
    ),
    brand(
        "gemini",
        include_bytes!("../../../../resources/model-brands/gemini.png"),
        include_bytes!("../../../../resources/model-brands/gemini.png"),
    ),
    brand(
        "mistral",
        include_bytes!("../../../../resources/model-brands/mistral.png"),
        include_bytes!("../../../../resources/model-brands/mistral.png"),
    ),
    brand(
        "grok",
        include_bytes!("../../../../resources/model-brands/grok-light.png"),
        include_bytes!("../../../../resources/model-brands/grok-dark.png"),
    ),
    brand(
        "meta",
        include_bytes!("../../../../resources/model-brands/meta.png"),
        include_bytes!("../../../../resources/model-brands/meta.png"),
    ),
    brand(
        "mimo",
        include_bytes!("../../../../resources/model-brands/mimo-light.png"),
        include_bytes!("../../../../resources/model-brands/mimo-dark.png"),
    ),
    brand(
        "stepfun",
        include_bytes!("../../../../resources/model-brands/stepfun.png"),
        include_bytes!("../../../../resources/model-brands/stepfun.png"),
    ),
    brand(
        "ark",
        include_bytes!("../../../../resources/model-brands/ark.png"),
        include_bytes!("../../../../resources/model-brands/ark.png"),
    ),
    brand(
        "qianfan",
        include_bytes!("../../../../resources/model-brands/qianfan.png"),
        include_bytes!("../../../../resources/model-brands/qianfan.png"),
    ),
    brand(
        "alibaba",
        include_bytes!("../../../../resources/model-brands/alibaba.png"),
        include_bytes!("../../../../resources/model-brands/alibaba.png"),
    ),
    brand(
        "cohere",
        include_bytes!("../../../../resources/model-brands/cohere.png"),
        include_bytes!("../../../../resources/model-brands/cohere.png"),
    ),
    brand(
        "yi",
        include_bytes!("../../../../resources/model-brands/yi-light.png"),
        include_bytes!("../../../../resources/model-brands/yi-dark.png"),
    ),
    brand(
        "ling",
        include_bytes!("../../../../resources/model-brands/ling.png"),
        include_bytes!("../../../../resources/model-brands/ling.png"),
    ),
    brand(
        "longcat",
        include_bytes!("../../../../resources/model-brands/longcat-light.png"),
        include_bytes!("../../../../resources/model-brands/longcat-dark.png"),
    ),
    brand(
        "baichuan",
        include_bytes!("../../../../resources/model-brands/baichuan.png"),
        include_bytes!("../../../../resources/model-brands/baichuan.png"),
    ),
    brand(
        "perplexity",
        include_bytes!("../../../../resources/model-brands/perplexity.png"),
        include_bytes!("../../../../resources/model-brands/perplexity.png"),
    ),
    brand(
        "microsoft",
        include_bytes!("../../../../resources/model-brands/microsoft.png"),
        include_bytes!("../../../../resources/model-brands/microsoft.png"),
    ),
];

fn is_openai_o_series(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('o') else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(chars.next(), Some('1'..='9')) && chars.next().is_none_or(|c| c == '-' || c == '.')
}

fn is_hunyuan(s: &str) -> bool {
    if s.starts_with("hunyuan") {
        return true;
    }
    let Some(rest) = s.strip_prefix("hy") else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    rest.chars().next().is_some_and(|c| c.is_ascii_digit())
        || [
            "flash",
            "turbo",
            "pro",
            "lite",
            "vision",
            "large",
            "mini",
            "reasoning",
            "think",
        ]
        .iter()
        .any(|word| rest.starts_with(word))
}

fn is_wan(s: &str) -> bool {
    s.starts_with("wanx")
        || s.strip_prefix("wan")
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit())
}

fn segment_brand(segment: &str) -> Option<&'static str> {
    let s = segment.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s.starts_with("gpt")
        || s.starts_with("chatgpt")
        || s.starts_with("codex")
        || s.starts_with("whisper")
        || is_openai_o_series(&s)
    {
        return Some("openai");
    }
    if s.starts_with("claude") {
        return Some("claude");
    }
    if s.starts_with("anthropic") {
        return Some("anthropic");
    }
    if s.starts_with("gemini")
        || s.starts_with("gemma")
        || s.starts_with("imagen")
        || s.starts_with("veo")
    {
        return Some("gemini");
    }
    if s.starts_with("qwen") || s.starts_with("qwq") || s.starts_with("qvq") {
        return Some("qwen");
    }
    if s.starts_with("grok") {
        return Some("grok");
    }
    if s.starts_with("glm") || s.starts_with("chatglm") || s.starts_with("zhipu") {
        return Some("zhipu");
    }
    if s.starts_with("deepseek") {
        return Some("deepseek");
    }
    if s.starts_with("kimi") || s.starts_with("moonshot") {
        return Some("kimi");
    }
    if s.starts_with("minimax") || s.starts_with("abab") {
        return Some("minimax");
    }
    if s.starts_with("mistral")
        || s.starts_with("mixtral")
        || s.starts_with("codestral")
        || s.starts_with("pixtral")
        || s.starts_with("ministral")
        || s.starts_with("devstral")
    {
        return Some("mistral");
    }
    if s.starts_with("llama") || s.starts_with("codellama") {
        return Some("meta");
    }
    if s.starts_with("doubao") || s.starts_with("seedance") || s.starts_with("seedream") {
        return Some("ark");
    }
    if is_hunyuan(&s) {
        return Some("hunyuan");
    }
    if s.starts_with("ernie") || s.starts_with("wenxin") {
        return Some("qianfan");
    }
    if s.starts_with("stepfun") || s.starts_with("step-") {
        return Some("stepfun");
    }
    if s.starts_with("mimo") {
        return Some("mimo");
    }
    if s.starts_with("baichuan") {
        return Some("baichuan");
    }
    if s == "yi" || s.starts_with("yi-") {
        return Some("yi");
    }
    if s.starts_with("ling-") || s.starts_with("bailing-") {
        return Some("ling");
    }
    if s.starts_with("longcat") {
        return Some("longcat");
    }
    if s.starts_with("command") || s.starts_with("c4ai-") {
        return Some("cohere");
    }
    if s.starts_with("phi-")
        || s.starts_with("phi_")
        || s.strip_prefix("phi")
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_ascii_digit())
        || s.starts_with("mai-")
    {
        return Some("microsoft");
    }
    if s.starts_with("sonar") || s.starts_with("pplx") || s.starts_with("perplexity") {
        return Some("perplexity");
    }
    if is_wan(&s) {
        return Some("alibaba");
    }
    None
}

fn segment_brand_or_tag(segment: &str) -> Option<&'static str> {
    if let Some(key) = segment_brand(segment) {
        return Some(key);
    }
    segment
        .split_once(':')
        .and_then(|(_, tag)| segment_brand(tag))
}

fn model_brand(model: &str, display_name: &str) -> Option<&'static str> {
    let parts: Vec<&str> = model.split('/').filter(|part| !part.is_empty()).collect();
    if let Some(last) = parts.last()
        && let Some(key) = segment_brand_or_tag(last)
    {
        return Some(key);
    }
    for part in parts.iter().rev().skip(1) {
        if matches!(*part, "gateway" | "auto" | "group" | "model" | "models")
            || matches!(*part, "v1" | "v2")
        {
            continue;
        }
        if let Some(key) = segment_brand_or_tag(part) {
            return Some(key);
        }
    }
    segment_brand(display_name)
}

/// The icon of a bundled brand by its key, or `None` when no icon has that key.
pub(crate) fn brand_icon(key: &str, dark: bool) -> Option<IconSource> {
    let brand = BRANDS.iter().find(|brand| brand.key == key)?;
    let bitmap = if dark {
        brand
            .dark
            .get_or_init(|| Bitmap::from_png(brand.dark_png).expect("valid dark brand icon"))
    } else {
        brand
            .light
            .get_or_init(|| Bitmap::from_png(brand.light_png).expect("valid light brand icon"))
    };
    Some(bitmap.into())
}

pub(crate) fn icon(model: &str, display_name: &str, dark: bool) -> IconSource {
    model_brand(model, display_name)
        .and_then(|key| brand_icon(key, dark))
        .unwrap_or_else(|| IconName::Cpu.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_pi_gateway_models_to_their_model_family_not_the_gateway() {
        let cases = [
            (
                "magpie/gateway/auto/deepseek-v4.1-flash",
                "DeepSeek V4.1 Flash",
                Some("deepseek"),
            ),
            (
                "magpie/gateway/auto/glm-5.3-flash",
                "GLM-5.3-Flash",
                Some("zhipu"),
            ),
            ("magpie/gateway/auto/glm-5.4", "GLM-5.4", Some("zhipu")),
            (
                "magpie/gateway/auto/kimi-k3.1-pro",
                "Kimi K3.1 Pro",
                Some("kimi"),
            ),
            (
                "magpie/gateway/auto/kimi-k3.2-flash",
                "Kimi K3.2 Flash",
                Some("kimi"),
            ),
            (
                "magpie/gateway/auto/gpt-6-luna",
                "GPT-6 Luna",
                Some("openai"),
            ),
            (
                "magpie/gateway/auto/gpt-6.3-astra",
                "GPT-6.3 Astra",
                Some("openai"),
            ),
            ("magpie/gateway/group/qwen4-max", "qwen4-max", Some("qwen")),
            (
                "magpie/gateway/auto/minimax-m4",
                "MiniMax-M4",
                Some("minimax"),
            ),
            (
                "magpie/gateway/auto/hy4.1-flash",
                "Hy4.1 flash",
                Some("hunyuan"),
            ),
            (
                "magpie/gateway/auto/agnes-3.0-flash",
                "Agnes 3.0 Flash",
                None,
            ),
            (
                "anthropic/claude-sonnet-4-5",
                "Claude Sonnet",
                Some("claude"),
            ),
            ("gemini-2.5-pro", "Gemini 2.5 Pro", Some("gemini")),
            ("ollama/qwen2.5:7b", "Qwen 2.5", Some("qwen")),
        ];
        for (model, name, expected) in cases {
            assert_eq!(model_brand(model, name), expected, "{model}");
        }
        // Opaque route ids still fall back to the display name's family.
        assert_eq!(
            model_brand("gateway/auto/custom-alias", "Kimi K3.2 Flash"),
            Some("kimi")
        );
    }

    #[test]
    fn every_mapped_brand_has_decodable_light_and_dark_bitmaps() {
        let probe_names = [
            "gpt-4o",
            "claude-3",
            "anthropic/model-1",
            "gemini-pro",
            "qwen-max",
            "grok-3",
            "glm-4",
            "deepseek-chat",
            "kimi-k2",
            "minimax-m1",
            "mistral-large",
            "llama-3",
            "doubao-pro",
            "hunyuan-turbo",
            "ernie-4",
            "step-2",
            "mimo-7b",
            "baichuan-4",
            "yi-large",
            "ling-1",
            "longcat-flash",
            "command-r",
            "phi-4",
            "sonar-pro",
            "wanx-v1",
        ];
        let mut seen = std::collections::BTreeSet::new();
        for name in probe_names {
            let key = model_brand(name, "").expect("brand key");
            let brand = BRANDS
                .iter()
                .find(|b| b.key == key)
                .expect("brand asset entry");
            assert_eq!(
                brand
                    .light
                    .get_or_init(|| Bitmap::from_png(brand.light_png).expect("png"))
                    .size(),
                (64, 64)
            );
            assert_eq!(
                brand
                    .dark
                    .get_or_init(|| Bitmap::from_png(brand.dark_png).expect("png"))
                    .size(),
                (64, 64)
            );
            seen.insert(key);
        }
        assert_eq!(seen.len(), BRANDS.len(), "every bundled brand is reachable");
        assert!(matches!(
            icon("unknown-family", "Agnes 3.0 Flash", false),
            IconSource::Named(IconName::Cpu)
        ));
        assert!(matches!(
            icon("deepseek-chat", "", false),
            IconSource::Bitmap(_)
        ));
    }
}
