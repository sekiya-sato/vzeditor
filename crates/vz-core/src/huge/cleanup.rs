//! 孤児の作業ファイルの掃除（起動時）。
//!
//! すべて置換の作業ファイル `.<名前>.vzwork-<プロセスID>-<番号>.tmp` と、
//! 保存の一時ファイル `.<名前>.vzsave.tmp` のうち、対応する VZ プロセスが
//! 存在しないものを消す。ユーザーのファイルを誤って消さないよう、
//! ファイル名のパターンは厳密に判定する（`parse_work_file_name`）。
//! 消せない場合は放っておく。
//!
//! 作業ファイル名にはプロセス ID が入っているので、そのプロセスが生きているかで
//! 孤児かを決められる。保存の一時ファイルにはプロセス ID が無いので、
//! ほかに VZ プロセスが動いていないときにだけ消す（Linux では /proc を見る。
//! ほかの OS ではほかの VZ プロセスがいるか分からないので消さない）。

use std::path::{Path, PathBuf};

/// 作業ファイルの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkFileKind {
    /// すべて置換の作業ファイル。値は作ったプロセスの ID。
    ReplaceWork(u32),
    /// 保存の一時ファイル。
    SaveTemp,
}

/// ファイル名が VZ の作業ファイルなら、その種類を返す。厳密なパターンだけを受け付ける。
///
/// - すべて置換: `.<名前>.vzwork-<プロセスID>-<番号>.tmp`
///   （`<名前>` は空でなく、`<プロセスID>` と `<番号>` は 10 進の数字だけ）
/// - 保存: `.<名前>.vzsave.tmp`（`<名前>` は空でない）
///
/// それ以外（先頭の `.` が無いもの、番号が数字でないもの、`.tmp` の後に
/// まだ文字が続くものなど）は `None` を返す。
pub fn parse_work_file_name(name: &str) -> Option<WorkFileKind> {
    let rest = name.strip_prefix('.')?.strip_suffix(".tmp")?;
    if rest.is_empty() {
        return None;
    }
    if let Some(stem) = rest.strip_suffix(".vzsave") {
        if !stem.is_empty() && !stem.contains(['/', '\\']) {
            return Some(WorkFileKind::SaveTemp);
        }
        return None;
    }
    let (stem, tail) = rest.rsplit_once(".vzwork-")?;
    if stem.is_empty() || stem.contains(['/', '\\']) {
        return None;
    }
    let (pid, num) = tail.split_once('-')?;
    if pid.is_empty() || num.is_empty() {
        return None;
    }
    if !pid.bytes().all(|b| b.is_ascii_digit()) || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    pid.parse::<u32>().ok().map(WorkFileKind::ReplaceWork)
}

/// プロセスが生きているか。分からなければ `None`（分からないときは消さない）。
fn process_alive(pid: u32) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        Some(Path::new(&format!("/proc/{pid}")).exists())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// 自分以外の VZ プロセスが動いているか。分からなければ `true`（消さない側に倒す）。
fn other_vz_process_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return true;
        };
        let mine = std::process::id();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Ok(pid) = name.to_str().unwrap_or("").parse::<u32>() else {
                continue;
            };
            if pid == mine {
                continue;
            }
            let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            let first = cmdline.split(|&b| b == 0).next().unwrap_or(&[]);
            let first = String::from_utf8_lossy(first);
            let base = first.rsplit('/').next().unwrap_or("");
            if base == "vz" || base == "vzeditor" {
                return true;
            }
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// 掃除の結果。
#[derive(Debug, Default)]
pub struct CleanupReport {
    /// 掃除したフォルダ。
    pub dir: PathBuf,
    /// 消したファイル。
    pub removed: Vec<PathBuf>,
    /// 対応するプロセスが生きている（または生きているか分からない）ため残したファイル。
    pub kept_live: Vec<PathBuf>,
    /// 消そうとして消せなかったファイルとその理由。
    pub failed: Vec<(PathBuf, String)>,
    /// フォルダが読めなかったときの理由。
    pub dir_error: Option<String>,
}

impl CleanupReport {
    /// 消したファイルの数。
    pub fn removed_count(&self) -> usize {
        self.removed.len()
    }
}

