//! What to do when an upload meets a file with the same name. Kept in its own
//! `upload-prefs.json` so `workspace.json` stays readable by older versions.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "upload-prefs.json";
const SAVE_FAILED: &str = "Could not save the upload choice. It applies until HopTerm closes.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnExisting {
    #[default]
    Ask,
    Replace,
    Skip,
}

impl OnExisting {
    pub const ALL: [Self; 3] = [Self::Ask, Self::Replace, Self::Skip];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask each time",
            Self::Replace => "Always replace",
            Self::Skip => "Always skip",
        }
    }
}

// No deny_unknown_fields: a newer version may add choices here.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default, deserialize_with = "lenient")]
    on_existing: OnExisting,
}

fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<OnExisting, D::Error> {
    Ok(serde_json::Value::deserialize(d)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

#[derive(Default)]
pub struct UploadPrefs {
    path: Option<PathBuf>,
    pub on_existing: OnExisting,
}

impl UploadPrefs {
    pub fn open(root: Option<&Path>) -> Self {
        let path = root.map(|r| r.join(FILE));
        let saved = path
            .as_deref()
            .and_then(|p| load(p).ok())
            .unwrap_or_default();
        Self {
            path,
            on_existing: saved.on_existing,
        }
    }

    pub fn set(&mut self, choice: OnExisting) -> Result<(), &'static str> {
        self.on_existing = choice;
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        if choice == OnExisting::Ask {
            return match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(SAVE_FAILED),
                _ => Ok(()),
            };
        }
        write(
            path,
            &Saved {
                on_existing: choice,
            },
        )
        .map_err(|_| SAVE_FAILED)
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= 4096 => Ok(serde_json::from_slice(&fs::read(path)?)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn write(path: &Path, saved: &Saved) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::NotFound)?)?;
    file.write_all(&serde_json::to_vec_pretty(saved)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_survives_restart_and_ask_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            UploadPrefs::open(Some(dir.path())).on_existing,
            OnExisting::Ask
        );
        let mut prefs = UploadPrefs::open(Some(dir.path()));
        prefs.set(OnExisting::Replace).unwrap();
        assert_eq!(
            UploadPrefs::open(Some(dir.path())).on_existing,
            OnExisting::Replace
        );
        prefs.set(OnExisting::Ask).unwrap();
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn unknown_or_damaged_values_fall_back_to_ask() {
        let dir = tempfile::tempdir().unwrap();
        for raw in [
            &br#"{"on_existing":"rename","later":1}"#[..],
            b"{",
            br#"{"on_existing":"skip","extra":true}"#,
        ] {
            fs::write(dir.path().join(FILE), raw).unwrap();
            let expected = if raw.starts_with(br#"{"on_existing":"skip""#) {
                OnExisting::Skip
            } else {
                OnExisting::Ask
            };
            assert_eq!(UploadPrefs::open(Some(dir.path())).on_existing, expected);
        }
    }
}
