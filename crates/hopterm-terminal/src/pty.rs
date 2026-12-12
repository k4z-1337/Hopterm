//! Native PTY transport. Never block the egui thread on shell I/O.
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
};

type Repaint = Arc<OnceLock<egui::Context>>;

fn wake(context: &Repaint) {
    if let Some(ctx) = context.get() {
        ctx.request_repaint();
    }
}

#[cfg(windows)]
fn command() -> CommandBuilder {
    let Some(root) = std::env::var_os("SystemRoot") else {
        return CommandBuilder::new_default_prog();
    };
    let shell =
        std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    if !shell.is_file() {
        return CommandBuilder::new_default_prog();
    }
    let mut cmd = CommandBuilder::new(shell);
    cmd.arg("-NoLogo");
    cmd
}

#[cfg(unix)]
fn command() -> CommandBuilder {
    CommandBuilder::new_default_prog()
}

fn size(cols: u16, rows: u16) -> PtySize {
    let (cols, rows) = super::dimensions(cols, rows);
    PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Input and output are bounded independently. Dropping this handle closes
/// both queues, stops the shell and releases the native PTY.
pub struct LocalShell {
    output: Receiver<Vec<u8>>,
    input: SyncSender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    repaint: Repaint,
    closed: Arc<AtomicBool>,
    exited: bool,
}

impl LocalShell {
    /// Start the system login shell on Unix or Windows PowerShell on Windows.
    pub fn spawn(cols: u16, rows: u16) -> io::Result<Self> {
        Self::spawn_command(command(), cols, rows)
    }

    fn spawn_command(mut cmd: CommandBuilder, cols: u16, rows: u16) -> io::Result<Self> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "HopTerm");
        let child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        drop(pair.slave);

        let (bytes, output) = mpsc::sync_channel(64);
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(128);
        let repaint = Repaint::default();
        let closed = Arc::new(AtomicBool::new(false));
        let shell = Self {
            output,
            input,
            master: pair.master,
            child,
            repaint: repaint.clone(),
            closed: closed.clone(),
            exited: false,
        };
        thread::Builder::new()
            .name("hopterm-pty-read".into())
            .spawn(move || {
                let mut buffer = [0; 8192];
                loop {
                    let n = match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    // ConPTY can block on close until the reader drains its pipe.
                    if !closed.load(Ordering::Acquire) && bytes.send(buffer[..n].to_vec()).is_ok() {
                        wake(&repaint);
                    }
                }
                wake(&repaint);
            })?;
        let closed = shell.closed.clone();
        thread::Builder::new()
            .name("hopterm-pty-write".into())
            .spawn(move || {
                for data in writes {
                    if closed.load(Ordering::Acquire)
                        || writer.write_all(&data).is_err()
                        || writer.flush().is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(shell)
    }

    /// Wake the owning window when the reader has queued output.
    pub fn set_repaint_context(&mut self, ctx: egui::Context) {
        let _ = self.repaint.set(ctx);
        wake(&self.repaint);
    }

    /// Take one pending output chunk. Limit work per frame during floods.
    pub fn try_read(&mut self) -> Option<Vec<u8>> {
        self.output.try_recv().ok()
    }

    /// Queue input without blocking. Retain and retry it on WouldBlock.
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > 128 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PTY input too large",
            ));
        }
        self.input.try_send(data.to_vec()).map_err(|e| match e {
            TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
            TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe.into(),
        })
    }

    /// Update the child's terminal dimensions in character cells.
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.master
            .resize(size(cols, rows))
            .map_err(io::Error::other)
    }

    /// Poll the child without waiting for it. Any buffered output is still readable.
    pub fn is_exited(&mut self) -> bool {
        self.exited |= matches!(self.child.try_wait(), Ok(Some(_)));
        self.exited
    }
}

impl Drop for LocalShell {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        // Release a backpressured reader before closing a Windows pseudoconsole.
        while self.output.try_recv().is_ok() {}
        if !self.is_exited() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
