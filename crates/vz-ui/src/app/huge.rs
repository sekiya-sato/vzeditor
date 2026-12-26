//! 巨大ファイルモード（128MB 以上）の画面側の処理: 行索引の取り込み、裏のスレッドでの保存、
//! ステータスの表示。文書そのものは vz-core の `HugeDoc`（docs/詳細設計_巨大ファイル.md）。

use super::*;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, TryRecvError};
use vz_core::huge::search::{self as huge_search, Matcher};
use vz_core::huge::SavedFile;
use vz_core::search::SearchPattern;
use vz_macro::api::{DeferredReply, Value};

#[derive(Default)]
pub(super) struct HugeBufferState {
    /// 巨大ファイルを裏のスレッドで保存中
    save: Option<HugeSaveJob>,
    /// 文字コードが合わない行があって保存を止めた。確認ダイアログを出すのを待っている
    mixed: Option<(PathBuf, TextEncoding, MixedEncoding)>,
    /// 巨大ファイルの検索（裏のスレッド）
    find: Option<HugeFindJob>,
    /// 巨大ファイルのすべて置換（裏のスレッド）
    replace: Option<HugeReplaceJob>,
    /// 巨大ファイルの行ジャンプで、索引が届くのを待っている行
    pub(super) pending_jump: Option<TextPos>,
    /// 巨大ファイルの横スクロール位置（各行の何文字目から表示するか）
    pub(super) horizontal_col: usize,
    /// 巨大ファイルの折り返し表示で、先頭に表示している (論理行, 行内の表示行)
    pub(super) wrap_top: (usize, usize),
    /// 巨大ファイルの折り返しの計算結果（表示中の行だけ）
    pub(super) wrap_cache: wrap::HugeWrapCache,
    /// 巨大ファイルの折り返し表示のホイールの端数（ピクセル）
    pub(super) wrap_wheel: f32,
}

impl HugeBufferState {
    pub(super) fn is_saving(&self) -> bool {
        self.save.is_some() || self.mixed.is_some()
    }

    pub(super) fn is_replacing(&self) -> bool {
        self.replace.is_some()
    }
}

/// 裏のスレッドで実行中の保存。
struct HugeSaveJob {
    path: PathBuf,
    encoding: TextEncoding,
    /// 保存を始めたときの内容の番号
    rev: u64,
    /// すべて置換の作業ファイルを rename して保存したなら、その作業ファイル
    renamed_work: Option<PathBuf>,
    total: u64,
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<std::io::Result<SavedFile>>,
}

