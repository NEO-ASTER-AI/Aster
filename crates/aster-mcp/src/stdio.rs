use super::{BUDGET, FRAME, Message, Protocol, classify};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    program: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_file: Option<PathBuf>,
    #[serde(default)]
    pub(super) protocol: Protocol,
}

pub(super) struct Pipe {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    child: Child,
    remaining: usize,
}

impl Config {
    pub(super) fn new(
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        home: Option<PathBuf>,
        protocol: Protocol,
    ) -> Self {
        Self {
            program,
            args,
            cwd,
            home,
            env_file: None,
            protocol,
        }
    }
    pub(super) fn set_env_file(&mut self, path: PathBuf) {
        self.env_file = Some(path);
    }
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.program.is_absolute()
                && self.program.is_file()
                && self.cwd.is_absolute()
                && self.cwd.is_dir()
                && self.home.as_ref().is_none_or(|home| home.is_absolute()),
            "invalid MCP server configuration"
        );
        if let Some(file) = &self.env_file {
            let info = file.symlink_metadata()?;
            ensure!(
                file.is_absolute()
                    && info.is_file()
                    && !info.file_type().is_symlink()
                    && info.len() > 0
                    && info.len() <= 65536,
                "MCP needs an absolute, non-empty environment file within the size limit"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    info.permissions().mode() & 0o077 == 0,
                    "MCP environment file must be private to its owner"
                );
            }
        }
        Ok(())
    }
    fn environment(&self) -> Result<Vec<(String, String)>> {
        let Some(file) = &self.env_file else {
            return Ok(Vec::new());
        };
        let raw = std::fs::read_to_string(file)?;
        ensure!(raw.len() <= 65536, "MCP environment file too large");
        let values: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&raw).context("invalid MCP environment file")?;
        ensure!(values.len() <= 64, "too many MCP environment entries");
        let mut out = Vec::new();
        for (key, value) in values {
            ensure!(
                !key.is_empty()
                    && key.len() <= 128
                    && !key.contains('=')
                    && !key.contains('\0')
                    && !key.chars().any(char::is_control)
                    && key != "HOME"
                    && key != "npm_config_cache",
                "invalid MCP environment variable name"
            );
            ensure!(
                value.len() <= 8192 && !value.contains('\0'),
                "invalid MCP environment variable value"
            );
            out.push((key, value));
        }
        Ok(out)
    }
    pub(super) fn open(&self) -> Result<Pipe> {
        self.validate()?;
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "LANG",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(home) = &self.home {
            command.env("HOME", home);
            command.env("npm_config_cache", home.join("npm-cache"));
        }
        for (key, value) in self.environment()? {
            command.env(key, value);
        }
        let mut child = command.spawn()?;
        Ok(Pipe {
            input: child.stdin.take().context("stdin")?,
            output: BufReader::new(child.stdout.take().context("stdout")?),
            child,
            remaining: BUDGET,
        })
    }
}

impl Pipe {
    pub(super) async fn write(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message)?;
        ensure!(line.len() < FRAME, "MCP request too large");
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }

    pub(super) async fn ask(&mut self, request: Value, seq: u32, modern: bool) -> Result<Value> {
        self.write(request).await?;
        for _ in 0..128 {
            let mut line = Vec::new();
            let n = (&mut self.output)
                .take(self.remaining.min(FRAME) as u64)
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(
                line.last() == Some(&b'\n'),
                "invalid MCP frame or size limit"
            );
            self.remaining -= n;
            match classify(serde_json::from_slice(&line)?, seq, modern)? {
                Message::Result(value) => return Ok(value),
                Message::Respond(reply) => self.write(reply).await?,
                Message::Notification => {}
            }
        }
        bail!("too many notifications")
    }
    pub(super) async fn close(mut self) {
        drop(self.input);
        drop(self.output);
        if timeout(Duration::from_millis(350), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }
}
