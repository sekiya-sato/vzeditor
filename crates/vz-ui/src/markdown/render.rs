use super::code::append_code;
use super::images::{image_only, MdImageCache};
use super::text::{MdText, TextPainter};
use super::{MdAlert, MdAlign, MdBlock, MdInline, MdViewCache};
use eframe::egui::{
    self, text::LayoutJob, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextFormat, Vec2,
};
use std::ops::Range;
use vz_core::buffer::{TextBuffer, TextPos};
use vz_core::search::SearchPattern;

// --- VZ-Harmonized Markdown View Palette ---
pub(super) const MD_BG_NAVY: Color32 = Color32::from_rgb(8, 24, 56); // #081838
pub(super) const MD_TEXT_BODY: Color32 = Color32::from_rgb(230, 242, 255);
pub(super) const MD_TEXT_STRONG: Color32 = Color32::from_rgb(255, 255, 255);
pub(super) const MD_TEXT_ITALIC: Color32 = Color32::from_rgb(194, 232, 255);
pub(super) const MD_TEXT_MUTED: Color32 = Color32::from_rgb(122, 168, 214);

pub(super) const MD_H1_COLOR: Color32 = Color32::from_rgb(128, 240, 255);
pub(super) const MD_H2_COLOR: Color32 = Color32::from_rgb(96, 224, 255);
pub(super) const MD_H3_COLOR: Color32 = Color32::from_rgb(255, 220, 96);
pub(super) const MD_H4_COLOR: Color32 = Color32::from_rgb(168, 220, 255);

pub(super) const MD_INLINE_CODE_BG: Color32 = Color32::from_rgb(20, 54, 110);
pub(super) const MD_INLINE_CODE_FG: Color32 = Color32::from_rgb(255, 228, 132);

pub(super) const MD_CODE_BLOCK_BG: Color32 = Color32::from_rgb(5, 16, 38);
pub(super) const MD_CODE_BLOCK_BORDER: Color32 = Color32::from_rgb(42, 98, 168);
pub(super) const MD_CODE_LANG_BG: Color32 = Color32::from_rgb(14, 38, 82);
pub(super) const MD_CODE_LANG_FG: Color32 = Color32::from_rgb(112, 212, 255);

pub(super) const MD_QUOTE_BG: Color32 = Color32::from_rgb(12, 34, 74);
pub(super) const MD_QUOTE_BAR: Color32 = Color32::from_rgb(90, 212, 255);
pub(super) const MD_QUOTE_TEXT: Color32 = Color32::from_rgb(196, 226, 250);

pub(super) const MD_NOTE_COLOR: Color32 = Color32::from_rgb(88, 166, 255);
pub(super) const MD_TIP_COLOR: Color32 = Color32::from_rgb(63, 200, 110);
pub(super) const MD_IMPORTANT_COLOR: Color32 = Color32::from_rgb(188, 140, 255);
pub(super) const MD_WARNING_COLOR: Color32 = Color32::from_rgb(226, 170, 50);
pub(super) const MD_CAUTION_COLOR: Color32 = Color32::from_rgb(255, 110, 105);

pub(super) const MD_LINK_COLOR: Color32 = Color32::from_rgb(96, 228, 255);
pub(super) const MD_BULLET_COLOR: Color32 = Color32::from_rgb(96, 224, 255);
pub(super) const MD_ORDERED_COLOR: Color32 = Color32::from_rgb(255, 220, 96);
pub(super) const MD_CHECK_DONE: Color32 = Color32::from_rgb(116, 240, 168);
pub(super) const MD_CHECK_TODO: Color32 = Color32::from_rgb(104, 158, 212);

pub(super) const MD_RULE_COLOR: Color32 = Color32::from_rgb(42, 98, 168);
pub(super) const MD_H1_RULE_COLOR: Color32 = Color32::from_rgb(76, 186, 232);
pub(super) const MD_H2_RULE_COLOR: Color32 = Color32::from_rgb(32, 76, 138);

pub(super) const MD_TABLE_HDR_BG: Color32 = Color32::from_rgb(16, 46, 98);
pub(super) const MD_TABLE_ROW_ALT_BG: Color32 = Color32::from_rgb(11, 31, 70);
pub(super) const MD_TABLE_BORDER: Color32 = Color32::from_rgb(36, 82, 144);

// --- egui Markdown Renderer ---

#[derive(Debug, Default)]
pub struct MdRenderOutput {
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub viewport_h: f32,
    pub clicked_url: Option<String>,
    /// 選択・検索で次に送る位置
    pub scroll_to: Option<f32>,
    /// 検索の一致があり、まだ描いていないブロック
    pub reveal_block: Option<usize>,
}

/// 前のフレームで測った各ブロックの上端（ブロック列の先頭からの距離）。見えていない
/// ブロックはこの位置だけ進めて描かない。幅・文字サイズ・倍率が変わったら測り直す。
#[derive(Debug, Default)]
pub struct MdLayoutCache {
    key: Option<(f32, f32, f32)>,
    /// 文書の上端からブロック列の先頭までの距離
    top: f32,
    /// ブロックごとの上端と、最後に末尾の位置（ブロック数 + 1 個）
    starts: Vec<f32>,
    /// starts の各位置での項目の間隔（表を描くと以降の縦の間隔が 0 になる）
    spacing: Vec<Vec2>,
    /// 測った位置と描いた位置が続けて食い違った回数
    mismatches: u8,
}

/// 食い違いがこの回数続いたら、ブロックを飛ばさず毎回全部描く（測り直しと再描画を繰り返さない）
const MAX_LAYOUT_MISMATCHES: u8 = 8;

impl MdLayoutCache {
    /// ブロックを作り直したとき（文書の変更）に測り直させる。
    pub fn clear(&mut self) {
        self.forget_positions();
        self.mismatches = 0;
    }

    /// ブロックの上端までスクロールする位置。まだ測っていなければ None。
    pub fn block_top(&self, block: usize) -> Option<f32> {
        self.starts.get(block).map(|start| self.top + start)
    }

