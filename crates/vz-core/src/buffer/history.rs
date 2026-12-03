//! 通常ファイルと巨大ファイルの Undo / Redo（行単位の差分）。
//!
//! HugeDoc の Change { pos, old, new } と同じ発想で、
//! 通常ファイルは Vec<String> の行範囲で差分を持つ。
//! 文書全体を複製しないので、1 回の Undo のコストは
//! 影響した行数にだけ比例する。

use super::{LineEdit, TextBuffer, TextPos, UndoGroup, MAX_UNDO_HISTORY};

impl TextBuffer {
    /// 編集前の影響行だけを複製して返す。
    /// end_line は排他的。挿入なら start_line + 1、
    /// 範囲削除なら end.0 + 1、行挿入なら start == end。
    pub(super) fn begin_line_edit(
        &mut self,
        start_line: usize,
        end_line: usize,
    ) -> (Vec<String>, TextPos, bool) {
        let removed = self.lines[start_line..end_line].to_vec();
        (removed, self.cursor_pos(), self.dirty)
    }

    /// 編集後に呼ぶ。inserted は現在の lines から影響行だけを複製する。
    /// inserted_len は編集後の start_line から数えた新しい行数。
    /// coalesce は 1 文字挿入のときだけ true。
    pub(super) fn finish_line_edit(
        &mut self,
        start_line: usize,
        removed: Vec<String>,
        inserted_len: usize,
        before_cursor: TextPos,
        dirty_before: bool,
        coalesce: bool,
    ) {
        let end = (start_line + inserted_len).min(self.lines.len());
        let inserted = self.lines[start_line..end].to_vec();
        if inserted == removed && self.cursor_pos() == before_cursor {
            return; // 実質無変更なら履歴に残さない
        }

        // 連続入力のまとめ: 直前のグループが 1 文字挿入で、
        // 今の removed がそのグループの inserted と一致すれば、
        // 新しいグループを作らず inserted だけ伸ばす。
        // HugeDoc の last_insert と同じ考え方。
        if coalesce && self.typing_at == Some(before_cursor) {
            if let Some(last) = self.undo_stack.back_mut() {
                if last.can_coalesce
                    && last.edit.start_line == start_line
                    && last.edit.inserted.len() == 1
                    && inserted.len() == 1
                    && removed == last.edit.inserted
                {
                    last.edit.inserted = inserted;
                    last.after_cursor = self.cursor_pos();
                    last.dirty_after = self.dirty;
                    return;
                }
            }
        }

        self.push_undo_group(UndoGroup {
            edit: LineEdit {
                start_line,
                removed,
                inserted,
            },
            before_cursor,
            after_cursor: self.cursor_pos(),
            dirty_before,
            dirty_after: self.dirty,
            can_coalesce: coalesce,
        });
    }

