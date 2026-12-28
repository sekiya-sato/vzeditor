//! メニューの操作と、選択された項目の実行。

mod entries;
mod view;

use super::*;

impl VzEditorApp {
    pub(super) fn menu_undo(&mut self) {
        if self.is_markdown_view() || self.mode != AppMode::Editor {
            return;
        }
        if self.cur_buf_mut().undo() {
            self.need_scroll_to_cursor = true;
            self.status_message = "元に戻しました (Undo)".to_string();
        } else {
            self.status_message = "元に戻せる履歴がありません".to_string();
        }
    }

    pub(super) fn menu_redo(&mut self) {
        if self.is_markdown_view() || self.mode != AppMode::Editor {
            return;
        }
        if self.cur_buf_mut().redo() {
            self.need_scroll_to_cursor = true;
            self.status_message = "やり直しました (Redo)".to_string();
        } else {
            self.status_message = "やり直せる履歴がありません".to_string();
        }
    }

    pub(super) fn menu_copy(&mut self) {
        if self.mode != AppMode::Editor {
            return;
        }
        self.sakura_copy();
    }

    pub(super) fn menu_cut(&mut self) {
        if self.mode != AppMode::Editor || self.is_markdown_view() {
            return;
        }
        self.sakura_cut();
    }

    pub(super) fn menu_paste(&mut self) {
        if self.mode != AppMode::Editor || self.is_markdown_view() {
            return;
        }
        let text = self.clipboard_text();
        if text.is_empty() {
            self.status_message =
                "クリップボードが空です（Ctrl+V での貼り付けも利用できます）".to_string();
        } else {
            self.cur_buf_mut().insert_text(&text);
            self.need_scroll_to_cursor = true;
            self.status_message = "クリップボードから貼り付けました".to_string();
        }
    }

    pub(super) fn first_selectable_menu_idx(entries: &[MenuEntry]) -> usize {
        entries
            .iter()
            .position(|e| {
                matches!(
                    e,
                    MenuEntry::Item { enabled: true, .. }
                        | MenuEntry::Recent { .. }
                        | MenuEntry::Tab { .. }
                        | MenuEntry::Submenu { .. }
                )
            })
            .or_else(|| {
                entries
                    .iter()
                    .position(|e| !matches!(e, MenuEntry::Separator))
            })
            .unwrap_or(0)
    }

    /// 区切り線を飛ばして `delta` 方向の次の項目の位置を返す（端で反対へ回る）。
    fn step_menu_idx(entries: &[MenuEntry], current: usize, delta: isize) -> usize {
        let len = entries.len();
        if len == 0 {
            return current;
        }
        let mut idx = current.min(len - 1);
        for _ in 0..len {
            idx = ((idx as isize + delta).rem_euclid(len as isize)) as usize;
            if !matches!(entries[idx], MenuEntry::Separator) {
                return idx;
            }
        }
        current
    }

    /// 開いているサブメニューの項目。親が範囲外やサブメニューでなければ None。
    fn open_submenu_items(&self, entries: &[MenuEntry]) -> Option<Vec<MenuEntry>> {
        match entries.get(self.open_submenu?) {
            Some(MenuEntry::Submenu { items, .. }) => Some(items.clone()),
            _ => None,
        }
    }

    fn open_submenu_at(&mut self, entries: &[MenuEntry], idx: usize) {
        if let Some(MenuEntry::Submenu { items, .. }) = entries.get(idx) {
            self.menu_selected_idx = idx;
            self.open_submenu = Some(idx);
            self.submenu_selected_idx = Self::first_selectable_menu_idx(items);
        }
    }

    pub(super) fn open_top_menu(&mut self, menu: TopMenu) {
        if menu == TopMenu::File {
            self.reload_history();
        }
        let entries = self.build_menu_entries(menu);
        self.menu_selected_idx = Self::first_selectable_menu_idx(&entries);
        self.open_submenu = None;
        self.open_menu = Some(menu);
    }

