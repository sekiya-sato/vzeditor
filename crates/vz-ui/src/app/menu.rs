//! メニューの項目・実行・キー操作・描画。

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

    // --- Menu Bar Model & Actions ---

    pub(super) fn build_menu_entries(&self, menu: TopMenu) -> Vec<MenuEntry> {
        let in_editor = self.mode == AppMode::Editor;
        let in_md_view = self.is_markdown_view();
        let can_edit = in_editor && !in_md_view;
        let split_on = in_editor && self.cur_slot().split.is_some();
        let can_send = self.pending_send.is_none();
        let send_item = |label: &'static str,
                         shortcut: &'static str,
                         target: SendTarget,
                         with_location: bool,
                         paste_only: bool| MenuEntry::Item {
            label,
            shortcut,
            action: MenuAction::SendText(
                target,
                SendOptions {
                    with_location,
                    paste_only,
                },
            ),
            enabled: can_send,
        };
        let macro_ok = macros::macro_mode(self.mode);

        match menu {
            TopMenu::File => vec![
                MenuEntry::Item {
                    label: "新規作成",
                    shortcut: "Ctrl+N",
                    action: MenuAction::NewBuffer,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "ファイルを開く...",
                    shortcut: "Ctrl+O",
                    action: MenuAction::OpenFile,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "上書き保存",
                    shortcut: "Ctrl+S",
                    action: MenuAction::SaveFile,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "名前を付けて保存...",
                    shortcut: "Ctrl+Shift+S",
                    action: MenuAction::SaveAs,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "文字コードを指定して保存...",
                    shortcut: "",
                    action: MenuAction::SaveWithEncoding,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "ファイルを閉じる",
                    shortcut: "Ctrl+W / Shift+F4",
                    action: MenuAction::CloseBuffer,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "印刷...",
                    shortcut: "Ctrl+P",
                    action: MenuAction::Print,
                    enabled: in_editor,
                },
                MenuEntry::Separator,
                MenuEntry::Submenu {
                    label: "最近使ったファイル",
                    items: self.recent_file_menu_items(),
                },
                MenuEntry::Submenu {
                    label: "最近使ったフォルダー",
                    items: recent_path_menu_items(
                        &self.history.folders,
                        self.history.favorite_folders,
                        MenuAction::OpenRecentFolder,
                    ),
                },
                MenuEntry::Submenu {
                    label: "最近起動したファイル",
                    items: recent_path_menu_items(
                        &self.history.launched_files,
                        0,
                        MenuAction::RunRecentFile,
                    ),
                },
                MenuEntry::Submenu {
                    label: "タブ一覧",
                    items: self.tab_menu_items(),
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: if in_editor {
                        "2画面ファイラーへ切替"
                    } else {
                        "エディタ画面へ戻る"
                    },
                    shortcut: "Esc",
                    action: MenuAction::ToggleFiler,
                    enabled: true,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "状態を記録して終了",
                    shortcut: "Alt+Shift+F4",
                    action: MenuAction::SaveStateAndQuit,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: "終了",
                    shortcut: "Alt+F4",
                    action: MenuAction::Quit,
                    enabled: true,
                },
            ],
            TopMenu::Edit => vec![
                MenuEntry::Item {
                    label: "元に戻す (Undo)",
                    shortcut: "Ctrl+Z",
                    action: MenuAction::Undo,
                    enabled: can_edit && self.cur_buf().can_undo(),
                },
                MenuEntry::Item {
                    label: "やり直し (Redo)",
                    shortcut: "Ctrl+Y",
                    action: MenuAction::Redo,
                    enabled: can_edit && self.cur_buf().can_redo(),
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "切り取り",
                    shortcut: "Ctrl+X",
                    action: MenuAction::Cut,
                    enabled: can_edit,
                },
                MenuEntry::Item {
                    label: if in_md_view {
                        "コピー (全文)"
                    } else {
                        "コピー"
                    },
                    shortcut: "Ctrl+C",
                    action: MenuAction::Copy,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "特殊行コピー",
                    shortcut: "F11",
                    action: MenuAction::CopySpecialLine,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "貼り付け",
                    shortcut: "Ctrl+V",
                    action: MenuAction::Paste,
                    enabled: can_edit,
                },
                MenuEntry::Item {
                    label: "すべて選択",
                    shortcut: "Ctrl+A",
                    action: MenuAction::SelectAll,
                    enabled: can_edit,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "現在行の削除",
                    shortcut: "Ctrl+Shift+E",
                    action: MenuAction::DeleteLine,
                    enabled: can_edit,
                },
                MenuEntry::Item {
                    label: if in_md_view {
                        "ドキュメント先頭へ"
                    } else {
                        "行頭へ移動"
                    },
                    shortcut: "Home",
                    action: MenuAction::MoveLineStart,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: if in_md_view {
                        "ドキュメント末尾へ"
                    } else {
                        "行末へ移動"
                    },
                    shortcut: "End",
                    action: MenuAction::MoveLineEnd,
                    enabled: in_editor,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "選択行を昇順に並べ替え",
                    shortcut: "Alt+A",
                    action: MenuAction::SortLines(false),
                    enabled: can_edit && self.cur_buf().selection_spans_lines(),
                },
                MenuEntry::Item {
                    label: "選択行を降順に並べ替え",
                    shortcut: "Alt+D",
                    action: MenuAction::SortLines(true),
                    enabled: can_edit && self.cur_buf().selection_spans_lines(),
                },
                MenuEntry::Item {
                    label: "行頭の空白を削除",
                    shortcut: "Alt+L",
                    action: MenuAction::TrimWhitespace(true),
                    enabled: can_edit,
                },
                MenuEntry::Item {
                    label: "行末の空白を削除",
                    shortcut: "Alt+Shift+R",
                    action: MenuAction::TrimWhitespace(false),
                    enabled: can_edit,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: if self.syntax_highlight {
                        "シンタックスハイライトを解除"
                    } else {
                        "シンタックスハイライトを有効にする"
                    },
                    shortcut: "Alt+Shift+H",
                    action: MenuAction::ToggleSyntaxHighlight,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: if self.auto_indent {
                        "自動インデントを解除"
                    } else {
                        "自動インデントにする"
                    },
                    shortcut: "",
                    action: MenuAction::ToggleAutoIndent,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: if self.line_numbers_visible() {
                        "行番号を非表示"
                    } else {
                        "行番号を表示"
                    },
                    shortcut: "Alt+Shift+L",
                    action: MenuAction::ToggleLineNumbers,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: if self.overwrite_mode {
                        "挿入モードに戻す"
                    } else {
                        "上書きモードにする"
                    },
                    shortcut: "Ins",
                    action: MenuAction::ToggleOverwrite,
                    enabled: can_edit,
                },
            ],
            TopMenu::Search => vec![
                MenuEntry::Item {
                    label: "検索…",
                    shortcut: "Ctrl+F",
                    action: MenuAction::OpenSearch(SearchDialog::Find),
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "次を検索",
                    shortcut: "F3 / Alt+N",
                    action: MenuAction::RepeatSearch(false),
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "前を検索",
                    shortcut: "Shift+F3 / Alt+Shift+N",
                    action: MenuAction::RepeatSearch(true),
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "クリップボードの文字列を検索",
                    shortcut: "Alt+F3",
                    action: MenuAction::FindClipboard,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: if self.search.highlight_enabled() {
                        "検索ハイライトをオフ"
                    } else {
                        "検索ハイライトをオン"
                    },
                    shortcut: "Shift+F5",
                    action: MenuAction::ToggleSearchHighlight,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "行マークの切替",
                    shortcut: "",
                    action: MenuAction::ToggleSearchMarks,
                    enabled: in_editor,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "置換…",
                    shortcut: "Ctrl+R",
                    action: MenuAction::OpenSearch(SearchDialog::Replace),
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "Grep…",
                    shortcut: "Ctrl+G",
                    action: MenuAction::OpenSearch(SearchDialog::Grep),
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: "指定行へジャンプ…",
                    shortcut: "Ctrl+J",
                    action: MenuAction::OpenSearch(SearchDialog::Jump),
                    enabled: in_editor,
                },
            ],
            TopMenu::Macro => vec![
                MenuEntry::Item {
                    label: if self.is_recording_macro() {
                        "マクロの記録終了"
                    } else {
                        "マクロの記録開始"
                    },
                    shortcut: "Shift+Ctrl+M",
                    action: MenuAction::ToggleMacroRecord,
                    enabled: macro_ok,
                },
                MenuEntry::Item {
                    label: "マクロの実行",
                    shortcut: "Shift+Ctrl+L",
                    action: MenuAction::RunMacro,
                    enabled: macro_ok
                        && !self.is_recording_macro()
                        && !self.is_running_macro()
                        && self.key_macro.current.is_some(),
                },
                MenuEntry::Item {
                    label: "マクロの読み込み・編集…",
                    shortcut: "Ctrl+L",
                    action: MenuAction::LoadMacro,
                    enabled: macro_ok && !self.is_recording_macro(),
                },
            ],
            TopMenu::Tools => vec![
                MenuEntry::Item {
                    label: if in_md_view {
                        "テキスト編集モードへ"
                    } else {
                        "Markdown Viewモードへ"
                    },
                    shortcut: "Ctrl+Shift+V / Alt+P",
                    action: MenuAction::ToggleMarkdownView,
                    enabled: in_editor,
                },
                MenuEntry::Item {
                    label: if self.is_project_tab_active() {
                        "プロジェクトモードから戻る"
                    } else {
                        "プロジェクトモード"
                    },
                    shortcut: "Alt+E",
                    action: MenuAction::ToggleProjectMode,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: if self.agents.visible {
                        "AI セッション表示を閉じる"
                    } else {
                        "AI セッション表示 (agentsview)"
                    },
                    shortcut: "F4（プロジェクト）",
                    action: MenuAction::ToggleAgentsPanel,
                    enabled: self.agents_key_active(),
                },
                MenuEntry::Item {
                    label: if self.mode == AppMode::Terminal {
                        "ターミナルから戻る"
                    } else {
                        "ターミナル"
                    },
                    shortcut: if self.mode == AppMode::Terminal {
                        "Alt+K / Ctrl+Tab"
                    } else {
                        "Alt+K"
                    },
                    action: MenuAction::ToggleTerminal,
                    enabled: true,
                },
                MenuEntry::Submenu {
                    label: "ブラウザ",
                    items: vec![
                        MenuEntry::Item {
                            label: if self.mode == AppMode::Browser {
                                "ブラウザから戻る"
                            } else {
                                "編集中の HTML を表示"
                            },
                            shortcut: "Alt+B",
                            action: MenuAction::ToggleBrowser,
                            enabled: true,
                        },
                        MenuEntry::Item {
                            label: "新しいタブ",
                            shortcut: "Ctrl+T",
                            action: MenuAction::NewBrowserTab,
                            enabled: true,
                        },
                        MenuEntry::Item {
                            label: "このタブを閉じる",
                            shortcut: "Ctrl+W",
                            action: MenuAction::CloseBrowserTab,
                            enabled: self.mode == AppMode::Browser,
                        },
                    ],
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: if self.word_wrap {
                        "折り返し表示を解除"
                    } else {
                        "長い行を折り返して表示"
                    },
                    shortcut: "Alt+W",
                    action: MenuAction::ToggleWordWrap,
                    enabled: true,
                },
                MenuEntry::Item {
                    label: if split_on {
                        "分割表示を解除"
                    } else {
                        "上下に分割"
                    },
                    shortcut: if self.agents_key_active() {
                        "Alt+S"
                    } else {
                        "F4 / Alt+S"
                    },
                    action: MenuAction::ToggleSplit,
                    enabled: in_editor && !self.cur_buf().is_huge(),
                },
                MenuEntry::Item {
                    label: "もう一方のペインへ",
                    shortcut: "Alt+O",
                    action: MenuAction::SwitchSplitPane,
                    enabled: split_on || (self.agents_key_active() && self.agents.visible),
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "次のバッファへ切替",
                    shortcut: "Ctrl+Tab",
                    action: MenuAction::NextBuffer,
                    enabled: self.buffers.len() > 1,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: if self.always_on_top {
                        "最前面固定を解除"
                    } else {
                        "最前面に固定"
                    },
                    shortcut: "Alt+T",
                    action: MenuAction::ToggleAlwaysOnTop,
                    enabled: true,
                },
                MenuEntry::Submenu {
                    label: "背景透過",
                    items: vec![
                        MenuEntry::Item {
                            label: "濃くする (+10%)",
                            shortcut: "Alt+↑",
                            action: MenuAction::OpacityUp,
                            enabled: self.bg_opacity < window_style::MAX_OPACITY,
                        },
                        MenuEntry::Item {
                            label: "透過する (-10%)",
                            shortcut: "Alt+↓",
                            action: MenuAction::OpacityDown,
                            enabled: self.bg_opacity > window_style::MIN_OPACITY,
                        },
                        MenuEntry::Item {
                            label: "解除 (100%)",
                            shortcut: "Alt+0",
                            action: MenuAction::OpacityReset,
                            enabled: self.bg_opacity < window_style::MAX_OPACITY,
                        },
                    ],
                },
                MenuEntry::Submenu {
                    label: "文字透過",
                    items: vec![
                        MenuEntry::Item {
                            label: "濃くする (+10%)",
                            shortcut: "Alt+Shift++",
                            action: MenuAction::TextOpacityUp,
                            enabled: self.text_opacity < window_style::MAX_OPACITY,
                        },
                        MenuEntry::Item {
                            label: "透過する (-10%)",
                            shortcut: "Alt+Shift+-",
                            action: MenuAction::TextOpacityDown,
                            enabled: self.text_opacity > window_style::MIN_OPACITY,
                        },
                        MenuEntry::Item {
                            label: "解除 (100%)",
                            shortcut: "Alt+Shift+0",
                            action: MenuAction::TextOpacityReset,
                            enabled: self.text_opacity < window_style::MAX_OPACITY,
                        },
                    ],
                },
                MenuEntry::Submenu {
                    label: "フォント",
                    items: vec![
                        MenuEntry::Item {
                            label: "サイズ拡大",
                            shortcut: "Ctrl++",
                            action: MenuAction::FontZoomIn,
                            enabled: self.font_size < MAX_FONT_SIZE,
                        },
                        MenuEntry::Item {
                            label: "サイズ縮小",
                            shortcut: "Ctrl+-",
                            action: MenuAction::FontZoomOut,
                            enabled: self.font_size > MIN_FONT_SIZE,
                        },
                        MenuEntry::Item {
                            label: "サイズリセット (16pt)",
                            shortcut: "Ctrl+0",
                            action: MenuAction::FontReset,
                            enabled: true,
                        },
                    ],
                },
                MenuEntry::Separator,
                MenuEntry::Submenu {
                    label: "他アプリ連携",
                    items: vec![
                        send_item(
                            "Claude Code へ送信",
                            "Alt+C → C",
                            SendTarget::ClaudeCode,
                            false,
                            false,
                        ),
                        send_item(
                            "Claude Code へ場所付きで送信",
                            "Alt+C → Shift+C",
                            SendTarget::ClaudeCode,
                            true,
                            false,
                        ),
                        send_item(
                            "Claude Code へ貼り付けのみ",
                            "Alt+C → V",
                            SendTarget::ClaudeCode,
                            false,
                            true,
                        ),
                        send_item("Codex へ送信", "Alt+C → X", SendTarget::Codex, false, false),
                        send_item(
                            "Codex へ場所付きで送信",
                            "Alt+C → Shift+X",
                            SendTarget::Codex,
                            true,
                            false,
                        ),
                        send_item(
                            "Codex へ貼り付けのみ",
                            "Alt+C → B",
                            SendTarget::Codex,
                            false,
                            true,
                        ),
                        MenuEntry::Item {
                            label: "Claude Code で新規セッション",
                            shortcut: "Alt+C → N",
                            action: MenuAction::NewSessionClaudeCode,
                            enabled: can_send,
                        },
                        MenuEntry::Item {
                            label: "Codex で新規セッション",
                            shortcut: "Alt+C → M",
                            action: MenuAction::NewSessionCodex,
                            enabled: can_send,
                        },
                        MenuEntry::Item {
                            label: "GitHub Desktop で Push",
                            shortcut: "Alt+C → P",
                            action: MenuAction::PushGitHubDesktop,
                            enabled: can_send,
                        },
                        MenuEntry::Item {
                            label: "TortoiseGitで同期",
                            shortcut: "Alt+Shift+G",
                            action: MenuAction::OpenTortoiseGitSync,
                            enabled: cfg!(windows)
                                && in_editor
                                && self.cur_buf().file_path.is_some(),
                        },
                    ],
                },
            ],
            TopMenu::About => vec![
                MenuEntry::Item {
                    label: "キーバインド・操作ヘルプ",
                    shortcut: "F1",
                    action: MenuAction::ShowHelp,
                    enabled: true,
                },
                MenuEntry::Separator,
                MenuEntry::Item {
                    label: "バージョン情報...",
                    shortcut: "",
                    action: MenuAction::ShowAbout,
                    enabled: true,
                },
            ],
        }
    }

    /// 最近使ったファイルに文字コードを添え、開いているものに印を付ける。
    fn recent_file_menu_items(&self) -> Vec<MenuEntry> {
        let open: Vec<PathBuf> = self
            .buffers
            .iter()
            .filter_map(|slot| slot.buffer.file_path.as_deref())
            .filter_map(history::normalize)
            .collect();
        recent_items_or_placeholder(
            self.history
                .files
                .iter()
                .take(RECENT_MENU_MAX)
                .enumerate()
                .map(|(i, f)| MenuEntry::Recent {
                    label: format!(
                        "{} {}{}  [{}]",
                        recent_access_key(i),
                        favorite_mark(i < self.history.favorite_files),
                        f.path.display(),
                        f.encoding
                    ),
                    action: MenuAction::OpenRecentFile(i),
                    checked: open.iter().any(|p| history::same_path(p, &f.path)),
                })
                .collect(),
        )
    }

    fn tab_menu_items(&self) -> Vec<MenuEntry> {
        let mut items: Vec<_> = self
            .buffers
            .iter()
            .enumerate()
            .map(|(idx, slot)| MenuEntry::Tab {
                label: self.buffer_tab_title(idx, slot),
                action: MenuAction::SelectBufferTab(idx),
                checked: self.mode == AppMode::Editor && idx == self.active_buf,
            })
            .collect();
        if self.terminal.is_some() {
            items.push(MenuEntry::Tab {
                label: "TERM".to_string(),
                action: MenuAction::SelectTerminalTab,
                checked: self.mode == AppMode::Terminal,
            });
        }
        let many = self.browsers.len() > 1;
        items.extend(
            self.browsers
                .iter()
                .enumerate()
                .map(|(idx, tab)| MenuEntry::Tab {
                    label: bars::browser_tab_name(many.then_some(idx + 1), tab.label()),
                    action: MenuAction::SelectBrowserTab(idx),
                    checked: self.mode == AppMode::Browser && idx == self.active_browser,
                }),
        );
        items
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
            MenuAction::SaveFile => self.trigger_save(),
            MenuAction::SaveAs => self.trigger_save_as(),
            MenuAction::SaveWithEncoding => self.open_encoding_dialog(),
            MenuAction::Print => self.open_print_dialog(),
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
            MenuAction::ToggleSyntaxHighlight => {
                self.syntax_highlight = !self.syntax_highlight;
                self.save_settings();
            }
            MenuAction::ToggleAutoIndent => self.toggle_auto_indent(),
            MenuAction::ToggleLineNumbers => self.toggle_line_numbers(),
            MenuAction::ToggleOverwrite => self.toggle_overwrite_mode(),
            MenuAction::OpenSearch(dialog) => self.open_search_dialog(dialog),
            MenuAction::RepeatSearch(up) => self.repeat_search(up),
            MenuAction::FindClipboard => self.find_clipboard_text(),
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
                if self.mode == AppMode::Editor && !self.is_markdown_view() {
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

    pub(super) fn render_menu_bar(&mut self, ctx: &egui::Context) {
        if self.open_menu.is_some() {
            // Keep IME off while navigating an open menu so arrows / Enter / ESC stay crisp
            ctx.output_mut(|o| o.ime = None);
        }

        let mut header_rects = TopMenu::ALL.map(|menu| (menu, Rect::NOTHING));
        let mut bar_rect = Rect::NOTHING;
        let mut clicked_header: Option<TopMenu> = None;
        let mut hovered_header: Option<TopMenu> = None;
        let mut font_cmd: Option<i8> = None;
        let mut win_cmd: Option<MenuAction> = None;

        egui::TopBottomPanel::top("menu_bar")
            .exact_height(24.0)
            .frame(
                egui::Frame::NONE
                    .fill(bg(MENU_BAR_BG))
                    .inner_margin(egui::Margin::symmetric(6, 1))
                    .stroke(Stroke::new(1.0_f32, GUTTER_SEP)),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                bar_rect = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    for (slot_idx, &menu) in TopMenu::ALL.iter().enumerate() {
                        let label = menu.label();
                        let font = FontId::monospace(12.5);
                        let text_w = ui.fonts(|f| {
                            f.layout_no_wrap(label.to_string(), font.clone(), TEXT_WHITE)
                                .size()
                                .x
                        });
                        let btn_size = Vec2::new(text_w + 16.0, 20.0);
                        // Non-focusable click region so keyboard focus is NEVER stolen from editor/filer
                        let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::CLICK);
                        header_rects[slot_idx] = (menu, rect);

                        let is_open = self.open_menu == Some(menu);
                        if resp.hovered() {
                            hovered_header = Some(menu);
                        }
                        if resp.clicked() {
                            clicked_header = Some(menu);
                        }

                        if ui.is_rect_visible(rect) {
                            let painter = ui.painter();
                            if is_open || resp.hovered() {
                                let fill = if is_open {
                                    MENU_ITEM_HOVER
                                } else {
                                    MENU_BAR_HOVER
                                };
                                painter.rect(
                                    rect,
                                    CornerRadius::same(2),
                                    fill,
                                    Stroke::new(
                                        1.0_f32,
                                        if is_open { TEXT_CYAN } else { BORDER_BLUE },
                                    ),
                                    StrokeKind::Inside,
                                );
                            }
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                label,
                                font,
                                if is_open { TEXT_CYAN } else { TEXT_WHITE },
                            );
                        }
                    }

                    // 右端: 文字・背景の透過、最前面、フォントサイズ（どの画面でも同じ位置）
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        font_cmd = Self::paint_font_size_controls(ui, self.font_size);
                        ui.add_space(6.0);
                        win_cmd = Self::paint_window_style_controls(
                            ui,
                            self.bg_opacity,
                            self.text_opacity,
                            self.always_on_top,
                        );
                    });
                });
            });

        if win_cmd.is_some() || font_cmd.is_some() {
            self.open_menu = None;
            self.open_submenu = None;
        }
        if let Some(action) = win_cmd {
            self.execute_menu_action(ctx, action);
        }
        match font_cmd {
            Some(1) => self.zoom_in_font(),
            Some(-1) => self.zoom_out_font(),
            Some(_) => self.reset_font_size(),
            None => {}
        }

        if let Some(menu) = clicked_header {
            if self.open_menu == Some(menu) {
                self.open_menu = None;
            } else {
                self.open_top_menu(menu);
            }
        } else if let (Some(open), Some(hovered)) = (self.open_menu, hovered_header) {
            if open != hovered {
                self.open_top_menu(hovered);
            }
        }

        // Dropdown popup rendered on Foreground layer
        let mut triggered_action: Option<MenuAction> = None;
        let mut popup_rect = Rect::NOTHING;
        let mut submenu_rect = Rect::NOTHING;
        let mut submenu_anchor: Option<(usize, Rect)> = None;

        if let Some(active_menu) = self.open_menu {
            let anchor_rect = header_rects
                .iter()
                .find(|(m, _)| *m == active_menu)
                .map(|(_, r)| *r)
                .unwrap_or(bar_rect);
            let entries = self.build_menu_entries(active_menu);
            let popup_w = 302.0_f32;
            let row_h = 24.0_f32;
            let sep_h = 9.0_f32;
            let selected_idx = self.menu_selected_idx;

            let area_resp = egui::Area::new(egui::Id::new("lz_menu_popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(anchor_rect.min.x, bar_rect.max.y))
                .show(ctx, |ui| {
                    let frame_resp = Self::menu_popup_frame().show(ui, |ui| {
                        ui.set_width(popup_w);
                        ui.spacing_mut().item_spacing.y = 1.0;

                        for (idx, entry) in entries.iter().enumerate() {
                            match entry {
                                MenuEntry::Separator => {
                                    Self::paint_menu_separator(ui, popup_w, sep_h);
                                }
                                MenuEntry::Item {
                                    label,
                                    shortcut,
                                    action,
                                    enabled,
                                } => {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(popup_w, row_h),
                                        Sense::click(),
                                    );
                                    if resp.hovered() {
                                        self.menu_selected_idx = idx;
                                        self.open_submenu = None;
                                    }
                                    let is_selected = idx == selected_idx || resp.hovered();
                                    Self::paint_menu_row(
                                        ui,
                                        rect,
                                        label,
                                        shortcut,
                                        *enabled,
                                        is_selected,
                                    );
                                    if *enabled && resp.clicked() {
                                        triggered_action = Some(*action);
                                    }
                                    if matches!(
                                        action,
                                        MenuAction::OpenSearch(
                                            SearchDialog::Find
                                                | SearchDialog::Replace
                                                | SearchDialog::Grep
                                        )
                                    ) {
                                        resp.on_hover_text(super::search::HISTORY_HINT);
                                    }
                                }
                                MenuEntry::Recent { .. } | MenuEntry::Tab { .. } => {}
                                MenuEntry::Submenu { label, .. } => {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(popup_w, row_h),
                                        Sense::click(),
                                    );
                                    if (resp.hovered() || resp.clicked())
                                        && self.open_submenu != Some(idx)
                                    {
                                        self.open_submenu_at(&entries, idx);
                                    }
                                    let is_open = self.open_submenu == Some(idx);
                                    if is_open {
                                        submenu_anchor = Some((idx, rect));
                                    }
                                    let is_selected =
                                        idx == selected_idx || resp.hovered() || is_open;
                                    Self::paint_menu_row(ui, rect, label, "▶", true, is_selected);
                                }
                            }
                        }
                    });
                    popup_rect = frame_resp.response.rect;
                });
            if popup_rect == Rect::NOTHING {
                popup_rect = area_resp.response.rect;
            }

            // サブメニュー: 親項目の右に開く（画面の右端を越えるなら左に開く）
            if let Some((parent_idx, anchor)) = submenu_anchor {
                if let Some(MenuEntry::Submenu { items, .. }) = entries.get(parent_idx) {
                    let frame_pad = 4.0_f32;
                    let screen = ctx.screen_rect();
                    // 履歴やタブ名は、最も長い行に合わせて広げる（画面幅まで）
                    let text_w = items
                        .iter()
                        .filter_map(|e| match e {
                            MenuEntry::Recent { label, .. } | MenuEntry::Tab { label, .. } => {
                                Some(ctx.fonts(|f| {
                                    f.layout_no_wrap(
                                        recent_row_text(label),
                                        FontId::monospace(12.5),
                                        TEXT_WHITE,
                                    )
                                    .size()
                                    .x
                                }))
                            }
                            _ => None,
                        })
                        .fold(0.0_f32, f32::max);
                    // 入らないときは親メニューの左端から 1 文字分右に置き、親の項目を選べるようにする
                    let edge = ctx.fonts(|f| {
                        f.layout_no_wrap("M".to_string(), FontId::monospace(12.5), TEXT_WHITE)
                            .size()
                            .x
                    });
                    let (sub_w, x) = submenu_placement(
                        text_w + 24.0,
                        popup_rect,
                        screen,
                        frame_pad * 2.0 + 3.0,
                        edge,
                    );
                    let sub_selected = self.submenu_selected_idx;
                    let has_recent_items = matches!(items.first(), Some(MenuEntry::Recent { .. }));
                    let has_tabs = matches!(items.first(), Some(MenuEntry::Tab { .. }));
                    let pointer_moved = ctx.input(|input| input.pointer.delta() != Vec2::ZERO);
                    let row_gap = 1.0;
                    let frame_height = frame_pad * 2.0 + 3.0;
                    let max_height =
                        (screen.bottom() - bar_rect.bottom() - frame_height).max(row_h);
                    let rows_height =
                        items.len() as f32 * row_h + items.len().saturating_sub(1) as f32 * row_gap;
                    let scroll_tabs = rows_height > max_height;
                    let mut y = anchor.min.y - frame_pad;
                    if has_tabs {
                        y = y.min(screen.bottom() - rows_height.min(max_height) - frame_height);
                    }
                    let sub_resp = egui::Area::new(egui::Id::new("lz_menu_submenu"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(Pos2::new(x, y))
                        .constrain(false)
                        .show(ctx, |ui| {
                            Self::menu_popup_frame().show(ui, |ui| {
                                ui.set_width(sub_w);
                                ui.spacing_mut().item_spacing.y = row_gap;
                                if has_tabs {
                                    let follow_selection = scroll_tabs
                                        && ctx.input(|input| {
                                            [
                                                Key::ArrowDown,
                                                Key::ArrowUp,
                                                Key::ArrowRight,
                                                Key::Enter,
                                            ]
                                            .into_iter()
                                            .any(|key| input.key_pressed(key))
                                        });
                                    let mut draw_tabs = |ui: &mut egui::Ui| {
                                        let width = ui.available_width();
                                        for (idx, entry) in items.iter().enumerate() {
                                            let MenuEntry::Tab {
                                                label,
                                                action,
                                                checked,
                                            } = entry
                                            else {
                                                continue;
                                            };
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(width, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() && pointer_moved && !follow_selection
                                            {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let selected = idx == self.submenu_selected_idx;
                                            if selected && follow_selection {
                                                ui.scroll_to_rect(rect, None);
                                            }
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                &recent_row_text(label),
                                                "",
                                                true,
                                                selected,
                                            );
                                            if *checked {
                                                Self::paint_menu_check(ui, rect);
                                            }
                                            if resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                    };
                                    if scroll_tabs {
                                        // Area の前フレームの高さでスクロール領域が縮まないようにする。
                                        ui.set_max_height(max_height);
                                        egui::ScrollArea::vertical()
                                            .id_salt("tab_list")
                                            .min_scrolled_height(row_h)
                                            .max_height(max_height)
                                            .show(ui, draw_tabs);
                                    } else {
                                        draw_tabs(ui);
                                    }
                                    return;
                                }
                                if has_recent_items {
                                    ui.label("Delete  履歴から削除");
                                }
                                for (idx, entry) in items.iter().enumerate() {
                                    match entry {
                                        MenuEntry::Item {
                                            label,
                                            shortcut,
                                            action,
                                            enabled,
                                        } => {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(sub_w, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let is_selected = idx == sub_selected || resp.hovered();
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                label,
                                                shortcut,
                                                *enabled,
                                                is_selected,
                                            );
                                            if *enabled && resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                        MenuEntry::Recent {
                                            label,
                                            action,
                                            checked,
                                        } => {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(sub_w, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() && pointer_moved {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let is_selected = idx == self.submenu_selected_idx;
                                            let text = elide_recent_row(
                                                &recent_row_text(label),
                                                sub_w - 20.0,
                                                &|s: &str| {
                                                    ui.fonts(|f| {
                                                        f.layout_no_wrap(
                                                            s.to_string(),
                                                            FontId::monospace(12.5),
                                                            TEXT_WHITE,
                                                        )
                                                        .size()
                                                        .x
                                                    })
                                                },
                                            );
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                &text,
                                                "",
                                                true,
                                                is_selected,
                                            );
                                            if *checked {
                                                Self::paint_menu_check(ui, rect);
                                            }
                                            if resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                        _ => Self::paint_menu_separator(ui, sub_w, sep_h),
                                    }
                                }
                            });
                        });
                    submenu_rect = sub_resp.response.rect;
                }
            }
        }

        if let Some(action) = triggered_action {
            self.execute_menu_action(ctx, action);
        } else if self.open_menu.is_some() && clicked_header.is_none() {
            // Close menu if the user clicked anywhere outside the menu bar and the popups
            let clicked_outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|pos| {
                        !bar_rect.contains(pos)
                            && !popup_rect.contains(pos)
                            && !submenu_rect.contains(pos)
                    })
            });
            if clicked_outside {
                self.open_menu = None;
            }
        }
    }

    fn menu_popup_frame() -> egui::Frame {
        egui::Frame::NONE
            .fill(MENU_POPUP_BG)
            .stroke(Stroke::new(1.5_f32, TEXT_CYAN))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(egui::Margin::symmetric(4, 4))
    }

    fn paint_menu_separator(ui: &mut egui::Ui, width: f32, height: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let y = rect.center().y;
        ui.painter().line_segment(
            [
                Pos2::new(rect.min.x + 6.0, y),
                Pos2::new(rect.max.x - 6.0, y),
            ],
            Stroke::new(1.0_f32, GUTTER_SEP),
        );
    }

    /// 履歴の行の左端の印（開いているファイル）。フォントに頼らず線で描く。
    fn paint_menu_check(ui: &egui::Ui, rect: Rect) {
        let x = rect.min.x + 6.0;
        let y = rect.center().y;
        ui.painter().add(egui::Shape::line(
            vec![
                Pos2::new(x, y),
                Pos2::new(x + 3.5, y + 3.5),
                Pos2::new(x + 10.0, y - 4.5),
            ],
            Stroke::new(2.0_f32, TEXT_CYAN),
        ));
    }

    /// メニューの 1 行（左に項目名、右にショートカットかサブメニューの ▶）。
    fn paint_menu_row(
        ui: &egui::Ui,
        rect: Rect,
        label: &str,
        shortcut: &str,
        enabled: bool,
        selected: bool,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        // 長い履歴のパスは行の右端で切る（枠の外へはみ出さない）
        let p = ui.painter_at(rect);
        if selected && enabled {
            p.rect_filled(rect, CornerRadius::same(2), MENU_ITEM_HOVER);
        }
        p.text(
            Pos2::new(rect.min.x + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(12.5),
            if enabled {
                TEXT_WHITE
            } else {
                MENU_TEXT_DISABLED
            },
        );
        if !shortcut.is_empty() {
            let sc_color = if !enabled {
                MENU_TEXT_DISABLED
            } else if selected {
                TEXT_CYAN
            } else {
                TEXT_DIM_CYAN
            };
            p.text(
                Pos2::new(rect.max.x - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                shortcut,
                FontId::monospace(11.5),
                sc_color,
            );
        }
    }

    /// メニューバー右端の [最前面] [透過 n%] 表示。クリックで切替、透過表示は右クリックで濃くする。
    pub(super) fn paint_window_style_controls(
        ui: &mut egui::Ui,
        opacity: u8,
        text_opacity: u8,
        always_on_top: bool,
    ) -> Option<MenuAction> {
        let top_resp = ui
            .add(bar_button(
                egui::RichText::new(if always_on_top { "TOP" } else { "top" })
                    .font(FontId::monospace(12.5))
                    .strong(),
            ))
            .on_hover_text("最前面固定の切替 (Alt+T)");
        let top_cmd = top_resp.clicked().then_some(MenuAction::ToggleAlwaysOnTop);
        let op_cmd = opacity_button(
            ui,
            "背",
            opacity,
            "背景の不透明度: クリックで薄く / 右クリック・Shift+クリックで濃く (Alt+↓ / Alt+↑ / Alt+0)",
            [
                MenuAction::OpacityUp,
                MenuAction::OpacityDown,
                MenuAction::OpacityReset,
            ],
        );
        let text_cmd = opacity_button(
            ui,
            "字",
            text_opacity,
            "文字の不透明度: クリックで薄く / 右クリック・Shift+クリックで濃く (Alt+Shift+- / Alt+Shift++ / Alt+Shift+0)",
            [
                MenuAction::TextOpacityUp,
                MenuAction::TextOpacityDown,
                MenuAction::TextOpacityReset,
            ],
        );
        text_cmd.or(op_cmd).or(top_cmd)
    }

    pub(super) fn paint_font_size_controls(ui: &mut egui::Ui, font_size: f32) -> Option<i8> {
        // Returns Some(-1) for shrink, Some(0) for reset, Some(1) for enlarge.
        // Rendered inside a right_to_left layout: add '+', then '16pt', then '-' so visually: [-] 16pt [+]
        let mut cmd: Option<i8> = None;

        if font_step_button(
            ui,
            "+",
            font_size < MAX_FONT_SIZE,
            "フォント拡大 (Ctrl++ / Ctrl+=)",
        ) {
            cmd = Some(1);
        }

        let pt_label = format!("{}pt", font_size.round() as i32);
        let pt_resp = ui
            .add(
                bar_button(
                    egui::RichText::new(pt_label)
                        .font(FontId::monospace(12.5))
                        .strong(),
                )
                .min_size(Vec2::new(40.0, 18.0)),
            )
            .on_hover_text("クリックでデフォルトサイズ (16pt) へリセット (Ctrl+0)");
        if pt_resp.clicked() {
            cmd = Some(0);
        }

        if font_step_button(ui, "-", font_size > MIN_FONT_SIZE, "フォント縮小 (Ctrl+-)") {
            cmd = Some(-1);
        }

        cmd
    }
}

/// メニューバー右端のボタンの共通の見た目。Tab のフォーカス移動では止まらない（クリック専用）。
fn bar_button(text: egui::RichText) -> egui::Button<'static> {
    egui::Button::new(text)
        .corner_radius(CornerRadius::same(2))
        .sense(Sense::CLICK)
}

/// 透過 n% のボタン。`[濃く, 薄く, 解除]` のうち、クリックで薄く（最小なら解除）、
/// 右クリック・Shift+クリックで濃くする動作を返す。
fn opacity_button(
    ui: &mut egui::Ui,
    prefix: &str,
    value: u8,
    hover: &str,
    [up, down, reset]: [MenuAction; 3],
) -> Option<MenuAction> {
    let resp = ui
        .add(bar_button(
            egui::RichText::new(format!("{prefix}{value:>3}%")).font(FontId::monospace(12.5)),
        ))
        .on_hover_text(hover);
    // Shift+クリックは右クリックと同じく濃くする
    let shift = ui.input(|i| i.modifiers.shift);
    if resp.secondary_clicked() || (shift && resp.clicked()) {
        Some(up)
    } else if resp.clicked() {
        Some(if value <= window_style::MIN_OPACITY {
            reset
        } else {
            down
        })
    } else {
        None
    }
}

/// フォントサイズの [+] / [-] ボタン。`active` でなければ薄く表示する。クリックされたら true。
fn font_step_button(ui: &mut egui::Ui, label: &str, active: bool, hover: &str) -> bool {
    ui.add_enabled(
        active,
        bar_button(
            egui::RichText::new(label)
                .font(FontId::monospace(12.5))
                .strong(),
        )
        .min_size(Vec2::new(18.0, 18.0)),
    )
    .on_hover_text(hover)
    .on_disabled_hover_text(hover)
    .clicked()
}

/// 履歴のサブメニューに出す件数（アクセスキー 0-9・A-Z の数）。
const RECENT_MENU_MAX: usize = 36;

/// 先頭 `favorites` 件はお気に入りとして印を付ける。
fn recent_path_menu_items(
    paths: &[PathBuf],
    favorites: usize,
    action: fn(usize) -> MenuAction,
) -> Vec<MenuEntry> {
    recent_items_or_placeholder(
        paths
            .iter()
            .take(RECENT_MENU_MAX)
            .enumerate()
            .map(|(i, path)| MenuEntry::Recent {
                label: format!(
                    "{} {}{}",
                    recent_access_key(i),
                    favorite_mark(i < favorites),
                    path.display()
                ),
                action: action(i),
                checked: false,
            })
            .collect(),
    )
}

fn favorite_mark(favorite: bool) -> &'static str {
    if favorite {
        "★"
    } else {
        ""
    }
}

fn recent_items_or_placeholder(items: Vec<MenuEntry>) -> Vec<MenuEntry> {
    if items.is_empty() {
        vec![MenuEntry::Item {
            label: "（履歴はありません）",
            shortcut: "",
            action: MenuAction::NewBuffer,
            enabled: false,
        }]
    } else {
        items
    }
}

/// サブメニューの幅と左端。`want_w` は中身の幅、`chrome` は枠（余白と線）の左右の合計、
/// `edge` は 1 文字分の幅。親メニューの右に開き、入らなければ左に開く。
/// どちらにも入らなければ、親メニューの左端から 1 文字分右に置き（親メニューの左端を
/// 見えるままにして、マウスで親の項目を選べるようにする）、幅を画面の右端に収める。
fn submenu_placement(
    want_w: f32,
    parent: Rect,
    screen: Rect,
    chrome: f32,
    edge: f32,
) -> (f32, f32) {
    const MIN_W: f32 = 326.0;
    let w = want_w.max(MIN_W);
    let right = parent.max.x - 2.0;
    let right_room = screen.max.x - edge - right - chrome;
    if w <= right_room {
        return (w, right);
    }
    let left_room = parent.min.x + 2.0 - chrome - (screen.min.x + edge);
    if w <= left_room {
        return (w, parent.min.x - w - chrome + 2.0);
    }
    // 全文が入らなくても最小幅が入れば隣に出す（長いパスは先頭を省略する）
    if right_room >= MIN_W {
        return (right_room, right);
    }
    if left_room >= MIN_W {
        return (left_room, parent.min.x - left_room - chrome + 2.0);
    }
    let x = (parent.min.x + edge).max(screen.min.x + edge);
    let max_w = (screen.max.x - edge - x - chrome).max(40.0);
    (w.min(max_w), x)
}

/// 履歴の行の印の幅を空けた表示文字列。
fn recent_row_text(label: &str) -> String {
    format!("  {label}")
}

/// 幅 `avail` に入らない履歴の行は、アクセスキーを残してパスの先頭側を「…」で省略する。
/// できるだけパスの区切りで切り、ファイル名だけでも入らなければ文字単位で切る。
fn elide_recent_row(text: &str, avail: f32, width: &dyn Fn(&str) -> f32) -> String {
    if width(text) <= avail {
        return text.to_string();
    }
    // "  0 " までを残す
    let head_len = text
        .char_indices()
        .filter(|(_, c)| *c == ' ')
        .nth(2)
        .map_or(0, |(i, _)| i + 1);
    let (head, rest) = text.split_at(head_len);
    let candidate = |i: usize| format!("{head}…{}", &rest[i..]);
    let separators = rest
        .char_indices()
        .filter(|(_, c)| matches!(c, '\\' | '/'))
        .map(|(i, _)| i);
    for i in separators {
        let s = candidate(i);
        if width(&s) <= avail {
            return s;
        }
    }
    let bounds: Vec<usize> = rest.char_indices().map(|(i, _)| i).collect();
    // 省略位置が後ろほど短くなるので、入る最初の位置を二分探索する
    let pos = bounds.partition_point(|&i| width(&candidate(i)) > avail);
    candidate(bounds.get(pos).copied().unwrap_or(rest.len()))
}

/// 履歴の `idx` 番目のアクセスキー（0-9、続けて A-Z）。
fn recent_access_key(idx: usize) -> char {
    match idx {
        0..=9 => char::from(b'0' + idx as u8),
        _ => char::from(b'A' + (idx - 10) as u8),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_submenu_placement_keeps_left_margin() {
        let screen = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 600.0));
        let parent = Rect::from_min_max(Pos2::new(0.0, 20.0), Pos2::new(300.0, 400.0));
        // 短ければ親の右に開く
        assert_eq!(
            submenu_placement(200.0, parent, screen, 11.0, 8.0),
            (326.0, 298.0)
        );
        // 全文は入らなくても右に最小幅が入れば、右端まで使って親の隣に開く
        let parent = Rect::from_min_max(Pos2::new(4.0, 20.0), Pos2::new(300.0, 400.0));
        assert_eq!(
            submenu_placement(5000.0, parent, screen, 11.0, 8.0),
            (483.0, 298.0)
        );
        // 隣に最小幅も入らなければ親メニューの左端から 1 文字分右に置き、右端も画面に収める
        let narrow = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 600.0));
        let (w, x) = submenu_placement(5000.0, parent, narrow, 11.0, 8.0);
        assert_eq!(x, 12.0);
        assert_eq!(x + w + 11.0, 600.0 - 8.0);
        // 親メニューが右寄りで、左に開けば入るなら左に開く
        let parent = Rect::from_min_max(Pos2::new(500.0, 20.0), Pos2::new(700.0, 400.0));
        assert_eq!(
            submenu_placement(400.0, parent, screen, 11.0, 8.0),
            (400.0, 91.0)
        );
    }

    #[test]
    fn test_elide_recent_row_keeps_key_and_file_name() {
        let width = |s: &str| s.chars().count() as f32;
        let text = recent_row_text(r"0 C:\a\bb\ccc\file.txt  [UTF-8]");
        // 入るならそのまま
        assert_eq!(elide_recent_row(&text, 100.0, &width), text);
        // パスの区切りで先頭側を省略する
        assert_eq!(
            elide_recent_row(&text, 27.0, &width),
            r"  0 …\ccc\file.txt  [UTF-8]"
        );
        // ファイル名も入らなければ文字単位で切る
        assert_eq!(elide_recent_row(&text, 14.0, &width), "  0 …  [UTF-8]");
        assert_eq!(elide_recent_row(&text, 17.0, &width), "  0 …txt  [UTF-8]");
    }
}
