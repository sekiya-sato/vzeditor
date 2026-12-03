//! Git の読み取り（最小限）。UI に依存しない。
//!
//! 読み取り方法は `git` CLI 1 つだけに決めた（`git2` クレートは使わない）。
//! 理由: 依存の追加とバイナリサイズの増加がなく、ユーザーの Git 設定
//! （`.gitconfig` など）をそのまま使えるため。`git` が入っていない環境では
//! 取得に失敗するが、エラーにはせず変更なし・ブランチ名なしとして扱う。
//! 比較対象は HEAD。未コミットの変更だけを扱い、ステージ済みと未ステージの
//! 区別はしない。コミット・push・ステージングは対象外。
//!
//! Git の状態取得は、ファイルを開いたときと保存したときにだけ画面側が
//! バックグラウンドのスレッドで呼ぶ。キー入力のたびには呼ばない。
//! 取得した HEAD 版の行と現在のバッファ内容の差分は、画面側がローカルで
//! 計算し直すため、未保存の変更でもガター表示は更新される。

use crate::diff::{self, DiffKind};
use crate::huge::HUGE_FILE_THRESHOLD;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git 統合の対象にする行数の上限。超えるファイルでは変更行を出さない
/// （ブランチ名だけは表示する）。`diff::unified()` の `MAX_CELLS` による
/// まとめ処理に頼るだけだと、全面書き換えのファイルで全行が変更扱いになるため。
pub const MAX_GIT_FILE_LINES: usize = 200_000;

/// 差分ビューの表示行数の上限。超えた分は「省略しました」と表示する。
pub const MAX_GIT_DIFF_LINES: usize = 500;

/// 変更行の種別（ガター表示用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChangeKind {
    /// HEAD にはない行（緑）
    Added,
    /// 置き換わった行（黄）
    Modified,
    /// 削除された位置（赤。削除された行自体は現在のファイルにないため、
    /// 削除位置の直後の行番号で表す。ファイル末尾の削除は最終行に寄せる）
    Deleted,
}

/// 変更行 1 件（`line` は現在のファイルの 0 始まり行番号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitLineChange {
    pub line: usize,
    pub kind: GitChangeKind,
}

/// ファイルの Git での状態（`file_status()` の結果）。
#[derive(Debug, Clone, Default)]
pub struct GitFileStatus {
    /// Git リポジトリ内か
    pub in_repo: bool,
    /// HEAD（コミット）が存在するか
    pub has_head: bool,
    /// 現在のブランチ名（取得できない・デタッチ HEAD の場合は None）
    pub branch: Option<String>,
    /// HEAD と現在の内容の差分（行単位）
    pub changes: Vec<GitLineChange>,
}

/// HEAD 版の行とブランチ名（画面側がバックグラウンドで取得する分）。
/// `lines` が `None` の場合は、リポジトリ外・HEAD なし・`git` なし・
/// バイナリなどで HEAD 版が読めなかったことを表す。
#[derive(Debug, Clone, Default)]
pub struct GitHead {
    pub branch: Option<String>,
    pub lines: Option<Vec<String>>,
}

/// `path` の HEAD 版の行とブランチ名を返す。失敗してもエラーにしない。
pub fn head_for(path: &Path) -> GitHead {
    let Some(root) = repo_root(path) else {
        return GitHead::default();
    };
    GitHead {
        branch: branch_name_in(&root),
        lines: head_lines_in(&root, path),
    }
}

/// `path` のブランチ名を返す。取得できなければ None。
pub fn branch_name(path: &Path) -> Option<String> {
    repo_root(path).and_then(|root| branch_name_in(&root))
}

/// `path` の HEAD 版の行を返す。リポジトリ外・HEAD なし・追跡対象外の
/// ファイルなどで読めなければ None。追跡されていないファイルは、
/// HEAD 版が空ファイルとして扱われ、空の行一覧（`Some(vec![])`）を返す。
pub fn head_lines(path: &Path) -> Option<Vec<String>> {
    let root = repo_root(path)?;
    head_lines_in(&root, path)
}

