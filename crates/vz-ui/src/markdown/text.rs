//! ビューに表示した文字の選択・コピー・検索。表示どおりの文字を `TextBuffer` に写し、
//! 選択範囲と検索の位置をその行・桁で持つ。

use super::render::{build_inline_job, build_quote_job, InlineStyle};
use super::{images::image_only, MdBlock, MdInline};
use crate::app::theme::{SEARCH_HIT_BG, SEARCH_HIT_FG, SELECTION_BG};
use eframe::egui::{
    self,
    epaint::text::Row,
    text::{Galley, LayoutJob},
    Color32, CornerRadius, Pos2, Rect, TextFormat,
};
use std::ops::Range;
use std::sync::Arc;
use vz_core::buffer::{TextBuffer, TextPos};
use vz_core::search::SearchPattern;

/// 表示した文字の写し。表はセルごと、それ以外は表示の改行ごとに 1 行にする。
pub struct MdText {
    buffer: TextBuffer,
    /// ブロックごとの先頭の行と、最後に行数（ブロック数 + 1 個）
    first_line: Vec<usize>,
}

impl MdText {
    pub(super) fn new(blocks: &[MdBlock]) -> Self {
        let mut lines = Vec::new();
        let mut first_line = Vec::with_capacity(blocks.len() + 1);
        for block in blocks {
            first_line.push(lines.len());
            push_block_lines(block, &mut lines);
        }
        first_line.push(lines.len());
        Self {
            buffer: TextBuffer::from_lines(lines),
            first_line,
        }
    }

    pub fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        &mut self.buffer
    }

    pub fn first_line(&self, block: usize) -> usize {
        self.first_line.get(block).copied().unwrap_or_default()
    }

    /// 行のあるブロック。
    pub(super) fn block_of(&self, line: usize) -> usize {
        self.first_line
            .partition_point(|&first| first <= line)
            .saturating_sub(1)
    }

    fn pos(&self, pos: MdPos) -> TextPos {
        (self.first_line(pos.block) + pos.line, pos.col)
    }

    /// 選択した文字。表のセルはタブで、続くリストの項目は改行で、ほかのブロックは空行で区切る。
    pub fn selected_text(&self, blocks: &[MdBlock], line_ending: &str) -> Option<String> {
        let (start, end) = self.buffer.selection_range()?;
        let mut out = String::new();
        let mut block = self.block_of(start.0);
        for line in start.0..=end.0 {
            if line > start.0 {
                let previous = block;
                block = self.block_of(line);
                let same_list = is_list(&blocks[previous]) && is_list(&blocks[block]);
                match &blocks[block] {
                    MdBlock::Table { headers, .. }
                        if previous == block
                            && !(line - self.first_line[block])
                                .is_multiple_of(headers.len().max(1)) =>
                    {
                        out.push('\t');
                    }
                    _ if previous == block || same_list => out.push_str(line_ending),
                    _ => {
                        out.push_str(line_ending);
                        out.push_str(line_ending);
                    }
                }
            }
            let from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 {
                end.1
            } else {
                self.buffer.line_char_len(line)
            };
            out.push_str(&self.buffer.text_in_range((line, from), (line, to)));
        }
        Some(out)
    }
}

fn is_list(block: &MdBlock) -> bool {
    matches!(
        block,
        MdBlock::BulletItem { .. } | MdBlock::OrderedItem { .. }
    )
}

/// ブロックの表示どおりの文字を行に分けて足す（リストの記号と画像だけの段落は含めない）。
fn push_block_lines(block: &MdBlock, lines: &mut Vec<String>) {
    let style = InlineStyle::plain(16.0, Color32::WHITE);
    let text = |inlines: &[MdInline]| build_inline_job(inlines, style, 0.0).0.text;
    let mut push = |text: &str| lines.extend(text.split('\n').map(str::to_string));
    match block {
        MdBlock::Paragraph(inlines) if image_only(inlines).is_some() => {}
        MdBlock::Heading { inlines, .. }
        | MdBlock::Paragraph(inlines)
        | MdBlock::BulletItem { inlines, .. }
        | MdBlock::OrderedItem { inlines, .. } => push(&text(inlines)),
        MdBlock::BlockQuote { alert, inlines, .. } => {
            push(&build_quote_job(*alert, inlines, 16.0, 0.0).0.text);
        }
        MdBlock::CodeBlock { code, .. } => push(code),
        MdBlock::HorizontalRule => {}
        MdBlock::Table { headers, rows, .. } => {
            // セルと行を 1 対 1 にする
            for cell in std::iter::once(headers).chain(rows).flatten() {
                lines.push(text(cell).replace('\n', " "));
            }
        }
    }
}