impl Drop for HugeSaveJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl VzEditorApp {
    /// 毎フレーム: 索引を取り込み、保存の終わりを受け取る。作成中・保存中は再描画を頼む。
    pub(super) fn poll_huge_buffers(&mut self, ctx: &egui::Context) {
        let mut busy = false;
        let mut messages = Vec::new();
        for slot in &mut self.buffers {
            if !slot.buffer.is_huge() {
                continue;
            }
            slot.buffer.poll();
            busy |= slot.buffer.huge().is_some_and(HugeDoc::is_indexing);
            let Some(job) = &slot.huge.save else {
                continue;
            };
            busy = true;
            let result = match job.receiver.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => {
                    Err(std::io::Error::other("保存が中断されました"))
                }
            };
            let Some(job) = slot.huge.save.take() else {
                continue;
            };
            if let Some(h) = slot.buffer.huge_mut() {
                h.set_busy(false);
            }
            match result {
                Ok(saved) => {
                    let work = job.renamed_work.as_ref().filter(|_| saved.renamed_work);
                    if let (Some(work), Some(h)) = (work, slot.buffer.huge_mut()) {
                        h.promote_work_file(work, &job.path);
                    }
                    let converted = saved.converted;
                    slot.buffer
                        .finish_huge_save(&job.path, job.encoding, job.rev, saved);
                    // バイト位置が変わるので、保存前の内容で探した検索結果は使えない
                    if converted {
                        slot.huge.find = None;
                    }
                    messages.push(format!(
                        "保存しました（{}）: {}",
                        slot.buffer.encoding,
                        job.path.display()
                    ));
                }
                Err(e) => {
                    let mixed = e.get_ref().and_then(|e| e.downcast_ref::<MixedEncoding>());
                    if let Some(mixed) = mixed {
                        slot.huge.mixed = Some((job.path.clone(), job.encoding, *mixed));
                        messages.push(format!("保存の確認: {mixed}"));
                    } else {
                        messages.push(format!("保存エラー: {e}"));
                        self.quit_after_save = false;
                        self.quit_when_saved = false;
                        self.close_when_saved = None;
                    }
                }
            }
            // 保存後の閉じる・終了・開く処理は、次のフレームで完了を確認する。
            if self.quit_after_save
                || self.quit_when_saved
                || self.close_when_saved.is_some()
                || self.close_after_save.is_some()
                || self.project_open_after_save.is_some()
            {
                ctx.request_repaint();
            }
        }
        if let Some(m) = messages.pop() {
            self.status_message = m;
        }
        self.show_mixed_save_confirm();
        self.poll_huge_tasks();
        busy |= self.huge_task_running();
        // 編集できなかった理由（索引作成中・保存中・表せない文字）
        if let Some(e) = self.cur_buf_mut().take_error() {
            self.status_message = e;
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// 巨大ファイルを保存する。ハードリンクがあるとリンクが切れるので、先に確認する。
    pub(super) fn request_huge_save(&mut self, idx: usize, path: PathBuf, encoding: TextEncoding) {
        let links = vz_platform::file_info::hard_link_count(&path).unwrap_or(1);
        if links > 1 && self.filer_modal.is_none() {
            self.filer_modal = Some(FilerModal::ConfirmHardLinkSave {
                tab_id: self.buffers[idx].tab_id,
                path,
                encoding,
            });
            return;
        }
        self.start_huge_save(idx, path, encoding, OnMixed::Refuse);
    }

    /// 文字コードが合わない行があって止めた保存を、ほかのダイアログが無いときに確認する。
    fn show_mixed_save_confirm(&mut self) {
        if self.filer_modal.is_some() {
            return;
        }
        let waiting = self
            .buffers
            .iter_mut()
            .find_map(|slot| slot.huge.mixed.take().map(|mixed| (slot.tab_id, mixed)));
        if let Some((tab_id, (path, encoding, mixed))) = waiting {
            self.filer_modal = Some(FilerModal::ConfirmMixedSave {
                tab_id,
                path,
                encoding,
                selected: encoding,
                mixed,
            });
        }
    }

    /// 巨大ファイルを裏のスレッドで保存する。保存中は編集できない。
    pub(super) fn start_huge_save(
        &mut self,
        idx: usize,
        path: PathBuf,
        encoding: TextEncoding,
        on_mixed: OnMixed,
    ) {
        if self.buffers[idx].huge.save.is_some() {
            self.status_message = "保存中です".into();
            return;
        }
        self.buffers[idx].huge.mixed = None;
        if self.buffers[idx].huge.is_replacing() {
            self.status_message = "すべて置換中のため保存できません".into();
            self.quit_after_save = false;
            return;
        }
        let Some(h) = self.buffers[idx].buffer.huge_mut() else {
            return;
        };
        let rev = h.current_rev();
        // すべて置換の結果をそのまま保存するなら、作業ファイルを rename するだけで済む
        // （BOM を付けたり文字コードを変えたりするときは全体を書き出す）
        let renamed_work = h
            .whole_work_file()
            .filter(|_| encoding == h.encoding && encoding.bom().is_empty())
            .filter(|_| on_mixed != OnMixed::Convert);
        let snapshot = h.doc_snapshot();
        h.set_busy(true);
        let total = snapshot.len();
        let progress = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let (p, c, target) = (Arc::clone(&progress), Arc::clone(&cancel), path.clone());
        let work = renamed_work.clone();
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("vz-huge-save".into())
            .spawn(move || {
                let result = match work {
                    Some(work) => snapshot.save_work_file(&work, &target, on_mixed, &p, &c),
                    None => snapshot.save(&target, encoding, on_mixed, &p, &c),
                };
                drop(snapshot);
                if sender.send(result).is_ok() {
                    ctx.request_repaint();
                }
            });
        if let Err(e) = spawned {
            if let Some(h) = self.buffers[idx].buffer.huge_mut() {
                h.set_busy(false);
            }
            self.status_message = format!("保存エラー: {e}");
            self.quit_after_save = false;
            return;
        }
        self.buffers[idx].huge.save = Some(HugeSaveJob {
            path,
            encoding,
            rev,
            renamed_work,
            total,
            progress,
            cancel,
            receiver,
        });
        self.status_message = "保存中…".into();
    }

    /// ステータスバーに出す巨大ファイルの状態（索引の作成中・保存中）。
    pub(super) fn huge_status(&self) -> Option<String> {
        let slot = self.cur_slot();
        let h = slot.buffer.huge()?;
        // mmap できずにメモリへ読み込んだときは、そのことも示す
        let mut text = String::from(if h.is_heap_backed() {
            "[巨大・メモリ読込]"
        } else {
            "[巨大]"
        });
        if let Some(job) = &slot.huge.save {
            let done = job.progress.load(Ordering::Relaxed);
            text.push_str(&format!(" 保存中 {}%", percent(done, job.total)));
        } else if let Some(job) = &slot.huge.replace {
            let done = job.progress.load(Ordering::Relaxed);
            text.push_str(&format!(" 置換中 {}%", percent(done, job.total)));
        } else if slot.huge.find.is_some() {
            text.push_str(" 検索中");
        } else if h.is_indexing() {
            let (done, total) = h.index_progress();
            text.push_str(&format!(" 索引 {}%", percent(done, total)));
        }
        Some(text)
    }
}

fn percent(done: u64, total: u64) -> u64 {
    done.saturating_mul(100)
        .checked_div(total)
        .map_or(100, |p| p.min(100))
}

/// 裏のスレッドで実行中の検索（次・前）。
struct HugeFindJob {
    up: bool,
    /// 検索を始めたときの文書の版。変わっていれば、結果の位置は使えない
    revision: u64,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<Option<(u64, u64)>>,
    /// 見つかったが、索引がまだその位置に届いていない
    found: Option<(u64, u64)>,
    macro_reply: Option<DeferredReply>,
}

impl Drop for HugeFindJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// 裏のスレッドで実行中のすべて置換（作業ファイルへの書き出し）。
struct HugeReplaceJob {
    path: PathBuf,
    /// Esc で中止した（スレッドの終わりを待って作業ファイルを消す）
    cancelled: bool,
    total: u64,
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<std::io::Result<u64>>,
}

impl Drop for HugeReplaceJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl VzEditorApp {
    /// 巨大ファイルで次（前）を検索する（裏のスレッド）。結果は `poll_huge_tasks` で選択する。
    /// `then_up` が真なら、見つからないときに選択の先頭から上へ（再検索なしで）探し直す。
    pub(super) fn start_huge_find(
        &mut self,
        pattern: &SearchPattern,
        up: bool,
        wrap: bool,
        then_up: bool,
    ) {
        if let Err(error) = self.try_start_huge_find(pattern, up, wrap, then_up, None) {
            self.status_message = error;
        }
    }

