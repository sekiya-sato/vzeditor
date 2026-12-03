//! シンタックスハイライト（syntect）。egui に依存しない。
//!
//! ハイライト結果は色ではなく種類と範囲（バイト位置）だけを返す。
//! 色は呼び出し側（vz-ui のテーマ）が決める。
//!
//! 描画は表示中の行だけが対象。行の版（`revision`）と行番号をキーに
//! 結果をキャッシュし、編集された行より後だけを取り直す。
//! 巨大ファイルは対象外（呼び出し側でハイライトしないこと）。
//!
//! 構文定義は遅延読み込み。初回のハイライト時にだけ読む。
//! 対象言語は Rust / C# / Markdown / JSON / TOML の 5 つ。
//! TOML は syntect の既定の構文定義に無いため、最小限の定義を同梱する。

use std::path::Path;
use std::sync::OnceLock;
use syntect::parsing::{ParseState, ScopeStack, SyntaxDefinition, SyntaxSet};

/// ハイライトの種類（色は vz-ui のテーマが決める）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    /// キーワード（`fn`・`let`・`public`・見出しなど）
    Keyword,
    /// 文字列リテラル（Markdown のコード片を含む）
    String,
    /// コメント
    Comment,
    /// 数値リテラル
    Number,
    /// 型名（TOML のキーなど）
    Type,
}

/// 行内の 1 区間（バイト位置。`start..end` は `line[start..end]` が有効）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub kind: HighlightKind,
}

/// 対象言語。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightLanguage {
    Rust,
    CSharp,
    Markdown,
    Json,
    Toml,
}

impl HighlightLanguage {
    /// syntect で引く拡張子。
    fn extension(self) -> &'static str {
        match self {
            HighlightLanguage::Rust => "rs",
            HighlightLanguage::CSharp => "cs",
            HighlightLanguage::Markdown => "md",
            HighlightLanguage::Json => "json",
            HighlightLanguage::Toml => "toml",
        }
    }

    /// ファイルパスから言語を判定する。対象外なら None（ハイライトしない）。
    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some(HighlightLanguage::Rust),
            "cs" => Some(HighlightLanguage::CSharp),
            "md" | "markdown" => Some(HighlightLanguage::Markdown),
            "json" => Some(HighlightLanguage::Json),
            "toml" => Some(HighlightLanguage::Toml),
            _ => None,
        }
    }
}

/// TOML の最小限の構文定義（syntect 5.3.0 の既定の構文定義に TOML が無いため同梱する）。
/// コメント・文字列（基本・リテラル・複数行）・数値・日付・真偽値・キーだけを色付けする。
const TOML_SYNTAX: &str = r#"%YAML 1.2
---
name: TOML
file_extensions:
  - toml
scope: source.toml
contexts:
  main:
    - match: '#.*'
      scope: comment.line.number-sign.toml
    - match: '"""'
      scope: string.quoted.double.block.toml
      push: multiline-basic-string
    - match: "'''"
      scope: string.quoted.single.block.toml
      push: multiline-literal-string
    - match: '"'
      scope: string.quoted.double.toml
      push: basic-string
    - match: "'"
      scope: string.quoted.single.toml
      push: literal-string
    - match: '\b(true|false)\b'
      scope: constant.language.boolean.toml
    - match: '\b[0-9]{4}-[0-9]{2}-[0-9]{2}([T ][0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})?)?\b'
      scope: constant.numeric.date.toml
    - match: '\b(0x[0-9A-Fa-f_]+|0o[0-7_]+|0b[01_]+)\b'
      scope: constant.numeric.toml
    - match: '\b[+-]?(inf|nan)\b'
      scope: constant.numeric.toml
    - match: '\b[0-9][0-9_]*(\.[0-9_]+)?([eE][+-]?[0-9]+)?\b'
      scope: constant.numeric.toml
    - match: '[A-Za-z0-9_-]+(?=\s*[.=])'
      scope: support.type.property-name.toml
  basic-string:
    - meta_scope: string.quoted.double.toml
    - match: '\.'
      scope: constant.character.escape.toml
    - match: '"'
      scope: string.quoted.double.toml
      pop: true
  literal-string:
    - meta_scope: string.quoted.single.toml
    - match: "'"
      scope: string.quoted.single.toml
      pop: true
  multiline-basic-string:
    - meta_scope: string.quoted.double.block.toml
    - match: '\.'
      scope: constant.character.escape.toml
    - match: '"""'
      scope: string.quoted.double.block.toml
      pop: true
  multiline-literal-string:
    - meta_scope: string.quoted.single.block.toml
    - match: "'''"
      scope: string.quoted.single.block.toml
      pop: true
