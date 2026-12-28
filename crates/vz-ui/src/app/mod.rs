//! 画面本体 `VzEditorApp`。状態・初期化・`eframe::App` と共通の補助関数を置き、
//! 処理は役割ごとの子モジュールに分ける（docs/基本設計.md の「クレート構成」）。

mod agents_view;
mod backup;
mod bars;
mod browser_view;
mod dialogs;
mod editor_view;
mod external_changes;
mod filer_op;
mod filer_view;
mod files;
mod function_keys;
mod huge;
mod input;
mod keys;
mod macros;
mod markdown_view;
mod menu;
mod print;
mod project_view;
mod release;
mod restore;
mod search;
mod send;
mod split;
mod tab_transfer;
mod terminal_view;
#[cfg(test)]
mod tests;
pub(crate) mod theme;
mod window;
mod wrap;

use crate::fonts::configure_japanese_fonts;
use crate::window_style::{self, bg};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Event, FontId, ImeEvent, Key, Pos2, Rect, Sense, Stroke,
    StrokeKind, Vec2,
};
use filer_op::{FilerOp, RunningOp};
use macros::MacroEditor;
use restore::SavedRestoreAnswer;
use search::{highlight_ranges, SearchDialog, SearchState};
use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use theme::*;
use vz_config::history::{self, History, Visit};
use vz_config::session::{self, DesktopState, EntryKind, SessionEntry, SessionWindow};
use vz_config::settings::{Settings, WindowGeometry};
use vz_core::buffer::{char_to_byte_idx, expand_tabs_for_display, FileStamp, TextBuffer, TextPos};
use vz_core::diff::{self, DiffKind};
use vz_core::encoding::TextEncoding;
use vz_core::filer::{
    create_dir, create_file, format_size, rename_entry, resolve_dir_input, transfer_conflicts,
    ActivePane, FileEntry, FilerState,
};
use vz_core::huge::{HugeDoc, MixedEncoding, OnMixed};
use vz_core::launch::OpenTarget;
use vz_platform::dialog::{spawn_open_dialog, spawn_save_dialog, DialogResult};
use vz_platform::print::PrintResult;
use vz_platform::send_to_app::{
    format_with_location, prepare_text, spawn_send, SendResult, SendTarget,
};
use vz_platform::virtual_desktop::{NativeWindow, VirtualDesktop, VirtualDesktopManager};
use vz_platform::{clipboard, monitor};
use vz_print::{Orientation, PageSetup};
use wrap::WrapLayout;

// --- Font Size Scaling Constants ---
const DEFAULT_FONT_SIZE: f32 = 16.0;
const MIN_FONT_SIZE: f32 = 10.0;
const MAX_FONT_SIZE: f32 = 36.0;
const FONT_SIZE_STEP: f32 = 2.0;

