//! Editor Command API: スクリプトから呼べるコマンドの一覧と、本体が実装する `MacroHost`。
//!
//! コマンドはこの表（`COMMANDS`）の 1 か所だけに書く。スクリプト言語への登録・ヘルプ・
//! 記録からの生成・旧形式の変換は、すべてこの表から作る。ID（`cursor.home` など）は言語に依存しない。

/// コマンドの引数・戻り値の値。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Unit,
    Bool(bool),
    Int(i64),
    Str(String),
    /// 文字列の配列（戻り値だけ）
    List(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Unit,
    Bool,
    Int,
    Str,
    List,
}

impl ValueType {
    fn label(self) -> &'static str {
        match self {
            ValueType::Unit => "なし",
            ValueType::Bool => "真偽",
            ValueType::Int => "整数",
            ValueType::Str => "文字列",
            ValueType::List => "文字列の配列",
        }
    }

    fn matches(self, value: &Value) -> bool {
        matches!(
            (self, value),
            (ValueType::Unit, Value::Unit)
                | (ValueType::Bool, Value::Bool(_))
                | (ValueType::Int, Value::Int(_))
                | (ValueType::Str, Value::Str(_))
                | (ValueType::List, Value::List(_))
        )
    }
}

/// 引数を省いたときの値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgDefault {
    /// 省けない
    Required,
    Int(i64),
    Bool(bool),
}

#[derive(Debug, Clone, Copy)]
pub struct Arg {
    pub name: &'static str,
    pub ty: ValueType,
    pub default: ArgDefault,
}

/// コマンド 1 件の定義。
#[derive(Debug)]
pub struct CommandSpec {
    /// 言語に依存しない ID（例: `cursor.home`）
    pub id: &'static str,
    /// スクリプトで見せる名前（`editor.move_home()`）
    pub method: &'static str,
    pub args: &'static [Arg],
    pub returns: ValueType,
    /// 同じ働きのキー（例: `Ctrl+Home`）。記録したキーをこのコマンドに変換する。
    /// 本体（GUI）はこのキーを画面へ流して実行する
    pub key: Option<&'static str>,
    pub summary: &'static str,
    pub example: &'static str,
}

impl CommandSpec {
    /// 最初の引数が回数（`n`）なら true。続けて記録した同じ操作を回数にまとめる。
    pub fn has_count(&self) -> bool {
        self.args.first().is_some_and(|a| a.name == "n")
    }

    /// ヘルプに出す呼び出し方（例: `editor.move_down(n = 1)`）。
    pub fn signature(&self) -> String {
        let args: Vec<String> = self
            .args
            .iter()
            .map(|a| match a.default {
                ArgDefault::Required => a.name.to_owned(),
                ArgDefault::Int(v) => format!("{} = {v}", a.name),
                ArgDefault::Bool(v) => format!("{} = {v}", a.name),
            })
            .collect();
        let ret = match self.returns {
            ValueType::Unit => String::new(),
            ty => format!(" → {}", ty.label()),
        };
        format!("editor.{}({}){ret}", self.method, args.join(", "))
    }

    /// 省いた引数を既定値で埋め、型を確かめる。
    pub fn complete_args(&self, mut args: Vec<Value>) -> Result<Vec<Value>, String> {
        if args.len() > self.args.len() {
            return Err(format!(
                "{} の引数が多すぎます（{} 個まで）",
                self.method,
                self.args.len()
            ));
        }
        for arg in &self.args[args.len()..] {
            args.push(match arg.default {
                ArgDefault::Required => {
                    return Err(format!("{} の引数 {} がありません", self.method, arg.name))
                }
                ArgDefault::Int(v) => Value::Int(v),
                ArgDefault::Bool(v) => Value::Bool(v),
            });
        }
        for (arg, value) in self.args.iter().zip(&args) {
            if !arg.ty.matches(value) {
                return Err(format!(
                    "{} の引数 {} は{}で指定してください",
                    self.method,
                    arg.name,
                    arg.ty.label()
                ));
            }
        }
        Ok(args)
    }
}

