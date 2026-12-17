//! Markdown ビューの状態、描画、スクロールとリンク操作。

use super::{egui, window_style, BufferSlot, VzEditorApp};
use crate::markdown::{
    local_file_path, parse_markdown, render_markdown_view, MdBlock, MdImageCache, MdLayoutCache,
};
use std::path::{Path, PathBuf};

pub(super) struct MarkdownViewState {
    pub(super) visible: bool,
    pub(super) scroll_y: f32,
    pub(super) max_scroll_y: f32,
    pub(super) viewport_h: f32,
    pub(super) scroll_dirty: bool,
    cache_revision: Option<u64>,
    pub(super) blocks: Vec<MdBlock>,
    /// 見えていないブロックを飛ばすための、前のフレームで測ったブロックの位置
    layout: MdLayoutCache,
    /// 画像だけの段落に表示する画像
    images: MdImageCache,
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
            layout: MdLayoutCache::default(),
            images: MdImageCache::default(),
        }
    }
}

impl BufferSlot {
    pub(super) fn ensure_md_cache(&mut self) {
        if self.markdown.cache_revision != Some(self.buffer.revision) {
            self.markdown.blocks = parse_markdown(self.buffer.text_lines());
            self.markdown.cache_revision = Some(self.buffer.revision);
            self.markdown.layout.clear();
        }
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

        let mut clicked_url: Option<String> = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                let slot = &mut self.buffers[active_idx];
                let view = &mut slot.markdown;
                view.images.set_base(slot.buffer.file_path.as_deref());
                let apply_offset = view.scroll_dirty;
                let out = render_markdown_view(
                    ui,
                    active_idx,
                    &view.blocks,
                    font_size,
                    apply_offset.then_some(view.scroll_y),
                    &mut view.layout,
                    &mut view.images,
                );
                view.scroll_y = out.scroll_y;
                view.max_scroll_y = out.max_scroll_y;
                view.viewport_h = out.viewport_h;
                view.scroll_dirty = false;
                clicked_url = out.clicked_url;
            });

        if let Some(url) = clicked_url {
            self.open_markdown_link(ctx, &url);
        }
    }

    /// Markdown ビューのリンクを開く。別の Markdown ファイルなら VZ で開き、それ以外はブラウザで開く。
    pub(super) fn open_markdown_link(&mut self, ctx: &egui::Context, url: &str) {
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
