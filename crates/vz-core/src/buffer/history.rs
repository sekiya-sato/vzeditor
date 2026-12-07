//! 通常ファイルと巨大ファイルの Undo / Redo。

use super::{LineBreak, TextBuffer, TextPos, MAX_UNDO_HISTORY};
use crate::encoding::TextEncoding;
use std::ops::Range;

/// 現在の start から remove_count 行を、保存していた lines に戻す。
/// 取り出した行は複製せず、逆向きの履歴へ移す。
pub(super) struct LineUndo {
    start: usize,
    remove_count: usize,
    lines: Vec<String>,
    breaks: Vec<LineBreak>,
    line_ending: &'static str,
    cursor: TextPos,
    dirty: bool,
    /// 再読み込みで変わった文字コード（それ以外の編集では変えない）。
    encoding: Option<TextEncoding>,
    /// 1 行の中だけの編集では、行を丸ごと持たず変えた部分だけを持つ（lines・breaks は空）。
    span: Option<LineSpan>,
}

/// 行 start のバイト位置 byte から inserted バイトを、removed に戻す。
struct LineSpan {
    byte: usize,
    removed: String,
    inserted: usize,
}

impl TextBuffer {
    /// range 内の既存行だけを編集する。行の増減もこの範囲で起きる。
    pub(super) fn edit_lines(&mut self, range: Range<usize>, edit: impl FnOnce(&mut Self)) {
        let start = range.start;
        let unchanged_count = self.lines.len() - range.len();
        let lines = self.lines[range.clone()].to_vec();
        let breaks = self.breaks[range].to_vec();
        let cursor = self.cursor_pos();
        let dirty = self.dirty;
        let revision = self.revision;
        edit(self);
        if self.revision != revision {
            // range より後ろの行は変わらない（行数の増減も range の中で起きる）
            let end = self.lines.len() - (unchanged_count - start);
            self.record_line_change(revision, start, end);
        }
        debug_assert_eq!(self.lines.len(), self.breaks.len());
        self.push_undo(LineUndo {
            start,
            remove_count: self.lines.len() - unchanged_count,
            lines,
            breaks,
            line_ending: self.line_ending,
            cursor,
            dirty,
            encoding: None,
            span: None,
        });
    }

    /// 1 行の中だけの編集（改行を含まない入力・BS・Del）。`bytes` を `text` に置き換え、
    /// カーソルをその行の `cursor_col` へ置く。長い行でも、Undo には変えた部分だけを残す。
    pub(super) fn edit_in_line(
        &mut self,
        line: usize,
        bytes: Range<usize>,
        text: &str,
        cursor_col: usize,
    ) {
        let cursor = self.cursor_pos();
        let dirty = self.dirty;
        let revision = self.revision;
        let removed = self.lines[line][bytes.clone()].to_owned();
        self.lines[line].replace_range(bytes.clone(), text);
        self.cursor_line = line;
        self.cursor_col = cursor_col;
        self.mark_edited();
        self.record_line_change(revision, line, line + 1);
        self.push_undo(LineUndo {
            start: line,
            remove_count: 1,
            lines: Vec::new(),
            breaks: Vec::new(),
            line_ending: self.line_ending,
            cursor,
            dirty,
            encoding: None,
            span: Some(LineSpan {
                byte: bytes.start,
                removed,
                inserted: text.len(),
            }),
        });
    }

    /// 全文の入れ替えでは前後の共通行を除き、外した行だけを履歴に移す。
    pub(super) fn replace_document_lines(
        &mut self,
        lines: Vec<String>,
        breaks: Vec<LineBreak>,
        dirty: bool,
    ) {
        self.replace_line_range(0..self.lines.len(), lines, breaks, dirty);
    }

