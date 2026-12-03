//! LSP の UI 側の配線（診断の反映・定義ジャンプ・一覧ダイアログ）。
//!
//! サーバーとの通信は `vz_core::lsp::LspManager` が別スレッドで行い、
//! ここでは毎フレーム届いた出来事を反映するだけ。UI スレッドは止めない。

use super::*;
use vz_core::lsp::{Language, LspEvent, LspManager, OpenOutcome};

impl VzEditorApp {
    /// サーバーからの出来事を反映する。何か変わったら true（再描画のため）。
    pub(super) fn poll_lsp(&mut self) -> bool {
        let mut changed = false;
        for event in self.lsp.poll_events() {
            changed = true;
            match event {
                LspEvent::ServerStarted { language } => {
                    self.status_message =
                        format!("LSP サーバーを起動しました（{}）", language.label());
                }
                LspEvent::ServerMissing { language, command } => {
                    self.status_message = format!(
                        "{command}が見つかりません（{label}の診断は出ません。settings.ini の lsp_{key}_server でパスを指定できます）",
                        command = command,
                        label = language.label(),
                        key = match language {
                            Language::Rust => "rust",
                            Language::Csharp => "csharp",
                        },
                    );
                }
                LspEvent::ServerExited { language, reason } => {
                    self.status_message = format!(
                        "LSP（{label}）{reason}。自動で再起動しません（ツール→LSPサーバーの再起動）",
                        label = language.label(),
                        reason = reason,
                    );
                }
                LspEvent::ServerError { language, message } => {
                    self.status_message = format!("LSP（{}）: {}", language.label(), message);
                }
                LspEvent::DiagnosticsUpdated { .. } => {
                    // 診断はステータスバーの件数表示と行番号横の印で出す。
                    // ステータス文面はここでは変えない。
                }
                LspEvent::DiagnosticsReady { .. } => {
                    // マネージャーが DiagnosticsUpdated に変えるので、ここには来ない
                }
                LspEvent::Definition { locations } => {
                    self.handle_definition_result(locations);
                }
            }
        }
        changed
    }

    /// 開いている全バッファのうち対象ファイル（.rs / .cs）をサーバーと同期する。
    /// リビジョンが変わった文書だけ全文を送る。巨大ファイルは対象外。
    pub(super) fn sync_lsp_documents(&mut self) {
        for idx in 0..self.buffers.len() {
            let slot = &self.buffers[idx];
            if slot.buffer.is_huge() {
                continue;
            }
            let Some(path) = slot.buffer.file_path.clone() else {
                continue;
            };
            if LspManager::language_for_path(&path).is_none() {
                continue;
            }
            let revision = slot.buffer.revision;
            if self.lsp.synced_revision(&path) == Some(revision) {
                continue;
            }
            let text = slot.buffer.text_lines().join("\n");
            match self.lsp.sync_document(&path, &text, revision) {
                OpenOutcome::ServerMissing(command) => {
                    self.status_message = format!(
                        "{command}が見つかりません（診断は出ません。settings.ini の lsp_rust_server / lsp_csharp_server でパスを指定できます）"
                    );
                }
                OpenOutcome::TooLarge => {
                    self.status_message =
                        "ファイルが大きすぎるため LSP を起動しません（1MiB まで）".to_string();
                }
                _ => {}
            }
        }
    }

    /// 定義ジャンプの結果を処理する。1 件なら直接移動し、複数なら一覧を出す。
    fn handle_definition_result(&mut self, locations: Vec<vz_core::lsp::Location>) {
        if locations.is_empty() {
            self.status_message = "定義が見つかりませんでした".to_string();
            return;
        }
        if locations.len() == 1 {
            self.jump_to_location(&locations[0]);
            return;
        }
        self.definition_candidates = locations;
        self.status_message = format!(
            "定義の候補が {} 件あります（一覧から選んでください）",
            self.definition_candidates.len()
        );
    }

    /// 定義の位置へ移動する。同じファイルならカーソルを移し、
    /// 別ファイルなら新しいタブで開いてからカーソルを移す。
    pub(super) fn jump_to_location(&mut self, location: &vz_core::lsp::Location) {
        self.definition_candidates.clear();
        let Some(path) = vz_core::lsp::protocol::uri_to_path(&location.uri) else {
            self.status_message = "定義の場所が分かりませんでした".to_string();
            return;
        };
        let (line, col) = vz_core::lsp::diagnostics::lsp_position_to_editor(location.range.start);
        let same_file = self
            .cur_buf()
            .file_path
            .as_deref()
            .is_some_and(|p| p == path);
        if !same_file && !self.open_file_in_buffer(path.clone()) {
            self.status_message = format!("定義のファイルを開けませんでした: {}", path.display());
            return;
        }
        self.cur_buf_mut().set_cursor(line, col);
        self.need_scroll_to_cursor = true;
        self.status_message = format!("定義へ移動しました: {}:{}行目", path.display(), line + 1);
    }

