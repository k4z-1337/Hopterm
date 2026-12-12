//! Frame OSC strings separately so unbounded or malformed remote metadata
//! cannot grow the parser buffer. Only directory hints and color queries pass.
use crate::TerminalEvent;

const LIMIT: usize = 8192;

#[derive(Default)]
pub(super) struct Framer {
    escape: bool,
    in_string: bool,
    discarded: bool,
    contents: Vec<u8>,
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
                    self.contents.clear();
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

    fn finish(&self, cwd: &mut Option<TerminalEvent>, emit: &mut impl FnMut(&[u8])) {
        if self.discarded {
            return;
        }
        match self.contents.as_slice() {
            b"10;?" | b"11;?" | b"12;?" => {
                emit(b"\x1b]");
                emit(&self.contents);
                emit(b"\x07");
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
