use super::{
    parse_in, parse_window, serialize, unix_nanos, FileLock, SessionEntry, SessionWindow,
    SESSION_FILE,
};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

// --- Alt+Shift+F4 で記録した状態（vz ごと。Shift を押して起動すると 1 つずつ戻す） ---

const SAVED_DIR: &str = "saved";
const WRITING_PREFIX: &str = ".writing-";
const RESTORING_PREFIX: &str = "restoring-";

/// vz ごとの記録を置くフォルダ（`session/saved`）。
pub fn saved_dir(session_dir: &Path) -> PathBuf {
    session_dir.join(SAVED_DIR)
}

/// 記録したフォルダ（復元中）。
#[derive(Debug)]
pub struct SavedState {
    /// 復元中のフォルダ（`restoring-<記録した pid>-<時刻>`）
    pub dir: PathBuf,
    /// 記録した vz のプロセス ID（戻せなかった分の再公開に使う）
    pub pid: u32,
    pub entries: Vec<SessionEntry>,
    /// 記録したウィンドウの位置と仮想デスクトップ
    pub window: SessionWindow,
    /// `restoring-….lock` のロック。復元の途中で終わった VZ の記録を、次の VZ が見分けるために持つ
    _lock: FileLock,
}

/// 公開済みの記録の名前（`<pid>` / `<pid>-<k>`）を (pid, k) にする。
fn parse_saved_name(name: &str) -> Option<(u32, u32)> {
    let (pid, k) = match name.split_once('-') {
        Some((pid, k)) => (pid, k.parse().ok()?),
        None => (name, 0),
    };
    Some((pid.parse().ok()?, k))
}

/// Windows ではウイルス対策ソフトなどが開いていると改名が一時的に失敗するので、少し待って試し直す。
fn rename_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut result = fs::rename(from, to);
    for _ in 0..3 {
        if result.is_ok() || to.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        result = fs::rename(from, to);
    }
    result
}

