//! 起動引数で開くファイルと、`ファイル:行[:桁]` で指定した行・桁。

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

/// 起動引数を開くファイルにする。`ファイル:行[:桁]` は位置として読む（[`parse_file`]）。
/// `--` より後はすべてファイル名。
pub fn open_targets(args: impl IntoIterator<Item = OsString>) -> Vec<OpenTarget> {
    let mut targets = Vec::new();
    let mut options = true;
    for arg in args {
        if options && arg == "--" {
            options = false;
        } else if options {
            targets.push(parse_file(arg));
        } else {
            targets.push(OpenTarget {
                path: arg.into(),
                pos: None,
            });
        }
    }
    targets
}

/// 末尾の `:行[:桁]` を位置として読む。引数と同じ名前のものが実在すれば、全体をファイル名とする。
fn parse_file(arg: OsString) -> OpenTarget {
    let position = split_position(&arg);
    let path = PathBuf::from(arg);
    match position {
        Some(target) if !path.exists() => target,
        _ => OpenTarget { path, pos: None },
    }
}

/// `ファイル:行[:桁]`（1 始まり）を分ける。行が読めなければ None
/// （`C:\a.txt` のドライブ名は行にならない）。
fn split_position(arg: &OsStr) -> Option<OpenTarget> {
    let (rest, last) = split_number(arg.to_str()?)?;
    let (path, line, col) = match split_number(rest) {
        Some((path, line)) => (path, line, last),
        None => (rest, last, 1),
    };
    Some(OpenTarget {
        path: path.into(),
        pos: Some((line.saturating_sub(1), col.saturating_sub(1))),
    })
}

/// 末尾の `:数` を分ける。数は符号なしの数字だけで、int（32 ビット）の範囲。
fn split_number(s: &str) -> Option<(&str, usize)> {
    let (rest, number) = s.rsplit_once(':')?;
    if rest.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: i32 = number.parse().ok()?;
    Some((rest, usize::try_from(number).ok()?))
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
    fn position_is_read_from_trailing_numbers() {
        for (arg, path, pos) in [
            ("a.txt:10", "a.txt", Some((9, 0))),
            ("a.txt:10:23", "a.txt", Some((9, 22))),
            ("a.txt", "a.txt", None),
            ("b a.txt", "b a.txt", None),
            ("日本 語.txt:7", "日本 語.txt", Some((6, 0))),
            (r"C:\src\a.rs", r"C:\src\a.rs", None),
            (r"C:\src\a.rs:10:5", r"C:\src\a.rs", Some((9, 4))),
            ("a.txt:0:0", "a.txt", Some((0, 0))),
            ("a.txt:2147483647", "a.txt", Some((2147483646, 0))),
            // 数値でない・int の範囲外なら、全体がファイル名
            ("a.txt:2147483648", "a.txt:2147483648", None),
            ("a.txt:x", "a.txt:x", None),
            ("a.txt:", "a.txt:", None),
            ("a.txt:+1", "a.txt:+1", None),
            ("a.txt:-1", "a.txt:-1", None),
            (":10", ":10", None),
            // `:` を含むファイル名にも位置を付けられる
            ("b:a.txt", "b:a.txt", None),
            ("b:a.txt:10:23", "b:a.txt", Some((9, 22))),
        ] {
            assert_eq!(targets(&[arg]), [(path.to_string(), pos)], "{arg}");
        }
    }

    /// Windows では作れない名前
    #[cfg(unix)]
    #[test]
    fn existing_file_named_like_a_position_is_opened_as_is() {
        let dir = std::env::temp_dir().join(format!("vz-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let arg = dir.join("a.txt:10").to_string_lossy().into_owned();
        std::fs::write(&arg, "a").unwrap();
        assert_eq!(targets(&[&arg]), [(arg.clone(), None)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn everything_after_the_separator_is_a_file() {
        assert_eq!(
            targets(&["a", "--", "--log", "b:1:2", "--"]),
            ["a", "--log", "b:1:2", "--"].map(|p| (p.to_string(), None))
        );
    }
}
