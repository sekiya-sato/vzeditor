//! 巨大ファイルの検索・すべて置換・Grep。文書を行の境界にそろえた約 4MB のチャンクに分け、
//! スレッドの数ずつ並列に調べる（docs/詳細設計_巨大ファイル.md の 5.8・5.9）。

use super::DocSnapshot;
use crate::encoding::{EncodeError, TextEncoding};
use crate::search::SearchPattern;
use memchr::memchr_iter;
use rayon::prelude::*;
use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 検索の分割単位
const SEARCH_CHUNK: u64 = 4 << 20;
/// 行頭を探すとき、前へ戻って見る最大のバイト数
const LINE_BACK_LIMIT: u64 = 1 << 20;

/// 文書の文字コードに合わせた正規表現。UTF-8 はバイト列のまま、Shift_JIS はデコードして照合する。
pub enum Matcher {
    Bytes(regex::bytes::Regex),
    Text(regex::Regex, TextEncoding),
}

impl Matcher {
    pub fn new(pattern: &SearchPattern, encoding: TextEncoding) -> Result<Self, String> {
        let source = pattern.regex_source();
        let err = |e: regex::Error| format!("正規表現エラー: {e}");
        Ok(match encoding {
            TextEncoding::ShiftJis => Self::Text(
                regex::RegexBuilder::new(source)
                    .case_insensitive(pattern.case_insensitive())
                    .multi_line(true)
                    .crlf(true)
                    .build()
                    .map_err(err)?,
                encoding,
            ),
            _ => Self::Bytes(
                regex::bytes::RegexBuilder::new(source)
                    .case_insensitive(pattern.case_insensitive())
                    .multi_line(true)
                    .crlf(true)
                    .build()
                    .map_err(err)?,
            ),
        })
    }

    /// 1 行（改行を含まない）に一致があるか。
    pub fn is_match(&self, line: &[u8]) -> bool {
        let mut found = false;
        self.for_each(line, true, |_, _| {
            found = true;
            false
        });
        found
    }

    /// チャンク内の一致（バイト位置）を順に f へ渡す。f が false を返したら止める。
    /// 一致は通常ファイルと同じく 1 行の中だけで探す。`tail` は `scan_text` を参照。
    fn for_each(&self, chunk: &[u8], tail: bool, mut f: impl FnMut(usize, usize) -> bool) {
        self.for_each_hit(chunk, tail, |start, end, _| f(start, end));
    }

    /// `for_each` に加えて、置換後の文字列を作るための一致の情報も渡す。
    fn for_each_hit(
        &self,
        chunk: &[u8],
        tail: bool,
        mut f: impl FnMut(usize, usize, Hit<'_>) -> bool,
    ) {
        match self {
            Self::Bytes(re) => scan_text(
                chunk,
                tail,
                |range, at| re.find_at(&chunk[range], at).map(|m| (m.start(), m.end())),
                |range, start, end| {
                    let at = start - range.start;
                    f(start, end, Hit::Bytes(re, &chunk[range], at))
                },
            ),
            Self::Text(re, enc) => {
                let text = enc.decode_body(chunk);
                // デコードした文字列の位置 → 元のバイト位置（一致の手前を元の文字コードに戻した長さ）
                let mut last_text = 0usize;
                let mut last_byte = 0usize;
                scan_text(
                    text.as_bytes(),
                    tail,
                    |range, at| re.find_at(&text[range], at).map(|m| (m.start(), m.end())),
                    |range, start, end| {
                        last_byte +=
                            decoded_byte_len(*enc, &text[last_text..start], chunk, last_byte);
                        last_text = start;
                        let byte_end =
                            last_byte + decoded_byte_len(*enc, &text[start..end], chunk, last_byte);
                        let at = start - range.start;
                        f(last_byte, byte_end, Hit::Text(re, *enc, &text[range], at))
                    },
                );
            }
        }
    }
}

/// 1 件の一致（照合した範囲と、その中の一致の位置）。
enum Hit<'a> {
    Bytes(&'a regex::bytes::Regex, &'a [u8], usize),
    Text(&'a regex::Regex, TextEncoding, &'a str, usize),
}

