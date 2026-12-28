//! エディターのキー入力の振り分けと、エディター・ファイラーの操作の実行。

use super::filer_view::filer_dir_label;
use super::function_keys::FKeyLayer;
use super::*;

impl VzEditorApp {
    pub(super) fn execute_editor_action(&mut self, action: EditorAction) {
        let in_md_view = self.is_markdown_view();
        match action {
            EditorAction::ToggleHelp => {
                self.show_help = !self.show_help;
            }
            EditorAction::ToggleSplit => self.toggle_split(),
            EditorAction::ToggleAgentsPanel => self.toggle_agents_panel(),
            EditorAction::NewBuffer => {
                self.new_empty_buffer();
            }
            EditorAction::MoveLineStart => {
                if in_md_view {
                    self.scroll_markdown_to_top();
                } else {
                    self.cur_buf_mut().move_line_start();
                    self.need_scroll_to_cursor = true;
                }
            }
            EditorAction::MoveLineEnd => {
                if in_md_view {
                    self.scroll_markdown_to_bottom();
                } else {
                    self.cur_buf_mut().move_line_end();
                    self.need_scroll_to_cursor = true;
                }
            }
            EditorAction::DeleteLine => {
                if in_md_view {
                    self.status_message =
                        "ビューモード中は編集できません (Alt+P で編集モードへ)".to_string();
                } else {
                    self.cur_buf_mut().delete_current_line();
                    self.need_scroll_to_cursor = true;
                    self.status_message = "現在行を削除しました".to_string();
                }
            }
            EditorAction::Cut => self.sakura_cut(),
            EditorAction::Copy => self.sakura_copy(),
            EditorAction::CopySpecialLine => self.copy_special_line(),
            EditorAction::Paste => self.sakura_paste_from_clipboard(),
            EditorAction::BeginSelect => self.toggle_select_mode(),
            EditorAction::CloseBuffer => self.close_current_buffer(),
            EditorAction::RepeatSearch(up) => self.repeat_search(up),
            EditorAction::FindClipboard => self.find_clipboard_text(),
            EditorAction::DuplicateLine => self.sakura_duplicate_line(),
            EditorAction::ReloadFile => self.trigger_reload(),
            EditorAction::ToggleSearchHighlight => self.toggle_search_highlight(),
            EditorAction::OpenMenu => self.open_top_menu(TopMenu::File),
            EditorAction::Quit | EditorAction::Nop => {}
        }
    }

    // --- Filer Actions ---

    pub(super) fn filer_open_selected(&mut self) {
        // Space でマークしたファイルがあれば、まとめてバッファで開く
        let marked_files: Vec<PathBuf> = if self.filer.active_pane().marked.is_empty() {
            Vec::new()
        } else {
            self.filer
                .active_pane()
                .target_entries()
                .into_iter()
                .filter(|e| !e.is_dir && !e.is_parent)
                .map(|e| e.path)
                .collect()
        };
        if !marked_files.is_empty() {
            self.filer.active_pane_mut().marked.clear();
            self.open_paths(marked_files, false);
            return;
        }

        let Some(entry) = self.filer.active_pane().selected_entry().cloned() else {
            return;
        };
        if entry.is_parent {
            self.filer_go_parent();
        } else if entry.is_dir {
            if let Err(e) = self.filer_enter_dir(entry.path) {
                self.status_message = format!("ディレクトリを開けません: {e}");
            }
        } else {
            self.open_file_in_buffer(entry.path);
        }
    }

    /// Shift+Enter: カーソル位置のファイルを OS の関連付けで実行する（フォルダは OS のファイル管理で開く）。
    pub(super) fn filer_run_selected(&mut self, launch: fn(&Path) -> Result<(), String>) {
        let Some(entry) = self.filer.active_pane().selected_entry() else {
            return;
        };
        if entry.is_parent {
            self.status_message = "親ディレクトリ (..) は実行できません".to_string();
            return;
        }
        let record_launch = !entry.is_dir && entry.path.is_file();
        match launch(&entry.path) {
            Ok(()) => {
                self.status_message = format!("実行しました: {}", entry.name);
                if record_launch {
                    let path = entry.path.clone();
                    self.record_history(&[Visit::LaunchFile(&path)]);
                }
            }
            Err(e) => self.status_message = format!("実行できません: {}（{e}）", entry.name),
        }
    }

