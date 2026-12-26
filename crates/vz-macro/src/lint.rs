//! マクロのチェック（編集画面の「チェック」）。
//!
//! 1. 構文: Rhai として読めるか。
//! 2. 書き方: 無いコマンド・ID、読めないキー、画面やダイアログが切り替わるキー（実行が中断する）、
//!    `break` の無い `loop` / `while true`。
//! 3. 動作: 文書の写しで試しに実行する（本物の文書・画面は変えない）。エラー・無限ループ・
//!    時間がかかりすぎるものを警告する。

use crate::api::{self, int_arg, str_arg, MacroHost, Value};
use crate::record;
use crate::runner::{Limits, MacroRun};
use std::time::{Duration, Instant};
use vz_core::buffer::TextBuffer;

/// 指摘の重さ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// 実行すると止まる・動かない
    Error,
    /// 不具合を起こしそう
    Warning,
    /// 参考
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    /// 1 から。分からなければ None
    pub line: Option<usize>,
    pub message: String,
}

impl Finding {
    fn new(level: Level, line: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            level,
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mark = match self.level {
            Level::Error => "エラー",
            Level::Warning => "警告",
            Level::Info => "情報",
        };
        match self.line {
            Some(line) => write!(f, "{mark} {line} 行: {}", self.message),
            None => write!(f, "{mark}: {}", self.message),
        }
    }
}

/// 試しの実行の上限（本番より小さくし、すぐ結果を返す）。
const TRIAL_LIMITS: Limits = Limits {
    max_operations: 20_000_000,
    max_calls: 200_000,
};
const TRIAL_TIME: Duration = Duration::from_secs(2);

/// 実行すると画面・ダイアログが切り替わるキー（マクロはそこで中断する）。
const SCREEN_KEYS: &[&str] = &[
    "Escape",
    "F1",
    "F12",
    "Ctrl+Shift+F1",
    "Ctrl+N",
    "Ctrl+O",
    "Ctrl+S",
    "Ctrl+Shift+S",
    "Ctrl+W",
    "Shift+F4",
    "Ctrl+P",
    "Ctrl+F",
    "Ctrl+R",
    "Ctrl+G",
    "Ctrl+J",
    "Ctrl+L",
    "Ctrl+Shift+M",
    "Ctrl+Shift+L",
    "Ctrl+Tab",
    "Ctrl+Shift+Tab",
    "F2",
];

/// マクロをチェックする。`lines` と `cursor`（行, 文字）は試しの実行に使う文書の写し。
/// 指摘は重い順・行の順。
pub fn check_script(script: &str, lines: Vec<String>, cursor: (usize, usize)) -> Vec<Finding> {
    let mut findings = Vec::new();
    if let Err(e) = crate::check(script) {
        findings.push(Finding::new(Level::Error, e.line, e.message));
        return findings;
    }
    scan(script, &mut findings);
    if findings.iter().all(|f| f.level != Level::Error) {
        trial_run(script, lines, cursor, &mut findings);
    }
    // 重い順、同じ重さは行の順（行の分からないものは後ろ）
    findings.sort_by_key(|f| (f.level, f.line.is_none(), f.line));
    findings
}

