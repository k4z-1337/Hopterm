//! Per-user static Explorer verbs. The command launches the executable
//! directly, so directory names are never interpreted by a command shell.
use std::{
    env, io,
    path::{Path, PathBuf},
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY},
    transaction::Transaction,
    types::ToRegValue,
};

type Result<T> = std::result::Result<T, &'static str>;

#[cfg(not(test))]
const CLASSES: &str = r"Software\Classes";
const VERB: &str = "HopTerm.OpenHere";
const MARKER: &str = "HopTerm.ExplorerVerb";
const OWNER: &str = "HopTerm.Executable";
const LABEL: &str = "Open in HopTerm";
const ACCESS: &str = "Cannot access the current user's Explorer menu settings.";
const CONFLICT: &str = "Another application or a custom command uses the HopTerm menu key.";
const PATH_ERROR: &str = "Move HopTerm to a local path without quotes or percent signs.";

// Resolve the virtual desktop's real (possibly redirected) path at launch.
// A trailing dot prevents a drive root's backslash from escaping the quote.
const VERBS: [(&str, &str); 4] = [
    (r"DesktopBackground\Shell", "--desktop"),
    (
        r"Directory\Background\shell",
        r#"--working-directory "%V\.""#,
    ),
    (r"Directory\shell", r#"--working-directory "%1\.""#),
    (r"Drive\shell", r#"--working-directory "%1\.""#),
];

fn current() -> Result<PathBuf> {
    env::current_exe().map_err(|_| PATH_ERROR)
}

// Even UI and CLI tests run in a fresh private key. No test can change Explorer.
fn with_current<T>(action: impl FnOnce(Entries<'_>) -> Result<T>) -> Result<T> {
    let current = current()?;
    #[cfg(test)]
    {
        thread_local!(static TEST_KEYS:Sandbox=Sandbox::new());
        TEST_KEYS.with(|keys| action(Entries::new(&keys.base, &current)?))
    }
    #[cfg(not(test))]
    action(Entries::new(CLASSES, &current)?)
}

/// True only if every menu entry points to this executable.
pub fn installed() -> Result<bool> {
    with_current(|entries| entries.installed())
}

/// Atomically register or update HopTerm's own verbs in the user's registry.
pub fn install() -> Result<()> {
    with_current(|entries| entries.change(true))
}

/// Leave other installations, unknown values and unrelated subkeys alone.
pub fn remove() -> Result<()> {
    with_current(|entries| entries.change(false))
}

fn optional<T>(result: io::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ACCESS),
    }
}

// Compare the type and exact UTF-16 data. REG_EXPAND_SZ would change the
// meaning of a command, even if the displayed text looked identical.
fn matches_value(key: &RegKey, name: &str, expected: &str) -> Result<bool> {
    Ok(optional(key.get_raw_value(name))? == Some(expected.to_reg_value()))
}

struct Entries<'a> {
    base: &'a str,
    exe: &'a str,
    icon: String,
}

