//! エディターと Grep で共有する行単位の検索・置換。

use crate::buffer::{char_to_byte_idx, normalize_newlines, TextBuffer, TextPos};
use regex::{Regex, RegexBuilder};

pub type TextRange = (TextPos, TextPos);

/// 複数行検索で使う、行頭のバイト位置（`lines.join("\n")` での位置）。
fn line_byte_starts(lines: &[String]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(lines.len());
    let mut pos = 0;
    for line in lines {
        starts.push(pos);
        pos += line.len() + 1; // 改行 1 バイト分
    }
    starts
}

/// 結合した文書でのバイト位置が属する行番号。
fn byte_to_line(starts: &[usize], byte: usize) -> usize {
    starts
        .partition_point(|&start| start <= byte)
        .saturating_sub(1)
}

/// 結合した文書でのバイト位置を行・文字位置に直す。
fn byte_to_pos(starts: &[usize], lines: &[String], byte: usize) -> TextPos {
    let line = byte_to_line(starts, byte);
    let col = lines[line][..byte - starts[line]].chars().count();
    (line, col)
}

/// 行・文字位置を結合した文書でのバイト位置に直す。
fn pos_to_byte(starts: &[usize], lines: &[String], pos: TextPos) -> usize {
    starts[pos.0] + char_to_byte_idx(&lines[pos.0], pos.1)
}

