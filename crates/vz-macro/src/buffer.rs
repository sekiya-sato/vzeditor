//! GUI と TUI で同じ働きにする、文書（`TextBuffer`）を直接扱うコマンド。
//! 行移動・選択・検索・置換・問い合わせ。キーと同じ働きのコマンドは各画面が処理する。

use crate::api::{bool_arg, int_arg, str_arg, Value};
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
}