/// 文字列リテラル・コメントの外にある、`editor.名前(` と `vz.execute("ID"` と `key("…")` を調べる。
fn scan(script: &str, findings: &mut Vec<Finding>) {
    let has_break = script.contains("break") || script.contains("return");
    for (i, raw) in script.lines().enumerate() {
        let line = Some(i + 1);
        let code = strip_comment(raw);
        let trimmed = code.trim_start();
        if !has_break
            && (trimmed.starts_with("loop") && trimmed[4..].trim_start().starts_with('{')
                || trimmed.starts_with("while true"))
        {
            findings.push(Finding::new(
                Level::Warning,
                line,
                "break の無い繰り返しです（ESC か上限で止めるまで終わりません）",
            ));
        }
        let mut from = 0;
        while let Some(at) = code[from..].find("editor.") {
            let start = from + at;
            from = start + "editor.".len();
            if inside_string(code, start) {
                continue;
            }
            let rest = &code[from..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if name.is_empty() {
                continue;
            }
            if !api::COMMANDS.iter().any(|c| c.method == name) {
                findings.push(Finding::new(
                    Level::Error,
                    line,
                    format!("editor.{name} というコマンドはありません（F1 のヘルプを参照）"),
                ));
            } else if name == "key" {
                check_key_literal(&rest[name.len()..], line, findings);
            }
        }
        let mut from = 0;
        while let Some(at) = code[from..].find("vz.execute(") {
            let start = from + at;
            from = start + "vz.execute(".len();
            if inside_string(code, start) {
                continue;
            }
            if let Some(id) = string_literal(&code[from..]) {
                if api::command(&id).is_none() {
                    findings.push(Finding::new(
                        Level::Error,
                        line,
                        format!("コマンド {id} はありません"),
                    ));
                }
            }
        }
    }
}

/// `editor.key(` の後ろの文字列を調べる。
fn check_key_literal(after: &str, line: Option<usize>, findings: &mut Vec<Finding>) {
    let Some(args) = after.trim_start().strip_prefix('(') else {
        return;
    };
    let Some(key) = string_literal(args) else {
        return;
    };
    let Some(chord) = record::parse_key(&key) else {
        findings.push(Finding::new(
            Level::Error,
            line,
            format!("キー \"{key}\" を読めません（例: \"Ctrl+Shift+F5\"）"),
        ));
        return;
    };
    let normal = record::normalize_key(&key);
    if SCREEN_KEYS.contains(&normal.as_str()) || chord.alt {
        findings.push(Finding::new(
            Level::Warning,
            line,
            format!("キー {normal} は画面・ダイアログ・ウィンドウを切り替えるため、マクロはそこで中断します"),
        ));
    } else if let Some(spec) = api::command_for_key(&normal) {
        findings.push(Finding::new(
            Level::Info,
            line,
            format!(
                "editor.key(\"{key}\") は editor.{}() と書けます",
                spec.method
            ),
        ));
    }
}

/// 行の `//` 以降を除く（文字列の中の `//` は残す）。
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '/' if !in_string && line[i + 1..].starts_with('/') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// `code` の `at` バイト目が文字列リテラルの中か。
fn inside_string(code: &str, at: usize) -> bool {
    let mut in_string = false;
    let mut escaped = false;
    for c in code[..at].chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            _ => {}
        }
    }
    in_string
}

/// 先頭の `"…"` を取り出す（エスケープは `\"` と `\\` だけ戻す）。文字列でなければ None。
fn string_literal(text: &str) -> Option<String> {
    let mut chars = text.trim_start().strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// 文書の写しで試しに実行する。
fn trial_run(
    script: &str,
    lines: Vec<String>,
    cursor: (usize, usize),
    findings: &mut Vec<Finding>,
) {
    let mut buf = TextBuffer::from_lines(if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    });
    buf.set_cursor(cursor.0, cursor.1);
    let mut host = TrialHost {
        buf,
        clipboard: String::new(),
        select: false,
        calls: 0,
        unknown_keys: Vec::new(),
    };
    let started = Instant::now();
    let mut run = MacroRun::start(script.to_owned(), TRIAL_LIMITS);
    let mut timed_out = false;
    let result = loop {
        if !timed_out && started.elapsed() >= TRIAL_TIME {
            timed_out = true;
            run.stop();
        }
        if let Some(result) = run.poll(&mut host, Duration::from_millis(20)) {
            break result;
        }
    };
    match result {
        Ok(()) => {
            if host.calls == 0 {
                findings.push(Finding::new(
                    Level::Warning,
                    None,
                    "エディターのコマンドを 1 つも呼んでいません",
                ));
            }
            let changed = host.buf.revision != 0;
            findings.push(Finding::new(
                Level::Info,
                None,
                format!(
                    "今の文書の写しで試しに実行しました（コマンド {} 回、{}）",
                    host.calls,
                    if changed {
                        "文書を変更"
                    } else {
                        "文書は変わらない"
                    }
                ),
            ));
        }
        Err(_) if timed_out => findings.push(Finding::new(
            Level::Warning,
            None,
            format!(
                "試しの実行が {} 秒で終わりません（無限ループの可能性）",
                TRIAL_TIME.as_secs()
            ),
        )),
        Err(e) if e.message.contains("無限ループ") => {
            findings.push(Finding::new(Level::Warning, e.line, e.message));
        }
        Err(e) => findings.push(Finding::new(
            Level::Error,
            e.line,
            format!("試しの実行でエラー: {}", e.message),
        )),
    }
    for key in host.unknown_keys {
        findings.push(Finding::new(
            Level::Info,
            None,
            format!("キー {key} の動きは試しの実行では再現していません"),
        ));
    }
}

