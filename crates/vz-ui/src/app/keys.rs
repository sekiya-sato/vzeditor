//! サクラ互換のキー処理と、それが使う編集操作（選択・切り取り・貼り付けなど）。

use super::function_keys::FKeyLayer;
use super::*;

impl VzEditorApp {
    /// フレームの最後にクリップボードへ書き出す（内部クリップボードにも保持）。
    pub(super) fn copy_to_clipboard(&mut self, text: String) {
        self.internal_clipboard = text.clone();
        self.clipboard_out = Some(text);
    }

    pub(super) fn view_mode_guard(&mut self) -> bool {
        if self.is_markdown_view() {
            self.status_message =
                "ビューモード中は編集できません (Ctrl+Shift+V で編集モードへ)".to_string();
            return true;
        }
        false
    }

    /// 選択範囲、選択が無ければ現在行（改行を含む）を返す。
    pub(super) fn selection_or_line_range(&self) -> (TextPos, TextPos) {
        let buf = self.cur_buf();
        if let Some(range) = buf.selection_range() {
            return range;
        }
        buf.line_range(buf.cursor_line)
    }

    /// サクラの切り取り（Ctrl+X / Shift+Del / F7）。選択が無ければ現在行を切り取る。
    pub(super) fn sakura_cut(&mut self) {
        let what = if self.cur_buf().has_selection() {
            "選択範囲"
        } else {
            "現在行"
        };
        let (start, end) = self.selection_or_line_range();
        self.sakura_cut_range(start, end, false, what);
    }

    /// サクラのコピー（Ctrl+C / Ctrl+Ins / F8）。選択が無ければ現在行、ビューモードでは全文。
    pub(super) fn sakura_copy(&mut self) {
        let (text, msg) = if self.is_markdown_view() {
            match self.markdown_selected_text() {
                Some(text) => (text, "選択範囲をコピーしました"),
                None => (
                    self.cur_buf().text_lines().join(self.cur_buf().line_ending),
                    "ドキュメント全体をコピーしました",
                ),
            }
        } else {
            let (start, end) = self.selection_or_line_range();
            let buf = self.cur_buf();
            if let Err(e) = buf.check_copy(start, end) {
                self.status_message = e;
                return;
            }
            let msg = if buf.has_selection() {
                "選択範囲をコピーしました"
            } else {
                "現在行をコピーしました"
            };
            (buf.text_in_range(start, end), msg)
        };
        self.copy_to_clipboard(text);
        self.select_mode = false;
        self.status_message = msg.to_string();
    }

    pub(super) fn copy_special_line(&mut self) {
        let (row, _) = self.cur_buf().cursor_pos();
        if let Err(e) = self.cur_buf().check_copy((row, 0), (row, usize::MAX)) {
            self.status_message = e;
            return;
        }
        let line = self.cur_buf().current_line_str();
        let text = line
            .rsplit_once('.')
            .map_or(line.as_ref(), |(prefix, _)| prefix);
        self.copy_to_clipboard(text.to_owned());
        self.status_message = "特殊行コピーを実行しました".to_string();
    }

    /// 文字入力・IME 確定。上書きモードならカーソル位置の文字を置き換える（貼り付けは常に挿入）。
    pub(super) fn type_text(&mut self, text: &str) {
        if self.overwrite_mode {
            self.cur_buf_mut().overwrite_text(text);
        } else {
            self.cur_buf_mut().insert_text(text);
        }
    }

    /// Ins: 挿入 / 上書きを切り替える。
    pub(super) fn toggle_overwrite_mode(&mut self) {
        self.overwrite_mode = !self.overwrite_mode;
        self.status_message = if self.overwrite_mode {
            "上書きモード (Ins で挿入に戻す)".to_string()
        } else {
            "挿入モード".to_string()
        };
    }

    /// 編集メニュー: 改行時の自動インデントを切り替えて保存する。
    pub(super) fn toggle_auto_indent(&mut self) {
        self.auto_indent = !self.auto_indent;
        self.status_message = if self.auto_indent {
            "自動インデント: オン".to_string()
        } else {
            "自動インデント: オフ".to_string()
        };
        self.save_settings();
    }