/// 描いた文字の中の位置。line はブロックの中の行（表ではセルの番号）
#[derive(Clone, Copy, Debug)]
struct MdPos {
    block: usize,
    line: usize,
    col: usize,
    /// 点の下にある文字の桁（col は点に近い文字の境目）
    char_col: usize,
}

/// 1 フレームの描画の間だけ持つ、文字の選択・検索の状態。
pub(super) struct TextPainter<'a> {
    pub(super) clicked_url: Option<String>,
    /// 描いているブロック
    pub(super) block: usize,
    /// 描いているブロックの中の行（表のセルの番号）
    pub(super) line: usize,
    /// 選択・検索の対象か（画像だけの段落は対象外）
    pub(super) selectable: bool,
    /// 表のセルか（セルの中の改行も 1 文字と数える）
    pub(super) cell: bool,
    text: Option<&'a MdText>,
    selection: Option<(TextPos, TextPos)>,
    pattern: Option<&'a SearchPattern>,
    /// 位置を調べる画面上の点と、最も近い文字
    points: [Option<Pos2>; 2],
    nearest: [Option<(f32, MdPos)>; 2],
    /// 見えるように送る位置と、描いた矩形
    reveal: Option<TextPos>,
    pub(super) revealed: Option<(usize, Rect)>,
    /// 送る位置のブロックを描いたか
    pub(super) reveal_drawn: bool,
}

impl<'a> TextPainter<'a> {
    pub(super) fn new(
        text: Option<&'a MdText>,
        pattern: Option<&'a SearchPattern>,
        points: [Option<Pos2>; 2],
        reveal: Option<TextPos>,
    ) -> Self {
        Self {
            clicked_url: None,
            block: 0,
            line: 0,
            selectable: true,
            cell: false,
            text,
            selection: text.and_then(|text| text.buffer.selection_range()),
            // 複数行の一致は選択だけで示す
            pattern: pattern.filter(|pattern| !pattern.is_multiline()),
            points,
            nearest: [None; 2],
            reveal,
            revealed: None,
            reveal_drawn: false,
        }
    }

    /// 見えない行でも、これから描く表の n 個のセルに送り先があるか。
    pub(super) fn wants_cells(&self, n: usize) -> bool {
        self.revealed.is_none()
            && self
                .reveal
                .zip(self.text_line())
                .is_some_and(|((line, _), first)| (first..first + n).contains(&line))
    }

    /// 検索の一致を、強調した色で上に描き直す。見えている行だけ照合し、文字の配置は変えない。
    fn paint_hits(&self, ui: &egui::Ui, galley: &Galley, origin: Pos2) {
        let Some(pattern) = self.pattern else {
            return;
        };
        let clip = ui.clip_rect();
        let mut lines = galley.job.text.split('\n').enumerate();
        // 照合した行と、一致の範囲（桁）
        let mut current = usize::MAX;
        let mut hits = Vec::new();
        for_rows(galley, 0, self.cell, |line, start, row| {
            if origin.y + row.min_y() > clip.max.y {
                return false;
            }
            if origin.y + row.max_y() < clip.min.y {
                return true;
            }
            if self.cell {
                if current == usize::MAX {
                    current = 0;
                    hits = hit_columns(pattern, &galley.job.text.replace('\n', " "));
                }
            } else if current != line {
                current = line;
                hits = lines
                    .find(|(i, _)| *i == line)
                    .map_or_else(Vec::new, |(_, text)| hit_columns(pattern, text));
            }
            let end = start + row.glyphs.len();
            let from = hits.partition_point(|hit| hit.end <= start);
            for hit in hits[from..].iter().take_while(|hit| hit.start < end) {
                let glyphs = &row.glyphs[hit.start.max(start) - start..hit.end.min(end) - start];
                // 太字・コードなど、書式の変わり目で分ける
                for piece in glyphs.chunk_by(|a, b| a.section_index == b.section_index) {
                    let (first, last) = (&piece[0], &piece[piece.len() - 1]);
                    if origin.x + first.pos.x > clip.max.x || origin.x + last.max_x() < clip.min.x {
                        continue;
                    }
                    let format = TextFormat {
                        color: SEARCH_HIT_FG,
                        background: SEARCH_HIT_BG,
                        ..galley.job.sections[first.section_index as usize]
                            .format
                            .clone()
                    };
                    let text = piece.iter().map(|glyph| glyph.chr).collect();
                    let marked =
                        ui.fonts(|f| f.layout_job(LayoutJob::single_section(text, format)));
                    let Some(top) = marked.rows.first().and_then(|row| row.glyphs.first()) else {
                        continue;
                    };
                    let pos = origin + (first.pos - top.pos);
                    ui.painter().galley(pos, marked, SEARCH_HIT_FG);
                }
            }
            true
        });
    }