fn calc_line_height(font_size: f32) -> f32 {
    (font_size * 1.45).round().max(font_size + 4.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Editor,
    Filer,
    /// 組み込みターミナル（Alt+K）
    Terminal,
    /// 簡易ブラウザ（Alt+B）
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorAction {
    ToggleHelp,
    ToggleSplit,
    /// プロジェクトタブの AI セッション表示（F4。Windows のみ）
    ToggleAgentsPanel,
    NewBuffer,
    MoveLineStart,
    MoveLineEnd,
    DeleteLine,
    Cut,
    Copy,
    Paste,
    BeginSelect,
    CloseBuffer,
    /// 次を検索（F3）または前を検索（Shift+F3）
    RepeatSearch(bool),
    /// クリップボードの文字列を検索（Alt+F3）
    FindClipboard,
    /// 行の複製（Shift+F10）
    DuplicateLine,
    CopySpecialLine,
    /// ファイルを読み直す（F5）
    ReloadFile,
    /// 検索ハイライトの切替（Shift+F5）
    ToggleSearchHighlight,
    /// 「ファイル」メニューを開く（F12）
    OpenMenu,
    /// 終了（Alt+F4。ctx が要るので F キー欄の側で request_quit を呼ぶ）
    Quit,
    /// 割り当てなし（F キー欄の空欄）
    Nop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilerAction {
    ToggleHelp,
    Rename,
    NewFile,
    Copy,
    Move,
    Delete,
    NewDir,
    CycleSort,
    BackToEditor,
    Quit,
    /// 移動先のフォルダを入力して移る（F11）
    ChangeDir,
    /// 「ファイル」メニューを開く（F12）
    OpenMenu,
    /// 割り当てなし（F キー欄の空欄）
    Nop,
}

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// ビルド日時（実行ファイルの build.rs が埋め込み、起動時に `set_build_at` で渡す。例: 2026/11/24 12:00）
static BUILD_AT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// About に出すビルド日時を設定する。vz-ui で埋め込むと、どのクレートの変更でも vz-ui を再コンパイルするため。
pub fn set_build_at(build_at: &'static str) {
    let _ = BUILD_AT.set(build_at);
}

fn build_at() -> &'static str {
    BUILD_AT.get().copied().unwrap_or("-")
}
/// このフォーク（VZ Editor）のリポジトリ。Cargo.toml の repository から取る。
const FORK_REPO_URL: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopMenu {
    File,
    Edit,
    Search,
    Macro,
    Tools,
    About,
}

impl TopMenu {
    const ALL: [TopMenu; 6] = [
        TopMenu::File,
        TopMenu::Edit,
        TopMenu::Search,
        TopMenu::Macro,
        TopMenu::Tools,
        TopMenu::About,
    ];

    fn label(self) -> &'static str {
        match self {
            TopMenu::File => "ファイル",
            TopMenu::Edit => "編集",
            TopMenu::Search => "検索",
            TopMenu::Macro => "マクロ",
            TopMenu::Tools => "ツール",
            TopMenu::About => "About",
        }
    }

    fn next(self) -> Self {
        match self {
            TopMenu::File => TopMenu::Edit,
            TopMenu::Edit => TopMenu::Search,
            TopMenu::Search => TopMenu::Macro,
            TopMenu::Macro => TopMenu::Tools,
            TopMenu::Tools => TopMenu::About,
            TopMenu::About => TopMenu::File,
        }
    }

    fn prev(self) -> Self {
        match self {
            TopMenu::File => TopMenu::About,
            TopMenu::Edit => TopMenu::File,
            TopMenu::Tools => TopMenu::Macro,
            TopMenu::Macro => TopMenu::Search,
            TopMenu::Search => TopMenu::Edit,
            TopMenu::About => TopMenu::Tools,
        }
    }
}

/// 「保存して終了」の進み具合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuitSaveStep {
    /// 未保存のバッファが無くなった
    Done,
    /// 無題のバッファ（索引）の保存先を尋ねる必要がある
    NeedSaveAs(usize),
    /// 巨大ファイルの確認または保存を待つ
    WaitingForHugeSave,
    /// 保存に失敗した
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    // File
    NewBuffer,
    OpenFile,
    /// ディスク上のファイルを読み直す（キーの割り当てなし）
    ReloadFile,
    SaveFile,
    SaveAs,
    /// 文字コードを選んで保存する（キーの割り当てなし）
    SaveWithEncoding,
    /// 印刷（Ctrl+P。確認ダイアログを出す）
    Print,
    FileProperties,
    /// Markdown を HTML ファイルに書き出す（キーの割り当てなし）
    ExportHtml,
    CloseBuffer,
    /// ファイル→最近使ったファイル（履歴の位置）
    OpenRecentFile(usize),
    /// ファイル→最近使ったフォルダー（履歴の位置）
    OpenRecentFolder(usize),
    /// ファイル→最近起動したファイル（履歴の位置）
    RunRecentFile(usize),
    SelectBufferTab(usize),
    SelectTerminalTab,
    SelectBrowserTab(usize),
    ToggleFiler,
    Quit,
    /// 状態を記録して終了（Alt+Shift+F4。次に Shift を押して起動すると戻る）
    SaveStateAndQuit,
    // Edit
    Undo,
    Redo,
    Cut,
    Copy,
    CopySpecialLine,
    Paste,
    DeleteLine,
    MoveLineStart,
    MoveLineEnd,
    /// 選択行の並べ替え（Alt+A 昇順 / Alt+D 降順。true で降順）
    SortLines(bool),
    /// 選択行（選択なしは現在行）の空白削除（Alt+L 行頭 / Alt+Shift+R 行末。true で行頭）
    TrimWhitespace(bool),
    /// 選択行（選択なしは現在行）の移動（Alt+Shift+↑ / ↓。true で下）
    MoveLines(bool),
    /// 選択行の連続する重複行を除く（Alt+M）
    RemoveDuplicateLines,
    /// 選択行（選択なしは現在行）の TAB を空白にする（Ctrl+Alt+F5）
    TabsToSpaces,
    /// 今日の日付の挿入（Alt+;）
    InsertDate,
    /// 今の時刻の挿入（Alt+:）
    InsertTime,
    /// フルパスのコピー（Ctrl+\）
    CopyFilePath,
    /// フルパス:行:桁 のコピー（Ctrl+^）
    CopyFileLocation,
    ToggleSyntaxHighlight,
    ToggleMarkdownToc,
    /// 改行時の自動インデントの切替（設定に保存）
    ToggleAutoIndent,
    /// 行番号の表示 / 非表示（Alt+Shift+L。設定に保存）
    ToggleLineNumbers,
    /// 全角スペース・タブの印の表示 / 非表示（設定に保存）
    ToggleWhitespace,
    ToggleOverwrite,
    // Search
    OpenSearch(SearchDialog),
    RepeatSearch(bool),
    /// クリップボードの文字列を既定の検索条件で下→上に検索（Alt+F3）
    FindClipboard,
    ToggleSearchHighlight,
    ToggleSearchMarks,
    /// カーソル位置の括弧の対へ移動（Ctrl+[ / Ctrl+]）
    GotoBracket,
    /// カーソル行を画面の中央に表示（Ctrl+H）
    CenterCursorLine,
    // Macro
    /// マクロの記録開始 / 終了（Shift+Ctrl+M）
    ToggleMacroRecord,
    /// マクロの実行（Shift+Ctrl+L）
    RunMacro,
    /// マクロの読み込み（Ctrl+L）
    LoadMacro,
    // Tools
    ToggleMarkdownView,
    /// プロジェクトモード（Alt+E。フォルダツリーとエディターのタブ）
    ToggleProjectMode,
    FontZoomIn,
    FontZoomOut,
    FontReset,
    NextBuffer,
    ToggleAlwaysOnTop,
    ToggleWordWrap,
    ToggleSplit,
    SwitchSplitPane,
    /// プロジェクトタブの AI セッション表示（F4。Windows のみ）
    ToggleAgentsPanel,
    OpacityUp,
    OpacityDown,
    OpacityReset,
    TextOpacityUp,
    TextOpacityDown,
    TextOpacityReset,
    /// Claude Code / Codex へ本文を送る
    SendText(SendTarget, SendOptions),
    PushGitHubDesktop,
    OpenTortoiseGitSync,
    NewSessionClaudeCode,
    NewSessionCodex,
    SelectAll,
    ToggleTerminal,
    ToggleBrowser,
    NewBrowserTab,
    CloseBrowserTab,
    // About
    ShowHelp,
    ShowAbout,
}

#[derive(Debug, Clone)]
enum MenuEntry {
    Item {
        label: &'static str,
        shortcut: &'static str,
        action: MenuAction,
        enabled: bool,
    },
    /// 履歴の 1 件（サブメニュー内だけ）。`label` の先頭 1 文字がアクセスキー。開いているファイルは `checked`
    Recent {
        label: String,
        action: MenuAction,
        checked: bool,
    },
    Tab {
        label: String,
        action: MenuAction,
        checked: bool,
    },
    /// 右へ開くサブメニュー（入れ子にはしない）
    Submenu {
        label: &'static str,
        items: Vec<MenuEntry>,
    },
    Separator,
}

/// 保存先を尋ねている間に表示するタブが変わっても、尋ねたときのバッファを保存する。
#[derive(Debug, Clone, Copy)]
struct SaveTarget {
    content_id: usize,
    /// 保存する文字コード（None ならバッファの今の文字コード）
    encoding: Option<TextEncoding>,
}

#[derive(Debug, Clone)]
struct InlinePathPrompt {
    is_save: bool,
    /// HTML の書き出し先なら、書き出すタブの tab_id
    html_tab: Option<usize>,
    /// 保存先なら、保存するバッファ
    save_target: Option<SaveTarget>,
    path_input: String,
    just_opened: bool,
}