    /// カーソル位置の単語で定義ジャンプを要求する（Ctrl+F12）。
    pub(super) fn request_definition_at_cursor(&mut self) {
        let Some(path) = self.cur_buf().file_path.clone() else {
            self.status_message = "定義ジャンプはファイルを開いているときだけ使えます".to_string();
            return;
        };
        if self.cur_buf().is_huge() {
            self.status_message = "巨大ファイルでは定義ジャンプは使えません".to_string();
            return;
        }
        if LspManager::language_for_path(&path).is_none() {
            self.status_message =
                "定義ジャンプは Rust（.rs）と C#（.cs）のファイルだけ使えます".to_string();
            return;
        }
        let buf = self.cur_buf();
        let line = buf.cursor_line;
        let col = buf.cursor_col;
        let line_text: Vec<char> = buf.line(line).chars().collect();
        // カーソル位置の単語（英数字と _）。行末なら左側の単語も見る
        let is_word_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let on_word = (col < line_text.len() && is_word_char(line_text[col]))
            || (col > 0 && col <= line_text.len() && is_word_char(line_text[col - 1]));
        if !on_word {
            self.status_message = "カーソル位置に単語がありません".to_string();
            return;
        }
        if !self.lsp.request_definition(&path, line, col) {
            self.status_message =
                "LSP サーバーが起動していません（対象ファイルを開くと起動します）".to_string();
        }
    }

    /// 現在のファイルの LSP サーバーを手動で再起動する。
    pub(super) fn restart_lsp_server(&mut self) {
        let Some(path) = self.cur_buf().file_path.clone() else {
            self.status_message =
                "LSP サーバーの再起動はファイルを開いているときだけ使えます".to_string();
            return;
        };
        let Some(language) = LspManager::language_for_path(&path) else {
            self.status_message =
                "LSP サーバーの再起動は Rust（.rs）と C#（.cs）のファイルだけ使えます".to_string();
            return;
        };
        self.lsp.restart_server(language);
        self.status_message = format!("LSP サーバー（{}）を再起動します", language.label());
    }

    /// 診断一覧ダイアログと定義ジャンプの候補一覧ダイアログを描く。
    pub(super) fn render_lsp_dialogs(&mut self, ctx: &egui::Context) {
        if self.show_diagnostics {
            self.render_diagnostics_dialog(ctx);
        }
        if !self.definition_candidates.is_empty() {
            self.render_definition_candidates_dialog(ctx);
        }
    }

    fn render_diagnostics_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = self.cur_buf().file_path.clone() else {
            self.show_diagnostics = false;
            return;
        };
        let diagnostics = self.lsp.diagnostics_for(&path).to_vec();
        let (errors, warnings, others) = self.lsp.diagnostic_counts(&path);
        let mut jump_to: Option<usize> = None;
        let mut close = false;
        egui::Window::new(format!(
            "診断一覧（エラー {errors}件・警告 {warnings}件・その他 {others}件）"
        ))
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .show(ctx, |ui| {
            ui.multiply_opacity(window_style::text_alpha());
            if diagnostics.is_empty() {
                ui.label("診断はありません");
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (idx, d) in diagnostics.iter().enumerate() {
                    let severity = d.severity_or_info();
                    let label = format!(
                        "{}行目:{} {} {}",
                        d.display_line(),
                        d.range.start.character + 1,
                        severity.label(),
                        d.message
                    );
                    let color = match severity {
                        vz_core::lsp::Severity::Error => Color32::from_rgb(255, 120, 120),
                        vz_core::lsp::Severity::Warning => TEXT_AMBER,
                        _ => TEXT_CYAN,
                    };
                    if ui
                        .add(egui::Button::new(egui::RichText::new(label).color(color)).wrap())
                        .clicked()
                    {
                        jump_to = Some(idx);
                    }
                }
            });
            ui.separator();
            if ui.button("閉じる（Esc）").clicked() {
                close = true;
            }
        });
        if let Some(idx) = jump_to {
            if let Some(d) = diagnostics.get(idx) {
                let (line, col) = vz_core::lsp::diagnostics::lsp_position_to_editor(d.range.start);
                self.cur_buf_mut().set_cursor(line, col);
                self.need_scroll_to_cursor = true;
            }
            self.show_diagnostics = false;
        }
        if close {
            self.show_diagnostics = false;
        }
        // Esc で閉じる（handle_events 側で show_diagnostics も見る）
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.show_diagnostics = false;
        }
    }

    fn render_definition_candidates_dialog(&mut self, ctx: &egui::Context) {
        let candidates = self.definition_candidates.clone();
        let mut chosen: Option<vz_core::lsp::Location> = None;
        let mut close = false;
        egui::Window::new("定義の候補")
            .collapsible(false)
            .resizable(true)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for loc in &candidates {
                        let path = vz_core::lsp::protocol::uri_to_path(&loc.uri)
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| loc.uri.clone());
                        let label = format!("{}:{}行目", path, loc.range.start.line + 1);
                        if ui.button(label).clicked() {
                            chosen = Some(loc.clone());
                        }
                    }
                });
                ui.separator();
                if ui.button("閉じる（Esc）").clicked() {
                    close = true;
                }
            });
        if let Some(loc) = chosen {
            self.jump_to_location(&loc);
        }
        if close || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.definition_candidates.clear();
        }
    }
}
