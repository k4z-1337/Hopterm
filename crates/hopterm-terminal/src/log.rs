//! Capture output only, never input events or terminal replies. The worker gets
//! bounded, plain UTF-8 chunks. An overloaded destination stops recording rather
//! than blocking a shell or silently dropping part of its history.
use super::Terminal;
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Point},
    vte::{Parser, Perform},
};
use std::{
    fs::File,
    io::{self, Write},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::Duration,
};

const FAILED: &str = "Transcript write failed. Check disk space and permissions.";
const BUSY: &str = "A transcript is already running or finishing.";
const FULL: &str = "Transcript stopped because the destination could not keep up.";
const CHUNK: usize = 16 * 1024;

#[derive(Default)]
struct Plain {
    text: String,
    carriage: bool,
}

fn printable(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')
}

impl Perform for Plain {
    fn print(&mut self, c: char) {
        if printable(c) {
            self.text.push(c);
        }
        self.carriage = false;
    }
    fn execute(&mut self, byte: u8) {
        match byte {
            b'\r' => self.text.push('\n'),
            b'\n' if !self.carriage => self.text.push('\n'),
            b'\t' => self.text.push('\t'),
            _ => (),
        }
        self.carriage = byte == b'\r';
    }
}

pub(super) struct Recording {
    parser: Parser,
    plain: Plain,
    send: Option<SyncSender<String>>,
    finished: Receiver<io::Result<()>>,
    overloaded: bool,
}

impl Recording {
    fn new(mut file: File) -> io::Result<Self> {
        let (send, receive) = mpsc::sync_channel::<String>(64);
        let (done, finished) = mpsc::channel();
        thread::Builder::new()
            .name("terminal transcript".into())
            .spawn(move || {
                let result = (|| {
                    for chunk in receive {
                        file.write_all(chunk.as_bytes())?;
                    }
                    file.sync_all()
                })();
                let _ = done.send(result);
            })?;
        Ok(Self {
            parser: Parser::new(),
            plain: Plain::default(),
            send: Some(send),
            finished,
            overloaded: false,
        })
    }

    // Called downstream of the OSC length limiter.
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(CHUNK) {
            if self.send.is_none() {
                return;
            }
            self.parser.advance(&mut self.plain, chunk);
            if self.plain.text.len() >= CHUNK {
                self.finish_batch();
            }
        }
    }

    // OSC framing splits one network read into many tiny pieces for ANSI
    // output. Coalesce them before using a slot in the bounded writer queue.
    pub(super) fn finish_batch(&mut self) {
        if !self.plain.text.is_empty()
            && let Some(tx) = &self.send
            && tx.try_send(std::mem::take(&mut self.plain.text)).is_err()
        {
            self.overloaded = true;
            self.send.take();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        // Closing a tab should usually finish its final write, even at quit.
        // A blocked network mount must never hold the UI indefinitely.
        self.send.take();
        let _ = self.finished.recv_timeout(Duration::from_millis(100));
    }
}

impl Terminal {
    pub fn start_log(&mut self, file: File) -> Result<(), &'static str> {
        if self.log.is_some() {
            return Err(BUSY);
        }
        self.log = Some(Recording::new(file).map_err(|_| FAILED)?);
        Ok(())
    }

    pub fn is_logging(&self) -> bool {
        self.log.as_ref().is_some_and(|log| log.send.is_some())
    }

    pub fn has_log(&self) -> bool {
        self.log.is_some()
    }

    pub fn stop_log(&mut self) {
        if let Some(log) = self.log.as_mut() {
            log.send.take();
        }
    }

    pub fn log_result(&mut self) -> Option<Result<(), &'static str>> {
        let log = self.log.as_ref()?;
        let result = match log.finished.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Ok(Ok(())) if log.overloaded => Err(FULL),
            Ok(Ok(())) => Ok(()),
            _ => Err(FAILED),
        };
        self.log = None;
        Some(result)
    }

    /// Plain text from the current grid and scrollback, independent of viewport.
    pub fn history_text(&self) -> String {
        let mut text = self.term.bounds_to_string(
            Point::new(self.term.topmost_line(), Column(0)),
            Point::new(self.term.bottommost_line(), self.term.last_column()),
        );
        text.retain(|c| printable(c) || matches!(c, '\n' | '\t'));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek};

    #[test]
    fn transcript_follows_output_only_and_preserves_split_unicode() {
        let mut file = tempfile::tempfile().unwrap();
        let mut t = Terminal::new(24, 3);
        t.feed(b"before");
        t.start_log(file.try_clone().unwrap()).unwrap();
        t.paste("typed password");
        for b in
            "abc\r\n\u{1b}[31m你好\u{1b}[m\u{1b}]52;c;dGVzdA==\u{7}\rprogress\u{202e}!\n".as_bytes()
        {
            t.feed(&[*b]);
        }
        t.stop_log();
        t.feed(b"after");
        for _ in 0..100 {
            if let Some(done) = t.log_result() {
                done.unwrap();
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!t.has_log());
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "abc\n你好\nprogress!\n");
    }

    #[test]
    fn export_includes_scrollback_and_strips_formatting() {
        let mut t = Terminal::new(20, 2);
        t.feed(b"\x1b[31ma\x1b[m\r\nb\r\nc\r\nd");
        assert_eq!(t.history_text().trim_end(), "a\nb\nc\nd");
        t.follow_scroll(2);
        assert_eq!(t.visible_text().trim_end(), "a\nb");
        assert_eq!(t.take_user_scroll(), 0);
        assert_eq!(t.history_text().trim_end(), "a\nb\nc\nd");
    }
}