    /// 表示中のタブで行番号を出すか（プロジェクトタブはタブ専用の状態）。
    pub(super) fn line_numbers_visible(&self) -> bool {
        if self.cur_slot().project.is_some() {
            self.project_line_numbers
        } else {
            self.show_line_numbers
        }
    }

    /// 編集メニュー / Alt+Shift+L: 行番号の表示を切り替える。
    /// 通常のタブは設定に保存し、プロジェクトタブはそのタブだけ切り替える（保存しない）。
    pub(super) fn toggle_line_numbers(&mut self) {
        let shown = if self.cur_slot().project.is_some() {
            self.project_line_numbers = !self.project_line_numbers;
            self.project_line_numbers
        } else {
            self.show_line_numbers = !self.show_line_numbers;
            self.save_settings();
            self.show_line_numbers
        };
        self.status_message = if shown {
            "行番号: 表示".to_string()
        } else {
            "行番号: 非表示".to_string()
        };
    }

    /// Enter・Ctrl+M の改行。自動インデントがオンなら行頭のタブ・半角スペースを引き継ぐ。
    pub(super) fn insert_newline_key(&mut self) {
        if self.auto_indent {
            self.cur_buf_mut().insert_newline_with_indent();
        } else {
            self.cur_buf_mut().insert_newline();
        }
    }

    /// 貼り付け（選択中は置き換え）。
    pub(super) fn sakura_paste_text(&mut self, text: &str) {
        if self.view_mode_guard() || text.is_empty() {
            return;
        }
        self.cur_buf_mut().insert_text(text);
        self.select_mode = false;
        self.need_scroll_to_cursor = true;
    }

    /// 行の複製（Shift+F10 / Ctrl+I）。
    pub(super) fn sakura_duplicate_line(&mut self) {
        if !self.view_mode_guard() {
            self.cur_buf_mut().duplicate_line();
            self.need_scroll_to_cursor = true;
        }
    }

    /// 選択行の並べ替え（Alt+A 昇順 / Alt+D 降順）。
    pub(super) fn sort_selected_lines(&mut self, desc: bool) {
        if self.mode != AppMode::Editor || self.view_mode_guard() {
            return;
        }
        if self.cur_buf_mut().sort_selected_lines(desc) {
            self.need_scroll_to_cursor = true;
            self.status_message = if desc {
                "選択行を降順に並べ替えました"
            } else {
                "選択行を昇順に並べ替えました"
            }
            .to_string();
        } else {
            self.status_message = "並べ替える行を 2 行以上選択してください".to_string();
        }
    }

    /// 選択行（選択なしは現在行）の行頭 / 行末の空白削除（Alt+L / Alt+Shift+R）。
    pub(super) fn trim_line_whitespace(&mut self, leading: bool) {
        if self.mode != AppMode::Editor || self.view_mode_guard() {
            return;
        }
        self.cur_buf_mut().trim_line_whitespace(leading);
        self.need_scroll_to_cursor = true;
        self.status_message = if leading {
            "行頭の空白を削除しました"
        } else {
            "行末の空白を削除しました"
        }
        .to_string();
    }

    /// 選択行（選択なしは現在行）を 1 行上 / 下へ移す（Alt+Shift+↑ / ↓）。
    pub(super) fn move_selected_lines(&mut self, down: bool) {
        if self.mode != AppMode::Editor || self.view_mode_guard() {
            return;
        }
        if self.cur_buf_mut().move_selected_lines(down) {
            self.need_scroll_to_cursor = true;
        } else {
            self.status_message = if down {
                "これより下へは移動できません"
            } else {
                "これより上へは移動できません"
            }
            .to_string();
        }
    }

    /// 選択行の連続する重複行を 1 行にする（Alt+M）。
    pub(super) fn remove_duplicate_lines(&mut self) {
        if self.mode != AppMode::Editor || self.view_mode_guard() {
            return;
        }
        self.status_message = match self.cur_buf_mut().remove_duplicate_lines() {
            Some(0) => "連続する重複行はありません".to_string(),
            Some(n) => {
                self.need_scroll_to_cursor = true;
                format!("重複する {n} 行を削除しました")
            }
            None => "重複を調べる行を 2 行以上選択してください".to_string(),
        };
    }

