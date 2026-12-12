//! 記録した操作 → スクリプト文字列。
//!
//! キーは `Ctrl+Shift+Alt+<キー名>` の文字列（キー名は egui の名前: `Home`・`Down`・`F5`・`A` など）で受け取り、
//! 同じ働きのコマンドがあれば `editor.move_home();` に、無ければ `editor.key("Ctrl+F5");` にする。

use crate::api::{self, CommandSpec};

/// 記録した 1 操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// キー（`key_name` で作った文字列）
    Key(String),
    /// 入力した文字（IME の確定を含む）
    Text(String),
    /// スクリプトに残す注釈（旧形式で読めなかった行など）
    Comment(String),
}

/// 修飾キーとキー名からキーの文字列を作る（修飾は Ctrl・Shift・Alt の順。
/// 矢印は egui の名前 `Up`・`Down`・`Left`・`Right` にそろえる）。
pub fn key_name(ctrl: bool, shift: bool, alt: bool, key: &str) -> String {
    let mut text = String::new();
    for (on, name) in [(ctrl, "Ctrl+"), (shift, "Shift+"), (alt, "Alt+")] {
        if on {
            text.push_str(name);
        }
    }
    text.push_str(key.strip_prefix("Arrow").unwrap_or(key));
    text
}

/// キーの文字列を `key_name` の形にそろえる（修飾の順・書き方、`ArrowDown` → `Down`）。
pub fn normalize_key(text: &str) -> String {
    match parse_key(text) {
        Some(c) => key_name(c.ctrl, c.shift, c.alt, c.key),
        None => text.to_owned(),
    }
}

/// 修飾キーとキー名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChord<'a> {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: &'a str,
}

/// `Ctrl+Shift+Home` を分ける（修飾の順・大文字小文字は問わない。`Cmd` は Ctrl と同じ）。
pub fn parse_key(text: &str) -> Option<KeyChord<'_>> {
    let mut chord = KeyChord {
        ctrl: false,
        shift: false,
        alt: false,
        key: "",
    };
    let mut parts = text.split('+').peekable();
    while let Some(part) = parts.next() {
        let part = part.trim();
        // 最後の部分がキー（`Ctrl++` のような「+」キーは扱わない）
        if parts.peek().is_none() {
            chord.key = part;
            break;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" => chord.ctrl = true,
            "shift" => chord.shift = true,
            "alt" | "option" => chord.alt = true,
            _ => return None,
        }
    }
    (!chord.key.is_empty()).then_some(chord)
}

/// Rhai（と多くの言語）の文字列リテラルにする。
pub fn string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

enum Line {
    Command(&'static CommandSpec, i64),
    Key(String),
    Text(String),
    Comment(String),
}

/// 操作の並びをスクリプトにする。続けて入れた文字は 1 つの `insert` に、
/// 続けた同じ移動は回数（`editor.move_down(3);`）にまとめる。
pub fn to_script(steps: &[Step]) -> String {
    let mut lines: Vec<Line> = Vec::new();
    for step in steps {
        match (step, lines.last_mut()) {
            (Step::Text(text), Some(Line::Text(prev))) => prev.push_str(text),
            (Step::Text(text), _) => lines.push(Line::Text(text.clone())),
            (Step::Comment(text), _) => lines.push(Line::Comment(text.clone())),
            (Step::Key(key), last) => match api::command_for_key(key) {
                Some(spec) => match last {
                    Some(Line::Command(prev, count)) if prev.id == spec.id && spec.has_count() => {
                        *count += 1;
                    }
                    _ => lines.push(Line::Command(spec, 1)),
                },
                None => lines.push(Line::Key(key.clone())),
            },
        }
    }
    let mut script = String::new();
    for line in lines {
        match line {
            Line::Command(spec, count) if count > 1 => {
                script.push_str(&format!("editor.{}({count});", spec.method));
            }
            Line::Command(spec, _) => script.push_str(&format!("editor.{}();", spec.method)),
            Line::Key(key) => {
                script.push_str(&format!("editor.key({});", string_literal(&key)));
            }
            Line::Text(text) => {
                script.push_str(&format!("editor.insert({});", string_literal(&text)));
            }
            Line::Comment(text) => {
                script.push_str("// ");
                script.push_str(&text.replace(['\r', '\n'], " "));
            }
        }
        script.push('\n');
    }
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Step {
        Step::Key(k.to_owned())
    }

    #[test]
    fn test_to_script_merges_text_and_moves() {
        let steps = [
            key("Home"),
            Step::Text("/".into()),
            Step::Text("/ ".into()),
            key("Down"),
            key("ArrowDown"),
            key("Down"),
            key("Home"),
            key("Home"),
            key("Ctrl+Shift+F5"),
            Step::Text("a\"b\\c\nd".into()),
            Step::Comment("変換できない操作: Z\n".into()),
        ];
        assert_eq!(
            to_script(&steps),
            "editor.move_home();\n\
             editor.insert(\"// \");\n\
             editor.move_down(3);\n\
             editor.move_home();\n\
             editor.move_home();\n\
             editor.key(\"Ctrl+Shift+F5\");\n\
             editor.insert(\"a\\\"b\\\\c\\nd\");\n\
             // 変換できない操作: Z \n"
        );
    }

    #[test]
    fn test_key_name_and_parse() {
        assert_eq!(key_name(true, true, false, "Home"), "Ctrl+Shift+Home");
        assert_eq!(key_name(false, false, false, "F5"), "F5");
        assert_eq!(key_name(false, true, false, "ArrowDown"), "Shift+Down");
        assert_eq!(normalize_key("shift+ctrl+ArrowLeft"), "Ctrl+Shift+Left");
        assert_eq!(
            parse_key("shift+ctrl+L"),
            Some(KeyChord {
                ctrl: true,
                shift: true,
                alt: false,
                key: "L"
            })
        );
        assert_eq!(parse_key("Hyper+L"), None);
        assert_eq!(parse_key("Ctrl+"), None);
        assert_eq!(string_literal("\t\u{1}"), "\"\\t\\u{1}\"");
    }
}