/// 本体（GUI / TUI）が実装する。呼ばれるのは本体のスレッド。
pub trait MacroHost {
    /// コマンドを実行する。`args` は `complete_args` 済み（数・型がそろっている）。
    fn execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String>;
    /// 後のフレームで結果を返すコマンド。未対応なら通常の execute に渡す。
    fn defer(&mut self, _id: &str, _args: &[Value]) -> Result<Option<PendingReply>, String> {
        Ok(None)
    }
    /// `print` と `editor.message` の文字列（ステータスバーに出す）。
    fn message(&mut self, text: &str);
}

pub type DeferredReply = std::sync::mpsc::Sender<Result<Value, String>>;
pub type PendingReply = std::sync::mpsc::Receiver<Result<Value, String>>;

const N: Arg = Arg {
    name: "n",
    ty: ValueType::Int,
    default: ArgDefault::Int(1),
};
const TEXT: Arg = Arg {
    name: "text",
    ty: ValueType::Str,
    default: ArgDefault::Required,
};
const PATTERN: Arg = Arg {
    name: "pattern",
    ty: ValueType::Str,
    default: ArgDefault::Required,
};
const REGEX: Arg = Arg {
    name: "regex",
    ty: ValueType::Bool,
    default: ArgDefault::Bool(false),
};