#[derive(Debug)]
enum FilerModal {
    FileProperties {
        path: PathBuf,
        details: String,
    },
    Rename {
        src: PathBuf,
        input: String,
        just_opened: bool,
    },
    NewFile {
        dir: PathBuf,
        input: String,
        just_opened: bool,
        /// プロジェクトのツリーから作る（作ったファイルはプロジェクトタブで開く）
        project: bool,
    },
    NewDir {
        dir: PathBuf,
        input: String,
        just_opened: bool,
        project: bool,
    },
    /// ファイラーの表示中の窓のフォルダ移動（F11）
    ChangeDir {
        input: String,
        just_opened: bool,
    },
    ConfirmCopyOrMove {
        is_move: bool,
        targets: Vec<FileEntry>,
        dst_dir: PathBuf,
        /// targets ごとの、上書き・統合する宛先の名前
        conflicts: Vec<Vec<String>>,
    },
    ConfirmDelete {
        targets: Vec<FileEntry>,
    },
    /// 実行中のコピー・移動・削除
    RunningOp(RunningOp),
    /// コピー・移動・削除できなかった項目と理由
    OpErrors {
        title: String,
        errors: Vec<String>,
    },
    ConfirmCloseBuffer {
        buf_idx: usize,
        name: String,
    },
    /// プロジェクトタブの未保存のファイルを、ツリーで選んだ path に差し替える前の確認
    ConfirmProjectReplace {
        path: PathBuf,
        name: String,
    },
    FindProjectFile(project_view::ProjectFileSearch),
    FavoriteProjects {
        selected: Option<PathBuf>,
        open_failed: bool,
    },
    ConfirmQuit,
    /// 選択範囲が無く、バッファ全体（`lines` 行）を他アプリへ送る前の確認
    ConfirmSendBuffer {
        target: SendTarget,
        opts: SendOptions,
        lines: usize,
    },
    /// 開いたときに無かった、または入力欄で指定した保存先に、別のファイルがある。上書きするか確認する
    ConfirmOverwriteSave {
        tab_id: usize,
        path: PathBuf,
        encoding: TextEncoding,
    },
    /// 巨大ファイルの保存でハードリンクが切れる。保存するか確認する
    ConfirmHardLinkSave {
        tab_id: usize,
        path: PathBuf,
        encoding: TextEncoding,
    },
    /// 巨大ファイルに文書の文字コードと合わない行がある。元のバイトのまま保存するか、そろえるか確認する
    ConfirmMixedSave {
        tab_id: usize,
        path: PathBuf,
        /// 保存しようとした文字コード
        encoding: TextEncoding,
        /// そろえるときの文字コード
        selected: TextEncoding,
        mixed: MixedEncoding,
    },
    /// 文字コードを選んで保存する（保存できなかった理由を message に出す）
    ChooseEncoding {
        selected: TextEncoding,
        message: String,
    },
    /// 開いているファイルが外部で変更された。再読み込みするか確認する
    ConfirmReload {
        buf_idx: usize,
        stamp: FileStamp,
        /// 表示した時刻（直後の打鍵で答えてしまわないようにする）
        shown: std::time::Instant,
    },
    /// メニューの「再読み込み」で、未保存の変更を破棄してよいか確認する
    ConfirmDiscardReload {
        buf_idx: usize,
    },
    /// 印刷の確認（プリンター・向き・文字サイズ・ページ番号・ヘッダーを変えられる）。pages は今の設定でのページ数（None = 大きすぎる）
    ConfirmPrint {
        /// 使えるプリンター（1 つ以上）と、選んでいる番号
        printers: Vec<String>,
        printer: usize,
        pages: Option<usize>,
        /// 印刷するページ（1 始まり、両端を含む）。None は全ページ
        range: Option<(usize, usize)>,
        shown: std::time::Instant,
    },
    /// 起動時に Alt+Shift+F4 の記録が残っている。復元するか確認する（count は残っている記録の数）
    ConfirmSavedRestore {
        count: usize,
        /// そのうち、異常終了した VZ の自動バックアップの数（この起動で見つけた分）
        crashed: usize,
        shown: std::time::Instant,
    },
    /// マクロの記録終了: 名前を付けて保存するか確認する
    SaveMacro {
        input: String,
        just_opened: bool,
    },
    /// マクロの読み込み（保存した一覧から選んで実行）
    LoadMacro {
        selected: usize,
    },
    RepeatMacro {
        selected: usize,
        input: String,
        just_opened: bool,
        invalid: bool,
    },
    /// マクロの編集（読み込みダイアログの F2）。閉じたら読み込みダイアログへ戻る
    EditMacro(MacroEditor),
    /// 前回の保存して終了で外部の変更と衝突した。差分を見せて、どちらを採用するか確認する
    ResolveConflict {
        path: PathBuf,
        diff: Vec<(DiffKind, String)>,
        shown: std::time::Instant,
    },
}

/// 対になる括弧を探した結果と、そのときの文書リビジョン・カーソル位置。
struct BracketCache {
    revision: u64,
    cursor: TextPos,
    pair: Option<(TextPos, TextPos)>,
}

struct BufferSlot {
    syntax: vz_core::highlight::HighlightCache,
    /// 同名のタブや、ドラッグ中に位置が変わったタブも識別する。
    tab_id: usize,
    /// 中身の識別。タブを残してファイルを差し替えると変わる（自動バックアップ用）
    content_id: usize,
    buffer: TextBuffer,
    scroll_x: f32,
    /// 縦スクロール位置（ピクセル。巨大ファイルの行数でも精度が足りるよう f64）
    scroll_y: f64,
    markdown: markdown_view::MarkdownViewState,
    /// 折り返し表示の行割り（折り返しモードのときだけ作る）
    wrap: Option<WrapLayout>,
    /// 行マークを付けたときの文書リビジョンと論理行。
    search_marks: Option<(u64, Vec<usize>)>,
    /// 外部での変更を「再読み込みしない」と答えたときのファイルの状態（同じ変更では再度尋ねない）
    ignored_stamp: Option<FileStamp>,
    /// 外部の変更と衝突して上書きしなかった vz の編集内容を持つ無題バッファなら、元のファイルのパス
    conflict_of: Option<PathBuf>,
    huge: huge::HugeBufferState,
    /// カーソル位置の括弧とその対
    brackets: Option<BracketCache>,
    /// 上下分割表示（分割していなければ None）
    split: Option<split::SplitView>,
    /// プロジェクトタブならフォルダツリー（左に表示し、右はこのバッファ 1 つだけ）
    project: Option<vz_core::project::ProjectTree>,
}