    fn push_undo_group(&mut self, group: UndoGroup) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(group);
        self.redo_stack.clear();
    }

    /// 全文置換（すべて置換・再読み込み）用。頻度が低いので
    /// ここだけ全文書の複製を許す。old は mem::replace で
    /// 移動してくるので、こちらの複製は inserted 側の 1 回だけ。
    pub(super) fn push_full_replace(
        &mut self,
        old: Vec<String>,
        before_cursor: TextPos,
        dirty_before: bool,
    ) {
        self.push_undo_group(UndoGroup {
            edit: LineEdit {
                start_line: 0,
                removed: old,
                inserted: self.lines.clone(),
            },
            before_cursor,
            after_cursor: self.cursor_pos(),
            dirty_before,
            dirty_after: self.dirty,
            can_coalesce: false,
        });
    }

    /// 保存後: どの過去の状態も今のディスク内容とは違うので、
    /// 全グループの dirty を true にする。従来の save_to_path_as
    /// が全スナップショットを dirty = true にしていたのと同じ。
    pub(super) fn mark_saved(&mut self) {
        for g in self
            .undo_stack
            .iter_mut()
            .chain(self.redo_stack.iter_mut())
        {
            g.dirty_before = true;
            g.dirty_after = true;
        }
    }

    fn apply_line_edit(&mut self, edit: &LineEdit, forward: bool) {
        let (old_len, new_lines) = if forward {
            (edit.removed.len(), edit.inserted.clone())
        } else {
            (edit.inserted.len(), edit.removed.clone())
        };
        let start = edit.start_line.min(self.lines.len());
        let end = (start + old_len).min(self.lines.len());
        self.lines.splice(start..end, new_lines);
    }

    fn restore_group(&mut self, group: &UndoGroup, forward: bool) {
        self.apply_line_edit(&group.edit, forward);
        self.anchor = None;
        self.typing_at = None;
        self.preferred_visual_col = None;
        let (line, col) = if forward {
            group.after_cursor
        } else {
            group.before_cursor
        };
        self.set_cursor(line, col);
        self.dirty = if forward {
            group.dirty_after
        } else {
            group.dirty_before
        };
        self.revision = self.revision.wrapping_add(1);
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
        let Some(group) = self.undo_stack.pop_back() else {
            return false;
        };
        self.restore_group(&group, false);
        self.redo_stack.push(group);
        true
    }

    pub fn redo(&mut self) -> bool {
        if let Some(h) = self.huge.as_mut() {
            let pos = h.redo();
            return self.after_huge_history(pos);
        }
        let Some(group) = self.redo_stack.pop() else {
            return false;
        };
        self.restore_group(&group, true);
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(group);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::TextBuffer;

    #[test]
    fn undo_redo_matches_snapshot_model() {
        let mut buf = TextBuffer::from_lines(vec![
            "aaa".to_string(),
            "bbb".to_string(),
            "ccc".to_string(),
        ]);
        // オラクル: 全文の履歴。テスト側だけのスナップショット。
        let mut oracle: Vec<Vec<String>> = vec![buf.text_lines().to_vec()];
        let mut oracle_pos = 0usize;

        let commit = |buf: &TextBuffer, oracle: &mut Vec<Vec<String>>, pos: &mut usize| {
            oracle.truncate(*pos + 1);
            oracle.push(buf.text_lines().to_vec());
            *pos += 1;
        };

        buf.set_cursor(0, 3);
        buf.insert_text("X");
        commit(&buf, &mut oracle, &mut oracle_pos);

        buf.set_cursor(1, 0);
        buf.insert_text("hello\nworld");
        commit(&buf, &mut oracle, &mut oracle_pos);

        buf.select_range((0, 0), (1, 2));
        buf.delete_selection();
        commit(&buf, &mut oracle, &mut oracle_pos);

        buf.select_range((0, 0), (0, 2));
        buf.indent_selection(false);
        commit(&buf, &mut oracle, &mut oracle_pos);

        // 全部 Undo して、全部 Redo して、オラクルと一致すること
        for _ in 0..oracle_pos {
            assert!(buf.undo());
            oracle_pos -= 1;
            assert_eq!(buf.text_lines(), oracle[oracle_pos].as_slice());
        }
        for _ in 0..oracle.len() - 1 {
            assert!(buf.redo());
            oracle_pos += 1;
            assert_eq!(buf.text_lines(), oracle[oracle_pos].as_slice());
        }
    }

    #[test]
    fn typing_coalesces_into_one_undo_group() {
        let mut buf = TextBuffer::from_lines(vec!["ab".to_string()]);
        buf.set_cursor(0, 2);
        for ch in ['c', 'd', 'e'] {
            buf.insert_text(&ch.to_string());
        }
        assert_eq!(buf.text_lines(), ["abcde"]);
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["ab"]);
        assert!(!buf.can_undo());
    }

    #[test]
    fn delete_across_lines_undoes_in_one_step() {
        let mut buf = TextBuffer::from_lines(vec![
            "aaa".to_string(),
            "bbb".to_string(),
            "ccc".to_string(),
        ]);
        buf.delete_range((0, 2), (2, 1));
        assert_eq!(buf.text_lines(), ["aac"]);
        assert!(buf.undo());
        assert_eq!(buf.text_lines(), ["aaa", "bbb", "ccc"]);
    }
}
