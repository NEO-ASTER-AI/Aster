//! Artifact data limits and independent password verification for published snapshots.
use anyhow::{Result, ensure};
use aster_protocol::{Format, Shape};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use std::num::NonZeroU32;

pub fn validate(format: Format, content: &str) -> Result<()> {
    ensure!(
        content.len() <= 1024 * 1024 && !content.contains('\0'),
        "expected UTF-8 artifact up to 1 MiB"
    );
    match format {
        Format::Sheet => {
            let mut reader = csv::ReaderBuilder::new()
                .has_headers(false)
                .from_reader(content.as_bytes());
            for (i, row) in reader.records().enumerate() {
                ensure!(i < 10000 && row?.len() <= 256, "sheet limit exceeded");
            }
        }
        Format::Canvas => {
            let shapes: Vec<Shape> = serde_json::from_str(content)?;
            ensure!(shapes.len() <= 1000, "too many shapes");
            for s in shapes {
                ensure!(
                    s.x >= 0.
                        && s.y >= 0.
                        && s.w > 0.
                        && s.h > 0.
                        && s.x + s.w <= 1.
                        && s.y + s.h <= 1.
                        && s.color <= 0xffffff,
                    "invalid normalized rectangle"
                );
            }
        }
        Format::Slides => ensure!(content.split("\n---\n").count() <= 256, "too many slides"),
        _ => (),
    }
    Ok(())
}

const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
pub fn derive(salt: &str, password: &str) -> Result<Vec<u8>> {
    ensure!(
        (12..=256).contains(&password.len()),
        "use a password of 12 to 256 bytes"
    );
    let mut result = vec![0; 32];
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        ITERATIONS,
        salt.as_bytes(),
        password.as_bytes(),
        &mut result,
    );
    Ok(result)
}
pub fn verify(salt: &str, password: &str, stored: &[u8]) -> Result<()> {
    ensure!(
        password.len() <= 256
            && pbkdf2::verify(
                PBKDF2_HMAC_SHA256,
                ITERATIONS,
                salt.as_bytes(),
                password.as_bytes(),
                stored
            )
            .is_ok(),
        "access denied"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_documents() {
        validate(Format::Sheet, "a,b\n1,2").unwrap();
        assert!(validate(Format::Sheet, "a,b\n1").is_err());
        assert!(
            validate(
                Format::Canvas,
                r#"[{"x":0.2,"y":0.1,"w":1,"h":1,"color":0}]"#
            )
            .is_err()
        );
        validate(
            Format::Canvas,
            r#"[{"x":0,"y":0,"w":0.8,"h":1,"color":123}]"#,
        )
        .unwrap();
        assert!(validate(Format::Text, &"x".repeat(1_048_577)).is_err());
    }
}