    pub(super) fn execute_menu_action(&mut self, ctx: &egui::Context, action: MenuAction) {
        self.open_menu = None;
        self.open_submenu = None;
        match action {
            MenuAction::NewBuffer => self.new_empty_buffer(),
            MenuAction::OpenFile => self.trigger_open(),
            MenuAction::ReloadFile => self.trigger_reload(),
            MenuAction::SaveFile => self.trigger_save(),
            MenuAction::SaveAs => self.trigger_save_as(),
            MenuAction::SaveWithEncoding => self.open_encoding_dialog(),
            MenuAction::Print => self.open_print_dialog(),
            MenuAction::FileProperties => self.open_file_properties(),
            MenuAction::ExportHtml => self.trigger_html_export(),
            MenuAction::CloseBuffer => self.close_current_buffer(),
            MenuAction::OpenRecentFile(idx) => self.open_recent_file(idx),
            MenuAction::OpenRecentFolder(idx) => self.open_recent_folder(idx),
            MenuAction::RunRecentFile(idx) => self.run_recent_file(idx),
            MenuAction::SelectBufferTab(idx) => self.show_buffer_tab(idx),
            MenuAction::SelectTerminalTab => {
                if self.mode != AppMode::Terminal && self.terminal.is_some() {
                    self.toggle_terminal(ctx);
                }
            }
            MenuAction::SelectBrowserTab(idx) => self.show_browser_tab(idx),
            MenuAction::ToggleFiler => match self.mode {
                AppMode::Filer => self.enter_editor(),
                _ => self.enter_filer(),
            },
            MenuAction::Quit => self.request_quit(ctx),
            MenuAction::SaveStateAndQuit => self.save_state_and_quit(ctx),
            MenuAction::Undo => self.menu_undo(),
            MenuAction::Redo => self.menu_redo(),
            MenuAction::Cut => self.menu_cut(),
            MenuAction::Copy => self.menu_copy(),
            MenuAction::CopySpecialLine => self.copy_special_line(),
            MenuAction::Paste => self.menu_paste(),
            MenuAction::DeleteLine => self.execute_editor_action(EditorAction::DeleteLine),
            MenuAction::MoveLineStart => self.execute_editor_action(EditorAction::MoveLineStart),
            MenuAction::MoveLineEnd => self.execute_editor_action(EditorAction::MoveLineEnd),
            MenuAction::SortLines(desc) => self.sort_selected_lines(desc),
            MenuAction::TrimWhitespace(leading) => self.trim_line_whitespace(leading),
            MenuAction::MoveLines(down) => self.move_selected_lines(down),
            MenuAction::RemoveDuplicateLines => self.remove_duplicate_lines(),
            MenuAction::TabsToSpaces => self.tabs_to_spaces(),
            MenuAction::InsertDate => self.insert_now("%Y/%m/%d"),
            MenuAction::InsertTime => self.insert_now("%H:%M:%S"),
            MenuAction::CopyFilePath => self.copy_file_path(false),
            MenuAction::CopyFileLocation => self.copy_file_path(true),
            MenuAction::ToggleSyntaxHighlight => {
                self.syntax_highlight = !self.syntax_highlight;
                self.save_settings();
            }
            MenuAction::ToggleAutoIndent => self.toggle_auto_indent(),
            MenuAction::ToggleLineNumbers => self.toggle_line_numbers(),
            MenuAction::ToggleWhitespace => {
                self.show_whitespace = !self.show_whitespace;
                self.status_message = if self.show_whitespace {
                    "全角スペース・タブの印: 表示"
                } else {
                    "全角スペース・タブの印: 非表示"
                }
                .into();
                self.save_settings();
            }
            MenuAction::ToggleOverwrite => self.toggle_overwrite_mode(),
            MenuAction::OpenSearch(dialog) => self.open_search_dialog(dialog),
            MenuAction::RepeatSearch(up) => self.repeat_search(up),
            MenuAction::FindClipboard => self.find_clipboard_text(),
            MenuAction::GotoBracket => self.goto_matching_bracket(),
            MenuAction::CenterCursorLine => self.center_cursor_line(),
            MenuAction::ToggleSearchHighlight => {
                self.execute_editor_action(EditorAction::ToggleSearchHighlight);
            }
            MenuAction::ToggleSearchMarks => {
                if let Err(message) = self.toggle_search_marks() {
                    self.status_message = message;
                }
            }
            MenuAction::ToggleMacroRecord => self.toggle_macro_recording(),
            MenuAction::RunMacro => self.run_current_macro(),
            MenuAction::LoadMacro => self.open_macro_list(),
            MenuAction::ToggleMarkdownView => {
                if self.mode == AppMode::Editor {
                    self.toggle_markdown_view();
                }
            }
            MenuAction::ToggleMarkdownToc => self.toggle_markdown_toc(),
            MenuAction::ToggleProjectMode => self.toggle_project_mode(),
            MenuAction::FontZoomIn => self.zoom_in_font(),
            MenuAction::FontZoomOut => self.zoom_out_font(),
            MenuAction::FontReset => self.reset_font_size(),
            MenuAction::NextBuffer => {
                if self.mode != AppMode::Editor {
                    self.enter_editor();
                }
                self.switch_buffer_step(1);
            }
            MenuAction::ToggleAlwaysOnTop => self.toggle_always_on_top(ctx),
            MenuAction::OpacityUp => self.change_bg_opacity(window_style::OPACITY_STEP as i16),
            MenuAction::OpacityDown => self.change_bg_opacity(-(window_style::OPACITY_STEP as i16)),
            MenuAction::OpacityReset => self.set_bg_opacity(window_style::MAX_OPACITY),
            MenuAction::TextOpacityUp => {
                self.change_text_opacity(window_style::OPACITY_STEP as i16)
            }
            MenuAction::TextOpacityDown => {
                self.change_text_opacity(-(window_style::OPACITY_STEP as i16))
            }
            MenuAction::TextOpacityReset => self.set_text_opacity(window_style::MAX_OPACITY),
            MenuAction::SendText(target, opts) => self.start_send(target, opts),
            MenuAction::PushGitHubDesktop => {
                self.start_send(SendTarget::GitHubDesktop, SendOptions::default())
            }
            MenuAction::OpenTortoiseGitSync => self.open_tortoisegit_sync(),
            MenuAction::NewSessionClaudeCode => {
                self.start_send(SendTarget::ClaudeCodeNewSession, SendOptions::default())
            }
            MenuAction::NewSessionCodex => {
                self.start_send(SendTarget::CodexNewSession, SendOptions::default())
            }
            MenuAction::ToggleWordWrap => self.toggle_word_wrap(),
            MenuAction::ToggleSplit => self.toggle_split(),
            MenuAction::SwitchSplitPane => self.switch_pane_or_agents(),
            MenuAction::ToggleAgentsPanel => self.toggle_agents_panel(),
            MenuAction::ToggleTerminal => self.toggle_terminal(ctx),
            MenuAction::ToggleBrowser => self.toggle_browser(),
            MenuAction::NewBrowserTab => {
                // エディターなどからは新しいタブを開いてブラウザを表示する
                self.new_browser_tab(None);
                let idx = self.active_browser;
                self.show_browser_tab(idx);
            }
            MenuAction::CloseBrowserTab => self.close_browser_tab(self.active_browser),
            MenuAction::SelectAll => {
                if self.is_markdown_view() {
                    self.select_all_markdown();
                } else if self.mode == AppMode::Editor {
                    self.cur_buf_mut().select_all();
                }
            }
            MenuAction::ShowHelp => {
                self.show_help = !self.show_help;
            }
            MenuAction::ShowAbout => {
                self.show_help = false;
                self.show_about = true;
            }
        }
    }

