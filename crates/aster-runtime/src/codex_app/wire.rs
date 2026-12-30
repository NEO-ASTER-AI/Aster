//! Codex v2 uses newline-delimited messages without a JSON-RPC version field.
use anyhow::{Result, ensure};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

const FRAME: usize = 8 * 1024 * 1024;
const STREAM: usize = 64 * 1024 * 1024;

pub(super) struct Transport {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    partial: Vec<u8>,
    received: usize,
}

impl Transport {
    pub fn new(input: ChildStdin, output: ChildStdout) -> Self {
        Self {
            input,
            output: BufReader::new(output),
            partial: vec![],
            received: 0,
        }
    }

    pub async fn send(&mut self, packet: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&packet)?;
        ensure!(line.len() < FRAME, "Codex request is too large");
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }

    // A steering signal can win select! halfway through a notification.
    // Keep both the bytes and the remaining budget across the next read.
    pub async fn receive(&mut self) -> Result<Value> {
        let budget = FRAME.saturating_sub(self.partial.len()) as u64;
        (&mut self.output)
            .take(budget)
            .read_until(b'\n', &mut self.partial)
            .await?;
        self.received += self.partial.len();
        ensure!(
            self.partial.last() == Some(&b'\n') && self.received <= STREAM,
            "Codex stream closed or exceeded the response limit"
        );
        let value: Value = serde_json::from_slice(&self.partial)?;
        self.partial.clear();
        ensure!(value.is_object(), "invalid Codex message");
        Ok(value)
    }
}
