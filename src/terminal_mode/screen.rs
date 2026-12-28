use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::queue;
use crossterm::style::{Attribute, Print, SetAttribute};
use crossterm::terminal::{self, Clear, ClearType};
use unicode_width::UnicodeWidthChar;

use super::editor::{Document, Editor};

pub(super) const HELP: &[&str] = &[
    "VZ Editor / Linux 端末モード",
    "Esc / F1  編集へ戻る",
    "↑/↓ / PageUp/PageDown / Home/End  ヘルプをスクロール",
    "",
    "文書",
    "F2 / Ctrl+N 新規  Ctrl+O 開く",
    "Ctrl+S / F10 保存  Ctrl+Shift+S / F8 別名保存",
    "Ctrl+Tab / F6 次の文書  Ctrl+Shift+Tab / F5 前の文書",
    "Shift+F4 / Ctrl+W 閉じる  Ctrl+Q 終了",
    "未保存の変更を破棄する確認では Y で実行、N / Enter / Esc で中止",
    "",
    "移動・選択",
    "矢印 / Home / End / PageUp / PageDown  移動",
    "Ctrl+←/→ 単語移動  Ctrl+Home/End 文書の先頭/末尾",
    "Shift+移動 選択  Ctrl+A 全選択  Esc 選択解除",
    "",
    "編集",
    "文字キー 入力（選択中は選択範囲を置き換え）",
    "Enter 改行  Tab タブ挿入",
    "Backspace 左の文字を削除  Delete 右の文字を削除",
    "範囲選択中は Backspace / Delete で選択範囲を削除",
    "Alt+I 自動インデント切替（起動時はオン）",
    "オンのとき Enter で行頭のタブ・半角スペースを引き継ぐ",
    "Ctrl+X/C/V 端末モード内で切り取り/コピー/貼り付け",
    "端末側の貼り付け操作で端末のクリップボードから入力",
    "Ctrl+Z 元に戻す  Ctrl+Y やり直す",
    "",
    "検索・置換・行ジャンプ",
    "Ctrl+F / Alt+F 検索",
    "F3 / Alt+N 次を検索  Shift+F3 / Alt+Shift+N 前を検索",
    "Ctrl+R / Alt+R / F4 置換（次の一致を1件置換）",
    "置換後の文字列を空にすると一致した文字列を削除",
    "Ctrl+J / Alt+J / Ctrl+G 行ジャンプ（先頭行は 1）",
    "入力欄は Backspace で文字を消す、Enter で確定、Esc で中止",
    "",
    "マクロ（Rhai スクリプト。GUI と共通の一覧）",
    "Ctrl+Shift+M / Alt+M 記録開始・終了（記録中は REC）",
    "記録の終了時に名前を入れると保存（空なら保存しない）",
    "Ctrl+Shift+L / Alt+L 実行（GUI で読み込んだマクロも実行）",
    "記録は editor.move_home(); のようなスクリプトになる",
    "実行中は Esc で停止。実行した変更は Ctrl+Z 1 回で戻る",
    "端末からの貼り付けは入力文字列を記録",
    "if editor.file_name() == \"a.txt\" { } で条件分岐",
    "editor.switch_file(\"memo\") で文書を切り替え（成否を返す）",
    "Ctrl+V は実行時の端末モード内クリップボードを使用",
    "一覧・編集は GUI の Ctrl+L から",
];

