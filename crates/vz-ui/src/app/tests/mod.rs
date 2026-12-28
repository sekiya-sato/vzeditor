//! vz-ui のアプリのテスト。共通の補助関数をここに置き、機能ごとにファイルを分ける。

use super::wrap::wrap_breaks;
use super::*;

mod agents_panel;
mod editing_keys;
mod filer_keys;
mod files_history;
#[path = "../../../benches/support/highlight_interaction.rs"]
mod highlight_interaction;
#[path = "../../../benches/support/markdown_interaction.rs"]
mod markdown_interaction;
mod printing;
mod project_mode;
mod script_macros;
#[path = "../../../benches/support/search_interaction.rs"]
mod search_interaction;
mod send_app;
mod session_restore;
mod terminal_browser;
mod window_menu;
#[path = "../../../benches/support/wrap_interaction.rs"]
mod wrap_interaction;
mod wrap_layout;

impl VzEditorApp {
    fn restore_test_session(&mut self, dir: &Path) {
        let (entries, window) = session::read_session(dir).unwrap();
        self.restore_entries(&entries);
        // 本文は、復元を終えてから記録ごと消す（`finish_saved_state`）
        for temp in entries.iter().filter_map(|e| e.temp.as_ref()) {
            fs::remove_file(temp).unwrap();
        }
        self.apply_session_window(window);
        fs::remove_file(dir.join("session.ini")).unwrap();
    }
}

pub(super) fn make_test_app() -> VzEditorApp {
    let mut buf = TextBuffer::new();
    buf.file_path = Some(PathBuf::from("notes.md"));
    buf.insert_text("# Title\n\n**Bold** and `code`\n");
    VzEditorApp {
        mode: AppMode::Editor,
        buffers: vec![BufferSlot::new(buf)],
        active_buf: 0,
        tab_transfer: tab_transfer::TabTransfer::default(),
        filer: FilerState::new(std::env::temp_dir()),
        status_message: String::new(),
        ime_preedit: String::new(),
        ime_active: false,
        last_window_title: String::new(),
        internal_clipboard: String::new(),
        font_size: DEFAULT_FONT_SIZE,
        line_height: calc_line_height(DEFAULT_FONT_SIZE),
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
        bg_opacity: 100,
        text_opacity: 100,
        always_on_top: false,
        persist_settings: false,
        settings_save_at: None,
        history: History::default(),
        history_file: None,
        key_macro: macros::KeyMacro::default(),
        history_paused: false,
        quit_after_save: false,
        quit_when_saved: false,
        close_when_saved: None,
        close_after_save: None,
        allow_close: false,
        shift_restore_until: None,
        send_prefix: false,
        pending_send: None,
        select_mode: false,
        overwrite_mode: false,
        auto_indent: true,
        auto_backup: true,
        backup: None,
        show_line_numbers: true,
        show_whitespace: true,
        project_line_numbers: false,
        clipboard_out: None,
        release_watcher: None,
        release_startup: None,
        last_disk_check: std::time::Instant::now(),
        conflict_queue: Vec::new(),
        word_wrap: false,
        syntax_highlight: true,
        markdown_toc: false,
        print_setup: PageSetup::default(),
        print_printer: None,
        pending_print: None,
        egui_ctx: {
            let ctx = egui::Context::default();
            let _ = ctx.run(egui::RawInput::default(), |_| {});
            ctx
        },
        wrap_cols: 80,
        window_geometry: None,
        pending_window_restore: None,
        native_window: None,
        pending_desktop_restore: None,
        terminal: None,
        term_selection: None,
        pending_terminal_cwd: None,
        return_mode: AppMode::Editor,
        browsers: Vec::new(),
        agents: super::agents_view::AgentsPanel::default(),
        agents_view_url: vz_config::settings::DEFAULT_AGENTS_VIEW_URL.to_string(),
        agents_panel_height: 300.0,
        active_browser: 0,
        browser_view_rect: None,
        browser_url_editing: false,
        project_return_tab: None,
        project_open_after_save: None,
    }
}

/// `temp_dir()` 下のプロセス ID 付きフォルダを、前回の残りを消して作り直す。
fn fresh_test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn key_event(key: Key, alt: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            alt,
            ..Default::default()
        },
    }
}

fn mods(ctrl: bool, shift: bool) -> egui::Modifiers {
    egui::Modifiers {
        ctrl,
        command: ctrl,
        shift,
        ..Default::default()
    }
}

fn key_with(key: Key, m: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: m,
    }
}

/// エディター画面の入力処理にイベントを流す（RawInput の modifiers も設定する）。
fn run_editor(ctx: &egui::Context, app: &mut VzEditorApp, m: egui::Modifiers, events: Vec<Event>) {
    let input = egui::RawInput {
        events,
        modifiers: m,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_editor_events(ctx));
}

/// 実行中のマクロを終わるまで進める。
fn wait_macro(app: &mut VzEditorApp) {
    while app.poll_macro(std::time::Duration::from_millis(50)) {}
}

fn make_sakura_app(text: &str) -> VzEditorApp {
    let mut app = make_test_app();
    let mut buf = TextBuffer::new();
    buf.insert_text(text);
    buf.set_cursor(0, 0);
    app.buffers = vec![BufferSlot::new(buf)];
    app
}

/// キーと、それに続く文字入力を 1 フレームで流す。
fn type_editor(app: &mut VzEditorApp, text: &str) {
    let ctx = egui::Context::default();
    let none = mods(false, false);
    run_editor(&ctx, app, none, vec![Event::Text(text.to_owned())]);
}

fn press(app: &mut VzEditorApp, key: Key, m: egui::Modifiers) {
    let ctx = egui::Context::default();
    run_editor(&ctx, app, m, vec![key_with(key, m)]);
}

/// ターミナル表示中の 1 フレーム（キー処理とバッファ帯・ターミナルの描画）。
fn run_terminal_frame(
    ctx: &egui::Context,
    app: &mut VzEditorApp,
    m: egui::Modifiers,
    events: Vec<Event>,
) {
    let input = egui::RawInput {
        events,
        modifiers: m,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        app.handle_events(ctx);
        app.render_buffer_strip(ctx, None);
        app.render_terminal_canvas(ctx);
    });
}

fn term_key_event(key: Key, m: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: m,
    }
}