    /// スクロール位置 y の画面で最初に見えるブロック。まだ測っていなければ先頭。
    pub fn block_at(&self, y: f32) -> usize {
        self.starts
            .partition_point(|start| self.top + start <= y)
            .saturating_sub(1)
    }

    fn forget_positions(&mut self) {
        self.key = None;
        self.starts.clear();
        self.spacing.clear();
    }

    /// 測った位置が使えるなら、ブロック idx から先で最初に見える（visible の範囲に
    /// かかる）ブロックの番号。すべて見えなければブロック数。
    fn next_visible(&self, idx: usize, origin: f32, visible: egui::Rangef) -> usize {
        let blocks = self.starts.len() - 1;
        (idx..blocks)
            .find(|&k| {
                origin + self.starts[k + 1] >= visible.min && origin + self.starts[k] <= visible.max
            })
            .unwrap_or(blocks)
    }
}

#[derive(Clone, Copy)]
pub(super) struct InlineStyle {
    pub(super) size: f32,
    pub(super) color: Color32,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) strike: bool,
}

impl InlineStyle {
    /// 太字・斜体・打消しの無い文字。
    pub(super) fn plain(size: f32, color: Color32) -> Self {
        Self {
            size,
            color,
            bold: false,
            italic: false,
            strike: false,
        }
    }
}

/// 見出しの前の余白（先頭の見出しには付けない）。
pub(super) fn heading_gap(level: u8, font_size: f32) -> f32 {
    match level {
        1 => font_size * 0.9,
        2 => font_size * 0.75,
        _ => font_size * 0.5,
    }
}

/// 見出しの文字サイズと色。
pub(super) fn heading_style(level: u8, font_size: f32) -> (f32, Color32) {
    match level {
        1 => (font_size * 1.65, MD_H1_COLOR),
        2 => (font_size * 1.38, MD_H2_COLOR),
        3 => (font_size * 1.18, MD_H3_COLOR),
        _ => (font_size * 1.06, MD_H4_COLOR),
    }
}

/// 箇条書きの記号と色（タスクはチェック欄、それ以外は字下げで記号を変える）。
pub(super) fn bullet_marker(task: Option<bool>, indent: usize) -> (&'static str, Color32) {
    match task {
        Some(true) => ("☑", MD_CHECK_DONE),
        Some(false) => ("☐", MD_CHECK_TODO),
        None => match indent % 3 {
            0 => ("•", MD_BULLET_COLOR),
            1 => ("◦", MD_BULLET_COLOR),
            _ => ("▪", MD_BULLET_COLOR),
        },
    }
}

/// 注意書きの見出しと色。
fn alert_style(alert: MdAlert) -> (&'static str, Color32) {
    match alert {
        MdAlert::Note => ("Note", MD_NOTE_COLOR),
        MdAlert::Tip => ("Tip", MD_TIP_COLOR),
        MdAlert::Important => ("Important", MD_IMPORTANT_COLOR),
        MdAlert::Warning => ("Warning", MD_WARNING_COLOR),
        MdAlert::Caution => ("Caution", MD_CAUTION_COLOR),
    }
}

/// 引用の左の縦棒の色。
pub(super) fn quote_bar_color(alert: Option<MdAlert>) -> Color32 {
    alert.map_or(MD_QUOTE_BAR, |alert| alert_style(alert).1)
}

/// 引用の本文。注意書きは 1 行目に種類の見出しを付け、本文を斜体にしない。
pub(super) fn build_quote_job(
    alert: Option<MdAlert>,
    inlines: &[MdInline],
    size: f32,
    max_width: f32,
) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width.max(40.0);
    let mut links = Vec::new();
    let mut char_cursor = 0;
    if let Some(alert) = alert {
        let (title, color) = alert_style(alert);
        let title = [MdInline::Text(title.to_string()), MdInline::LineBreak];
        let style = InlineStyle {
            bold: true,
            ..InlineStyle::plain(size, color)
        };
        append_inlines(&mut job, &mut links, &mut char_cursor, &title, style);
    }
    let style = InlineStyle {
        italic: alert.is_none(),
        ..InlineStyle::plain(size, MD_QUOTE_TEXT)
    };
    append_inlines(&mut job, &mut links, &mut char_cursor, inlines, style);
    (job, links)
}

/// 番号付きリストの番号の欄の幅。
pub(super) fn ordered_marker_width(number: &str, font_size: f32) -> f32 {
    ((number.len() as f32 + 0.8) * font_size * 0.65).max(font_size * 1.8)
}

/// 文字位置 idx にあるリンクの URL。
fn link_at(links: &[(Range<usize>, String)], idx: usize) -> Option<&str> {
    links
        .iter()
        .find(|(range, _)| range.contains(&idx))
        .map(|(_, url)| url.as_str())
}

/// Build an egui `LayoutJob` from inline spans along with clickable link char ranges.
pub(super) fn build_inline_job(
    inlines: &[MdInline],
    style: InlineStyle,
    max_width: f32,
) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width.max(40.0);
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut char_cursor = 0usize;

    append_inlines(&mut job, &mut links, &mut char_cursor, inlines, style);
    (job, links)
}

