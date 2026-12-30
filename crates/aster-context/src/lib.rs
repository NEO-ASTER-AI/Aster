//! Input validation shared by the headless server and native clients.
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{
    Attachment, AttachmentInput, MAX_ATTACHMENTS, MAX_FILE_BYTES, MAX_TEXT_BYTES,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::{io::Cursor, sync::LazyLock};

pub struct CheckedFile {
    pub info: Attachment,
    pub data: Vec<u8>,
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn prepare(name: String, bytes: &[u8]) -> Result<AttachmentInput> {
    validate_name(&name)?;
    ensure!(
        (1..=MAX_FILE_BYTES).contains(&bytes.len()),
        "file must be 1 byte to 4 MiB"
    );
    Ok(AttachmentInput {
        name,
        base64: STANDARD.encode(bytes),
        sha256: digest(bytes),
    })
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.len() <= 240
            && !matches!(name, "." | "..")
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(|c| c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')),
        "use a short file name without paths or control characters"
    );
    Ok(())
}

pub fn decode_image(raw: &[u8], format: ImageFormat) -> Result<image::DynamicImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(raw), format);
    reader.limits(limits);
    let (w, h) = ImageReader::with_format(Cursor::new(raw), format).into_dimensions()?;
    ensure!(
        u64::from(w) * u64::from(h) <= 16_777_216,
        "image exceeds 16 megapixels"
    );
    reader.decode().context("invalid image")
}

/// File names are for display only. All content types are determined from bytes.
pub fn check(inputs: Vec<AttachmentInput>) -> Result<Vec<CheckedFile>> {
    ensure!(inputs.len() <= MAX_ATTACHMENTS, "attach up to eight files");
    let mut bytes = 0;
    let mut text = 0;
    let mut checked = Vec::new();
    for input in inputs {
        validate_name(&input.name)?;
        ensure!(
            input.base64.len() <= MAX_FILE_BYTES.div_ceil(3) * 4,
            "attachment too large"
        );
        let data = STANDARD.decode(input.base64)?;
        bytes += data.len();
        ensure!(
            !data.is_empty() && bytes <= MAX_FILE_BYTES,
            "use non-empty files up to 4 MiB total"
        );
        ensure!(
            digest(&data) == input.sha256,
            "attachment checksum mismatch"
        );
        let mime = match image::guess_format(&data) {
            Ok(format @ (ImageFormat::Jpeg | ImageFormat::Png)) => {
                decode_image(&data, format)?;
                format.to_mime_type()
            }
            _ if std::str::from_utf8(&data).is_ok() && !data.contains(&0) => {
                text += data.len();
                ensure!(text <= MAX_TEXT_BYTES, "attach up to 256 KiB of text");
                "text/plain"
            }
            _ => bail!("expected UTF-8 text, JPEG or PNG"),
        };
        checked.push(CheckedFile {
            info: Attachment {
                name: input.name,
                mime: mime.into(),
                bytes: data.len(),
                sha256: input.sha256,
            },
            data,
        });
    }
    Ok(checked)
}

/// Reject common credential shapes. Not a guarantee that arbitrary free text is safe to share.
pub fn check_credentials(text: &str) -> Result<()> {
    static SENSITIVE: LazyLock<regex::RegexSet> = LazyLock::new(|| {
        regex::RegexSet::new([
        r"aster_[0-9a-fA-F]{64}",
        r"-----BEGIN [^-\r\n]*PRIVATE KEY-----",
        r"(?:gh[pousr]_|github_pat_|glpat-|xox[baprs]-|sk-|AIza|AKIA|ASIA)[\w-]{16,}",
        r"(?i)\bbearer\s+[\w./+-]{12,}",
        r#"(?i)(?:token|api[_-]?key|password|passwd|secret|authorization)["'\s]*[:=]\s*["']?\S{4,}"#,
        r"\beyJ[\w-]+\.[\w-]+\.[\w-]+",
        r"(?i)\b\w+://[^/\s:@]+:[^/\s@]+@",
    ]).expect("static credential patterns")
    });
    ensure!(
        !SENSITIVE.is_match(text),
        "remove credentials before sharing"
    );
    Ok(())
}

pub fn validate_memory(title: &str, text: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty()
            && title.len() <= 160
            && !title.chars().any(char::is_control)
            && !text.trim().is_empty()
            && text.len() <= 4096
            && !text.contains('\0'),
        "invalid note title or text"
    );
    check_credentials(&format!("{title}\n{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_paths_checksums_binary_and_excess() {
        for name in ["../x", "a/b", "C:\\private", "invoice\u{202e}txt", " ..\n"] {
            assert!(prepare(name.into(), b"x").is_err());
        }
        let mut file = prepare("A".into(), b"hello").unwrap();
        assert_eq!(
            check(vec![file.clone()]).unwrap()[0].info.mime,
            "text/plain"
        );
        assert!(check(vec![file.clone(); MAX_ATTACHMENTS + 1]).is_err());
        file.sha256.clear();
        assert!(check(vec![file]).is_err());
        for bytes in [
            vec![0, 42],
            vec![b'a'; MAX_TEXT_BYTES + 1],
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ] {
            assert!(check(vec![prepare("fake.png".into(), &bytes).unwrap()]).is_err());
        }
    }
    #[test]
    fn limits_and_sensitive_input() {
        validate_memory("Formatting", "Rust source should use rustfmt.").unwrap();
        for text in [
            "Authorization: Bearer abcdeabcde1234",
            "-----BEGIN PRIVATE KEY-----",
            "password=bogus_example",
            "https://user:example@host",
            "sk-123456789012345678901",
        ] {
            assert!(validate_memory("example", text).is_err());
        }
    }
}