impl Hit<'_> {
    /// 置換文字列の $1 などを展開し、文書の文字コードのバイト列にする。
    fn expand(&self, replacement: &str) -> Result<Vec<u8>, EncodeError> {
        match self {
            Self::Bytes(re, text, at) => {
                let mut out = Vec::new();
                if let Some(captures) = re.captures_at(text, *at) {
                    captures.expand(replacement.as_bytes(), &mut out);
                }
                Ok(out)
            }
            Self::Text(re, enc, text, at) => {
                let mut out = String::new();
                if let Some(captures) = re.captures_at(text, *at) {
                    captures.expand(replacement, &mut out);
                }
                enc.encode(&out).map(Cow::into_owned)
            }
        }
    }
}

/// 複数行の本文 text（UTF-8。不正なバイトを含んでもよい）から、1 行の中に収まる一致を順に f へ渡す。
/// f には照合した範囲（全体か 1 行）と一致の位置を渡す。
///
/// 速さのためまとめて照合し、改行（CRLF の \r を含む）にかかる一致が出た行だけ、その行だけで照合し直す。
/// text が改行で終わるとき、その後の空行への一致は `tail` のときだけ渡す（次のチャンクの先頭と重なるため）。
fn scan_text(
    text: &[u8],
    tail: bool,
    find: impl Fn(Range<usize>, usize) -> Option<(usize, usize)>,
    mut f: impl FnMut(Range<usize>, usize, usize) -> bool,
) {
    let len = text.len();
    // 照合する範囲。1 行だけを照合するときは、その行と次の行の先頭
    let mut line: Option<(Range<usize>, usize)> = None;
    let mut pos = 0;
    let mut last_end = None;
    loop {
        let range = line.as_ref().map_or(0..len, |(range, _)| range.clone());
        let hit = (pos <= range.end)
            .then(|| find(range.clone(), pos - range.start))
            .flatten()
            .map(|(start, end)| (start + range.start, end + range.start));
        let Some((start, end)) = hit else {
            match line.take() {
                Some((_, next)) => {
                    pos = next;
                    last_end = None;
                    continue;
                }
                None => return,
            }
        };
        // 直前の一致に接する空一致と、文字の途中の空一致は数えない（正規表現の find_iter と同じ）
        let inside_char = text.get(start).is_some_and(|b| b & 0xC0 == 0x80);
        if start == end && (last_end == Some(end) || inside_char) {
            pos = end + 1;
            while text.get(pos).is_some_and(|b| b & 0xC0 == 0x80) {
                pos += 1;
            }
            continue;
        }
        let before_lf = end > 0 && text[end - 1] == b'\r' && text.get(end) == Some(&b'\n');
        if line.is_none() && (before_lf || memchr::memchr(b'\n', &text[start..end]).is_some()) {
            let from = memchr::memrchr(b'\n', &text[..start]).map_or(0, |i| i + 1);
            let lf = start + memchr::memchr(b'\n', &text[start..]).unwrap_or(len - start);
            let to = if lf > from && text[lf - 1] == b'\r' {
                lf - 1
            } else {
                lf
            };
            pos = start.min(to);
            line = Some((from..to, lf + 1));
            continue;
        }
        if start == len && !tail && text.last() == Some(&b'\n') {
            return;
        }
        if !f(range, start, end) {
            return;
        }
        last_end = Some(end);
        pos = end;
    }
}

/// bytes の from から始まる部分をデコードした文字列 s が、元の何バイトにあたるか。
/// Shift_JIS は WHATWG の規則でデコードされるので、文字ごとに元のバイト数が決まる:
/// ASCII・0x80・半角カナは 1 バイト、ほかは 2 バイト、不正なバイトの U+FFFD は
/// 先頭バイトの次が非 ASCII なら 2 バイト（そうでなければ 1 バイト）。
/// 書き戻せない文字（U+FFFD・外字）でも位置がずれない。
fn decoded_byte_len(enc: TextEncoding, s: &str, bytes: &[u8], from: usize) -> usize {
    if enc != TextEncoding::ShiftJis {
        return enc.encode(s).map_or(s.len(), |b| b.len());
    }
    let mut p = from;
    for c in s.chars() {
        p += match c {
            '\u{0}'..='\u{80}' | '\u{FF61}'..='\u{FF9F}' => 1,
            '\u{FFFD}'
                if matches!(bytes.get(p), Some(0x81..=0x9F | 0xE0..=0xFC))
                    && bytes.get(p + 1).is_some_and(|&b| b >= 0x80) =>
            {
                2
            }
            '\u{FFFD}' => 1,
            _ => 2,
        };
    }
    p - from
}

