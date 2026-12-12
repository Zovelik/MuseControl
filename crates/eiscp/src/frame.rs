//! Encoding and decoding of eISCP frames.

use crate::{Error, Result};

const MAGIC: &[u8; 4] = b"ISCP";
const HEADER_LEN: usize = 16;
/// Safety limit: no genuine frame comes close (NJA cover art is sent in chunks).
const MAX_DATA_LEN: usize = 1 << 20;

/// An ISCP message: unit type (`1` for a receiver, `x` for "all" in discovery),
/// 3-character command and parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub unit: char,
    pub command: String,
    pub param: String,
}

impl Message {
    /// Builds a message for a receiver (`!1`), for example `Message::new("MVL", "QSTN")`.
    pub fn new(command: &str, param: &str) -> Self {
        Self {
            unit: '1',
            command: command.to_owned(),
            param: param.to_owned(),
        }
    }

    /// Parses a command written in one piece, such as `MVLQSTN` or `!1PWR01`.
    pub fn parse_compact(text: &str) -> Result<Self> {
        let t = text.trim();
        let (unit, body) = match t.strip_prefix('!') {
            Some(rest) => {
                let mut chars = rest.chars();
                let unit = chars.next().ok_or_else(|| Error::BadFrame(t.into()))?;
                (unit, chars.as_str())
            }
            None => ('1', t),
        };
        if body.len() < 3 || !body.is_char_boundary(3) {
            return Err(Error::BadFrame(format!("command too short: {t:?}")));
        }
        Ok(Self {
            unit,
            command: body[..3].to_owned(),
            param: body[3..].to_owned(),
        })
    }

    /// The ISCP text without end of line, for example `!1MVL28`.
    pub fn to_iscp(&self) -> String {
        format!("!{}{}{}", self.unit, self.command, self.param)
    }

    /// Complete frame, ready to send (TCP or UDP).
    pub fn encode(&self) -> Vec<u8> {
        let mut data = self.to_iscp().into_bytes();
        data.extend_from_slice(b"\r\n");
        let mut out = Vec::with_capacity(HEADER_LEN + data.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(HEADER_LEN as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.push(0x01);
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&data);
        out
    }

    /// Decodes the data part of a frame (after the header).
    pub fn decode_data(data: &[u8]) -> Result<Self> {
        // Devices end messages with EOF (0x1A), CR, LF or a mix of them.
        let end = data
            .iter()
            .rposition(|b| !matches!(b, 0x1A | b'\r' | b'\n' | 0))
            .map_or(0, |i| i + 1);
        let text = String::from_utf8_lossy(&data[..end]);
        if !text.starts_with('!') {
            return Err(Error::BadFrame(format!("no leading '!': {text:?}")));
        }
        Self::parse_compact(&text)
    }
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_iscp())
    }
}

/// Splits a TCP byte stream into frames, however it is chunked.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Returns the next complete frame, `Ok(None)` when more bytes are needed.
    /// Stray bytes before an `ISCP` header are skipped.
    pub fn next_frame(&mut self) -> Result<Option<Message>> {
        loop {
            let Some(start) = self.buf.windows(4).position(|w| w == MAGIC) else {
                // Keep the last 3 bytes: an "ISC" cut in two.
                let keep = self.buf.len().min(3);
                self.buf.drain(..self.buf.len() - keep);
                return Ok(None);
            };
            self.buf.drain(..start);
            if self.buf.len() < HEADER_LEN {
                return Ok(None);
            }
            let header_len = u32::from_be_bytes(self.buf[4..8].try_into().unwrap()) as usize;
            let data_len = u32::from_be_bytes(self.buf[8..12].try_into().unwrap()) as usize;
            if !(HEADER_LEN..=64).contains(&header_len) || data_len > MAX_DATA_LEN {
                // Inconsistent header: skip this "ISCP" and look for the next one.
                self.buf.drain(..4);
                continue;
            }
            if self.buf.len() < header_len + data_len {
                return Ok(None);
            }
            let frame: Vec<u8> = self.buf.drain(..header_len + data_len).collect();
            return Message::decode_data(&frame[header_len..]).map(Some);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_matches_spec() {
        let f = Message::new("PWR", "QSTN").encode();
        assert_eq!(&f[..4], b"ISCP");
        assert_eq!(&f[4..8], &16u32.to_be_bytes());
        assert_eq!(&f[8..12], &11u32.to_be_bytes()); // "!1PWRQSTN\r\n"
        assert_eq!(f[12], 1);
        assert_eq!(&f[16..], b"!1PWRQSTN\r\n");
    }

    #[test]
    fn roundtrip_with_split_stream_and_eof() {
        let mut bytes = Vec::new();
        for (c, p) in [("MVL", "28"), ("SLI", "2B"), ("NLT", "ÉtéAbc")] {
            let mut f = Message::new(c, p).encode();
            // Receivers end with EOF CR LF.
            let n = f.len();
            f.truncate(n - 2);
            f.extend_from_slice(&[0x1A, b'\r', b'\n']);
            let len = (f.len() - 16) as u32;
            f[8..12].copy_from_slice(&len.to_be_bytes());
            bytes.extend(f);
        }
        let mut dec = FrameDecoder::new();
        let mut got = Vec::new();
        for chunk in bytes.chunks(5) {
            dec.push(chunk);
            while let Some(m) = dec.next_frame().unwrap() {
                got.push(m.to_iscp());
            }
        }
        assert_eq!(got, ["!1MVL28", "!1SLI2B", "!1NLTÉtéAbc"]);
    }

    #[test]
    fn skips_garbage() {
        let mut dec = FrameDecoder::new();
        dec.push(b"xxISCzz");
        dec.push(&Message::new("AMT", "01").encode());
        assert_eq!(dec.next_frame().unwrap().unwrap().param, "01");
    }

    #[test]
    fn parse_compact_forms() {
        assert_eq!(Message::parse_compact("mvlqstn").unwrap().command, "mvl");
        let m = Message::parse_compact("!xECNQSTN").unwrap();
        assert_eq!(
            (m.unit, m.command.as_str(), m.param.as_str()),
            ('x', "ECN", "QSTN")
        );
        assert!(Message::parse_compact("MV").is_err());
    }
}
