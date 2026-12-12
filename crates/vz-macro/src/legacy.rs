//! 旧形式のキーマクロ（1 行 1 操作: `K <修飾> <キー>`・`T 文字`・`X`・`C <修飾>`・`V <修飾>`）→ スクリプト。

use crate::record::{self, Step};

/// 旧形式の 1 行を操作にする。読めなければ注釈にする。
fn convert_line(line: &str) -> Step {
    if let Some(text) = line.strip_prefix("T ") {
        return Step::Text(text.to_owned());
    }
    let mut parts = line.split(' ');
    let kind = parts.next().unwrap_or_default();
    let mods = parts.next().unwrap_or("-");
    let (ctrl, shift, alt) = (mods.contains('C'), mods.contains('S'), mods.contains('A'));
    let key = match (kind, parts.next()) {
        ("K", Some(name)) if !name.is_empty() => record::key_name(ctrl, shift, alt, name),
        ("X", None) => "Ctrl+X".to_owned(),
        // Ctrl+Shift+C はコピーしない（サクラでは C/C++ ヘッダを開く）ので、キーのまま残す
        ("C", None) => record::key_name(true, shift, false, "C"),
        // Ctrl+Shift+V は Markdown の表示切替、それ以外（Shift+Ins を含む）は貼り付け
        ("V", None) => record::key_name(true, ctrl && shift, false, "V"),
        _ => return Step::Comment(format!("変換できない操作: {line}")),
    };
    Step::Key(key)
}

/// 旧形式の操作の並びをスクリプトにする。
pub fn convert(steps: &[String]) -> String {
    let steps: Vec<Step> = steps.iter().map(|s| convert_line(s)).collect();
    record::to_script(&steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_convert_old_steps() {
        let old: Vec<String> = [
            "K - Home",
            "T // ",
            "K -R ArrowDown",
            "K - ArrowDown",
            "K CS F5",
            "X",
            "C -",
            "C S",
            "V -",
            "V S",
            "V CS",
            "K C End",
            "Q what",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            convert(&old),
            "editor.move_home();\n\
             editor.insert(\"// \");\n\
             editor.move_down(2);\n\
             editor.key(\"Ctrl+Shift+F5\");\n\
             editor.cut();\n\
             editor.copy();\n\
             editor.key(\"Ctrl+Shift+C\");\n\
             editor.paste();\n\
             editor.paste();\n\
             editor.key(\"Ctrl+Shift+V\");\n\
             editor.move_bottom();\n\
             // 変換できない操作: Q what\n"
        );
    }
}
