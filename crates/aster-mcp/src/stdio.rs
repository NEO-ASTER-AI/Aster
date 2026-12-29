use super::{BUDGET, FRAME, Message, Protocol, classify};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    program: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    cwd: PathBuf,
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
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.program.is_absolute()
                && self.program.is_file()
                && self.cwd.is_absolute()
                && self.cwd.is_dir(),
            "invalid MCP server configuration"
        );
        Ok(())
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