/// 試しの実行の本体（文書の写しだけを変える）。
struct TrialHost {
    buf: TextBuffer,
    clipboard: String,
    select: bool,
    calls: u64,
    unknown_keys: Vec<String>,
}

impl TrialHost {
    /// キーの動きをまねる（よく使う移動・編集・クリップボードだけ）。
    fn key(&mut self, key: &str) -> Result<(), String> {
        let chord = record::parse_key(key).ok_or_else(|| format!("キー {key} を読めません"))?;
        let name = record::normalize_key(key);
        let base = name.rsplit('+').next().unwrap_or_default();
        let is_move = matches!(
            base,
            "Up" | "Down" | "Left" | "Right" | "Home" | "End" | "PageUp" | "PageDown"
        );
        let buf = &mut self.buf;
        if is_move {
            if chord.shift || self.select {
                buf.begin_selection_if_none();
            } else {
                buf.clear_selection();
            }
            match (base, chord.ctrl) {
                ("Up", _) => buf.move_up(),
                ("Down", _) => buf.move_down(),
                ("Left", false) => buf.move_left(),
                ("Left", true) => buf.move_word_left(),
                ("Right", false) => buf.move_right(),
                ("Right", true) => buf.move_word_right(),
                ("Home", false) => buf.move_line_start(),
                ("Home", true) => buf.move_doc_start(),
                ("End", false) => buf.move_line_end(),
                ("End", true) => buf.move_doc_end(),
                ("PageUp", _) => buf.move_page_up(20),
                _ => buf.move_page_down(20),
            }
            return Ok(());
        }
        match name.as_str() {
            "Enter" | "Shift+Enter" => buf.insert_newline_with_indent(),
            "Backspace" => buf.backspace(),
            "Delete" => buf.delete_char_at_cursor(),
            "Tab" => buf.insert_text("\t"),
            "Ctrl+A" => buf.select_all(),
            "Ctrl+OpenBracket" | "Ctrl+CloseBracket" => {
                if let Some((_, (line, col))) = buf.bracket_pair_at_cursor(usize::MAX) {
                    if self.select {
                        buf.begin_selection_if_none();
                    } else {
                        buf.clear_selection();
                    }
                    buf.set_cursor(line, col);
                }
            }
            "Ctrl+X" | "Ctrl+C" => {
                let text = match buf.selected_text() {
                    Some(text) => text,
                    None => {
                        buf.select_line(buf.cursor_pos().0);
                        buf.selected_text().unwrap_or_default()
                    }
                };
                if name == "Ctrl+X" {
                    buf.delete_selection();
                } else {
                    buf.clear_selection();
                }
                self.clipboard = text;
                self.select = false;
            }
            "Ctrl+V" => buf.insert_text(&self.clipboard),
            _ => {
                if !self.unknown_keys.contains(&name) {
                    self.unknown_keys.push(name);
                }
            }
        }
        Ok(())
    }
}

impl MacroHost for TrialHost {
    fn execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String> {
        self.calls += 1;
        let spec = api::command(id).ok_or_else(|| format!("コマンド {id} はありません"))?;
        if let Some(key) = spec.key {
            let times = if spec.has_count() {
                int_arg(args, 0).max(0)
            } else {
                1
            };
            for _ in 0..times {
                self.key(key)?;
            }
            return Ok(Value::Unit);
        }
        match id {
            "input.key" => self.key(str_arg(args, 0)).map(|()| Value::Unit),
            "edit.insert" => {
                self.buf.insert_text(str_arg(args, 0));
                Ok(Value::Unit)
            }
            "ui.message" | "ui.alert" => Ok(Value::Unit),
            // 試し実行は実際のクリップボードやダイアログを使わない。
            "search.find_clipboard" | "ui.confirm" => Ok(Value::Bool(false)),
            "query.open_files" => Ok(crate::buffer::open_files(std::iter::once(&self.buf))),
            // 試しの文書は 1 つだけなので、切り替え先は無い
            "file.switch" => Ok(Value::Bool(false)),
            "select.begin" => {
                self.buf.begin_selection_if_none();
                self.select = true;
                Ok(Value::Unit)
            }
            "edit.delete_line" => {
                self.buf.delete_current_line();
                Ok(Value::Unit)
            }
            "edit.duplicate_line" => {
                self.buf.duplicate_line();
                Ok(Value::Unit)
            }
            _ => {
                if id == "select.clear" {
                    self.select = false;
                }
                crate::buffer::buffer_command(&mut self.buf, id, args)
                    .unwrap_or_else(|| Err(format!("{} は使えません", spec.method)))
            }
        }
    }

