//! スクリプトマクロ。egui・crossterm に依存しない（GUI と TUI で共有する）。
//!
//! 構成（docs/マクロ設計書.md）:
//! マクロ（Rhai）→ `engine`（Script Engine）→ `api`（Editor Command API）→ 本体の `MacroHost` → vz-core。
//! Rhai を使うのは `engine` だけ。

pub mod api;
pub mod buffer;
mod engine;
pub mod legacy;
pub mod lint;
pub mod record;
pub mod runner;
pub mod store;

pub use api::{MacroHost, Value};
pub use runner::{check, Limits, MacroError, MacroRun};
