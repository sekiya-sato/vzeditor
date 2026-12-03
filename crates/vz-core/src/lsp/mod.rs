//! 最小限の LSP クライアント（診断と定義ジャンプだけ）。
//!
//! 方針:
//! - `async` ランタイムは使わない。サーバーごとに読み取り専用スレッドと
//!   書き込み専用スレッドを立て、UI スレッドとはチャネルでやり取りする。
//! - 通信は標準入出力（stdio）の JSON-RPC（`Content-Length` ヘッダー付き）。
//! - 対象サーバーは rust-analyzer と csharp-ls の 2 つだけ。
//! - 文書の同期は全文同期（`didChange` で全文を送る）。差分同期はしない。
//! - 補完・ホバー・リファレンス検索は対象外。

pub mod diagnostics;
pub mod manager;
pub mod protocol;

pub use diagnostics::{Diagnostic, DiagnosticsStore, Severity};
pub use manager::{Language, LspConfig, LspEvent, LspManager, OpenOutcome};
pub use protocol::{Location, Position, Range};

/// LSP を起動しないファイルサイズの上限（バイト）。
///
/// 全文同期では編集のたびに全文をサーバーへ送るため、1MiB を超える
/// ファイルでは LSP を起動しない。巨大ファイルモード（128MiB 以上）とは
/// 別の、LSP 専用のしきい値。
pub const MAX_LSP_FILE_BYTES: u64 = 1 << 20;

/// LSP の位置。行・列とも 0 始まり（LSP 仕様どおり）。
/// 列は UTF-16 コード単位。エディター内部の文字位置とは別物なので、
/// 変換するときは [`lsp_line_to_editor`] / [`editor_line_to_lsp`] を使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LspPos {
    /// 0 始まりの行。
    pub line: u32,
    /// 0 始まりの列（UTF-16 コード単位）。
    pub character: u32,
}

/// LSP の行番号（0 始まり）をエディター内部の行番号（0 始まり）に変換する。
///
/// どちらも 0 始まりなので値は変わらない。表示するときだけ +1 する。
/// この関数があるのは、0 始まりと 1 始まりの混同を防ぐため。
pub fn lsp_line_to_editor(lsp_line: u32) -> usize {
    lsp_line as usize
}

/// エディター内部の行番号（0 始まり）を LSP の行番号（0 始まり）に変換する。
pub fn editor_line_to_lsp(editor_line: usize) -> u32 {
    editor_line as u32
}

/// エディター内部の行番号（0 始まり）を表示用の行番号（1 始まり）に変換する。
pub fn editor_line_to_display(editor_line: usize) -> usize {
    editor_line + 1
}
