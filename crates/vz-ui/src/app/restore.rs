//! 利用者向けの状態の記録・復元と、リリースでも使うセッション処理。

use super::*;
use std::io::{BufWriter, Write};
use std::time::{Duration, UNIX_EPOCH};

pub(super) fn stamp_to_record(stamp: Option<FileStamp>) -> Option<(u64, u64)> {
    let (time, len) = stamp?;
    let ns = time.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    Some((u64::try_from(ns).ok()?, len))
}

pub(super) fn stamp_from_record(stamp: Option<(u64, u64)>) -> Option<FileStamp> {
    stamp.map(|(ns, len)| (UNIX_EPOCH + Duration::from_nanos(ns), len))
}

/// 起動時に記録した状態が残っていたときの答え。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SavedRestoreAnswer {
    /// 古いものから 1 つ戻す
    Restore,
    /// 戻さずに記録を残す
    Keep,
    /// 残っている記録をすべて削除する
    Discard,
}

impl VzEditorApp {
    /// Alt+Shift+F4: 状態を `session/saved/<pid>` に記録して終了する（ファイルは上書きしない）。
    /// 記録できなければ終了を中止する。
    pub(super) fn save_state_and_quit(&mut self, ctx: &egui::Context) {
        // 同じフレームで閉じる要求とキーの両方から呼ばれても、記録は 1 回だけ
        if self.allow_close || self.is_filer_op_running() {
            return;
        }
        let result = session::session_dir()
            .ok_or_else(|| std::io::Error::other("設定フォルダがありません"))
            .and_then(|d| self.save_state_to(&session::saved_dir(&d)));
        match result {
            Ok(_) => self.close_now(ctx),
            Err(e) => {
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                self.status_message = format!("状態を記録できないため終了を中止しました: {e}");
            }
        }
    }

