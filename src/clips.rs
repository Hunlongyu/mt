//! Owned clipboard data crosses the OS, database and UI boundaries without
//! retaining Win32 handles or borrowing clipboard memory.
use std::collections::BTreeMap;

pub(crate) const OPEN_KEYS: &str = "ABCEGIJKLMNOPQRUVWXYZ";

mod config;
mod service;
mod store;

pub use config::{Prefs, Profile};
pub use service::{Command, Event, Query, Service};
pub use store::CleanupPlan;

// Only live captures carry decoded pixels. They are discarded after the
// first insert, and never become part of a row, a backup or an undo entry.
#[derive(Debug, PartialEq)]
pub(crate) struct Capture {
    pub payload: Payload,
    pub pixels: Option<image::DynamicImage>,
}

// These maintenance commands never start the GUI or register a clipboard listener.
pub(crate) fn maintenance_main() -> Option<std::process::ExitCode> {
    let has = |name: &str| std::env::args_os().skip(1).any(|v| v == name);
    let protect = has("--protect-clipboard");
    let restore = has("--restore-clipboard-backup");
    if !protect && !restore {
        return None;
    }
    let result = (|| -> Result<(), String> {
        if protect == restore {
            return Err("仅可指定一种历史维护操作".into());
        }
        let root = crate::data::root()?;
        let path = root.join("clipboard-rust.sqlite3");
        if restore {
            return store::Store::recover_missing(&path);
        }
        let store = store::Store::protect_existing(&path)?;
        store.verify()?;
        store.backup_due()
    })();
    Some(match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            std::process::ExitCode::FAILURE
        }
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Payload {
    pub text: String,
    pub html: Vec<u8>,
    pub files: Vec<String>,
    pub image: Vec<u8>,
    pub formats: BTreeMap<String, Vec<u8>>,
    pub sensitive: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub file_count: usize,
    pub id: usize,
    pub captured_ms: i64,
    pub favorite: bool,
    pub pinned: bool,
    pub text: String,
    pub files: Vec<String>,
    pub sensitive: bool,
    pub image_size: Option<(u32, u32)>,
    pub rich: bool,
    pub formats_only: bool,
}