impl BufferSlot {
    fn new(buffer: TextBuffer) -> Self {
        static NEXT_TAB_ID: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            tab_id: id,
            content_id: id,
            syntax: vz_core::highlight::HighlightCache::default(),
            wrap: None,
            search_marks: None,
            buffer,
            scroll_x: 0.0,
            scroll_y: 0.0,
            markdown: markdown_view::MarkdownViewState::default(),
            ignored_stamp: None,
            conflict_of: None,
            huge: huge::HugeBufferState::default(),
            brackets: None,
            split: None,
            project: None,
        }
    }

    /// カーソル位置の括弧とその対。文書とカーソルが同じ間は探し直さない。
    fn bracket_pair(&mut self) -> Option<(TextPos, TextPos)> {
        /// 強調のために探す文字数の上限（描画を待たせない）
        const LIMIT: usize = 200_000;
        let (revision, cursor) = (self.buffer.revision, self.buffer.cursor_pos());
        if let Some(cache) = &self.brackets {
            if (cache.revision, cache.cursor) == (revision, cursor) {
                return cache.pair;
            }
        }
        let pair = self.buffer.bracket_pair_at_cursor(LIMIT);
        self.brackets = Some(BracketCache {
            revision,
            cursor,
            pair,
        });
        pair
    }

    /// 未入力の無題か（入力して Undo で空に戻したものは、やり直せるので含めない）。
    fn is_untouched_untitled(&self) -> bool {
        self.buffer.file_path.is_none()
            && self.project.is_none()
            && !self.buffer.dirty
            && !self.buffer.can_undo()
            && !self.buffer.can_redo()
            && matches!(self.buffer.text_lines(), [line] if line.is_empty())
    }
}

pub struct VzEditorApp {
    mode: AppMode,
    buffers: Vec<BufferSlot>,
    active_buf: usize,
    tab_transfer: tab_transfer::TabTransfer,
    filer: FilerState,

    status_message: String,
    ime_preedit: String,
    ime_active: bool,
    last_window_title: String,
    internal_clipboard: String,

    // Rendering / scrolling state
    font_size: f32,
    line_height: f32,
    need_scroll_to_cursor: bool,
    /// 次にカーソルへスクロールするとき、カーソル行を画面の中央に置く（Ctrl+H）
    center_cursor_line: bool,
    last_visible_lines: usize,
    last_filer_visible_rows: usize,

    // Menu bar & UI overlays / async native dialogs
    open_menu: Option<TopMenu>,
    menu_selected_idx: usize,
    /// 開いているサブメニューの親項目の位置。開いている間はキー操作がサブメニューに行く
    open_submenu: Option<usize>,
    submenu_selected_idx: usize,
    show_help: bool,
    /// ヘルプのスクロールに使うキー（PageUp / PageDown / Home / End）。描画時に反映する
    help_scroll_key: Option<Key>,
    show_about: bool,
    /// About が前のフレームから表示中か。開いたフレームのクリック（メニュー操作）で閉じないための判定。
    about_click_armed: bool,
    pending_dialog: Option<Receiver<DialogResult>>,
    /// pending_dialog が HTML の書き出し先を尋ねているときの、タブの tab_id と最初のパス
    html_export: Option<(usize, PathBuf)>,
    /// pending_dialog が保存先を尋ねているときの、保存するバッファ
    save_target: Option<SaveTarget>,
    inline_prompt: Option<InlinePathPrompt>,
    filer_modal: Option<FilerModal>,
    search: SearchState,

    // Window style: background-only transparency & always-on-top
    bg_opacity: u8,
    text_opacity: u8,
    always_on_top: bool,
    /// false in tests so that user settings are never overwritten.
    persist_settings: bool,
    /// 文字サイズ・不透明度の連続変更をまとめて settings.ini へ書く時刻（`save_settings_soon`）。
    settings_save_at: Option<std::time::Instant>,
    /// 履歴（全プロセス共通。`history_file` が None なら記録はメモリだけ）
    history: History,
    history_file: Option<PathBuf>,
    /// マクロ（記録・実行するマクロ・保存した一覧）
    key_macro: macros::KeyMacro,
    /// 状態の復元中は履歴に記録しない
    history_paused: bool,

    // Quit confirmation (未保存時の終了確認)
    /// 「保存して終了」で保存ダイアログの完了を待っている
    quit_after_save: bool,
    /// 「保存して閉じる」で保存の完了を待っているバッファの tab_id
    close_after_save: Option<usize>,
    /// 巨大ファイルの保存中に終了しようとしたので、保存が終わったら終了の処理を始める
    quit_when_saved: bool,
    /// 巨大ファイルの保存中に閉じようとしたので、保存が終わったら閉じるバッファの tab_id
    close_when_saved: Option<usize>,
    /// 確認済みのため次の close_requested を止めない
    allow_close: bool,
    /// 起動時の Shift を OS から読めない環境で、この時刻まで修飾キーの Shift を見て記録を戻す
    shift_restore_until: Option<std::time::Instant>,

    // Claude Code / Codex への送信 (Alt+C → C / X)
    /// Alt+C を押して2打目を待っている
    send_prefix: bool,
    /// 送信中の処理（別スレッド）
    pending_send: Option<Receiver<SendResult>>,

    // キー割り当て（サクラ互換 / VZ 互換）
    /// サクラの F6「範囲選択開始」: 移動キーで選択を広げるモード
    select_mode: bool,
    /// Ins キーで切り替える上書きモード（false = 挿入）。保存しない
    overwrite_mode: bool,
    /// 改行で行頭のタブ・半角スペースを引き継ぐ（編集メニューで切替、既定オン）
    auto_indent: bool,
    /// 設定の auto_backup（保存し直すために持つ）
    auto_backup: bool,
    /// 異常終了に備えた自動バックアップ（無効なら None）
    backup: Option<backup::AutoBackup>,
    /// 行番号を表示する（編集メニュー / Alt+Shift+L で切替、既定オン。設定に保存）
    show_line_numbers: bool,
    /// プロジェクトタブの行番号（タブを作るときは非表示。保存しない）
    project_line_numbers: bool,
    /// 全角スペース・タブの印を表示する（編集メニューで切替、既定オン。設定に保存）
    show_whitespace: bool,
    /// フレームの最後にクリップボードへ書き出す文字列（ctx を持たない処理から使う）
    clipboard_out: Option<String>,

    release_watcher: Option<session::release::Watcher>,
    release_startup: Option<release::Startup>,
    /// 外部での変更を最後に調べた時刻
    last_disk_check: std::time::Instant,
    /// 復元後に確認する、外部の変更と衝突したファイル
    conflict_queue: Vec<PathBuf>,

