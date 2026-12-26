// リリースビルドの Windows ではコンソールウィンドウを出さない
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod diagnostics;
mod icon;
mod release;
#[cfg(target_os = "linux")]
mod terminal_mode;

use eframe::egui;
use std::sync::Arc;
use vz_config::settings::Settings;
use vz_core::launch::{open_targets, OpenTarget};
use vz_ui::{StartupRestore, VzEditorApp};

fn main() -> eframe::Result<()> {
    vz_ui::set_build_at(env!("VZ_BUILD_AT"));
    let mut args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if diagnostics::has_version_flag(&args) {
        diagnostics::print_version();
        return Ok(());
    }
    if diagnostics::take_log_flag(&mut args) {
        if let Err(err) = diagnostics::start() {
            eprintln!("{} を開けません: {err}", diagnostics::LOG_FILE);
        }
    }
    // Linux: --tm 指定か、表示先（X11 / Wayland）が無い対話端末からの起動は端末モード
    #[cfg(target_os = "linux")]
    if let Some(paths) = terminal_mode::paths(&args).or_else(|| {
        let paths = terminal_mode::auto_paths(&args)?;
        eprintln!("GUI の表示先が無いため端末モードで起動します");
        Some(paths)
    }) {
        run_terminal(paths);
        return Ok(());
    }
    // GUI の起動に失敗したときに端末モードで開くファイル
    #[cfg(target_os = "linux")]
    let gui_fallback = terminal_mode::fallback_paths(&args);
    let release_state = match release::run(&args) {
        Ok(release::Startup::Normal) => None,
        Ok(release::Startup::Handled) => return Ok(()),
        Ok(release::Startup::Restore(state)) => Some(state),
        Err(e) => {
            eprintln!("リリース処理: {e}");
            std::process::exit(1);
        }
    };
    // 複数ファイル・フォルダを引数で受け取る（エクスプローラーで exe へ複数ドロップした場合も同じ）
    let tab_transfer = match args.as_slice() {
        [flag, id] if flag == "--tab-transfer" => Some(id.to_string_lossy().into_owned()),
        _ => None,
    };
    let (restore, initial_files) = if let Some(state) = release_state {
        (StartupRestore::Release(state), Vec::new())
    } else if let Some(id) = tab_transfer {
        (StartupRestore::TabTransfer(id), Vec::new())
    } else {
        regular_startup(args)
    };
    let mut settings = Settings::load();
    if matches!(&restore, StartupRestore::TabTransfer(_)) {
        // 切り離した窓を元の窓と同じ保存位置に重ねず、OS に配置を任せる。
        settings.window = None;
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("vzeditor")
        .with_title("VZ Editor")
        .with_icon(Arc::new(icon::build_app_icon()))
        .with_inner_size([1024.0, 680.0])
        .with_min_inner_size([640.0, 400.0])
        // 背面透過を実行中に切り替えられるよう、常に透過可能なウィンドウとして作成する
        .with_transparent(true)
        // ファイルのドラッグ＆ドロップを受け付ける（Windows / macOS / Linux X11）
        .with_drag_and_drop(true);
    // 前回の位置とサイズ。作成時の位置は主モニターの拡大率で換算されるため、
    // 拡大率の違うモニターでは起動直後に app 側（restore_window_position）で合わせ直す
    if let Some(w) = settings.window {
        viewport = viewport
            .with_inner_size([w.width.max(640.0), w.height.max(400.0)])
            .with_position([w.x as f32 / w.scale, w.y as f32 / w.scale]);
    }
    if settings.always_on_top {
        viewport = viewport.with_always_on_top();
    }

    let native_options = eframe::NativeOptions {
        viewport,
        event_loop_builder: event_loop_builder(),
        ..Default::default()
    };

    let result = eframe::run_native(
        "VZ Editor",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(VzEditorApp::new(
                cc,
                initial_files,
                settings,
                restore,
            )))
        }),
    );
    #[cfg(target_os = "linux")]
    if let (Err(err), Some(paths)) = (&result, gui_fallback) {
        if terminal_mode::has_tty() {
            eprintln!("GUI を開けないため端末モードで起動します: {err}");
            run_terminal(paths);
            return Ok(());
        }
    }
    result
}

/// 端末モードで編集し、失敗したら終了コード 1 で終わる。
#[cfg(target_os = "linux")]
fn run_terminal(files: Vec<OpenTarget>) {
    if let Err(err) = terminal_mode::run(files) {
        eprintln!("端末モード: {err}");
        std::process::exit(1);
    }
}

/// Windows: IME が処理したキーを操作キーとして受け取らないよう、メッセージを先に振り分ける。
#[cfg(windows)]
fn event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    Some(Box::new(|builder| {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        builder.with_msg_hook(vz_platform::keyboard::filter_ime_processed_key);
    }))
}

#[cfg(not(windows))]
fn event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    None
}

fn regular_startup(args: Vec<std::ffi::OsString>) -> (StartupRestore, Vec<OpenTarget>) {
    // Shift を押して起動したら、Alt+Shift+F4 で記録した状態を戻す。
    let restore = match vz_platform::keyboard::shift_held() {
        Some(true) => StartupRestore::Saved,
        Some(false) => StartupRestore::None,
        None => StartupRestore::SavedIfShift,
    };
    (restore, open_targets(args))
}