    /// range の行を lines に入れ替える（範囲の外は変えない）。前後の共通行を除き、
    /// 外した行だけを履歴に移す。
    pub(super) fn replace_line_range(
        &mut self,
        range: Range<usize>,
        lines: Vec<String>,
        breaks: Vec<LineBreak>,
        dirty: bool,
    ) {
        debug_assert_eq!(lines.len(), breaks.len());
        let old_lines = &self.lines[range.clone()];
        let old_breaks = &self.breaks[range.clone()];
        let prefix = old_lines
            .iter()
            .zip(old_breaks)
            .zip(lines.iter().zip(&breaks))
            .take_while(|(old, new)| old == new)
            .count();
        let suffix = old_lines[prefix..]
            .iter()
            .zip(&old_breaks[prefix..])
            .rev()
            .zip(lines[prefix..].iter().zip(&breaks[prefix..]).rev())
            .take_while(|(old, new)| old == new)
            .count();
        let start = range.start + prefix;
        let end = range.end - suffix;
        let remove_count = lines.len() - suffix - prefix;
        let removed = self
            .lines
            .splice(
                start..end,
                lines.into_iter().skip(prefix).take(remove_count),
            )
            .collect();
        let old_breaks = self
            .breaks
            .splice(
                start..end,
                breaks.into_iter().skip(prefix).take(remove_count),
            )
            .collect();
        self.bump_line_revision(start, start + remove_count);
        self.push_undo(LineUndo {
            start,
            remove_count,
            lines: removed,
            breaks: old_breaks,
            line_ending: self.line_ending,
            cursor: self.cursor_pos(),
            dirty,
            encoding: None,
            span: None,
        });
    }