pub(super) fn draw(editor: &mut Editor) -> io::Result<usize> {
    let (width, height) = terminal::size()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    queue!(out, Hide)?;
    if width == 0 || height == 0 {
        out.flush()?;
        return Ok(1);
    }
    let width = usize::from(width);
    if editor.help {
        for row in 0..height {
            let text = HELP
                .get(editor.help_top + usize::from(row))
                .copied()
                .unwrap_or("");
            plain_row(&mut out, row, width, text)?;
        }
        out.flush()?;
        return Ok(usize::from(height));
    }
    if height < 3 {
        plain_row(&mut out, 0, width, "端末の高さが足りません")?;
        out.flush()?;
        return Ok(1);
    }

    let body = height - 2;
    let document_count = editor.documents.len();
    let recording = if editor.is_recording() { "REC " } else { "" };
    let doc = &mut editor.documents[editor.current];
    let (line, col) = doc.buffer.cursor_pos();
    let rows = usize::from(body);
    doc.top = doc.top.clamp(line.saturating_sub(rows - 1), line);
    doc.left = doc.left.min(col);
    let start = doc.left.max(col.saturating_sub(width));
    let before = doc.buffer.line_segment(line, start, col - start);
    let (skipped, cursor_x) = tail(&before, width - 1);
    doc.left = start + skipped;

    for row in 0..body {
        draw_line(&mut out, row, width, doc)?;
    }

    let buf = &doc.buffer;
    let ending = if buf.line_ending == "\r\n" {
        "CRLF"
    } else {
        "LF"
    };
    let indexing = if buf.huge().is_some_and(|h| h.is_indexing()) {
        " [索引作成中]"
    } else {
        ""
    };
    let dirty = if buf.dirty { "*" } else { "" };
    let status = format!(
        " {recording}{}:{} [{}/{}] {} {} {dirty}{}{indexing}",
        line + 1,
        col + 1,
        editor.current + 1,
        document_count,
        buf.encoding,
        ending,
        buf.display_name(),
    );
    queue!(out, MoveTo(0, body), SetAttribute(Attribute::Reverse))?;
    let cells = write_text(&mut out, &status, width)?;
    queue!(
        out,
        Print(" ".repeat(width - cells)),
        SetAttribute(Attribute::Reset)
    )?;

    let (x, y) = if let Some(prompt) = &editor.prompt {
        if prompt.is_confirm() {
            plain_row(&mut out, body + 1, width, prompt.label())?;
            out.flush()?;
            return Ok(rows);
        }
        queue!(out, MoveTo(0, body + 1), Clear(ClearType::CurrentLine))?;
        let label = format!("{}: ", prompt.label());
        let label_width = write_text(&mut out, &label, (width - 1).min(width / 2))?;
        let (skip, _) = tail(&prompt.input, width - 1 - label_width);
        let input = &prompt.input[vz_core::buffer::char_to_byte_idx(&prompt.input, skip)..];
        let input_width = write_text(&mut out, input, width - 1 - label_width)?;
        ((label_width + input_width) as u16, body + 1)
    } else {
        let footer = if editor.message.is_empty() {
            "F1 ヘルプ  Ctrl+S 保存  Ctrl+Q 終了"
        } else {
            &editor.message
        };
        plain_row(&mut out, body + 1, width, footer)?;
        (cursor_x as u16, (line - doc.top) as u16)
    };
    queue!(out, MoveTo(x, y), Show)?;
    out.flush()?;
    Ok(rows)
}

fn draw_line(out: &mut impl Write, row: u16, width: usize, doc: &Document) -> io::Result<()> {
    let line = doc.top + usize::from(row);
    queue!(out, MoveTo(0, row), Clear(ClearType::CurrentLine))?;
    if line >= doc.buffer.line_count() {
        return Ok(());
    }

    let text = doc.buffer.line_segment(line, doc.left, width + 1);
    let selection = doc.buffer.line_selection(line);
    let mut col = 0;
    let mut selected = false;
    let mut end = doc.left;
    for (i, c) in text.chars().enumerate() {
        let span = cell_width(c);
        if col + span > width {
            break;
        }
        let in_selection =
            selection.is_some_and(|(from, to, _)| (from..to).contains(&(doc.left + i)));
        if selected != in_selection {
            selected = in_selection;
            queue!(
                out,
                SetAttribute(if selected {
                    Attribute::Reverse
                } else {
                    Attribute::Reset
                })
            )?;
        }
        write_char(out, c)?;
        col += span;
        end += 1;
    }
    if col < width && selection.is_some_and(|(_, to, newline)| newline && to == end) {
        queue!(out, SetAttribute(Attribute::Reverse), Print(' '))?;
    }
    queue!(out, SetAttribute(Attribute::Reset))
}

fn plain_row(out: &mut impl Write, row: u16, width: usize, text: &str) -> io::Result<()> {
    queue!(out, MoveTo(0, row), Clear(ClearType::CurrentLine))?;
    write_text(out, text, width)?;
    Ok(())
}

fn tail(text: &str, available: usize) -> (usize, usize) {
    let mut cells = 0;
    let mut count = text.chars().count();
    for c in text.chars().rev() {
        let width = cell_width(c);
        if cells + width > available {
            break;
        }
        count -= 1;
        cells += width;
    }
    (count, cells)
}

fn write_text(out: &mut impl Write, text: &str, width: usize) -> io::Result<usize> {
    let mut cells = 0;
    for c in text.chars() {
        let span = cell_width(c);
        if cells + span > width {
            break;
        }
        write_char(out, c)?;
        cells += span;
    }
    Ok(cells)
}

fn cell_width(c: char) -> usize {
    if c == '\t' {
        4
    } else {
        c.width().unwrap_or(1)
    }
}

fn write_char(out: &mut impl Write, c: char) -> io::Result<()> {
    match c {
        '\t' => queue!(out, Print("    ")),
        // 文書本文やファイル名に含まれる制御文字を端末へ送らない。
        c if c.is_control() => queue!(out, Print('�')),
        c => queue!(out, Print(c)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_characters_tabs_and_escape_sequences_stay_within_the_row() {
        let mut out = Vec::new();
        assert_eq!(write_text(&mut out, "あ\t\u{1b}x", 7).unwrap(), 7);
        assert_eq!(out, "あ    �".as_bytes());
        assert_eq!(tail("Aあ\t", 5), (2, 4));
    }
}