    /// 文字を描き、選択範囲を重ねる。origin は galley の原点、area はマウスで指せる範囲。
    pub(super) fn paint(
        &mut self,
        ui: &egui::Ui,
        galley: Arc<Galley>,
        origin: Pos2,
        area: Rect,
        color: Color32,
    ) {
        if self.selectable {
            self.find_points(ui, &galley, origin, area);
            self.find_reveal(&galley, origin);
        }
        if ui.is_rect_visible(area) {
            let selected = self.selected_rects(ui, &galley, origin);
            ui.painter().galley(origin, Arc::clone(&galley), color);
            if self.selectable {
                self.paint_hits(ui, &galley, origin);
            }
            // 文字やインラインコードの背景に隠れないよう、上に薄く重ねる
            for rect in selected {
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    SELECTION_BG.gamma_multiply(0.45),
                );
            }
        }
    }

    fn find_points(&mut self, ui: &egui::Ui, galley: &Galley, origin: Pos2, area: Rect) {
        let area = area.intersect(ui.clip_rect());
        if !area.is_positive() {
            return;
        }
        for (point, nearest) in self.points.iter().zip(&mut self.nearest) {
            let Some(point) = *point else {
                continue;
            };
            // 同じ高さの文字を優先する
            let gap = area.clamp(point) - point;
            let distance = gap.y.abs() * 1000.0 + gap.x.abs();
            if nearest.is_some_and(|(best, _)| best <= distance) {
                continue;
            }
            let cursor = galley.cursor_from_pos(point - origin).rcursor;
            let (mut line, mut col, mut char_col, mut row_idx) = (self.line, 0, 0, 0);
            for_rows(galley, self.line, self.cell, |row_line, start, row| {
                (line, col) = (row_line, start + cursor.column);
                let left = point.x < origin.x + row.x_offset(cursor.column);
                char_col = col - usize::from(left && cursor.column > 0);
                row_idx += 1;
                row_idx <= cursor.row
            });
            let block = self.block;
            let pos = MdPos {
                block,
                line,
                col,
                char_col,
            };
            *nearest = Some((distance, pos));
        }
    }

    /// 描いている文字の先頭の行（写した TextBuffer での行）。
    fn text_line(&self) -> Option<usize> {
        self.text
            .map(|text| text.first_line(self.block) + self.line)
    }

    fn find_reveal(&mut self, galley: &Galley, origin: Pos2) {
        let (Some((target, col)), Some(first)) = (self.reveal, self.text_line()) else {
            return;
        };
        let block = self.block;
        if target < first || self.text.is_none_or(|text| text.block_of(target) != block) {
            return;
        }
        self.reveal_drawn = true;
        for_rows(galley, first, self.cell, |line, start, row| {
            let end = start + row.char_count_excluding_newline();
            if line != target || col < start || (col >= end && !row.ends_with_newline && col > end)
            {
                return line <= target;
            }
            let x = origin.x + row.x_offset(col - start);
            let rect = Rect::from_min_max(
                Pos2::new(x, origin.y + row.min_y()),
                Pos2::new(x + 1.0, origin.y + row.max_y()),
            );
            self.revealed = Some((block, rect));
            // 折り返しの境目なら次の行の先頭を選ぶ
            col == end
        });
    }

    fn selected_rects(&self, ui: &egui::Ui, galley: &Galley, origin: Pos2) -> Vec<Rect> {
        let mut rects = Vec::new();
        let (Some((from, to)), Some(first)) = (self.selection, self.text_line()) else {
            return rects;
        };
        if !self.selectable || to.0 < first {
            return rects;
        }
        let clip = ui.clip_rect();
        for_rows(galley, first, self.cell, |line, start, row| {
            let (top, bottom) = (origin.y + row.min_y(), origin.y + row.max_y());
            if line > to.0 || top > clip.max.y {
                return false;
            }
            let end = start + row.char_count_excluding_newline();
            if line < from.0 || bottom < clip.min.y {
                return true;
            }
            let a = if line == from.0 {
                from.1.max(start)
            } else {
                start
            };
            let b = if line == to.0 { to.1.min(end) } else { end };
            // 行末の改行まで選んでいれば、少しだけ右へ出す
            let newline = line < to.0 && row.ends_with_newline;
            if a < b || (newline && a <= end) {
                let right = row.x_offset(b - start) + if newline { 4.0 } else { 0.0 };
                rects.push(Rect::from_min_max(
                    Pos2::new(origin.x + row.x_offset(a - start), top),
                    Pos2::new(origin.x + right, bottom),
                ));
            }
            true
        });
        rects
    }

    /// 調べた点に最も近い文字（ブロックの中の位置）。
    pub(super) fn found(&self) -> [Option<FoundPos>; 2] {
        self.nearest.map(|n| n.map(|(_, pos)| FoundPos(pos)))
    }
}