    /// 長い行をウィンドウ幅で折り返して表示する（Alt+W）
    word_wrap: bool,
    syntax_highlight: bool,
    /// Markdown ビューの目次を表示する
    markdown_toc: bool,
    /// 印刷の設定（向き・文字サイズ・ページ番号・ヘッダー。確認ダイアログで変え、settings.ini に保存する）
    print_setup: PageSetup,
    /// このプロセスで最後に印刷したプリンター（次の印刷ダイアログで最初に選ぶ）
    print_printer: Option<String>,
    /// 印刷中の処理（別スレッド）
    pending_print: Option<Receiver<PrintResult>>,
    /// Markdown ビューの印刷で文字を割り付けるための egui のコンテキスト（フォント）
    egui_ctx: egui::Context,
    /// 直前の描画で求めた折り返し幅（セル数）。キー操作の表示行移動に使う
    wrap_cols: usize,

    /// 最後に確認したウィンドウの位置とサイズ（終了時に settings.ini へ保存する）
    window_geometry: Option<WindowGeometry>,
    /// 起動直後に合わせる前回の位置（合わせ終わるまで window_geometry を更新しない）
    pending_window_restore: Option<WindowGeometry>,
    /// OS のウィンドウ（仮想デスクトップの取得・移動に使う。扱えない環境では None）
    native_window: Option<NativeWindow>,
    /// 状態の復元で戻す仮想デスクトップ（ウィンドウの表示後に 1 回だけ試す）
    pending_desktop_restore: Option<DesktopState>,

    /// 組み込みターミナル（Alt+K で初めて開いたときに起動する）
    terminal: Option<vz_terminal::Terminal>,
    /// ターミナルのマウス選択（離した時点でクリップボードへコピー）
    term_selection: Option<terminal_view::TermSelection>,
    /// 復元したターミナルを起動するフォルダ（最初のフレームで起動する）
    pending_terminal_cwd: Option<PathBuf>,
    /// ターミナル・ブラウザから戻る画面（エディターかファイラー）
    return_mode: AppMode,
    /// 簡易ブラウザのタブ（空ならブラウザは閉じている。WebView は表示するときに作る）
    browsers: Vec<browser_view::BrowserTab>,
    /// プロジェクトタブの AI セッション表示（F4。Windows のみ）
    agents: agents_view::AgentsPanel,
    /// AI セッション表示で開く URL（settings.ini の agents_view_url）
    agents_view_url: String,
    /// AI セッション表示の高さ（settings.ini の agents_panel_height）
    agents_panel_height: f32,
    /// 選択中のブラウザのタブ
    active_browser: usize,
    /// WebView を置く領域（直前の描画で決めた、論理座標）
    browser_view_rect: Option<Rect>,
    /// URL 欄に入力中（ページの読み込みで書き換えない）
    browser_url_editing: bool,
    /// プロジェクトタブから Alt+E で戻るタブ（tab_id）
    project_return_tab: Option<usize>,
    /// プロジェクトタブで「保存して開く」の保存完了を待っているファイル
    project_open_after_save: Option<PathBuf>,
}

/// 起動時に戻す状態。
#[derive(Debug)]
pub enum StartupRestore {
    /// 戻さない
    None,
    /// リリースの指定 PID の記録。
    Release(Box<session::release::State>),
    /// 別の VZ から移動してきた編集タブ。
    TabTransfer(String),
    /// Shift を押して起動した: Alt+Shift+F4 の記録を 1 つ戻す
    Saved,
    /// Shift を OS から読めない環境: 起動直後のフレームで Shift を見て決める
    SavedIfShift,
}