    pub(super) fn execute_filer_action(&mut self, ctx: &egui::Context, action: FilerAction) {
        match action {
            FilerAction::ToggleHelp => {
                self.show_help = !self.show_help;
            }
            FilerAction::Rename => {
                if let Some(entry) = self.filer.active_pane().selected_entry().cloned() {
                    if entry.is_parent {
                        self.status_message =
                            "親ディレクトリ (..) はリネームできません".to_string();
                    } else {
                        self.filer_modal = Some(FilerModal::Rename {
                            src: entry.path,
                            input: entry.name,
                            just_opened: true,
                        });
                    }
                }
            }
            FilerAction::NewFile => {
                let dir = self.filer.active_pane().current_dir.clone();
                self.filer_modal = Some(FilerModal::NewFile {
                    dir,
                    input: String::new(),
                    just_opened: true,
                    project: false,
                });
            }
            FilerAction::Copy | FilerAction::Move => {
                let is_move = action == FilerAction::Move;
                let targets = self.filer.active_pane().target_entries();
                if targets.is_empty() {
                    let what = if is_move { "移動" } else { "コピー" };
                    self.status_message = format!("{what}対象を選択してください");
                } else {
                    let dst_dir = self.filer.inactive_pane().current_dir.clone();
                    // 調べられない・上書きできない項目は、実行時にエラーを出す
                    let conflicts = targets
                        .iter()
                        .map(|t| transfer_conflicts(&t.path, &dst_dir, is_move).unwrap_or_default())
                        .collect();
                    self.filer_modal = Some(FilerModal::ConfirmCopyOrMove {
                        is_move,
                        targets,
                        dst_dir,
                        conflicts,
                    });
                }
            }
            FilerAction::Delete => {
                let targets = self.filer.active_pane().target_entries();
                if targets.is_empty() {
                    self.status_message = "削除対象を選択してください".to_string();
                } else {
                    self.filer_modal = Some(FilerModal::ConfirmDelete { targets });
                }
            }
            FilerAction::NewDir => {
                let dir = self.filer.active_pane().current_dir.clone();
                self.filer_modal = Some(FilerModal::NewDir {
                    dir,
                    input: String::new(),
                    just_opened: true,
                    project: false,
                });
            }
            FilerAction::ChangeDir => {
                let current = &self.filer.active_pane().current_dir;
                self.filer_modal = Some(FilerModal::ChangeDir {
                    input: filer_dir_label(current).into_owned(),
                    just_opened: true,
                });
            }
            FilerAction::CycleSort => {
                let mode = self.filer.active_pane_mut().cycle_sort();
                self.status_message = format!("ソート順を変更しました: {}", mode.label());
            }
            FilerAction::BackToEditor => {
                self.enter_editor();
            }
            FilerAction::Quit => {
                self.request_quit(ctx);
            }
            FilerAction::OpenMenu => self.open_top_menu(TopMenu::File),
            FilerAction::Nop => {}
        }
    }

    // --- Event Dispatch ---