/// [start, end) を、行の境界にそろえた約 SEARCH_CHUNK のチャンクに分ける。
pub(super) fn chunk_bounds(snap: &DocSnapshot, start: u64, end: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut s = start;
    while s < end {
        let mut e = (s + SEARCH_CHUNK).min(end);
        // 次の改行の直後まで伸ばす（長い行は 64KB ずつ探す）
        while e < end {
            let window = snap.read(e, (64 << 10).min(end - e));
            match memchr::memchr(b'\n', &window) {
                Some(i) => {
                    e += i as u64 + 1;
                    break;
                }
                None => e += window.len() as u64,
            }
        }
        out.push((s, e));
        s = e;
    }
    out
}

/// pos を含む行の行頭（見つからなければ LINE_BACK_LIMIT 手前まで）。
fn line_start_before(snap: &DocSnapshot, pos: u64) -> u64 {
    let from = pos.saturating_sub(LINE_BACK_LIMIT);
    let window = snap.read(from, pos - from);
    match memchr::memrchr(b'\n', &window) {
        Some(i) => from + i as u64 + 1,
        None => from,
    }
}

/// pos を含む行の行頭。長い行でも必ず行頭まで戻る。
fn line_start_at(snap: &DocSnapshot, pos: u64) -> u64 {
    let mut end = pos;
    while end > 0 {
        let from = end.saturating_sub(LINE_BACK_LIMIT);
        if let Some(i) = memchr::memrchr(b'\n', &snap.read(from, end - from)) {
            return from + i as u64 + 1;
        }
        end = from;
    }
    0
}

/// pos を含む行の終わり（改行の直後）。
fn line_end_at(snap: &DocSnapshot, pos: u64) -> u64 {
    let mut from = pos;
    while from < snap.len() {
        let window = snap.read(from, LINE_BACK_LIMIT);
        if let Some(i) = memchr::memchr(b'\n', &window) {
            return from + i as u64 + 1;
        }
        from += window.len() as u64;
    }
    snap.len()
}

/// 次（up なら前）の一致の範囲。wrap なら端から続けて探す。cancel が立ったら None。
pub fn find(
    snap: &DocSnapshot,
    m: &Matcher,
    origin: u64,
    up: bool,
    wrap: bool,
    cancel: &AtomicBool,
) -> Option<(u64, u64)> {
    let len = snap.len();
    let origin = origin.min(len);
    let first = if up {
        find_backward(snap, m, 0, origin, origin, cancel)
    } else {
        find_forward(snap, m, origin, len, origin, cancel)
    };
    if first.is_some() || !wrap || cancel.load(Ordering::Relaxed) {
        return first;
    }
    if up {
        find_backward(snap, m, origin, len, len, cancel)
    } else {
        find_forward(snap, m, 0, origin, 0, cancel)
    }
}

/// [from, to) で、位置 min 以降に始まる最初の一致（min の空一致は飛ばす）。
fn find_forward(
    snap: &DocSnapshot,
    m: &Matcher,
    from: u64,
    to: u64,
    min: u64,
    cancel: &AtomicBool,
) -> Option<(u64, u64)> {
    let start = line_start_before(snap, from);
    let chunks = chunk_bounds(snap, start, to);
    let batch = rayon::current_num_threads().max(1);
    for group in chunks.chunks(batch) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let hits: Vec<Option<(u64, u64)>> = group
            .par_iter()
            .map(|&(s, e)| {
                let bytes = snap.read(s, e - s);
                let mut hit = None;
                m.for_each(&bytes, true, |a, b| {
                    let (a, b) = (s + a as u64, s + b as u64);
                    if a < min || (a == min && a == b && min == from && from > 0) || b > to {
                        return true;
                    }
                    hit = Some((a, b));
                    false
                });
                hit
            })
            .collect();
        if let Some(hit) = hits.into_iter().flatten().next() {
            return Some(hit);
        }
    }
    None
}

