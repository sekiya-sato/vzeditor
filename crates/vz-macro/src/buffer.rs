//! GUI と TUI で同じ働きにする、文書（`TextBuffer`）を直接扱うコマンド。
//! 行移動・選択・検索・置換・問い合わせ。キーと同じ働きのコマンドは各画面が処理する。

use crate::api::{bool_arg, int_arg, str_arg, Value};
use std::path::{Path, PathBuf};
use vz_core::buffer::TextBuffer;
use vz_core::search::{SearchOptions, SearchPattern};

/// 1 始まりの番号を 0 始まりの位置にする（1 未満は先頭）。
fn index(n: i64) -> usize {
    usize::try_from(n.saturating_sub(1)).unwrap_or(0)
}

fn count(n: usize) -> Value {
    Value::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

fn pattern(args: &[Value]) -> Result<SearchPattern, String> {
    let options = SearchOptions {
        case_sensitive: true,
        regex: bool_arg(args, 1),
        ..SearchOptions::default()
    };
    SearchPattern::new(str_arg(args, 0), &options)
}

fn not_huge(buf: &TextBuffer) -> Result<(), String> {
    if buf.is_huge() {
        return Err("巨大ファイルでは検索・置換のコマンドを使えません".to_owned());
    }
    Ok(())
}

/// `query.open_files` の値（開いている文書のフルパス。無題は空）。
pub fn open_files<'a>(buffers: impl Iterator<Item = &'a TextBuffer>) -> Value {
    Value::List(
        buffers
            .map(|b| file_info(b.file_path.as_deref(), "query.file_path"))
            .collect(),
    )
}

/// `file.switch` で切り替える文書の番号。フルパス・ファイル名の一致（大文字小文字を区別しない）、
/// ファイル名の部分一致、フルパスの部分一致の順に、タブの順で最初のものを選ぶ。
pub fn find_buffer<'a>(
    buffers: impl Iterator<Item = &'a TextBuffer>,
    pattern: &str,
) -> Option<usize> {
    let pattern = pattern.to_lowercase();
    if pattern.is_empty() {
        return None;
    }
    let names: Vec<(String, String)> = buffers
        .map(|b| {
            let path = b.file_path.as_deref();
            (
                file_info(path, "query.file_path").to_lowercase(),
                file_info(path, "query.file_name").to_lowercase(),
            )
        })
        .collect();
    (0..3).find_map(|step| {
        names.iter().position(|(path, name)| {
            !name.is_empty()
                && match step {
                    0 => *path == pattern || *name == pattern,
                    1 => name.contains(&pattern),
                    _ => path.contains(&pattern),
                }
        })
    })
}