/// `path` の Git での状態を返す。`current_lines` は現在のバッファ内容。
/// リポジトリ外・HEAD なし・`git` なしの場合は変更なしとして扱う。
pub fn file_status(path: &Path, current_lines: &[String]) -> GitFileStatus {
    let Some(root) = repo_root(path) else {
        return GitFileStatus::default();
    };
    let has_head = has_head_in(&root);
    let branch = branch_name_in(&root);
    // 巨大ファイルでは Git 統合を無効にする（ブランチ名だけは返す）
    let too_big = std::fs::metadata(path).is_ok_and(|m| m.len() >= HUGE_FILE_THRESHOLD);
    let changes = if has_head && !too_big {
        match head_lines_in(&root, path) {
            Some(head) => changed_lines_for(&head, current_lines),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    GitFileStatus {
        in_repo: true,
        has_head,
        branch,
        changes,
    }
}

/// HEAD 版の行 `head` と現在の行 `current` の差分を、ガター表示用の
/// 変更行一覧に変換する。行数が上限を超える場合は変更なしとして扱う。
/// 同じ行に複数の種別が付く場合は、変更（黄）＞ 追加（緑）＞ 削除（赤）の
/// 優先度で 1 件にまとめる。
pub fn changed_lines_for(head: &[String], current: &[String]) -> Vec<GitLineChange> {
    if head.len() > MAX_GIT_FILE_LINES || current.len() > MAX_GIT_FILE_LINES {
        return Vec::new();
    }
    // 削除位置は現在のファイルの行数を超えることがある（ファイル末尾の削除）。
    // その場合は最終行に寄せ、優先度で 1 件にまとめる。
    let last = current.len().saturating_sub(1);
    let mut by_line: Vec<(usize, GitChangeKind)> = Vec::new();
    for (kind, line) in diff::changed_lines(head, current) {
        let (line, git_kind) = match kind {
            DiffKind::Added => (line, GitChangeKind::Added),
            DiffKind::Modified => (line, GitChangeKind::Modified),
            DiffKind::Removed => (line.min(last), GitChangeKind::Deleted),
            DiffKind::Same | DiffKind::Skip => continue,
        };
        let priority = |k: GitChangeKind| match k {
            GitChangeKind::Modified => 3,
            GitChangeKind::Added => 2,
            GitChangeKind::Deleted => 1,
        };
        match by_line.iter_mut().find(|(l, _)| *l == line) {
            Some((_, old)) if priority(git_kind) > priority(*old) => *old = git_kind,
            Some(_) => {}
            None => by_line.push((line, git_kind)),
        }
    }
    by_line.sort_by_key(|(line, _)| *line);
    by_line
        .into_iter()
        .map(|(line, kind)| GitLineChange { line, kind })
        .collect()
}

/// `path` を含むリポジトリのルート。リポジトリ外・`git` なしは None。
/// `.git` がファイルの場合（worktree / submodule）は、この PR では保証しない。
fn repo_root(path: &Path) -> Option<PathBuf> {
    let dir = absolute_dir(path);
    let out = run_git(&dir, &["rev-parse", "--show-toplevel"])?;
    let root = out.trim();
    if root.is_empty() {
        return None;
    }
    Some(PathBuf::from(root))
}

fn has_head_in(root: &Path) -> bool {
    run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some()
}

fn branch_name_in(root: &Path) -> Option<String> {
    let name = run_git(root, &["symbolic-ref", "--short", "HEAD"])?;
    let name = name.trim();
    if name.is_empty() || name == "HEAD" {
        None
    } else {
        Some(name.to_string())
    }
}

fn head_lines_in(root: &Path, path: &Path) -> Option<Vec<String>> {
    if !has_head_in(root) {
        return None;
    }
    let rel = relative_to_root(root, path)?;
    // `git show` はバイナリもそのまま返すため、NUL があれば対象外とする
    match run_git_bytes(root, &["show", &format!("HEAD:{rel}")]) {
        Some(bytes) if !bytes.contains(&0) => {
            let text = String::from_utf8_lossy(&bytes);
            Some(text.lines().map(str::to_string).collect())
        }
        Some(_) => None,
        None => {
            // HEAD に存在しないファイル（未追跡・ステージ済みの新規ファイル）は、
            // HEAD 版が空ファイルとして扱う。HEAD にあるのに読めなかった場合だけ None。
            if run_git(root, &["cat-file", "-e", &format!("HEAD:{rel}")]).is_none() {
                Some(Vec::new())
            } else {
                None
            }
        }
    }
}

/// `path` の親フォルダを絶対パスで返す（ファイルがまだ存在しない場合も可）。
fn absolute_dir(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    abs.parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `path` を `root` からの相対パス（`/` 区切り）で返す。求まらなければ None。
fn relative_to_root(root: &Path, path: &Path) -> Option<String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    // 正規化できればそれを使い、できなければ絶対パスのまま比べる
    let abs = std::fs::canonicalize(&abs).unwrap_or(abs);
    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let rel = abs.strip_prefix(&root_canon).ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.is_empty() {
        None
    } else {
        Some(rel)
    }
}

/// `git` を `dir` で実行し、成功したときだけ標準出力を文字列で返す。
/// `git` がない・失敗した場合は None（呼び出し側はエラーにしない）。
fn run_git(dir: &Path, args: &[&str]) -> Option<String> {
    let bytes = run_git_bytes(dir, args)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn run_git_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command as ProcCommand;

    /// テスト用の Git リポジトリを作る（`git` CLI を使う）。
    fn test_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vz_git_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = ProcCommand::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} が失敗: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        dir
    }

    fn commit_file(dir: &Path, name: &str, content: &str) {
        fs::write(dir.join(name), content).unwrap();
        let git = |args: &[&str]| {
            let out = ProcCommand::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} が失敗: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["add", name]);
        git(&["commit", "-m", "test"]);
    }

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn test_added_modified_deleted_detected() {
        let dir = test_repo("changes");
        commit_file(&dir, "a.txt", "a\nb\nc\nd\n");
        let path = dir.join("a.txt");
        // b→B に変更、c を削除、末尾に e を追加（未コミット）
        fs::write(&path, "a\nB\nd\ne\n").unwrap();
        let status = file_status(&path, &lines(&["a", "B", "d", "e"]));
        assert!(status.in_repo);
        assert!(status.has_head);
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(
            status.changes,
            vec![
                GitLineChange {
                    line: 1,
                    kind: GitChangeKind::Modified,
                },
                GitLineChange {
                    line: 2,
                    kind: GitChangeKind::Deleted,
                },
                GitLineChange {
                    line: 3,
                    kind: GitChangeKind::Added,
                },
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_outside_repo_is_not_error() {
        let dir = std::env::temp_dir().join(format!("vz_git_test_outside_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        fs::write(&path, "x\n").unwrap();
        let status = file_status(&path, &lines(&["x"]));
        assert!(!status.in_repo);
        assert!(!status.has_head);
        assert_eq!(status.branch, None);
        assert!(status.changes.is_empty());
        assert_eq!(head_lines(&path), None);
        assert_eq!(branch_name(&path), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_repo_without_head_does_not_break() {
        let dir = test_repo("no_head");
        let path = dir.join("a.txt");
        fs::write(&path, "x\ny\n").unwrap();
        // コミットがまだない（HEAD なし）
        let status = file_status(&path, &lines(&["x", "y"]));
        assert!(status.in_repo);
        assert!(!status.has_head);
        assert!(status.changes.is_empty());
        // 差分ビュー用に HEAD 版が読めないことは、呼び出し側で None として扱う
        assert_eq!(head_lines(&path), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_untracked_file_is_all_added() {
        let dir = test_repo("untracked");
        commit_file(&dir, "a.txt", "a\n");
        let path = dir.join("new.txt");
        fs::write(&path, "x\ny\n").unwrap();
        let status = file_status(&path, &lines(&["x", "y"]));
        assert!(status.in_repo);
        assert!(status.has_head);
        assert_eq!(
            status.changes,
            vec![
                GitLineChange {
                    line: 0,
                    kind: GitChangeKind::Added,
                },
                GitLineChange {
                    line: 1,
                    kind: GitChangeKind::Added,
                },
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_no_diff_when_unchanged() {
        let dir = test_repo("clean");
        commit_file(&dir, "a.txt", "a\nb\n");
        let path = dir.join("a.txt");
        let status = file_status(&path, &lines(&["a", "b"]));
        assert!(status.changes.is_empty());
        assert_eq!(status.branch.as_deref(), Some("main"));
        let _ = fs::remove_dir_all(&dir);
    }
}
