//! Markdown ビューの表。

use super::render::{
    build_inline_job, link_at, scroll_to_hit, InlineStyle, MD_H2_COLOR, MD_TABLE_BORDER,
    MD_TABLE_HDR_BG, MD_TABLE_ROW_ALT_BG, MD_TEXT_BODY,
};
use super::text::TextPainter;
use super::{MdAlign, MdInline};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};

/// 表の列 c の文字揃えと、揃える基準の位置（セルの内側の幅に対する割合）。
pub(super) fn cell_halign(aligns: &[MdAlign], c: usize) -> (egui::Align, f32) {
    match aligns.get(c).copied().unwrap_or_default() {
        MdAlign::Left => (egui::Align::LEFT, 0.0),
        MdAlign::Center => (egui::Align::Center, 0.5),
        MdAlign::Right => (egui::Align::RIGHT, 1.0),
    }
}

/// 表を描く。`row_heights` は前のフレームで測った行の高さで、見えない行はこの高さだけ進めて
/// 文字を割り付けない。空なら全部割り付けて測る。
pub(super) fn paint_table(
    ui: &mut egui::Ui,
    (headers, aligns): (&[Vec<MdInline>], &[MdAlign]),
    rows: &[Vec<Vec<MdInline>>],
    font_size: f32,
    max_width: f32,
    row_heights: &mut Vec<f32>,
    texts: &mut TextPainter,
) {
    let col_count = headers.len().max(1);
    let cell_font = (font_size * 0.90).max(9.0);
    let pad_x = (font_size * 0.55).max(6.0);
    let pad_y = (font_size * 0.35).max(4.0);
    let col_w = (max_width / col_count as f32).max(80.0);
    let inner_w = (col_w - pad_x * 2.0).max(40.0);
    let row_w = col_w * col_count as f32;

    let mut paint_row = |ui: &mut egui::Ui,
                         r_idx: usize,
                         cells: &[Vec<MdInline>],
                         bg: Color32,
                         is_header: bool,
                         texts: &mut TextPainter| {
        if let Some(&height) = row_heights.get(r_idx) {
            let size = Vec2::new(row_w, height);
            let rect = Rect::from_min_size(ui.cursor().min, size);
            // 画面の外でも、検索の一致の位置は調べる
            if !ui.is_rect_visible(rect) && !texts.wants_cells(col_count) {
                ui.allocate_space(size);
                texts.line += col_count;
                return;
            }
        }
        let text_color = if is_header { MD_H2_COLOR } else { MD_TEXT_BODY };
        let mut galleys = Vec::with_capacity(col_count);
        let mut row_links = Vec::with_capacity(col_count);
        let mut max_h = cell_font * 1.25;

        for c in 0..col_count {
            let cell_inlines = cells.get(c).map(|v| v.as_slice()).unwrap_or(&[]);
            let (mut job, links) = build_inline_job(
                cell_inlines,
                InlineStyle {
                    bold: is_header,
                    ..InlineStyle::plain(cell_font, text_color)
                },
                inner_w,
            );
            job.halign = cell_halign(aligns, c).0;
            let galley = ui.fonts(|f| f.layout_job(job));
            max_h = max_h.max(galley.size().y);
            galleys.push(galley);
            row_links.push(links);
        }

        let row_h = max_h + pad_y * 2.0;
        match row_heights.get_mut(r_idx) {
            Some(height) => *height = row_h,
            None => row_heights.push(row_h),
        }
        let has_any_link = row_links.iter().any(|l| !l.is_empty());
        let (row_rect, resp) = ui.allocate_exact_size(
            Vec2::new(row_w, row_h),
            if has_any_link {
                Sense::click()
            } else {
                Sense::hover()
            },
        );

        if ui.is_rect_visible(row_rect) {
            let p = ui.painter();
            p.rect(
                row_rect,
                CornerRadius::ZERO,
                bg,
                Stroke::new(1.0_f32, MD_TABLE_BORDER),
                StrokeKind::Inside,
            );
        }
        if ui.is_rect_visible(row_rect) || texts.wants_cells(col_count) {
            let p = ui.painter();
            for (c, galley) in galleys.into_iter().enumerate() {
                let cell_x = row_rect.min.x + c as f32 * col_w;
                if c > 0 {
                    p.line_segment(
                        [
                            Pos2::new(cell_x, row_rect.min.y),
                            Pos2::new(cell_x, row_rect.max.y),
                        ],
                        Stroke::new(1.0_f32, MD_TABLE_BORDER),
                    );
                }
                let anchor_x = cell_x + pad_x + inner_w * cell_halign(aligns, c).1;
                let text_pos = Pos2::new(anchor_x, row_rect.min.y + pad_y);

                if !row_links[c].is_empty() {
                    if let Some(ptr) = resp.hover_pos() {
                        if ptr.x >= cell_x && ptr.x <= cell_x + col_w {
                            let cidx = galley.cursor_from_pos(ptr - text_pos).ccursor.index;
                            if let Some(url) = link_at(&row_links[c], cidx) {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                if resp.clicked() {
                                    texts.clicked_url = Some(url.to_string());
                                }
                            }
                        }
                    }
                }

                let cell_rect =
                    Rect::from_min_size(Pos2::new(cell_x, row_rect.min.y), Vec2::new(col_w, row_h));
                texts.paint(ui, galley, text_pos, cell_rect, text_color);
                texts.line += 1;
            }
        } else {
            texts.line += col_count;
        }
    };

    texts.cell = true;
    paint_row(ui, 0, headers, MD_TABLE_HDR_BG, true, texts);
    for (r_idx, row) in rows.iter().enumerate() {
        let bg = if r_idx % 2 == 1 {
            MD_TABLE_ROW_ALT_BG
        } else {
            Color32::TRANSPARENT
        };
        paint_row(ui, r_idx + 1, row, bg, false, texts);
    }
    scroll_to_hit(ui, texts);
}
