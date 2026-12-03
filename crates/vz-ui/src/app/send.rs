//! Claude Code / Codex / GitHub Desktop への送信（Alt+C → C / X / V / B / N / M / P）。

use super::*;

impl VzEditorApp {
    /// 他アプリ連携のオン・オフを切り替え、設定に保存する。
    /// オフにすると 2打目待ちも取り消す。
    pub(super) fn toggle_external_app(&mut self) {
        self.external_app_enabled = !self.external_app_enabled;
        self.send_prefix = false;
        self.status_message = if self.external_app_enabled {
            "他アプリ連携: オン".to_string()
        } else {
            "他アプリ連携: オフ（Alt+C とメニューの送信項目は無効です）".to_string()
        };
        self.save_settings();
    }

    /// 送る本文。選択範囲があれば選択部分、無ければバッファ全体（巨大ファイルは送らない）。
    /// 場所付きなら前に `絶対パス:行` を置き、本文をコードブロックで囲む。空白だけなら None。
    pub(super) fn send_text(&self, with_location: bool) -> Option<String> {
        let buf = self.cur_buf();
        let selection = buf
            .selection_range()
            .filter(|_| !buf.is_huge())
            .map(|(start, end)| {
                // 次の行の先頭までの選択は、その行を含めない
                let end_line = if end.1 == 0 && end.0 > start.0 {
                    end.0 - 1
                } else {
                    end.0
                };
                (start.0 + 1, end_line + 1)
            });
        let text = match selection {
            Some(_) => buf.selected_text()?,
            None => buf.text_lines().join("\n"),
        };
        let text = prepare_text(text)?;
        if !with_location {
            return Some(text);
        }
        Some(format_with_location(
            buf.file_path.as_deref(),
            selection,
            &text,
        ))
    }

    /// 本文（選択範囲かバッファ全体）を送信先アプリへ送る（別スレッド）。送信後も内容は残す。
    /// 本文を送らない相手（新規セッション・Push）では `opts` を使わない。
    pub(super) fn start_send(&mut self, target: SendTarget, opts: SendOptions) {
        self.send_prefix = false;
        if !self.external_app_enabled {
            self.status_message =
                "他アプリ連携はオフです（ツールメニューの「他アプリ連携」でオンにしてください）"
                    .to_string();
            return;
        }
        if self.pending_send.is_some() {
            self.status_message = "送信中です。完了までお待ちください".to_string();
            return;
        }
        if !target.sends_text() {
            // 本文は送らず、GitHub Desktop は Push（Ctrl+P）、Claude Code / Codex は新規セッション（Ctrl+N）を押す
            let (_, name) = target.key_command();
            self.status_message = format!(
                "{} へ {name} を指示中... (Alt などのキーを離してください)",
                target.label()
            );
            self.pending_send = Some(spawn_send(target, String::new(), false));
            return;
        }
        let Some(text) = self.send_text(opts.with_location) else {
            self.status_message = format!("{} へ送る文字がありません", target.label());
            return;
        };
        // テキスト以外のクリップボード内容（画像など）は送信後に戻らない。送る前に知らせる
        let non_text_warning = if clipboard_has_non_text_content() {
            "クリップボードにテキスト以外の内容（画像など）があります。送信後に戻りません。"
        } else {
            ""
        };
        self.status_message = format!(
            "{non_text_warning}{} へ{}中... (Alt などのキーを離してください)",
            target.label(),
            if opts.paste_only {
                "貼り付け"
            } else {
                "送信"
            }
        );
        self.pending_send = Some(spawn_send(target, text, !opts.paste_only));
    }

    pub(super) fn poll_send(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.pending_send else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.pending_send = None;
                self.status_message = match result {
                    Ok(msg) => msg,
                    Err(msg) => format!("送信エラー: {msg}"),
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_send = None;
                self.status_message = "送信エラー: 送信処理が中断されました".to_string();
            }
        }
    }

    /// Alt+C → C / X（Claude Code / Codex へ送信）/ V / B（貼り付けのみ。Shift 付きは場所付き）/
    /// P（GitHub Desktop の Push）/ N・M（Claude Code・Codex の新規セッション）
    /// の2打鍵を処理し、使ったキーは入力から取り除く。2打目は Alt を押したままでも離してもよい。それ以外のキーなら取り消す。
    pub(super) fn handle_send_keys(&mut self, ctx: &egui::Context) {
        let mut action: Option<Option<(SendTarget, SendOptions)>> = None; // Some(None) = 取り消し
        let mut consumed = false;
        let mut prefix = self.send_prefix;
        // オフの場合は Alt+C で 2打目待ちに入らない
        let external_app_enabled = self.external_app_enabled;
        let mut send_disabled_notice = false;
        ctx.input_mut(|i| {
            i.events.retain(|ev| {
                // 2打目待ちの間の IME 入力（IME が先にキーを取った場合）は編集に渡さない
                if prefix
                    && matches!(
                        ev,
                        Event::Ime(egui::ImeEvent::Preedit(_) | egui::ImeEvent::Commit(_))
                    )
                {
                    consumed = true;
                    return false;
                }
                let Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } = ev
                else {
                    return true;
                };
                let ctrl = modifiers.ctrl || modifiers.command;
                if prefix {
                    if !*pressed {
                        // 2打目の離し
                        if matches!(
                            key,
                            Key::C | Key::X | Key::V | Key::B | Key::P | Key::N | Key::M
                        ) {
                            consumed = true;
                            return false;
                        }
                        return true;
                    }
                    if action.is_none() {
                        action = Some(send_target_for_key(*key, ctrl, modifiers.shift));
                        prefix = false;
                        consumed = true;
                        return false;
                    }
                    return true;
                }
                if *key == Key::C && modifiers.alt && !ctrl && !modifiers.shift {
                    if *pressed {
                        if external_app_enabled {
                            prefix = true;
                        } else {
                            // オフの場合は 2打目待ちに入らず、その旨を知らせる
                            send_disabled_notice = true;
                        }
                    }
                    consumed = true;
                    return false;
                }
                true
            });
            if consumed {
                i.events.retain(|ev| {
                    !matches!(
                        ev,
                        Event::Text(_)
                            | Event::Ime(egui::ImeEvent::Preedit(_) | egui::ImeEvent::Commit(_))
                    )
                });
            }
        });
        let started_prefix = prefix && !self.send_prefix;
        self.send_prefix = prefix;
        if send_disabled_notice {
            self.status_message =
                "他アプリ連携はオフです（ツールメニューの「他アプリ連携」でオンにしてください）"
                    .to_string();
        }
        if started_prefix {
            self.status_message =
                "Alt+C: 続けて C / X で Claude Code / Codex へ送信、V / B で貼り付けのみ（Shift 付きは場所付き）、N / M で新規セッション、P で GitHub Desktop の Push（他のキーで取り消し）"
                    .to_string();
        }
        match action {
            Some(Some((target, opts))) => self.start_send(target, opts),
            Some(None) => self.status_message = "送信を取り消しました".to_string(),
            None => {}
        }
    }
}