    pub(super) fn try_start_huge_find(
        &mut self,
        pattern: &SearchPattern,
        up: bool,
        wrap: bool,
        then_up: bool,
        macro_reply: Option<DeferredReply>,
    ) -> Result<(), String> {
        let buf = self.cur_buf();
        let h = buf.huge().ok_or("巨大ファイルではありません")?;
        let matcher = Matcher::new(pattern, h.encoding)?;
        let cursor = buf.cursor_pos();
        let (start, end) = buf.selection_range().unwrap_or((cursor, cursor));
        let (Some(start), Some(end)) = (
            h.pos_to_offset(start.0, start.1),
            h.pos_to_offset(end.0, end.1),
        ) else {
            return Err("検索位置の索引を作成中です".into());
        };
        let origin = if up { start } else { end };
        let snapshot = h.doc_snapshot();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::clone(&cancel);
        let ctx = self.egui_ctx.clone();
        std::thread::Builder::new()
            .name("vz-huge-search".into())
            .spawn(move || {
                let hit =
                    huge_search::find(&snapshot, &matcher, origin, up, wrap, &stop).or_else(|| {
                        then_up
                            .then(|| {
                                huge_search::find(&snapshot, &matcher, start, true, false, &stop)
                            })
                            .flatten()
                    });
                drop(snapshot);
                if sender.send(hit).is_ok() {
                    ctx.request_repaint();
                }
            })
            .map_err(|e| format!("検索を開始できません: {e}"))?;
        let revision = self.cur_buf().revision;
        self.cur_slot_mut().huge.find = Some(HugeFindJob {
            up,
            revision,
            cancel,
            receiver,
            found: None,
            macro_reply,
        });
        self.status_message = "検索中…".into();
        Ok(())
    }

    pub(super) fn cancel_macro_finds(&mut self) {
        for slot in &mut self.buffers {
            if slot
                .huge
                .find
                .as_ref()
                .is_some_and(|job| job.macro_reply.is_some())
            {
                slot.huge.find = None;
            }
        }
    }