macro_rules! cmd {
    ($id:literal, $method:literal, [$($arg:expr),*], $ret:ident, $key:expr, $summary:literal, $example:literal) => {
        CommandSpec {
            id: $id,
            method: $method,
            args: &[$($arg),*],
            returns: ValueType::$ret,
            key: $key,
            summary: $summary,
            example: $example,
        }
    };
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd!(
        "cursor.up",
        "move_up",
        [N],
        Unit,
        Some("Up"),
        "カーソルを上へ n 行（↑）",
        "editor.move_up();"
    ),
    cmd!(
        "cursor.down",
        "move_down",
        [N],
        Unit,
        Some("Down"),
        "カーソルを下へ n 行（↓）",
        "editor.move_down(3);"
    ),
    cmd!(
        "cursor.left",
        "move_left",
        [N],
        Unit,
        Some("Left"),
        "カーソルを左へ n 文字（←）",
        "editor.move_left();"
    ),
    cmd!(
        "cursor.right",
        "move_right",
        [N],
        Unit,
        Some("Right"),
        "カーソルを右へ n 文字（→）",
        "editor.move_right(2);"
    ),
    cmd!(
        "cursor.home",
        "move_home",
        [],
        Unit,
        Some("Home"),
        "行頭へ（Home）",
        "editor.move_home();"
    ),
    cmd!(
        "cursor.end",
        "move_end",
        [],
        Unit,
        Some("End"),
        "行末へ（End）",
        "editor.move_end();"
    ),
    cmd!(
        "cursor.word_left",
        "move_word_left",
        [N],
        Unit,
        Some("Ctrl+Left"),
        "前の単語へ（Ctrl+←）",
        "editor.move_word_left();"
    ),
    cmd!(
        "cursor.word_right",
        "move_word_right",
        [N],
        Unit,
        Some("Ctrl+Right"),
        "次の単語へ（Ctrl+→）",
        "editor.move_word_right();"
    ),
    cmd!(
        "cursor.top",
        "move_top",
        [],
        Unit,
        Some("Ctrl+Home"),
        "文書の先頭へ（Ctrl+Home）",
        "editor.move_top();"
    ),
    cmd!(
        "cursor.bottom",
        "move_bottom",
        [],
        Unit,
        Some("Ctrl+End"),
        "文書の末尾へ（Ctrl+End）",
        "editor.move_bottom();"
    ),
    cmd!(
        "cursor.page_up",
        "page_up",
        [N],
        Unit,
        Some("PageUp"),
        "1 画面上へ（PageUp）",
        "editor.page_up();"
    ),
    cmd!(
        "cursor.page_down",
        "page_down",
        [N],
        Unit,
        Some("PageDown"),
        "1 画面下へ（PageDown）",
        "editor.page_down();"
    ),
    cmd!(
        "cursor.goto",
        "goto_line",
        [
            Arg {
                name: "line",
                ty: ValueType::Int,
                default: ArgDefault::Required
            },
            Arg {
                name: "col",
                ty: ValueType::Int,
                default: ArgDefault::Int(1)
            }
        ],
        Unit,
        None,
        "line 行 col 桁目へ（1 から数える）",
        "editor.goto_line(10);"
    ),
    cmd!(
        "select.begin",
        "select_begin",
        [],
        Unit,
        None,
        "範囲選択を始める（以後の移動で選択を広げる）",
        "editor.select_begin(); editor.move_end();"
    ),
    cmd!(
        "select.clear",
        "select_clear",
        [],
        Unit,
        None,
        "範囲選択を解除する",
        "editor.select_clear();"
    ),
    cmd!(
        "select.all",
        "select_all",
        [],
        Unit,
        Some("Ctrl+A"),
        "すべて選択（Ctrl+A）",
        "editor.select_all();"
    ),
    cmd!(
        "select.line",
        "select_line",
        [],
        Unit,
        None,
        "今の行を選択する（改行を含む）",
        "editor.select_line();"
    ),
    cmd!(
        "select.word",
        "select_word",
        [],
        Unit,
        None,
        "カーソル位置の単語を選択する",
        "editor.select_word();"
    ),
    cmd!(
        "edit.insert",
        "insert",
        [TEXT],
        Unit,
        None,
        "文字列を入れる（選択中は置き換え。\\n で改行）",
        "editor.insert(\"※ 要確認\");"
    ),
    cmd!(
        "edit.newline",
        "newline",
        [],
        Unit,
        Some("Enter"),
        "改行（自動インデントの設定に従う。Enter）",
        "editor.newline();"
    ),
    cmd!(
        "edit.backspace",
        "backspace",
        [N],
        Unit,
        Some("Backspace"),
        "カーソルの左を n 文字削除（BS）",
        "editor.backspace();"
    ),
    cmd!(
        "edit.delete",
        "delete",
        [N],
        Unit,
        Some("Delete"),
        "カーソル位置を n 文字削除（Del）",
        "editor.delete(2);"
    ),
    cmd!(
        "edit.delete_line",
        "delete_line",
        [],
        Unit,
        None,
        "今の行を削除する",
        "editor.delete_line();"
    ),
    cmd!(
        "edit.duplicate_line",
        "duplicate_line",
        [],
        Unit,
        None,
        "今の行を複製する",
        "editor.duplicate_line();"
    ),
    cmd!(
        "clipboard.cut",
        "cut",
        [],
        Unit,
        Some("Ctrl+X"),
        "切り取り（選択が無ければ行。Ctrl+X）",
        "editor.cut();"
    ),
    cmd!(
        "clipboard.copy",
        "copy",
        [],
        Unit,
        Some("Ctrl+C"),
        "コピー（選択が無ければ行。Ctrl+C）",
        "editor.copy();"
    ),
    cmd!(
        "clipboard.paste",
        "paste",
        [],
        Unit,
        Some("Ctrl+V"),
        "貼り付け（Ctrl+V）",
        "editor.paste();"
    ),
    cmd!(
        "search.find_clipboard",
        "find_clipboard",
        [],
        Bool,
        None,
        "クリップボードの1行目を下、次に上へ検索（GUIエディター）",
        "if editor.find_clipboard() { editor.move_end(); }"
    ),
    cmd!(
        "search.find",
        "find",
        [PATTERN, REGEX],
        Bool,
        None,
        "下へ検索して選択する（大文字小文字を区別）。見つからなければ false",
        "if editor.find(\"TODO\") { editor.insert(\"DONE\"); }"
    ),
    cmd!(
        "search.find_prev",
        "find_prev",
        [PATTERN, REGEX],
        Bool,
        None,
        "上へ検索して選択する。見つからなければ false",
        "editor.find_prev(\"^#\", true);"
    ),
    cmd!(
        "search.replace_all",
        "replace_all",
        [
            PATTERN,
            Arg {
                name: "text",
                ty: ValueType::Str,
                default: ArgDefault::Required
            },
            REGEX
        ],
        Int,
        None,
        "文書全体を置換し、置換した数を返す",
        "let n = editor.replace_all(\"foo\", \"bar\");"
    ),
    cmd!(
        "query.line",
        "line",
        [],
        Str,
        None,
        "今の行の文字列",
        "let s = editor.line();"
    ),
    cmd!(
        "query.line_text",
        "line_text",
        [Arg {
            name: "line",
            ty: ValueType::Int,
            default: ArgDefault::Required
        }],
        Str,
        None,
        "line 行目の文字列（範囲外は空）",
        "let s = editor.line_text(1);"
    ),
    cmd!(
        "query.line_count",
        "line_count",
        [],
        Int,
        None,
        "行数",
        "for i in 0..editor.line_count() { }"
    ),
    cmd!(
        "query.cursor_line",
        "cursor_line",
        [],
        Int,
        None,
        "カーソルの行（1 から）",
        "let y = editor.cursor_line();"
    ),
    cmd!(
        "query.cursor_col",
        "cursor_col",
        [],
        Int,
        None,
        "カーソルの桁（1 から。文字数）",
        "let x = editor.cursor_col();"
    ),
    cmd!(
        "query.selected_text",
        "selected_text",
        [],
        Str,
        None,
        "選択中の文字列（無ければ空）",
        "let s = editor.selected_text();"
    ),
    cmd!(
        "query.has_selection",
        "has_selection",
        [],
        Bool,
        None,
        "選択中なら true",
        "if editor.has_selection() { editor.cut(); }"
    ),
    cmd!(
        "query.selection_start_line",
        "selection_start_line",
        [],
        Int,
        None,
        "選択の先頭の行（1 から。選択が無ければカーソルの行）",
        "let a = editor.selection_start_line();"
    ),
    cmd!(
        "query.selection_end_line",
        "selection_end_line",
        [],
        Int,
        None,
        "選択の末尾の行（1 から。選択が無ければカーソルの行）",
        "let b = editor.selection_end_line();"
    ),
    cmd!(
        "query.line_length",
        "line_length",
        [],
        Int,
        None,
        "今の行の文字数",
        "if editor.cursor_col() > editor.line_length() { }"
    ),
    cmd!(
        "query.word",
        "word",
        [],
        Str,
        None,
        "カーソル位置の単語（選択は変えない）",
        "let w = editor.word();"
    ),
    cmd!(
        "query.file_path",
        "file_path",
        [],
        Str,
        None,
        "編集中のファイルのフルパス（無題は空）",
        "if editor.file_path() == \"\" { editor.message(\"無題です\"); }"
    ),
    cmd!(
        "query.file_name",
        "file_name",
        [],
        Str,
        None,
        "ファイル名（例: main.rs。無題は空）",
        "let name = editor.file_name();"
    ),
    cmd!(
        "query.file_stem",
        "file_stem",
        [],
        Str,
        None,
        "拡張子を除いたファイル名（例: main）",
        "let stem = editor.file_stem();"
    ),
    cmd!(
        "query.file_ext",
        "file_ext",
        [],
        Str,
        None,
        "拡張子（点なし。例: rs。無ければ空）",
        "if editor.file_ext() == \"md\" { }"
    ),
    cmd!(
        "query.file_dir",
        "file_dir",
        [],
        Str,
        None,
        "ファイルのあるフォルダのフルパス（無題は空）",
        "let dir = editor.file_dir();"
    ),
    cmd!(
        "query.dir_name",
        "dir_name",
        [],
        Str,
        None,
        "ファイルのあるフォルダの名前（例: src）",
        "if editor.dir_name() == \"docs\" { }"
    ),
    cmd!(
        "query.open_files",
        "open_files",
        [],
        List,
        None,
        "VZ で開いているファイルのフルパスの配列（タブの順。無題は空）",
        "for f in editor.open_files() { print(f); }"
    ),
    cmd!(
        "file.switch",
        "switch_file",
        [Arg {
            name: "name",
            ty: ValueType::Str,
            default: ArgDefault::Required
        }],
        Bool,
        None,
        "開いているファイルに切り替える（ファイル名・フルパスの一致、無ければ部分一致。大文字小文字は区別しない）。無ければ false",
        "if editor.switch_file(\"memo.txt\") { editor.move_bottom(); }"
    ),
    cmd!(
        "query.is_modified",
        "is_modified",
        [],
        Bool,
        None,
        "未保存の変更があれば true",
        "if editor.is_modified() { editor.message(\"未保存\"); }"
    ),
    cmd!(
        "query.encoding",
        "encoding",
        [],
        Str,
        None,
        "文字コード（\"UTF-8\"・\"UTF-8 BOM\"・\"Shift_JIS\"）",
        "if editor.encoding() == \"Shift_JIS\" { }"
    ),
    cmd!(
        "query.line_ending",
        "line_ending",
        [],
        Str,
        None,
        "改行コード（\"CRLF\"・\"LF\"・\"CR\"）",
        "let nl = editor.line_ending();"
    ),
    cmd!(
        "ui.alert",
        "alert",
        [TEXT],
        Unit,
        None,
        "通知を表示し、OK・Enter・Esc を待つ（GUIエディター）",
        "editor.alert(\"見つかりませんでした\");"
    ),
    cmd!(
        "ui.confirm",
        "confirm",
        [TEXT],
        Bool,
        None,
        "確認を表示し、Enter・Y で継続、N・Esc で中止（GUIエディター）",
        "if !editor.confirm(\"継続しますか？\") { return; }"
    ),
    cmd!(
        "ui.message",
        "message",
        [TEXT],
        Unit,
        None,
        "ステータスバーに出す（print も同じ）",
        "editor.message(\"完了\");"
    ),
    cmd!(
        "input.key",
        "key",
        [Arg {
            name: "key",
            ty: ValueType::Str,
            default: ArgDefault::Required
        }],
        Unit,
        None,
        "キー操作をそのまま流す（例: \"Ctrl+Shift+F5\"、\"Shift+Down\"）",
        "editor.key(\"Shift+End\");"
    ),
];

