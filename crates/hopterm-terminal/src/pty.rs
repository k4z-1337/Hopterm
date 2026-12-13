//! Native PTY transport. Never block the egui thread on shell I/O.
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    path::Path,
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

    /// Start an explicitly selected local program without an intervening shell.
    pub fn program(cols: u16, rows: u16, path: &Path, args: &[String]) -> io::Result<Self> {
        if !path.is_absolute() || !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Client is not installed.",
            ));
        }
        let mut cmd = CommandBuilder::new(path);
        cmd.args(args);
        Self::spawn_command(cmd, cols, rows)
    }

    /// Start the same interactive shell in an absolute directory. The PTY
    /// passes the path directly to the OS. It never becomes shell input.
    pub fn spawn_in(cols: u16, rows: u16, directory: &Path) -> io::Result<Self> {
        if !directory.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The terminal directory must be an absolute path.",
            ));
        }
        let mut cmd = command();
        // The Unix default builder honors $SHELL and the user's login shell.
        // On Windows never let an absent PowerShell trigger the builder's
        // fallback to an unqualified cmd.exe or an arbitrary ComSpec.
        #[cfg(unix)]
        let program = std::path::PathBuf::from(cmd.get_shell());
        #[cfg(windows)]
        let program = cmd
            .get_argv()
            .first()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        if !program.is_absolute() || !program.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot locate the configured shell at an absolute path.",
            ));
        }
        cmd.cwd(directory);
        #[cfg(windows)]
        if directory
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|b| matches!(b, b'[' | b']' | b'`'))
        {
            // Windows PowerShell 5.1 treats brackets in its initial location
            // as wildcards, even though the process cwd is correct. Reuse
            // that native value literally. Never interpolate a path here.
            cmd.arg("-NoExit");
            cmd.arg("-Command");
            cmd.arg(r"try { Microsoft.PowerShell.Management\Set-Location -LiteralPath ([Environment]::CurrentDirectory) -ErrorAction Stop } catch { exit 1 }");
        }
        #[cfg(unix)]
        cmd.env("PWD", directory);
        Self::spawn_command(cmd, cols, rows)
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
        // portable-pty silently substitutes the home directory for an invalid
        // cwd. Check at dispatch so a stale folder selection fails visibly.
        if let Some(dir) = cmd.get_cwd()
            && !std::fs::metadata(dir)?.is_dir()
        {
            return Err(io::ErrorKind::NotADirectory.into());
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Terminal, TerminalEvent};
    use std::{
        fs,
        path::PathBuf,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    struct Directory(PathBuf);

    impl Drop for Directory {
        fn drop(&mut self) {
            for name in ["cwd.marker", "cmd.exe", "powershell.exe", "sh"] {
                let _ = fs::remove_file(self.0.join(name));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn native_shell_uses_the_selected_directory_literally() -> io::Result<()> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "HopTerm {}-{stamp} é東京 & ' [files] ; $(x)",
            std::process::id()
        ));
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut fs::DirBuilder::new(), 0o700).create(&path)?;
        #[cfg(windows)]
        fs::create_dir(&path)?;
        let dir = Directory(path);
        let marker = format!("HT_CWD_{stamp}");
        fs::write(dir.0.join("cwd.marker"), &marker)?;
        for name in ["cmd.exe", "powershell.exe", "sh"] {
            fs::write(dir.0.join(name), "not the system shell")?;
        }

        assert!(LocalShell::spawn_in(80, 24, Path::new(".")).is_err());
        assert!(LocalShell::spawn_in(80, 24, &dir.0.join("missing")).is_err());
        assert!(LocalShell::spawn_in(80, 24, &dir.0.join("cwd.marker")).is_err());

        let mut shell = LocalShell::spawn_in(220, 32, &dir.0)?;
        let mut terminal = Terminal::new(220, 32);
        let start = Instant::now();
        let mut sent = false;
        let mut found = false;
        while start.elapsed() < Duration::from_secs(20) {
            while let Some(bytes) = shell.try_read() {
                terminal.feed(&bytes);
                for event in terminal.drain_events() {
                    if let TerminalEvent::Input(reply) = event {
                        shell.write(&reply)?;
                    }
                }
            }
            if !sent && !terminal.visible_text().trim().is_empty() {
                // Neither the directory nor the expected file contents are in
                // the command. An echoed command cannot pass this assertion.
                #[cfg(windows)]
                shell.write(b"Get-Content ./cwd.marker\r")?;
                #[cfg(unix)]
                shell.write(b"/bin/cat ./cwd.marker\r")?;
                sent = true;
            }
            if !found && terminal.visible_text().contains(&marker) {
                found = true;
                shell.write(b"exit\r")?;
            }
            if shell.is_exited() {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            found,
            "The shell did not read the selected directory's marker"
        );
        assert!(shell.is_exited(), "The shell did not exit");
        Ok(())
    }
}
