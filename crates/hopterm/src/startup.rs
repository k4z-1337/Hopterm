//! Handle Explorer and command-line launches before creating a native window.
//! A working directory is always an OS path, never shell input.
#[cfg(windows)]
pub mod windows;

use crate::{Store, Workspace, launch, model::Result, smoke::Smoke};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

const BAD_FOLDER: &str =
    "HopTerm could not open that folder. Check that the folder exists and that you have access.";
const BAD_USAGE: &str = "Use hopterm --working-directory followed by one absolute directory path.";

#[cfg(windows)]
pub fn explorer_command(args: &[OsString]) -> Option<i32> {
    use crate::explorer;
    let action = match args.first()?.to_str()? {
        "--install-context-menu" => explorer::install,
        "--remove-context-menu" => explorer::remove,
        _ => return None,
    };
    if args.len() != 1 {
        return Some(2);
    }
    Some(if action().is_ok() { 0 } else { 1 })
}

fn requested(args: &[OsString]) -> Result<Option<PathBuf>> {
    let Some(option) = args.first() else {
        return Ok(None);
    };
    let dir = if option == "--working-directory" {
        let [_, path] = args else {
            return Err(BAD_USAGE);
        };
        PathBuf::from(path)
    } else if option == "--desktop" {
        if args.len() != 1 {
            return Err(BAD_USAGE);
        }
        directories::UserDirs::new()
            .and_then(|dirs| dirs.desktop_dir().map(Path::to_owned))
            .ok_or(BAD_FOLDER)?
    } else {
        return Ok(None);
    };
    if !launch::directory(&dir) {
        return Err(BAD_FOLDER);
    }
    // Explorer's trailing dot after a separator keeps a root path's last
    // backslash away from the closing quote. Let the OS resolve that marker.
    std::path::absolute(&dir).map(Some).map_err(|_| BAD_FOLDER)
}

pub struct Startup {
    pub config: Option<PathBuf>,
    pub workspace: Option<(Store, Workspace)>,
    pub cwd: Option<PathBuf>,
}
impl Startup {
    pub fn prepare(args: &[OsString], probe: Option<&Smoke>) -> Result<Option<Self>> {
        let config = probe.map(|s| s.path().to_owned()).or_else(|| {
            directories::ProjectDirs::from("org", "HopTerm", "HopTerm")
                .map(|d| d.config_dir().to_owned())
        });
        Self::open(config, requested(args)?)
    }
    pub fn open(config: Option<PathBuf>, cwd: Option<PathBuf>) -> Result<Option<Self>> {
        let workspace = if let Some(dir) = &config {
            match Store::open(dir) {
                Ok(data) => Some(data),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && cwd.is_some() => {
                    launch::send(dir, cwd.as_deref().unwrap())?;
                    return Ok(None);
                }
                Err(_) => None,
            }
        } else {
            None
        };
        Ok(Some(Self {
            config,
            workspace,
            cwd,
        }))
    }
}

pub fn fail(reason: &str) -> ! {
    eprintln!("{reason}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Open in HopTerm")
        .set_description(reason)
        .show();
    std::process::exit(1)
}

/// An idle or minimized window may not be drawing. Only watch for pending
/// request names here. Claim and handle the request on the window thread.
pub struct Listener {
    pub dir: PathBuf,
    ready: mpsc::Receiver<()>,
    _stop: mpsc::Sender<()>,
}
impl Listener {
    pub fn new(dir: PathBuf, ctx: egui::Context) -> Option<Self> {
        let (tx, ready) = mpsc::sync_channel(1);
        let (stop, rx) = mpsc::channel();
        let config = dir.clone();
        std::thread::Builder::new()
            .name("hopterm-local-launch".into())
            .spawn(move || {
                while matches!(
                    rx.recv_timeout(Duration::from_millis(280)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if launch::pending(&config) {
                        match tx.try_send(()) {
                            Ok(()) => {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                                ctx.request_repaint();
                            }
                            Err(mpsc::TrySendError::Full(_)) => ctx.request_repaint(),
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            dir,
            ready,
            _stop: stop,
        })
    }
    pub fn ready(&self) -> bool {
        self.ready.try_recv().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_are_one_literal_os_argument() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("Budget & a $(echo nope) 你好");
        std::fs::create_dir(&folder).unwrap();
        let flag = OsString::from("--working-directory");
        let args = [flag.clone(), folder.join(".").into_os_string()];
        let parsed = requested(&args).unwrap().unwrap();
        assert_eq!(
            parsed.canonicalize().unwrap(),
            folder.canonicalize().unwrap()
        );
        assert!(requested(std::slice::from_ref(&flag)).is_err());
        assert!(requested(&[flag.clone(), OsString::from("relative")]).is_err());
        assert!(
            requested(&[
                flag.clone(),
                folder.clone().into_os_string(),
                OsString::from("echo")
            ])
            .is_err()
        );
        assert!(requested(&[flag, folder.join("missing").into_os_string()]).is_err());
    }
    #[test]
    fn a_second_launch_reuses_the_existing_workspace_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let owner = Startup::open(Some(dir.clone()), None).unwrap().unwrap();
        assert!(owner.workspace.is_some());
        let child = dir.join("two words");
        std::fs::create_dir(&child).unwrap();
        let dir2 = dir.clone();
        let target = child.clone();
        let sender =
            std::thread::spawn(move || Startup::open(Some(dir2), Some(target)).unwrap().is_none());
        let start = std::time::Instant::now();
        let mut count = 0;
        while !sender.is_finished() && start.elapsed() < Duration::from_secs(4) {
            if launch::pending(&dir) {
                launch::poll(&dir, |path| {
                    assert_eq!(path, child);
                    count += 1;
                    true
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(sender.join().unwrap());
        assert_eq!(count, 1);
    }
}
