//! 診断（`textDocument/publishDiagnostics`）の型と保持。
//!
//! LSP の行・列は 0 始まり。エディター内部も 0 始まりなので、行番号は
//! そのまま使える。表示するときだけ +1 する（1 始まりの混同を防ぐため
//! 変換は [`crate::lsp::lsp_line_to_editor`] 経由で行う）。

use crate::lsp::protocol::{Position, Range};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// 診断の重大度（LSP の `DiagnosticSeverity` と同じ値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    /// エラー（1）。
    Error = 1,
    /// 警告（2）。
    Warning = 2,
    /// 情報（3）。
    Information = 3,
    /// ヒント（4）。
    Hint = 4,
}

impl Severity {
    /// LSP の数値から作る。範囲外の値は情報として扱う。
    pub fn from_lsp(value: u32) -> Self {
        match value {
            1 => Severity::Error,
            2 => Severity::Warning,
            3 => Severity::Information,
            _ => Severity::Hint,
        }
    }

    /// 表示用の日本語。
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "エラー",
            Severity::Warning => "警告",
            Severity::Information => "情報",
            Severity::Hint => "ヒント",
        }
    }
}

/// 診断 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// 範囲（行・列とも 0 始まり）。
    pub range: Range,
    /// 重大度。サーバーが送らなかった場合は None（情報として扱う）。
    pub severity: Option<Severity>,
    /// 診断コード（例: `E0308`）。なければ空。
    pub code: String,
    /// 診断の出所（例: `rust-analyzer`）。なければ空。
    pub source: String,
    /// 診断の文面。
    pub message: String,
}

impl Diagnostic {
    /// 重大度。未指定なら情報として扱う。
    pub fn severity_or_info(&self) -> Severity {
        self.severity.unwrap_or(Severity::Information)
    }

    /// 診断の開始行（0 始まり。エディター内部の行番号と同じ）。
    pub fn line(&self) -> usize {
        crate::lsp::lsp_line_to_editor(self.range.start.line)
    }

    /// 診断の開始行（表示用。1 始まり）。
    pub fn display_line(&self) -> usize {
        crate::lsp::editor_line_to_display(self.line())
    }
}

/// `publishDiagnostics` の `params` から診断の一覧を作る。
/// `diagnostics` がなければ空の一覧を返す（サーバーは診断が消えたときに
/// 空の一覧を送ってくる）。
pub fn parse_publish_diagnostics(params: &serde_json::Value) -> Vec<Diagnostic> {
    let Some(list) = params.get("diagnostics").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|d| {
            let range_value = d.get("range")?;
            let range: Range = serde_json::from_value(range_value.clone()).ok()?;
            let severity = d
                .get("severity")
                .and_then(serde_json::Value::as_u64)
                .map(|v| Severity::from_lsp(v as u32));
            let code = d
                .get("code")
                .map(|c| {
                    c.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| c.to_string())
                })
                .unwrap_or_default();
            let source = d
                .get("source")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let message = d
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(Diagnostic {
                range,
                severity,
                code,
                source,
                message,
            })
        })
        .collect()
}

/// ファイルごとの診断の保持。サーバーから届くたびにそのファイル分を置き換える。
#[derive(Debug, Default)]
pub struct DiagnosticsStore {
    by_file: HashMap<PathBuf, Vec<Diagnostic>>,
}

impl DiagnosticsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// ファイルの診断を置き換える（空の一覧ならそのファイルの診断を消す）。
    pub fn set(&mut self, path: PathBuf, diagnostics: Vec<Diagnostic>) {
        if diagnostics.is_empty() {
            self.by_file.remove(&path);
        } else {
            self.by_file.insert(path, diagnostics);
        }
    }

    /// ファイルの診断を消す。
    pub fn clear(&mut self, path: &PathBuf) {
        self.by_file.remove(path);
    }

    /// ファイルの診断の一覧。
    pub fn get(&self, path: &PathBuf) -> &[Diagnostic] {
        self.by_file.get(path).map(Vec::as_slice).unwrap_or(&[])
    }

    /// ファイルの (エラー件数, 警告件数, その他件数)。
    pub fn counts(&self, path: &PathBuf) -> (usize, usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        let mut others = 0;
        for d in self.get(path) {
            match d.severity_or_info() {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                _ => others += 1,
            }
        }
        (errors, warnings, others)
    }

    /// 指定した行（0 始まり）でいちばん重い重大度。診断がなければ None。
    pub fn worst_severity_on_line(&self, path: &PathBuf, line: usize) -> Option<Severity> {
        self.get(path)
            .iter()
            .filter(|d| d.line() == line)
            .map(|d| d.severity_or_info())
            .min()
    }

    /// 診断があるファイルの数。
    pub fn file_count(&self) -> usize {
        self.by_file.len()
    }
}