/// [from, to) で、位置 max 以前に終わる最後の一致（max の空一致は飛ばす）。
fn find_backward(
    snap: &DocSnapshot,
    m: &Matcher,
    from: u64,
    to: u64,
    max: u64,
    cancel: &AtomicBool,
) -> Option<(u64, u64)> {
    let chunks = chunk_bounds(snap, line_start_before(snap, from), to);
    let batch = rayon::current_num_threads().max(1);
    for group in chunks.rchunks(batch) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let hits: Vec<Option<(u64, u64)>> = group
            .par_iter()
            .map(|&(s, e)| {
                let bytes = snap.read(s, e - s);
                let mut hit = None;
                m.for_each(&bytes, true, |a, b| {
                    let (a, b) = (s + a as u64, s + b as u64);
                    if a >= from && b <= max && !(a == b && b == max) {
                        hit = Some((a, b));
                    }
                    true
                });
                hit
            })
            .collect();
        if let Some(hit) = hits.into_iter().rev().flatten().next() {
            return Some(hit);
        }
    }
    None
}

/// すべて置換: 置換した結果を out に書き出し、置換した件数を返す。scope があればその範囲だけ置換する。
/// 書き出すのは本文だけ（BOM は付けない）。
#[allow(clippy::too_many_arguments)]
pub fn replace_all_to_file(
    snap: &DocSnapshot,
    m: &Matcher,
    replacement: &str,
    expand: bool,
    scope: Option<(u64, u64)>,
    out: &Path,
    progress: &AtomicU64,
    cancel: &AtomicBool,
) -> io::Result<u64> {
    if snap.encoding_undecided {
        return Err(io::Error::other(
            "索引作成中のため、まだすべて置換はできません",
        ));
    }
    let len = snap.len();
    let (a, b) = scope.unwrap_or((0, len));
    // 置換後の文字列の改行は文書の改行コードにそろえる
    let replacement = if snap.line_ending == "\r\n" {
        replacement.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        replacement.replace("\r\n", "\n")
    };
    let encoded = snap
        .encoding
        .encode(&replacement)
        .map_err(|e| {
            io::Error::other(format!(
                "置換後の文字列の「{}」は {} で表せません",
                e.ch, snap.encoding
            ))
        })?
        .into_owned();
    let mut w = BufWriter::with_capacity(8 << 20, File::create(out)?);
    let copy = |w: &mut BufWriter<File>, from: u64, to: u64| -> io::Result<()> {
        let mut pos = from;
        while pos < to {
            let n = (to - pos).min(SEARCH_CHUNK);
            w.write_all(&snap.read(pos, n))?;
            pos += n;
        }
        Ok(())
    };
    // 行頭・行末・単語境界を元の行で判定するよう、範囲にかかる行全体を照合する（通常ファイルと同じ）。
    // 範囲の終わりが行頭なら、その行は含めない
    let from = line_start_at(snap, a);
    let to = if b > a && b > from && snap.read(b - 1, 1).as_ref() == b"\n" {
        b
    } else {
        line_end_at(snap, b)
    };
    copy(&mut w, 0, from)?;
    let chunks = chunk_bounds(snap, from, to);
    let batch = rayon::current_num_threads().max(1) * 2;
    let mut count = 0u64;
    for group in chunks.chunks(batch) {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("置換を中止しました"));
        }
        let outputs: Vec<io::Result<(Vec<u8>, u64)>> = group
            .par_iter()
            .map(|&(s, e)| {
                let chunk = snap.read(s, e - s);
                let allowed = a.saturating_sub(s) as usize..b.saturating_sub(s) as usize;
                replace_chunk(m, &chunk, allowed, &encoded, expand.then_some(&replacement))
            })
            .collect();
        for out in outputs {
            let (bytes, n) = out?;
            w.write_all(&bytes)?;
            count += n;
        }
        if let Some(&(_, e)) = group.last() {
            progress.store(e, Ordering::Relaxed);
        }
    }
    copy(&mut w, to, len)?;
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(count)
}

/// チャンクの `allowed` に収まる一致を置き換える。一致の外のバイトは変えない。
/// `expand` があれば $1 などを展開し、無ければ `encoded` をそのまま使う。
fn replace_chunk(
    m: &Matcher,
    chunk: &[u8],
    allowed: Range<usize>,
    encoded: &[u8],
    expand: Option<&String>,
) -> io::Result<(Vec<u8>, u64)> {
    let mut out = Vec::with_capacity(chunk.len());
    let mut copied = 0;
    let mut n = 0u64;
    let mut error = None;
    // 末尾の改行の後の空行は、通常ファイルと同じく置換しない
    m.for_each_hit(chunk, false, |start, end, hit| {
        if start < allowed.start {
            return true;
        }
        if end > allowed.end {
            return false;
        }
        out.extend_from_slice(&chunk[copied..start]);
        copied = end;
        n += 1;
        match expand {
            Some(replacement) => match hit.expand(replacement) {
                Ok(bytes) => out.extend_from_slice(&bytes),
                Err(e) => error = Some(e),
            },
            None => out.extend_from_slice(encoded),
        }
        error.is_none()
    });
    if let Some(e) = error {
        return Err(io::Error::other(format!(
            "置換後の文字列の「{}」を文書の文字コードで表せません",
            e.ch
        )));
    }
    out.extend_from_slice(&chunk[copied..]);
    Ok((out, n))
}

