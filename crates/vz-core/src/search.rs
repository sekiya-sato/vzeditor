//! エディターと Grep で共有する検索・置換。

mod count;
mod multiline;

pub use count::{LineCounter, MatchIndex};
pub use multiline::{JoinedText, MultilineHighlights};

use crate::buffer::{char_to_byte_idx, normalize_newlines, TextBuffer, TextPos};
use regex::{Regex, RegexBuilder};

pub type TextRange = (TextPos, TextPos);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub multiline: bool,
}

#[derive(Clone)]
pub struct SearchPattern {
    regex: Regex,
    expand_captures: bool,
    case_insensitive: bool,
    multiline: bool,
}

impl SearchPattern {
    pub fn new(query: &str, options: &SearchOptions) -> Result<Self, String> {
        if query.is_empty() {
            return Err("検索条件を入力してください".into());
        }
        let query = normalize_newlines(query);
        let mut pattern = if options.regex {
            query.into_owned()
        } else {
            regex::escape(&query)
        };
        if options.whole_word {
            pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
        }
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!options.case_sensitive)
            .multi_line(options.multiline)
            .build()
            .map_err(|err| format!("正規表現エラー: {err}"))?;
        Ok(Self {
            regex,
            expand_captures: options.regex,
            case_insensitive: !options.case_sensitive,
            multiline: options.multiline,
        })
    }

    /// 組み立てた正規表現（巨大ファイルの検索でバイト列用の正規表現を作るのに使う）。
    pub fn regex_source(&self) -> &str {
        self.regex.as_str()
    }

    pub fn case_insensitive(&self) -> bool {
        self.case_insensitive
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// 置換文字列の $1 などを展開するか（正規表現のとき）。
    pub fn expands_captures(&self) -> bool {
        self.expand_captures
    }

    pub fn matches<'a>(&self, line: &'a str) -> regex::Matches<'_, 'a> {
        self.regex.find_iter(line)
    }

    pub fn is_match(&self, line: &str) -> bool {
        self.regex.is_match(line)
    }

    /// 一致する行の番号（昇順）。
    pub fn matching_lines(&self, lines: &[String]) -> Vec<usize> {
        if self.multiline {
            return self.multiline_matching_lines(lines);
        }
        lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| self.regex.is_match(line).then_some(i))
            .collect()
    }

    pub fn find(&self, buf: &TextBuffer, up: bool, wrap: bool) -> Option<TextRange> {
        if self.multiline {
            return self.find_multiline(buf, up, wrap);
        }
        let cursor = buf.cursor_pos();
        let (start, end) = buf.selection_range().unwrap_or((cursor, cursor));
        let origin = if up { start } else { end };
        let skip_origin = start == end && buf.anchor == Some(origin);
        let boundary = char_to_byte_idx(&buf.line(origin.0), origin.1);
        let find_line = |line: usize, wrapped: bool| {
            let text = buf.line(line);
            let text = text.as_ref();
            let candidates = self.regex.find_iter(text).filter(|hit| {
                if line != origin.0 || wrapped {
                    return true;
                }
                if skip_origin && hit.is_empty() && hit.start() == boundary {
                    return false;
                }
                if up {
                    hit.end() <= boundary
                } else {
                    hit.start() >= boundary
                }
            });
            let hit = if up {
                candidates.last()
            } else {
                candidates.into_iter().next()
            }?;
            Some((
                (line, text[..hit.start()].chars().count()),
                (line, text[..hit.end()].chars().count()),
            ))
        };
        let len = buf.line_count();
        if up {
            (0..=origin.0)
                .rev()
                .find_map(|line| find_line(line, false))
                .or_else(|| {
                    wrap.then(|| (origin.0..len).rev().find_map(|line| find_line(line, true)))
                        .flatten()
                })
        } else {
            (origin.0..len)
                .find_map(|line| find_line(line, false))
                .or_else(|| {
                    wrap.then(|| (0..=origin.0).find_map(|line| find_line(line, true)))
                        .flatten()
                })
        }
    }

    pub fn replacement_for(
        &self,
        line: &str,
        from: usize,
        to: usize,
        replacement: &str,
    ) -> Option<String> {
        let from = char_to_byte_idx(line, from);
        let to = char_to_byte_idx(line, to);
        let captures = self.regex.captures_at(line, from)?;
        let hit = captures.get(0)?;
        if (hit.start(), hit.end()) != (from, to) {
            return None;
        }
        let mut output = String::new();
        if self.expand_captures {
            captures.expand(replacement, &mut output);
        } else {
            output.push_str(replacement);
        }
        Some(output)
    }

    /// 範囲だけを対象とし、アンカーや単語境界は元の行で判定する。
    pub fn replace_all(
        &self,
        buf: &mut TextBuffer,
        scope: Option<TextRange>,
        replacement: &str,
    ) -> usize {
        let replacement = normalize_newlines(replacement);
        if buf.is_huge() {
            // 巨大ファイルは別の経路（作業ファイルへの書き出し）で置換する
            return 0;
        }
        if self.multiline {
            return self.replace_all_multiline(buf, scope, &replacement);
        }
        let last = buf.lines.len() - 1;
        let (start, end) = scope.unwrap_or(((0, 0), (last, buf.line_char_len(last))));
        // regex クレートの replacen と同じく、$ を含まない置換文字列は captures を使わない速い経路にする
        let expand = self.expand_captures && replacement.contains('$');
        let mut count = 0;
        // 変わった行だけを（行番号, 置換後）として集め、1 件もなければ文書に触れない
        let mut changed: Vec<(usize, String)> = Vec::new();
        for (i, line) in buf.lines.iter().enumerate() {
            if i < start.0 || i > end.0 || (i == end.0 && end.1 == 0 && start.0 != end.0) {
                continue;
            }
            let from = if i == start.0 {
                char_to_byte_idx(line, start.1)
            } else {
                0
            };
            let to = if i == end.0 {
                char_to_byte_idx(line, end.1)
            } else {
                line.len()
            };
            let before = count;
            let mut replaced = String::new();
            let mut copied = 0;
            let mut push = |start: usize, end: usize, replaced: &mut String| {
                replaced.push_str(&line[copied..start]);
                copied = end;
                count += 1;
            };
            if expand {
                for captures in self.regex.captures_iter(line) {
                    let Some(hit) = captures.get(0) else { continue };
                    if hit.start() < from {
                        continue;
                    }
                    if hit.end() > to {
                        break;
                    }
                    push(hit.start(), hit.end(), &mut replaced);
                    captures.expand(&replacement, &mut replaced);
                }
            } else {
                for hit in self.regex.find_iter(line) {
                    if hit.start() < from {
                        continue;
                    }
                    if hit.end() > to {
                        break;
                    }
                    push(hit.start(), hit.end(), &mut replaced);
                    replaced.push_str(&replacement);
                }
            }
            if count == before {
                continue;
            }
            replaced.push_str(&line[copied..]);
            if replaced != *line {
                changed.push((i, replaced));
            }
        }
        if changed.is_empty() {
            return count;
        }
        buf.replace_search_lines(changed);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_direction_wrap_and_unicode_columns() {
        let mut buf = TextBuffer::new();
        buf.insert_text("猫 Cat scatter\ncat");
        buf.move_doc_start();
        let pattern = SearchPattern::new(
            "cat",
            &SearchOptions {
                whole_word: true,
                ..Default::default()
            },
        )
        .unwrap();
        let first = ((0, 2), (0, 5));
        let last = ((1, 0), (1, 3));
        assert_eq!(pattern.find(&buf, false, false), Some(first));
        assert_eq!(pattern.find(&buf, true, true), Some(last));
        buf.select_range(last.0, last.1);
        assert_eq!(pattern.find(&buf, false, true), Some(first));
        assert_eq!(pattern.find(&buf, true, false), Some(first));
        assert_eq!(pattern.find(&buf, false, false), None);
    }

    #[test]
    fn scoped_regex_replacement_retains_anchors_and_undo() {
        let mut buf = TextBuffer::new();
        buf.insert_text("abc\nabc\nabc");
        let pattern = SearchPattern::new(
            "^(a)(bc)",
            &SearchOptions {
                regex: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            pattern.replace_all(&mut buf, Some(((0, 1), (2, 0))), "$2\r\n$1"),
            1
        );
        assert_eq!(buf.lines, ["abc", "bc", "a", "abc"]);
        assert!(buf.undo());
        assert_eq!(buf.lines, ["abc", "abc", "abc"]);
    }

    #[test]
    fn replace_all_fast_path_keeps_untouched_lines_and_undo() {
        let mut buf = TextBuffer::new();
        buf.insert_text("a1 a2\nb\na3");
        let regex = SearchOptions {
            regex: true,
            ..Default::default()
        };
        // $ を含まない置換文字列（captures を使わない経路）
        let digit = SearchPattern::new(r"a(\d)", &regex).unwrap();
        assert_eq!(digit.replace_all(&mut buf, None, "x\ny"), 3);
        assert_eq!(buf.lines, ["x", "y x", "y", "b", "x", "y"]);
        // 一致しても内容が変わらなければ Undo の履歴を積まない
        let anchor = SearchPattern::new("^", &regex).unwrap();
        assert_eq!(anchor.replace_all(&mut buf, None, ""), 6);
        assert!(buf.undo());
        assert_eq!(buf.lines, ["a1 a2", "b", "a3"]);
    }

    #[test]
    fn zero_width_search_advances_and_literal_dollars_stay_literal() {
        let mut buf = TextBuffer::new();
        buf.insert_text("a\na");
        buf.move_doc_start();
        let anchor = SearchPattern::new(
            "^",
            &SearchOptions {
                regex: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(anchor.find(&buf, false, false), Some(((0, 0), (0, 0))));
        buf.select_range((0, 0), (0, 0));
        assert_eq!(anchor.find(&buf, false, false), Some(((1, 0), (1, 0))));
        let literal = SearchPattern::new("a", &SearchOptions::default()).unwrap();
        assert_eq!(literal.replace_all(&mut buf, None, "$1"), 2);
        assert_eq!(buf.lines, ["$1", "$1"]);
    }
}