    pub(super) fn handle_events(&mut self, ctx: &egui::Context) {
        if self.is_running_macro()
            || self.inline_prompt.is_some()
            || self.filer_modal.is_some()
            || self.search.is_open()
            || self.show_about
        {
            return;
        }
        self.handle_send_keys(ctx);
        self.handle_window_style_keys(ctx);
        if self.search.is_open() {
            return;
        }
        if self.open_menu.is_some() {
            self.handle_menu_events(ctx);
            return;
        }
        // ヘルプ表示中は F1 / ESC で閉じるのとスクロールだけ（ターミナル・ブラウザでもシェルへ送らない）
        if self.show_help {
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, Key::F1)
                    | i.consume_key(egui::Modifiers::NONE, Key::Escape)
            }) {
                self.show_help = false;
                return;
            }
            self.help_scroll_key = ctx.input_mut(|i| {
                [Key::PageUp, Key::PageDown, Key::Home, Key::End]
                    .into_iter()
                    .find(|&key| i.consume_key(egui::Modifiers::NONE, key))
            });
            return;
        }
        match self.mode {
            AppMode::Editor => self.handle_editor_events(ctx),
            AppMode::Filer => self.handle_filer_events(ctx),
            AppMode::Terminal => self.handle_terminal_events(ctx),
            AppMode::Browser => self.handle_browser_events(ctx),
        }
    }

    pub(super) fn handle_editor_events(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        let modifiers_now = ctx.input(|i| i.modifiers);
        self.process_editor_events(events, modifiers_now);
    }

    /// エディターの入力を処理する（マクロの再生も同じ処理を通る）。
    pub(super) fn process_editor_events(
        &mut self,
        events: Vec<Event>,
        modifiers_now: egui::Modifiers,
    ) {
        let mut suppress_text_this_frame = false;

        for event in events {
            let in_md_view = self.is_markdown_view();
            match event {
                Event::Ime(ime_ev) => match ime_ev {
                    ImeEvent::Enabled => {
                        self.ime_active = true;
                    }
                    ImeEvent::Preedit(text) => {
                        if !in_md_view {
                            self.ime_preedit = text;
                            self.need_scroll_to_cursor = true;
                        }
                    }
                    ImeEvent::Commit(text) => {
                        self.ime_preedit.clear();
                        if !in_md_view && !text.is_empty() {
                            self.record_macro_step(macros::MacroStep::Text(text.clone()));
                            self.select_mode = false;
                            self.type_text(&text);
                            self.need_scroll_to_cursor = true;
                        }
                    }
                    ImeEvent::Disabled => {
                        self.ime_active = false;
                        self.ime_preedit.clear();
                    }
                },

                // egui_winit は Ctrl+X / Shift+Del を Event::Cut で届ける
                Event::Cut => {
                    if !self.ime_preedit.is_empty() {
                        continue;
                    }
                    self.record_macro_step(macros::MacroStep::Cut);
                    suppress_text_this_frame = true;
                    // Ctrl+X / Shift+Del
                    self.sakura_cut();
                }

                // egui_winit は Ctrl+C / Ctrl+Ins を Event::Copy で届ける
                Event::Copy => {
                    if !self.ime_preedit.is_empty() {
                        continue;
                    }
                    self.record_macro_step(macros::MacroStep::Copy(modifiers_now));
                    suppress_text_this_frame = true;
                    // Ctrl+C / Ctrl+Ins（Ctrl+Shift+C はサクラでは C/C++ ヘッダを開く: 対象外）
                    if !modifiers_now.shift {
                        self.sakura_copy();
                    }
                }

                Event::Paste(text) => {
                    if !self.ime_preedit.is_empty() {
                        continue;
                    }
                    self.record_macro_step(macros::MacroStep::Paste(modifiers_now));
                    suppress_text_this_frame = true;
                    if (modifiers_now.ctrl || modifiers_now.command) && modifiers_now.shift {
                        // Ctrl+Shift+V: Markdown 編集 / ビュー切替（egui は貼り付けとして届ける）
                        self.toggle_markdown_view();
                    } else {
                        // Ctrl+V / Shift+Ins（選択中は置き換え）
                        self.sakura_paste_text(&text);
                    }
                }

                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } => {
                    if !self.ime_preedit.is_empty() {
                        continue;
                    }

                    let ctrl = modifiers.ctrl || modifiers.command;

                    // マクロ（記録しない）
                    if let Some(command) = macros::macro_key_command(key, modifiers, true) {
                        suppress_text_this_frame = true;
                        if !repeat && !self.key_macro.playing {
                            self.run_macro_command(command);
                        }
                        if self.mode != AppMode::Editor || self.filer_modal.is_some() {
                            return;
                        }
                        continue;
                    }
                    // F12: 「ファイル」メニューへ（マクロには記録しない）
                    if key == Key::F12 && !ctrl && !modifiers.alt && !modifiers.shift {
                        if !repeat {
                            self.execute_editor_action(EditorAction::OpenMenu);
                            return;
                        }
                        continue;
                    }
                    self.record_macro_step(macros::MacroStep::Key { key, modifiers });

                    // F3 / Shift+F3: 次／前を検索。
                    if key == Key::F3 && !modifiers.alt && !(ctrl && modifiers.shift) {
                        suppress_text_this_frame = true;
                        let layer = FKeyLayer::from_modifiers(modifiers);
                        if let Some(action) = self.editor_fkey_action(key, layer) {
                            self.execute_editor_action(action);
                        }
                        continue;
                    }
                    // F4 / Shift+F4 / F5 / Shift+F5: 上下分割、閉じる、再読み込み、検索ハイライト切替。
                    let shift_only = modifiers.shift && !ctrl && !modifiers.alt;
                    if key == Key::F4 || (key == Key::F5 && !ctrl && !modifiers.alt) {
                        suppress_text_this_frame = true;
                        if !repeat && (shift_only || (!ctrl && !modifiers.alt && !modifiers.shift))
                        {
                            let layer = FKeyLayer::from_modifiers(modifiers);
                            if let Some(action) = self.editor_fkey_action(key, layer) {
                                self.execute_editor_action(action);
                                if self.filer_modal.is_some() {
                                    return;
                                }
                            }
                        }
                        continue;
                    }
                    // Ctrl+W: ファイルを閉じる、Ctrl+Tab / Ctrl+Shift+Tab: バッファ切替
                    if ctrl
                        && !modifiers.alt
                        && (key == Key::Tab || (key == Key::W && !modifiers.shift))
                    {
                        suppress_text_this_frame = true;
                        if key == Key::Tab {
                            self.switch_buffer_step(if modifiers.shift { -1 } else { 1 });
                        } else if !repeat {
                            self.execute_editor_action(EditorAction::CloseBuffer);
                            if self.filer_modal.is_some() {
                                return;
                            }
                        }
                        continue;
                    }

                    if key == Key::F11 {
                        if !ctrl && !modifiers.alt && !modifiers.shift && !repeat {
                            suppress_text_this_frame = true;
                            self.execute_editor_action(EditorAction::CopySpecialLine);
                        }
                        continue;
                    }

                    // サクラ互換のキー割り当て
                    if self.handle_sakura_key(key, modifiers, in_md_view) {
                        suppress_text_this_frame = true;
                        if self.mode == AppMode::Filer || self.search.is_open() {
                            return;
                        }
                    }
                }

                Event::Text(text) => {
                    if in_md_view
                        || suppress_text_this_frame
                        || !self.ime_preedit.is_empty()
                        || modifiers_now.ctrl
                        || modifiers_now.command
                        || modifiers_now.alt
                    {
                        continue;
                    }
                    let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !filtered.is_empty() {
                        self.record_macro_step(macros::MacroStep::Text(filtered.clone()));
                        // 選択中は置き換え（サクラ互換）。F6 の選択モードも終える
                        self.select_mode = false;
                        self.type_text(&filtered);
                        self.need_scroll_to_cursor = true;
                    }
                }

                _ => {}
            }
        }
    }

    pub(super) fn handle_filer_events(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());

        for event in events {
            match event {
                // Ctrl+X is converted to Event::Cut by egui_winit -> Filer cursor DOWN!
                Event::Cut => {
                    self.filer.active_pane_mut().move_down();
                }

                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let ctrl = modifiers.ctrl || modifiers.command;

                    // Function keys F1..F10
                    if let Some(action) = Self::filer_fkey_action(key) {
                        self.execute_filer_action(ctx, action);
                        if self.mode == AppMode::Editor
                            || self.filer_modal.is_some()
                            || self.open_menu.is_some()
                        {
                            return;
                        }
                        continue;
                    }

                    // ESC: close help if open, else return immediately to Editor!
                    if key == Key::Escape {
                        if self.show_help {
                            self.show_help = false;
                        } else {
                            self.enter_editor();
                            return;
                        }
                        continue;
                    }

                    // Font size zoom (Ctrl++ / Ctrl+= / Ctrl+- / Ctrl+0)
                    if self.handle_font_zoom_key(key, modifiers) {
                        continue;
                    }

                    if ctrl && !modifiers.alt {
                        match key {
                            Key::E => self.filer.active_pane_mut().move_up(),
                            Key::X => self.filer.active_pane_mut().move_down(),
                            Key::S => {
                                self.filer.active = ActivePane::Left;
                            }
                            Key::D => {
                                self.filer.active = ActivePane::Right;
                            }
                            Key::H => {
                                self.filer_go_parent();
                            }
                            Key::M => {
                                self.filer_open_selected();
                                if self.mode == AppMode::Editor {
                                    return;
                                }
                            }
                            Key::R => {
                                let rows = self.last_filer_visible_rows;
                                self.filer.active_pane_mut().move_page_up(rows);
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if !ctrl && !modifiers.alt {
                        match key {
                            Key::Tab => {
                                self.filer.active = self.filer.active.toggled();
                            }
                            Key::ArrowLeft => {
                                self.filer.active = ActivePane::Left;
                            }
                            Key::ArrowRight => {
                                self.filer.active = ActivePane::Right;
                            }
                            Key::ArrowUp => {
                                self.filer.active_pane_mut().move_up();
                            }
                            Key::ArrowDown => {
                                self.filer.active_pane_mut().move_down();
                            }
                            Key::PageUp => {
                                let rows = self.last_filer_visible_rows;
                                self.filer.active_pane_mut().move_page_up(rows);
                            }
                            Key::PageDown => {
                                let rows = self.last_filer_visible_rows;
                                self.filer.active_pane_mut().move_page_down(rows);
                            }
                            Key::Home => {
                                self.filer.active_pane_mut().move_top();
                            }
                            Key::End => {
                                self.filer.active_pane_mut().move_bottom();
                            }
                            Key::Space => {
                                self.filer.active_pane_mut().toggle_mark_and_advance();
                            }
                            Key::Backspace => {
                                self.filer_go_parent();
                            }
                            Key::Enter if modifiers.shift => {
                                self.filer_run_selected(vz_platform::shell::open_with_os);
                            }
                            Key::Enter => {
                                self.filer_open_selected();
                                if self.mode == AppMode::Editor {
                                    return;
                                }
                            }
                            _ => {}
                        }
                    }
                }

                _ => {}
            }
        }
    }
}