"#;

/// 構文定義の遅延読み込み（初回のハイライト時にだけ読む）。
/// 行に改行を含まない（バッファの行は改行なし）ので、改行なし版の定義を使う。
/// TOML の定義の読み込みに失敗したら、既定の定義だけを使う（TOML は光らない）。
fn syntax_set() -> &'static SyntaxSet {
    static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAX_SET.get_or_init(|| {
        let defaults = SyntaxSet::load_defaults_nonewlines();
        let Ok(toml) = SyntaxDefinition::load_from_str(TOML_SYNTAX, false, None) else {
            return defaults;
        };
        let mut builder = defaults.into_builder();
        builder.add(toml);
        builder.build()
    })
}

/// 1 行分のキャッシュ。
struct CachedLine {
    /// 行内容のハッシュ（編集の検出用）。
    hash: u64,
    spans: Vec<HighlightSpan>,
    /// この行の直後のパース状態（次行の解析の起点）。
    state_after: ParseState,
    /// この行の直後のスコープ（行をまたぐコメント・文字列のため）。
    scopes_after: ScopeStack,
}

/// 行単位のハイライトキャッシュ（1 バッファ分）。
pub struct HighlightCache {
    language: Option<HighlightLanguage>,
    revision: u64,
    lines: Vec<CachedLine>,
}

impl Default for HighlightCache {
    fn default() -> Self {
        Self::new()
    }
}

impl HighlightCache {
    pub fn new() -> Self {
        Self {
            language: None,
            revision: u64::MAX,
            lines: Vec::new(),
        }
    }

    /// 指定行のハイライトを返す。対象外の言語・範囲外の行は空。
    ///
    /// `lines` はバッファの全行、`revision` はバッファの版。
    /// 版が変わっていたら、内容が変わった最初の行から後だけを取り直す。
    /// 版が同じなら、まだ解析していない行だけを先頭から順に解析する。
    pub fn line_spans(
        &mut self,
        lines: &[String],
        revision: u64,
        language: Option<HighlightLanguage>,
        line_idx: usize,
    ) -> &[HighlightSpan] {
        if line_idx >= lines.len() {
            return &[];
        }
        let Some(language) = language else {
            self.clear();
            return &[];
        };
        if self.language != Some(language) {
            self.clear();
            self.language = Some(language);
            self.revision = revision;
        }
        if self.lines.len() > lines.len() {
            self.lines.truncate(lines.len());
        }
        if revision != self.revision {
            // 内容が変わった最初の行を探す（ハッシュ比較）。そこから後だけ取り直す。
            let mut first_changed = self.lines.len().min(lines.len());
            for (i, cached) in self.lines.iter().enumerate() {
                if cached.hash != line_hash(&lines[i]) {
                    first_changed = i;
                    break;
                }
            }
            self.lines.truncate(first_changed);
            self.revision = revision;
        }
        self.extend_to(lines, language, line_idx);
        self.lines.get(line_idx).map_or(&[], |cached| &cached.spans)
    }

    /// キャッシュを空にする。
    pub fn clear(&mut self) {
        self.lines.clear();
        self.language = None;
        self.revision = u64::MAX;
    }

    /// `line_idx` までキャッシュを伸ばす。
    fn extend_to(&mut self, lines: &[String], language: HighlightLanguage, line_idx: usize) {
        let syntax_set = syntax_set();
        let Some(syntax) = syntax_set.find_syntax_by_extension(language.extension()) else {
            return;
        };
        while self.lines.len() <= line_idx && self.lines.len() < lines.len() {
            let idx = self.lines.len();
            let (mut state, mut scopes) = match self.lines.last() {
                Some(last) => (last.state_after.clone(), last.scopes_after.clone()),
                None => (ParseState::new(syntax), ScopeStack::new()),
            };
            let spans = parse_line_spans(&mut state, &mut scopes, &lines[idx], syntax_set);
            self.lines.push(CachedLine {
                hash: line_hash(&lines[idx]),
                spans,
                state_after: state,
                scopes_after: scopes,
            });
        }
    }
}

