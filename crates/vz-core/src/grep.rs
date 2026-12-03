//! UTF-8 テキストを対象にしたフォルダー検索。

use crate::encoding::TextEncoding;
use crate::huge::search::{scan_lines, Matcher};
use crate::huge::{Backing, DocSnapshot, HUGE_FILE_THRESHOLD};
use crate::search::SearchPattern;
use globset::{Glob, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use walkdir::WalkDir;

/// Grep の結果上限（このPRでは変えない）。上限に達したことは `GrepResults::limited` で分かる。
pub const RESULT_LIMIT: usize = 2_000;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum GrepOutput {
    #[default]
    Line,
    Match,
    NonMatch,
}

pub struct GrepOptions {
    pub root: PathBuf,
    pub recursive: bool,
    pub include: GlobSet,
    pub exclude_files: GlobSet,
    pub exclude_dirs: GlobSet,
    pub output: GrepOutput,
    pub first_only: bool,
}

pub struct GrepHit {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub text: String,
}

#[derive(Default)]
pub struct GrepResults {
    /// 検索したフォルダ（結果のパスの表示を短くするのに使う）
    pub root: PathBuf,
    pub hits: Vec<GrepHit>,
    pub skipped: usize,
    pub limited: bool,
    /// NUL が混ざっていたため行単位で読み飛ばした一致の件数
    pub binary_skipped_lines: usize,
}

pub fn file_patterns(patterns: &str) -> Result<GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let pattern = if pattern == "*.*" { "*" } else { pattern };
        let glob =
            Glob::new(pattern).map_err(|err| format!("ファイル名パターンのエラー: {err}"))?;
        builder.add(glob);
    }
    builder.build().map_err(|err| err.to_string())
}

/// 一度に並列で調べるファイルの数（この単位で結果を順に連結し、上限に達したら止める）
const BATCH: usize = 256;

/// フォルダーを調べる。ファイルは名前順に集め、BATCH ずつ並列に調べて結果を元の順に並べる。
/// 各ファイルはバイト列のまま全体を照合し、一致した位置だけ行を特定する（ripgrep と同じ方式）。
/// 複数行検索は Grep では使わない（行単位のまま）。オンにしていても行をまたぐ一致は探さない。
pub fn grep(pattern: &SearchPattern, options: &GrepOptions, cancelled: &AtomicBool) -> GrepResults {
    let mut results = GrepResults {
        root: options.root.clone(),
        ..Default::default()
    };
    // 正規表現は最初に 1 回だけ作る（UTF-8 はバイト列用、Shift_JIS はデコード後の文字列用）
    let (Ok(utf8), Ok(sjis)) = (
        Matcher::new(pattern, TextEncoding::Utf8),
        Matcher::new(pattern, TextEncoding::ShiftJis),
    ) else {
        return results;
    };
    let matchers = Matchers { utf8, sjis };
    let walker = WalkDir::new(&options.root)
        .follow_root_links(false)
        .max_depth(if options.recursive { usize::MAX } else { 1 })
        .sort_by_file_name();
    let mut batch = Vec::with_capacity(BATCH);
    let mut entries = walker.into_iter().filter_entry(|entry| {
        entry.depth() == 0
            || !entry.file_type().is_dir()
            || !options.exclude_dirs.is_match(Path::new(entry.file_name()))
    });
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return results;
        }
        let next = entries.next();
        let done = next.is_none();
        match next {
            None => {}
            Some(Err(_)) => results.skipped += 1,
            Some(Ok(entry)) => {
                let name = Path::new(entry.file_name());
                if entry.file_type().is_file()
                    && (options.include.is_empty() || options.include.is_match(name))
                    && !options.exclude_files.is_match(name)
                {
                    let huge = entry
                        .metadata()
                        .is_ok_and(|m| m.len() >= HUGE_FILE_THRESHOLD);
                    batch.push((entry.into_path(), huge));
                }
            }
        }
        if batch.len() == BATCH || (done && !batch.is_empty()) {
            let room = RESULT_LIMIT - results.hits.len();
            let found: Vec<std::io::Result<(Vec<GrepHit>, usize)>> = batch
                .par_iter()
                .map(|(path, huge)| grep_file(path, *huge, &matchers, options, room + 1, cancelled))
                .collect();
            batch.clear();
            for hits in found {
                let Ok((hits, binary_skipped_lines)) = hits else {
                    results.skipped += 1;
                    continue;
                };
                // バイナリ混じりの行を読み飛ばしたファイルも、読み飛ばした数に入れる
                if binary_skipped_lines > 0 {
                    results.skipped += 1;
                    results.binary_skipped_lines += binary_skipped_lines;
                }
                results.hits.extend(hits);
                if results.hits.len() > RESULT_LIMIT {
                    results.hits.truncate(RESULT_LIMIT);
                    results.limited = true;
                    return results;
                }
            }
        }
        if done {
            return results;
        }
    }
}