    /// 巨大ファイルのすべて置換を始める（裏のスレッドで作業ファイルに書き出す）。
    pub(super) fn start_huge_replace_all(
        &mut self,
        pattern: &SearchPattern,
        replacement: &str,
        scope: Option<(TextPos, TextPos)>,
    ) -> Result<(), String> {
        let idx = self.active_buf;
        if self.buffers[idx].huge.replace.is_some() || self.buffers[idx].huge.save.is_some() {
            return Err("保存中・置換中です".into());
        }
        let buf = &self.buffers[idx].buffer;
        let h = buf.huge().ok_or("巨大ファイルではありません")?;
        let matcher = Matcher::new(pattern, h.encoding)?;
        let scope = match scope {
            Some((a, b)) => Some((
                h.pos_to_offset(a.0, a.1).ok_or("索引作成中です")?,
                h.pos_to_offset(b.0, b.1).ok_or("索引作成中です")?,
            )),
            None => None,
        };
        let file = buf.file_path.clone().ok_or("ファイル名がありません")?;
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("vz");
        let work = file.with_file_name(format!(
            ".{name}.vzwork-{}-{}.tmp",
            std::process::id(),
            buf.revision
        ));
        let expand = pattern.expands_captures();
        let replacement = replacement.to_string();
        let Some(h) = self.buffers[idx].buffer.huge_mut() else {
            return Ok(());
        };
        let snapshot = h.doc_snapshot();
        h.set_busy(true);
        let total = snapshot.len();
        let progress = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let (p, c, out) = (Arc::clone(&progress), Arc::clone(&cancel), work.clone());
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("vz-huge-replace".into())
            .spawn(move || {
                let result = huge_search::replace_all_to_file(
                    &snapshot,
                    &matcher,
                    &replacement,
                    expand,
                    scope,
                    &out,
                    &p,
                    &c,
                );
                if result.is_err() {
                    let _ = std::fs::remove_file(&out);
                }
                drop(snapshot);
                if sender.send(result).is_ok() {
                    ctx.request_repaint();
                }
            });
        if let Err(e) = spawned {
            if let Some(h) = self.buffers[idx].buffer.huge_mut() {
                h.set_busy(false);
            }
            return Err(format!("置換を開始できません: {e}"));
        }
        self.buffers[idx].huge.replace = Some(HugeReplaceJob {
            path: work,
            cancelled: false,
            total,
            progress,
            cancel,
            receiver,
        });
        self.status_message = "すべて置換: 書き出し中…".into();
        Ok(())
    }

    /// 巨大ファイルの行ジャンプ。索引がまだ届いていなければ、届いたときに移動する（待つなら true）。
    pub(super) fn huge_jump_or_wait(&mut self, row: usize) -> Result<bool, String> {
        let buf = self.cur_buf();
        let Some(h) = buf.huge() else {
            return Ok(false);
        };
        if row < buf.line_count() {
            return Ok(false);
        }
        if h.is_indexing() {
            self.cur_slot_mut().huge.pending_jump = Some((row, 0));
            self.status_message = format!("索引作成中: {}行に届いたら移動します", row + 1);
            return Ok(true);
        }
        Err(format!("行番号は1〜{}です", buf.line_count()))
    }