fn append_inlines(
    job: &mut LayoutJob,
    links: &mut Vec<(Range<usize>, String)>,
    char_cursor: &mut usize,
    inlines: &[MdInline],
    style: InlineStyle,
) {
    for node in inlines {
        match node {
            MdInline::Text(text) => {
                let color = if style.strike {
                    MD_TEXT_MUTED
                } else if style.bold {
                    if style.color == MD_TEXT_BODY {
                        MD_TEXT_STRONG
                    } else {
                        style.color
                    }
                } else if style.italic && style.color == MD_TEXT_BODY {
                    MD_TEXT_ITALIC
                } else {
                    style.color
                };
                let mut fmt = TextFormat {
                    font_id: FontId::proportional(style.size),
                    color,
                    italics: style.italic,
                    ..Default::default()
                };
                if style.strike {
                    fmt.strikethrough = Stroke::new(1.2_f32, MD_TEXT_MUTED);
                }
                // Subtle faux-bold visual accent via underline-free stronger contrast + slight weight
                if style.bold && style.color == MD_TEXT_BODY {
                    fmt.font_id = FontId::proportional(style.size * 1.02);
                }
                job.append(text, 0.0, fmt);
                *char_cursor += text.chars().count();
            }
            MdInline::LineBreak => {
                job.append(
                    "\n",
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(style.size),
                        color: style.color,
                        ..Default::default()
                    },
                );
                *char_cursor += 1;
            }
            MdInline::Bold(children) => {
                let mut child_style = style;
                child_style.bold = true;
                append_inlines(job, links, char_cursor, children, child_style);
            }
            MdInline::Italic(children) => {
                let mut child_style = style;
                child_style.italic = true;
                append_inlines(job, links, char_cursor, children, child_style);
            }
            MdInline::BoldItalic(children) => {
                let mut child_style = style;
                child_style.bold = true;
                child_style.italic = true;
                append_inlines(job, links, char_cursor, children, child_style);
            }
            MdInline::Strikethrough(children) => {
                let mut child_style = style;
                child_style.strike = true;
                append_inlines(job, links, char_cursor, children, child_style);
            }
            MdInline::Code(code) => {
                let padded = format!(" {code} ");
                let fmt = TextFormat {
                    font_id: FontId::monospace((style.size * 0.92).max(9.0)),
                    color: MD_INLINE_CODE_FG,
                    background: MD_INLINE_CODE_BG,
                    ..Default::default()
                };
                job.append(&padded, 0.0, fmt);
                *char_cursor += padded.chars().count();
            }
            MdInline::Link { label, url } => {
                let start = *char_cursor;
                let first_section = job.sections.len();
                let first_link = links.len();
                let link_style = InlineStyle {
                    color: MD_LINK_COLOR,
                    ..style
                };
                if label.is_empty() {
                    let url = [MdInline::Text(url.clone())];
                    append_inlines(job, links, char_cursor, &url, link_style);
                } else {
                    append_inlines(job, links, char_cursor, label, link_style);
                }
                for section in &mut job.sections[first_section..] {
                    section.format.underline = Stroke::new(1.0_f32, MD_LINK_COLOR);
                }
                // 中の画像（バッジ）ではなく、外側のリンクを開く
                links.truncate(first_link);
                links.push((start..*char_cursor, url.clone()));
            }
            MdInline::Image { alt, url } => {
                let display = if alt.is_empty() {
                    format!("[IMG: {url}]")
                } else {
                    format!("[IMG: {alt}]")
                };
                let start = *char_cursor;
                let fmt = TextFormat {
                    font_id: FontId::monospace((style.size * 0.88).max(9.0)),
                    color: MD_CODE_LANG_FG,
                    background: MD_CODE_LANG_BG,
                    ..Default::default()
                };
                job.append(&display, 0.0, fmt);
                let len = display.chars().count();
                *char_cursor += len;
                if url.starts_with("http://") || url.starts_with("https://") {
                    links.push((start..*char_cursor, url.clone()));
                }
            }
        }
    }
}

