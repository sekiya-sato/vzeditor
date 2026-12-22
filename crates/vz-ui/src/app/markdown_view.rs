//! Markdown ビューの状態、描画、目次、スクロールとリンク操作。

use super::theme::{
    BG_GUTTER, FILER_ROW_CURSOR_ACTIVE, FILER_ROW_CURSOR_INACTIVE, GUTTER_SEP, TEXT_CYAN,
    TEXT_DIM_CYAN, TEXT_WHITE,
};
use super::{egui, spawn_save_dialog, window_style, AppMode, BufferSlot, VzEditorApp};
use crate::markdown::{
    collect_headings, find_heading, local_file_path, markdown_to_html, parse_markdown,
    render_markdown_view, MdBlock, MdHeading, MdViewCache,
};
use std::path::{Path, PathBuf};
use vz_core::buffer::TextBuffer;
use vz_core::search::SearchPattern;

pub(super) struct MarkdownViewState {
    pub(super) visible: bool,
    pub(super) scroll_y: f32,
    pub(super) max_scroll_y: f32,
    pub(super) viewport_h: f32,
    pub(super) scroll_dirty: bool,
    cache_revision: Option<u64>,
    pub(super) blocks: Vec<MdBlock>,
    pub(super) headings: Vec<MdHeading>,
    cache: MdViewCache,
    /// 移動先のブロック。位置を測り終えたフレームでスクロールする
    pub(super) jump: Option<usize>,
    /// 目次で現在の位置として示している見出し
    pub(super) toc_current: Option<usize>,
}

impl Default for MarkdownViewState {
    fn default() -> Self {
        Self {
            visible: false,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            viewport_h: 400.0,
            scroll_dirty: false,
            cache_revision: None,
            blocks: Vec::new(),
            headings: Vec::new(),
            cache: MdViewCache::default(),
            jump: None,
            toc_current: None,
        }
    }
}

impl BufferSlot {
    pub(super) fn ensure_md_cache(&mut self) {
        if self.markdown.cache_revision != Some(self.buffer.revision) {
            self.markdown.blocks = parse_markdown(self.buffer.text_lines());
            self.markdown.cache_revision = Some(self.buffer.revision);
            self.markdown.headings = collect_headings(&self.markdown.blocks);
            self.markdown.cache.clear();
            self.markdown.jump = None;
        }
    }
}

impl MarkdownViewState {
    /// ビューに表示した文字の選択・検索に使うバッファ。
    fn text_mut(&mut self) -> &mut TextBuffer {
        self.cache.text_mut(&self.blocks).buffer_mut()
    }

    /// ビューで選択・検索したことがあれば、そのバッファ。
    pub(super) fn text(&self) -> Option<&TextBuffer> {
        self.cache.text.as_ref().map(|text| text.buffer())
    }

    /// 選択があれば、コピーする文字。
    fn selected_text(&self, line_ending: &str) -> Option<String> {
        self.cache
            .text
            .as_ref()?
            .selected_text(&self.blocks, line_ending)
    }
}