impl VzEditorApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_files: Vec<OpenTarget>,
        settings: Settings,
        restore: StartupRestore,
    ) -> Self {
        configure_japanese_fonts(&cc.egui_ctx);
        Self::configure_visuals(&cc.egui_ctx);
        // Disable egui's built-in Ctrl++/-/0 UI zoom so VZ Editor controls font scaling directly
        // without double-scaling or breaking IME candidate window coordinates.
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
        });

        let status_message =
            String::from("^S保存  Shift+移動で選択  ^Tabバッファ切替  Escファイラー  F1ヘルプ");
        let mut initial_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        if let Some(first) = initial_files.first().map(|f| &f.path) {
            let dir = if first.is_dir() {
                Some(first.as_path())
            } else {
                first.parent()
            };
            if let Some(dir) = dir {
                if !dir.as_os_str().is_empty() && dir.exists() {
                    initial_dir = dir.to_path_buf();
                }
            }
        }
        let initial_buffer = TextBuffer::new();

        let font_size = settings.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        let bg_opacity = window_style::set_opacity_percent(settings.opacity);
        let text_opacity = window_style::set_text_opacity_percent(settings.text_opacity);

        let history_file = history::history_path();
        let mut app = Self {
            mode: AppMode::Editor,
            buffers: vec![BufferSlot::new(initial_buffer)],
            active_buf: 0,
            tab_transfer: tab_transfer::TabTransfer::default(),
            filer: FilerState::new(initial_dir),
            status_message,
            ime_preedit: String::new(),
            ime_active: false,
            last_window_title: String::new(),
            internal_clipboard: String::new(),
            font_size,
            line_height: calc_line_height(font_size),
            need_scroll_to_cursor: false,
            center_cursor_line: false,
            last_visible_lines: 24,
            last_filer_visible_rows: 20,
            open_menu: None,
            menu_selected_idx: 0,
            open_submenu: None,
            submenu_selected_idx: 0,
            show_help: false,
            help_scroll_key: None,
            show_about: false,
            about_click_armed: false,
            pending_dialog: None,
            html_export: None,
            save_target: None,
            inline_prompt: None,
            filer_modal: None,
            search: SearchState::default(),
            bg_opacity,
            text_opacity,
            always_on_top: settings.always_on_top,
            persist_settings: true,
            settings_save_at: None,
            history: history_file
                .as_deref()
                .map(History::load_from)
                .unwrap_or_default(),
            history_file,
            key_macro: macros::KeyMacro::load(vz_macro::store::macros_path()),
            history_paused: false,
            quit_after_save: false,
            quit_when_saved: false,
            close_when_saved: None,
            close_after_save: None,
            allow_close: false,
            shift_restore_until: matches!(&restore, StartupRestore::SavedIfShift)
                .then(|| std::time::Instant::now() + std::time::Duration::from_secs(1)),
            send_prefix: false,
            pending_send: None,
            select_mode: false,
            overwrite_mode: false,
            auto_indent: settings.auto_indent,
            auto_backup: settings.auto_backup,
            backup: None,
            show_line_numbers: settings.line_numbers,
            show_whitespace: settings.show_whitespace,
            project_line_numbers: false,
            clipboard_out: None,
            release_watcher: None,
            release_startup: None,
            last_disk_check: std::time::Instant::now(),
            conflict_queue: Vec::new(),
            word_wrap: settings.word_wrap,
            syntax_highlight: settings.syntax_highlight,
            markdown_toc: settings.markdown_toc,
            print_setup: PageSetup {
                orientation: if settings.print_landscape {
                    Orientation::Landscape
                } else {
                    Orientation::Portrait
                },
                font_pt: settings.print_font_size,
                page_numbers: settings.print_page_numbers,
                header: settings.print_header,
            }
            .clamped(),
            print_printer: None,
            pending_print: None,
            egui_ctx: cc.egui_ctx.clone(),
            wrap_cols: 80,
            window_geometry: settings.window,
            pending_window_restore: settings.window,
            native_window: None,
            pending_desktop_restore: None,
            terminal: None,
            term_selection: None,
            pending_terminal_cwd: None,
            return_mode: AppMode::Editor,
            browsers: Vec::new(),
            agents: agents_view::AgentsPanel::default(),
            agents_view_url: settings.agents_view_url.clone(),
            agents_panel_height: settings.agents_panel_height,
            active_browser: 0,
            browser_view_rect: None,
            browser_url_editing: false,
            project_return_tab: None,
            project_open_after_save: None,
        };
        let session_dir = session::session_dir();
        if let Some(dir) = &session_dir {
            app.start_tab_inbox(dir, &cc.egui_ctx);
            if app.auto_backup {
                app.backup = Some(backup::AutoBackup::new(dir.clone()));
            }
        }
        match restore {
            StartupRestore::TabTransfer(id) => app.restore_transferred_tab(&cc.egui_ctx, &id),
            StartupRestore::Release(state) => app.restore_release_state(state),
            StartupRestore::Saved => {
                if let Some(dir) = &session_dir {
                    session::backup::collect_crashed(dir);
                    app.restore_saved_state_from(&session::saved_dir(dir));
                }
            }
            StartupRestore::None => {
                if let Some(dir) = &session_dir {
                    let crashed = session::backup::collect_crashed(dir);
                    app.ask_saved_restore(&session::saved_dir(dir), crashed);
                }
            }
            StartupRestore::SavedIfShift => {}
        }
        if !initial_files.is_empty() {
            // 存在しないパスは新規ファイルとして開く（従来の `vz 新規.txt` と同じ）
            app.open_targets(initial_files);
        }
        if let Some(dir) = session_dir {
            let ctx = cc.egui_ctx.clone();
            app.release_watcher =
                session::release::Watcher::start(&dir, move || ctx.request_repaint()).ok();
        }
        app.sync_window_title(&cc.egui_ctx);
        app
    }

    fn configure_visuals(ctx: &egui::Context) {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = STATUS_BG;
        visuals.override_text_color = Some(BUTTON_TEXT);
        visuals.widgets.noninteractive.bg_fill = BG_NAVY;
        visuals.widgets.noninteractive.fg_stroke.color = TEXT_WHITE;
        for (widget, fill) in [
            (&mut visuals.widgets.inactive, BUTTON_BG),
            (&mut visuals.widgets.hovered, BUTTON_HOVER),
            (&mut visuals.widgets.active, BUTTON_PRESSED),
            (&mut visuals.widgets.open, BUTTON_PRESSED),
        ] {
            widget.weak_bg_fill = fill;
            widget.fg_stroke.color = BUTTON_TEXT;
        }
        visuals.widgets.active.bg_stroke = FOCUS_STROKE;
        visuals.selection.stroke.color = FOCUS_BORDER;
        // OS のテーマに切り替わっても、紺色の背景と白文字の組み合わせを維持する。
        ctx.set_theme(egui::Theme::Dark);
        ctx.set_visuals_of(egui::Theme::Dark, visuals);
    }

    fn cur_slot(&self) -> &BufferSlot {
        &self.buffers[self.active_buf]
    }

    fn cur_slot_mut(&mut self) -> &mut BufferSlot {
        &mut self.buffers[self.active_buf]
    }

    fn cur_buf(&self) -> &TextBuffer {
        &self.buffers[self.active_buf].buffer
    }

    fn cur_buf_mut(&mut self) -> &mut TextBuffer {
        &mut self.buffers[self.active_buf].buffer
    }

    fn has_any_dirty_buffer(&self) -> bool {
        self.buffers.iter().any(|s| s.buffer.dirty)
    }

    fn is_markdown_view(&self) -> bool {
        self.mode == AppMode::Editor && self.cur_slot().markdown.visible
    }
}

/// 画面中央に固定したダイアログ（折りたたみ・サイズ変更なし、枠線の色 `stroke`）。
fn modal_window(
    ctx: &egui::Context,
    title: impl Into<egui::WidgetText>,
    stroke: Color32,
) -> DialogWindow {
    DialogWindow(
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(dialog_frame(&ctx.style(), stroke)),
    )
}

/// 中身にダイアログ共通の見た目（`dialog_style`）を当てて表示するウィンドウ。
struct DialogWindow(egui::Window<'static>);

impl DialogWindow {
    fn show<R>(
        self,
        ctx: &egui::Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<egui::InnerResponse<Option<R>>> {
        let shown = self.0.show(ctx, |ui| {
            dialog_style(ui.style_mut());
            add_contents(ui)
        });
        if let Some(shown) = &shown {
            // 背後のクリックで `modal_backdrop` が手前に来ないようにする
            ctx.move_to_top(shown.response.layer_id);
        }
        shown
    }
}

/// ダイアログの下に敷く透明な面。背後の一覧・メニュー・タブへのクリックとホイールを止める。
fn modal_backdrop(ctx: &egui::Context) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("modal_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.allocate_response(screen.size(), Sense::click_and_drag());
        });
}

/// 確認ダイアログのボタン行（Enter / Y で実行、ESC / N で取消）。(実行, 取消) を返す。
fn yes_no_row(ui: &mut egui::Ui, yes_label: &str) -> (bool, bool) {
    let mut yes = false;
    let mut no = false;
    ui.horizontal(|ui| {
        if ui.add(primary_button(yes_label)).clicked()
            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
        {
            yes = true;
        }
        if ui.button("キャンセル (ESC / N)").clicked()
            || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N))
        {
            no = true;
        }
    });
    (yes, no)
}

/// 一覧を 6 件で打ち切ったときの「... 他 N件」。
fn more_items_label(ui: &mut egui::Ui, total: usize) {
    if total > 6 {
        ui.label(
            egui::RichText::new(format!("  ... 他 {}件", total - 6))
                .font(FontId::monospace(12.5))
                .color(TEXT_DIM_CYAN),
        );
    }
}

/// 正規化したパス（できなければそのまま）。
fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `p` が `raw`（正規化すると `canon`）と同じファイルか。
fn same_file(p: &Path, raw: &Path, canon: &Path) -> bool {
    p == raw || canonical_or_self(p) == canon
}