/// 1 行を解析してハイライト区間を返す。
/// `state`・`scopes` は前行までの状態で、解析後の状態に進む。
fn parse_line_spans(
    state: &mut ParseState,
    scopes: &mut ScopeStack,
    line: &str,
    syntax_set: &SyntaxSet,
) -> Vec<HighlightSpan> {
    let Ok(ops) = state.parse_line(line, syntax_set) else {
        return Vec::new();
    };
    let mut spans: Vec<HighlightSpan> = Vec::new();
    let mut pos = 0usize;
    let mut kind = kind_of_stack(scopes);
    for (idx, op) in &ops {
        let idx = (*idx).min(line.len());
        if idx > pos {
            if let Some(kind) = kind {
                push_span(&mut spans, pos, idx, kind);
            }
            pos = idx;
        }
        // 対応の取れない pop などは無視する（syntect の描画と同じ扱い）。
        let _ = scopes.apply(op);
        kind = kind_of_stack(scopes);
    }
    if pos < line.len() {
        if let Some(kind) = kind {
            push_span(&mut spans, pos, line.len(), kind);
        }
    }
    spans
}

/// 隣り合う同種の区間はつなげる。
fn push_span(spans: &mut Vec<HighlightSpan>, start: usize, end: usize, kind: HighlightKind) {
    if let Some(last) = spans.last_mut() {
        if last.end == start && last.kind == kind {
            last.end = end;
            return;
        }
    }
    spans.push(HighlightSpan { start, end, kind });
}

/// スコープの山から種類を決める。優先順はコメント > 文字列 > キーワード > 数値 > 型名。
/// 山の中に複数あれば、優先順が最も高いものを取る（文字列の中のキーワードは文字列、など）。
fn kind_of_stack(stack: &ScopeStack) -> Option<HighlightKind> {
    let mut best: Option<(u8, HighlightKind)> = None;
    for scope in stack.as_slice() {
        let Some((rank, kind)) = kind_of_scope(&scope.to_string()) else {
            continue;
        };
        if best.is_none_or(|(best_rank, _)| rank < best_rank) {
            best = Some((rank, kind));
        }
    }
    best.map(|(_, kind)| kind)
}

/// スコープ名 1 つから種類を決める。`None` は通常の文字。
/// 戻り値の数値が小さいほど優先順が高い。
fn kind_of_scope(text: &str) -> Option<(u8, HighlightKind)> {
    if text.contains("comment") {
        Some((0, HighlightKind::Comment))
    } else if text.contains("string") {
        Some((1, HighlightKind::String))
    } else if (text.contains("keyword") || text.starts_with("storage."))
        && !text.contains("keyword.operator")
    {
        // 演算子（`=` など）は通常の文字のままにする。
        Some((2, HighlightKind::Keyword))
    } else if text.contains("constant.numeric") {
        Some((3, HighlightKind::Number))
    } else if text.contains("entity.name.type") || text.contains("support.type") {
        Some((4, HighlightKind::Type))
    } else if text.contains("constant.language") {
        Some((2, HighlightKind::Keyword))
    } else if text.contains("markup.heading") {
        // Markdown の見出しは構造を示す語としてキーワード色にする。
        Some((2, HighlightKind::Keyword))
    } else if text.contains("markup.raw") {
        // Markdown のコード片は文字列色にする。
        Some((1, HighlightKind::String))
    } else {
        None
    }
}

