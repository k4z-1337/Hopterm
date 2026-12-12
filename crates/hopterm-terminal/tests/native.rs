//! Exercise the real system shell with a harmless, computed marker. A PTY
//! echo of the command alone must never be enough to satisfy the assertion.
use hopterm_terminal::{LocalShell, Terminal, TerminalEvent};
use std::time::{Duration, Instant};

#[test]
fn native_shell_executes_input_resizes_and_exits() -> std::io::Result<()> {
    let mut shell = LocalShell::spawn(96, 28)?;
    let mut term = Terminal::new(96, 28);
    let start = Instant::now();
    let mut sent = false;
    let mut received = false;
    while start.elapsed() < Duration::from_secs(20) {
        while let Some(bytes) = shell.try_read() {
            term.feed(&bytes);
            for event in term.drain_events() {
                if let TerminalEvent::Input(reply) = event {
                    shell.write(&reply)?;
                }
            }
        }
        if !sent && !term.visible_text().trim().is_empty() {
            #[cfg(windows)]
            shell.write(b"Write-Output ('HOPTERM_' + (37 * 7))\r")?;
            #[cfg(unix)]
            shell.write(b"printf 'HOPTERM_%d\\n' \"$((37 * 7))\"\r")?;
            sent = true;
        }
        if !received && term.visible_text().contains("HOPTERM_259") {
            received = true;
            shell.resize(108, 32)?;
            shell.write(b"exit\r")?;
        }
        if shell.is_exited() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(sent, "interactive shell did not produce a prompt");
    assert!(received, "shell failed to print its computed marker");
    assert!(shell.is_exited(), "shell failed to exit");
    Ok(())
}