    pub(super) fn handle_menu_events(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.open_menu else {
            return;
        };
        let events = ctx.input(|i| i.events.clone());
        let mut active_menu = menu;

        for event in events {
            if let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            {
                let ctrl = modifiers.ctrl || modifiers.command;
                if ctrl || modifiers.alt {
                    continue;
                }
                // F12 はメニューを開くキー。開いている間に押すとメニューを閉じる
                if key == Key::F12 {
                    if !repeat {
                        self.open_menu = None;
                        self.open_submenu = None;
                        return;
                    }
                    continue;
                }
                let entries = self.build_menu_entries(active_menu);
                if let Some(items) = self.open_submenu_items(&entries) {
                    // サブメニューを開いている間: 上下で移動、← / Esc で閉じる、→ で次のメニュー
                    match key {
                        Key::Escape | Key::ArrowLeft => self.open_submenu = None,
                        Key::ArrowDown | Key::ArrowUp => {
                            let delta = if key == Key::ArrowDown { 1 } else { -1 };
                            self.submenu_selected_idx =
                                Self::step_menu_idx(&items, self.submenu_selected_idx, delta);
                        }
                        Key::ArrowRight => {
                            active_menu = active_menu.next();
                            self.open_top_menu(active_menu);
                        }
                        Key::Enter => {
                            if let Some(
                                MenuEntry::Item {
                                    action,
                                    enabled: true,
                                    ..
                                }
                                | MenuEntry::Recent { action, .. }
                                | MenuEntry::Tab { action, .. },
                            ) = items.get(self.submenu_selected_idx)
                            {
                                self.execute_menu_action(ctx, *action);
                                return;
                            }
                        }
                        Key::Delete if !modifiers.shift && !repeat => {
                            if let Some(MenuEntry::Recent { action, .. }) =
                                items.get(self.submenu_selected_idx)
                            {
                                self.remove_recent_menu_item(*action);
                            }
                        }
                        _ => {
                            // 履歴の 0-9・A-Z で直接開く
                            if let Some(action) = recent_action_for_key(&items, key) {
                                self.execute_menu_action(ctx, action);
                                return;
                            }
                        }
                    }
                    continue;
                }
                match key {
                    Key::Escape => {
                        self.open_menu = None;
                        return;
                    }
                    Key::ArrowDown | Key::ArrowUp => {
                        let delta = if key == Key::ArrowDown { 1 } else { -1 };
                        self.menu_selected_idx =
                            Self::step_menu_idx(&entries, self.menu_selected_idx, delta);
                    }
                    Key::ArrowRight => {
                        if matches!(
                            entries.get(self.menu_selected_idx),
                            Some(MenuEntry::Submenu { .. })
                        ) {
                            self.open_submenu_at(&entries, self.menu_selected_idx);
                        } else {
                            active_menu = active_menu.next();
                            self.open_top_menu(active_menu);
                        }
                    }
                    Key::ArrowLeft => {
                        active_menu = active_menu.prev();
                        self.open_top_menu(active_menu);
                    }
                    Key::Enter => match entries.get(self.menu_selected_idx) {
                        Some(MenuEntry::Item {
                            action,
                            enabled: true,
                            ..
                        }) => {
                            self.execute_menu_action(ctx, *action);
                            return;
                        }
                        Some(MenuEntry::Submenu { .. }) => {
                            self.open_submenu_at(&entries, self.menu_selected_idx);
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }

    fn remove_recent_menu_item(&mut self, action: MenuAction) {
        let remaining = match action {
            MenuAction::OpenRecentFile(idx) => {
                let path = self.history.files[idx].path.clone();
                self.record_history(&[Visit::RemoveFile(&path)]);
                self.history.files.len()
            }
            MenuAction::OpenRecentFolder(idx) => {
                let path = self.history.folders[idx].clone();
                self.record_history(&[Visit::RemoveFolder(&path)]);
                self.history.folders.len()
            }
            MenuAction::RunRecentFile(idx) => {
                let path = self.history.launched_files[idx].clone();
                self.record_history(&[Visit::RemoveLaunchedFile(&path)]);
                self.history.launched_files.len()
            }
            _ => return,
        };
        self.submenu_selected_idx = self.submenu_selected_idx.min(remaining.saturating_sub(1));
    }
}

/// サブメニューで押されたキーに当たる履歴の項目。
fn recent_action_for_key(items: &[MenuEntry], key: Key) -> Option<MenuAction> {
    let mut chars = key.name().chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    if !c.is_ascii_alphanumeric() {
        return None;
    }
    items.iter().find_map(|e| match e {
        MenuEntry::Recent { label, action, .. } if label.starts_with(c) => Some(*action),
        _ => None,
    })
}