fn line_ending_label(ending: &str) -> &'static str {
    match ending {
        "\r\n" => "CRLF",
        "\r" => "CR",
        _ => "LF",
    }
}

/// ファイル名（無ければパス全体）。
fn file_name_or_path(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// 等幅フォントでの半角 1 文字の幅（10 文字分の幅から求める）。
fn cell_width(ui: &egui::Ui, font_id: &FontId) -> f32 {
    ui.fonts(|f| {
        (f.layout_no_wrap("M".repeat(10), font_id.clone(), TEXT_WHITE)
            .size()
            .x
            / 10.0)
            .max(1.0)
    })
}

/// Claude Code / Codex へ本文を送るときの送り方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SendOptions {
    /// 本文の前にファイルの場所（絶対パス:行）を付け、本文をコードブロックで囲む
    with_location: bool,
    /// 貼り付けだけで送信キーを押さない
    paste_only: bool,
}

/// Alt+C の2打目 → 送信先と送り方。C / X: Claude Code / Codex へ送信、V / B: 貼り付けのみ
/// （Shift 付きはどちらも場所付き）、P: GitHub Desktop の Push、N / M: Claude Code / Codex の新規セッション。
/// Ctrl 付きは取り消し。
fn send_target_for_key(key: Key, ctrl: bool, shift: bool) -> Option<(SendTarget, SendOptions)> {
    if ctrl {
        return None;
    }
    let text = |target, paste_only| {
        Some((
            target,
            SendOptions {
                with_location: shift,
                paste_only,
            },
        ))
    };
    let command = |target| Some((target, SendOptions::default()));
    match key {
        Key::C => text(SendTarget::ClaudeCode, false),
        Key::X => text(SendTarget::Codex, false),
        Key::V => text(SendTarget::ClaudeCode, true),
        Key::B => text(SendTarget::Codex, true),
        Key::P => command(SendTarget::GitHubDesktop),
        Key::N => command(SendTarget::ClaudeCodeNewSession),
        Key::M => command(SendTarget::CodexNewSession),
        _ => None,
    }
}

/// ウィンドウスタイル用ショートカットの判定。該当しなければ None。
fn window_style_key_action(
    key: Key,
    physical_key: Option<Key>,
    modifiers: egui::Modifiers,
) -> Option<MenuAction> {
    if !modifiers.alt {
        return None;
    }
    if modifiers.ctrl || modifiers.command {
        return (key == Key::F5 && !modifiers.shift).then_some(MenuAction::TabsToSpaces);
    }
    if modifiers.shift {
        if key == Key::ArrowUp || key == Key::ArrowDown {
            return Some(MenuAction::MoveLines(key == Key::ArrowDown));
        }
        if key == Key::N {
            return Some(MenuAction::RepeatSearch(true));
        }
        if key == Key::F4 {
            return Some(MenuAction::SaveStateAndQuit);
        }
        if key == Key::L {
            return Some(MenuAction::ToggleLineNumbers);
        }
        if key == Key::H {
            return Some(MenuAction::ToggleSyntaxHighlight);
        }
        if key == Key::R {
            return Some(MenuAction::TrimWhitespace(false));
        }
        if key == Key::G && cfg!(windows) {
            return Some(MenuAction::OpenTortoiseGitSync);
        }
        // 文字の不透明度: 物理キーで判定（無ければ論理キー）
        let phys = physical_key.unwrap_or(key);
        if phys == Key::Minus {
            return Some(MenuAction::TextOpacityDown);
        }
        if matches!(phys, Key::Plus | Key::Equals | Key::Semicolon) || key == Key::Plus {
            return Some(MenuAction::TextOpacityUp);
        }
        if phys == Key::Num0 {
            return Some(MenuAction::TextOpacityReset);
        }
        return None;
    }
    // 時刻: JIS 配列の「:」のキー（US 配列では同じ位置の「'」）
    if key == Key::Colon || physical_key.unwrap_or(key) == Key::Quote {
        return Some(MenuAction::InsertTime);
    }
    match key {
        Key::Semicolon => Some(MenuAction::InsertDate),
        Key::M => Some(MenuAction::RemoveDuplicateLines),
        Key::F3 => Some(MenuAction::FindClipboard),
        Key::Enter => Some(MenuAction::FileProperties),
        Key::T => Some(MenuAction::ToggleAlwaysOnTop),
        Key::W => Some(MenuAction::ToggleWordWrap),
        Key::S => Some(MenuAction::ToggleSplit),
        Key::O => Some(MenuAction::SwitchSplitPane),
        Key::ArrowUp => Some(MenuAction::OpacityUp),
        Key::ArrowDown => Some(MenuAction::OpacityDown),
        Key::Num0 => Some(MenuAction::OpacityReset),
        Key::K => Some(MenuAction::ToggleTerminal),
        Key::B => Some(MenuAction::ToggleBrowser),
        Key::F => Some(MenuAction::OpenSearch(SearchDialog::Find)),
        Key::R => Some(MenuAction::OpenSearch(SearchDialog::Replace)),
        Key::G => Some(MenuAction::OpenSearch(SearchDialog::Grep)),
        Key::J => Some(MenuAction::OpenSearch(SearchDialog::Jump)),
        Key::N => Some(MenuAction::RepeatSearch(false)),
        // Markdown 編集 / ビュー切替（Ctrl+P は印刷）
        Key::P => Some(MenuAction::ToggleMarkdownView),
        Key::E => Some(MenuAction::ToggleProjectMode),
        Key::A => Some(MenuAction::SortLines(false)),
        Key::D => Some(MenuAction::SortLines(true)),
        Key::L => Some(MenuAction::TrimWhitespace(true)),
        _ => None,
    }
}

/// 表示幅（セル数。幅の分からない文字は 1。曖昧幅の文字は画面のフォントに合わせる）。
fn display_cols(s: &str) -> usize {
    s.chars().map(vz_print::char_cells).sum()
}

fn truncate_path_left(s: &str, max_cols: usize) -> Cow<'_, str> {
    if display_cols(s) <= max_cols {
        return Cow::Borrowed(s);
    }
    let budget = max_cols.saturating_sub(3);
    let mut start = s.len();
    let mut acc = 0usize;
    for (i, c) in s.char_indices().rev() {
        let cw = vz_print::char_cells(c);
        if acc + cw > budget {
            break;
        }
        acc += cw;
        start = i;
    }
    Cow::Owned(format!("...{}", &s[start..]))
}

