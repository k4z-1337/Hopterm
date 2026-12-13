//! Frame OSC strings separately so unbounded or malformed remote metadata
//! cannot grow the parser buffer. Clipboard suggestions are opt-in and
//! retained here for user review. Never expose a clipboard read primitive.
use crate::{Terminal, TerminalEvent};
use base64ct::{Base64, Base64Unpadded, Encoding};
use zeroize::{Zeroize, Zeroizing};

const LIMIT: usize = 8192;

#[derive(Default)]
pub(super) struct Framer {
    escape: bool,
    in_string: bool,
    discarded: bool,
    contents: Vec<u8>,
    enabled: bool,
    clipboard: Option<Zeroizing<String>>,
    announced: bool,
}

impl Framer {
    pub(super) fn feed(
        &mut self,
        mut data: &[u8],
        mut emit: impl FnMut(&[u8]),
    ) -> Option<TerminalEvent> {
        let mut cwd = None;
        while let Some((&b, rest)) = data.split_first() {
            if self.escape {
                self.escape = false;
                if self.in_string {
                    self.in_string = false;
                    if b == b'\\' {
                        self.finish(&mut cwd, &mut emit);
                        data = rest;
                        continue;
                    }
                }
                if b == b']' {
                    self.in_string = true;
                    self.discarded = false;
                    self.contents.zeroize();
                    data = rest;
                    continue;
                }
                emit(b"\x1b");
            }
            if b == 0x1b {
                self.escape = true;
            } else if self.in_string {
                match b {
                    7 => {
                        self.in_string = false;
                        self.finish(&mut cwd, &mut emit);
                    }
                    0x18 | 0x1a => self.in_string = false,
                    _ if self.contents.len() >= LIMIT || b.is_ascii_control() => {
                        self.discarded = true
                    }
                    _ if !self.discarded => self.contents.push(b),
                    _ => {}
                }
            } else {
                let n = data
                    .iter()
                    .position(|&byte| byte == 0x1b)
                    .unwrap_or(data.len());
                emit(&data[..n]);
                data = &data[n..];
                continue;
            }
            data = rest;
        }
        cwd
    }

    fn finish(&mut self, cwd: &mut Option<TerminalEvent>, emit: &mut impl FnMut(&[u8])) {
        if self.discarded {
            return;
        }
        match self.contents.as_slice() {
            b"10;?" | b"11;?" | b"12;?" => {
                emit(b"\x1b]");
                emit(&self.contents);
                emit(b"\x07");
            }
            value if value.starts_with(b"52;") => {
                // Keep the reviewed value stable even if more requests arrive
                // before the user clicks. No requests are accepted by default.
                if self.enabled && self.clipboard.is_none() {
                    self.clipboard = clipboard(value);
                    self.announced = false;
                }
                self.contents.zeroize();
            }
            value if value.starts_with(b"7;") => {
                if let Some(hint) = directory(value) {
                    *cwd = Some(hint);
                }
            }
            _ => {}
        }
    }
}

fn clipboard(value: &[u8]) -> Option<Zeroizing<String>> {
    // Empty target and "c" refer to the ordinary system clipboard. Never
    // handle "?"/read requests, pasteboards, or clearing the clipboard.
    let data = value
        .strip_prefix(b"52;c;")
        .or_else(|| value.strip_prefix(b"52;;"))?;
    if data.is_empty() || data.len() > 5464 || data == b"?" {
        return None;
    }
    let data = std::str::from_utf8(data).ok()?;
    let raw = Zeroizing::new(
        Base64::decode_vec(data)
            .or_else(|_| Base64Unpadded::decode_vec(data))
            .ok()?,
    );
    let text = std::str::from_utf8(&raw).ok()?;
    if text.len() > 4096
        || text.trim().is_empty()
        || text.chars().any(|c| {
            (c.is_control() && c != '\n')
                || matches!(c, '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
    {
        return None;
    }
    Some(Zeroizing::new(text.to_owned()))
}

impl Terminal {
    pub fn clipboard_requests(&self) -> bool {
        self.osc.enabled
    }

    pub fn allow_clipboard_requests(&mut self, enabled: bool) {
        self.osc.enabled = enabled;
        if !enabled {
            self.osc.clipboard = None;
            self.osc.announced = false;
        }
    }

    pub fn clipboard_offer(&self) -> Option<&str> {
        self.osc.clipboard.as_ref().map(|s| s.as_str())
    }

    pub fn announce_offer(&mut self) -> bool {
        self.osc.clipboard.is_some() && !std::mem::replace(&mut self.osc.announced, true)
    }

    pub fn discard_offer(&mut self) {
        self.osc.clipboard = None;
    }
}

fn directory(value: &[u8]) -> Option<TerminalEvent> {
    let url = std::str::from_utf8(value.strip_prefix(b"7;file://")?).ok()?;
    let slash = url.find('/')?;
    let (host, path) = url.split_at(slash);
    if host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return None;
    }
    if path.contains(['?', '#']) {
        return None;
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(b);
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    if path.len() > 4096
        || path.chars().any(char::is_control)
        || path.split('/').any(|p| matches!(p, "." | ".."))
    {
        return None;
    }
    Some(TerminalEvent::Cwd {
        host: host.to_ascii_lowercase(),
        path,
    })
}