/// マウスの位置にある文字
#[derive(Clone, Copy)]
pub(super) struct FoundPos(MdPos);

impl FoundPos {
    pub(super) fn text_pos(self, text: &MdText) -> TextPos {
        text.pos(self.0)
    }

    /// 点の下にある文字の位置（単語の選択に使う）。
    pub(super) fn char_pos(self, text: &MdText) -> TextPos {
        (text.pos(self.0).0, self.0.char_col)
    }
}

/// line で一致する範囲（桁）。空の一致は塗る幅が無いので除く。
fn hit_columns(pattern: &SearchPattern, line: &str) -> Vec<Range<usize>> {
    // 文字数は直前の位置からの差分で数える
    let (mut byte, mut chars) = (0, 0);
    let mut column = |to: usize| {
        chars += line[byte..to].chars().count();
        byte = to;
        chars
    };
    pattern
        .matches(line)
        .filter(|hit| !hit.is_empty())
        .map(|hit| column(hit.start())..column(hit.end()))
        .collect()
}

/// galley の表示行を、写した行の番号と行の中の先頭の桁を付けて順に渡す。false を返したらやめる。
fn for_rows(
    galley: &Galley,
    first: usize,
    cell: bool,
    mut f: impl FnMut(usize, usize, &Row) -> bool,
) {
    let (mut line, mut col) = (first, 0);
    for row in &galley.rows {
        if !f(line, col, row) {
            break;
        }
        if row.ends_with_newline && !cell {
            line += 1;
            col = 0;
        } else {
            col += row.char_count_including_newline();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse_markdown;
    use super::*;
    use vz_core::search::SearchOptions;

    fn blocks(text: &str) -> Vec<MdBlock> {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        parse_markdown(&lines)
    }

    #[test]
    fn copy_uses_displayed_text_with_separators() {
        let blocks = blocks(
            "# 見出し **太字**\n\n- 項目 [a](https://x)\n- 項目 b\n\n---\n\n| 列1 | 列2 |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn a() {\n}\n```\n\n![図](a.png)\n",
        );
        let mut text = MdText::new(&blocks);
        assert_eq!(text.selected_text(&blocks, "\n"), None);
        text.buffer_mut().select_all();
        assert_eq!(
            text.selected_text(&blocks, "\r\n").unwrap(),
            "見出し 太字\r\n\r\n項目 a\r\n項目 b\r\n\r\n列1\t列2\r\n1\t2\r\n\r\nfn a() {\r\n}"
        );
        text.buffer_mut().select_range((0, 1), (1, 2));
        assert_eq!(
            text.selected_text(&blocks, "\n").unwrap(),
            "出し 太字\n\n項目"
        );
    }

    /// 一致は書式の変わり目で分けて元の文字と同じ位置に描き、表のセルの改行も数える
    #[test]
    fn hits_are_painted_over_the_original_glyphs() {
        let blocks = blocks("ab **bc** `bcd`\n\n|a|b|\n|-|-|\n|x<br>bc|bc|\n");
        let paint = |query: &str| -> Vec<(String, Pos2)> {
            let pattern = SearchPattern::new(query, &SearchOptions::default()).unwrap();
            let ctx = egui::Context::default();
            let full = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let cache = &mut super::super::MdViewCache::default();
                    super::super::render_markdown_view(
                        ui,
                        0,
                        &blocks,
                        16.0,
                        None,
                        Some(&pattern),
                        cache,
                    );
                });
            });
            full.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.job.sections[0].format.background == SEARCH_HIT_BG =>
                    {
                        Some((t.galley.text().to_string(), t.pos))
                    }
                    _ => None,
                })
                .collect()
        };
        let texts =
            |query: &str| -> Vec<String> { paint(query).into_iter().map(|p| p.0).collect() };
        assert_eq!(texts("bc"), ["bc", "bc", "bc", "bc"]);
        assert_eq!(texts("b bc"), ["b ", "bc"]);
        assert_eq!(texts("無い"), Vec::<String>::new());
        let hits = paint("b bc");
        assert!(hits[0].1.x < hits[1].1.x, "{hits:?}");
        assert!((hits[0].1.y - hits[1].1.y).abs() < 1.0, "{hits:?}");
    }
}