/// 書き込み用のフォルダ（`.writing-<pid>`）を空にして作る。
pub fn begin_saved_state(saved: &Path) -> io::Result<PathBuf> {
    let dir = saved.join(format!("{WRITING_PREFIX}{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// 書き終えたフォルダを `<pid>`（ふさがっていれば `<pid>-<k>`）へ改名して公開する。
pub fn publish_saved_state(saved: &Path, from: &Path, pid: u32) -> io::Result<PathBuf> {
    for k in 0..1000u32 {
        let name = if k == 0 {
            pid.to_string()
        } else {
            format!("{pid}-{k}")
        };
        let to = saved.join(name);
        if to.exists() {
            continue;
        }
        match rename_retry(from, &to) {
            Ok(()) => return Ok(to),
            // 同時に同じ名前が作られた場合は次の番号へ
            Err(_) if to.exists() => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("記録の名前が足りません"))
}

/// 公開済みの記録（`session.ini` があるもの）を名前の (pid, k) と組にして返す。
fn published_states(saved: &Path) -> Vec<((u32, u32), PathBuf)> {
    let Ok(dir) = fs::read_dir(saved) else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| {
            let key = parse_saved_name(&e.file_name().to_string_lossy())?;
            let path = e.path();
            path.join(SESSION_FILE).is_file().then_some((key, path))
        })
        .collect()
}

/// 残っている記録の数（起動時に復元するか尋ねるのに使う）。
pub fn saved_state_count(saved: &Path) -> usize {
    published_states(saved).len()
}

/// 残っている記録をすべて削除する（書き込み中・復元中のフォルダは消さない）。消した数を返す。
pub fn discard_saved_states(saved: &Path) -> io::Result<usize> {
    let mut removed = 0;
    for (_, path) in published_states(saved) {
        match fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            // 同時に起動した vz が先に受け取った
            Err(_) if !path.exists() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

/// PID の小さい順に記録を 1 つ受け取る（改名に成功した 1 プロセスだけが受け取る）。無ければ None。
pub fn take_saved_state(saved: &Path) -> Option<SavedState> {
    let mut candidates = published_states(saved);
    candidates.sort();
    let stamp = unix_nanos();
    for ((pid, _), path) in candidates {
        let dir = saved.join(format!("{RESTORING_PREFIX}{pid}-{stamp}"));
        // フォルダより先にロックし、復元中の記録を別の VZ が拾わないようにする
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.with_extension("lock"))
            .ok()?;
        let Ok(lock) = FileLock::try_new(lock) else {
            continue;
        };
        if rename_retry(&path, &dir).is_err() {
            drop(lock);
            let _ = fs::remove_file(dir.with_extension("lock"));
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join(SESSION_FILE)) else {
            // 読めない記録は消さずに戻す
            let _ = rename_retry(&dir, &path);
            drop(lock);
            let _ = fs::remove_file(dir.with_extension("lock"));
            continue;
        };
        let entries = parse_in(&dir, &text);
        let window = parse_window(&text);
        return Some(SavedState {
            dir,
            pid,
            entries,
            window,
            _lock: lock,
        });
    }
    None
}

/// 復元の途中で終わった VZ の記録を、もう一度復元できるよう元の名前に戻す。戻した数を返す。
pub(super) fn recover_interrupted(saved: &Path) -> usize {
    let Ok(entries) = fs::read_dir(saved) else {
        return 0;
    };
    let mut recovered = 0;
    for dir in entries.flatten().map(|entry| entry.path()) {
        let pid = dir
            .file_name()
            .and_then(|name| name.to_str()?.strip_prefix(RESTORING_PREFIX))
            .and_then(|name| name.split_once('-')?.0.parse().ok());
        let Some(pid) = pid.filter(|_| dir.is_dir()) else {
            continue;
        };
        let lock_path = dir.with_extension("lock");
        // ロックを取れなければ、別の VZ が復元している
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path);
        let Some(lock) = lock.and_then(FileLock::try_new).ok() else {
            continue;
        };
        if dir.join(SESSION_FILE).is_file() && publish_saved_state(saved, &dir, pid).is_ok() {
            recovered += 1;
        }
        drop(lock);
        let _ = fs::remove_file(lock_path);
    }
    recovered
}

/// 復元を終える。`failed`（戻せなかった項目）が無ければフォルダを消し、
/// あればその項目だけを `session.ini` に書き直して再公開する（次の Shift 起動で試し直す）。
/// ウィンドウの行は書かない（試し直す vz の位置を動かさないため）。
pub fn finish_saved_state(
    saved: &Path,
    state: &SavedState,
    failed: &[SessionEntry],
) -> io::Result<()> {
    let result = if failed.is_empty() {
        fs::remove_dir_all(&state.dir)
    } else {
        fs::write(state.dir.join(SESSION_FILE), serialize(failed)).and_then(|()| {
            // 戻せた分の本文は、残す項目を書き終えてから消す
            for temp in state.entries.iter().filter_map(|e| e.temp.as_ref()) {
                if !failed.iter().any(|e| e.temp.as_ref() == Some(temp)) {
                    let _ = fs::remove_file(temp);
                }
            }
            publish_saved_state(saved, &state.dir, state.pid).map(|_| ())
        })
    };
    if result.is_ok() {
        // ロックしたまま消す（消す前に外すと、別の VZ が拾おうとする）
        let _ = fs::remove_file(state.dir.with_extension("lock"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(saved: &Path, pid: u32, ini: &[u8]) {
        let dir = begin_saved_state(saved).unwrap();
        fs::write(dir.join(SESSION_FILE), ini).unwrap();
        publish_saved_state(saved, &dir, pid).unwrap();
    }

    /// 復元の途中で終わった記録は戻し、復元中の記録には触らない
    #[test]
    fn interrupted_restores_are_published_again() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path();
        record(saved, 12, b"");
        let state = take_saved_state(saved).unwrap();
        assert_eq!(recover_interrupted(saved), 0);
        assert_eq!(saved_state_count(saved), 0);
        drop(state);
        assert_eq!(recover_interrupted(saved), 1);
        let state = take_saved_state(saved).unwrap();
        assert_eq!(state.pid, 12);
        finish_saved_state(saved, &state, &[]).unwrap();
        assert_eq!(fs::read_dir(saved).unwrap().count(), 0);
    }

    /// `session.ini` を読めない記録は消さない
    #[test]
    fn unreadable_records_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path();
        record(saved, 12, b"\xFF\xFF");
        assert!(take_saved_state(saved).is_none());
        assert_eq!(saved_state_count(saved), 1);
        assert_eq!(fs::read_dir(saved).unwrap().count(), 1);
    }

    #[test]
    fn test_parse_saved_name() {
        assert_eq!(parse_saved_name("123"), Some((123, 0)));
        assert_eq!(parse_saved_name("123-2"), Some((123, 2)));
        assert_eq!(parse_saved_name(".writing-123"), None);
        assert_eq!(parse_saved_name("restoring-1-2"), None);
        assert_eq!(parse_saved_name("abc"), None);
    }
}