    /// Alt+Shift+F4 のキー。モーダル表示中も受け付けるよう、ほかのキー処理より先に取り出す。
    pub(super) fn handle_save_state_key(&mut self, ctx: &egui::Context) {
        let mut hit = false;
        ctx.input_mut(|i| {
            i.events.retain(|ev| {
                let Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } = ev
                else {
                    return true;
                };
                if window_style_key_action(*key, *physical_key, *modifiers)
                    != Some(MenuAction::SaveStateAndQuit)
                {
                    return true;
                }
                hit |= *pressed;
                false
            });
        });
        if hit {
            self.save_state_and_quit(ctx);
        }
    }

    /// 起動時の Shift を OS から読めない環境（Linux）: 起動直後のフレームで Shift が押されていれば記録を戻す。
    pub(super) fn poll_shift_restore(&mut self, ctx: &egui::Context) {
        let Some(until) = self.shift_restore_until else {
            return;
        };
        if std::time::Instant::now() >= until {
            self.shift_restore_until = None;
            if let Some(dir) = session::session_dir() {
                let crashed = session::backup::collect_crashed(&dir);
                self.ask_saved_restore(&session::saved_dir(&dir), crashed);
            }
            return;
        }
        if ctx.input(|i| i.modifiers.shift) {
            self.shift_restore_until = None;
            if let Some(dir) = session::session_dir() {
                session::backup::collect_crashed(&dir);
                self.restore_saved_state_from(&session::saved_dir(&dir));
                self.sync_window_title(ctx);
                // 位置の合わせ直しは次のフレームで行う
                ctx.request_repaint();
            }
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// `saved` に自分の状態を書いて公開する。公開したフォルダを返す。
    pub(super) fn save_state_to(&mut self, saved: &Path) -> std::io::Result<PathBuf> {
        let writing = session::begin_saved_state(saved)?;
        let published = self
            .save_session(&writing)
            .and_then(|()| session::publish_saved_state(saved, &writing, std::process::id()));
        if published.is_err() {
            let _ = fs::remove_dir_all(&writing);
        }
        published
    }

    /// Shift を押さずに起動したとき: `saved` に記録が残っていれば復元するか尋ねる。
    /// `crashed` はそのうち、異常終了した VZ の自動バックアップの数。
    pub(super) fn ask_saved_restore(&mut self, saved: &Path, crashed: usize) {
        let count = session::saved_state_count(saved);
        if count > 0 && self.filer_modal.is_none() {
            self.filer_modal = Some(FilerModal::ConfirmSavedRestore {
                count,
                crashed,
                shown: std::time::Instant::now(),
            });
        }
    }

    /// 起動時の確認の答え。
    pub(super) fn answer_saved_restore(
        &mut self,
        ctx: &egui::Context,
        saved: &Path,
        answer: SavedRestoreAnswer,
    ) {
        match answer {
            SavedRestoreAnswer::Restore => {
                self.restore_saved_state_from(saved);
                self.sync_window_title(ctx);
                // 位置の合わせ直しは次のフレームで行う
                ctx.request_repaint();
            }
            SavedRestoreAnswer::Keep => {
                self.status_message =
                    "記録した状態は残しています（Shift を押して起動しても復元できます）".into();
            }
            SavedRestoreAnswer::Discard => {
                self.status_message = match session::discard_saved_states(saved) {
                    Ok(n) => format!("記録した状態を {n} 件破棄しました"),
                    Err(e) => format!("記録した状態を破棄できません: {e}"),
                };
            }
        }
    }

    /// Shift を押して起動したとき: `saved` の記録を PID の小さい順に 1 つ戻す。無ければ何もしない。
    pub(super) fn restore_saved_state_from(&mut self, saved: &Path) {
        let Some(state) = session::take_saved_state(saved) else {
            return;
        };
        let failed = self.restore_entries(&state.entries);
        self.apply_session_window(state.window.clone());
        if let Err(e) = session::finish_saved_state(saved, &state, &failed) {
            self.status_message = format!("記録の後始末に失敗しました: {e}");
        }
        if let Some(backup) = &mut self.backup {
            backup.write_soon();
        }
    }

    /// 編集内容を一時保存し、バッファ・画面・ウィンドウの状態を記録する。
    pub(super) fn save_session(&self, dir: &Path) -> std::io::Result<()> {
        if self.buffers.iter().any(|slot| slot.huge.is_saving()) {
            return Err(std::io::Error::other("巨大ファイルを保存中です"));
        }
        if self.buffers.iter().any(|slot| slot.huge.is_replacing()) {
            return Err(std::io::Error::other(
                "巨大ファイルのすべて置換を実行中です",
            ));
        }
        fs::create_dir_all(dir)?;
        let entries = self.session_entries(&mut |idx| {
            let buf = &self.buffers[idx].buffer;
            let temp = if buf.is_huge() {
                let temp = session::huge_edits_path(dir, idx);
                buf.write_huge_edits(&temp).map_err(|e| {
                    std::io::Error::other(format!(
                        "{}: 編集内容の一時保存: {e}",
                        buf.display_name()
                    ))
                })?;
                temp
            } else {
                let temp = session::temp_path(dir, idx);
                write_buffer_text(buf, &temp)?;
                temp
            };
            Ok(Some(temp))
        })?;
        session::write_session(dir, &entries, &self.capture_session_window())
    }

    /// バッファ・画面の状態を記録の項目にする。未保存の本文は `store`（バッファの位置を受け取る）が
    /// 書いてファイルを返す。None なら本文を残さず、ファイルを開き直すだけの項目にする。
    pub(super) fn session_entries(
        &self,
        store: &mut dyn FnMut(usize) -> std::io::Result<Option<PathBuf>>,
    ) -> std::io::Result<Vec<SessionEntry>> {
        let mut entries = Vec::new();
        for idx in 0..self.buffers.len() {
            if self.buffers[idx].is_untouched_untitled() {
                continue;
            }
            let active = idx == self.active_buf;
            let slot = &self.buffers[idx];
            // ファイルを開いていないプロジェクトタブは、タブだけを残す
            if slot.project.is_some()
                && slot.buffer.file_path.is_none()
                && !slot.buffer.dirty
                && slot.conflict_of.is_none()
            {
                self.push_project_entries(&mut entries, idx, false);
                continue;
            }
            // 衝突の確認待ちの無題バッファは、次の復元でも確認する
            if let Some(origin) = &slot.conflict_of {
                let temp = store(idx)?;
                entries.push(SessionEntry {
                    kind: EntryKind::Conflict,
                    line: slot.buffer.cursor_line,
                    col: slot.buffer.cursor_col,
                    markdown_view: false,
                    active,
                    crlf: slot.buffer.line_ending == "\r\n",
                    payload_eol: Some(slot.buffer.line_ending),
                    encoding: None,
                    disk_stamp: None,
                    temp,
                    path: Some(std::path::absolute(origin)?),
                });
                self.push_project_entries(&mut entries, idx, true);
                continue;
            }
            let buf = &slot.buffer;
            let mut entry = SessionEntry {
                kind: EntryKind::File,
                line: buf.cursor_line,
                col: buf.cursor_col,
                markdown_view: slot.markdown.visible,
                active,
                crlf: buf.line_ending == "\r\n",
                payload_eol: None,
                encoding: None,
                disk_stamp: None,
                temp: None,
                path: buf
                    .file_path
                    .as_deref()
                    .map(std::path::absolute)
                    .transpose()?,
            };
            if buf.is_huge() && buf.dirty {
                entry.temp = store(idx)?;
                if entry.temp.is_some() {
                    entry.kind = EntryKind::HugeEdits;
                }
            } else if buf.dirty || buf.file_path.is_none() {
                entry.kind = EntryKind::Unsaved;
                entry.temp = store(idx)?;
                entry.payload_eol = Some(buf.line_ending);
                // 元のファイルの文字コードと、読み込んだ時点の状態（外部変更の検知用）も戻す
                entry.encoding = Some(buf.encoding.label().to_string());
                entry.disk_stamp = stamp_to_record(buf.disk_stamp);
            }
            entries.push(entry);
            self.push_project_entries(&mut entries, idx, true);
        }
        // ターミナルは起動したフォルダ、ブラウザはタブごとに表示中の URL を残す（シェルの中身は戻せない）
        if let Some(term) = &self.terminal {
            entries.push(tool_entry(
                EntryKind::Terminal,
                self.mode == AppMode::Terminal,
                Some(term.cwd().to_path_buf()),
            ));
        }
        for (i, tab) in self.browsers.iter().enumerate() {
            let selected = i == self.active_browser;
            let mut entry = tool_entry(
                EntryKind::Browser,
                selected && self.mode == AppMode::Browser,
                tab.session_url().map(PathBuf::from),
            );
            // 選択中のタブ（ブラウザを表示していなくても残す）
            entry.line = usize::from(selected);
            entries.push(entry);
        }
        entries.push(tool_entry(
            EntryKind::FilerLeft,
            self.mode == AppMode::Filer,
            Some(self.filer.left.current_dir.clone()),
        ));
        entries.push(tool_entry(
            EntryKind::FilerRight,
            false,
            Some(self.filer.right.current_dir.clone()),
        ));
        Ok(entries)
    }

    /// プロジェクトタブなら、ルート・行番号・開いていたフォルダの行を足す。
    /// `with_buffer` は直前の行がこのタブのファイルか（false はファイルを開いていないタブ）。
    fn push_project_entries(&self, entries: &mut Vec<SessionEntry>, idx: usize, with_buffer: bool) {
        let Some(tree) = &self.buffers[idx].project else {
            return;
        };
        let mut entry = tool_entry(
            EntryKind::Project,
            !with_buffer && idx == self.active_buf,
            Some(tree.root().to_path_buf()),
        );
        entry.line = usize::from(self.project_line_numbers);
        entry.col = usize::from(with_buffer);
        entries.push(entry);
        for dir in tree.expanded_dirs() {
            entries.push(tool_entry(
                EntryKind::ProjectOpen,
                false,
                Some(dir.to_path_buf()),
            ));
        }
        // AI セッション表示（F4）: 表示中・表示していた URL（一度も出していなければ書かない）
        if let Some(entry) = self.agents.session_entry() {
            entries.push(entry);
        }
    }

    /// 記録したプロジェクトタブを戻す。`last` は直前に戻したバッファ（そのタブのファイル）の位置。
    /// 戻したタブの位置を返す（フォルダが無いなどで戻せなければ None）。
    fn restore_project_entry(&mut self, e: &SessionEntry, last: Option<usize>) -> Option<usize> {
        if self.project_slot_idx().is_some() {
            return None;
        }
        let root = e.path.clone()?;
        let tree = vz_core::project::ProjectTree::new(root).ok()?;
        self.project_line_numbers = e.line == 1;
        let idx = if e.col == 1 {
            let idx = last?;
            self.buffers[idx].project = Some(tree);
            idx
        } else {
            let mut slot = BufferSlot::new(TextBuffer::new());
            slot.project = Some(tree);
            self.add_buffer_slot(slot);
            self.active_buf
        };
        Some(idx)
    }

    /// 未保存の編集を戻したバッファを加える。同じファイルを変更なしで開いていれば、それと入れ替える。
    fn add_restored_buffer(&mut self, buf: TextBuffer) {
        let clean = buf
            .file_path
            .as_deref()
            .and_then(|path| self.find_buffer_by_path(path))
            .filter(|&i| {
                let slot = &self.buffers[i];
                !slot.buffer.dirty && slot.project.is_none()
            });
        match clean {
            Some(idx) => {
                self.buffers[idx] = BufferSlot::new(buf);
                self.active_buf = idx;
            }
            None => self.add_buffer(buf),
        }
    }

    /// 記録した項目を開き直す。戻せなかった項目（未保存の編集）を返す。
    /// 一時保存の本文は消さない（呼び出し側が復元を終えてから、記録ごと消す）。
    pub(super) fn restore_entries(&mut self, entries: &[SessionEntry]) -> Vec<SessionEntry> {
        self.restore_entries_with(entries, false)
    }

    pub(super) fn restore_entries_with(
        &mut self,
        entries: &[SessionEntry],
        defer_cleanup: bool,
    ) -> Vec<SessionEntry> {
        let mut failed = Vec::new();
        if entries.is_empty() {
            return failed;
        }
        // 復元で開き直すファイルは、利用者が開いたものではないので履歴に記録しない
        self.history_paused = true;
        let mut active: Option<usize> = None;
        let mut restored = 0usize;
        let mut left_dir = None;
        let mut right_dir = None;
        // 表示していた画面（無ければエディター）
        let mut tool_mode: Option<AppMode> = None;
        // 戻せなかった未保存の編集（理由）
        let mut errors: Vec<String> = Vec::new();
        // 直前に戻したバッファ（プロジェクトの行が続けばそのタブにする）と、戻したプロジェクトタブ
        let mut last_buffer: Option<usize> = None;
        let mut project: Option<usize> = None;
        for e in entries {
            let ok = match e.kind {
                EntryKind::Project => {
                    project = self.restore_project_entry(e, last_buffer);
                    if project.is_none() && defer_cleanup {
                        failed.push(e.clone());
                    }
                    if let Some(idx) = project.filter(|_| e.active && e.col == 0) {
                        active = Some(idx);
                    }
                    continue;
                }
                EntryKind::ProjectOpen => {
                    let tree = project.and_then(|i| self.buffers[i].project.as_mut());
                    if let (Some(tree), Some(dir)) = (tree, e.path.as_deref()) {
                        tree.restore_expanded(dir);
                    }
                    continue;
                }
                EntryKind::AgentsView => {
                    if project.is_some() {
                        let url = e.path.as_ref().map(|u| u.to_string_lossy().into_owned());
                        self.agents.restore(url, e.active);
                    }
                    continue;
                }
                EntryKind::Terminal => {
                    // シェルは最初のフレームで起動する（再描画の要求に egui の Context が要る）
                    if let Some(cwd) = e.path.clone().filter(|d| d.is_dir()) {
                        self.pending_terminal_cwd = Some(cwd);
                        if e.active {
                            tool_mode = Some(AppMode::Terminal);
                        }
                    } else if defer_cleanup {
                        failed.push(e.clone());
                    }
                    continue;
                }
                EntryKind::Browser => {
                    let url = e.path.as_ref().map(|u| u.to_string_lossy().into_owned());
                    self.browsers.push(browser_view::BrowserTab::new(url));
                    if e.line == 1 || e.active {
                        self.active_browser = self.browsers.len() - 1;
                    }
                    if e.active {
                        tool_mode = Some(AppMode::Browser);
                    }
                    continue;
                }
                EntryKind::FilerLeft => {
                    left_dir = Some(e);
                    if e.active {
                        tool_mode = Some(AppMode::Filer);
                    }
                    continue;
                }
                EntryKind::FilerRight => {
                    right_dir = Some(e);
                    continue;
                }
                EntryKind::File => {
                    let path = e.path.clone().unwrap_or_default();
                    let before = self.buffers.len();
                    self.open_paths(vec![path.clone()], true);
                    // 開けた（または既に開いていた）ときだけ active_buf がそのファイルを指す
                    self.cur_buf().file_path.as_deref() == Some(path.as_path())
                        || self.buffers.len() > before
                }
                EntryKind::Unsaved => {
                    let temp = e.temp.clone().unwrap_or_default();
                    match fs::read_to_string(&temp) {
                        Ok(text) => {
                            let mut buf = restored_text_buffer(&text, e);
                            buf.dirty = true;
                            buf.revision = 1;
                            buf.file_path = e.path.clone();
                            if let Some(enc) =
                                e.encoding.as_deref().and_then(TextEncoding::from_label)
                            {
                                buf.encoding = enc;
                            }
                            buf.disk_stamp = stamp_from_record(e.disk_stamp);
                            self.add_restored_buffer(buf);
                            true
                        }
                        Err(err) => {
                            let name = e.path.as_deref().map(file_name_or_path);
                            errors
                                .push(format!("{}: {err}", name.unwrap_or_else(|| "無題".into())));
                            // 一時的に読めないだけかもしれないので、本文があれば記録に残す
                            if err.kind() != std::io::ErrorKind::NotFound && !defer_cleanup {
                                failed.push(e.clone());
                            }
                            false
                        }
                    }
                }
                EntryKind::HugeEdits => {
                    let temp = e.temp.clone().unwrap_or_default();
                    let path = e.path.clone().unwrap_or_default();
                    match TextBuffer::open_huge_with_edits(&path, &temp) {
                        Ok(buf) => {
                            self.add_restored_buffer(buf);
                            true
                        }
                        Err(err) => {
                            // 戻せなければファイルだけを開き、一時保存はセッションのフォルダに残す
                            errors.push(format!("{}: {err}", path.display()));
                            failed.push(e.clone());
                            let before = self.buffers.len();
                            self.open_paths(vec![path.clone()], true);
                            self.buffers.len() > before
                        }
                    }
                }
                EntryKind::Conflict => {
                    let temp = e.temp.clone().unwrap_or_default();
                    let origin = e.path.clone().unwrap_or_default();
                    match fs::read_to_string(&temp) {
                        Ok(text) => {
                            let mut buf = restored_text_buffer(&text, e);
                            buf.dirty = true;
                            buf.revision = 1;
                            self.add_buffer(buf);
                            self.cur_slot_mut().conflict_of = Some(origin.clone());
                            self.conflict_queue.push(origin);
                            true
                        }
                        Err(err) => {
                            let name = e.path.as_deref().map(file_name_or_path);
                            errors
                                .push(format!("{}: {err}", name.unwrap_or_else(|| "無題".into())));
                            // 一時的に読めないだけかもしれないので、本文があれば記録に残す
                            if err.kind() != std::io::ErrorKind::NotFound && !defer_cleanup {
                                failed.push(e.clone());
                            }
                            false
                        }
                    }
                }
            };
            if !ok {
                last_buffer = None;
                if defer_cleanup && e.kind != EntryKind::HugeEdits {
                    failed.push(e.clone());
                }
                continue;
            }
            restored += 1;
            last_buffer = Some(self.active_buf);
            let slot = self.cur_slot_mut();
            slot.buffer.set_cursor(e.line, e.col);
            slot.markdown.visible = e.markdown_view && slot.buffer.is_markdown();
            slot.markdown.scroll_dirty = true;
            if e.active {
                active = Some(self.active_buf);
            }
        }
        if let Some(idx) = active {
            self.switch_buffer_to(idx);
        }
        for (pane, entry) in [
            (&mut self.filer.left, left_dir),
            (&mut self.filer.right, right_dir),
        ] {
            if let Some(entry) = entry {
                let opened = entry
                    .path
                    .as_ref()
                    .is_some_and(|path| pane.enter_dir(path.clone()).is_ok());
                if !opened && defer_cleanup {
                    failed.push(entry.clone());
                }
            }
        }
        self.mode = tool_mode.unwrap_or(AppMode::Editor);
        self.return_mode = AppMode::Editor;
        self.need_scroll_to_cursor = true;
        let buffer_entries = entries
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    EntryKind::File
                        | EntryKind::Unsaved
                        | EntryKind::Conflict
                        | EntryKind::HugeEdits
                )
            })
            .count();
        self.status_message =
            format!("前回の状態を復元しました: {restored} / {buffer_entries} 個のバッファ");
        if !errors.is_empty() {
            self.status_message = format!(
                "未保存の編集を戻せませんでした（一時保存は設定フォルダに残しました）: {}",
                errors.join(" / ")
            );
        }
        self.history_paused = false;
        failed
    }
}