/// LSP の `Position`（0 始まり・UTF-16 列）をエディターの文字位置に変換する。
///
/// ASCII のみの行では文字位置と UTF-16 列は一致する。サロゲートペアを
/// 含む行ではずれる可能性があるため、定義ジャンプの送り先は
/// カーソル位置の識別子（ふつう ASCII）に限る。
pub fn lsp_position_to_editor(pos: Position) -> (usize, usize) {
    (pos.line as usize, pos.character as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_params() -> serde_json::Value {
        serde_json::json!({
            "uri": "file:///tmp/main.rs",
            "diagnostics": [
                {
                    "range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 5}},
                    "severity": 1,
                    "code": "E0308",
                    "source": "rust-analyzer",
                    "message": "型が合いません"
                },
                {
                    "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 3}},
                    "severity": 2,
                    "message": "使われていません"
                },
                {
                    "range": {"start": {"line": 2, "character": 5}, "end": {"line": 2, "character": 6}},
                    "message": " severity のない診断"
                }
            ]
        })
    }

    #[test]
    fn test_parse_publish_diagnostics() {
        let diags = parse_publish_diagnostics(&sample_params());
        assert_eq!(diags.len(), 3);
        // LSP の 0 行目がエディターの 0 行目（表示は 1 行目）になること
        assert_eq!(diags[0].line(), 0);
        assert_eq!(diags[0].display_line(), 1);
        assert_eq!(diags[0].severity, Some(Severity::Error));
        assert_eq!(diags[0].code, "E0308");
        // 2 件目は LSP の 2 行目 = エディターの 2 行目（表示は 3 行目）
        assert_eq!(diags[1].line(), 2);
        assert_eq!(diags[1].display_line(), 3);
        assert_eq!(diags[1].severity, Some(Severity::Warning));
        // 重大度なしは情報扱い
        assert_eq!(diags[2].severity, None);
        assert_eq!(diags[2].severity_or_info(), Severity::Information);
    }

    #[test]
    fn test_parse_empty_diagnostics_clears() {
        let params = serde_json::json!({"uri": "file:///tmp/a.rs", "diagnostics": []});
        assert!(parse_publish_diagnostics(&params).is_empty());
        let params = serde_json::json!({"uri": "file:///tmp/a.rs"});
        assert!(parse_publish_diagnostics(&params).is_empty());
    }

    #[test]
    fn test_store_counts_and_worst_severity() {
        let mut store = DiagnosticsStore::new();
        let path = PathBuf::from("/tmp/main.rs");
        store.set(path.clone(), parse_publish_diagnostics(&sample_params()));
        assert_eq!(store.counts(&path), (1, 1, 1));
        // 0 行目はエラー、2 行目は警告（情報より重い方）
        assert_eq!(
            store.worst_severity_on_line(&path, 0),
            Some(Severity::Error)
        );
        assert_eq!(
            store.worst_severity_on_line(&path, 2),
            Some(Severity::Warning)
        );
        assert_eq!(store.worst_severity_on_line(&path, 1), None);
        // 空の一覧で置き換えると消える
        store.set(path.clone(), Vec::new());
        assert_eq!(store.counts(&path), (0, 0, 0));
        assert_eq!(store.file_count(), 0);
    }

    #[test]
    fn test_severity_ordering() {
        assert!(Severity::Error < Severity::Warning);
        assert!(Severity::Warning < Severity::Information);
        assert_eq!(Severity::from_lsp(1), Severity::Error);
        assert_eq!(Severity::from_lsp(99), Severity::Hint);
    }
}
