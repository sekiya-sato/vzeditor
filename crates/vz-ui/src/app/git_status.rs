//! Git の状態取得（バックグラウンド）と差分ビューの表示。
//!
//! Git の読み取りは `git` CLI で行い、ファイルを開いたときと保存したときに
//! だけバックグラウンドのスレッドで取得する。キー入力のたびには取得しない。
//! 取得するのは HEAD 版の行とブランチ名だけで、ガター用の差分は
//! バッファのリビジョンが変わったときにローカルで計算し直すため、
//! 未保存の変更でもガター表示は更新される。

use super::*;
use std::sync::mpsc::{channel, TryRecvError};
use vz_core::git::{self, GitHead};

/// バックグラウンドのスレッドから送る、取得済みの Git 情報。
pub(super) struct GitHeadResult {
    tab_id: usize,
    path: PathBuf,
    branch: Option<String>,
    head: Option<Vec<String>>,
}

/// HEAD 版の行からガター用の変更行を計算し直す（`slot` のリビジョンを記録する）。
fn recompute_git_changes(slot: &mut BufferSlot) {
    match &slot.git_head {
        Some(head) if !slot.buffer.is_huge() => {
            slot.git_changes = git::changed_lines_for(head, slot.buffer.text_lines());
        }
        _ => slot.git_changes.clear(),
    }
    slot.git_changes_rev = slot.buffer.revision;
}

impl VzEditorApp {
    /// バッファの Git 情報をバックグラウンドで取得し直す。
    /// ファイルを開いたときと保存したときにだけ呼ぶ。
    pub(super) fn refresh_git_for_slot(&mut self, idx: usize) {
        let Some(slot) = self.buffers.get_mut(idx) else {
            return;
        };
        slot.git_branch = None;
        slot.git_head = None;
        slot.git_head_fetched = false;
        slot.git_changes.clear();
        slot.git_changes_rev = slot.buffer.revision;
        slot.git_pending = None;
        if slot.buffer.is_huge() {
            return;
        }
        let Some(path) = slot.buffer.file_path.clone() else {
            return;
        };
        let tab_id = slot.tab_id;
        let (tx, rx) = channel::<GitHeadResult>();
        let spawned = std::thread::Builder::new()
            .name("vz-git".to_string())
            .spawn(move || {
                let head: GitHead = git::head_for(&path);
                let _ = tx.send(GitHeadResult {
                    tab_id,
                    path,
                    branch: head.branch,
                    head: head.lines,
                });
            })
            .is_ok();
        if spawned {
            self.buffers[idx].git_pending = Some(rx);
        }
    }

    /// バックグラウンドで取得した Git 情報を受け取る（毎フレーム呼ぶ）。
    pub(super) fn poll_git_status(&mut self, ctx: &egui::Context) {
        let mut any_pending = false;
        let mut repaint = false;
        for idx in 0..self.buffers.len() {
            let Some(rx) = &self.buffers[idx].git_pending else {
                continue;
            };
            match rx.try_recv() {
                Ok(result) => {
                    let slot = &mut self.buffers[idx];
                    if slot.tab_id == result.tab_id
                        && slot.buffer.file_path.as_deref() == Some(result.path.as_path())
                    {
                        slot.git_branch = result.branch;
                        slot.git_head = result.head;
                        slot.git_head_fetched = true;
                        recompute_git_changes(slot);
                        repaint = true;
                    }
                    slot.git_pending = None;
                }
                Err(TryRecvError::Empty) => any_pending = true,
                Err(TryRecvError::Disconnected) => self.buffers[idx].git_pending = None,
            }
        }
        if any_pending {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if repaint {
            ctx.request_repaint();
        }
    }

    /// 表示中のバッファの Git 変更行が古ければ、HEAD 版との差分を計算し直す。
    /// `git` コマンドは呼ばない（ローカルの計算だけ）。
    pub(super) fn refresh_git_changes_if_stale(&mut self) {
        if self.buffers.is_empty() {
            return;
        }
        let idx = self.active_buf;
        let stale = self.buffers[idx].git_head.is_some()
            && self.buffers[idx].git_changes_rev != self.buffers[idx].buffer.revision;
        if stale {
            let slot = &mut self.buffers[idx];
            recompute_git_changes(slot);
        }
    }

    /// Git の差分ビューを開く（ツールメニュー）。読み取り専用。
    pub(super) fn open_git_diff_dialog(&mut self) {
        if self.mode != AppMode::Editor {
            return;
        }
        let idx = self.active_buf;
        let Some(path) = self.buffers[idx].buffer.file_path.clone() else {
            self.status_message = "Gitの差分を表示できるファイルが開かれていません".to_string();
            return;
        };
        if self.buffers[idx].buffer.is_huge() {
            self.status_message = "巨大ファイルではGitの差分を表示できません".to_string();
            return;
        }
        if !self.buffers[idx].git_head_fetched {
            if self.buffers[idx].git_pending.is_none() {
                // 取得が始まっていない場合は、ここで取得し直す
                self.refresh_git_for_slot(idx);
            }
            self.status_message =
                "Gitの情報を取得中です。しばらくしてからもう一度お試しください".to_string();
            return;
        }
        // HEAD 版と現在のバッファ内容の差分（`unified()` を流用する）
        let (branch, diff, total, shown, truncated, message) = {
            let slot = &self.buffers[idx];
            match &slot.git_head {
                None => (
                    None,
                    Vec::new(),
                    0,
                    0,
                    false,
                    Some(
                        "Gitリポジトリ外のファイル、またはHEADがまだないため差分を表示できません"
                            .to_string(),
                    ),
                ),
                Some(head) => {
                    let diff = diff::unified(head, slot.buffer.text_lines(), 3);
                    if diff.is_empty() {
                        (
                            None,
                            Vec::new(),
                            0,
                            0,
                            false,
                            Some("HEADとの差分はありません".to_string()),
                        )
                    } else {
                        let total = diff.len();
                        let shown = total.min(git::MAX_GIT_DIFF_LINES);
                        (
                            slot.git_branch.clone(),
                            diff.into_iter().take(shown).collect(),
                            total,
                            shown,
                            total > shown,
                            None,
                        )
                    }
                }
            }
        };
        if let Some(message) = message {
            self.status_message = message;
            return;
        }
        self.filer_modal = Some(FilerModal::GitDiff {
            path,
            branch,
            diff,
            total,
            shown,
            truncated,
        });
    }
}

/// `unified()` の表示行から、エディターへ移動する行番号（0 始まり）を求める。
/// 行番号が読めない行（省略行など）は None。
pub(super) fn git_diff_target_line(text: &str, kind: DiffKind) -> Option<usize> {
    let mut parts = text.split_whitespace();
    let num: usize = match kind {
        DiffKind::Added => parts.next()?.parse().ok()?,
        DiffKind::Same => {
            parts.next()?;
            parts.next()?.parse().ok()?
        }
        DiffKind::Removed => parts.next()?.parse().ok()?,
        DiffKind::Modified | DiffKind::Skip => return None,
    };
    Some(num.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_git_diff_target_line() {
        // `unified()` の表示形式（行番号は 1 始まり）から 0 始まりの行番号を求める
        assert_eq!(
            git_diff_target_line("          3 + foo", DiffKind::Added),
            Some(2)
        );
        assert_eq!(
            git_diff_target_line("    2     3   foo", DiffKind::Same),
            Some(2)
        );
        assert_eq!(
            git_diff_target_line("    2       - foo", DiffKind::Removed),
            Some(1)
        );
        assert_eq!(git_diff_target_line("...", DiffKind::Skip), None);
    }
}