/// Grep の 1 件（行は 0 始まり、桁は文字位置）。
pub struct LineHit {
    pub line: usize,
    pub col: usize,
    pub text: String,
    /// 行に NUL があるか（Grep のバイナリ判定に使う）
    pub nul: bool,
}

/// 文書を先頭から調べ、一致した行を順に f へ渡す（f が false を返したら止める）。
/// `each_match` なら同じ行の一致を全部、`non_match` なら一致しない行を渡す。
pub fn scan_lines(
    snap: &DocSnapshot,
    m: &Matcher,
    each_match: bool,
    non_match: bool,
    cancel: &AtomicBool,
    mut f: impl FnMut(LineHit) -> bool,
) {
    let enc = snap.encoding;
    let mut line_base = 0usize;
    for (s, e) in chunk_bounds(snap, 0, snap.len()) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let bytes = snap.read(s, e - s);
        let chunk: &[u8] = &bytes;
        let line_of = |pos: usize, from: usize, base: usize| -> usize {
            base + memchr_iter(b'\n', &chunk[from..pos]).count()
        };
        if non_match {
            let mut line_start = 0usize;
            let ends = memchr_iter(b'\n', chunk).chain(std::iter::once(chunk.len()));
            for (line, nl) in (line_base..).zip(ends) {
                // チャンクは改行で終わるので、最後のチャンク以外の末尾の空の「行」は数えない
                if line_start == chunk.len() && e != snap.len() {
                    break;
                }
                let mut text = &chunk[line_start..nl];
                if text.last() == Some(&b'\r') {
                    text = &text[..text.len() - 1];
                }
                let mut found = false;
                m.for_each(text, true, |_, _| {
                    found = true;
                    false
                });
                if !found
                    && !f(LineHit {
                        line,
                        col: 0,
                        text: snippet(enc, text),
                        nul: memchr::memchr(0, text).is_some(),
                    })
                {
                    return;
                }
                line_start = nl + 1;
            }
        } else {
            let mut stop = false;
            let (mut scan_pos, mut scan_line) = (0usize, line_base);
            let mut last_line = usize::MAX;
            let (mut line_start, mut line_end) = (0, 0);
            let mut nul = false;
            // 同じ行の一致の文字位置は、前の一致まで数えた続きから数える（行頭から数え直さない）
            let (mut col_pos, mut col_chars) = (0usize, 0usize);
            m.for_each(chunk, e == snap.len(), |a, b| {
                scan_line = line_of(a, scan_pos, scan_line);
                scan_pos = a;
                if scan_line == last_line {
                    // NUL が混ざる行は、該当部分モードでも行ごとに一度だけ渡す。
                    if !each_match || nul {
                        return true;
                    }
                } else {
                    last_line = scan_line;
                    line_start = memchr::memrchr(b'\n', &chunk[..a]).map_or(0, |i| i + 1);
                    line_end = memchr::memchr(b'\n', &chunk[a..]).map_or(chunk.len(), |i| a + i);
                    if chunk[line_start..line_end].last() == Some(&b'\r') {
                        line_end -= 1;
                    }
                    nul = memchr::memchr(0, &chunk[line_start..line_end]).is_some();
                    (col_pos, col_chars) = (line_start, 0);
                }
                // `count_chars(&chunk[line_start..a])` と同じ数え方: a を越えない文字は進め、
                // a にかかる文字（Shift_JIS の 2 バイト目からの一致など）は切り取った残りで数える
                while col_pos < a {
                    let next = super::next_char(enc, chunk, col_pos);
                    if next > a {
                        break;
                    }
                    col_pos = next;
                    col_chars += 1;
                }
                let col = col_chars + super::count_chars(enc, &chunk[col_pos..a]);
                // 一致ごとの出力では一致した文字列、行ごとの出力では行を返す（通常の Grep と同じ）
                let text = if each_match {
                    &chunk[a..b]
                } else {
                    &chunk[line_start..line_end]
                };
                if !f(LineHit {
                    line: scan_line,
                    col,
                    text: snippet(enc, text),
                    nul,
                }) {
                    stop = true;
                    return false;
                }
                true
            });
            if stop {
                return;
            }
        }
        line_base += memchr_iter(b'\n', chunk).count();
    }
}