pub(super) fn write_buffer_text(buf: &TextBuffer, path: &Path) -> std::io::Result<()> {
    let mut out = BufWriter::new(fs::File::create(path)?);
    buf.write_text(&mut out)?;
    out.flush()
}

/// 新形式は本文の改行を保持し、旧形式は記録された CRLF フラグを使う。
pub(super) fn restored_text_buffer(text: &str, entry: &SessionEntry) -> TextBuffer {
    if let Some(eol) = entry.payload_eol {
        let mut buf = TextBuffer::from_text(text);
        buf.line_ending = eol;
        buf
    } else {
        let mut buf = TextBuffer::from_lines(text.split('\n').map(String::from).collect());
        buf.line_ending = if entry.crlf { "\r\n" } else { "\n" };
        buf
    }
}

/// ファイラー・ターミナル・ブラウザの保存項目。
pub(super) fn tool_entry(kind: EntryKind, active: bool, path: Option<PathBuf>) -> SessionEntry {
    SessionEntry {
        kind,
        line: 0,
        col: 0,
        markdown_view: false,
        active,
        crlf: false,
        payload_eol: None,
        encoding: None,
        disk_stamp: None,
        temp: None,
        path,
    }
}

/// OS の閉じる要求が Alt+Shift+F4 によるものか（Alt と Shift が押されている）。
/// WebView にフォーカスがあると egui にキーが届かないため、OS のキー状態も見る。
pub(super) fn close_by_alt_shift_f4(ctx: &egui::Context) -> bool {
    let m = ctx.input(|i| i.modifiers);
    (m.alt && m.shift) || vz_platform::keyboard::alt_shift_held() == Some(true)
}