/// 行内容のハッシュ（編集の検出用。rustc の FxHash と同じ考え方）。
fn line_hash(line: &str) -> u64 {
    const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;
    let bytes = line.as_bytes();
    let mut hash: u64 = 0;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for chunk in chunks {
        hash = (hash.rotate_left(5) ^ u64::from_ne_bytes(*chunk)).wrapping_mul(SEED);
    }
    for &b in remainder {
        hash = (hash.rotate_left(5) ^ u64::from(b)).wrapping_mul(SEED);
    }
    hash ^ (bytes.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 行のハイライトを直接求める（キャッシュなしの確認用）。
    fn spans_for(language: HighlightLanguage, lines: &[&str]) -> Vec<Vec<HighlightSpan>> {
        let syntax_set = syntax_set();
        let syntax = syntax_set
            .find_syntax_by_extension(language.extension())
            .unwrap();
        let mut state = ParseState::new(syntax);
        let mut scopes = ScopeStack::new();
        lines
            .iter()
            .map(|line| parse_line_spans(&mut state, &mut scopes, line, syntax_set))
            .collect()
    }

    /// 指定の種類の区間が、行のその文字列とちょうど一致するか。
    fn covers(spans: &[HighlightSpan], line: &str, text: &str, kind: HighlightKind) -> bool {
        let start = line.find(text).unwrap();
        spans
            .iter()
            .any(|s| s.kind == kind && &line[s.start..s.end] == text && s.start == start)
    }

    #[test]
    fn rust_keyword_string_comment_are_highlighted() {
        let line = "fn main() { let s = \"hi\"; // コメント";
        let spans = &spans_for(HighlightLanguage::Rust, &[line])[0];
        assert!(
            covers(spans, line, "fn", HighlightKind::Keyword),
            "{spans:?}"
        );
        assert!(
            covers(spans, line, "let", HighlightKind::Keyword),
            "{spans:?}"
        );
        assert!(
            covers(spans, line, "\"hi\"", HighlightKind::String),
            "{spans:?}"
        );
        assert!(
            spans
                .iter()
                .any(|s| s.kind == HighlightKind::Comment
                    && line[s.start..].starts_with("// コメント")),
            "{spans:?}"
        );
    }

    #[test]
    fn rust_block_comment_spans_lines() {
        let lines = ["let a = /*", "  コメント", "  ここまで */ 1;"];
        let spans = spans_for(HighlightLanguage::Rust, &lines);
        // 2 行目は行全体がコメント
        assert_eq!(spans[1].len(), 1);
        assert_eq!(spans[1][0].kind, HighlightKind::Comment);
        assert_eq!((spans[1][0].start, spans[1][0].end), (0, lines[1].len()));
        // 3 行目はコメントの終わりまでがコメントで、数値は数値
        assert!(
            spans[2]
                .iter()
                .any(|s| s.kind == HighlightKind::Comment && lines[2][..s.end].ends_with("*/")),
            "{:?}",
            spans[2]
        );
        assert!(covers(&spans[2], lines[2], "1", HighlightKind::Number));
    }

    #[test]
    fn rust_number_is_highlighted() {
        let line = "let n: i32 = 42;";
        let spans = &spans_for(HighlightLanguage::Rust, &[line])[0];
        assert!(
            covers(spans, line, "42", HighlightKind::Number),
            "{spans:?}"
        );
        // syntect 既定の Rust 構文定義では `let` と基本型 `i32` が同じ `storage.type` のため、
        // 基本型はキーワード色になる（型名の色は TOML のキーなどで確認する）。
        assert!(
            covers(spans, line, "i32", HighlightKind::Keyword),
            "{spans:?}"
        );
        // 演算子 `=` は通常の文字のまま
        assert!(
            !spans.iter().any(|s| &line[s.start..s.end] == "="),
            "{spans:?}"
        );
    }

    #[test]
    fn csharp_keyword_is_highlighted() {
        let line = "public class Foo { string s = \"x\"; }";
        let spans = &spans_for(HighlightLanguage::CSharp, &[line])[0];
        assert!(
            covers(spans, line, "public", HighlightKind::Keyword),
            "{spans:?}"
        );
        assert!(
            covers(spans, line, "class", HighlightKind::Keyword),
            "{spans:?}"
        );
        assert!(
            covers(spans, line, "\"x\"", HighlightKind::String),
            "{spans:?}"
        );
    }

    #[test]
    fn json_string_and_number_are_highlighted() {
        let json = "{\"name\": \"vz\", \"n\": 3}";
        let spans = &spans_for(HighlightLanguage::Json, &[json])[0];
        assert!(
            covers(spans, json, "\"vz\"", HighlightKind::String),
            "{spans:?}"
        );
        assert!(covers(spans, json, "3", HighlightKind::Number), "{spans:?}");
    }

    #[test]
    fn toml_is_highlighted_with_bundled_syntax() {
        let toml = "title = \"vz\" # コメント";
        let spans = &spans_for(HighlightLanguage::Toml, &[toml])[0];
        assert!(
            covers(spans, toml, "title", HighlightKind::Type),
            "{spans:?}"
        );
        assert!(
            covers(spans, toml, "\"vz\"", HighlightKind::String),
            "{spans:?}"
        );
        assert!(
            spans
                .iter()
                .any(|s| s.kind == HighlightKind::Comment
                    && toml[s.start..].starts_with("# コメント")),
            "{spans:?}"
        );
        let line = "count = 42";
        let spans = &spans_for(HighlightLanguage::Toml, &[line])[0];
        assert!(
            covers(spans, line, "42", HighlightKind::Number),
            "{spans:?}"
        );
        let line = "enabled = true";
        let spans = &spans_for(HighlightLanguage::Toml, &[line])[0];
        assert!(
            covers(spans, line, "true", HighlightKind::Keyword),
            "{spans:?}"
        );
    }

    #[test]
    fn toml_multiline_string_spans_lines() {
        let lines = ["text = \"\"\"", "まだ文字列", "\"\"\" # 終わり"];
        let spans = spans_for(HighlightLanguage::Toml, &lines);
        assert_eq!(spans[1].len(), 1);
        assert_eq!(spans[1][0].kind, HighlightKind::String);
        assert_eq!((spans[1][0].start, spans[1][0].end), (0, lines[1].len()));
    }

    #[test]
    fn markdown_heading_and_code_are_highlighted() {
        let lines = ["# 見出し", "普通の文 `code` です"];
        let spans = spans_for(HighlightLanguage::Markdown, &lines);
        assert!(
            spans[0]
                .iter()
                .any(|s| s.kind == HighlightKind::Keyword && lines[0][s.start..].contains("見出し")),
            "{:?}",
            spans[0]
        );
        assert!(
            covers(&spans[1], lines[1], "`code`", HighlightKind::String),
            "{spans:?}"
        );
    }

    #[test]
    fn language_for_path_matches_five_languages_only() {
        assert_eq!(
            HighlightLanguage::for_path(Path::new("main.rs")),
            Some(HighlightLanguage::Rust)
        );
        assert_eq!(
            HighlightLanguage::for_path(Path::new("App.CS")),
            Some(HighlightLanguage::CSharp)
        );
        assert_eq!(
            HighlightLanguage::for_path(Path::new("doc.markdown")),
            Some(HighlightLanguage::Markdown)
        );
        assert_eq!(
            HighlightLanguage::for_path(Path::new("a.json")),
            Some(HighlightLanguage::Json)
        );
        assert_eq!(
            HighlightLanguage::for_path(Path::new("a.toml")),
            Some(HighlightLanguage::Toml)
        );
        assert_eq!(HighlightLanguage::for_path(Path::new("a.txt")), None);
        assert_eq!(HighlightLanguage::for_path(Path::new("a.py")), None);
        assert_eq!(HighlightLanguage::for_path(Path::new("Makefile")), None);
        assert_eq!(HighlightLanguage::for_path(Path::new("無題")), None);
    }

    #[test]
    fn cache_invalidates_only_after_the_edited_line() {
        let mut cache = HighlightCache::new();
        let rev1 = 1;
        let lines: Vec<String> = ["/*", "コメント", "ここまで */", "let x = 1;"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // 4 行目まで解析する。3 行目まではコメントのはず
        let spans = cache
            .line_spans(&lines, rev1, Some(HighlightLanguage::Rust), 3)
            .to_vec();
        assert!(covers(&spans, &lines[3], "let", HighlightKind::Keyword));
        assert!(covers(&spans, &lines[3], "1", HighlightKind::Number));

        // 1 行目にブロックコメントの終わりを追加する（行を挿入したのと同じ扱い）。
        // 版を変えて、変わった行より後だけを取り直す。
        let edited: Vec<String> = ["/* */", "コメント", "ここまで */", "let x = 1;"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let spans = cache
            .line_spans(&edited, rev1 + 1, Some(HighlightLanguage::Rust), 3)
            .to_vec();
        // 2 行目はもうコメントではない
        let line2 = cache
            .line_spans(&edited, rev1 + 1, Some(HighlightLanguage::Rust), 1)
            .to_vec();
        assert!(
            !line2.iter().any(|s| s.kind == HighlightKind::Comment),
            "{line2:?}"
        );
        assert!(covers(&spans, &edited[3], "let", HighlightKind::Keyword));
    }

    #[test]
    fn cache_follows_inserted_lines() {
        let mut cache = HighlightCache::new();
        let lines: Vec<String> = ["let a = 1;", "let b = 2;"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let spans = cache.line_spans(&lines, 1, Some(HighlightLanguage::Rust), 1);
        assert!(covers(spans, &lines[1], "let", HighlightKind::Keyword));
        // 先頭に行を挿入すると、元の 2 行目は 3 行目にずれる
        let shifted: Vec<String> = ["// 注釈", "let a = 1;", "let b = 2;"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let spans = cache.line_spans(&shifted, 2, Some(HighlightLanguage::Rust), 2);
        assert!(covers(spans, &shifted[2], "let", HighlightKind::Keyword));
        let first = cache.line_spans(&shifted, 2, Some(HighlightLanguage::Rust), 0);
        assert!(first.iter().any(|s| s.kind == HighlightKind::Comment));
    }

    #[test]
    fn cache_returns_empty_for_unknown_language() {
        let mut cache = HighlightCache::new();
        let lines = vec!["hello".to_string()];
        assert!(cache.line_spans(&lines, 1, None, 0).is_empty());
    }
}