/// 表示用の行の抜粋（300 文字まで）。
fn snippet(enc: TextEncoding, bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(300 * 4)];
    let text: Cow<'_, str> = enc.decode_body(head);
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(300).collect();
    if chars.next().is_some() || head.len() < bytes.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::huge::HugeDoc;
    use crate::search::SearchOptions;

    fn doc_with(text: &[u8], name: &str) -> (HugeDoc, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("vz_huge_search_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, text).unwrap();
        let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
        doc.wait_index();
        (doc, dir)
    }

    #[test]
    fn test_find_replace_scan() {
        let mut text = String::new();
        for i in 0..20_000 {
            if i % 997 == 0 {
                text.push_str(&format!("{i} MARK あ MARK\n"));
            } else {
                text.push_str(&format!("{i} plain line\n"));
            }
        }
        let (mut doc, dir) = doc_with(text.as_bytes(), "utf8");
        // ピースをまたぐ一致: 編集で 1 つ目の MARK の途中に区切りを入れる
        let first = text.find("MARK").unwrap() as u64;
        doc.insert(first + 2, "").unwrap();
        doc.insert(0, "x").unwrap();
        doc.delete(0, 1).unwrap();
        let pattern = SearchPattern::new("mark", &SearchOptions::default()).unwrap();
        let m = Matcher::new(&pattern, doc.encoding).unwrap();
        let snap = doc.doc_snapshot();
        let cancel = AtomicBool::new(false);
        let hit = find(&snap, &m, 0, false, false, &cancel).unwrap();
        assert_eq!(hit, (first, first + 4));
        let next = find(&snap, &m, hit.1, false, false, &cancel).unwrap();
        assert_eq!(&snap.read(next.0, 4)[..], b"MARK");
        assert!(next.0 > hit.1);
        let last = text.rfind("MARK").unwrap() as u64;
        assert_eq!(
            find(&snap, &m, snap.len(), true, false, &cancel),
            Some((last, last + 4))
        );
        // 折り返し: 末尾から先頭へ
        assert_eq!(
            find(&snap, &m, last + 4, false, true, &cancel),
            Some((first, first + 4))
        );
        assert_eq!(find(&snap, &m, last + 4, false, false, &cancel), None);

        let mut lines = Vec::new();
        scan_lines(&snap, &m, false, false, &cancel, |h| {
            lines.push((h.line, h.col));
            true
        });
        let expected: Vec<_> = (0..20_000)
            .filter(|i| i % 997 == 0)
            .map(|i| (i, format!("{i} ").len()))
            .collect();
        assert_eq!(lines, expected);

        let out = dir.join("out.txt");
        let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
        let n = replace_all_to_file(&snap, &m, "X", false, None, &out, &p, &c).unwrap();
        assert_eq!(n, expected.len() as u64 * 2);
        let replaced = std::fs::read_to_string(&out).unwrap();
        assert_eq!(replaced, text.replace("MARK", "X"));
        drop(doc);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 一致ごとの Grep の文字位置が、行頭から数えた文字数と同じ（同じ行に多数の一致、
    /// 2 バイト目が \\ の Shift_JIS の文字を含む行、不正なバイト・外字を含む行）
    #[test]
    fn test_each_match_columns_count_from_line_start() {
        let cases: Vec<(Vec<u8>, &str, &str)> = vec![
            ("猫a猫bb猫\n".repeat(400).into_bytes(), "猫", "utf8_many"),
            // Shift_JIS と判定される、不正なバイトを含むファイル（以前は範囲外で落ちた）
            (
                [&b"ab\xE7\x8Cx"[..], "猫x猫".as_bytes(), b"\xFFx\xF0\x40x\n"]
                    .concat()
                    .repeat(50),
                "x",
                "invalid_bytes",
            ),
            (
                encoding_rs::SHIFT_JIS
                    .encode(&"表\\ソ\\a\\\n".repeat(300))
                    .0
                    .into_owned(),
                "\\",
                "sjis_trail",
            ),
        ];
        for (bytes, needle, name) in cases {
            let (doc, dir) = doc_with(&bytes, name);
            let pattern = SearchPattern::new(needle, &SearchOptions::default()).unwrap();
            let m = Matcher::new(&pattern, doc.encoding).unwrap();
            let snap = doc.doc_snapshot();
            let cancel = AtomicBool::new(false);
            let mut hits = Vec::new();
            scan_lines(&snap, &m, true, false, &cancel, |h| {
                hits.push((h.line, h.col));
                true
            });
            // 行ごとに一致の位置を求め、行頭からの文字数を数える
            let mut expected = Vec::new();
            let mut base = 0;
            for (line, end) in memchr_iter(b'\n', &bytes).enumerate() {
                let text = &bytes[base..end];
                m.for_each(text, true, |a, _| {
                    expected.push((line, crate::huge::count_chars(doc.encoding, &text[..a])));
                    true
                });
                base = end + 1;
            }
            assert!(!expected.is_empty(), "{name}");
            assert_eq!(hits, expected, "{name}");
            drop(doc);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Shift_JIS と判定される、不正なバイト・外字を含むファイルでも、一致の位置が範囲内に収まる
    /// （以前はデコードし直した長さで位置がずれ、範囲外で落ちた）
    #[test]
    fn test_grep_with_invalid_bytes_does_not_panic() {
        let bytes = [&b"ab\xE7\x8Cx"[..], "猫x猫".as_bytes(), b"\xFFx\xF0\x40x\n"]
            .concat()
            .repeat(50);
        let (doc, dir) = doc_with(&bytes, "invalid_panic");
        let pattern = SearchPattern::new("x", &SearchOptions::default()).unwrap();
        let m = Matcher::new(&pattern, doc.encoding).unwrap();
        let snap = doc.doc_snapshot();
        let cancel = AtomicBool::new(false);
        let mut hits = 0;
        scan_lines(&snap, &m, true, false, &cancel, |h| {
            assert!(h.line < 50);
            hits += 1;
            true
        });
        assert!(hits >= 150);
        let (a, b) = find(&snap, &m, 0, false, false, &cancel).unwrap();
        assert_eq!(&snap.read(a, b - a)[..], b"x");
        drop(doc);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Shift_JIS をデコードした文字列の各文字の位置が、元のバイト列の位置に正しく戻る
    /// （不正なバイト・外字・途中で切れた 2 バイト文字を含む）
    #[test]
    fn test_decoded_byte_len_matches_shift_jis_decoder() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut cases: Vec<Vec<u8>> = (0..=255u8)
            .flat_map(|a| (0..=255u8).map(move |b| vec![a, b, b'x']))
            .collect();
        for _ in 0..3000 {
            let len = (next() % 40) as usize;
            cases.push((0..len).map(|_| next() as u8).collect());
        }
        for bytes in cases {
            let text = TextEncoding::ShiftJis.decode_body(&bytes);
            assert_eq!(
                decoded_byte_len(TextEncoding::ShiftJis, &text, &bytes, 0),
                bytes.len(),
                "{bytes:02X?}"
            );
            for (i, _) in text.char_indices() {
                let k = decoded_byte_len(TextEncoding::ShiftJis, &text[..i], &bytes, 0);
                assert_eq!(
                    TextEncoding::ShiftJis.decode_body(&bytes[k..]),
                    &text[i..],
                    "{bytes:02X?} at {i}"
                );
            }
        }
    }

    #[test]
    fn test_shift_jis_search_and_replace() {
        let text = "一行目 猫です\r\n二行目 犬\r\n三行目 猫\r\n";
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(text);
        let (doc, dir) = doc_with(&sjis, "sjis");
        let pattern = SearchPattern::new("猫", &SearchOptions::default()).unwrap();
        let m = Matcher::new(&pattern, doc.encoding).unwrap();
        let snap = doc.doc_snapshot();
        let cancel = AtomicBool::new(false);
        let (a, b) = find(&snap, &m, 0, false, false, &cancel).unwrap();
        assert_eq!(doc.offset_to_pos(a), Some((0, 4)));
        assert_eq!(b - a, 2);
        let (a2, _) = find(&snap, &m, b, false, false, &cancel).unwrap();
        assert_eq!(doc.offset_to_pos(a2), Some((2, 4)));
        let out = dir.join("out.txt");
        let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
        let n = replace_all_to_file(&snap, &m, "ねこ", false, None, &out, &p, &c).unwrap();
        assert_eq!(n, 2);
        let replaced = text.replace('猫', "ねこ");
        let (expected, _, _) = encoding_rs::SHIFT_JIS.encode(&replaced);
        assert_eq!(std::fs::read(&out).unwrap(), expected.as_ref());
        drop(doc);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// すべて置換が、通常ファイルのすべて置換と同じ結果になる（改行にかかる正規表現・行頭と行末・
    /// 空一致・CRLF・Shift_JIS・選択範囲）
    #[test]
    fn replace_all_matches_normal_mode() {
        let text = "a  \n\n\nあb  \nb,c \u{3000}\n  x\ta1\n\n";
        let scopes = [
            None,
            Some(((0, 1), (3, 2))),
            Some(((3, 1), (4, 0))),
            Some(((4, 1), (7, 0))),
        ];
        for (name, encoding, crlf) in [
            ("rep_lf", TextEncoding::Utf8, false),
            ("rep_crlf", TextEncoding::Utf8, true),
            ("rep_sjis", TextEncoding::ShiftJis, true),
        ] {
            let text = if crlf {
                text.replace('\n', "\r\n")
            } else {
                text.to_owned()
            };
            let (doc, dir) = doc_with(&encoding.encode(&text).unwrap(), name);
            assert_eq!(doc.encoding, encoding);
            let snap = doc.doc_snapshot();
            for source in [
                r"\s+$",
                r"\s+",
                r"\s",
                r"[^,]+",
                r"[^\n]+$",
                "^",
                "$",
                r"\s*",
                "x*",
                r"(\w)(\d)?",
                r"\bb",
                ".*",
            ] {
                let options = SearchOptions {
                    regex: true,
                    ..Default::default()
                };
                let pattern = SearchPattern::new(source, &options).unwrap();
                let m = Matcher::new(&pattern, encoding).unwrap();
                for scope in scopes {
                    for replacement in ["", "<$1>", "い\n-"] {
                        let mut normal = crate::buffer::TextBuffer::from_text(&text);
                        let expected = pattern.replace_all(&mut normal, scope, replacement);
                        let mut body = Vec::new();
                        normal.write_text(&mut body).unwrap();
                        let range = scope.map(|(a, b): ((usize, usize), (usize, usize))| {
                            let offset = |p: (usize, usize)| doc.pos_to_offset(p.0, p.1).unwrap();
                            (offset(a), offset(b))
                        });
                        let out = dir.join("out.txt");
                        let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
                        let n =
                            replace_all_to_file(&snap, &m, replacement, true, range, &out, &p, &c)
                                .unwrap();
                        let actual = std::fs::read(&out).unwrap();
                        assert_eq!(
                            (n as usize, encoding.decode_body(&actual)),
                            (expected, String::from_utf8(body).unwrap().into()),
                            "{name} {source} {scope:?} {replacement:?}"
                        );
                    }
                }
            }
            drop(doc);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// チャンクの境目で行頭への置換を重ねず、一致の外の外字・不正なバイトも変えない
    #[test]
    fn replace_all_keeps_chunk_borders_and_unmatched_bytes() {
        let line = [&b"\xF0\x40\xED\x40 \xFF"[..], &[b'z'; 1000], b"\n"].concat();
        let count = (SEARCH_CHUNK as usize * 2) / line.len() + 10;
        let (doc, dir) = doc_with(&line.repeat(count), "rep_border");
        assert_eq!(doc.encoding, TextEncoding::ShiftJis);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let pattern = SearchPattern::new("^", &options).unwrap();
        let m = Matcher::new(&pattern, doc.encoding).unwrap();
        let out = dir.join("out.txt");
        let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
        let snap = doc.doc_snapshot();
        let n = replace_all_to_file(&snap, &m, "> ", true, None, &out, &p, &c).unwrap();
        assert_eq!(n as usize, count);
        let expected = [b"> ", &line[..]].concat().repeat(count);
        assert!(std::fs::read(&out).unwrap() == expected);
        let mut hits = 0;
        scan_lines(&snap, &m, false, false, &c, |_| {
            hits += 1;
            true
        });
        // 末尾の改行の後の空行も 1 行と数える
        assert_eq!(hits, count + 1);
        drop(doc);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
