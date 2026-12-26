//! 改行をまたぐ照合とハイライト。

use super::{char_to_byte_idx, MatchIndex, SearchPattern, TextBuffer, TextPos, TextRange};
use crate::buffer::LineBreak;
use std::sync::atomic::{AtomicBool, Ordering};

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(memchr::memchr_iter(b'\n', text.as_bytes()).map(|i| i + 1))
        .collect()
}

/// 行を改行（\n）でつないだ本文と、各行の先頭のバイト位置。改行をまたぐ照合に使う。
/// バッファが版ごとに 1 つ持ち、検索・置換・ハイライトで使い回す（`TextBuffer::joined_text`）。
pub struct JoinedText {
    text: String,
    starts: Vec<usize>,
}

impl JoinedText {
    pub(crate) fn new(lines: &[String]) -> Self {
        let text = lines.join("\n");
        let starts = line_starts(&text);
        Self { text, starts }
    }

    /// つないだ本文。
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn line_count(&self) -> usize {
        self.starts.len()
    }

    fn line_at(&self, byte: usize) -> usize {
        self.starts.partition_point(|&start| start <= byte) - 1
    }

    fn pos_at(&self, byte: usize) -> TextPos {
        let line = self.line_at(byte);
        (line, self.text[self.starts[line]..byte].chars().count())
    }

    fn byte_at(&self, lines: &[String], (line, col): TextPos) -> usize {
        self.starts[line] + char_to_byte_idx(&lines[line], col)
    }
}

impl SearchPattern {
    pub(super) fn find_multiline(
        &self,
        buf: &TextBuffer,
        up: bool,
        wrap: bool,
    ) -> Option<TextRange> {
        if buf.is_huge() {
            return None;
        }
        let doc = buf.joined_text();
        let cursor = buf.cursor_pos();
        let (start, end) = buf.selection_range().unwrap_or((cursor, cursor));
        let origin = doc.byte_at(&buf.lines, if up { start } else { end });
        let skip_empty = start == end && buf.anchor == Some(cursor);
        let is_candidate = |hit: &regex::Match<'_>| {
            !(skip_empty && hit.is_empty() && hit.start() == origin)
                && if up {
                    hit.end() <= origin
                } else {
                    hit.start() >= origin
                }
        };
        let mut matches = self.regex.find_iter(&doc.text);
        let hit = if up {
            let mut previous = None;
            let mut last = None;
            for hit in matches {
                if hit.end() > origin && previous.is_some() {
                    break;
                }
                if is_candidate(&hit) {
                    previous = Some(hit);
                }
                last = Some(hit);
            }
            previous.or(if wrap { last } else { None })
        } else {
            let first = matches.next()?;
            if is_candidate(&first) {
                Some(first)
            } else {
                matches
                    .find(is_candidate)
                    .or(if wrap { Some(first) } else { None })
            }
        }?;
        Some((doc.pos_at(hit.start()), doc.pos_at(hit.end())))
    }

    pub fn replacement_for_range(
        &self,
        buf: &TextBuffer,
        (start, end): TextRange,
        replacement: &str,
    ) -> Option<String> {
        if buf.is_huge() {
            return None;
        }
        let doc = buf.joined_text();
        let from = doc.byte_at(&buf.lines, start);
        let to = doc.byte_at(&buf.lines, end);
        let captures = self.regex.captures_at(&doc.text, from)?;
        let hit = captures.get(0)?;
        if hit.range() != (from..to) {
            return None;
        }
        if self.expand_captures {
            let mut output = String::new();
            captures.expand(replacement, &mut output);
            Some(output)
        } else {
            Some(replacement.to_owned())
        }
    }

    pub(super) fn multiline_matching_lines(&self, lines: &[String]) -> Vec<usize> {
        let doc = JoinedText::new(lines);
        let mut rows = Vec::new();
        for hit in self.regex.find_iter(&doc.text) {
            let first = doc.line_at(hit.start());
            let last = doc.line_at(hit.end().saturating_sub(1).max(hit.start()));
            let first = rows
                .last()
                .map_or(first, |&previous| first.max(previous + 1));
            rows.extend(first..=last);
        }
        rows
    }

    pub(super) fn replace_all_multiline(
        &self,
        buf: &mut TextBuffer,
        scope: Option<TextRange>,
        replacement: &str,
    ) -> usize {
        let doc = buf.joined_text();
        let (from, to) = scope.map_or((0, doc.text.len()), |(start, end)| {
            (doc.byte_at(&buf.lines, start), doc.byte_at(&buf.lines, end))
        });
        let expand = self.expand_captures && replacement.contains('$');
        let mut output = String::new();
        let mut breaks = Vec::new();
        let mut copied = 0;
        let mut count = 0;
        let mut expanded = String::new();
        let original_breaks = buf.search_line_breaks();
        let append_original = |output: &mut String, breaks: &mut Vec<LineBreak>, from, to| {
            output.push_str(&doc.text[from..to]);
            breaks.extend_from_slice(&original_breaks[doc.line_at(from)..doc.line_at(to)]);
        };
        for hit in self.regex.find_iter(&doc.text) {
            if hit.start() < from {
                continue;
            }
            if hit.end() > to {
                break;
            }
            count += 1;
            let replacement = if expand {
                let Some(captures) = self.regex.captures_at(&doc.text, hit.start()) else {
                    continue;
                };
                expanded.clear();
                captures.expand(replacement, &mut expanded);
                expanded.as_str()
            } else {
                replacement
            };
            if hit.as_str() == replacement {
                continue;
            }
            append_original(&mut output, &mut breaks, copied, hit.start());
            output.push_str(replacement);
            let new_breaks = memchr::memchr_iter(b'\n', replacement.as_bytes()).count();
            breaks.resize(breaks.len() + new_breaks, LineBreak::Default);
            copied = hit.end();
        }
        if copied != 0 || !output.is_empty() {
            append_original(&mut output, &mut breaks, copied, doc.text.len());
            breaks.push(LineBreak::Default);
            drop(doc);
            buf.apply_search_replacement(output.split('\n').map(str::to_owned).collect(), breaks);
        }
        count
    }
}

