//! Decode UTF-8 Server-Sent Events incrementally, including split CRLF and
//! multi-line data. HTTP enforces a second cumulative budget across requests.
use super::FRAME;
use anyhow::{Result, ensure};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
    cr: bool,
    started: bool,
}

impl Events {
    pub(super) fn push(&mut self, byte: u8) -> Result<Option<Value>> {
        if std::mem::take(&mut self.cr) && byte == b'\n' {
            return Ok(None);
        }
        if !matches!(byte, b'\r' | b'\n') {
            ensure!(self.line.len() < FRAME, "MCP stream line too long");
            self.line.push(byte);
            return Ok(None);
        }
        self.cr = byte == b'\r';
        let mut line = self.line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            self.line.clear();
            if !self.data.is_empty() {
                self.data.pop();
                if !self.data.is_empty() {
                    let message = serde_json::from_slice(&self.data)?;
                    self.data.clear();
                    return Ok(Some(message));
                }
            }
        } else {
            if let Some(raw) = line
                .strip_prefix(b"data:")
                .or_else(|| (line == b"data").then_some(&[][..]))
            {
                let value = raw.strip_prefix(b" ").unwrap_or(raw);
                ensure!(self.data.len() + value.len() < FRAME, "MCP event too large");
                self.data.extend_from_slice(value);
                self.data.push(b'\n');
            }
            self.line.clear();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_keepalive_crlf_multiline_and_non_ascii() {
        let stream = "\u{feff}: ready\r\nid: before\r\ndata:\r\n\r\nretry: 400\n\nevent: message\rdata: {\"x\":\rdata:\"茶\"}\r\rdata: 42\n\n";
        let mut events = Events::default();
        let data: Vec<_> = stream
            .bytes()
            .filter_map(|v| events.push(v).unwrap())
            .collect();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0]["x"], "茶");
        assert_eq!(data[1], 42);
    }

    #[test]
    fn frame_and_line_limits() {
        let mut events = Events {
            line: vec![b'a'; FRAME],
            ..Default::default()
        };
        assert!(events.push(b'z').is_err());
        let mut events = Events {
            line: b"data: 0".to_vec(),
            data: vec![b' '; FRAME - 1],
            ..Default::default()
        };
        assert!(events.push(b'\n').is_err());
    }
}
