//! Brand icons for agent harnesses, matched by agent id.

use cpui::{Bitmap, IconName, IconSource};
use std::sync::OnceLock;

static PI: OnceLock<Bitmap> = OnceLock::new();

/// The icon of the agent's harness in its brand colors, or a generic chip for an agent that is
/// not one of the registry's harnesses.
pub(crate) fn icon(agent: &str, dark: bool) -> IconSource {
    let Some(product) = aster_runtime::harness(agent.trim()).map(|harness| harness.product) else {
        return IconName::Cpu.into();
    };
    let vendor = match product {
        "pi" => {
            return PI
                .get_or_init(|| {
                    Bitmap::from_png(include_bytes!("../../../resources/agent-brands/pi.png"))
                        .expect("valid Pi icon")
                })
                .into();
        }
        "claude" => "claude",
        "codex" => "openai",
        "gemini" => "gemini",
        _ => return IconName::Cpu.into(),
    };
    crate::composer::model_icons::brand_icon(vendor, dark).unwrap_or_else(|| IconName::Cpu.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_registry_harness_has_a_brand_icon_and_others_get_the_generic_one() {
        for harness in aster_runtime::HARNESSES {
            for dark in [false, true] {
                let IconSource::Bitmap(bitmap) = icon(harness.id, dark) else {
                    panic!("{} has no brand icon", harness.id);
                };
                assert_eq!(bitmap.size(), (64, 64), "{}", harness.id);
            }
        }
        assert!(matches!(
            icon("local", false),
            IconSource::Named(IconName::Cpu)
        ));
        assert!(matches!(icon("", true), IconSource::Named(IconName::Cpu)));
    }
}
