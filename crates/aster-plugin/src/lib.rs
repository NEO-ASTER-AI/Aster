//! Installable, offline text filters for the desktop. Only the selected
//! package and explicitly supplied text enter an invocation.
#![forbid(unsafe_code)]
mod registry;
mod sandbox;
pub use registry::Registry;

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sandbox::Guest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

pub const MAX_INPUT: usize = 64 * 1024;
pub const MAX_OUTPUT: usize = 3 * MAX_INPUT;
const MAX_PACKAGE: usize = 768 * 1024;
const MAX_MODULE: usize = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    abi: u32,
    id: String,
    version: u32,
    name: String,
    description: String,
    wasm: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub version: u32,
    pub name: String,
    pub description: String,
    pub digest: String,
    pub size: usize,
}

pub struct Package {
    meta: Entry,
    bytes: Vec<u8>,
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

fn readable(value: &str, length: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= length
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

impl Package {
    fn from_envelope(envelope: Envelope) -> Result<Self> {
        ensure!(
            envelope.abi == 1 && envelope.version != 0,
            "插件版本或接口版本无效"
        );
        ensure!(
            valid_id(&envelope.id),
            "插件标识只能使用小写字母、数字、短横线和下划线"
        );
        ensure!(
            readable(&envelope.name, 128) && readable(&envelope.description, 1024),
            "插件名称或说明无效"
        );
        let bytes = STANDARD.decode(&envelope.wasm).context("无效的插件编码")?;
        ensure!(
            bytes.len() <= MAX_MODULE && bytes.starts_with(b"\0asm"),
            "模块格式无效或超过 512 KiB"
        );
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&envelope)?));
        let meta = Entry {
            id: envelope.id,
            version: envelope.version,
            name: envelope.name,
            description: envelope.description,
            digest,
            size: bytes.len(),
        };
        Ok(Self { meta, bytes })
    }

    fn read(path: &Path) -> Result<Self> {
        let info = fs::symlink_metadata(path).context("无法读取插件文件")?;
        ensure!(
            info.file_type().is_file() && info.len() <= MAX_PACKAGE as u64,
            "请选择不超过 768 KiB 的插件文件"
        );
        let mut data = Vec::new();
        fs::File::open(path)?
            .take(MAX_PACKAGE as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= MAX_PACKAGE, "插件包超过 768 KiB");
        Self::from_envelope(serde_json::from_slice(&data).context("插件清单格式错误")?)
    }

    pub fn inspect(path: &Path) -> Result<Self> {
        let package = Self::read(path)?;
        Guest::prepare(&package.bytes)?;
        Ok(package)
    }

    pub fn example() -> Self {
        Self::from_envelope(Envelope {
            abi: 1,
            id: "aster-markdown-quote".into(),
            version: 1,
            name: "Markdown 引用".into(),
            description: "给选定文本的每一行加上引用标记，保留换行和原文。".into(),
            wasm: STANDARD.encode(include_bytes!(concat!(env!("OUT_DIR"), "/quote.wasm"))),
        })
        .expect("built-in plugin metadata")
    }

    pub fn entry(&self) -> &Entry {
        &self.meta
    }

    pub fn encode(&self) -> Vec<u8> {
        let env = Envelope {
            abi: 1,
            id: self.meta.id.clone(),
            version: self.meta.version,
            name: self.meta.name.clone(),
            description: self.meta.description.clone(),
            wasm: STANDARD.encode(&self.bytes),
        };
        serde_json::to_vec_pretty(&env).expect("plain plugin metadata")
    }

    fn run(&self, input: &str) -> Result<String> {
        Guest::prepare(&self.bytes)?.apply(input)
    }
}

#[cfg(test)]
mod tests;
