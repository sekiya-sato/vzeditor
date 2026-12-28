//! テキスト編集と範囲選択。

use super::{
    char_to_byte_idx, classify_char, expand_tabs_for_display, normalize_newlines, LineBreak,
    TextBuffer, TextPos, CLIPBOARD_LIMIT,
};
use crate::huge::EditError;

impl TextBuffer {
    /// 巨大ファイルの編集: [start, end) を text に置き換え、カーソルを挿入した文字列の末尾へ置く。
    /// coalesce なら直前の入力と同じ Undo 単位にする。できなければ理由を `error` に入れて false。
    fn huge_replace(&mut self, start: TextPos, end: TextPos, text: &str, coalesce: bool) -> bool {
        let Some(h) = self.huge.as_mut() else {
            return false;
        };
        self.typing_at = None;
        let result = (|| {
            let a = h
                .pos_to_offset(start.0, start.1)
                .ok_or(EditError::Indexing)?;
            let b = h.pos_to_offset(end.0, end.1).ok_or(EditError::Indexing)?;
            h.check_encodable(text)?;
            if !coalesce {
                h.snapshot();
            }
            h.delete(a, b)?;
            let n = h.insert(a, text)?;
            let pos = h.offset_to_pos(a + n).ok_or(EditError::Indexing)?;
            Ok::<_, EditError>((pos, h.is_modified()))
        })();
        match result {
            Ok(((line, col), modified)) => {
                self.cursor_line = line;
                self.cursor_col = col;
                self.anchor = None;
                self.preferred_visual_col = None;
                self.dirty = modified;
                self.revision = self.revision.wrapping_add(1);
                true
            }
            Err(e) => {
                self.error = Some(e.to_string());
                false
            }
        }
    }

    /// 通常ファイルの内容を変えた後: 未保存にして版を進める。
    pub(super) fn mark_edited(&mut self) {
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.joined.get_mut().take();
    }

    /// 選択範囲（無ければカーソル位置）。
    fn selection_or_cursor(&self) -> (TextPos, TextPos) {
        let c = self.cursor_pos();
        self.selection_range().unwrap_or((c, c))
    }