struct Matchers {
    utf8: Matcher,
    sjis: Matcher,
}

/// バイナリ判定で調べる先頭のバイト数（git の buffer_is_binary と同じ）
const BINARY_CHECK_LEN: usize = 8000;

fn binary_error() -> std::io::Error {
    std::io::Error::other("バイナリファイル")
}

/// 1 つのファイルを調べる（行は 0 始まり、桁は文字位置）。一致が limit 件になったら止める。
/// バイナリは git と同じく先頭 8000 バイトの NUL で判定し、全体を読む前に飛ばす。
/// それ以降の NUL は ripgrep と同じく一致した行（出力する行）だけで調べる。
/// NUL のある行はその行だけ読み飛ばして件数を数え、他の行の結果は残す。
/// 戻り値は（一致、読み飛ばした行数）。
fn grep_file(
    path: &Path,
    huge: bool,
    matchers: &Matchers,
    options: &GrepOptions,
    limit: usize,
    cancelled: &AtomicBool,
) -> std::io::Result<(Vec<GrepHit>, usize)> {
    let mut hits = Vec::new();
    let mut file = std::fs::File::open(path)?;
    let snap = if huge {
        // 巨大ファイルは全体を読み込まず、読み取り専用で対応付けて調べる
        let map = Backing::open(&file, path)?;
        if memchr::memchr(0, &map[..map.len().min(BINARY_CHECK_LEN)]).is_some() {
            return Err(binary_error());
        }
        DocSnapshot::from_map(Arc::new(map))
    } else {
        let len = file.metadata().map_or(0, |m| m.len() as usize);
        let mut bytes = Vec::with_capacity(len + 1);
        (&mut file)
            .take(BINARY_CHECK_LEN as u64)
            .read_to_end(&mut bytes)?;
        if memchr::memchr(0, &bytes).is_some() {
            return Err(binary_error());
        }
        file.read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            // 空のファイルも 1 つの空の行として扱う
            let found = matchers.utf8.is_match(b"");
            if found != (options.output == GrepOutput::NonMatch) {
                hits.push(GrepHit {
                    path: path.to_path_buf(),
                    line: 0,
                    col: 0,
                    text: String::new(),
                });
            }
            return Ok((hits, 0));
        }
        // 通常のファイルは全体で文字コードを判定する（エディターで開くときと同じ）
        let encoding = TextEncoding::detect(&bytes, false);
        let mut snap = DocSnapshot::from_map(Arc::new(Backing::Heap(bytes)));
        snap.encoding = encoding;
        snap
    };
    let matcher = match snap.encoding {
        TextEncoding::ShiftJis => &matchers.sjis,
        _ => &matchers.utf8,
    };
    let mut binary_skipped_lines = 0;
    scan_lines(
        &snap,
        matcher,
        options.output == GrepOutput::Match,
        options.output == GrepOutput::NonMatch,
        cancelled,
        |hit| {
            if hit.nul {
                // NUL のある行だけ読み飛ばし、続きの行はそのまま調べる
                binary_skipped_lines += 1;
                return true;
            }
            hits.push(GrepHit {
                path: path.to_path_buf(),
                line: hit.line,
                col: hit.col,
                text: hit.text,
            });
            !options.first_only && hits.len() < limit
        },
    );
    Ok((hits, binary_skipped_lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchOptions;
    use std::fs;

    /// 以前の実装（ファイルを行に分けて 1 行ずつ照合）と同じ結果を作る。
    fn grep_by_lines(path: &Path, pattern: &SearchPattern, options: &GrepOptions) -> Vec<Hit> {
        let (lines, _) = crate::buffer::read_lines(path).unwrap();
        let mut out = Vec::new();
        if lines.iter().any(|line| line.contains('\0')) {
            return out;
        }
        for (line_no, text) in lines.iter().enumerate() {
            let mut push = |byte: usize, text: &str| {
                let mut chars = text.chars();
                let mut snippet: String = chars.by_ref().take(300).collect();
                if chars.next().is_some() {
                    snippet.push('…');
                }
                out.push((line_no, lines[line_no][..byte].chars().count(), snippet));
            };
            let mut matches = pattern.matches(text);
            let first = matches.next();
            match options.output {
                GrepOutput::Line => {
                    if let Some(hit) = first {
                        push(hit.start(), text);
                    }
                }
                GrepOutput::Match => {
                    for hit in first.into_iter().chain(matches) {
                        push(hit.start(), hit.as_str());
                        if options.first_only {
                            break;
                        }
                    }
                }
                GrepOutput::NonMatch => {
                    if first.is_none() {
                        push(0, text);
                    }
                }
            }
            let matched = first.is_some() != (options.output == GrepOutput::NonMatch);
            if options.first_only && matched {
                break;
            }
        }
        out
    }

    type Hit = (usize, usize, String);

    fn options(root: &Path, output: GrepOutput, first_only: bool) -> GrepOptions {
        GrepOptions {
            root: root.to_path_buf(),
            recursive: false,
            include: file_patterns("*").unwrap(),
            exclude_files: file_patterns("").unwrap(),
            exclude_dirs: file_patterns("").unwrap(),
            output,
            first_only,
        }
    }

    fn regex(query: &str) -> SearchPattern {
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        SearchPattern::new(query, &options).unwrap()
    }

    #[test]
    fn grep_matches_line_by_line_reference() {
        let root = std::env::temp_dir().join(format!("vz-grep-ref-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut text = String::new();
        for i in 0..30_000 {
            match i % 1000 {
                0 => text.push_str(&format!("{i} 猫 と 猫\r\n")),
                1 => text.push_str("\r\n"),
                _ => text.push_str(&format!("{i} 猫\r\n")),
            }
        }
        fs::write(root.join("a.txt"), &text).unwrap();
        // 300 文字を超える行（抜粋の「…」）と、改行で終わるファイル
        let long = format!("{}猫と\n", "長い".repeat(200));
        fs::write(root.join("b.txt"), "猫と\n".to_string() + &long).unwrap();
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("1 猫と犬\r\n犬\r\nと猫と");
        fs::write(root.join("c.txt"), &sjis).unwrap();
        fs::write(root.join("d.txt"), "").unwrap();
        fs::write(root.join("e.bin"), "猫と\0").unwrap();
        let cancel = AtomicBool::new(false);
        for first_only in [false, true] {
            for (output, query) in [
                (GrepOutput::Line, "と"),
                (GrepOutput::Match, "と|^1 "),
                (GrepOutput::NonMatch, "猫"),
                (GrepOutput::Line, "^$"),
            ] {
                let options = options(&root, output, first_only);
                let pattern = regex(query);
                let results = grep(&pattern, &options, &cancel);
                let mut expected = Vec::new();
                for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.bin"] {
                    for hit in grep_by_lines(&root.join(name), &pattern, &options) {
                        expected.push((name.to_string(), hit));
                    }
                }
                let actual: Vec<_> = results
                    .hits
                    .iter()
                    .map(|h| {
                        let name = h.path.file_name().unwrap().to_string_lossy().into_owned();
                        (name, (h.line, h.col, h.text.clone()))
                    })
                    .collect();
                assert!(!actual.is_empty());
                assert_eq!(actual, expected, "{query} first_only={first_only}");
                assert_eq!(results.skipped, 1);
                assert!(!results.limited);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn grep_detects_binary_by_head_and_output_lines() {
        let root = std::env::temp_dir().join(format!("vz-grep-bin-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let pad = "x\n".repeat(BINARY_CHECK_LEN);
        // 先頭 8000 バイトに NUL → 読まずに飛ばす
        fs::write(root.join("a.bin"), format!("cat\0{pad}")).unwrap();
        // 後半の NUL が出力する行にある → 飛ばす
        fs::write(root.join("b.bin"), format!("{pad}cat\0\n")).unwrap();
        // 後半の NUL が出力しない行にある → テキストとして調べる（git・ripgrep と同じ）
        fs::write(root.join("c.txt"), format!("{pad}cat\n\0\n")).unwrap();
        // 一致部分の出力でも、行に NUL があれば飛ばす
        for output in [GrepOutput::Line, GrepOutput::Match] {
            let results = grep(
                &regex("cat"),
                &options(&root, output, false),
                &AtomicBool::new(false),
            );
            assert_eq!(results.skipped, 2);
            assert_eq!(results.hits.len(), 1);
            assert!(results.hits[0].path.ends_with("c.txt"));
            assert_eq!(results.hits[0].line, BINARY_CHECK_LEN);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn grep_skips_only_nul_lines_and_counts_them() {
        let root = std::env::temp_dir().join(format!("vz-grep-nul-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // 先頭 8000 バイトより後ろに、NUL 混じりの一致行が 2 行ときれいな一致行が 1 行あるファイル
        // （先頭 8000 バイト内の NUL はファイルごと読み飛ばすので、後半に置く）
        let pad = "x\n".repeat(BINARY_CHECK_LEN);
        fs::write(root.join("a.txt"), format!("{pad}cat\0\ncat\ncat\0\n")).unwrap();
        // 先頭 8000 バイトに NUL があるファイルは従来どおりファイルごと読み飛ばす
        fs::write(root.join("b.bin"), "cat\0").unwrap();
        let results = grep(
            &regex("cat"),
            &options(&root, GrepOutput::Line, false),
            &AtomicBool::new(false),
        );
        fs::remove_dir_all(root).unwrap();
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].line, BINARY_CHECK_LEN + 1);
        assert_eq!(results.binary_skipped_lines, 2);
        assert_eq!(results.skipped, 2);
        assert!(!results.limited);
    }

    #[test]
    fn grep_keeps_file_order_and_stops_at_limit() {
        let root = std::env::temp_dir().join(format!("vz-grep-limit-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // BATCH をまたぐ数のファイルに 3 件ずつ（合計は上限より多い）
        let count = RESULT_LIMIT / 3 + BATCH;
        for i in 0..count {
            fs::write(root.join(format!("{i:05}.txt")), "x\nx\nx\n").unwrap();
        }
        let results = grep(
            &regex("x"),
            &options(&root, GrepOutput::Line, false),
            &AtomicBool::new(false),
        );
        fs::remove_dir_all(root).unwrap();
        assert!(results.limited);
        assert_eq!(results.hits.len(), RESULT_LIMIT);
        for (i, hit) in results.hits.iter().enumerate() {
            let name = format!("{:05}.txt", i / 3);
            assert!(hit.path.ends_with(&name), "{i}");
            assert_eq!(hit.line, i % 3);
        }
    }

    #[test]
    fn grep_matches_filters_and_reports_character_columns() {
        let root = std::env::temp_dir().join(format!("vz-grep-{}", std::process::id()));
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join(".git/ignored.txt"), "猫").unwrap();
        fs::write(root.join("sub/a.txt"), "字 猫 猫").unwrap();
        fs::write(root.join("ignored.log"), "猫").unwrap();
        fs::write(root.join("ignored.txt"), "猫").unwrap();
        let options = GrepOptions {
            root: root.clone(),
            recursive: true,
            include: file_patterns("*.txt").unwrap(),
            exclude_files: file_patterns("ignored*").unwrap(),
            exclude_dirs: file_patterns(".git").unwrap(),
            output: GrepOutput::Match,
            first_only: false,
        };
        let pattern = SearchPattern::new("猫", &SearchOptions::default()).unwrap();
        let results = grep(&pattern, &options, &AtomicBool::new(false));
        fs::remove_dir_all(root).unwrap();
        assert_eq!(results.hits.len(), 2);
        assert_eq!(results.hits[0].col, 2);
        assert_eq!(results.hits[1].col, 4);
        assert!(results.hits[0].path.ends_with("sub/a.txt"));
        assert_eq!(
            results.hits[0].path.strip_prefix(&results.root).ok(),
            Some(Path::new("sub").join("a.txt").as_path())
        );
    }
}