impl VzEditorApp {
    pub(super) fn render_markdown_canvas(&mut self, ctx: &egui::Context) {
        // Disable IME while viewing Markdown so navigation/shortcut keys work cleanly.
        ctx.output_mut(|o| {
            o.ime = None;
        });

        let active_idx = self.active_buf;
        let font_size = self.font_size;
        self.cur_slot_mut().ensure_md_cache();

        if self.markdown_toc {
            self.render_markdown_toc(ctx);
        }
        let view = &mut self.cur_slot_mut().markdown;
        if let Some(block) = view.jump {
            if let Some(top) = view.cache.layout.block_top(block) {
                view.scroll_y = top;
                view.scroll_dirty = true;
                view.jump = None;
            } else {
                // 開いた直後は、このフレームで位置を測ってから移動する
                ctx.request_repaint();
            }
        }

        let syntax_highlight = self.syntax_highlight;
        let pattern = self.search.highlight();
        let mut clicked_url: Option<String> = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                let slot = &mut self.buffers[active_idx];
                let view = &mut slot.markdown;
                view.cache.images.set_base(slot.buffer.file_path.as_deref());
                view.cache.code.set_enabled(syntax_highlight);
                let apply_offset = view.scroll_dirty;
                let out = render_markdown_view(
                    ui,
                    active_idx,
                    &view.blocks,
                    font_size,
                    apply_offset.then_some(view.scroll_y),
                    pattern,
                    &mut view.cache,
                );
                view.scroll_y = out.scroll_y;
                view.max_scroll_y = out.max_scroll_y;
                view.viewport_h = out.viewport_h;
                view.scroll_dirty = false;
                if let Some(y) = out.scroll_to {
                    view.scroll_y = y;
                    view.scroll_dirty = true;
                    ui.ctx().request_repaint();
                } else if let Some(block) = out.reveal_block {
                    // 見えていないブロックは位置を調べられないので、先に上端まで送る
                    view.jump = Some(block);
                    ui.ctx().request_repaint();
                }
                clicked_url = out.clicked_url;
            });

        if let Some(url) = clicked_url {
            self.open_markdown_link(ctx, &url);
        }
    }

    /// 見出しの一覧。クリックした見出しへ移動し、表示中の見出しを示す。
    fn render_markdown_toc(&mut self, ctx: &egui::Context) {
        let font = egui::FontId::proportional((self.font_size * 0.9).max(9.0));
        let row_h = (font.size * 1.5).round();
        // 文書の上の余白（最低 12pt）より広く取り、先頭では最初の見出しを示す
        let margin = self.font_size.max(12.0) + 1.0;
        let view = &mut self.cur_slot_mut().markdown;
        // 画面の上端にかかっている見出し
        let line = view.scroll_y + margin;
        let current = view
            .headings
            .partition_point(|h| {
                view.cache
                    .layout
                    .block_top(h.block)
                    .is_some_and(|top| top <= line)
            })
            .checked_sub(1);
        let min_level = view.headings.iter().map(|h| h.level).min().unwrap_or(1);
        let mut jump = None;
        egui::SidePanel::right("markdown_toc")
            .resizable(true)
            .default_width(240.0)
            .width_range(120.0..=600.0)
            .frame(
                egui::Frame::NONE
                    .fill(window_style::bg(BG_GUTTER))
                    .inner_margin(egui::Margin::same(4))
                    .stroke(egui::Stroke::new(1.0_f32, GUTTER_SEP)),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                ui.label(
                    egui::RichText::new("目次")
                        .font(font.clone())
                        .strong()
                        .color(TEXT_CYAN),
                );
                ui.separator();
                if view.headings.is_empty() {
                    ui.label(
                        egui::RichText::new("見出しがありません")
                            .font(font.clone())
                            .color(TEXT_DIM_CYAN),
                    );
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut out = egui::ScrollArea::vertical()
                    .id_salt("markdown_toc_rows")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, view.headings.len(), |ui, range| {
                        for i in range {
                            let heading = &view.headings[i];
                            let size = egui::Vec2::new(ui.available_width(), row_h);
                            let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                            let fill = if current == Some(i) {
                                Some(FILER_ROW_CURSOR_ACTIVE)
                            } else {
                                resp.hovered().then_some(FILER_ROW_CURSOR_INACTIVE)
                            };
                            if let Some(fill) = fill {
                                window_style::bg_painter(ui.painter()).rect_filled(
                                    rect,
                                    egui::CornerRadius::same(2),
                                    window_style::bg(fill),
                                );
                            }
                            let indent = f32::from(heading.level - min_level) * font.size;
                            let x = rect.min.x + 4.0 + indent;
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                heading.text.clone(),
                                font.clone(),
                                TEXT_WHITE,
                            );
                            job.wrap = egui::text::TextWrapping::truncate_at_width(
                                (rect.max.x - x).max(font.size),
                            );
                            let galley = ui.fonts(|f| f.layout_job(job));
                            let y = rect.center().y - galley.size().y * 0.5;
                            ui.painter().galley(egui::pos2(x, y), galley, TEXT_WHITE);
                            let resp = resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(&heading.text);
                            if resp.clicked() {
                                jump = Some(heading.block);
                            }
                        }
                    });
                // 表示中の見出しが変わって目次の外に出たら、中央に見えるよう送る
                if current != view.toc_current {
                    view.toc_current = current;
                    let y = current.unwrap_or(0) as f32 * row_h;
                    let h = out.inner_rect.height();
                    let offset = out.state.offset.y;
                    if y < offset || y + row_h > offset + h {
                        let max = (out.content_size.y - h).max(0.0);
                        out.state.offset.y = (y - h * 0.5).clamp(0.0, max);
                        out.state.store(ui.ctx(), out.id);
                        ui.ctx().request_repaint();
                    }
                }
            });
        if jump.is_some() {
            view.jump = jump;
        }
    }

    pub(super) fn toggle_markdown_toc(&mut self) {
        self.markdown_toc = !self.markdown_toc;
        self.save_settings();
        self.status_message = if self.markdown_toc {
            "Markdown の目次を表示しました".into()
        } else {
            "Markdown の目次を隠しました".into()
        };
    }

    /// 表示中の文書の見出し（リンク先の `#` の後ろ）へ移動する。
    fn jump_to_markdown_heading(&mut self, fragment: &str) {
        if self.cur_buf().is_huge() {
            return;
        }
        let slot = self.cur_slot_mut();
        slot.ensure_md_cache();
        if let Some(heading) = find_heading(&slot.markdown.headings, fragment) {
            let message = format!("見出しへ移動しました: {}", heading.text);
            slot.markdown.jump = Some(heading.block);
            self.status_message = message;
        } else if fragment.is_empty() || fragment.eq_ignore_ascii_case("top") {
            self.scroll_markdown_to_top();
        } else {
            self.status_message = format!("見出しが見つかりません: #{fragment}");
        }
    }

    /// Markdown ビューのリンクを開く。`#見出し` は文書内を移動し、別の Markdown ファイルなら
    /// VZ で開き、それ以外はブラウザで開く。
    pub(super) fn open_markdown_link(&mut self, ctx: &egui::Context, url: &str) {
        let fragment = url.split_once('#').map(|(_, fragment)| fragment);
        if let (true, Some(fragment)) = (url.starts_with('#'), fragment) {
            self.jump_to_markdown_heading(fragment);
            return;
        }
        let base = self.cur_buf().file_path.as_deref();
        let Some(path) = markdown_link_path(base, url) else {
            ctx.open_url(egui::OpenUrl::new_tab(url));
            self.status_message = format!("リンクを開きました: {url}");
            return;
        };
        if !path.is_file() {
            self.status_message = format!("リンク先が見つかりません: {}", path.display());
            return;
        }
        if self.open_file_in_buffer(path) {
            // リンク元と同じくビューで表示する
            self.cur_slot_mut().markdown.visible = true;
            self.mark_md_scroll_dirty();
            if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
                self.jump_to_markdown_heading(fragment);
            }
        }
    }

    pub(super) fn toggle_markdown_view(&mut self) {
        if self.cur_buf().is_huge() {
            self.status_message = "巨大ファイルでは Markdown ビューを使えません".into();
            return;
        }
        self.ime_preedit.clear();
        let view = &mut self.cur_slot_mut().markdown;
        view.visible = !view.visible;
        if view.visible {
            view.scroll_dirty = true;
            self.status_message = "Markdown ビューモード [VIEW] (Alt+P で編集へ戻る)".to_string();
        } else {
            self.need_scroll_to_cursor = true;
            self.status_message = "テキスト編集モード [EDIT] (Alt+P でプレビューへ)".to_string();
        }
    }

    /// ビューの選択範囲の文字。
    pub(super) fn markdown_selected_text(&self) -> Option<String> {
        let slot = self.cur_slot();
        slot.markdown.selected_text(slot.buffer.line_ending)
    }

    pub(super) fn markdown_has_selection(&self) -> bool {
        self.cur_slot()
            .markdown
            .text()
            .is_some_and(TextBuffer::has_selection)
    }

    pub(super) fn select_all_markdown(&mut self) {
        let slot = self.cur_slot_mut();
        slot.ensure_md_cache();
        slot.markdown.text_mut().select_all();
        self.status_message = "すべて選択しました".into();
    }

    /// ビューの選択を解除する。選択が無ければ false。
    pub(super) fn clear_markdown_selection(&mut self) -> bool {
        let selected = self.markdown_has_selection();
        if selected {
            self.cur_slot_mut().markdown.text_mut().clear_selection();
        }
        selected
    }

    /// ビューに表示した文字を検索し、見つかれば選択して見えるところまで送る。
    /// 選択が無ければ、画面の上端から探す。
    pub(super) fn find_in_markdown(
        &mut self,
        pattern: &SearchPattern,
        up: bool,
        wrap: bool,
    ) -> bool {
        let slot = self.cur_slot_mut();
        slot.ensure_md_cache();
        let view = &mut slot.markdown;
        let top = view.cache.layout.block_at(view.scroll_y);
        let text = view.cache.text_mut(&view.blocks);
        if !text.buffer().has_selection() {
            let line = text.first_line(top);
            text.buffer_mut().clear_selection();
            text.buffer_mut().set_cursor(line, 0);
        }
        let Some((start, end)) = pattern.find(text.buffer(), up, wrap) else {
            return false;
        };
        text.buffer_mut().select_range(start, end);
        view.cache.reveal = Some(start);
        self.status_message = "検索結果を表示しました".into();
        true
    }

    /// メニュー「HTML へ書き出し」: 書き出し先を尋ねる。
    pub(super) fn trigger_html_export(&mut self) {
        if self.pending_dialog.is_some() || !self.can_export_html() {
            return;
        }
        let slot = self.cur_slot();
        let path = match &slot.buffer.file_path {
            Some(path) => path.with_extension("html"),
            None => PathBuf::from("untitled.html"),
        };
        self.html_export = Some((slot.tab_id, path.clone()));
        self.status_message = "HTML の書き出し先を選択中...".into();
        self.pending_dialog = Some(spawn_save_dialog(Some(&path)));
    }

    pub(super) fn can_export_html(&self) -> bool {
        self.mode == AppMode::Editor
            && !self.cur_buf().is_huge()
            && (self.is_markdown_view() || self.cur_buf().is_markdown())
    }

    /// 書き出し先が決まったら、編集中の内容を HTML で書く。
    pub(super) fn export_html(&mut self, tab_id: usize, path: &Path) {
        let color_code = self.syntax_highlight;
        // 開いているファイルを HTML で上書きしない
        if self.buffers.iter().any(|slot| {
            let open = slot.buffer.file_path.as_deref();
            open.is_some_and(|open| same_file(open, path))
        }) {
            self.status_message =
                "VZ で開いているファイルには書き出せません。別の名前にしてください".into();
            return;
        }
        let Some(slot) = self.buffers.iter_mut().find(|slot| slot.tab_id == tab_id) else {
            self.status_message = "書き出す文書が閉じられました".into();
            return;
        };
        slot.ensure_md_cache();
        let title = match slot.markdown.headings.first() {
            Some(heading) => heading.text.clone(),
            None => slot.buffer.display_name(),
        };
        let html = markdown_to_html(
            &slot.markdown.blocks,
            &title,
            slot.buffer.file_path.as_deref(),
            color_code,
        );
        self.status_message = match std::fs::write(path, html) {
            Ok(()) => format!("HTML へ書き出しました: {}", path.display()),
            Err(err) => format!("HTML へ書き出せません: {err}"),
        };
    }

    pub(super) fn scroll_markdown_by(&mut self, delta_y: f32) {
        let view = &mut self.cur_slot_mut().markdown;
        view.scroll_y = (view.scroll_y + delta_y).clamp(0.0, view.max_scroll_y);
        view.scroll_dirty = true;
    }

    pub(super) fn scroll_markdown_to_top(&mut self) {
        let view = &mut self.cur_slot_mut().markdown;
        view.scroll_y = 0.0;
        view.scroll_dirty = true;
    }

    pub(super) fn scroll_markdown_to_bottom(&mut self) {
        let view = &mut self.cur_slot_mut().markdown;
        view.scroll_y = view.max_scroll_y;
        view.scroll_dirty = true;
    }

    /// 表示中のバッファが Markdown ビューなら、スクロール位置の再計算を要求する。
    pub(super) fn mark_md_scroll_dirty(&mut self) {
        let slot = self.cur_slot_mut();
        if slot.markdown.visible {
            slot.markdown.scroll_dirty = true;
        }
    }

    /// 表示中のバッファが Markdown ビューなら " [VIEW]"。
    pub(super) fn view_tag(&self) -> &'static str {
        if self.cur_slot().markdown.visible {
            " [VIEW]"
        } else {
            ""
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Markdown のリンク先が Markdown ファイル（`.md` / `.markdown`）ならそのパスを返す。
/// 相対パスは `base`（リンク元のファイル）のフォルダから解決し、`#見出し`・`?…` と `%XX` を外す。
/// `http:` などファイル以外のスキームや、ページ内リンク（`#…` だけ）は None。
fn markdown_link_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let path = local_file_path(base, url)?;
    let is_md = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    is_md.then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_link_path_resolves_md_files_only() {
        let base = Path::new("/doc/README.md");
        assert_eq!(
            markdown_link_path(Some(base), "docs/基本設計.md#キー"),
            Some(PathBuf::from("/doc").join("docs/基本設計.md"))
        );
        assert_eq!(
            markdown_link_path(Some(base), "a%20b.MARKDOWN"),
            Some(PathBuf::from("/doc").join("a b.MARKDOWN"))
        );
        assert_eq!(
            markdown_link_path(None, "file:///C:/x/y.md"),
            Some(PathBuf::from("C:/x/y.md"))
        );
        assert_eq!(
            markdown_link_path(None, "file:///home/u/y.md"),
            Some(PathBuf::from("/home/u/y.md"))
        );
        assert_eq!(
            markdown_link_path(Some(base), "https://example.com/a.md"),
            None
        );
        assert_eq!(markdown_link_path(Some(base), "mailto:a@example.com"), None);
        assert_eq!(markdown_link_path(Some(base), "#見出し"), None);
        assert_eq!(markdown_link_path(Some(base), "image.png"), None);
        assert_eq!(
            markdown_link_path(None, "rel.md"),
            Some(PathBuf::from("rel.md"))
        );
    }
}
