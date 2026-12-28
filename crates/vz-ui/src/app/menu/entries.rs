//! メニュー項目の定義と、履歴・タブからの項目の組み立て。

use super::super::*;

impl VzEditorApp {
    pub(in crate::app) fn build_menu_entries(&self, menu: TopMenu) -> Vec<MenuEntry> {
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
                    label: "再読み込み",
                    shortcut: "F5",
                    action: MenuAction::ReloadFile,
                    enabled: in_editor && self.cur_buf().file_path.is_some(),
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
                MenuEntry::Item {
                    label: "プロパティ",
                    shortcut: "Alt+Enter",
                    action: MenuAction::FileProperties,
                    enabled: in_editor && self.cur_buf().file_path.is_some(),
                },
                MenuEntry::Item {
                    label: "フルパスをコピー",
                    shortcut: "Ctrl+\\",
                    action: MenuAction::CopyFilePath,
                    enabled: in_editor && self.cur_buf().file_path.is_some(),
                },
                MenuEntry::Item {
                    label: "フルパスとカーソル位置をコピー",
                    shortcut: "Ctrl+^",
                    action: MenuAction::CopyFileLocation,
                    enabled: in_editor && self.cur_buf().file_path.is_some(),
                },
                MenuEntry::Item {
                    label: "Markdown を HTML へ書き出し...",
                    shortcut: "",
                    action: MenuAction::ExportHtml,
                    enabled: self.can_export_html(),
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
                    label: if in_md_view && !self.markdown_has_selection() {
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
                    enabled: in_editor,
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
                MenuEntry::Submenu {
                    label: "行の編集・挿入",
                    items: vec![
                        MenuEntry::Item {
                            label: "行を上へ移動",
                            shortcut: "Alt+Shift+↑",
                            action: MenuAction::MoveLines(false),
                            enabled: can_edit,
                        },
                        MenuEntry::Item {
                            label: "行を下へ移動",
                            shortcut: "Alt+Shift+↓",
                            action: MenuAction::MoveLines(true),
                            enabled: can_edit,
                        },
                        MenuEntry::Item {
                            label: "連続する重複行を削除",
                            shortcut: "Alt+M",
                            action: MenuAction::RemoveDuplicateLines,
                            enabled: can_edit && self.cur_buf().selection_spans_lines(),
                        },
                        MenuEntry::Item {
                            label: "TAB を空白に変換",
                            shortcut: "Ctrl+Alt+F5",
                            action: MenuAction::TabsToSpaces,
                            enabled: can_edit,
                        },
                        MenuEntry::Separator,
                        MenuEntry::Item {
                            label: "日付を挿入",
                            shortcut: "Alt+;",
                            action: MenuAction::InsertDate,
                            enabled: can_edit,
                        },
                        MenuEntry::Item {
                            label: "時刻を挿入",
                            shortcut: "Alt+:",
                            action: MenuAction::InsertTime,
                            enabled: can_edit,
                        },
                    ],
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
                    label: if self.show_whitespace {
                        "全角スペース・タブの印を非表示"
                    } else {
                        "全角スペース・タブの印を表示"
                    },
                    shortcut: "",
                    action: MenuAction::ToggleWhitespace,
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
                MenuEntry::Item {
                    label: "対括弧へ移動",
                    shortcut: "Ctrl+[ / Ctrl+]",
                    action: MenuAction::GotoBracket,
                    enabled: can_edit,
                },
                MenuEntry::Item {
                    label: "カーソル行を画面の中央へ",
                    shortcut: "Ctrl+H",
                    action: MenuAction::CenterCursorLine,
                    enabled: can_edit,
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
                    label: if self.markdown_toc {
                        "Markdown の目次を隠す"
                    } else {
                        "Markdown の目次を表示"
                    },
                    shortcut: "",
                    action: MenuAction::ToggleMarkdownToc,
                    enabled: in_md_view,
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
                    shortcut: "Ctrl+Shift+F1",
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

/// 履歴の `idx` 番目のアクセスキー（0-9、続けて A-Z）。
fn recent_access_key(idx: usize) -> char {
    match idx {
        0..=9 => char::from(b'0' + idx as u8),
        _ => char::from(b'A' + (idx - 10) as u8),
    }
}