    /// 選択行（選択なしは現在行）の TAB を空白 4 つにする（Ctrl+Alt+F5）。
    pub(super) fn tabs_to_spaces(&mut self) {
        if self.mode != AppMode::Editor || self.view_mode_guard() {
            return;
        }
        let revision = self.cur_buf().revision;
        self.cur_buf_mut().tabs_to_spaces();
        self.status_message = if self.cur_buf().revision == revision {
            "TAB はありません"
        } else {
            self.need_scroll_to_cursor = true;
            "TAB を空白に変換しました"
        }
        .to_string();
    }

    /// 現在の日付・時刻を chrono の書式で挿入する（Alt+; / Alt+:。選択中は置き換え）。
    pub(super) fn insert_now(&mut self, format: &str) {
        if self.mode == AppMode::Editor {
            let text = chrono::Local::now().format(format).to_string();
            self.sakura_paste_text(&text);
        }
    }

    /// 編集中のファイルのフルパスをコピーする。with_pos なら `vz -g` で開ける
    /// `フルパス:行:桁` にする（Ctrl+\ / Ctrl+^）。
    pub(super) fn copy_file_path(&mut self, with_pos: bool) {
        let Some(path) = &self.cur_buf().file_path else {
            self.status_message = "無題のためパスがありません".to_string();
            return;
        };
        // Windows の正規化パス（\\?\C:\...）は普通の形へ戻す
        let shown = path.to_string_lossy();
        let mut text = shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_string();
        if with_pos {
            let (line, col) = self.cur_buf().cursor_pos();
            text.push_str(&format!(":{}:{}", line + 1, col + 1));
        }
        self.status_message = format!("コピーしました: {text}");
        self.copy_to_clipboard(text);
    }

    /// カーソル行を画面の中央に表示する（Ctrl+H）。
    pub(super) fn center_cursor_line(&mut self) {
        if self.mode == AppMode::Editor && !self.is_markdown_view() {
            self.need_scroll_to_cursor = true;
            self.center_cursor_line = true;
        }
    }

    /// 貼り付ける文字列（システムのクリップボード、取れなければ内部クリップボード）。
    pub(super) fn clipboard_text(&self) -> String {
        clipboard::read_text().unwrap_or_else(|| self.internal_clipboard.clone())
    }

    /// F9 の貼り付け（システムのクリップボード、無ければ内部クリップボード）。
    pub(super) fn sakura_paste_from_clipboard(&mut self) {
        let text = self.clipboard_text();
        if text.is_empty() {
            self.status_message = "クリップボードが空です".to_string();
        } else {
            self.sakura_paste_text(&text);
        }
    }

    /// 範囲を切り取る（delete_only なら削除のみ）。
    pub(super) fn sakura_cut_range(
        &mut self,
        start: TextPos,
        end: TextPos,
        delete_only: bool,
        what: &str,
    ) {
        if self.view_mode_guard() {
            return;
        }
        if !delete_only {
            if let Err(e) = self.cur_buf().check_copy(start, end) {
                self.status_message = e;
                return;
            }
        }
        if let Some(text) = self.cur_buf_mut().delete_range(start, end) {
            if delete_only {
                self.status_message = format!("{what}を削除しました");
            } else {
                self.copy_to_clipboard(text);
                self.status_message = format!("{what}を切り取りました");
            }
        }
        self.select_mode = false;
        self.need_scroll_to_cursor = true;
    }

    /// カーソル位置の括弧の対へ移動する（Ctrl+[ / Ctrl+]）。範囲選択モードでは選択を広げる。
    pub(super) fn goto_matching_bracket(&mut self) {
        /// 巨大ファイルで探す文字数の上限（操作を待たせない）
        const HUGE_LIMIT: usize = 10_000_000;
        if self.view_mode_guard() {
            return;
        }
        let limit = if self.cur_buf().is_huge() {
            HUGE_LIMIT
        } else {
            usize::MAX
        };
        let Some((_, (line, col))) = self.cur_buf().bracket_pair_at_cursor(limit) else {
            self.status_message = "カーソル位置に対になる括弧がありません".to_string();
            return;
        };
        let select = self.select_mode;
        let buf = self.cur_buf_mut();
        if select {
            buf.begin_selection_if_none();
        } else {
            buf.clear_selection();
        }
        buf.set_cursor(line, col);
        self.need_scroll_to_cursor = true;
    }