impl<'a> Entries<'a> {
    fn new(base: &'a str, exe: &'a Path) -> Result<Self> {
        let path = exe.to_str().ok_or(PATH_ERROR)?;
        if !exe.is_absolute() || path.contains(['%', '"']) || path.chars().any(char::is_control) {
            return Err(PATH_ERROR);
        }
        Ok(Self {
            base,
            exe: path,
            icon: format!(r#""{path}",0"#),
        })
    }

    fn values(&self) -> [(&str, &str); 5] {
        [
            ("", LABEL),
            ("Icon", &self.icon),
            ("MultiSelectModel", "Single"),
            (MARKER, "1"),
            (OWNER, self.exe),
        ]
    }

    fn installed(&self) -> Result<bool> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for (branch, args) in VERBS {
            let Some(key) = optional(hkcu.open_subkey(format!(r"{}\{branch}\{VERB}", self.base)))?
            else {
                return Ok(false);
            };
            for (name, value) in self.values() {
                if !matches_value(&key, name, value)? {
                    return Ok(false);
                }
            }
            let Some(command) = optional(key.open_subkey("command"))? else {
                return Ok(false);
            };
            if !matches_value(&command, "", &self.command(args))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn command(&self, args: &str) -> String {
        format!(r#""{}" {args}"#, self.exe)
    }

    fn change(&self, install: bool) -> Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let tx = Transaction::new().map_err(|_| ACCESS)?;
        for (branch, args) in VERBS {
            let path = format!(r"{}\{branch}\{VERB}", self.base);
            let command = self.command(args);
            if install {
                let (key, disposition) = hkcu
                    .create_subkey_transacted_with_flags(&path, &tx, KEY_READ | KEY_WRITE)
                    .map_err(|_| ACCESS)?;
                if disposition != REG_CREATED_NEW_KEY && !matches_value(&key, MARKER, "1")? {
                    return Err(CONFLICT);
                }
                let (cmd, _) = key
                    .create_subkey_transacted_with_flags("command", &tx, KEY_READ | KEY_WRITE)
                    .map_err(|_| ACCESS)?;
                if let Some(existing) = optional(cmd.get_raw_value(""))? {
                    let old: String = key.get_value(OWNER).map_err(|_| CONFLICT)?;
                    let previous =
                        Entries::new(self.base, Path::new(&old)).map_err(|_| CONFLICT)?;
                    if existing != previous.command(args).to_reg_value() {
                        return Err(CONFLICT);
                    }
                }
                for (name, value) in self.values() {
                    key.set_value(name, &value).map_err(|_| ACCESS)?;
                }
                cmd.set_value("", &command).map_err(|_| ACCESS)?;
            } else {
                self.remove_one(&hkcu, &tx, &path, &command)?;
            }
        }
        tx.commit().map_err(|_| ACCESS)
    }

    fn remove_one(&self, hkcu: &RegKey, tx: &Transaction, path: &str, command: &str) -> Result<()> {
        let Some(key) =
            optional(hkcu.open_subkey_transacted_with_flags(path, tx, KEY_READ | KEY_WRITE))?
        else {
            return Ok(());
        };
        if !matches_value(&key, MARKER, "1")? || !matches_value(&key, OWNER, self.exe)? {
            return Ok(());
        }
        let cmd_path = format!(r"{path}\command");
        if let Some(cmd) =
            optional(hkcu.open_subkey_transacted_with_flags(&cmd_path, tx, KEY_READ | KEY_WRITE))?
        {
            if let Some(value) = optional(cmd.get_raw_value(""))? {
                if value != command.to_reg_value() {
                    return Ok(());
                }
                cmd.delete_value("").map_err(|_| ACCESS)?;
            }
            remove_empty(hkcu, tx, &cmd_path, cmd)?;
        }
        for (name, value) in self.values() {
            if matches_value(&key, name, value)? {
                key.delete_value(name).map_err(|_| ACCESS)?;
            }
        }
        remove_empty(hkcu, tx, path, key)
    }
}

fn remove_empty(hkcu: &RegKey, tx: &Transaction, path: &str, key: RegKey) -> Result<()> {
    let info = key.query_info().map_err(|_| ACCESS)?;
    drop(key);
    if info.sub_keys == 0 && info.values == 0 {
        hkcu.delete_subkey_transacted(path, tx)
            .map_err(|_| ACCESS)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) struct Sandbox {
    base: String,
}

#[cfg(test)]
impl Sandbox {
    pub(crate) fn new() -> Self {
        let base = format!(r"Software\HopTerm-Test-{}", uuid::Uuid::new_v4());
        let (_, disposition) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(&base)
            .unwrap();
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        Self { base }
    }

    pub(crate) fn install(&self, exe: &Path) -> Result<()> {
        Entries::new(&self.base, exe)?.change(true)
    }

    pub(crate) fn installed(&self, exe: &Path) -> Result<bool> {
        Entries::new(&self.base, exe)?.installed()
    }

    pub(crate) fn remove(&self, exe: &Path) -> Result<()> {
        Entries::new(&self.base, exe)?.change(false)
    }
}

#[cfg(test)]
impl Drop for Sandbox {
    fn drop(&mut self) {
        // Only a newly generated, test-owned root can reach this cleanup.
        RegKey::predef(HKEY_CURRENT_USER)
            .delete_subkey_all(&self.base)
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = r"C:\Program Files\Hop & Term (测试)\hopterm.exe";
    const SECOND: &str = r"D:\Portable\hopterm.exe";

    fn verb(sandbox: &Sandbox, index: usize) -> io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            format!(r"{}\{}\{VERB}", sandbox.base, VERBS[index].0),
            KEY_READ | KEY_WRITE,
        )
    }

    #[test]
    fn quoted_commands_and_icon_round_trip_without_touching_real_menus() {
        let sandbox = Sandbox::new();
        let exe = Path::new(FIRST);
        assert!(!sandbox.installed(exe).unwrap());
        sandbox.install(exe).unwrap();
        sandbox.install(exe).unwrap();
        assert!(sandbox.installed(exe).unwrap());
        for (index, expected) in [
            "--desktop",
            r#"--working-directory "%V\.""#,
            r#"--working-directory "%1\.""#,
            r#"--working-directory "%1\.""#,
        ]
        .iter()
        .enumerate()
        {
            let key = verb(&sandbox, index).unwrap();
            assert_eq!(key.get_value::<String, _>("").unwrap(), "Open in HopTerm");
            assert_eq!(
                key.get_value::<String, _>("Icon").unwrap(),
                format!(r#""{FIRST}",0"#)
            );
            let command = key.open_subkey("command").unwrap();
            assert_eq!(
                command.get_value::<String, _>("").unwrap(),
                format!(r#""{FIRST}" {expected}"#)
            );
        }
        sandbox.remove(exe).unwrap();
        sandbox.remove(exe).unwrap();
        for i in 0..VERBS.len() {
            assert!(optional(verb(&sandbox, i)).unwrap().is_none());
        }
    }

    #[test]
    fn old_uninstaller_cannot_remove_a_new_copy_or_unrelated_values() {
        let sandbox = Sandbox::new();
        let (a, b) = (Path::new(FIRST), Path::new(SECOND));
        sandbox.install(a).unwrap();
        sandbox.install(b).unwrap();
        sandbox.remove(a).unwrap();
        assert!(!sandbox.installed(a).unwrap());
        assert!(sandbox.installed(b).unwrap());
        {
            let key = verb(&sandbox, 1).unwrap();
            key.set_value("Unrelated", &42u32).unwrap();
            key.create_subkey("extra").unwrap();
            key.create_subkey("command")
                .unwrap()
                .0
                .set_value("Unrelated", &7u32)
                .unwrap();
        }
        sandbox.remove(b).unwrap();
        let key = verb(&sandbox, 1).unwrap();
        assert_eq!(key.get_value::<u32, _>("Unrelated").unwrap(), 42);
        assert!(key.open_subkey("extra").is_ok());
        let cmd = key.open_subkey("command").unwrap();
        assert_eq!(cmd.get_value::<u32, _>("Unrelated").unwrap(), 7);
        assert!(optional(cmd.get_raw_value("")).unwrap().is_none());
    }

    #[test]
    fn conflicting_registration_rolls_back_the_whole_install() {
        let sandbox = Sandbox::new();
        let exe = Path::new(FIRST);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let foreign = format!(r"{}\Drive\shell\{VERB}", sandbox.base);
        hkcu.create_subkey(&foreign)
            .unwrap()
            .0
            .set_value("", &"Other app")
            .unwrap();
        assert_eq!(sandbox.install(exe), Err(CONFLICT));
        assert!(optional(verb(&sandbox, 0)).unwrap().is_none());
        sandbox.remove(exe).unwrap();
        assert_eq!(
            verb(&sandbox, 3)
                .unwrap()
                .get_value::<String, _>("")
                .unwrap(),
            "Other app"
        );
        assert_eq!(
            sandbox.install(Path::new(r"C:\%V\app.exe")),
            Err(PATH_ERROR)
        );
    }
}
