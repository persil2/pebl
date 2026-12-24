//! The user's notes: `notes.json` in the app data folder, newest edit first. Changes are queued at once and written a moment
//! later on a thread; whatever is still queued goes out when pebl quits or Windows ends the session.
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

const FILE: &str = "notes.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub text: String,
    /// Last changed (Unix ms).
    pub edited: u64,
}

/// What waits to be written, and where.
static QUEUED: Mutex<Option<(PathBuf, Vec<Note>)>> = Mutex::new(None);
/// One write at a time, in order.
static WRITING: Mutex<()> = Mutex::new(());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The saved notes. Err: a file is there but can't be read; it must not be written over.
pub fn load(dir: &Path) -> Result<Vec<Note>, ()> {
    match std::fs::read(dir.join(FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(()),
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ()),
    }
}

pub fn queue(dir: &Path, notes: &[Note]) {
    *lock(&QUEUED) = Some((dir.into(), notes.to_vec()));
}

/// Writes what is queued; false if it could not (it stays queued).
pub fn flush() -> bool {
    let _one = lock(&WRITING);
    let Some((dir, notes)) = lock(&QUEUED).take() else { return true };
    let saved = save(&dir, &notes).is_ok();
    if !saved {
        lock(&QUEUED).get_or_insert((dir, notes));
    }
    saved
}

fn save(dir: &Path, notes: &[Note]) -> std::io::Result<()> {
    replace(dir, FILE, &serde_json::to_vec(notes)?)
}

/// Writes `name` in `dir` by way of `<name>.tmp`, on the disk before it takes the old file's place: a power cut must not
/// cost the notes (or the 2FA accounts).
pub fn replace(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    let mut file = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, dir.join(name))
}

#[test]
fn saved_and_never_written_over_when_unreadable() {
    let dir = std::env::temp_dir().join(format!("pebl-notes-{}", std::process::id()));
    assert_eq!(load(&dir), Ok(vec![]));
    let notes = vec![Note { id: 1, text: "one\ntwo \u{1f600}".into(), edited: 5 }];
    queue(&dir, &[]);
    queue(&dir, &notes);
    assert!(flush() && flush());
    assert_eq!(load(&dir), Ok(notes));
    std::fs::write(dir.join(FILE), "[{").unwrap();
    assert_eq!(load(&dir), Err(()));
    let _ = std::fs::remove_dir_all(dir);
}
