//! 対になる括弧の検索。同じ種類の括弧の入れ子だけを数え、文字列やコメントの中かは区別しない。

use super::{TextBuffer, TextPos};

/// 巨大ファイルで一度に読む文字数。
const HUGE_CHUNK: usize = 64 * 1024;

/// 対にする括弧。`<>` は比較演算子や `->` と区別できないので含めない。
const PAIRS: [(char, char); 14] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('（', '）'),
    ('［', '］'),
    ('｛', '｝'),
    ('「', '」'),
    ('『', '』'),
    ('【', '】'),
    ('〈', '〉'),
    ('《', '》'),
    ('〔', '〕'),
    ('＜', '＞'),
    ('｢', '｣'),
];

/// 括弧なら (対の文字, 後ろへ探すか)。
fn partner(c: char) -> Option<(char, bool)> {
    PAIRS.iter().find_map(|&(open, close)| {
        if c == open {
            Some((close, true))
        } else if c == close {
            Some((open, false))
        } else {
            None
        }
    })
}

/// 探している括弧の入れ子の深さと、残りの文字数。
struct Scan {
    own: char,
    partner: char,
    depth: usize,
    budget: usize,
}

impl Scan {
    /// 文字を順に見て、対の括弧が何番目かを返す。上限を超えたら Err。
    fn feed(&mut self, chars: impl Iterator<Item = char>) -> Result<Option<usize>, ()> {
        for (i, c) in chars.enumerate() {
            self.budget = self.budget.checked_sub(1).ok_or(())?;
            if c == self.own {
                self.depth += 1;
            } else if c == self.partner {
                if self.depth == 0 {
                    return Ok(Some(i));
                }
                self.depth -= 1;
            }
        }
        Ok(None)
    }
}

impl TextBuffer {
    /// カーソルの直後（無ければ直前）の括弧と、その対の位置。`limit` 文字まで探して見つからなければ None。
    pub fn bracket_pair_at_cursor(&self, limit: usize) -> Option<(TextPos, TextPos)> {
        let (line, col) = self.cursor_pos();
        let from = col.saturating_sub(1);
        let around = self.line_segment(line, from, 2);
        let around: Vec<char> = around.chars().collect();
        let (at, own, (partner, forward)) = [col, from].into_iter().find_map(|at| {
            let own = *around.get(at - from)?;
            Some((at, own, partner(own)?))
        })?;
        let scan = Scan {
            own,
            partner,
            depth: 0,
            budget: limit,
        };
        let found = if forward {
            self.find_bracket_after((line, at + 1), scan)
        } else {
            self.find_bracket_before((line, at), scan)
        }?;
        Some(((line, at), found))
    }

    fn find_bracket_after(&self, start: TextPos, mut scan: Scan) -> Option<TextPos> {
        let chunk = if self.is_huge() {
            HUGE_CHUNK
        } else {
            usize::MAX
        };
        let mut from = start.1;
        for line in start.0..self.line_count() {
            loop {
                let text = self.line_segment(line, from, chunk);
                if let Some(i) = scan.feed(text.chars()).ok()? {
                    return Some((line, from + i));
                }
                if !self.is_huge() || text.chars().count() < chunk {
                    break;
                }
                from += chunk;
            }
            // 空行だけが続いても上限で止める
            scan.budget = scan.budget.checked_sub(1)?;
            from = 0;
        }
        None
    }

    fn find_bracket_before(&self, end: TextPos, mut scan: Scan) -> Option<TextPos> {
        let mut to = end.1;
        for line in (0..=end.0).rev() {
            if line != end.0 {
                to = self.line_char_len(line);
            }
            while to > 0 {
                let from = if self.is_huge() {
                    to.saturating_sub(HUGE_CHUNK)
                } else {
                    0
                };
                let text = self.line_segment(line, from, to - from);
                if let Some(i) = scan.feed(text.chars().rev()).ok()? {
                    return Some((line, to - 1 - i));
                }
                to = from;
            }
            scan.budget = scan.budget.checked_sub(1)?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(buf: &mut TextBuffer, line: usize, col: usize) -> Option<(TextPos, TextPos)> {
        buf.set_cursor(line, col);
        buf.bracket_pair_at_cursor(usize::MAX)
    }

    #[test]
    fn finds_nested_brackets_across_lines_in_both_directions() {
        let mut buf = TextBuffer::from_text("fn 関数(a[0]) {\n  if (x) { y }\n\n}");
        assert_eq!(pair(&mut buf, 0, 5), Some(((0, 5), (0, 10))));
        assert_eq!(pair(&mut buf, 0, 12), Some(((0, 12), (3, 0))));
        assert_eq!(pair(&mut buf, 3, 0), Some(((3, 0), (0, 12))));
        // カーソルの直前の括弧も対象。直後の括弧を優先する
        assert_eq!(pair(&mut buf, 3, 1), Some(((3, 0), (0, 12))));
        assert_eq!(pair(&mut buf, 0, 10), Some(((0, 10), (0, 5))));
        assert_eq!(pair(&mut buf, 0, 1), None);
    }

    #[test]
    fn supports_japanese_brackets_and_ignores_other_kinds() {
        let mut buf = TextBuffer::from_text("「あ『い』（」");
        assert_eq!(pair(&mut buf, 0, 0), Some(((0, 0), (0, 6))));
        assert_eq!(pair(&mut buf, 0, 4), Some(((0, 4), (0, 2))));
        // 対の無い括弧
        assert_eq!(pair(&mut buf, 0, 5), None);
        let mut buf = TextBuffer::from_text("a < b > c");
        assert_eq!(pair(&mut buf, 0, 2), None);
    }

    #[test]
    fn stops_at_the_limit() {
        let mut buf = TextBuffer::from_text(&format!("({}\n\n\n)", "x".repeat(10)));
        buf.set_cursor(0, 0);
        assert_eq!(buf.bracket_pair_at_cursor(13), None);
        assert_eq!(buf.bracket_pair_at_cursor(14), Some(((0, 0), (3, 0))));
        buf.set_cursor(3, 0);
        assert_eq!(buf.bracket_pair_at_cursor(5), None);
        assert_eq!(buf.bracket_pair_at_cursor(100), Some(((3, 0), (0, 0))));
    }

    #[test]
    fn huge_long_line_is_scanned_in_chunks() {
        let dir = std::env::temp_dir().join(format!("vz-bracket-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("long.txt");
        let len = HUGE_CHUNK * 2 + 10;
        std::fs::write(&path, format!("({}\n)", "あ".repeat(len))).unwrap();
        let mut buf = TextBuffer::open_huge(&path).unwrap();
        while buf.huge().is_some_and(|h| h.is_indexing()) {
            buf.poll();
            std::thread::yield_now();
        }
        buf.poll();
        assert_eq!(pair(&mut buf, 0, 0), Some(((0, 0), (1, 0))));
        assert_eq!(pair(&mut buf, 1, 0), Some(((1, 0), (0, 0))));
        drop(buf);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