#[derive(Default)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// オンにしたときだけ改行をまたぐ一致を探す（既定はオフで従来の行単位検索）。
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
        let mut pattern = if options.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        if options.whole_word {
            pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
        }
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!options.case_sensitive)
            // 複数行のときだけ ^ / $ を行頭・行末に合わせる。
            // `.` は既定で改行に一致しないので、複数行でも `.*` は行をまたがない。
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

    /// 複数行検索がオンか（オンのときだけ文書全体を対象にする）。
    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// 組み立てた正規表現（巨大ファイルの検索でバイト列用の正規表現を作るのに使う）。
    pub fn regex_source(&self) -> &str {
        self.regex.as_str()
    }

    pub fn case_insensitive(&self) -> bool {
        self.case_insensitive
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

    /// 一致する行の番号（昇順）。複数行のときは一致がかかる行をすべて返す。
    pub fn matching_lines(&self, lines: &[String]) -> Vec<usize> {
        if !self.multiline {
            return lines
                .iter()
                .enumerate()
                .filter_map(|(i, line)| self.regex.is_match(line).then_some(i))
                .collect();
        }
        let text = lines.join("\n");
        let starts = line_byte_starts(lines);
        let mut out: Vec<usize> = Vec::new();
        for hit in self.regex.find_iter(&text) {
            let first = byte_to_line(&starts, hit.start());
            // 一致の末尾が行頭ちょうどの場合は、その行は含めない
            let last =
                if hit.end() > hit.start() && hit.end() < text.len() && starts.contains(&hit.end())
                {
                    byte_to_line(&starts, hit.end()) - 1
                } else {
                    byte_to_line(&starts, hit.end().min(text.len()))
                };
            for line in first..=last {
                if out.last() != Some(&line) {
                    out.push(line);
                }
            }
        }
        out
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

    /// 複数行の次・前検索。文書全体を `\n` でつないで 1 回だけ照合し、
    /// バイト位置を行・桁に戻す。起点・折り返し・起点の空一致の扱いは行単位版と同じ。
    fn find_multiline(&self, buf: &TextBuffer, up: bool, wrap: bool) -> Option<TextRange> {
        let lines = &buf.lines;
        let text = lines.join("\n");
        let starts = line_byte_starts(lines);
        let cursor = buf.cursor_pos();
        let (start, end) = buf.selection_range().unwrap_or((cursor, cursor));
        let origin = if up { start } else { end };
        let skip_origin = start == end && buf.anchor == Some(origin);
        let boundary = pos_to_byte(&starts, lines, origin);
        let to_pos = |byte: usize| byte_to_pos(&starts, lines, byte);
        // 折り返しでは、起点の空一致（行単位版が折り返し先で返すもの）も候補にする
        let skipped_empty =
            |hit: &regex::Match<'_>| skip_origin && hit.is_empty() && hit.start() == boundary;
        if up {
            let hit = self
                .regex
                .find_iter(&text)
                .filter(|hit| hit.end() <= boundary && !skipped_empty(hit))
                .last()
                .or_else(|| {
                    wrap.then(|| {
                        self.regex
                            .find_iter(&text)
                            .filter(|hit| hit.end() > boundary || skipped_empty(hit))
                            .last()
                    })
                    .flatten()
                })?;
            Some((to_pos(hit.start()), to_pos(hit.end())))
        } else {
            let hit = self
                .regex
                .find_iter(&text)
                .find(|hit| hit.start() >= boundary && !skipped_empty(hit))
                .or_else(|| {
                    wrap.then(|| {
                        self.regex
                            .find_iter(&text)
                            .find(|hit| hit.start() < boundary || skipped_empty(hit))
                    })
                    .flatten()
                })?;
            Some((to_pos(hit.start()), to_pos(hit.end())))
        }
    }

    /// 複数行の一致に対する 1 件置換。選択範囲（行をまたいでもよい）全体が
    /// ちょうど 1 つの一致なら置換文字列を返す（`$1` などの展開は従来どおり）。
    pub fn replacement_for_range(
        &self,
        buf: &TextBuffer,
        start: TextPos,
        end: TextPos,
        replacement: &str,
    ) -> Option<String> {
        let lines = &buf.lines;
        let text = lines.join("\n");
        let starts = line_byte_starts(lines);
        let from = pos_to_byte(&starts, lines, start);
        let to = pos_to_byte(&starts, lines, end);
        let captures = self.regex.captures_at(&text, from)?;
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
        // 変わらない行は 1 回だけ複製する（元の行は Undo の履歴へ移る）
        let mut output = Vec::with_capacity(buf.lines.len() + changed.len());
        let mut next = 0;
        for (i, replaced) in changed {
            output.extend_from_slice(&buf.lines[next..i]);
            if replaced.contains('\n') {
                output.extend(replaced.split('\n').map(str::to_owned));
            } else {
                output.push(replaced);
            }
            next = i + 1;
        }
        output.extend_from_slice(&buf.lines[next..]);
        buf.replace_all(output);
        count
    }

    /// 複数行のすべて置換（通常ファイルだけ）。文書全体を `\n` でつないで
    /// 1 回だけ置換し、行に戻してから `buf.replace_all` で 1 回の Undo にまとめる。
    fn replace_all_multiline(
        &self,
        buf: &mut TextBuffer,
        scope: Option<TextRange>,
        replacement: &str,
    ) -> usize {
        let lines = &buf.lines;
        let text = lines.join("\n");
        let starts = line_byte_starts(lines);
        let last = lines.len() - 1;
        let (start, end) = scope.unwrap_or(((0, 0), (last, buf.line_char_len(last))));
        let from = pos_to_byte(&starts, lines, start);
        let to = pos_to_byte(&starts, lines, end);
        let expand = self.expand_captures && replacement.contains('$');
        let mut count = 0;
        let mut replaced = String::new();
        let mut copied = from;
        if expand {
            for captures in self.regex.captures_iter(&text) {
                let Some(hit) = captures.get(0) else { continue };
                if hit.start() < from {
                    continue;
                }
                if hit.end() > to {
                    break;
                }
                replaced.push_str(&text[copied..hit.start()]);
                copied = hit.end();
                count += 1;
                captures.expand(replacement, &mut replaced);
            }
        } else {
            for hit in self.regex.find_iter(&text) {
                if hit.start() < from {
                    continue;
                }
                if hit.end() > to {
                    break;
                }
                replaced.push_str(&text[copied..hit.start()]);
                copied = hit.end();
                count += 1;
                replaced.push_str(replacement);
            }
        }
        if count == 0 {
            return 0;
        }
        replaced.push_str(&text[copied..to]);
        let new_text = format!("{}{}{}", &text[..from], replaced, &text[to..]);
        if new_text == text {
            return count;
        }
        let output: Vec<String> = new_text.split('\n').map(str::to_owned).collect();
        buf.replace_all(output);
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
    fn multiline_off_behaves_like_line_search() {
        let mut buf = TextBuffer::new();
        buf.insert_text("foo\nbar\nfoo\nbar");
        buf.move_doc_start();
        let off = SearchPattern::new("foo\nbar", &SearchOptions::default()).unwrap();
        assert!(!off.is_multiline());
        assert_eq!(off.find(&buf, false, false), None);
        assert!(off.matching_lines(&buf.lines).is_empty());
        let on = SearchPattern::new(
            "foo\nbar",
            &SearchOptions {
                regex: true,
                multiline: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(on.is_multiline());
        assert_eq!(on.find(&buf, false, false), Some(((0, 0), (1, 3))));
        // 一致がかかる行をすべて返す（2 件の一致で 4 行すべて）
        assert_eq!(on.matching_lines(&buf.lines), [0, 1, 2, 3]);
        // 次の一致へ進み、折り返す
        buf.select_range((0, 0), (1, 3));
        assert_eq!(on.find(&buf, false, false), Some(((2, 0), (3, 3))));
        buf.select_range((2, 0), (3, 3));
        assert_eq!(on.find(&buf, false, false), None);
        assert_eq!(on.find(&buf, false, true), Some(((0, 0), (1, 3))));
        // 上検索は直前の一致に戻る
        buf.select_range((2, 0), (3, 3));
        assert_eq!(on.find(&buf, true, false), Some(((0, 0), (1, 3))));
    }

    #[test]
    fn multiline_dot_does_not_cross_newline() {
        let mut buf = TextBuffer::new();
        buf.insert_text("foo\nbar");
        buf.move_doc_start();
        let options = SearchOptions {
            regex: true,
            multiline: true,
            ..Default::default()
        };
        // `.` は既定で改行に一致しない
        let dot = SearchPattern::new("foo.bar", &options).unwrap();
        assert_eq!(dot.find(&buf, false, false), None);
        let star = SearchPattern::new("foo.*bar", &options).unwrap();
        assert_eq!(star.find(&buf, false, false), None);
        // 改行を明示したパターンは一致する
        let newline = SearchPattern::new("foo\nbar", &options).unwrap();
        assert_eq!(newline.find(&buf, false, false), Some(((0, 0), (1, 3))));
        // `^` は複数行では各行の行頭に一致する
        let caret = SearchPattern::new("^bar", &options).unwrap();
        assert_eq!(caret.find(&buf, false, false), Some(((1, 0), (1, 3))));
    }

    #[test]
    fn multiline_replace_all_spans_lines_and_undoes_in_one_step() {
        let mut buf = TextBuffer::new();
        buf.insert_text("foo\nbar\nfoo\nbar");
        let pattern = SearchPattern::new(
            "foo\nbar",
            &SearchOptions {
                regex: true,
                multiline: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pattern.replace_all(&mut buf, None, "X"), 2);
        assert_eq!(buf.lines, ["X", "X"]);
        assert!(buf.undo());
        assert_eq!(buf.lines, ["foo", "bar", "foo", "bar"]);
        // 1 件置換も行をまたぐ選択範囲に対応する
        assert_eq!(
            pattern.replacement_for_range(&buf, (0, 0), (1, 3), "Y"),
            Some("Y".to_string())
        );
        assert_eq!(
            pattern.replacement_for_range(&buf, (0, 0), (0, 3), "Y"),
            None
        );
        // 複数行オフでは従来どおり行単位の置換だけになる
        let off = SearchPattern::new("foo", &SearchOptions::default()).unwrap();
        assert_eq!(off.replace_all(&mut buf, None, "Z"), 2);
        assert_eq!(buf.lines, ["Z", "bar", "Z", "bar"]);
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
