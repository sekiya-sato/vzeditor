//! Linux の対話端末で動くエディター。
mod editor;
mod screen;

use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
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

use editor::Editor;

pub(super) fn paths(args: &[OsString]) -> Option<Vec<PathBuf>> {
    let mut enabled = false;
    let mut options = true;
    let mut paths = Vec::new();
    for arg in args {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "--tm" || arg == "--terminal") {
            enabled = true;
        } else {
            paths.push(PathBuf::from(arg));
        }
    }
    enabled.then_some(paths)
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

pub(super) fn run(paths: Vec<PathBuf>) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("標準入力と標準出力に対話端末が必要です"));
    }

    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal::SIGHUP, signal::SIGINT, signal::SIGTERM] {
        flag::register(sig, Arc::clone(&stop))?;
    }
    let _terminal = Terminal::enter()?;
    let mut editor = Editor::new(paths);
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

    #[test]
    fn terminal_option_can_follow_paths_and_stops_at_separator() {
        for flag in ["--tm", "--terminal"] {
            let args = ["a", flag, "--", "--tm", "--terminal", "b"].map(OsString::from);
            assert_eq!(
                paths(&args),
                Some(["a", "--tm", "--terminal", "b"].map(PathBuf::from).to_vec())
            );
            assert_eq!(paths(&args[2..]), None);
            assert_eq!(paths(&args[1..2]), Some(Vec::new()));
        }
    }
}
