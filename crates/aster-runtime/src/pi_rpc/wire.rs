//! Pi RPC uses strict LF-delimited JSON records in both directions. CRLF is
//! accepted on input, and Unicode line separators stay inside JSON strings.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

const FRAME: usize = 16 * 1024 * 1024;
const STREAM: usize = 128 * 1024 * 1024;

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
            partial: Vec::new(),
            received: 0,
        }
    }

    pub async fn send(&mut self, packet: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&packet)?;
        ensure!(line.len() < FRAME, "Pi request is too large");
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }

    // A steering or dialog wake can cancel select! halfway through a frame.
    // Both the partial bytes and the frame budget survive the next read.
    pub async fn receive(&mut self) -> Result<Value> {
        let budget = FRAME.saturating_sub(self.partial.len());
        ensure!(budget > 0, "Pi frame exceeded the size limit");
        let n = (&mut self.output)
            .take(budget as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        if n == 0 {
            if self.partial.is_empty() {
                bail!("Pi exited without settling");
            }
            bail!("Pi exited without settling (incomplete frame)");
        }
        ensure!(
            self.partial.last() == Some(&b'\n'),
            "Pi frame exceeded the size limit"
        );
        self.received += self.partial.len();
        ensure!(self.received <= STREAM, "Pi stream exceeded the size limit");
        let mut line = &self.partial[..self.partial.len() - 1];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        let value: Value = serde_json::from_slice(line).context("invalid Pi JSON frame")?;
        self.partial.clear();
        ensure!(value.is_object(), "invalid Pi message");
        Ok(value)
    }
}