/// ID からコマンドを探す。
pub fn command(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// キー（`Ctrl+Home` など、修飾は Ctrl・Shift・Alt の順）と同じ働きのコマンド。
pub fn command_for_key(key: &str) -> Option<&'static CommandSpec> {
    let key = crate::record::normalize_key(key);
    COMMANDS.iter().find(|c| c.key == Some(key.as_str()))
}

/// 引数の取り出し（`complete_args` 済みの前提。型が違えば既定の値）。
pub fn int_arg(args: &[Value], i: usize) -> i64 {
    match args.get(i) {
        Some(Value::Int(v)) => *v,
        _ => 0,
    }
}

pub fn str_arg(args: &[Value], i: usize) -> &str {
    match args.get(i) {
        Some(Value::Str(v)) => v,
        _ => "",
    }
}

pub fn bool_arg(args: &[Value], i: usize) -> bool {
    matches!(args.get(i), Some(Value::Bool(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_table_is_consistent() {
        for (i, c) in COMMANDS.iter().enumerate() {
            assert!(
                COMMANDS[..i]
                    .iter()
                    .all(|o| o.id != c.id && o.method != c.method),
                "重複: {}",
                c.id
            );
            if let Some(key) = c.key {
                assert_eq!(command_for_key(key).map(|o| o.id), Some(c.id));
            }
            // 省ける引数の後に省けない引数を置かない
            let required = c
                .args
                .iter()
                .rposition(|a| a.default == ArgDefault::Required);
            let optional = c
                .args
                .iter()
                .position(|a| a.default != ArgDefault::Required);
            if let (Some(r), Some(o)) = (required, optional) {
                assert!(r < o, "{}", c.id);
            }
        }
    }

    #[test]
    fn test_complete_args_fills_defaults_and_checks_types() {
        let goto = command("cursor.goto").unwrap();
        assert_eq!(
            goto.complete_args(vec![Value::Int(3)]),
            Ok(vec![Value::Int(3), Value::Int(1)])
        );
        assert!(goto.complete_args(vec![]).is_err());
        assert!(goto.complete_args(vec![Value::Str("3".into())]).is_err());
        assert!(goto
            .complete_args(vec![Value::Int(1), Value::Int(1), Value::Int(1)])
            .is_err());
        assert_eq!(goto.signature(), "editor.goto_line(line, col = 1)");
        assert_eq!(
            command("search.find").unwrap().signature(),
            "editor.find(pattern, regex = false) → 真偽"
        );
    }
}