    /// アンドゥ履歴に積む（上限を超えたら古いものから捨てる）。リドゥ履歴は消す。
    fn push_undo(&mut self, entry: LineUndo) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
        self.redo_stack.clear();
    }

    /// 保存や再読み込みでディスク上の基準が変わったとき、履歴側の状態を未保存にする。
    pub(super) fn mark_history_dirty(&mut self) {
        for entry in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
            entry.dirty = true;
        }
    }

    /// 保存後は、その文字コードを以後の保存に使う（Undo / Redo で戻さない）。
    pub(super) fn mark_history_saved(&mut self) {
        for entry in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
            entry.dirty = true;
            entry.encoding = None;
        }
    }

    /// 直前に積んだ履歴（再読み込み）を戻すとき、文字コードも `previous` に戻す。
    pub(super) fn record_encoding_change(&mut self, previous: TextEncoding) {
        if let Some(entry) = self.undo_stack.back_mut() {
            entry.encoding = Some(previous);
        }
    }

    pub fn can_undo(&self) -> bool {
        match &self.huge {
            Some(h) => h.can_undo(),
            None => !self.undo_stack.is_empty(),
        }
    }

    pub fn can_redo(&self) -> bool {
        match &self.huge {
            Some(h) => h.can_redo(),
            None => !self.redo_stack.is_empty(),
        }
    }

    /// 巨大ファイルの Undo / Redo の後: 変更の位置へカーソルを置く。
    fn after_huge_history(&mut self, pos: Option<u64>) -> bool {
        let Some(h) = self.huge.as_ref() else {
            return false;
        };
        let Some(pos) = pos else {
            return false;
        };
        let (line, col) = h.offset_to_pos(pos).unwrap_or((0, 0));
        self.dirty = h.is_modified();
        self.anchor = None;
        self.typing_at = None;
        self.set_cursor(line, col);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn undo(&mut self) -> bool {
        if let Some(h) = self.huge.as_mut() {
            let pos = h.undo();
            return self.after_huge_history(pos);
        }
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        let inverse = self.apply_line_undo(prev);
        self.redo_stack.push(inverse);
        true
    }

    pub fn redo(&mut self) -> bool {
        if let Some(h) = self.huge.as_mut() {
            let pos = h.redo();
            return self.after_huge_history(pos);
        }
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let inverse = self.apply_line_undo(next);
        self.undo_stack.push_back(inverse);
        true
    }

    fn apply_line_undo(&mut self, entry: LineUndo) -> LineUndo {
        let cursor = self.cursor_pos();
        let dirty = self.dirty;
        let (remove_count, lines, breaks, span) = match entry.span {
            // 1 行の中だけの編集: 入れた部分を取り出して、消した部分に戻す
            Some(span) => {
                let line = &mut self.lines[entry.start];
                let range = span.byte..span.byte + span.inserted;
                let inserted = line[range.clone()].to_owned();
                line.replace_range(range, &span.removed);
                let inverse = LineSpan {
                    byte: span.byte,
                    inserted: span.removed.len(),
                    removed: inserted,
                };
                (1, Vec::new(), Vec::new(), Some(inverse))
            }
            None => {
                let range = entry.start..entry.start + entry.remove_count;
                let remove_count = entry.lines.len();
                let lines = self.lines.splice(range.clone(), entry.lines).collect();
                let breaks = self.breaks.splice(range, entry.breaks).collect();
                (remove_count, lines, breaks, None)
            }
        };
        let line_ending = std::mem::replace(&mut self.line_ending, entry.line_ending);
        let encoding = entry
            .encoding
            .map(|encoding| std::mem::replace(&mut self.encoding, encoding));
        self.anchor = None;
        (self.cursor_line, self.cursor_col) = entry.cursor;
        self.dirty = entry.dirty;
        self.preferred_visual_col = None;
        self.bump_line_revision(entry.start, entry.start + remove_count);
        LineUndo {
            start: entry.start,
            remove_count,
            lines,
            breaks,
            line_ending,
            cursor,
            dirty,
            encoding,
            span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TextBuffer;
    use std::fs;

    #[test]
    fn undo_redo_across_save_point() {
        let dir = std::env::temp_dir().join(format!("vz-undo-save-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("saved.txt");
        let mut buf = TextBuffer::new();
        buf.insert_text("a");
        buf.save_to_path(&path).unwrap();
        buf.insert_text("b");

        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["a"]);
        assert!(!buf.dirty);
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), [""]);
        assert!(buf.dirty);
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["a"]);
        assert!(!buf.dirty);
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["ab"]);
        assert!(buf.dirty);

        assert!(buf.undo());
        buf.insert_text("c");
        assert!(!buf.can_redo());
        assert_eq!(fs::read_to_string(&path).unwrap(), "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reload_marks_earlier_states_dirty() {
        let dir = std::env::temp_dir().join(format!("vz-undo-reload-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reload.txt");
        fs::write(&path, "old").unwrap();
        let mut buf = TextBuffer::from_file(&path).unwrap();
        buf.insert_text("x");
        fs::write(&path, "new").unwrap();
        buf.reload_from_disk().unwrap();

        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["xold"]);
        assert!(buf.dirty);
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["old"]);
        assert!(buf.dirty);
        assert!(buf.redo());
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["new"]);
        assert!(!buf.dirty);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undoing_a_reload_restores_the_encoding_until_saved() {
        use crate::encoding::TextEncoding;
        let dir = std::env::temp_dir().join(format!("vz-undo-encoding-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("encoding.txt");
        fs::write(&path, "abc\n").unwrap();
        let mut buf = TextBuffer::from_file(&path).unwrap();
        buf.insert_text("é");
        // 他の VZ が Shift_JIS・CRLF で保存した
        fs::write(&path, b"\x82\xa0\r\n").unwrap();
        buf.reload_from_disk().unwrap();
        assert_eq!(buf.encoding, TextEncoding::ShiftJis);

        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["éabc", ""]);
        assert_eq!((buf.encoding, buf.line_ending), (TextEncoding::Utf8, "\n"));
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["あ", ""]);
        assert_eq!(
            (buf.encoding, buf.line_ending),
            (TextEncoding::ShiftJis, "\r\n")
        );

        // 保存した文字コードは、その後の Undo で変えない
        buf.insert_text("x");
        buf.save_to_path_as(&path, TextEncoding::Utf8).unwrap();
        assert!(buf.undo());
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["éabc", ""]);
        assert_eq!(buf.encoding, TextEncoding::Utf8);
        assert!(buf.redo());
        assert_eq!(buf.encoding, TextEncoding::Utf8);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn line_edits_restore_the_affected_range_and_cursor() {
        let mut buf = TextBuffer::from_lines(["先頭", "ab", "cd", "末尾"].map(String::from).into());
        buf.select_range((1, 1), (2, 1));
        buf.overwrite_text("日\r\n本\r語");
        assert_eq!(buf.text_lines(), ["先頭", "a日", "本", "語d", "末尾"]);
        let entry = buf.undo_stack.back().unwrap();
        assert_eq!((entry.start, entry.remove_count), (1, 3));
        assert_eq!(entry.lines, ["ab", "cd"]);
        buf.set_cursor(4, 1);

        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["先頭", "ab", "cd", "末尾"]);
        assert_eq!(buf.cursor_pos(), (2, 1));
        assert!(buf.anchor.is_none());
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["先頭", "a日", "本", "語d", "末尾"]);
        assert_eq!(buf.cursor_pos(), (4, 1));

        buf.duplicate_line();
        buf.delete_current_line();
        assert!(buf.undo());
        assert_eq!(
            buf.text_lines(),
            ["先頭", "a日", "本", "語d", "末尾", "末尾"]
        );
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["先頭", "a日", "本", "語d", "末尾"]);
        assert!(buf.redo());
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["先頭", "a日", "本", "語d", "末尾"]);
    }

    #[test]
    fn in_line_edits_keep_only_the_changed_part_and_undo_per_key() {
        let long = format!("{}猫{}", "a".repeat(5000), "b".repeat(5000));
        let mut buf = TextBuffer::from_lines(vec!["先頭".into(), long.clone(), "末尾".into()]);
        let rev = buf.revision;
        buf.set_cursor(1, 5001);
        buf.insert_text("犬");
        buf.insert_text("x");
        buf.backspace();
        buf.backspace(); // 「犬」を消す
        buf.backspace(); // 「猫」を消す
        buf.delete_char_at_cursor(); // 「b」を消す
        let edited = format!("{}{}", "a".repeat(5000), "b".repeat(4999));
        assert_eq!(buf.text_lines(), ["先頭", edited.as_str(), "末尾"]);
        assert_eq!(buf.cursor_pos(), (1, 5000));
        assert!(buf.dirty);
        assert_eq!(buf.changed_lines_since(rev), Some((1, 1)));
        // 履歴は 1 キーずつで、長い行を丸ごと持たない
        assert_eq!(buf.undo_stack.len(), 6);
        assert!(buf
            .undo_stack
            .iter()
            .all(|e| e.lines.is_empty() && e.span.as_ref().is_some_and(|s| s.removed.len() <= 3)));

        // 1 キーずつ戻り、カーソルも各キーの前に戻る（最後のキーから）
        let line = |mid: &str, b: usize| format!("{}{mid}{}", "a".repeat(5000), "b".repeat(b));
        let expected_after_undo = [
            (line("", 5000), (1, 5000)),
            (line("猫", 5000), (1, 5001)),
            (line("猫犬", 5000), (1, 5002)),
            (line("猫犬x", 5000), (1, 5003)),
            (line("猫犬", 5000), (1, 5002)),
            (long.clone(), (1, 5001)),
        ];
        for (text, cursor) in &expected_after_undo {
            assert!(buf.undo());
            assert_eq!(buf.text_lines()[1], *text);
            assert_eq!(buf.cursor_pos(), *cursor);
        }
        assert!(!buf.dirty);
        assert!(!buf.undo());
        for _ in 0..6 {
            assert!(buf.redo());
        }
        assert_eq!(buf.text_lines(), ["先頭", edited.as_str(), "末尾"]);
        assert!(buf.dirty);

        // 行をまたぐ編集と混ぜても戻せる
        buf.set_cursor(0, 1);
        buf.insert_text("1\n2");
        buf.set_cursor(1, 0);
        buf.insert_text("z");
        assert_eq!(buf.text_lines()[..2], ["先1", "z2頭"]);
        assert!(buf.undo());
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["先頭", edited.as_str(), "末尾"]);
        assert!(buf.redo());
        assert!(buf.redo());
        assert_eq!(buf.text_lines()[..2], ["先1", "z2頭"]);
    }

    #[test]
    fn replace_all_keeps_only_the_changed_middle() {
        let mut buf = TextBuffer::from_lines(["before", "old", "after"].map(String::from).into());
        buf.replace_all(["before", "new", "line", "after"].map(String::from).into());
        let entry = buf.undo_stack.back().unwrap();
        assert_eq!((entry.start, entry.remove_count), (1, 2));
        assert_eq!(entry.lines, ["old"]);
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["before", "old", "after"]);
        assert!(buf.redo());
        assert_eq!(buf.text_lines(), ["before", "new", "line", "after"]);
    }
}