    /// 検索・すべて置換・行ジャンプの待ちを処理する（毎フレーム）。
    pub(super) fn poll_huge_tasks(&mut self) {
        let idx = self.active_buf;
        // 行ジャンプ
        if let Some((row, col)) = self.buffers[idx].huge.pending_jump {
            if row < self.buffers[idx].buffer.line_count() {
                self.buffers[idx].huge.pending_jump = None;
                self.move_to_search_position(row, col);
                self.status_message = format!("{}行へ移動しました", row + 1);
            }
        }
        // 検索
        if self.is_running_macro() {
            for (i, slot) in self.buffers.iter_mut().enumerate() {
                if i != idx
                    && slot
                        .huge
                        .find
                        .as_ref()
                        .is_some_and(|job| job.macro_reply.is_some())
                {
                    slot.huge.find = None;
                }
            }
        }
        let revision = self.buffers[idx].buffer.revision;
        if let Some(mut job) = self.buffers[idx]
            .huge
            .find
            .take_if(|job| job.revision != revision)
        {
            // 続けて入力した文字が、選択した一致箇所を置き換えてしまわないようにする
            self.status_message = "検索中に編集したため、検索を中止しました".into();
            if let Some(reply) = job.macro_reply.take() {
                let _ = reply.send(Err(self.status_message.clone()));
            }
        }
        if let Some(job) = &mut self.buffers[idx].huge.find {
            if job.found.is_none() {
                match job.receiver.try_recv() {
                    Ok(Some(hit)) => job.found = Some(hit),
                    Ok(None) => {
                        if let Some(reply) = job.macro_reply.take() {
                            let _ = reply.send(Ok(Value::Bool(false)));
                        }
                        self.buffers[idx].huge.find = None;
                        self.status_message = "一致する文字列が見つかりません".into();
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.buffers[idx].huge.find = None;
                        self.status_message = "一致する文字列が見つかりません".into();
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        if let Some((a, b)) = self.buffers[idx].huge.find.as_ref().and_then(|j| j.found) {
            let positions = self.buffers[idx]
                .buffer
                .huge()
                .and_then(|h| Some((h.offset_to_pos(a)?, h.offset_to_pos(b)?)));
            if let Some((start, end)) = positions {
                if let Some(mut job) = self.buffers[idx].huge.find.take() {
                    // 上検索はカーソルを一致の先頭に置く。
                    self.apply_search_hit(start, end, job.up);
                    if let Some(reply) = job.macro_reply.take() {
                        let _ = reply.send(Ok(Value::Bool(true)));
                    }
                }
            } else {
                self.status_message = "検索結果: 索引作成中（届いたら移動します）".into();
            }
        }
        // すべて置換は、別のタブを表示していても取り込む
        for idx in 0..self.buffers.len() {
            self.poll_huge_replace(idx);
        }
    }

    fn poll_huge_replace(&mut self, idx: usize) {
        let result = match &self.buffers[idx].huge.replace {
            Some(job) => match job.receiver.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err(std::io::Error::other("置換が中断されました")))
                }
            },
            None => None,
        };
        if let Some(result) = result {
            let Some(job) = self.buffers[idx].huge.replace.take() else {
                return;
            };
            if job.cancelled {
                let _ = std::fs::remove_file(&job.path);
                return;
            }
            let buf = &mut self.buffers[idx].buffer;
            if let Some(h) = buf.huge_mut() {
                h.set_busy(false);
            }
            self.status_message = match result {
                Ok(0) => {
                    let _ = std::fs::remove_file(&job.path);
                    "一致する文字列が見つかりません".into()
                }
                Ok(n) => match buf.adopt_huge_work_file(&job.path) {
                    Ok(()) => format!("{n}件を置換しました（Ctrl+Z で戻せます）"),
                    Err(e) => {
                        let _ = std::fs::remove_file(&job.path);
                        format!("置換エラー: {e}")
                    }
                },
                Err(e) => format!("置換エラー: {e}"),
            };
            if idx == self.active_buf {
                self.need_scroll_to_cursor = true;
            } else {
                let name = self.buffers[idx].buffer.display_name();
                self.status_message = format!("{name}: {}", self.status_message);
            }
        }
    }

    /// Esc: 巨大ファイルの検索・すべて置換・行ジャンプの待ちを中止する。中止したら true。
    pub(super) fn cancel_huge_task(&mut self) -> bool {
        let slot = self.cur_slot_mut();
        let replacing = slot.huge.replace.as_mut().filter(|job| !job.cancelled);
        let message = if let Some(job) = replacing {
            // スレッドに中止を伝え、終わったら作業ファイルを消す（書き終えていても取り込まない）
            job.cancel.store(true, Ordering::Relaxed);
            job.cancelled = true;
            if let Some(h) = slot.buffer.huge_mut() {
                h.set_busy(false);
            }
            "すべて置換を中止しました"
        } else if slot.huge.find.take().is_some() {
            "検索を中止しました"
        } else if slot.huge.pending_jump.take().is_some() {
            "行ジャンプを中止しました"
        } else {
            return false;
        };
        self.status_message = message.into();
        true
    }

    /// 巨大ファイルで、検索・置換が実行中か（実行中は再描画を続ける）。
    fn huge_task_running(&self) -> bool {
        let slot = self.cur_slot();
        slot.huge.find.is_some()
            || slot.huge.pending_jump.is_some()
            || self.buffers.iter().any(|slot| slot.huge.is_replacing())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::make_test_app;
    use super::*;

    #[test]
    fn huge_find_wakes_the_editor_when_the_result_is_ready() {
        let dir = std::env::temp_dir().join(format!("vz_huge_find_wake_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("find.txt");
        fs::write(&path, "first\nneedle\n").unwrap();
        let mut buffer = TextBuffer::open_huge(&path).unwrap();
        buffer.huge_mut().unwrap().wait_index();
        let mut app = make_test_app();
        app.buffers = vec![BufferSlot::new(buffer)];

        let ctx = app.egui_ctx.clone();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let (wake, repaint) = mpsc::channel();
        ctx.set_request_repaint_callback(move |request| {
            if request.delay.is_zero() {
                let _ = wake.send(());
            }
        });
        let pattern = SearchPattern::new("needle", &Default::default()).unwrap();
        app.try_start_huge_find(&pattern, false, false, false, None)
            .unwrap();
        let woke = repaint.recv_timeout(std::time::Duration::from_secs(5));
        app.poll_huge_tasks();
        let selection = app.cur_buf().selection_range();

        drop(app);
        fs::remove_dir_all(&dir).unwrap();
        assert!(woke.is_ok(), "検索完了時の即時再描画要求がない");
        assert_eq!(selection, Some(((1, 0), (1, 6))));
    }

    #[test]
    fn huge_search_applies_upward_hit_and_discards_cancelled_hit() {
        let dir = std::env::temp_dir().join(format!("vz_huge_find_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("find.txt");
        fs::write(&path, "abc\nabc\n").unwrap();
        let mut buffer = TextBuffer::open_huge(&path).unwrap();
        buffer.huge_mut().unwrap().wait_index();
        buffer.move_doc_end();
        let mut app = make_test_app();
        app.buffers = vec![BufferSlot::new(buffer)];

        let (sender, receiver) = mpsc::channel();
        let (reply, macro_result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let revision = app.cur_buf().revision;
        app.cur_slot_mut().huge.find = Some(HugeFindJob {
            up: true,
            revision,
            cancel: Arc::clone(&cancel),
            receiver,
            found: None,
            macro_reply: Some(reply),
        });
        sender.send(Some((4, 7))).unwrap();
        app.select_mode = true;
        app.need_scroll_to_cursor = false;
        app.poll_huge_tasks();
        assert!(matches!(macro_result.try_recv(), Ok(Ok(Value::Bool(true)))));
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 3))));
        assert_eq!(app.cur_buf().cursor_pos(), (1, 0));
        assert_eq!(app.status_message, "検索結果　2行 1桁");
        assert!(!app.select_mode);
        assert!(app.need_scroll_to_cursor);

        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let revision = app.cur_buf().revision;
        app.cur_slot_mut().huge.find = Some(HugeFindJob {
            up: true,
            revision,
            cancel: Arc::clone(&cancel),
            receiver,
            found: None,
            macro_reply: None,
        });
        sender.send(Some((0, 3))).unwrap();
        assert!(app.cancel_huge_task());
        assert!(cancel.load(Ordering::Relaxed));
        app.poll_huge_tasks();
        assert_eq!(app.cur_buf().cursor_pos(), (1, 0));
        assert_eq!(app.status_message, "検索を中止しました");

        drop(app);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 検索中に編集したら結果を使わない。すべて置換は、別のタブを表示していても取り込む
    #[test]
    fn huge_results_follow_edits_and_hidden_tabs() {
        let dir = std::env::temp_dir().join(format!("vz_huge_hidden_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        fs::write(&path, "abc\nabc\n").unwrap();
        let mut buffer = TextBuffer::open_huge(&path).unwrap();
        buffer.huge_mut().unwrap().wait_index();
        let mut app = make_test_app();
        app.buffers = vec![BufferSlot::new(buffer)];
        let wait = |app: &mut VzEditorApp| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while app.huge_task_running() {
                assert!(std::time::Instant::now() < deadline);
                app.poll_huge_tasks();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let pattern = SearchPattern::new("abc", &Default::default()).unwrap();
        app.start_huge_find(&pattern, false, true, false);
        app.type_text("x");
        wait(&mut app);
        assert_eq!(app.cur_buf().selection_range(), None);
        assert!(app.status_message.contains("検索中に編集"));

        app.start_huge_replace_all(&pattern, "Z", None).unwrap();
        app.add_buffer(TextBuffer::from_text("other"));
        assert_eq!(app.active_buf, 1);
        wait(&mut app);
        assert!(!app.buffers[0].huge.is_replacing());
        app.buffers[0].buffer.huge_mut().unwrap().wait_index();
        assert_eq!(app.buffers[0].buffer.line(0), "xZ");
        assert_eq!(app.cur_buf().line(0), "other");

        drop(app);
        fs::remove_dir_all(&dir).unwrap();
    }
}