/// 照合済みの本文を 1 バイトにつき 1 ビットで持つ。密な一致でもサイズは本文に比例する。
pub struct MultilineHighlights {
    starts: Vec<usize>,
    bits: Vec<u64>,
    /// 一致の先頭のバイト（1 バイトにつき 1 ビット。空一致も含む）
    hit_starts: Vec<u64>,
    index: MatchIndex,
}

impl MultilineHighlights {
    pub fn build(pattern: &SearchPattern, text: &str, cancelled: &AtomicBool) -> Option<Self> {
        let mut bits = Vec::new();
        let mut starts = Vec::new();
        let mut hit_starts = Vec::new();
        let mut index = MatchIndex::default();
        let mut row = 0;
        for hit in pattern.regex.find_iter(text) {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if starts.is_empty() {
                starts = line_starts(text);
                // 本文の末尾の空一致も入るよう 1 ビット多く取る
                hit_starts.resize(text.len() / 64 + 1, 0);
            }
            while starts.get(row + 1).is_some_and(|&s| s <= hit.start()) {
                row += 1;
            }
            index.push(row);
            hit_starts[hit.start() / 64] |= 1u64 << (hit.start() % 64);
            if hit.is_empty() {
                continue;
            }
            if bits.is_empty() {
                bits.resize(text.len().div_ceil(64), 0);
            }
            let start = hit.start() / 64;
            let end = (hit.end() - 1) / 64;
            let leading = u64::MAX << (hit.start() % 64);
            let trailing = u64::MAX >> (63 - (hit.end() - 1) % 64);
            if start == end {
                bits[start] |= leading & trailing;
            } else {
                bits[start] |= leading;
                bits[start + 1..end].fill(u64::MAX);
                bits[end] |= trailing;
            }
        }
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        Some(Self {
            starts,
            bits,
            hit_starts,
            index,
        })
    }

    pub fn index(&self) -> &MatchIndex {
        &self.index
    }

    /// 範囲がちょうど一致なら、先頭から何件目か（1 始まり）。`buf` は照合した本文と同じ版。
    pub fn hit_number(
        &self,
        pattern: &SearchPattern,
        buf: &TextBuffer,
        range: TextRange,
    ) -> Option<usize> {
        let (row, col) = range.0;
        let line_start = *self.starts.get(row)?;
        let byte = line_start + char_to_byte_idx(&buf.line(row), col);
        let is_start = |byte: usize| {
            self.hit_starts
                .get(byte / 64)
                .is_some_and(|bits| bits & (1 << (byte % 64)) != 0)
        };
        // 一致の先頭でなければ、終端を調べる照合（本文の先まで探しうる）をしない
        if !is_start(byte) {
            return None;
        }
        pattern.replacement_for_range(buf, range, "")?;
        let nth = (line_start..=byte).filter(|&b| is_start(b)).count();
        Some(self.index.before_row(row)? + nth)
    }