/// ファイルのパス・名前・フォルダ（`query.file_*`・`query.dir_name`）。無題は空。
/// Windows の `\\?\` は外して見せる。
fn file_info(path: Option<&Path>, id: &str) -> String {
    let Some(path) = path else {
        return String::new();
    };
    let text = path.to_string_lossy();
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else {
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
    };
    let part = match id {
        "query.file_path" => Some(plain.as_os_str()),
        "query.file_name" => plain.file_name(),
        "query.file_stem" => plain.file_stem(),
        "query.file_ext" => plain.extension(),
        "query.file_dir" => plain.parent().map(Path::as_os_str),
        _ => plain.parent().and_then(Path::file_name),
    };
    part.map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `id` のコマンドを文書に当てる。文書を直接扱うコマンドでなければ None。
pub fn buffer_command(
    buf: &mut TextBuffer,
    id: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match id {
        "cursor.goto" => {
            buf.clear_selection();
            buf.set_cursor(index(int_arg(args, 0)), index(int_arg(args, 1)));
            Ok(Value::Unit)
        }
        "select.clear" => {
            buf.clear_selection();
            Ok(Value::Unit)
        }
        "select.line" => {
            buf.select_line(buf.cursor_pos().0);
            Ok(Value::Unit)
        }
        "select.word" => {
            buf.select_word_at_cursor();
            Ok(Value::Unit)
        }
        "search.find" | "search.find_prev" => not_huge(buf).and_then(|()| {
            let found = pattern(args)?.find(buf, id == "search.find_prev", false);
            if let Some((start, end)) = found {
                buf.select_range(start, end);
            }
            Ok(Value::Bool(found.is_some()))
        }),
        "search.replace_all" => not_huge(buf).and_then(|()| {
            let options = SearchOptions {
                case_sensitive: true,
                regex: bool_arg(args, 2),
                ..SearchOptions::default()
            };
            let pattern = SearchPattern::new(str_arg(args, 0), &options)?;
            Ok(count(pattern.replace_all(buf, None, str_arg(args, 1))))
        }),
        "query.line" => Ok(Value::Str(buf.current_line_str().into_owned())),
        "query.line_text" => {
            let n = int_arg(args, 0);
            let text = if n >= 1 {
                buf.line(index(n)).into_owned()
            } else {
                String::new()
            };
            Ok(Value::Str(text))
        }
        "query.line_count" => Ok(count(buf.line_count())),
        "query.cursor_line" => Ok(count(buf.cursor_pos().0 + 1)),
        "query.cursor_col" => Ok(count(buf.cursor_pos().1 + 1)),
        "query.selected_text" => Ok(Value::Str(buf.selected_text().unwrap_or_default())),
        "query.has_selection" => Ok(Value::Bool(buf.has_selection())),
        "query.selection_start_line" | "query.selection_end_line" => {
            let cursor = buf.cursor_pos();
            let (start, end) = buf.selection_range().unwrap_or((cursor, cursor));
            let pos = if id == "query.selection_start_line" {
                start
            } else {
                end
            };
            Ok(count(pos.0 + 1))
        }
        "query.line_length" => Ok(count(buf.line_char_len(buf.cursor_pos().0))),
        "query.word" => {
            let (start, end) = buf.word_range_at(buf.cursor_pos());
            let word = buf
                .current_line_str()
                .chars()
                .skip(start)
                .take(end - start)
                .collect();
            Ok(Value::Str(word))
        }
        "query.is_modified" => Ok(Value::Bool(buf.dirty)),
        "query.encoding" => Ok(Value::Str(buf.encoding.label().to_owned())),
        "query.line_ending" => Ok(Value::Str(
            match buf.line_ending {
                "\r\n" => "CRLF",
                "\r" => "CR",
                _ => "LF",
            }
            .to_owned(),
        )),
        _ if id.starts_with("query.file_") || id == "query.dir_name" => {
            Ok(Value::Str(file_info(buf.file_path.as_deref(), id)))
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Value {
        Value::Str(text.to_owned())
    }

    #[test]
    fn test_buffer_commands() {
        let mut buf = TextBuffer::from_lines(vec!["foo bar".into(), "baz foo".into()]);
        let run = |buf: &mut TextBuffer, id: &str, args: &[Value]| {
            buffer_command(buf, id, args).unwrap().unwrap()
        };
        assert_eq!(run(&mut buf, "query.line_count", &[]), Value::Int(2));
        run(&mut buf, "cursor.goto", &[Value::Int(2), Value::Int(5)]);
        assert_eq!(run(&mut buf, "query.cursor_line", &[]), Value::Int(2));
        assert_eq!(run(&mut buf, "query.cursor_col", &[]), Value::Int(5));
        assert_eq!(run(&mut buf, "query.line", &[]), s("baz foo"));
        assert_eq!(
            run(&mut buf, "query.line_text", &[Value::Int(1)]),
            s("foo bar")
        );
        assert_eq!(run(&mut buf, "query.line_text", &[Value::Int(0)]), s(""));
        assert_eq!(
            run(&mut buf, "search.find_prev", &[s("o+"), Value::Bool(true)]),
            Value::Bool(true)
        );
        assert_eq!(run(&mut buf, "query.selected_text", &[]), s("oo"));
        assert_eq!(run(&mut buf, "query.cursor_line", &[]), Value::Int(1));
        assert_eq!(
            run(&mut buf, "search.find", &[s("FOO"), Value::Bool(false)]),
            Value::Bool(false)
        );
        assert_eq!(
            run(
                &mut buf,
                "search.replace_all",
                &[s("foo"), s("x"), Value::Bool(false)]
            ),
            Value::Int(2)
        );
        assert_eq!(buf.text_lines(), ["x bar", "baz x"]);
        run(&mut buf, "select.line", &[]);
        assert_eq!(run(&mut buf, "query.has_selection", &[]), Value::Bool(true));
        run(&mut buf, "select.clear", &[]);
        assert_eq!(
            run(&mut buf, "query.has_selection", &[]),
            Value::Bool(false)
        );
        assert!(buffer_command(&mut buf, "cursor.home", &[]).is_none());
    }

    #[test]
    fn test_file_and_cursor_queries() {
        let mut buf = TextBuffer::from_lines(vec!["let foo_bar = 1;".into(), "x".into()]);
        let run = |buf: &mut TextBuffer, id: &str| buffer_command(buf, id, &[]).unwrap().unwrap();
        for id in ["query.file_path", "query.file_name", "query.dir_name"] {
            assert_eq!(run(&mut buf, id), s(""), "{id}");
        }
        let dir = std::env::temp_dir().join("src");
        buf.file_path = Some(dir.join("main.rs"));
        let shown = |p: &Path| p.to_string_lossy().into_owned();
        assert_eq!(
            run(&mut buf, "query.file_path"),
            s(&shown(&dir.join("main.rs")))
        );
        assert_eq!(run(&mut buf, "query.file_dir"), s(&shown(&dir)));
        assert_eq!(run(&mut buf, "query.file_name"), s("main.rs"));
        assert_eq!(run(&mut buf, "query.file_stem"), s("main"));
        assert_eq!(run(&mut buf, "query.file_ext"), s("rs"));
        assert_eq!(run(&mut buf, "query.dir_name"), s("src"));
        assert_eq!(run(&mut buf, "query.is_modified"), Value::Bool(false));
        assert_eq!(run(&mut buf, "query.encoding"), s("UTF-8"));
        assert_eq!(run(&mut buf, "query.line_ending"), s("LF"));

        buf.set_cursor(0, 6);
        assert_eq!(run(&mut buf, "query.word"), s("foo_bar"));
        assert!(!buf.has_selection());
        assert_eq!(run(&mut buf, "query.line_length"), Value::Int(16));
        assert_eq!(run(&mut buf, "query.selection_start_line"), Value::Int(1));
        buf.select_range((0, 2), (1, 1));
        assert_eq!(run(&mut buf, "query.selection_start_line"), Value::Int(1));
        assert_eq!(run(&mut buf, "query.selection_end_line"), Value::Int(2));
    }

    #[cfg(windows)]
    #[test]
    fn test_file_info_strips_verbatim_prefix() {
        let path = Path::new(r"\\?\C:\work\a.txt");
        assert_eq!(file_info(Some(path), "query.file_path"), r"C:\work\a.txt");
        assert_eq!(file_info(Some(path), "query.dir_name"), "work");
        let unc = Path::new(r"\\?\UNC\server\share\b.md");
        assert_eq!(file_info(Some(unc), "query.file_dir"), r"\\server\share\");
    }

    #[test]
    fn test_find_buffer_prefers_exact_then_partial() {
        let named = |path: &str| {
            let mut buf = TextBuffer::new();
            buf.file_path = Some(PathBuf::from(path));
            buf
        };
        let bufs = [
            TextBuffer::new(),
            named("work/old-memo.txt"),
            named("work/memo.txt"),
            named("docs/dir-commic.txt"),
        ];
        let find = |p: &str| find_buffer(bufs.iter(), p);
        assert_eq!(find("memo.txt"), Some(2));
        assert_eq!(find("MEMO.TXT"), Some(2));
        assert_eq!(find("memo"), Some(1));
        assert_eq!(find("commic"), Some(3));
        assert_eq!(find("docs"), Some(3));
        assert_eq!(find("none.txt"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn test_open_files_lists_paths() {
        let mut a = TextBuffer::new();
        a.file_path = Some(PathBuf::from("a.txt"));
        let b = TextBuffer::new();
        assert_eq!(
            open_files([&a, &b].into_iter()),
            Value::List(vec!["a.txt".into(), String::new()])
        );
    }
}