/// `dir` にある孤児の作業ファイルを消す。ユーザーのファイルや、
/// 対応するプロセスが生きている作業ファイルは消さない。
pub fn cleanup_orphan_work_files(dir: &Path) -> CleanupReport {
    let mut report = CleanupReport {
        dir: dir.to_path_buf(),
        ..CleanupReport::default()
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        report.dir_error = Some(format!("フォルダを読めません: {}", dir.display()));
        return report;
    };
    let mine = std::process::id();
    let other_vz = other_vz_process_running();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type().map(|t| t.is_file()) else {
            continue;
        };
        if !kind {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(parsed) = parse_work_file_name(name) else {
            continue;
        };
        let path = entry.path();
        let orphan = match parsed {
            WorkFileKind::ReplaceWork(pid) => {
                if pid == mine {
                    false
                } else {
                    match process_alive(pid) {
                        Some(alive) => !alive,
                        // 生きているか分からなければ、消さずに残す
                        None => false,
                    }
                }
            }
            // 保存の一時ファイルは、ほかに VZ プロセスが動いていないときにだけ消す
            WorkFileKind::SaveTemp => !other_vz,
        };
        if !orphan {
            report.kept_live.push(path);
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => report.removed.push(path),
            Err(e) => report.failed.push((path, e.to_string())),
        }
    }
    report
}

/// 複数のフォルダを掃除する。
pub fn cleanup_orphan_work_files_in(dirs: &[PathBuf]) -> Vec<CleanupReport> {
    dirs.iter().map(|d| cleanup_orphan_work_files(d)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_work_file_name() {
        assert_eq!(
            parse_work_file_name(".a.txt.vzwork-123-4.tmp"),
            Some(WorkFileKind::ReplaceWork(123))
        );
        assert_eq!(
            parse_work_file_name(".a.txt.vzsave.tmp"),
            Some(WorkFileKind::SaveTemp)
        );
        // 先頭の `.` が無いものは対象外
        assert_eq!(parse_work_file_name("a.txt.vzwork-123-4.tmp"), None);
        // 番号が数字でないものは対象外
        assert_eq!(parse_work_file_name(".a.txt.vzwork-abc-4.tmp"), None);
        assert_eq!(parse_work_file_name(".a.txt.vzwork-123-x.tmp"), None);
        // 番号が足りないものは対象外
        assert_eq!(parse_work_file_name(".a.txt.vzwork-123.tmp"), None);
        // `.tmp` の後に文字が続くものは対象外
        assert_eq!(parse_work_file_name(".a.txt.vzwork-123-4.tmp.bak"), None);
        assert_eq!(parse_work_file_name(".a.txt.vzsave.bak"), None);
        // 名前が空のものは対象外
        assert_eq!(parse_work_file_name(".vzsave.tmp"), None);
        assert_eq!(parse_work_file_name(".vzwork-1-2.tmp"), None);
        assert_eq!(parse_work_file_name(".tmp"), None);
        // ただのユーザーファイルは対象外
        assert_eq!(parse_work_file_name("notes.txt"), None);
        assert_eq!(parse_work_file_name(".hidden.txt"), None);
    }

    #[test]
    fn test_cleanup_removes_only_orphans() {
        let dir = std::env::temp_dir().join(format!("vz_cleanup_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mine = std::process::id();
        // 孤児: 存在しないプロセス ID（Linux の PID の上限を大きく超える値）
        let orphan_work = dir.join(".a.txt.vzwork-4000000-3.tmp");
        let orphan_save = dir.join(".a.txt.vzsave.tmp");
        // 生きているプロセス（自分）の作業ファイルは残す
        let live_work = dir.join(format!(".a.txt.vzwork-{mine}-3.tmp"));
        // パターンに合わないものは残す
        let not_target = dir.join("a.txt.vzwork-4000000-3.tmp");
        let bad_pid = dir.join(".a.txt.vzwork-abc-3.tmp");
        let user_file = dir.join("notes.txt");
        for p in [
            &orphan_work,
            &orphan_save,
            &live_work,
            &not_target,
            &bad_pid,
            &user_file,
        ] {
            std::fs::write(p, b"x").unwrap();
        }
        let report = cleanup_orphan_work_files(&dir);
        assert!(!orphan_work.exists(), "{report:?}");
        assert!(!orphan_save.exists(), "{report:?}");
        assert!(live_work.exists(), "{report:?}");
        assert!(not_target.exists(), "{report:?}");
        assert!(bad_pid.exists(), "{report:?}");
        assert!(user_file.exists(), "{report:?}");
        assert_eq!(report.removed.len(), 2, "{report:?}");
        assert_eq!(report.kept_live, vec![live_work.clone()], "{report:?}");
        assert!(report.dir_error.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_cleanup_missing_dir() {
        let dir = std::env::temp_dir().join(format!("vz_cleanup_missing_{}", std::process::id()));
        let report = cleanup_orphan_work_files(&dir);
        assert!(report.dir_error.is_some());
        assert!(report.removed.is_empty());
    }
}