    /// 表示行の一部に対応する、表示行の先頭からのバイト範囲を返す。
    pub fn ranges(&self, line: usize, offset: usize, text: &str) -> Vec<(usize, usize)> {
        let Some(&start) = self.starts.get(line) else {
            return Vec::new();
        };
        let start = start + offset;
        let mut ranges = Vec::new();
        let mut run = None;
        for (i, _) in text.char_indices() {
            let byte = start + i;
            if self
                .bits
                .get(byte / 64)
                .is_some_and(|bits| bits & (1 << (byte % 64)) != 0)
            {
                run.get_or_insert(i);
            } else if let Some(from) = run.take() {
                ranges.push((from, i));
            }
        }
        if let Some(from) = run {
            ranges.push((from, text.len()));
        }
        ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchOptions;
    use std::sync::Arc;

    /// つないだ本文は同じ版の間は使い回し、編集・Undo・置換のたびに作り直す（古い内容で探さない）
    #[test]
    fn joined_text_is_reused_until_the_text_changes() {
        let options = SearchOptions {
            multiline: true,
            ..Default::default()
        };
        let pattern = SearchPattern::new("b\nc", &options).unwrap();
        let mut buf = TextBuffer::from_text("a\nb\nc");
        let first = buf.joined_text();
        assert!(Arc::ptr_eq(&first, &buf.joined_text()));
        assert_eq!(first.text(), "a\nb\nc");
        assert_eq!(pattern.find(&buf, false, false), Some(((1, 0), (2, 1))));
        buf.set_cursor(1, 0);
        buf.insert_text("x");
        assert_eq!(buf.joined_text().text(), "a\nxb\nc");
        assert_eq!(pattern.find(&buf, false, true), Some(((1, 1), (2, 1))));
        buf.set_cursor(2, 1);
        buf.insert_text("\nb");
        assert_eq!(buf.joined_text().text(), "a\nxb\nc\nb");
        assert!(buf.undo());
        assert_eq!(buf.joined_text().text(), "a\nxb\nc");
        assert!(buf.undo());
        assert_eq!(buf.joined_text().text(), "a\nb\nc");
        assert_eq!(pattern.replace_all(&mut buf, None, "y\nz"), 1);
        assert_eq!(buf.joined_text().text(), "a\ny\nz");
        assert_eq!(pattern.find(&buf, false, true), None);
        // 外から持っている古い本文は、作り直しても変わらない
        assert_eq!(first.text(), "a\nb\nc");
    }

    #[test]
    fn multiline_find_wraps_across_unicode_rows() {
        let mut buf = TextBuffer::from_text("前猫\r\n犬\n前猫\r犬");
        let pattern = SearchPattern::new(
            "猫\r\n犬",
            &SearchOptions {
                multiline: true,
                ..Default::default()
            },
        )
        .unwrap();
        let first = ((0, 1), (1, 1));
        let last = ((2, 1), (3, 1));
        assert_eq!(pattern.find(&buf, false, false), Some(first));
        assert_eq!(pattern.find(&buf, true, true), Some(last));
        buf.select_range(last.0, last.1);
        assert_eq!(pattern.find(&buf, true, false), Some(first));
        assert_eq!(pattern.find(&buf, false, true), Some(first));
        assert_eq!(pattern.matching_lines(buf.text_lines()), [0, 1, 2, 3]);
    }

    #[test]
    fn scoped_multiline_replacement_preserves_unmatched_line_breaks() {
        let original = "left\r\nfoo\nbar\rright\r\nfoo\nbar";
        let mut buf = TextBuffer::from_text(original);
        let pattern = SearchPattern::new(
            "foo\n(bar)",
            &SearchOptions {
                multiline: true,
                regex: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            pattern.replace_all(&mut buf, Some(((1, 0), (3, 0))), "$1\nnew"),
            1
        );
        let mut output = Vec::new();
        buf.write_text(&mut output).unwrap();
        assert_eq!(output, b"left\r\nbar\nnew\rright\r\nfoo\nbar");
        assert!(buf.undo());
        output.clear();
        buf.write_text(&mut output).unwrap();
        assert_eq!(output, original.as_bytes());
        assert!(!buf.can_undo());
    }

    #[test]
    fn multiline_highlight_projects_byte_ranges_across_words() {
        let text = format!("{}猫\n犬鳥", "x".repeat(63));
        let pattern = SearchPattern::new(
            "猫\n犬",
            &SearchOptions {
                multiline: true,
                ..Default::default()
            },
        )
        .unwrap();
        let active = AtomicBool::new(false);
        let cache = MultilineHighlights::build(&pattern, &text, &active).unwrap();
        assert_eq!(cache.ranges(0, 62, "x猫"), [(1, 4)]);
        assert_eq!(cache.ranges(1, 0, "犬鳥"), [(0, 3)]);
        assert!(cache.ranges(1, 3, "鳥").is_empty());
        active.store(true, Ordering::Relaxed);
        assert!(MultilineHighlights::build(&pattern, &text, &active).is_none());
    }
}