    /// 単語単位で移動した先の位置（カーソルは動かさない）。
    pub(super) fn word_boundary_pos(&mut self, right: bool) -> TextPos {
        let buf = self.cur_buf_mut();
        let cur = buf.cursor_pos();
        if right {
            buf.move_word_right();
        } else {
            buf.move_word_left();
        }
        let pos = buf.cursor_pos();
        buf.set_cursor(cur.0, cur.1);
        pos
    }

    pub(super) fn toggle_select_mode(&mut self) {
        if self.view_mode_guard() {
            return;
        }
        self.select_mode = !self.select_mode;
        if self.select_mode {
            let buf = self.cur_buf_mut();
            let pos = buf.cursor_pos();
            buf.anchor = Some(pos);
            self.status_message = "範囲選択開始（移動キーで選択、Esc で解除）".to_string();
        } else {
            self.status_message = "範囲選択モードを終了しました".to_string();
        }
    }

    /// Markdown ビューの 1 ページ分のスクロール量。
    pub(super) fn md_page_step(&self) -> f32 {
        (self.cur_slot().markdown.viewport_h * 0.85).max(self.line_height * 4.0)
    }

    /// ファイル操作の Ctrl キー（編集画面と Markdown ビューで共通）。処理したら true。
    fn file_key(&mut self, key: Key, shift: bool) -> bool {
        match key {
            Key::N => self.new_empty_buffer(),
            Key::O => self.trigger_open(),
            Key::S if shift => self.trigger_save_as(),
            Key::S => self.trigger_save(),
            _ => return false,
        }
        true
    }

    /// Markdown ビューでのスクロールキー（両方のキー割り当て共通。Ctrl+P の印刷はサクラ互換の経路）。
    pub(super) fn md_view_key(&mut self, key: Key, ctrl: bool) -> bool {
        let page = self.md_page_step();
        match (key, ctrl) {
            (Key::ArrowUp, _) => self.scroll_markdown_by(-self.line_height * 2.5),
            (Key::ArrowDown, _) => self.scroll_markdown_by(self.line_height * 2.5),
            (Key::PageUp, _) => self.scroll_markdown_by(-page),
            (Key::PageDown, _) | (Key::Space, false) => self.scroll_markdown_by(page),
            (Key::Home, _) => self.scroll_markdown_to_top(),
            (Key::End, _) => self.scroll_markdown_to_bottom(),
            (Key::P, true) => self.open_print_dialog(),
            (Key::A, true) => self.select_all_markdown(),
            _ => return ctrl,
        }
        true
    }