/// Paint a wrapped rich-text galley with interactive hover/click detection for embedded links.
fn paint_rich_inlines(
    ui: &mut egui::Ui,
    inlines: &[MdInline],
    style: InlineStyle,
    max_width: f32,
    texts: &mut TextPainter,
) {
    let (job, links) = build_inline_job(inlines, style, max_width);
    let galley = ui.fonts(|f| f.layout_job(job));
    let size = galley.size();
    let sense = if links.is_empty() {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    let hovered_url = if links.is_empty() {
        None
    } else {
        resp.hover_pos().and_then(|pointer_pos| {
            let cidx = galley.cursor_from_pos(pointer_pos - rect.min).ccursor.index;
            link_at(&links, cidx)
        })
    };

    if let Some(url) = hovered_url {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if resp.clicked() {
            texts.clicked_url = Some(url.to_string());
        }
        resp.on_hover_text(url);
    }

    texts.paint(ui, galley, rect.min, rect, style.color);
}

/// 画像を表示幅に収めて描く。表示できない画像・読み込み中は `[IMG: …]` の文字で描く。
fn paint_image(
    ui: &mut egui::Ui,
    images: &mut MdImageCache,
    alt: &str,
    url: &str,
    font_size: f32,
    max_width: f32,
    texts: &mut TextPainter,
) {
    let Some(texture) = images.texture(ui.ctx(), url) else {
        let inline = MdInline::Image {
            alt: alt.to_string(),
            url: url.to_string(),
        };
        paint_rich_inlines(
            ui,
            std::slice::from_ref(&inline),
            InlineStyle::plain(font_size, MD_TEXT_BODY),
            max_width,
            texts,
        );
        return;
    };
    // 画像の 1 画素を 1 ポイントで表示し、幅に収まらなければ縮める
    let size = texture.size_vec2();
    let size = size * (max_width / size.x).min(1.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
    }
    if !alt.is_empty() {
        resp.on_hover_text(alt);
    }
}

/// Render parsed Markdown blocks into the current central panel with VZ-harmonized navy styling.
pub fn render_markdown_view(
    ui: &mut egui::Ui,
    id_salt: usize,
    blocks: &[MdBlock],
    font_size: f32,
    scroll_to: Option<f32>,
    search: Option<&SearchPattern>,
    cache: &mut MdViewCache,
) -> MdRenderOutput {
    let MdViewCache {
        layout,
        images,
        code: code_colors,
        text,
        reveal,
    } = cache;
    code_colors.poll();
    // 読み終わった画像があれば高さが変わるので測り直す
    if images.poll(ui.ctx()) {
        layout.clear();
    }
    let avail = ui.available_rect_before_wrap();
    crate::window_style::bg_painter(ui.painter()).rect_filled(
        avail,
        CornerRadius::ZERO,
        crate::window_style::bg(MD_BG_NAVY),
    );

    // 指でのスクロールは残し、マウスのドラッグは文字の選択に使う
    let touch = ui.input(|i| i.any_touches());
    let mut drag_scroll = 0.0;

    let mut scroll_area = egui::ScrollArea::vertical()
        .id_salt(("lz_md_view", id_salt))
        .auto_shrink([false, false])
        .drag_to_scroll(touch)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);

    if let Some(scroll_y) = scroll_to {
        scroll_area = scroll_area.vertical_scroll_offset(scroll_y.max(0.0));
    }

    let scroll_out = scroll_area.show(ui, |ui| {
        let pad_x = (font_size * 1.5).clamp(16.0, 40.0);
        let pad_y = (font_size * 1.0).clamp(12.0, 28.0);
        let avail_w = ui.available_width();
        let content_max_w = (avail_w - pad_x * 2.0).clamp(240.0, 960.0);
        let side_margin = ((avail_w - content_max_w) * 0.5).max(pad_x);

        // 背景で受けるので、上に描くリンクのクリックは妨げない。Tab での移動先にもしない
        let view_rect = ui.clip_rect();
        let mouse = ui.interact(
            view_rect,
            ui.id().with("md_select"),
            if touch {
                Sense::hover()
            } else {
                Sense::CLICK | Sense::DRAG
            },
        );
        let pointer = mouse
            .interact_pointer_pos()
            .filter(|_| mouse.dragged_by(egui::PointerButton::Primary) || mouse.clicked());
        let press = mouse
            .drag_started_by(egui::PointerButton::Primary)
            .then(|| ui.input(|i| i.pointer.press_origin()))
            .flatten();
        let mut texts = TextPainter::new(text.as_ref(), search, [press, pointer], *reveal);
        ui.style_mut().interaction.selectable_labels = false;

        let content_top = ui.cursor().min.y;
        ui.add_space(pad_y);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(side_margin);
            ui.vertical(|ui| {
                ui.set_width(content_max_w);
                ui.set_max_width(content_max_w);

                if blocks.is_empty() {
                    ui.add_space(font_size * 2.0);
                    ui.label(
                        egui::RichText::new(
                            "(空のドキュメント — Ctrl+P / Alt+P / Ctrl+K+V で編集モードへ戻ります)",
                        )
                        .font(FontId::monospace(font_size * 0.9))
                        .color(MD_TEXT_MUTED),
                    );
                    return;
                }

                let block_gap = (font_size * 0.65).max(8.0);

                // 前のフレームの測定が使えれば、見えていないブロックは位置だけ進める
                // （上下に画面 1 枚分の余裕を見る）。使えなければ全部描いて測る
                let origin = ui.cursor().min.y;
                let key = (content_max_w, font_size, ui.ctx().pixels_per_point());
                if layout.key.is_some_and(|k| k != key) {
                    layout.clear();
                }
                let measured = layout.mismatches < MAX_LAYOUT_MISMATCHES
                    && layout.key == Some(key)
                    && layout.starts.len() == blocks.len() + 1
                    && layout.spacing.len() == blocks.len() + 1;
                let clip = ui.clip_rect().y_range();
                let visible = egui::Rangef::new(
                    clip.min - clip.span().max(1.0),
                    clip.max + clip.span().max(1.0),
                );
                let mut starts = Vec::new();
                let mut spacing = Vec::new();
                let mut skip_to = 0;
                // 描いたブロックの高さが測ったときと違えば、次のフレームで測り直す。
                // 長い文書は f32 の丸めだけで高さが変わるので、全体の高さに応じた差は許す
                // （位置で比べると、続けて描くブロックの丸め誤差が積み重なって許す差を超える）
                let tolerance = layout
                    .starts
                    .last()
                    .map_or(0.01, |end| (end * f32::EPSILON * 8.0).max(0.01));
                let mut stale = false;
                for (idx, block) in blocks.iter().enumerate() {
                    if measured {
                        if idx < skip_to {
                            continue;
                        }
                        let next = layout.next_visible(idx, origin, visible);
                        if next > idx {
                            // 表は以降のブロックの縦の間隔を 0 にするので、飛ばした分も合わせる
                            ui.spacing_mut().item_spacing = layout.spacing[next];
                            ui.add_space(origin + layout.starts[next] - ui.cursor().min.y);
                            skip_to = next;
                            continue;
                        }
                    } else {
                        starts.push(ui.cursor().min.y - origin);
                        spacing.push(ui.spacing().item_spacing);
                    }
                    let block_top = ui.cursor().min.y;
                    texts.block = idx;
                    texts.line = 0;
                    texts.selectable = true;
                    texts.cell = false;
                    match block {
                        MdBlock::Heading { level, inlines } => {
                            if idx > 0 {
                                ui.add_space(heading_gap(*level, font_size));
                            }
                            let (h_size, h_color) = heading_style(*level, font_size);
                            paint_rich_inlines(
                                ui,
                                inlines,
                                InlineStyle {
                                    bold: true,
                                    ..InlineStyle::plain(h_size, h_color)
                                },
                                content_max_w,
                                &mut texts,
                            );
                            if *level <= 2 {
                                let (rule_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(content_max_w, 6.0),
                                    Sense::hover(),
                                );
                                let y = rule_rect.center().y;
                                let (stroke_w, stroke_col) = if *level == 1 {
                                    (2.0_f32, MD_H1_RULE_COLOR)
                                } else {
                                    (1.0_f32, MD_H2_RULE_COLOR)
                                };
                                ui.painter().line_segment(
                                    [Pos2::new(rule_rect.min.x, y), Pos2::new(rule_rect.max.x, y)],
                                    Stroke::new(stroke_w, stroke_col),
                                );
                            }
                            ui.add_space(block_gap * 0.7);
                        }

                        MdBlock::Paragraph(inlines) if image_only(inlines).is_some() => {
                            texts.selectable = false;
                            for (alt, url) in image_only(inlines).unwrap_or_default() {
                                paint_image(
                                    ui,
                                    images,
                                    alt,
                                    url,
                                    font_size,
                                    content_max_w,
                                    &mut texts,
                                );
                            }
                            ui.add_space(block_gap);
                        }

                        MdBlock::Paragraph(inlines) => {
                            paint_rich_inlines(
                                ui,
                                inlines,
                                InlineStyle::plain(font_size, MD_TEXT_BODY),
                                content_max_w,
                                &mut texts,
                            );
                            ui.add_space(block_gap);
                        }

                        MdBlock::CodeBlock { lang, code } => {
                            let code_font_size = (font_size * 0.90).max(9.0);
                            // 全部描いて測るフレームでも、見える辺りのブロックだけ解析する
                            // （色は大きさに影響しない。高さは多めに見積もる）
                            let top = ui.cursor().min.y;
                            let rough_h = (code.lines().count() + 4) as f32 * code_font_size * 2.0;
                            let spans = if visible.intersects(egui::Rangef::new(top, top + rough_h))
                            {
                                code_colors.spans(ui.ctx(), idx, lang, code)
                            } else {
                                &[]
                            };
                            egui::Frame::NONE
                                .fill(MD_CODE_BLOCK_BG)
                                .stroke(Stroke::new(1.0_f32, MD_CODE_BLOCK_BORDER))
                                .corner_radius(CornerRadius::same(3))
                                .inner_margin(egui::Margin::symmetric(
                                    (font_size * 0.75).round() as i8,
                                    (font_size * 0.55).round() as i8,
                                ))
                                .show(ui, |ui| {
                                    ui.set_min_width((content_max_w - font_size * 1.5).max(120.0));
                                    if !lang.is_empty() {
                                        ui.horizontal(|ui| {
                                            egui::Frame::NONE
                                                .fill(MD_CODE_LANG_BG)
                                                .corner_radius(CornerRadius::same(2))
                                                .inner_margin(egui::Margin::symmetric(6, 1))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        egui::RichText::new(lang)
                                                            .font(FontId::monospace(
                                                                (code_font_size * 0.82).max(8.5),
                                                            ))
                                                            .color(MD_CODE_LANG_FG),
                                                    );
                                                });
                                        });
                                        ui.add_space(4.0);
                                    }
                                    egui::ScrollArea::horizontal()
                                        .id_salt(("md_code", id_salt, idx))
                                        .drag_to_scroll(touch)
                                        .show(ui, |ui| {
                                            // 折り返すと高さが幅で変わるので、横スクロールで見せる
                                            let mut job = LayoutJob::default();
                                            append_code(&mut job, code, spans, code_font_size);
                                            job.wrap.max_width = f32::INFINITY;
                                            let galley = ui.fonts(|f| f.layout_job(job));
                                            let (rect, _) = ui
                                                .allocate_exact_size(galley.size(), Sense::hover());
                                            texts.paint(ui, galley, rect.min, rect, MD_TEXT_BODY);
                                            scroll_to_hit(ui, &texts);
                                        });
                                });
                            ui.add_space(block_gap);
                        }

                        MdBlock::BulletItem {
                            indent,
                            task,
                            inlines,
                        } => {
                            let indent_px = (*indent as f32) * (font_size * 1.35);
                            let marker_w = font_size * 1.35;
                            let text_w = (content_max_w - indent_px - marker_w).max(80.0);

                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if indent_px > 0.0 {
                                    ui.add_space(indent_px);
                                }
                                let (marker, color) = bullet_marker(*task, *indent);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(marker_w, font_size * 1.3),
                                    egui::Layout::left_to_right(egui::Align::TOP),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(marker)
                                                .font(FontId::monospace(font_size))
                                                .color(color),
                                        );
                                    },
                                );
                                paint_rich_inlines(
                                    ui,
                                    inlines,
                                    InlineStyle::plain(font_size, MD_TEXT_BODY),
                                    text_w,
                                    &mut texts,
                                );
                            });
                            ui.add_space(font_size * 0.28);
                        }

                        MdBlock::OrderedItem {
                            indent,
                            number,
                            inlines,
                        } => {
                            let indent_px = (*indent as f32) * (font_size * 1.35);
                            let marker_w = ordered_marker_width(number, font_size);
                            let text_w = (content_max_w - indent_px - marker_w).max(80.0);

                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if indent_px > 0.0 {
                                    ui.add_space(indent_px);
                                }
                                ui.allocate_ui_with_layout(
                                    Vec2::new(marker_w, font_size * 1.3),
                                    egui::Layout::left_to_right(egui::Align::TOP),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(number)
                                                .font(FontId::monospace(font_size * 0.95))
                                                .strong()
                                                .color(MD_ORDERED_COLOR),
                                        );
                                    },
                                );
                                paint_rich_inlines(
                                    ui,
                                    inlines,
                                    InlineStyle::plain(font_size, MD_TEXT_BODY),
                                    text_w,
                                    &mut texts,
                                );
                            });
                            ui.add_space(font_size * 0.28);
                        }

                        MdBlock::BlockQuote {
                            depth,
                            alert,
                            inlines,
                        } => {
                            let extra_indent = (depth.saturating_sub(1) as f32) * font_size;
                            let bar_w = 3.5_f32;
                            let inner_pad_x = (font_size * 0.75).max(10.0);
                            let inner_pad_y = (font_size * 0.45).max(6.0);
                            let quote_w =
                                (content_max_w - extra_indent - bar_w - inner_pad_x * 2.0)
                                    .max(100.0);

                            let (job, links) = build_quote_job(*alert, inlines, font_size, quote_w);
                            let galley = ui.fonts(|f| f.layout_job(job));
                            let box_h = galley.size().y + inner_pad_y * 2.0;
                            let total_w = content_max_w;

                            let (outer_rect, resp) = ui.allocate_exact_size(
                                Vec2::new(total_w, box_h),
                                if links.is_empty() {
                                    Sense::hover()
                                } else {
                                    Sense::click()
                                },
                            );

                            let box_rect = Rect::from_min_max(
                                Pos2::new(outer_rect.min.x + extra_indent, outer_rect.min.y),
                                outer_rect.max,
                            );
                            let text_origin = Pos2::new(
                                box_rect.min.x + bar_w + inner_pad_x,
                                box_rect.min.y + inner_pad_y,
                            );

                            if !links.is_empty() {
                                if let Some(ptr) = resp.hover_pos() {
                                    let rel = ptr - text_origin;
                                    let cidx = galley.cursor_from_pos(rel).ccursor.index;
                                    if let Some(url) = link_at(&links, cidx) {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                        if resp.clicked() {
                                            texts.clicked_url = Some(url.to_string());
                                        }
                                        resp.on_hover_text(url);
                                    }
                                }
                            }

                            if ui.is_rect_visible(box_rect) {
                                let p = ui.painter();
                                p.rect_filled(box_rect, CornerRadius::same(2), MD_QUOTE_BG);
                                let bar_rect = Rect::from_min_size(
                                    box_rect.min,
                                    Vec2::new(bar_w, box_rect.height()),
                                );
                                p.rect_filled(
                                    bar_rect,
                                    CornerRadius::same(1),
                                    quote_bar_color(*alert),
                                );
                            }
                            texts.paint(ui, galley, text_origin, box_rect, MD_QUOTE_TEXT);
                            ui.add_space(block_gap);
                        }

                        MdBlock::HorizontalRule => {
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(content_max_w, font_size * 0.9),
                                Sense::hover(),
                            );
                            let y = rect.center().y;
                            ui.painter().line_segment(
                                [Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y)],
                                Stroke::new(1.5_f32, MD_RULE_COLOR),
                            );
                            ui.add_space(block_gap * 0.5);
                        }

                        MdBlock::Table {
                            headers,
                            aligns,
                            rows,
                        } => {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            // 列の多い表は本文より広くなる。以降のブロックの幅を広げないよう中に収める
                            egui::ScrollArea::horizontal()
                                .id_salt(("md_table", id_salt, idx))
                                .drag_to_scroll(touch)
                                .show(ui, |ui| {
                                    render_markdown_table(
                                        ui,
                                        headers,
                                        aligns,
                                        rows,
                                        font_size,
                                        content_max_w,
                                        &mut texts,
                                    );
                                });
                            ui.add_space(block_gap);
                        }
                    }
                    if measured {
                        let height = ui.cursor().min.y - block_top;
                        let expected = layout.starts[idx + 1] - layout.starts[idx];
                        stale |= (height - expected).abs() > tolerance;
                    }
                }
                if measured {
                    if stale {
                        layout.forget_positions();
                        layout.mismatches += 1;
                        ui.ctx().request_repaint();
                    } else {
                        layout.mismatches = 0;
                    }
                } else {
                    starts.push(ui.cursor().min.y - origin);
                    spacing.push(ui.spacing().item_spacing);
                    layout.key = Some(key);
                    layout.top = origin - content_top;
                    layout.starts = starts;
                    layout.spacing = spacing;
                }
                ui.add_space(pad_y * 2.0);
            });
            ui.add_space(side_margin);
        });

        // 描いている間は前のフレームの選択を使い、マウスの操作は次のフレームから反映する
        let found = texts.found();
        let clicked_url = texts.clicked_url.take();
        let revealed = texts.revealed.map(|(_, rect)| rect);
        let reveal_drawn = texts.reveal_drawn;
        if clicked_url.is_none() {
            if let Some(pos) = found[1] {
                let shift = ui.input(|i| i.modifiers.shift);
                let word = mouse.double_clicked();
                let line = mouse.triple_clicked();
                // 選択の無い単なるクリックのために、文字の写しは作らない
                if text.is_some() || mouse.dragged() || shift || word || line {
                    let text = text.get_or_insert_with(|| MdText::new(blocks));
                    let pos = if word {
                        pos.char_pos(text)
                    } else {
                        pos.text_pos(text)
                    };
                    let press = found[0].map(|press| press.text_pos(text));
                    let buffer = text.buffer_mut();
                    let before = buffer.selection_range();
                    select_by_mouse(buffer, pos, press, &mouse, shift);
                    if buffer.selection_range() != before {
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
        if let Some(pointer) = pointer.filter(|_| mouse.dragged()) {
            // 画面の外へ引いている間は、離れた距離に応じて送る
            let over = pointer.y - pointer.y.clamp(view_rect.min.y, view_rect.max.y);
            if over != 0.0 {
                drag_scroll = over * 8.0 * ui.input(|i| i.stable_dt).min(0.05);
                ui.ctx().request_repaint();
            }
        }
        (clicked_url, revealed, reveal_drawn)
    });
    let (clicked_url, revealed, reveal_drawn) = scroll_out.inner;

    let viewport_h = scroll_out.inner_rect.height().max(1.0);
    let max_scroll_y = (scroll_out.content_size.y - viewport_h).max(0.0);

    let scroll_y = scroll_out.state.offset.y;
    let mut next_scroll = (drag_scroll != 0.0).then_some(scroll_y + drag_scroll);
    let mut reveal_block = None;
    if let Some((line, _)) = *reveal {
        if let Some(rect) = revealed {
            let view = scroll_out.inner_rect;
            if rect.min.y < view.min.y || rect.max.y > view.max.y {
                next_scroll = Some(scroll_y + rect.center().y - view.center().y);
            }
            *reveal = None;
        } else if reveal_drawn {
            // 描いたのに位置が分からなければ諦める（送り続けない）
            *reveal = None;
        } else {
            reveal_block = text.as_ref().map(|text| text.block_of(line));
        }
    }

    MdRenderOutput {
        scroll_y,
        max_scroll_y,
        viewport_h,
        clicked_url,
        scroll_to: next_scroll.map(|y| y.clamp(0.0, max_scroll_y)),
        reveal_block,
    }
}

/// マウスの操作で選択範囲を変える。press はドラッグを始めた位置。
fn select_by_mouse(
    buffer: &mut TextBuffer,
    pos: TextPos,
    press: Option<TextPos>,
    mouse: &egui::Response,
    shift: bool,
) {
    if mouse.triple_clicked() {
        let end = buffer.line_char_len(pos.0);
        buffer.select_range((pos.0, 0), (pos.0, end));
    } else if mouse.double_clicked() {
        let (start, end) = buffer.word_range_at(pos);
        buffer.select_range((pos.0, start), (pos.0, end));
    } else if mouse.dragged() {
        match press {
            Some(press) if !shift => buffer.select_range(press, pos),
            _ => {
                buffer.begin_selection_if_none();
                buffer.set_cursor(pos.0, pos.1);
            }
        }
    } else {
        if shift {
            buffer.begin_selection_if_none();
        } else {
            buffer.clear_selection();
        }
        buffer.set_cursor(pos.0, pos.1);
    }
}

/// 横スクロールする枠の中で検索の一致を描いたら、見えるところまで横に送る。
fn scroll_to_hit(ui: &egui::Ui, texts: &TextPainter) {
    if let Some((_, rect)) = texts.revealed.filter(|(block, _)| *block == texts.block) {
        ui.scroll_to_rect_animation(rect, None, egui::style::ScrollAnimation::none());
    }
}

/// 表の列 c の文字揃えと、揃える基準の位置（セルの内側の幅に対する割合）。
pub(super) fn cell_halign(aligns: &[MdAlign], c: usize) -> (egui::Align, f32) {
    match aligns.get(c).copied().unwrap_or_default() {
        MdAlign::Left => (egui::Align::LEFT, 0.0),
        MdAlign::Center => (egui::Align::Center, 0.5),
        MdAlign::Right => (egui::Align::RIGHT, 1.0),
    }
}

fn render_markdown_table(
    ui: &mut egui::Ui,
    headers: &[Vec<MdInline>],
    aligns: &[MdAlign],
    rows: &[Vec<Vec<MdInline>>],
    font_size: f32,
    max_width: f32,
    texts: &mut TextPainter,
) {
    let col_count = headers.len().max(1);
    let cell_font = (font_size * 0.90).max(9.0);
    let pad_x = (font_size * 0.55).max(6.0);
    let pad_y = (font_size * 0.35).max(4.0);
    let col_w = (max_width / col_count as f32).max(80.0);
    let inner_w = (col_w - pad_x * 2.0).max(40.0);

    let paint_row = |ui: &mut egui::Ui,
                     cells: &[Vec<MdInline>],
                     bg: Color32,
                     is_header: bool,
                     texts: &mut TextPainter| {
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
        let has_any_link = row_links.iter().any(|l| !l.is_empty());
        let (row_rect, resp) = ui.allocate_exact_size(
            Vec2::new(col_w * col_count as f32, row_h),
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
        // 画面の外でも、検索の一致の位置は調べる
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
    paint_row(ui, headers, MD_TABLE_HDR_BG, true, texts);
    for (r_idx, row) in rows.iter().enumerate() {
        let bg = if r_idx % 2 == 1 {
            MD_TABLE_ROW_ALT_BG
        } else {
            Color32::TRANSPARENT
        };
        paint_row(ui, row, bg, false, texts);
    }
    scroll_to_hit(ui, texts);
}
#[cfg(test)]
mod tests {
    use super::super::parse_markdown;
    use super::*;

    /// 見えていないブロックを飛ばしても、画面に出る図形は全部描いたときと同じ
    #[test]
    fn skipping_hidden_blocks_paints_the_same_shapes() {
        let mut text = String::new();
        for i in 0..40 {
            text.push_str(&format!(
                "# 見出し {i}\n\n本文 {i} の段落です。[リンク](https://example.com/{i}) と **太字** と `code`。\
                 長い文章で折り返しが起きるように、同じ文をもう一度書きます。長い文章で折り返しが起きるように。\n\n\
                 ## 小見出し\n\n- 項目 A\n  - 入れ子 B\n- [x] 済み\n\n1. 一つ目\n2. 二つ目\n\n\
                 > 引用 {i}\n\n```text\nfn main() {{ println!(\"{i}\"); }}\n```\n\n| a | b |\n|---|---|\n| 1 | {i} |\n\n---\n\n"
            ));
        }
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let blocks = parse_markdown(&lines);
        assert!(blocks.len() > 300);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let render = |ctx: &egui::Context, cache: &mut MdViewCache, scroll: f32, apply: bool| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut out = None;
            let full = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        out = Some(render_markdown_view(
                            ui,
                            0,
                            &blocks,
                            16.0,
                            apply.then_some(scroll),
                            None,
                            cache,
                        ));
                    });
            });
            let shapes: Vec<_> = full
                .shapes
                .into_iter()
                .filter(|s| {
                    let r = s.shape.visual_bounding_rect();
                    r.is_positive() && s.clip_rect.intersects(r) && screen.intersects(r)
                })
                .collect();
            (shapes, out.unwrap_or_default())
        };

        let cached_ctx = egui::Context::default();
        let full_ctx = egui::Context::default();
        let mut cached = MdViewCache::default();
        let mut max_scroll = 0.0;
        for step in 0..12 {
            let scroll = max_scroll * step as f32 / 11.0;
            for frame in 0..3 {
                let apply = frame == 0;
                let (a, out_a) = render(&cached_ctx, &mut cached, scroll, apply);
                let (b, out_b) = render(&full_ctx, &mut MdViewCache::default(), scroll, apply);
                if frame == 2 {
                    assert!(
                        cached.layout.key.is_some(),
                        "step {step}: 測った位置が使われていない"
                    );
                    assert_eq!(out_a.scroll_y, out_b.scroll_y, "step {step}");
                    assert_eq!(out_a.max_scroll_y, out_b.max_scroll_y, "step {step}");
                    assert_eq!(a.len(), b.len(), "step {step}");
                    assert!(a == b, "step {step}: 図形が違う");
                }
                max_scroll = out_b.max_scroll_y;
            }
        }
        assert!(max_scroll > 5000.0);
    }

    /// 本文より広い表が画面の外にあっても、後ろのコードブロックの高さは変わらず、
    /// 測り直しと再描画が続かない（続くと画面がちらつく）
    #[test]
    fn wide_table_does_not_cause_endless_remeasure() {
        let row = |cell: &str| format!("|{}\n", format!(" {cell} |").repeat(16));
        let mut text = format!("{}{}", row("列"), row("---"));
        for _ in 0..60 {
            text.push_str(&row("値"));
        }
        for i in 0..40 {
            let code = "long code line ".repeat(10 + i);
            text.push_str(&format!("\n## 見出し {i}\n\n```\n{code}\n```\n"));
        }
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let blocks = parse_markdown(&lines);

        let ctx = egui::Context::default();
        let mut cache = MdViewCache::default();
        let mut render = |scroll_to: Option<f32>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 620.0))),
                ..Default::default()
            };
            let mut out = MdRenderOutput::default();
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        out =
                            render_markdown_view(ui, 0, &blocks, 16.0, scroll_to, None, &mut cache);
                    });
            });
            (
                out.max_scroll_y,
                cache.layout.key.is_some(),
                cache.layout.mismatches,
            )
        };

        render(Some(0.0));
        let (max_scroll, _, _) = render(None);
        for step in 0..=20 {
            render(Some(max_scroll * step as f32 / 20.0));
            for _ in 0..3 {
                render(None);
            }
            for _ in 0..4 {
                assert_eq!(render(None), (max_scroll, true, 0), "step {step}");
            }
        }
    }

    /// 1MB を超える文書でも、座標の丸め誤差を位置の食い違いとみなして全部描き直さない
    #[test]
    fn long_document_is_not_remeasured_by_rounding() {
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str(&format!("## 見出し {i}\n\n本文 {i}\n\n- 項目 {i}\n\n"));
        }
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let blocks = parse_markdown(&lines);
        let ctx = egui::Context::default();
        let mut cache = MdViewCache::default();
        let mut render = |scroll_to: Option<f32>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 620.0))),
                ..Default::default()
            };
            let mut max_scroll = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    max_scroll =
                        render_markdown_view(ui, 0, &blocks, 15.3, scroll_to, None, &mut cache)
                            .max_scroll_y;
                });
            });
            (max_scroll, cache.layout.mismatches)
        };
        render(Some(0.0));
        let (max_scroll, _) = render(None);
        assert!(max_scroll > 1_000_000.0);
        for step in 1..=10 {
            render(Some(max_scroll * step as f32 / 10.0));
            for _ in 0..3 {
                assert_eq!(render(None).1, 0, "step {step}");
            }
        }
    }

    /// 座標が 1 ポイント単位に丸められる高さの文書で、先頭と末尾を行き来しても測り直さない
    #[test]
    fn very_tall_document_is_not_remeasured_by_accumulated_rounding() {
        let small = "- 項目\n".repeat(300) + "\n";
        let tall = format!("```\n{}```\n\n", "\n".repeat(5_000)).repeat(130);
        let text = format!("{small}{tall}{small}");
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let blocks = parse_markdown(&lines);
        let ctx = egui::Context::default();
        let mut cache = MdViewCache::default();
        let mut render = |scroll_to: Option<f32>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 900.0))),
                ..Default::default()
            };
            let mut max_scroll = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    max_scroll =
                        render_markdown_view(ui, 0, &blocks, 15.3, scroll_to, None, &mut cache)
                            .max_scroll_y;
                });
            });
            (max_scroll, cache.layout.mismatches)
        };
        render(Some(0.0));
        let (max_scroll, _) = render(None);
        assert!(max_scroll > 8_400_000.0, "{max_scroll}");
        for step in 0..12 {
            let back = if step % 2 == 0 {
                step as f32 * 300.0
            } else {
                0.0
            };
            for scroll in [max_scroll - back, back] {
                render(Some(scroll));
                assert_eq!(render(None).1, 0, "step {step} {scroll}");
            }
        }
    }

    /// 右寄せ・中央寄せの列の文字がセルの内側に収まり、リンクの範囲はバッジ全体になる
    #[test]
    fn table_alignment_and_badge_link() {
        let lines: Vec<String> = ["|a|b|c|", "|:--|:-:|--:|", "|1|2|3|"]
            .map(String::from)
            .to_vec();
        let blocks = parse_markdown(&lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 620.0))),
            ..Default::default()
        };
        let full = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_markdown_view(
                    ui,
                    0,
                    &blocks,
                    16.0,
                    None,
                    None,
                    &mut MdViewCache::default(),
                );
            });
        });
        let x = |label: &str| {
            full.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center().x)
                    }
                    _ => None,
                })
                .unwrap()
        };
        // 列の幅は 320pt。左端・中央・右端からの距離で揃えを確かめる
        let (left, center, right) = (x("1"), x("2"), x("3"));
        assert!((center - left - 460.0).abs() < 15.0, "{left} {center}");
        assert!((right - center - 460.0).abs() < 15.0, "{center} {right}");

        let badge = parse_markdown(&["x [![CI](https://e/b.svg)](https://e/ci)".to_string()]);
        let MdBlock::Paragraph(inlines) = &badge[0] else {
            panic!("{badge:?}");
        };
        let (job, links) = build_inline_job(inlines, InlineStyle::plain(16.0, MD_TEXT_BODY), 500.0);
        assert_eq!(job.text, "x [IMG: CI]");
        assert_eq!(links, [(2..11, "https://e/ci".to_string())]);
    }
}
