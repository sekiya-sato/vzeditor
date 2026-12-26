//! Linux の対話端末で動くエディター。
mod editor;
mod screen;

use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::style::ResetColor;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use signal_hook::{consts::signal, flag};
use vz_core::launch::{open_targets, OpenTarget};

use editor::Editor;

pub(super) fn paths(args: &[OsString]) -> Option<Vec<OpenTarget>> {
    let (enabled, paths) = split_args(args);
    enabled.then_some(paths)
}

/// 引数を `--tm` / `--terminal` の有無とファイル名に分ける（`--` より後はすべてファイル名）。
fn split_args(args: &[OsString]) -> (bool, Vec<OpenTarget>) {
    let mut enabled = false;
    let mut options = true;
    let files = args.iter().filter(|arg| {
        options &= *arg != "--";
        let terminal = options && (*arg == "--tm" || *arg == "--terminal");
        enabled |= terminal;
        !terminal
    });
    let files = open_targets(files.cloned());
    (enabled, files)
}

/// GUI を開けないときに端末モードで開くファイル。リリースの復元とタブの切り離しは GUI 専用なので None。
pub(super) fn fallback_paths(args: &[OsString]) -> Option<Vec<OpenTarget>> {
    let gui_only = args
        .first()
        .and_then(|arg| arg.to_str())
        .is_some_and(|arg| arg.starts_with("--release-") || arg == "--tab-transfer");
    (!gui_only).then(|| split_args(args).1)
}

/// X11 / Wayland の表示先がどちらも無い（空も無いとみなす）。
fn no_display(display: Option<OsString>, wayland: Option<OsString>) -> bool {
    [display, wayland]
        .into_iter()
        .all(|v| v.is_none_or(|v| v.is_empty()))
}

/// 標準入力と標準出力が対話端末か。
pub(super) fn has_tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// 表示先が無く対話端末から起動したら、GUI を試さずに端末モードで開くファイル。
pub(super) fn auto_paths(args: &[OsString]) -> Option<Vec<OpenTarget>> {
    let headless = no_display(
        std::env::var_os("DISPLAY"),
        std::env::var_os("WAYLAND_DISPLAY"),
    );
    if !headless || !has_tty() {
        return None;
    }
    fallback_paths(args)
}

#[derive(Default)]
struct Terminal {
    enhanced_keys: bool,
}

impl Terminal {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut terminal = Self::default();
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            Hide
        )?;
        if terminal::supports_keyboard_enhancement().unwrap_or(false) {
            terminal.enhanced_keys = true;
            execute!(
                io::stdout(),
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
        }
        Ok(terminal)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.enhanced_keys {
            let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            io::stdout(),
            ResetColor,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let _ = terminal::disable_raw_mode();
    }
}

/// マクロの再生中: 届いている入力に ESC があれば true（ほかの入力は捨てる）。
fn escape_pressed() -> bool {
    let mut escape = false;
    while event::poll(Duration::ZERO).unwrap_or(false) {
        if let Ok(Event::Key(key)) = event::read() {
            escape |= key.code == KeyCode::Esc && key.kind != KeyEventKind::Release;
        }
    }
    escape
}

pub(super) fn run(files: Vec<OpenTarget>) -> io::Result<()> {
    if !has_tty() {
        return Err(io::Error::other("標準入力と標準出力に対話端末が必要です"));
    }

    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal::SIGHUP, signal::SIGINT, signal::SIGTERM] {
        flag::register(sig, Arc::clone(&stop))?;
    }
    let _terminal = Terminal::enter()?;
    let mut editor = Editor::new(files);
    editor.use_macro_file(vz_macro::store::macros_path(), escape_pressed);
    let mut redraw = true;
    while !stop.load(Ordering::Relaxed) {
        redraw |= editor.buffer_mut().poll();
        if redraw {
            editor.page_lines = screen::draw(&mut editor)?;
            redraw = false;
        }
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if editor.key(key, &stop) {
                    return Ok(());
                }
                redraw = true;
            }
            Event::Paste(text) => {
                editor.paste(&text);
                redraw = true;
            }
            Event::Resize(_, _) => redraw = true,
            _ => {}
        }
        if let Some(error) = editor.buffer_mut().take_error() {
            editor.message = error;
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Interrupted,
        "終了シグナルを受信しました",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<OpenTarget> {
        open_targets(["--"].iter().chain(paths).map(OsString::from))
    }

    #[test]
    fn fallback_paths_skip_gui_only_startups() {
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            fallback_paths(&args(&["a", "--", "--tm"])),
            Some(files(&["a", "--tm"]))
        );
        assert_eq!(fallback_paths(&args(&[])), Some(Vec::new()));
        assert_eq!(fallback_paths(&args(&["--tab-transfer", "1"])), None);
        assert_eq!(fallback_paths(&args(&["--release-restore", "id"])), None);
    }

    #[test]
    fn no_display_needs_both_unset_or_empty() {
        let v = |s: &str| Some(OsString::from(s));
        assert!(no_display(None, None));
        assert!(no_display(v(""), None));
        assert!(!no_display(v(":0"), None));
        assert!(!no_display(None, v("wayland-0")));
    }

    #[test]
    fn terminal_option_can_follow_paths_and_stops_at_separator() {
        for flag in ["--tm", "--terminal"] {
            let args = ["a", flag, "--", "--tm", "--terminal", "b"].map(OsString::from);
            assert_eq!(paths(&args), Some(files(&["a", "--tm", "--terminal", "b"])));
            assert_eq!(paths(&args[2..]), None);
            assert_eq!(paths(&args[1..2]), Some(Vec::new()));
        }
    }
}