    /// サクラエディタ互換のキー処理（エディター画面）。処理したら true。
    /// Ctrl+X / C / V、Shift+Del、Ctrl+Ins、Shift+Ins は egui が Cut / Copy / Paste イベントに
    /// 変換するため、ここではなく handle_editor_events で扱う。
    pub(super) fn handle_sakura_key(
        &mut self,
        key: Key,
        modifiers: egui::Modifiers,
        in_md_view: bool,
    ) -> bool {
        let ctrl = modifiers.ctrl || modifiers.command;
        let shift = modifiers.shift;
        if modifiers.alt {
            // Alt 系は透過・最前面・送信・Markdown 切替（handle_events で処理済み）
            return false;
        }

        if ctrl && !shift {
            let dialog = match key {
                Key::F => Some(SearchDialog::Find),
                Key::R => Some(SearchDialog::Replace),
                Key::G => Some(SearchDialog::Grep),
                Key::J => Some(SearchDialog::Jump),
                _ => None,
            };
            if let Some(dialog) = dialog {
                self.open_search_dialog(dialog);
                return true;
            }
            if key == Key::Backslash {
                self.copy_file_path(false);
                return true;
            }
            if is_copy_location_key(key, vz_platform::keyboard::has_caret_key) {
                self.copy_file_path(true);
                return true;
            }
        }
        // Ctrl+Shift+F1 は表示欄の修飾キーの段とは別に扱う。
        if key == Key::F1 && ctrl && shift {
            self.show_help = false;
            self.show_about = true;
            return true;
        }
        if !(ctrl && shift) {
            let layer = FKeyLayer::from_modifiers(modifiers);
            if let Some(action) = self.editor_fkey_action(key, layer) {
                self.execute_editor_action(action);
                return true;
            }
        }
        if matches!(
            key,
            Key::F2 | Key::F3 | Key::F5 | Key::F6 | Key::F7 | Key::F9 | Key::F10 | Key::F12
        ) {
            self.status_message = format!("{key:?} はサクラ互換でまだ対応していません");
            return true;
        }

        if key == Key::Escape {
            if self.cancel_huge_task() {
                // 巨大ファイルの検索・置換の実行中は中止だけ
            } else if in_md_view && self.clear_markdown_selection() {
                self.status_message = "範囲選択を解除しました".to_string();
            } else if self.cur_buf().anchor.is_some() || self.select_mode {
                self.cur_buf_mut().clear_selection();
                self.select_mode = false;
                self.status_message = "範囲選択を解除しました".to_string();
            } else if self.show_help {
                self.show_help = false;
            } else {
                self.enter_filer();
            }
            return true;
        }

        if self.handle_font_zoom_key(key, modifiers) {
            return true;
        }

        if ctrl && self.file_key(key, shift) {
            return true;
        }
        if in_md_view {
            return self.md_view_key(key, ctrl);
        }

        // --- 移動（Shift または F6 の選択モードで範囲選択） ---
        let page = self.last_visible_lines;
        let is_move = matches!(
            key,
            Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
        );
        if is_move {
            // Ctrl+↑ / ↓（Shift なし）は1行スクロール
            if ctrl && !shift && matches!(key, Key::ArrowUp | Key::ArrowDown) {
                let dy = if key == Key::ArrowUp {
                    -self.line_height
                } else {
                    self.line_height
                };
                let line_height = self.line_height;
                let huge_wrap = self.word_wrap && self.cur_buf().is_huge();
                let slot = self.cur_slot_mut();
                if huge_wrap {
                    // 巨大ファイルの折り返しは、ホイールと同じく描画のときに先頭位置を動かす
                    let wheel = &mut slot.huge.wrap_wheel;
                    *wheel = (*wheel / line_height).trunc() * line_height + dy;
                    return true;
                }
                slot.scroll_y = (slot.scroll_y + f64::from(dy)).max(0.0);
                return true;
            }
            let extend = shift || self.select_mode;
            let buf = self.cur_buf_mut();
            if extend {
                buf.begin_selection_if_none();
            } else {
                buf.clear_selection();
            }
            // 折り返し表示では ↑↓ は表示行単位（Ctrl 付きは2行）
            let row_delta = match key {
                Key::ArrowUp => -1,
                Key::ArrowDown => 1,
                _ => 0,
            } * if ctrl { 2 } else { 1 };
            if row_delta != 0 && self.move_cursor_row(row_delta) {
                self.need_scroll_to_cursor = true;
                return true;
            }
            let buf = self.cur_buf_mut();
            match (key, ctrl) {
                (Key::ArrowLeft, false) => buf.move_left(),
                (Key::ArrowLeft, true) => buf.move_word_left(),
                (Key::ArrowRight, false) => buf.move_right(),
                (Key::ArrowRight, true) => buf.move_word_right(),
                (Key::ArrowUp, false) => buf.move_up(),
                (Key::ArrowUp, true) => {
                    buf.move_up();
                    buf.move_up();
                }
                (Key::ArrowDown, false) => buf.move_down(),
                (Key::ArrowDown, true) => {
                    buf.move_down();
                    buf.move_down();
                }
                (Key::Home, false) => buf.move_line_start(),
                (Key::Home, true) => buf.move_doc_start(),
                (Key::End, false) => buf.move_line_end(),
                (Key::End, true) => buf.move_doc_end(),
                (Key::PageUp, false) => buf.move_page_up(page),
                (Key::PageUp, true) => buf.move_page_up((page / 2).max(1)),
                (Key::PageDown, false) => buf.move_page_down(page),
                (Key::PageDown, true) => buf.move_page_down((page / 2).max(1)),
                _ => {}
            }
            self.need_scroll_to_cursor = true;
            return true;
        }

        if ctrl {
            let cur = self.cur_buf().cursor_pos();
            match key {
                Key::Z => self.menu_undo(),
                Key::Y => self.menu_redo(),
                Key::A => {
                    self.cur_buf_mut().select_all();
                    self.status_message = "すべて選択しました".to_string();
                }
                Key::P if !shift => self.open_print_dialog(),
                Key::E if shift => {
                    if !self.view_mode_guard() {
                        self.cur_buf_mut().delete_current_line();
                        self.need_scroll_to_cursor = true;
                        self.status_message = "行を削除しました".to_string();
                    }
                }
                Key::E => {
                    let (start, end) = self.cur_buf().line_range(cur.0);
                    self.sakura_cut_range(start, end, false, "行");
                }
                Key::K => {
                    let buf = self.cur_buf();
                    let len = buf.line_char_len(cur.0);
                    // 行末にいるときは改行を対象にする
                    let end = if cur.1 >= len && cur.0 + 1 < buf.line_count() {
                        (cur.0 + 1, 0)
                    } else {
                        (cur.0, len)
                    };
                    self.sakura_cut_range(cur, end, shift, "行末まで");
                }
                Key::U => self.sakura_cut_range((cur.0, 0), cur, shift, "行頭まで"),
                Key::D => {
                    let (s, e) = self.cur_buf().word_range_at(cur);
                    self.sakura_cut_range((cur.0, s), (cur.0, e), shift, "単語");
                }
                Key::I => self.sakura_duplicate_line(),
                Key::H if !shift => self.center_cursor_line(),
                Key::OpenBracket | Key::CloseBracket if !shift => self.goto_matching_bracket(),
                Key::Backspace => {
                    let start = self.word_boundary_pos(false);
                    self.sakura_cut_range(start, cur, true, "単語の左側");
                }
                Key::Delete => {
                    let end = self.word_boundary_pos(true);
                    self.sakura_cut_range(cur, end, true, "単語の右側");
                }
                _ => {}
            }
            // Ctrl の組み合わせは文字入力に流さない
            return true;
        }

        // --- 修飾キーなしの編集キー ---
        match key {
            // Enter（Shift 付きも同じ）: 自動インデントの設定に従って改行
            Key::Enter => {
                self.insert_newline_key();
            }
            Key::Backspace => {
                self.cur_buf_mut().backspace();
            }
            Key::Delete => {
                self.cur_buf_mut().delete_char_at_cursor();
            }
            // 選択中の Tab / Shift+Tab は選択行のインデント・逆インデント
            Key::Tab if self.cur_buf().has_selection() => {
                self.cur_buf_mut().indent_selection(shift);
                return true;
            }
            Key::Tab if !shift => {
                self.cur_buf_mut().insert_text("\t");
            }
            // 複数行にかかる選択中の Space / Shift+Space は選択行の SPACE インデント・逆インデント
            Key::Space if self.cur_buf_mut().space_indent_selection(shift) => {
                return true;
            }
            Key::Insert => {
                self.toggle_overwrite_mode();
                return true;
            }
            _ => return false,
        }
        self.select_mode = false;
        self.need_scroll_to_cursor = true;
        true
    }
}

/// Ctrl（Shift なし）と一緒に押したキーが、パスとカーソル位置のコピーか（サクラの Ctrl+^。
/// US 配列では Ctrl+'）。JIS 配列の「^」は US 配列の「=」と同じキーとして届く。
pub(super) fn is_copy_location_key(key: Key, has_caret_key: impl FnOnce() -> bool) -> bool {
    key == Key::Quote || (key == Key::Equals && has_caret_key())
}
