//! 起動引数で開くファイルと、`-g` で指定した行・桁。

use crate::buffer::TextPos;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// 起動時に開くファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTarget {
    pub path: PathBuf,
    /// 開いた後のカーソル位置（0 始まりの行, 文字位置）。指定が無ければ None
    pub pos: Option<TextPos>,
}

/// 起動引数を開くファイルにする。`-g` / `--goto` は次の 1 つを `ファイル:行[:桁]` として読む。
/// `--` より後はすべてファイル名。
pub fn open_targets(args: impl IntoIterator<Item = OsString>) -> Vec<OpenTarget> {
    let mut targets = Vec::new();
    let mut options = true;
    let mut goto = false;
    for arg in args {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "-g" || arg == "--goto") {
            goto = true;
        } else if std::mem::take(&mut goto) {
            targets.push(parse_goto(&arg));
        } else {
            targets.push(OpenTarget {
                path: arg.into(),
                pos: None,
            });
        }
    }
    targets
}

/// `ファイル:行[:桁]`（1 始まり）。行は `10-20` の範囲でもよく、先頭の行を使う。
/// 行が読めなければ全体をファイル名とする（`C:\a.txt` のドライブ名は行にならない）。
fn parse_goto(arg: &OsStr) -> OpenTarget {
    let whole = || OpenTarget {
        path: arg.into(),
        pos: None,
    };
    let Some((rest, last)) = arg.to_str().and_then(split_number) else {
        return whole();
    };
    let (path, line, col) = match split_number(rest) {
        Some((path, line)) => (path, line, last),
        None => (rest, last, 1),
    };
    OpenTarget {
        path: path.into(),
        pos: Some((line.saturating_sub(1), col.saturating_sub(1))),
    }
}

/// 末尾の `:数` を分ける。
fn split_number(s: &str) -> Option<(&str, usize)> {
    let (rest, number) = s.rsplit_once(':')?;
    let (first, last) = number.split_once('-').unwrap_or((number, "0"));
    last.parse::<usize>().ok()?;
    (!rest.is_empty()).then_some((rest, first.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(args: &[&str]) -> Vec<(String, Option<TextPos>)> {
        open_targets(args.iter().map(OsString::from))
            .into_iter()
            .map(|t| (t.path.to_string_lossy().into_owned(), t.pos))
            .collect()
    }

    #[test]
    fn goto_reads_line_and_column_of_the_next_file_only() {
        assert_eq!(
            targets(&[
                "-g",
                r"C:\src\a.rs:10:5",
                "b.rs:3",
                "--goto",
                "日本 語.txt:7"
            ]),
            [
                (r"C:\src\a.rs".into(), Some((9, 4))),
                ("b.rs:3".into(), None),
                ("日本 語.txt".into(), Some((6, 0))),
            ]
        );
    }

    #[test]
    fn goto_accepts_ranges_and_keeps_paths_without_a_line() {
        for (arg, path, pos) in [
            ("a.rs:10-20", "a.rs", Some((9, 0))),
            ("a.rs:0:0", "a.rs", Some((0, 0))),
            (r"C:\a.rs", r"C:\a.rs", None),
            ("a.rs:x", "a.rs:x", None),
            ("a.rs:", "a.rs:", None),
            (":10", ":10", None),
        ] {
            assert_eq!(targets(&["-g", arg]), [(path.to_string(), pos)], "{arg}");
        }
    }

    #[test]
    fn everything_after_the_separator_is_a_file() {
        assert_eq!(
            targets(&["a", "--", "-g", "b:1", "--"]),
            ["a", "-g", "b:1", "--"].map(|p| (p.to_string(), None))
        );
        assert!(targets(&["-g"]).is_empty());
    }
}
