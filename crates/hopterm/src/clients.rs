//! Optional local clients. Launch fixed executables with separate arguments.
//! Never turn a pasted string into a shell command or export a saved password.
use super::{Address, App, Tab, style::*};
use egui::*;
use std::path::PathBuf;

#[derive(Clone)]
pub struct Program {
    pub name: String,
    pub path: PathBuf,
    pub args: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Client {
    #[cfg(windows)]
    Powershell,
    #[cfg(windows)]
    Cmd,
    #[cfg(windows)]
    Wsl,
    #[cfg(unix)]
    Bash,
    #[cfg(unix)]
    Zsh,
    #[cfg(unix)]
    Fish,
    #[cfg(unix)]
    Mosh,
    Rdp,
    Vnc,
    X11,
    Telnet,
    Serial,
    #[cfg(unix)]
    Ftp,
    #[cfg(unix)]
    Ftps,
}
use Client::*;
const CLIENTS: &[Client] = &[
    #[cfg(windows)]
    Powershell,
    #[cfg(windows)]
    Cmd,
    #[cfg(windows)]
    Wsl,
    #[cfg(unix)]
    Bash,
    #[cfg(unix)]
    Zsh,
    #[cfg(unix)]
    Fish,
    X11,
    Rdp,
    Vnc,
    #[cfg(unix)]
    Mosh,
    Serial,
    Telnet,
    #[cfg(unix)]
    Ftp,
    #[cfg(unix)]
    Ftps,
];
impl Client {
    fn info(self) -> (&'static str, &'static str, u16) {
        match self {
            #[cfg(windows)]
            Powershell => ("PowerShell 7", "pwsh", 0),
            #[cfg(windows)]
            Cmd => ("Command Prompt", "cmd", 0),
            #[cfg(windows)]
            Wsl => ("WSL", "wsl", 0),
            #[cfg(unix)]
            Bash => ("Bash", "bash", 0),
            #[cfg(unix)]
            Zsh => ("Zsh", "zsh", 0),
            #[cfg(unix)]
            Fish => ("Fish", "fish", 0),
            #[cfg(unix)]
            Mosh => ("Mosh", "mosh", 22),
            X11 => ("SSH with X11", "ssh", 22),
            #[cfg(windows)]
            Rdp => ("Remote Desktop", "mstsc", 3389),
            #[cfg(unix)]
            Rdp => ("Remote Desktop", "xfreerdp", 3389),
            Vnc => ("VNC", "vncviewer", 5900),
            Telnet => ("Telnet", "telnet", 23),
            #[cfg(windows)]
            Serial => ("Serial", "putty", 0),
            #[cfg(unix)]
            Serial => ("Serial", "screen", 0),
            #[cfg(unix)]
            Ftp => ("FTP", "lftp", 21),
            #[cfg(unix)]
            Ftps => ("Implicit FTPS", "lftp", 990),
        }
    }
    fn path(self) -> Option<PathBuf> {
        let name = self.info().1;
        #[cfg(unix)]
        let paths = ["/usr/bin", "/bin", "/usr/local/bin", "/opt/homebrew/bin"]
            .into_iter()
            .flat_map(|dir| {
                let p = PathBuf::from(dir);
                [
                    Some(p.join(name)),
                    (self == Rdp).then(|| p.join("xfreerdp3")),
                ]
                .into_iter()
                .flatten()
            });
        #[cfg(windows)]
        let paths = {
            let base = std::env::var_os("SystemRoot")
                .map(PathBuf::from)?
                .join("System32");
            let programs = std::env::var_os("ProgramFiles").map(PathBuf::from)?;
            let file = format!("{name}.exe");
            let dirs = match self {
                Powershell => vec![programs.join("PowerShell").join("7")],
                Vnc => vec![programs.join("TigerVNC")],
                Serial => vec![programs.join("PuTTY")],
                X11 => vec![base.join("OpenSSH")],
                _ => vec![base],
            };
            dirs.into_iter().map(move |p| p.join(&file))
        };
        paths.into_iter().find(|p| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                p.is_absolute()
                    && p.metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(windows)]
            {
                p.is_absolute() && p.is_file()
            }
        })
    }
    fn graphical(self) -> bool {
        matches!(self, Rdp | Vnc) || cfg!(windows) && self == Serial
    }
    fn insecure(self) -> bool {
        #[cfg(unix)]
        if self == Ftp {
            return true;
        }
        self == Telnet
    }
    fn login(self) -> bool {
        #[cfg(unix)]
        if self == Mosh {
            return true;
        }
        self == X11
    }
}
pub struct Panel {
    client: Client,
    host: String,
    user: String,
    port: u16,
    device: String,
    speed: u32,
    consent: bool,
    error: String,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            client: CLIENTS
                .iter()
                .copied()
                .find(|c| c.info().2 == 0 && c.path().is_some())
                .unwrap_or(CLIENTS[0]),
            host: String::new(),
            user: String::new(),
            port: 0,
            device: String::new(),
            speed: 115200,
            consent: false,
            error: String::new(),
        }
    }
}
impl Panel {
    fn args(&self) -> Result<Vec<String>, &'static str> {
        let c = self.client;
        if c.insecure() && !self.consent {
            return Err("Confirm the plaintext connection first.");
        }
        if c == Serial {
            let dev = self.device.trim();
            #[cfg(windows)]
            if !dev.strip_prefix("COM").is_some_and(|n| {
                n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok_and(|x| x > 0)
            }) {
                return Err("Choose a port such as COM3.");
            }
            #[cfg(unix)]
            if !dev.strip_prefix("/dev/").is_some_and(|n| {
                (n.starts_with("tty") || n.starts_with("cu."))
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }) {
                return Err("Enter a serial device under /dev, such as /dev/ttyUSB0.");
            }
            #[cfg(windows)]
            return Ok(vec![
                "-serial".into(),
                dev.into(),
                "-sercfg".into(),
                self.speed.to_string(),
            ]);
            #[cfg(unix)]
            return Ok(vec![dev.into(), self.speed.to_string()]);
        }
        if c.info().2 == 0 {
            #[cfg(windows)]
            if c == Cmd {
                return Ok(vec!["/D".into()]);
            }
            return Ok(Vec::new());
        }
        let mut a = Address {
            host: self.host.clone(),
            port: self.port,
            user: if c.login() {
                self.user.clone()
            } else {
                "unused".into()
            },
            ..Default::default()
        };
        a.normalize()?;
        if !a
            .user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(&b))
        {
            return Err("Use a plain login name with no domain, password or flags.");
        }
        let host = if a.host.contains(':') {
            format!("[{}]", a.host)
        } else {
            a.host.clone()
        };
        let port = a.port.to_string();
        Ok(match c {
            X11 => vec![
                "-X".into(),
                "-o".into(),
                "ForwardAgent=no".into(),
                "-p".into(),
                port,
                "-l".into(),
                a.user,
                "--".into(),
                a.host,
            ],
            Rdp => vec![format!("/v:{host}:{port}")],
            Vnc => vec![format!("{host}::{port}")],
            Telnet => vec![a.host, port],
            #[cfg(unix)]
            Mosh => vec![
                format!("--ssh=ssh -p {port}"),
                format!("{}@{}", a.user, a.host),
            ],
            #[cfg(unix)]
            Ftp | Ftps => vec![format!(
                "{}://{host}:{port}",
                if c == Ftps { "ftps" } else { "ftp" }
            )],
            _ => unreachable!(),
        })
    }
    fn launch(&self, ctx: &Context, app: &mut App, path: PathBuf) -> Result<(), &'static str> {
        let args = self.args()?;
        if self.client.graphical() {
            let mut child = std::process::Command::new(path)
                .args(args)
                .spawn()
                .map_err(|_| "Could not launch the selected client.")?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        } else {
            let program = Program {
                name: self.client.info().0.into(),
                path,
                args,
            };
            app.add(Tab::client(app.serial + 1, ctx, program));
        }
        Ok(())
    }
    pub(crate) fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        ui.heading("Shells & other clients");
        ui.weak(
            "Use an installed program. Each client handles its own login and server verification.",
        );
        let before = self.client;
        ui.horizontal_wrapped(|ui| {
            for &c in CLIENTS {
                choice(
                    ui,
                    &mut self.client,
                    c,
                    c.info().0,
                    if c.graphical() {
                        Icon::Windows
                    } else {
                        Icon::Terminal
                    },
                );
            }
        });
        let c = self.client;
        let (label, exe, port) = c.info();
        if c != before {
            self.error.clear();
            self.port = port;
            self.consent = false;
        }
        rule(ui);
        if port > 0 {
            ui.horizontal_wrapped(|ui| {
                ui.label("Host");
                ui.add(
                    TextEdit::singleline(&mut self.host)
                        .desired_width(260.)
                        .hint_text("DNS name or IP address"),
                );
                ui.label("Port");
                ui.add(DragValue::new(&mut self.port).range(1..=65535));
            });
            if c.login() {
                ui.horizontal(|ui| {
                    ui.label("Username");
                    ui.text_edit_singleline(&mut self.user);
                });
            }
        }
        if c == Serial {
            ui.horizontal_wrapped(|ui| {
                ui.label("Device");
                ui.add(
                    TextEdit::singleline(&mut self.device)
                        .desired_width(220.)
                        .hint_text(if cfg!(windows) {
                            "COM3"
                        } else {
                            "/dev/ttyUSB0"
                        }),
                );
                ui.label("Baud");
                ui.add(DragValue::new(&mut self.speed).range(50..=4_000_000));
            });
        }
        if c.insecure() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "This protocol sends credentials and data in clear text.",
            );
            check(
                ui,
                &mut self.consent,
                "Allow this connection on my trusted network",
            );
        } else if c == X11 {
            ui.label("Start a local X server and configure DISPLAY first. Use a trusted host.");
        } else if c == Vnc {
            ui.label("Use TigerVNC on a trusted network or through a local SSH tunnel.");
        }
        let path = c.path();
        if let Some(p) = &path {
            ui.weak(p.display().to_string());
        } else {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{label} requires an installed copy of {exe}."),
            );
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled_ui(path.is_some() && (!c.insecure() || self.consent), |ui| {
                    confirm(
                        ui,
                        if c.graphical() {
                            "Open external window"
                        } else {
                            "Open tab"
                        },
                        Icon::Play,
                    )
                })
                .inner
                .clicked()
                && let Some(p) = path
            {
                match self.launch(ui.ctx(), app, p) {
                    Ok(()) => return true,
                    Err(e) => self.error = e.into(),
                }
            }
            action_button(ui, "Cancel", Icon::Close).clicked()
        })
        .inner
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn command_prompt_accepts_input_after_launch() {
        use std::time::{Duration, Instant};
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::open(&ctx, Some(dir.path().to_owned()));
        let panel = Panel {
            client: Cmd,
            ..Default::default()
        };
        assert_eq!(panel.args().unwrap(), ["/D"]);
        panel.launch(&ctx, &mut app, Cmd.path().unwrap()).unwrap();
        let tab = &mut app.tabs[app.active];
        let start = Instant::now();
        let mut sent = false;
        loop {
            tab.poll(&ctx);
            assert!(tab.state == crate::State::Live, "Command Prompt exited");
            let text = tab.terminal.visible_text();
            if sent && text.lines().any(|line| line.trim() == "HOPTERM-CMD-OK") {
                break;
            }
            if !sent && !text.trim().is_empty() {
                assert!(tab.enqueue_macro(b"echo HOPTERM-CMD-OK\r"));
                sent = true;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn only_literal_destinations_no_passwords_or_flags() {
        let mut p = Panel {
            client: X11,
            host: "[::1]".into(),
            user: "mira".into(),
            port: 2222,
            ..Default::default()
        };
        assert_eq!(
            p.args().unwrap(),
            [
                "-X",
                "-o",
                "ForwardAgent=no",
                "-p",
                "2222",
                "-l",
                "mira",
                "--",
                "::1"
            ]
        );
        for bad in [
            "-V",
            "a; echo bad",
            "alice:secret@host",
            "foo\nbar",
            "$HOME",
            "a/../../b",
        ] {
            p.host = bad.into();
            assert!(p.args().is_err());
        }
        p.host = "localhost".into();
        p.user = "one@two".into();
        assert!(p.args().is_err());
        p.client = Telnet;
        assert!(p.args().is_err());
        p.client = Serial;
        p.device = "../not-a-device".into();
        assert!(p.args().is_err());
    }
}