    fn message(&mut self, _text: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(String::from).collect()
    }

    fn levels(findings: &[Finding]) -> Vec<(Level, Option<usize>)> {
        findings.iter().map(|f| (f.level, f.line)).collect()
    }

    #[test]
    fn test_clean_script_only_reports_trial() {
        let script = "editor.move_home();\neditor.insert(\"// \"); // 行頭へ\neditor.move_down();";
        let findings = check_script(script, lines("a\nb"), (0, 0));
        assert_eq!(levels(&findings), [(Level::Info, None)]);
        let script = "for f in editor.open_files() { if f == editor.file_path() { print(editor.file_name()); } }";
        let findings = check_script(script, lines("a"), (0, 0));
        assert_eq!(levels(&findings), [(Level::Info, None)]);
        assert!(
            findings[0].message.contains("コマンド 3 回"),
            "{}",
            findings[0]
        );
    }

    #[test]
    fn test_syntax_error_stops_other_checks() {
        let findings = check_script("editor.move_home(\n", lines(""), (0, 0));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].level, Level::Error);
        assert!(findings[0].line.is_some());
    }

    #[test]
    fn test_unknown_commands_and_keys() {
        let script = "editor.move_hom();\n\
                      vz.execute(\"no.such\");\n\
                      editor.key(\"Hyper+X\");\n\
                      editor.key(\"Ctrl+W\");\n\
                      editor.key(\"Ctrl+Home\");\n\
                      // editor.nothing(); はコメント\n\
                      editor.insert(\"editor.nothing()\");";
        let findings = check_script(script, lines(""), (0, 0));
        assert_eq!(
            levels(&findings),
            [
                (Level::Error, Some(1)),
                (Level::Error, Some(2)),
                (Level::Error, Some(3)),
                (Level::Warning, Some(4)),
                (Level::Info, Some(5)),
            ]
        );
        assert!(findings[4].message.contains("move_top"));
    }

    #[test]
    fn test_trial_run_finds_runtime_errors_and_endless_loops() {
        // 検索して置き換えた文字列にまた当たる（終わらない）
        let script = "while editor.find(\"a\") {\n  editor.move_top();\n}";
        let findings = check_script(script, lines("a"), (0, 0));
        assert_eq!(findings[0].level, Level::Warning, "{findings:?}");
        assert!(
            findings[0].message.contains("無限ループ"),
            "{}",
            findings[0]
        );

        let findings = check_script("loop {}", lines(""), (0, 0));
        assert_eq!(findings[0].level, Level::Warning);
        assert_eq!(findings[0].line, Some(1));
        assert!(
            findings.iter().any(|f| f.message.contains("無限ループ")),
            "{findings:?}"
        );

        let script = "editor.move_down();\nlet n = editor.line_text(\"1\");";
        let findings = check_script(script, lines("x"), (0, 0));
        assert_eq!(levels(&findings)[0], (Level::Error, Some(2)));

        let findings = check_script("let a = 1;", lines(""), (0, 0));
        assert_eq!(findings[0].level, Level::Warning);
    }

    #[test]
    fn test_trial_run_does_not_touch_given_lines() {
        let source = lines("one\ntwo");
        let findings = check_script(
            "editor.select_all(); editor.cut(); editor.paste(); editor.paste();",
            source.clone(),
            (0, 0),
        );
        assert!(
            findings[0].message.contains("文書を変更"),
            "{}",
            findings[0]
        );
        assert_eq!(source, ["one", "two"]);
    }
}
