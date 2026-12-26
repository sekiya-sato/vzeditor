//! 異常終了に備えた、未保存の編集内容の自動バックアップ。
//!
//! `session/backup/<pid>-<時刻>/` に `session.ini`（状態の記録と同じ形式）と本文を置く。隣の
//! `<pid>-<時刻>.lock` は VZ が動いている間だけロックされるので、ロックを取れたものは持ち主が
//! 終了している。正常に終了するときは両方を消す。

use super::saved_state::recover_interrupted;
use super::{
    publish_saved_state, saved_dir, serialize, serialize_window, unix_nanos, SessionEntry,
    SessionWindow, SESSION_FILE,
};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn backup_root(session_dir: &Path) -> PathBuf {
    session_dir.join("backup")
}

/// 動いている VZ のバックアップ先。
#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    lock_path: PathBuf,
    /// 閉じる（またはプロセスが終わる）とロックが外れる
    lock: File,
}

impl Store {
    pub fn create(session_dir: &Path) -> io::Result<Self> {
        let root = backup_root(session_dir);
        fs::create_dir_all(&root)?;
        let dir = root.join(format!("{}-{}", std::process::id(), unix_nanos()));
        let lock_path = dir.with_extension("lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&lock_path)?;
        lock.try_lock().map_err(io::Error::from)?;
        fs::create_dir(&dir)?;
        // ロックする直前に、起動した別の VZ が持ち主なしと見て消していないか
        if !lock_path.exists() {
            fs::remove_dir(&dir)?;
            return Err(io::Error::other("ロックファイルが消されました"));
        }
        Ok(Self {
            dir,
            lock_path,
            lock,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 未保存の編集が無くなったので、中身を消す。
    pub fn clear(&self) -> io::Result<()> {
        // 途中で落ちても復元の対象にならないよう、session.ini を先に消す
        let listed = self.dir.join(SESSION_FILE);
        if listed.exists() {
            fs::remove_file(listed)?;
        }
        remove_unlisted(&self.dir, &[])
    }

    /// 正常に終了するので、バックアップを消す。
    pub fn close(self) -> io::Result<()> {
        self.clear()?;
        fs::remove_dir(&self.dir)?;
        fs::remove_file(&self.lock_path)?;
        drop(self.lock);
        Ok(())
    }
}

/// `keep` に無いファイルを消す（`session.ini` は残す）。
fn remove_unlisted(dir: &Path, keep: &[OsString]) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != SESSION_FILE && !keep.contains(&name) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// 新しい本文 `files` を書いてから `session.ini` を置き換え、使わなくなった本文を消す。
/// どこで止まっても、直前か今回のどちらかの状態が揃って残る。
pub fn write(
    dir: &Path,
    files: &[(PathBuf, Vec<u8>)],
    entries: &[SessionEntry],
    window: &SessionWindow,
) -> io::Result<()> {
    for (path, bytes) in files {
        write_synced(path, bytes)?;
    }
    let mut text = serialize_window(window);
    text.push_str(&serialize(entries));
    let pending = dir.join("session.tmp");
    write_synced(&pending, text.as_bytes())?;
    fs::rename(&pending, dir.join(SESSION_FILE))?;
    let keep: Vec<_> = entries
        .iter()
        .filter_map(|e| Some(e.temp.as_ref()?.file_name()?.to_owned()))
        .collect();
    remove_unlisted(dir, &keep)
}

/// 異常終了した VZ のバックアップを、記録した状態（`session/saved`）へ移す。移した数を返す。
/// 動いている VZ のものと、移せなかったものには触らない。
/// 復元の途中で異常終了した分も、もう一度復元できるようにして数に含める。
pub fn collect_crashed(session_dir: &Path) -> usize {
    let interrupted = recover_interrupted(&saved_dir(session_dir));
    let Ok(entries) = fs::read_dir(backup_root(session_dir)) else {
        return interrupted;
    };
    let crashed = entries
        .flatten()
        .filter(|entry| collect_one(session_dir, &entry.path()).unwrap_or(false))
        .count();
    interrupted + crashed
}

fn collect_one(session_dir: &Path, lock_path: &Path) -> io::Result<bool> {
    if lock_path.extension().is_none_or(|ext| ext != "lock") {
        return Ok(false);
    }
    let dir = lock_path.with_extension("");
    let pid = dir
        .file_name()
        .and_then(|name| name.to_str()?.split_once('-')?.0.parse().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    let lock = OpenOptions::new().read(true).write(true).open(lock_path)?;
    lock.try_lock().map_err(io::Error::from)?;
    let found = dir.join(SESSION_FILE).is_file();
    if found {
        let saved = saved_dir(session_dir);
        fs::create_dir_all(&saved)?;
        publish_saved_state(&saved, &dir, pid)?;
    } else if dir.is_dir() {
        // 未保存の編集が無かったか、最初の書き込みの途中で終わった
        remove_unlisted(&dir, &[])?;
        fs::remove_dir(&dir)?;
    }
    fs::remove_file(lock_path)?;
    drop(lock);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::super::{saved_state_count, take_saved_state, EntryKind};
    use super::*;

    fn unsaved(dir: &Path, name: &str) -> SessionEntry {
        SessionEntry {
            kind: EntryKind::Unsaved,
            temp: Some(dir.join(name)),
            ..SessionEntry::default()
        }
    }

    fn save(store: &Store, name: &str, text: &str) {
        let file = (store.dir().join(name), text.as_bytes().to_vec());
        let entries = [unsaved(store.dir(), name)];
        write(store.dir(), &[file], &entries, &SessionWindow::default()).unwrap();
    }

    #[test]
    fn only_backups_without_a_living_owner_are_collected() {
        let root = tempfile::tempdir().unwrap();
        let crashed = Store::create(root.path()).unwrap();
        save(&crashed, "1.txt", "old");
        save(&crashed, "2.txt", "new");
        assert!(!crashed.dir().join("1.txt").exists());
        let living = Store::create(root.path()).unwrap();
        save(&living, "1.txt", "living");
        let empty = Store::create(root.path()).unwrap();
        save(&empty, "1.txt", "saved later");
        empty.clear().unwrap();
        assert_eq!(collect_crashed(root.path()), 0);

        // 持ち主が落ちるとロックだけが外れる
        drop(crashed);
        drop(empty);
        assert_eq!(collect_crashed(root.path()), 1);
        assert_eq!(collect_crashed(root.path()), 0);
        let saved = saved_dir(root.path());
        assert_eq!(saved_state_count(&saved), 1);
        let state = take_saved_state(&saved).unwrap();
        assert_eq!(state.pid, std::process::id());
        let temp = state.entries[0].temp.as_ref().unwrap();
        assert_eq!(fs::read_to_string(temp).unwrap(), "new");

        living.close().unwrap();
        assert_eq!(fs::read_dir(backup_root(root.path())).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_write_keeps_the_previous_state() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::create(root.path()).unwrap();
        save(&store, "1.txt", "first");
        let bad = (store.dir().join("missing").join("2.txt"), Vec::new());
        let entries = [unsaved(store.dir(), "2.txt")];
        assert!(write(store.dir(), &[bad], &entries, &SessionWindow::default()).is_err());
        drop(store);
        assert_eq!(collect_crashed(root.path()), 1);
        let state = take_saved_state(&saved_dir(root.path())).unwrap();
        let temp = state.entries[0].temp.as_ref().unwrap();
        assert_eq!(fs::read_to_string(temp).unwrap(), "first");
    }
}