fn truncate_display_right(s: &str, max_cols: usize) -> Cow<'_, str> {
    if display_cols(s) <= max_cols {
        return Cow::Borrowed(s);
    }
    let budget = max_cols.saturating_sub(2);
    let mut out = String::new();
    let mut acc = 0usize;
    for c in s.chars() {
        let cw = vz_print::char_cells(c);
        if acc + cw > budget {
            break;
        }
        acc += cw;
        out.push(c);
    }
    out.push('…');
    Cow::Owned(out)
}

impl eframe::App for VzEditorApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // 背面透過: ウィンドウ自体は透明にし、背景色のアルファで濃さを決める
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        crate::fonts::apply_ambiguous_widths(ctx);
        window_style::set_opacity_percent(self.bg_opacity);
        window_style::set_text_opacity_percent(self.text_opacity);
        if self.native_window.is_none() {
            self.native_window = NativeWindow::from_handle(frame);
        }
        self.restore_window_position(ctx);
        self.restore_desktop(ctx);
        self.track_window_geometry(ctx);
        self.flush_settings_save(ctx);
        self.poll_shift_restore(ctx);
        self.handle_close_request(ctx);
        self.handle_save_state_key(ctx);
        self.poll_release_request(ctx);

        self.close_if_workspace_emptied(ctx);
        self.poll_tab_transfers(ctx);
        self.check_external_changes(ctx);
        self.check_filer_changes(ctx);
        self.handle_dropped_files(ctx);
        self.poll_dialog();
        self.poll_send(ctx);
        self.poll_print(ctx);
        self.continue_after_huge_save(ctx);
        self.continue_save_and_quit(ctx);
        self.continue_save_and_close();
        self.continue_project_open();
        self.start_pending_terminal(ctx);
        self.poll_terminal();
        if self
            .terminal
            .as_ref()
            .is_some_and(vz_terminal::Terminal::has_backlog)
        {
            // 大量の出力は数フレームに分けて処理する。読み取りスレッドが待っている間も続ける
            ctx.request_repaint();
        }
        // 実行中のマクロを進める（ESC で停止）。実行中はキー入力を受け付けない
        self.poll_running_macro(ctx);
        self.handle_events(ctx);
        self.poll_huge_buffers(ctx);
        self.poll_backup(ctx);
        if let Some(slot) = self.buffers.get(self.active_buf) {
            self.search.poll_multiline_highlight(ctx, slot);
            if self.mode == AppMode::Editor && !slot.markdown.visible {
                self.search.poll_match_count(ctx, slot);
            }
        }

        self.render_menu_bar(ctx);
        self.render_status_bar(ctx);
        self.render_buffer_strip(ctx, Some(frame));
        self.render_fkey_bar(ctx);

        match self.mode {
            AppMode::Editor => {
                self.render_project_panel(ctx);
                self.render_agents_panel(ctx);
                if self.is_markdown_view() {
                    self.render_markdown_canvas(ctx);
                } else {
                    self.render_editor_canvas(ctx);
                }
            }
            AppMode::Filer => self.render_filer_canvas(ctx),
            AppMode::Terminal => self.render_terminal_canvas(ctx),
            AppMode::Browser => self.render_browser_canvas(ctx),
        }

        self.render_help_overlay(ctx);
        self.render_about_dialog(ctx);
        self.render_filer_modal(ctx);
        self.render_inline_path_prompt(ctx);
        self.render_search_dialog(ctx);
        self.render_macro_dialog(ctx);
        self.render_drop_overlay(ctx);
        // WebView は egui の上に重なるので、描画の後で位置と表示を合わせる
        self.sync_browser(ctx, frame);
        self.sync_agents_panel(ctx, frame);
        // Alt+C の2打目は送信先の選択なので、IME を切って文字として入力させない
        if self.send_prefix {
            ctx.output_mut(|o| o.ime = None);
        }

        // ctx を持たない処理（F キー・メニュー）からのコピーを書き出す
        if let Some(text) = self.clipboard_out.take() {
            ctx.copy_text(text);
        }

        // Keep OS window title bar synchronized with current file, dirty state, or filer directory
        self.sync_window_title(ctx);
        self.finish_release_startup(ctx);
        self.close_if_workspace_emptied(ctx);

        if self.pending_dialog.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// 終了時にウィンドウの位置とサイズを settings.ini へ保存する。
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
        self.close_backup();
    }
}

/// ウィンドウの情報から保存する位置とサイズを求める。最小化・全画面・情報なしは None（前の値を残す）。
/// 最大化中は元に戻したときのサイズを残し、位置は最大化したモニター上に置く。
fn next_window_geometry(
    prev: Option<WindowGeometry>,
    info: &egui::ViewportInfo,
    zoom: f32,
) -> Option<WindowGeometry> {
    if info.minimized == Some(true) || info.fullscreen == Some(true) {
        return None;
    }
    let (outer, inner, native_ppp) = (
        info.outer_rect?,
        info.inner_rect?,
        info.native_pixels_per_point?,
    );
    let ppp = native_ppp * zoom;
    if ppp.is_nan() || ppp <= 0.0 {
        return None;
    }
    let px = |v: f32| (v * ppp).round() as i32;
    if info.maximized != Some(true) {
        return Some(WindowGeometry {
            x: px(outer.min.x),
            y: px(outer.min.y),
            width: inner.width(),
            height: inner.height(),
            scale: ppp,
            maximized: false,
        });
    }
    // 最大化中: 元のサイズを残す。元の位置が最大化したモニター上ならそのまま、違えば中央へ
    let (width, height) = prev.map_or((inner.width(), inner.height()), |p| (p.width, p.height));
    let max_rect_px = egui::Rect::from_min_max(
        egui::pos2(outer.min.x * ppp, outer.min.y * ppp),
        egui::pos2(outer.max.x * ppp, outer.max.y * ppp),
    );
    let (x, y) = match prev {
        Some(p) if max_rect_px.contains(egui::pos2(p.x as f32, p.y as f32)) => (p.x, p.y),
        _ => {
            let c = outer.center();
            (px(c.x - width / 2.0), px(c.y - height / 2.0))
        }
    };
    Some(WindowGeometry {
        x,
        y,
        width,
        height,
        scale: ppp,
        maximized: true,
    })
}

/// 保存していた位置でタイトルバー（上端 32 論理ピクセル）がモニターの作業領域に見えるか。
fn window_title_bar_visible(g: &WindowGeometry) -> bool {
    monitor::title_bar_visible([
        g.x,
        g.y,
        g.x + (g.width * g.scale).round() as i32,
        g.y + (32.0 * g.scale).round() as i32,
    ])
}