    // --- Editing Operations ---

    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.huge.is_some() {
            let (start, end) = self.selection_or_cursor();
            let single = !text.contains('\n');
            let coalesce = single && start == end && self.typing_at == Some(start);
            if self.huge_replace(start, end, text, coalesce) && single {
                self.typing_at = Some(self.cursor_pos());
            }
            return;
        }
        let (start, end) = self.selection_or_cursor();
        if start == end && !text.contains(['\n', '\r']) {
            // 選択なし・1 行の中への入力（行を丸ごと履歴に残さない）
            self.anchor = None;
            self.preferred_visual_col = None;
            let line = self.cursor_line;
            let byte = char_to_byte_idx(&self.lines[line], self.cursor_col);
            let col = self.cursor_col + text.chars().count();
            self.edit_in_line(line, byte..byte, text, col);
            return;
        }
        self.edit_lines(start.0..end.0 + 1, |buf| {
            // 選択中なら選択範囲を置き換える（アンドゥは1回）
            buf.delete_selection_internal();
            buf.insert_text_internal(text);
        });
    }

    /// 上書きモードの文字入力。カーソル位置から入力文字数ぶんを置き換える（改行は上書きしない）。
    /// 選択中は挿入と同じく選択範囲を置き換える。
    pub fn overwrite_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.huge.is_some() {
            let (start, mut end) = self.selection_or_cursor();
            if start == end {
                end.1 = (end.1 + first_line_chars(text)).min(self.line_char_len(end.0));
            }
            self.huge_replace(start, end, text, false);
            return;
        }
        let (start, end) = self.selection_or_cursor();
        self.edit_lines(start.0..end.0 + 1, |buf| {
            if !buf.delete_selection_internal() {
                let first_len = first_line_chars(text);
                let line = &mut buf.lines[buf.cursor_line];
                let start = char_to_byte_idx(line, buf.cursor_col);
                let end = char_to_byte_idx(line, buf.cursor_col + first_len);
                line.replace_range(start..end, "");
            }
            buf.insert_text_internal(text);
        });
    }

    fn insert_text_internal(&mut self, text: &str) {
        self.preferred_visual_col = None;
        let normalized = normalize_newlines(text);
        let mut parts = normalized.split('\n');

        let first = parts.next().unwrap_or_default();
        let mut rest: Vec<String> = parts.map(str::to_owned).collect();

        let line = self.cursor_line;
        let byte_idx = char_to_byte_idx(&self.lines[line], self.cursor_col);
        if let Some(last) = rest.last_mut() {
            // 後ろの行を何度もずらさないよう、増える行をまとめて 1 回で挿し込む
            let tail = self.lines[line].split_off(byte_idx);
            self.lines[line].push_str(first);
            self.cursor_col = last.chars().count();
            last.push_str(&tail);
            let added = rest.len();
            self.cursor_line += added;
            self.lines.splice(line + 1..line + 1, rest);
            // 元の行の改行は、挿し込んだ最後の行へ移る
            self.breaks
                .splice(line..line, std::iter::repeat_n(LineBreak::Default, added));
        } else {
            self.lines[line].insert_str(byte_idx, first);
            self.cursor_col += first.chars().count();
        }
        self.mark_edited();
    }

    pub fn insert_newline(&mut self) {
        if self.huge.is_some() {
            let (start, end) = self.selection_or_cursor();
            self.huge_replace(start, end, "\n", false);
            return;
        }
        let (start, end) = self.selection_or_cursor();
        self.edit_lines(start.0..end.0 + 1, |buf| {
            buf.delete_selection_internal();
            buf.preferred_visual_col = None;
            buf.insert_newline_internal();
            buf.mark_edited();
        });
    }

    /// 改行して、現在行の行頭の空白（タブ・半角スペース）を新しい行の先頭に写す（自動インデント）。
    /// カーソルが行頭の空白の途中にあるときは、カーソルより前の分だけを写す。アンドゥは1回で戻る。
    pub fn insert_newline_with_indent(&mut self) {
        if self.huge.is_some() {
            let (start, end) = self.selection_or_cursor();
            let indent: String = self
                .line_segment(start.0, 0, start.1)
                .chars()
                .take_while(|c| matches!(c, '\t' | ' '))
                .collect();
            self.huge_replace(start, end, &format!("\n{indent}"), false);
            return;
        }
        let (start, end) = self.selection_or_cursor();
        self.edit_lines(start.0..end.0 + 1, |buf| {
            buf.delete_selection_internal();
            buf.preferred_visual_col = None;
            let indent: String = buf.lines[buf.cursor_line]
                .chars()
                .take(buf.cursor_col)
                .take_while(|c| matches!(c, '\t' | ' '))
                .collect();
            buf.insert_newline_internal();
            if !indent.is_empty() {
                buf.lines[buf.cursor_line].insert_str(0, &indent);
                buf.cursor_col = indent.chars().count();
            }
            buf.mark_edited();
        });
    }

    fn insert_newline_internal(&mut self) {
        let byte_idx = char_to_byte_idx(&self.lines[self.cursor_line], self.cursor_col);
        let tail = self.lines[self.cursor_line].split_off(byte_idx);
        self.cursor_line += 1;
        self.lines.insert(self.cursor_line, tail);
        self.insert_line_break(self.cursor_line - 1);
        self.cursor_col = 0;
    }

    fn insert_line_break(&mut self, line: usize) {
        let following = std::mem::replace(&mut self.breaks[line], LineBreak::Default);
        self.breaks.insert(line + 1, following);
    }

    fn join_line_breaks(&mut self, first: usize, last: usize) {
        self.breaks[first] = self.breaks[last];
        self.breaks.drain(first + 1..=last);
    }

    /// Delete the character before the cursor (BackSpace / Ctrl+H).
    pub fn backspace(&mut self) {
        self.preferred_visual_col = None;
        if self.delete_selection() {
            return;
        }
        if self.huge.is_some() {
            let (line, col) = self.cursor_pos();
            let prev = if col > 0 {
                (line, col - 1)
            } else if line > 0 {
                (line - 1, self.line_char_len(line - 1))
            } else {
                return;
            };
            self.huge_replace(prev, (line, col), "", false);
            return;
        }
        let row = self.cursor_line;
        if self.cursor_col > 0 {
            let line = &self.lines[row];
            let start = char_to_byte_idx(line, self.cursor_col - 1);
            let end = char_to_byte_idx(line, self.cursor_col);
            self.edit_in_line(row, start..end, "", self.cursor_col - 1);
        } else if row > 0 {
            self.edit_lines(row - 1..row + 1, |buf| {
                let current = buf.lines.remove(row);
                buf.join_line_breaks(row - 1, row);
                buf.cursor_line -= 1;
                buf.cursor_col = buf.line_char_len(buf.cursor_line);
                buf.lines[buf.cursor_line].push_str(&current);
                buf.mark_edited();
            });
        }
    }

    /// Delete the character at the cursor (Ctrl+G / Delete).
    pub fn delete_char_at_cursor(&mut self) {
        self.preferred_visual_col = None;
        if self.delete_selection() {
            return;
        }
        if self.huge.is_some() {
            let (line, col) = self.cursor_pos();
            let next = if self.col_before_line_end(line, col) {
                (line, col + 1)
            } else if line + 1 < self.line_count() {
                (line + 1, 0)
            } else {
                return;
            };
            self.huge_replace((line, col), next, "", false);
            self.set_cursor(line, col);
            return;
        }
        let row = self.cursor_line;
        let len = self.line_char_len(row);
        if self.cursor_col < len {
            let line = &self.lines[row];
            let start = char_to_byte_idx(line, self.cursor_col);
            let end = char_to_byte_idx(line, self.cursor_col + 1);
            self.edit_in_line(row, start..end, "", self.cursor_col);
        } else if row + 1 < self.lines.len() {
            self.edit_lines(row..row + 2, |buf| {
                let next = buf.lines.remove(row + 1);
                buf.join_line_breaks(row, row + 1);
                buf.lines[row].push_str(&next);
                buf.mark_edited();
            });
        }
    }

    /// Delete the entire current line (Ctrl+Y).
    pub fn delete_current_line(&mut self) {
        self.preferred_visual_col = None;
        self.anchor = None;
        if self.huge.is_some() {
            let (line, col) = self.cursor_pos();
            let range = if line + 1 < self.line_count() {
                ((line, 0), (line + 1, 0))
            } else if line > 0 {
                (
                    (line - 1, self.line_char_len(line - 1)),
                    (line, self.line_char_len(line)),
                )
            } else {
                ((0, 0), (0, self.line_char_len(0)))
            };
            if range.0 != range.1 && self.huge_replace(range.0, range.1, "", false) {
                let line = line.min(self.line_count().saturating_sub(1));
                self.set_cursor(line, col);
            }
            return;
        }
        if self.lines.len() == 1 && self.lines[0].is_empty() {
            return;
        }

        let row = self.cursor_line;
        self.edit_lines(row..row + 1, |buf| {
            if buf.lines.len() == 1 {
                buf.lines[0].clear();
            } else {
                buf.lines.remove(row);
                buf.breaks.remove(row);
            }
            buf.cursor_line = row.min(buf.lines.len() - 1);
            buf.cursor_col = buf.cursor_col.min(buf.line_char_len(buf.cursor_line));
            buf.mark_edited();
        });
    }

    // --- 範囲選択（サクラ互換） ---

    pub fn cursor_pos(&self) -> TextPos {
        (self.cursor_line, self.cursor_col)
    }

    /// 位置を文書内に収める。
    fn clamp_pos(&self, pos: TextPos) -> TextPos {
        let line = pos.0.min(self.line_count().saturating_sub(1));
        (line, pos.1.min(self.line_char_len(line)))
    }

    /// 選択範囲（開始, 終了）。開始 < 終了 のときだけ返す。
    pub fn selection_range(&self) -> Option<(TextPos, TextPos)> {
        let a = self.clamp_pos(self.anchor?);
        let c = self.cursor_pos();
        match a.cmp(&c) {
            std::cmp::Ordering::Less => Some((a, c)),
            std::cmp::Ordering::Greater => Some((c, a)),
            std::cmp::Ordering::Equal => None,
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Shift+移動の前に呼ぶ。選択が無ければ現在位置を起点にする。
    pub fn begin_selection_if_none(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor_pos());
        }
    }

    /// 起点と終点を指定して選択する（カーソルは終点）。
    pub fn select_range(&mut self, start: TextPos, end: TextPos) {
        let start = self.clamp_pos(start);
        let end = self.clamp_pos(end);
        self.anchor = Some(start);
        self.cursor_line = end.0;
        self.cursor_col = end.1;
        self.preferred_visual_col = None;
    }

    pub fn select_all(&mut self) {
        let last = self.line_count().saturating_sub(1);
        let end = (last, self.line_char_len(last));
        self.select_range((0, 0), end);
    }

    /// 1行選択（改行を含む。最終行は行末まで）。
    pub fn select_line(&mut self, line: usize) {
        let line = line.min(self.line_count().saturating_sub(1));
        let (start, end) = self.line_range(line);
        self.select_range(start, end);
    }

    /// 行全体の範囲（次の行があれば改行を含む）。
    pub fn line_range(&self, line: usize) -> (TextPos, TextPos) {
        if line + 1 < self.line_count() {
            ((line, 0), (line + 1, 0))
        } else {
            ((line, 0), (line, self.line_char_len(line)))
        }
    }

    /// 指定位置の単語の範囲（同じ文字種が続く区間）。
    pub fn word_range_at(&self, pos: TextPos) -> (usize, usize) {
        let (line, col) = self.clamp_pos(pos);
        let (base, chars) = self.chars_around(line, col);
        let col = col - base;
        if chars.is_empty() {
            return (base, base);
        }
        let probe = if col < chars.len() { col } else { col - 1 };
        let class = classify_char(chars[probe]);
        let mut start = probe;
        while start > 0 && classify_char(chars[start - 1]) == class {
            start -= 1;
        }
        let mut end = probe + 1;
        while end < chars.len() && classify_char(chars[end]) == class {
            end += 1;
        }
        (base + start, base + end)
    }

    pub fn select_word_at_cursor(&mut self) {
        let line = self.cursor_line;
        let (start, end) = self.word_range_at(self.cursor_pos());
        self.select_range((line, start), (line, end));
    }

    /// 選択範囲にかかる各行の先頭に TAB を足す（outdent なら先頭の TAB 1つ、
    /// または空白4つまでを除く）。終点が行頭なら、その行は含めない。
    /// 選択が無ければ何もせず false。処理後は対象行全体を選択する。
    pub fn indent_selection(&mut self, outdent: bool) -> bool {
        self.rewrite_selected_lines(false, |lines| {
            for line in lines {
                if !outdent {
                    line.insert(0, '\t');
                } else if line.starts_with('\t') {
                    line.remove(0);
                } else {
                    let n = line.bytes().take(4).take_while(|&b| b == b' ').count();
                    line.drain(..n);
                }
            }
        })
    }

    /// 複数行にかかる選択の各行の先頭に空白 1 つを足す（outdent なら先頭の空白 1 つを除く）。
    /// 選択が 1 行に収まるときは何もせず false（サクラの SPACE インデント）。
    pub fn space_indent_selection(&mut self, outdent: bool) -> bool {
        if !self.selection_spans_lines() {
            return false;
        }
        self.rewrite_selected_lines(false, |lines| {
            for line in lines {
                if !outdent {
                    line.insert(0, ' ');
                } else if line.starts_with(' ') {
                    line.remove(0);
                }
            }
        })
    }

    /// 選択が 2 行以上にかかるか（終点が行頭なら、その行は含めない）。
    pub fn selection_spans_lines(&self) -> bool {
        self.selected_line_span()
            .is_some_and(|(first, last, _)| last > first)
    }

    /// 選択範囲にかかる行を並べ替える（desc なら降順）。2 行以上の選択が無ければ false。
    pub fn sort_selected_lines(&mut self, desc: bool) -> bool {
        if !self.selection_spans_lines() {
            return false;
        }
        self.rewrite_selected_lines(false, |lines| {
            if desc {
                lines.sort_by(|a, b| b.cmp(a));
            } else {
                lines.sort();
            }
        })
    }

    /// 選択範囲にかかる各行（選択が無ければ現在行）の行頭（leading）または行末の
    /// 空白（半角・全角の空白と TAB）を除く。
    pub fn trim_line_whitespace(&mut self, leading: bool) -> bool {
        let is_space = |c: char| matches!(c, ' ' | '\t' | '\u{3000}');
        let had_selection = self.has_selection();
        let (line, col) = self.cursor_pos();
        let removed = if leading {
            self.line(line).chars().take_while(|&c| is_space(c)).count()
        } else {
            0
        };
        let done = self.rewrite_selected_lines(true, |lines| {
            for line in lines {
                let kept = if leading {
                    line.trim_start_matches(is_space)
                } else {
                    line.trim_end_matches(is_space)
                };
                if kept.len() != line.len() {
                    *line = kept.to_string();
                }
            }
        });
        if done && !had_selection {
            self.set_cursor(line, col.saturating_sub(removed));
        }
        done
    }

    /// 選択範囲にかかる行（先頭行, 最終行, 選択を残す終点）。終点が行頭なら、その行は含めず、
    /// 選択の終点をその位置のまま残す。選択が無ければ None。
    fn selected_line_span(&self) -> Option<(usize, usize, Option<TextPos>)> {
        let (start, end) = self.selection_range()?;
        let last = if end.1 == 0 && end.0 > start.0 {
            end.0 - 1
        } else {
            end.0
        };
        Some((start.0, last, (end.0 > last).then_some(end)))
    }

    /// 選択範囲にかかる行（選択が無く current_line なら現在行）を edit で書き換え、
    /// 1 回の操作として履歴に残す。edit は行の数を変えない。選択があれば対象行全体を選択し直す。
    /// 対象が無ければ false。
    fn rewrite_selected_lines(
        &mut self,
        current_line: bool,
        edit: impl FnOnce(&mut [String]),
    ) -> bool {
        let (first, last, keep_end, selected) = match self.selected_line_span() {
            Some((first, last, keep_end)) => (first, last, keep_end, true),
            None if current_line => (self.cursor_line, self.cursor_line, None, false),
            None => return false,
        };
        let huge = self.huge.is_some();
        // 巨大ファイルは、書き換えなかったときは選択を変えない
        let rewritten = self.rewrite_lines(first, last, edit);
        if selected && (rewritten || !huge) {
            let new_end = keep_end.unwrap_or((last, self.line_char_len(last)));
            self.select_range((first, 0), new_end);
        }
        true
    }

    /// 行 first..=last を edit で書き換え、1 回の操作として履歴に残す。edit は行の数を変えない
    /// （各行の改行は元の位置に残る）。内容が変わったら true。できなければ理由を `error` に入れる。
    fn rewrite_lines(
        &mut self,
        first: usize,
        last: usize,
        edit: impl FnOnce(&mut [String]),
    ) -> bool {
        if self.huge.is_some() {
            let Some(text) = self.huge_lines_text(first, last) else {
                return false;
            };
            let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            edit(&mut lines);
            let new_text = lines.join("\n");
            let end = (last, self.line_char_len(last));
            return new_text != text && self.huge_replace((first, 0), end, &new_text, false);
        }
        let mut lines = self.lines[first..=last].to_vec();
        edit(&mut lines);
        if lines[..] == self.lines[first..=last] {
            return false;
        }
        self.edit_lines(first..last + 1, |buf| {
            for (dst, src) in buf.lines[first..=last].iter_mut().zip(lines) {
                *dst = src;
            }
            buf.mark_edited();
        });
        true
    }

    /// 巨大ファイルの行 first..=last の文字列。書き直せない範囲なら理由を `error` に入れて None。
    fn huge_lines_text(&mut self, first: usize, last: usize) -> Option<String> {
        if !self.check_huge_lines_readable(first, last) {
            return None;
        }
        let end = (last, self.line_char_len(last));
        let text = self.text_in_range((first, 0), end);
        if (last > first || end.1 > 0) && text.is_empty() {
            self.error = Some("選択範囲が大きすぎます".to_string());
            return None;
        }
        Some(text)
    }

    /// 選択範囲にかかる行（選択が無ければ現在行）を 1 行下（down でなければ上）へ移す。
    /// カーソルと選択は行と一緒に動かす。文書の端で動かせなければ false。
    pub fn move_selected_lines(&mut self, down: bool) -> bool {
        let (first, last) = match self.selected_line_span() {
            Some((first, last, _)) => (first, last),
            None => (self.cursor_line, self.cursor_line),
        };
        let count = self.line_count();
        if (down && last + 1 >= count) || (!down && first == 0) {
            return false;
        }
        let cursor = self.cursor_pos();
        let anchor = self.anchor.map(|pos| self.clamp_pos(pos));
        if down {
            self.rewrite_lines(first, last + 1, |lines| lines.rotate_right(1));
        } else {
            self.rewrite_lines(first - 1, last, |lines| lines.rotate_left(1));
        }
        if self.error.is_some() {
            return true;
        }
        let shift = |(line, col): TextPos| {
            if !down {
                (line - 1, col)
            } else if line + 1 < count {
                (line + 1, col)
            } else {
                // 選択の終点が次の行の行頭で、その行が文書の最後へ来た
                (count - 1, usize::MAX)
            }
        };
        let (line, col) = shift(cursor);
        self.set_cursor(line, col);
        self.anchor = anchor.map(|pos| self.clamp_pos(shift(pos)));
        true
    }

    /// 選択範囲にかかる行のうち、すぐ上の行と同じ内容の行を除く。除いた行数を返す。
    /// 2 行以上の選択が無ければ None。できなければ理由を `error` に入れて 0 を返す。
    pub fn remove_duplicate_lines(&mut self) -> Option<usize> {
        let (first, last, keep_end) = self.selected_line_span().filter(|span| span.1 > span.0)?;
        let removed = if self.huge.is_some() {
            let Some(text) = self.huge_lines_text(first, last) else {
                return Some(0);
            };
            let mut lines: Vec<&str> = text.split('\n').collect();
            let before = lines.len();
            lines.dedup();
            let removed = before - lines.len();
            let end = (last, self.line_char_len(last));
            if removed == 0 || !self.huge_replace((first, 0), end, &lines.join("\n"), false) {
                return Some(0);
            }
            removed
        } else {
            let mut lines = Vec::new();
            let mut breaks = Vec::new();
            for i in first..=last {
                if i == first || self.lines[i] != self.lines[i - 1] {
                    lines.push(self.lines[i].clone());
                    breaks.push(self.breaks[i]);
                }
            }
            let removed = last + 1 - first - lines.len();
            if removed == 0 {
                return Some(0);
            }
            self.edit_lines(first..last + 1, |buf| {
                buf.anchor = None;
                buf.lines.splice(first..=last, lines);
                buf.breaks.splice(first..=last, breaks);
                // 行が減るので、カーソルは残った行に置く
                buf.cursor_line = first;
                buf.cursor_col = 0;
                buf.mark_edited();
            });
            removed
        };
        let last = last - removed;
        let end = match keep_end {
            Some(_) => (last + 1, 0),
            None => (last, self.line_char_len(last)),
        };
        self.select_range((first, 0), end);
        Some(removed)
    }

    /// 選択範囲にかかる行（選択が無ければ現在行）の TAB を、画面の表示と同じ空白 4 つに変える。
    pub fn tabs_to_spaces(&mut self) {
        let had_selection = self.has_selection();
        let (line, col) = self.cursor_pos();
        let tabs = if had_selection {
            0
        } else {
            let before = self.text_in_range((line, 0), (line, col));
            before.matches('\t').count()
        };
        let revision = self.revision;
        self.rewrite_selected_lines(true, |lines| {
            for line in lines {
                if line.contains('\t') {
                    *line = expand_tabs_for_display(line);
                }
            }
        });
        if !had_selection && self.revision != revision {
            self.set_cursor(line, col + tabs * 3);
        }
    }

    /// 巨大ファイルの行 first..=last を文字列にして書き直しても、文字が失われないか。
    /// 失われるなら理由を `error` に入れて false（大きすぎる・索引が届いていない範囲は後の処理で断る）。
    fn check_huge_lines_readable(&mut self, first: usize, last: usize) -> bool {
        let end = (last, self.line_char_len(last));
        if self.check_copy((first, 0), end).is_err() {
            return true;
        }
        let Some(h) = &self.huge else {
            return true;
        };
        let range = h.pos_to_offset(first, 0).zip(h.pos_to_offset(end.0, end.1));
        match range.map_or(Ok(()), |(a, b)| h.check_readable(a, b)) {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(e.to_string());
                false
            }
        }
    }

    /// 指定範囲をコピー・切り取りできるか。巨大ファイルで上限を超えるか、索引が届いていなければ理由を返す。
    pub fn check_copy(&self, start: TextPos, end: TextPos) -> Result<(), String> {
        let Some(h) = &self.huge else {
            return Ok(());
        };
        let (start, end) = (self.clamp_pos(start), self.clamp_pos(end));
        match (
            h.pos_to_offset(start.0, start.1),
            h.pos_to_offset(end.0, end.1),
        ) {
            (Some(a), Some(b)) if b.saturating_sub(a) <= CLIPBOARD_LIMIT => Ok(()),
            (Some(_), Some(_)) => Err(format!(
                "範囲が {}MB を超えるため、コピー・切り取りできません",
                CLIPBOARD_LIMIT >> 20
            )),
            _ => Err("索引作成中のため、まだこの範囲はコピー・切り取りできません".to_string()),
        }
    }

    /// 指定範囲の文字列（行の区切りは \n）。巨大ファイルで `check_copy` がエラーになる範囲なら空。
    pub fn text_in_range(&self, start: TextPos, end: TextPos) -> String {
        let (start, end) = (self.clamp_pos(start), self.clamp_pos(end));
        if let Some(h) = &self.huge {
            let (Some(a), Some(b)) = (
                h.pos_to_offset(start.0, start.1),
                h.pos_to_offset(end.0, end.1),
            ) else {
                return String::new();
            };
            return h.text_between(a, b, CLIPBOARD_LIMIT).unwrap_or_default();
        }
        if start.0 == end.0 {
            let line = &self.lines[start.0];
            let a = char_to_byte_idx(line, start.1);
            let b = char_to_byte_idx(line, end.1);
            return line[a..b].to_string();
        }
        let mut out = String::new();
        let first = &self.lines[start.0];
        out.push_str(&first[char_to_byte_idx(first, start.1)..]);
        for line in &self.lines[start.0 + 1..end.0] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        let last = &self.lines[end.0];
        out.push_str(&last[..char_to_byte_idx(last, end.1)]);
        out
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection_range()
            .map(|(start, end)| self.text_in_range(start, end))
    }

    /// 範囲を削除してカーソルを開始位置へ置く（アンドゥ記録なし）。
    fn delete_range_internal(&mut self, start: TextPos, end: TextPos) {
        let (start, end) = (self.clamp_pos(start), self.clamp_pos(end));
        if start >= end {
            return;
        }
        let tail = {
            let last = &self.lines[end.0];
            last[char_to_byte_idx(last, end.1)..].to_string()
        };
        let head_end = char_to_byte_idx(&self.lines[start.0], start.1);
        self.lines[start.0].truncate(head_end);
        self.lines[start.0].push_str(&tail);
        if end.0 > start.0 {
            self.lines.drain(start.0 + 1..=end.0);
            self.join_line_breaks(start.0, end.0);
        }
        self.cursor_line = start.0;
        self.cursor_col = start.1;
        self.preferred_visual_col = None;
        self.mark_edited();
    }

    /// 選択範囲を削除する（アンドゥ記録なし）。選択が無ければ起点だけ消す。
    fn delete_selection_internal(&mut self) -> bool {
        let range = self.selection_range();
        self.anchor = None;
        match range {
            Some((start, end)) => {
                self.delete_range_internal(start, end);
                true
            }
            None => false,
        }
    }

    /// 選択範囲を削除する。削除したら true。
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            self.anchor = None;
            return false;
        };
        if self.huge.is_some() {
            return self.huge_replace(start, end, "", false);
        }
        self.edit_lines(start.0..end.0 + 1, |buf| {
            buf.anchor = None;
            buf.delete_range_internal(start, end);
        });
        true
    }

    /// 範囲を削除する（アンドゥ記録あり）。削除した文字列を返す。
    pub fn delete_range(&mut self, start: TextPos, end: TextPos) -> Option<String> {
        let (start, end) = (self.clamp_pos(start), self.clamp_pos(end));
        if start >= end {
            return None;
        }
        let text = self.text_in_range(start, end);
        if self.huge.is_some() {
            return self.huge_replace(start, end, "", false).then_some(text);
        }
        self.edit_lines(start.0..end.0 + 1, |buf| {
            buf.anchor = None;
            buf.delete_range_internal(start, end);
        });
        Some(text)
    }

    /// カーソル行を下に複製する（サクラの「行の二重化」）。
    pub fn duplicate_line(&mut self) {
        if self.huge.is_some() {
            let (line, col) = self.cursor_pos();
            if !self.check_huge_lines_readable(line, line) {
                return;
            }
            let text = format!("\n{}", self.line(line));
            let end = (line, self.line_char_len(line));
            if self.huge_replace(end, end, &text, false) {
                self.set_cursor(line + 1, col);
            }
            return;
        }
        let next = self.cursor_line + 1;
        // 元の行の直後の改行も更新するので、その行を履歴に含める。
        self.edit_lines(next - 1..next, |buf| {
            buf.anchor = None;
            let line = buf.lines[buf.cursor_line].clone();
            buf.lines.insert(next, line);
            buf.insert_line_break(next - 1);
            buf.cursor_line = next;
            buf.cursor_col = buf.cursor_col.min(buf.line_char_len(next));
            buf.mark_edited();
        });
    }

    /// 指定行の選択部分（開始文字位置, 終了文字位置, 行末の改行も選択されているか）。
    pub fn line_selection(&self, line: usize) -> Option<(usize, usize, bool)> {
        Self::line_selection_in(self.selection_range(), line, || self.line_char_len(line))
    }

    /// `line_selection` を、先に求めた `selection_range()` で計算する（描画で行ごとに範囲を求め直さない）。
    /// `line_len` は選択の途中の行でだけ呼ぶ、その行の文字数。
    pub fn line_selection_in(
        range: Option<(TextPos, TextPos)>,
        line: usize,
        line_len: impl FnOnce() -> usize,
    ) -> Option<(usize, usize, bool)> {
        let (start, end) = range?;
        if line < start.0 || line > end.0 {
            return None;
        }
        let from = if line == start.0 { start.1 } else { 0 };
        let to = if line == end.0 { end.1 } else { line_len() };
        Some((from, to, line < end.0))
    }
}

/// 1 行目（最初の改行まで）の文字数。
fn first_line_chars(text: &str) -> usize {
    normalize_newlines(text)
        .split('\n')
        .next()
        .map_or(0, |s| s.chars().count())
}
