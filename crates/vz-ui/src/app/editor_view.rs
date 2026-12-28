//! テキスト編集画面の描画。

use super::*;

use egui::{text::LayoutJob, TextFormat};
use std::ops::Range;
use std::time::Duration;
use vz_core::highlight::HighlightSpan;

fn editor_text_job(
    line: &str,
    span: Range<usize>,
    hits: &[(usize, usize)],
    selection: Range<usize>,
    font_id: &FontId,
    (syntax, segment_byte): (&[HighlightSpan], usize),
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = TextFormat::simple(font_id.clone(), TEXT_WHITE);
    let matched = TextFormat::simple(font_id.clone(), SEARCH_HIT_FG);
    let append_text = |job: &mut LayoutJob, range: Range<usize>| {
        let start = segment_byte + range.start;
        let end = segment_byte + range.end;
        let first = syntax.partition_point(|token| token.bytes.end <= start);
        let mut next = range.start;
        for token in syntax[first..]
            .iter()
            .take_while(|token| token.bytes.start < end)
        {
            let from = token.bytes.start.max(start) - segment_byte;
            let to = token.bytes.end.min(end) - segment_byte;
            if next < from {
                job.append(
                    &expand_tabs_for_display(&line[next..from]),
                    0.0,
                    normal.clone(),
                );
            }
            job.append(
                &expand_tabs_for_display(&line[from..to]),
                0.0,
                TextFormat::simple(font_id.clone(), syntax_color(token.kind)),
            );
            next = to;
        }
        if next < range.end {
            job.append(
                &expand_tabs_for_display(&line[next..range.end]),
                0.0,
                normal.clone(),
            );
        }
    };
    let mut next = span.start;

    for &(from, to) in hits {
        let from = from.max(span.start);
        let to = to.min(span.end);
        for mut hit in [from..to.min(selection.start), from.max(selection.end)..to] {
            hit.start = hit.start.max(next);
            if hit.is_empty() {
                continue;
            }
            if next < hit.start {
                append_text(&mut job, next..hit.start);
            }
            job.append(
                &expand_tabs_for_display(&line[hit.start..hit.end]),
                0.0,
                matched.clone(),
            );
            next = hit.end;
        }
    }
    if next < span.end {
        append_text(&mut job, next..span.end);
    }
    job
}

impl VzEditorApp {
    pub(super) fn render_editor_canvas(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                let avail_rect = ui.available_rect_before_wrap();
                let split = self
                    .cur_slot()
                    .split
                    .as_ref()
                    .filter(|_| !self.cur_buf().is_huge())
                    .map(|s| (s.ratio, s.active_top));
                let Some((ratio, active_top)) = split else {
                    self.paint_editor_pane(ui, ctx, avail_rect, "pane_top", true);
                    return;
                };
                let min_h = self.line_height * 2.0 + 12.0;
                let sep_h = split::ruler_height(self.font_size);
                let (top, sep, bottom) = split::split_rects(avail_rect, ratio, sep_h, min_h);

                // 分割境界: ドラッグで上下のペインの高さを変える
                let sep_resp = ui.interact(sep, ui.id().with("split_sep"), Sense::drag());
                if sep_resp.hovered() || sep_resp.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if sep_resp.dragged() {
                    if let Some(pos) = sep_resp.interact_pointer_pos() {
                        let usable = (avail_rect.height() - sep_h).max(1.0);
                        let ratio =
                            ((pos.y - avail_rect.min.y - sep_h * 0.5) / usable).clamp(0.0, 1.0);
                        if let Some(s) = self.cur_slot_mut().split.as_mut() {
                            s.ratio = ratio;
                        }
                    }
                }
                // 操作していないペイン: 状態を入れ替えて描き、戻す。
                // ページ移動の行数とカーソルへのスクロールは操作中のペインのものを残す
                let (active_rect, other_rect) = if active_top {
                    (top, bottom)
                } else {
                    (bottom, top)
                };
                let (active_id, other_id) = if active_top {
                    ("pane_top", "pane_bottom")
                } else {
                    ("pane_bottom", "pane_top")
                };
                let need_scroll = std::mem::take(&mut self.need_scroll_to_cursor);
                let visible_lines = self.last_visible_lines;
                self.cur_slot_mut().swap_split_pane();
                let pressed = self
                    .paint_editor_pane(ui, ctx, other_rect, other_id, false)
                    .pressed;
                self.cur_slot_mut().swap_split_pane();
                self.last_visible_lines = visible_lines;
                self.need_scroll_to_cursor = need_scroll;

                // 境界はルーラー（操作中のペインの桁に合わせ、カーソル桁に印を付ける）
                let layout = self.paint_editor_pane(ui, ctx, active_rect, active_id, true);
                split::paint_ruler(ui, sep, &layout);
                if pressed {
                    self.switch_split_pane();
                }
            });
    }

    /// エディターの 1 ペインを `avail_rect` に描き、マウス操作を処理する。
    /// `active` でないペインはキャレットと IME 位置を出さない。桁の位置とボタンが押されたかを返す。
    fn paint_editor_pane(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        avail_rect: Rect,
        id_salt: &str,
        active: bool,
    ) -> split::PaneLayout {
        let response = ui.interact(avail_rect, ui.id().with(id_salt), Sense::click_and_drag());

        let font_id = FontId::monospace(self.font_size);
        let gutter_font_size = (self.font_size * 0.875).max(9.0);
        let marker_font_size = (self.font_size * 0.875).max(9.0);

        let scrollbar_w = 12.0;
        let total_lines = self.cur_buf().line_count();
        let huge = self.cur_buf().is_huge();
        let digits_for = self
            .cur_buf()
            .huge()
            .map_or(total_lines, |h| h.estimated_line_count());
        let line_digits = digits_for.max(999).to_string().len();

        // 巨大ファイルは行全体を読まず、画面に入る範囲（窓）だけを読む。
        // 窓は横スクロール位置 hcol 文字目から window_cols 文字（全角を考えて 2 倍）
        // 半角1文字の実際の幅（折り返し幅の計算にも使う）
        let cell_w = cell_width(ui, &font_id);
        let window_cols = ((avail_rect.width() / cell_w) as usize + 8) * 2;
        // 巨大ファイルの横スクロールは文字単位（各行を hcol 文字目から表示する）。
        // ピクセル単位にすると、全角を含む行で文字位置と表示位置がずれるため
        let mut hcol = if huge {
            self.cur_slot().huge.horizontal_col
        } else {
            0
        };
        let (cursor_line, cursor_col) = self.cur_buf().cursor_pos();
        // 巨大ファイルの折り返し表示（表示中の行だけを折り返す。横スクロールしない）
        let huge_wrap = huge && self.word_wrap;
        if huge && !huge_wrap && self.need_scroll_to_cursor {
            let view_cols = ((avail_rect.width() - 120.0).max(cell_w * 8.0) / cell_w) as usize;
            if cursor_col < hcol {
                // 行頭から半画面に入るなら行頭から表示する
                hcol = cursor_col.saturating_sub(view_cols / 2);
            } else {
                let span = cursor_col - hcol;
                let w = if span > window_cols {
                    f32::INFINITY
                } else {
                    let seg = expand_tabs_for_display(&self.cur_buf().line_segment(
                        cursor_line,
                        hcol,
                        span,
                    ));
                    ui.fonts(|f| f.layout_no_wrap(seg, font_id.clone(), TEXT_WHITE).size().x)
                };
                if w + cell_w * 4.0 > view_cols as f32 * cell_w {
                    // 全角が続いても入るよう、表示幅の 1/3 の文字数だけ手前から表示する
                    hcol = cursor_col.saturating_sub(view_cols / 3);
                }
            }
        }

        // Measure cursor X, preedit width, gutter width, and cursor cell width from actual font metrics
        // カーソル行の窓の先頭（通常は 0）。巨大ファイルでカーソルが窓の外なら画面外に置く
        let cursor_offscreen = huge && !(hcol..=hcol + window_cols).contains(&cursor_col);
        let cursor_base = if cursor_offscreen { cursor_col } else { hcol };
        let cursor_line_str = if huge {
            self.cur_buf()
                .line_segment(cursor_line, cursor_base, window_cols)
                .into_owned()
        } else {
            self.cur_buf().current_line_str().into_owned()
        };
        let cursor_byte = char_to_byte_idx(&cursor_line_str, cursor_col - cursor_base);
        let preedit_disp = expand_tabs_for_display(&self.ime_preedit);
        let char_under_cursor = cursor_line_str[cursor_byte..].chars().next();
        let cursor_sample = match char_under_cursor {
            Some('\t') => "    ".to_string(),
            Some(c) => c.to_string(),
            None => "M".to_string(),
        };

        let (preedit_px_w, gutter_text_w, cursor_w, half_cell_w) = ui.fonts(|f| {
            let pw = if preedit_disp.is_empty() {
                0.0
            } else {
                f.layout_no_wrap(preedit_disp.clone(), font_id.clone(), PREEDIT_FG)
                    .size()
                    .x
            };
            let gw = f
                .layout_no_wrap(
                    "9".repeat(line_digits),
                    FontId::monospace(gutter_font_size),
                    TEXT_DIM_CYAN,
                )
                .size()
                .x;
            let half_cell_w = f
                .layout_no_wrap("M".to_string(), font_id.clone(), TEXT_WHITE)
                .size()
                .x
                .max(self.font_size * 0.55);
            let char_w = f
                .layout_no_wrap(cursor_sample.clone(), font_id.clone(), TEXT_WHITE)
                .size()
                .x;
            (pw, gw, char_w.max(half_cell_w), half_cell_w)
        });
        // 折り返し桁数は行末キャレット（半角1文字）の分だけ空ける。
        // カーソル下の文字幅（全角・タブ）で変えると、カーソル位置で画面全体の折り返しが変わる
        let wrap_reserve_w = half_cell_w;

        let gutter_pad = (self.font_size * 1.1).clamp(14.0, 28.0);
        // 行番号を隠しても、行マークの印を出す細い欄は残す
        let show_line_numbers = self.line_numbers_visible();
        let gutter_w = if show_line_numbers {
            (gutter_text_w + gutter_pad).max(48.0)
        } else {
            8.0
        };
        let top_pad = 6.0;
        let left_pad = (self.font_size * 0.625).clamp(8.0, 18.0);

        let editor_rect = Rect::from_min_max(
            Pos2::new(avail_rect.min.x + gutter_w, avail_rect.min.y),
            Pos2::new(
                (avail_rect.max.x - scrollbar_w).max(avail_rect.min.x + gutter_w + 20.0),
                avail_rect.max.y,
            ),
        );
        let viewport_h = (editor_rect.height() - top_pad * 2.0).max(self.line_height);
        let viewport_w = (editor_rect.width() - left_pad * 2.0).max(40.0);
        self.last_visible_lines = (viewport_h / self.line_height).floor().max(1.0) as usize;

        // 折り返し幅（セル数）
        let cols = ((viewport_w - wrap_reserve_w) / cell_w).floor().max(8.0) as usize;
        if self.word_wrap {
            self.wrap_cols = cols;
        }
        // 折り返し表示: 表示幅（セル数）で論理行を表示行に分ける。描画中は行割りをスロットから借りる
        // 巨大ファイルは折り返さない
        let wrap: Option<WrapLayout> = if self.word_wrap && !huge {
            self.ensure_wrap_layout(cols);
            self.cur_slot_mut().wrap.take()
        } else {
            None
        };
        // 巨大ファイルの折り返し: 先頭位置 (論理行, 表示行) から画面に入る分だけ折り返す。
        // 表示行の番号はこの画面の中の番号（0 = 先頭）で、縦のピクセル位置は使わない
        let visible_rows = self.last_visible_lines + 1;
        let huge_rows: Vec<wrap::HugeRow> = if huge_wrap {
            let wheel = if response.hovered() {
                ctx.input(|i| i.smooth_scroll_delta.y)
            } else {
                0.0
            };
            let need = self.need_scroll_to_cursor;
            let center = self.center_cursor_line;
            let line_height = self.line_height;
            let idx = self.active_buf;
            let BufferSlot {
                buffer,
                huge:
                    huge::HugeBufferState {
                        wrap_cache: cache,
                        wrap_top: huge_wrap_top,
                        wrap_wheel: huge_wrap_wheel,
                        ..
                    },
                ..
            } = &mut self.buffers[idx];
            let mut top = *huge_wrap_top;
            if top.0 >= total_lines {
                top = (total_lines.saturating_sub(1), 0);
            }
            // ホイール: 1 表示行の高さごとに先頭位置を動かす
            *huge_wrap_wheel -= wheel;
            let steps = (*huge_wrap_wheel / line_height).trunc();
            *huge_wrap_wheel -= steps * line_height;
            if steps > 0.0 {
                top = cache.forward(buffer, cols, top, steps as usize);
            } else if steps < 0.0 {
                top = cache.back(buffer, cols, top, (-steps) as usize);
            }
            if need {
                let (cseg, _) = cache.seg_of_col(buffer, cols, cursor_line, cursor_col);
                let cur = (cursor_line, cseg);
                if center {
                    top = cache.back(buffer, cols, cur, visible_rows.saturating_sub(1) / 2);
                } else if cur < top {
                    top = cur;
                } else {
                    let rows = cache.rows_from(buffer, cols, top, visible_rows.saturating_sub(1));
                    if !rows.iter().any(|r| (r.line, r.seg) == cur) {
                        top = cache.back(buffer, cols, cur, visible_rows.saturating_sub(2));
                    }
                }
            }
            *huge_wrap_top = top;
            cache.rows_from(buffer, cols, top, visible_rows)
        } else {
            Vec::new()
        };
        // カーソルのある表示行（巨大ファイルの折り返し。画面外なら None）
        let huge_cursor_row = huge_rows.iter().position(|r| {
            r.line == cursor_line
                && r.start <= cursor_col
                && (cursor_col < r.end || (r.last && cursor_col <= r.end))
        });
        // 巨大ファイルの折り返しでは、カーソル行の窓を、カーソルのある表示行の範囲にする
        let (cursor_offscreen, cursor_line_str, cursor_byte) = if huge_wrap {
            match huge_cursor_row.map(|i| huge_rows[i]) {
                Some(r) => {
                    let text = self
                        .cur_buf()
                        .line_segment(cursor_line, r.start, r.end - r.start + 1)
                        .into_owned();
                    let byte = char_to_byte_idx(&text, cursor_col - r.start);
                    (false, text, byte)
                }
                None => (true, String::new(), 0),
            }
        } else {
            (cursor_offscreen, cursor_line_str, cursor_byte)
        };
        let total_rows = if huge_wrap {
            huge_rows.len()
        } else {
            wrap.as_ref().map_or(total_lines, |w| w.total_rows())
        };
        // 表示行 → (論理行, 行内の表示行番号)
        let row_to_line = |row: usize| -> (usize, usize) {
            if huge_wrap {
                return huge_rows
                    .get(row)
                    .or(huge_rows.last())
                    .map_or((0, 0), |r| (r.line, r.seg));
            }
            match &wrap {
                Some(w) => w.line_of_row(row),
                None => (row.min(total_lines.saturating_sub(1)), 0),
            }
        };
        // 巨大ファイルの折り返しは、表示行の範囲だけを読むので (0, 文字数)
        let seg_range = |line_idx: usize, seg: usize, len: usize| -> (usize, usize) {
            match &wrap {
                Some(w) => w.seg_range(line_idx, seg, len),
                None => (0, len),
            }
        };
        let is_last_seg = |line_idx: usize, seg: usize| {
            if huge_wrap {
                return huge_rows
                    .iter()
                    .find(|r| r.line == line_idx && r.seg == seg)
                    .is_none_or(|r| r.last);
            }
            wrap.as_ref().is_none_or(|w| w.is_last_seg(line_idx, seg))
        };
        // この画面を描くときの横スクロール位置（ホイールで変えた分は次の画面から）
        let view_hcol = hcol;
        // 表示行の窓の先頭の文字位置（通常 0、巨大ファイルは横スクロール位置か表示行の先頭）
        let row_base = |row: usize| -> usize {
            if huge_wrap {
                huge_rows.get(row).map_or(0, |r| r.start)
            } else if huge {
                view_hcol
            } else {
                0
            }
        };
        // 表示行の文字列（巨大ファイルは窓だけ）
        // 返す文字列は `this` から借りる（通常ファイルは行を複製しない）。クロージャーの戻り値の
        // 寿命を引数に結び付けるため、型を指定する関数を通す
        fn row_text_fn<F>(f: F) -> F
        where
            F: for<'a> Fn(&'a VzEditorApp, usize, usize) -> Cow<'a, str>,
        {
            f
        }
        let row_text = row_text_fn(|this: &Self, row: usize, line: usize| {
            if huge_wrap {
                let (s, e) = huge_rows.get(row).map_or((0, 0), |r| (r.start, r.end));
                Cow::Owned(this.cur_buf().line_segment(line, s, e - s).into_owned())
            } else if huge {
                Cow::Owned(
                    this.cur_buf()
                        .line_segment(line, view_hcol, window_cols)
                        .into_owned(),
                )
            } else {
                this.cur_buf().line(line)
            }
        });
        let cursor_seg = if huge_wrap {
            huge_cursor_row.map_or(0, |i| huge_rows[i].seg)
        } else {
            wrap.as_ref()
                .map_or(0, |w| w.seg_of(cursor_line, cursor_col))
        };
        let cursor_row = if huge_wrap {
            huge_cursor_row.unwrap_or(usize::MAX / 2)
        } else {
            wrap.as_ref()
                .map_or(cursor_line, |w| w.row_of(cursor_line, cursor_col))
        };
        let (cursor_seg_start, _) =
            seg_range(cursor_line, cursor_seg, cursor_line_str.chars().count());
        let cursor_seg_byte = char_to_byte_idx(&cursor_line_str, cursor_seg_start);
        let before_cursor_disp =
            expand_tabs_for_display(&cursor_line_str[cursor_seg_byte..cursor_byte]);
        let cursor_px_x = if cursor_offscreen {
            -10_000.0
        } else {
            ui.fonts(|f| {
                f.layout_no_wrap(before_cursor_disp, font_id.clone(), TEXT_WHITE)
                    .size()
                    .x
            })
        };

        // 縦の位置は f64 で扱う（1 億行 × 行の高さは f32 では精度が足りない）
        let line_h = f64::from(self.line_height);
        let mut scroll_y = if huge_wrap {
            0.0
        } else {
            self.cur_slot().scroll_y
        };
        let mut scroll_x = if wrap.is_some() || huge {
            0.0
        } else {
            self.cur_slot().scroll_x
        };

        if response.hovered() {
            // Ctrl+マウスホイール: フォントサイズ（1ノッチ 1段階）
            let wheel_steps: Vec<f32> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        Event::MouseWheel {
                            delta, modifiers, ..
                        } if modifiers.ctrl || modifiers.command => Some(delta.y),
                        _ => None,
                    })
                    .collect()
            });
            for dy in wheel_steps {
                if dy > 0.0 {
                    self.zoom_in_font();
                } else if dy < 0.0 {
                    self.zoom_out_font();
                }
            }

            // Mouse wheel scrolling
            let scroll_delta = ctx.input(|i| i.smooth_scroll_delta);
            if scroll_delta.y.abs() > 0.0 {
                scroll_y -= f64::from(scroll_delta.y);
            }
            if scroll_delta.x.abs() > 0.0 && wrap.is_none() {
                if huge {
                    hcol = (hcol as f32 - scroll_delta.x / cell_w).max(0.0) as usize;
                } else {
                    scroll_x -= scroll_delta.x;
                }
            }
        }

        // Auto-scroll to keep cursor inside viewport
        let cursor_px_y = cursor_row as f64 * line_h;
        if self.need_scroll_to_cursor {
            if self.center_cursor_line {
                scroll_y = cursor_px_y + (line_h - f64::from(viewport_h)) / 2.0;
            } else if cursor_px_y < scroll_y {
                scroll_y = cursor_px_y;
            } else if cursor_px_y + line_h > scroll_y + f64::from(viewport_h) {
                scroll_y = cursor_px_y + line_h - f64::from(viewport_h);
            }

            let caret_end_x = cursor_px_x + preedit_px_w + cursor_w + 8.0;
            if wrap.is_some() || huge {
                // 折り返し表示では横スクロールしない（巨大ファイルは hcol で済ませた）
            } else if cursor_px_x < scroll_x {
                scroll_x = (cursor_px_x - cursor_w * 2.0).max(0.0);
            } else if caret_end_x > scroll_x + viewport_w {
                scroll_x = (caret_end_x - viewport_w).max(0.0);
            }
            self.need_scroll_to_cursor = false;
            self.center_cursor_line = false;
        }

        let total_content_h = (total_rows as f64 + 2.0) * line_h;
        let max_scroll_y = (total_content_h - f64::from(viewport_h)).max(0.0);
        scroll_y = if huge_wrap {
            0.0
        } else {
            scroll_y.clamp(0.0, max_scroll_y)
        };
        scroll_x = if wrap.is_some() || huge {
            0.0
        } else {
            scroll_x.max(0.0)
        };

        // マウス: クリックでカーソル移動。サクラ互換ではドラッグ・Shift+クリックで範囲選択、
        // ダブルクリックで単語、トリプルクリックで行を選択する。
        // ヘルプ表示中のクリックはヘルプを閉じるだけにする
        let can_click = self.open_menu.is_none()
            && !self.show_about
            && !self.show_help
            && self.filer_modal.is_none()
            && !self.search.is_open()
            && self.inline_prompt.is_none();
        if can_click {
            let shift_held = ctx.input(|i| i.modifiers.shift);
            // 画面上の位置 → (行, 文字位置)
            let hit = |this: &Self, pos: Pos2| -> TextPos {
                let rel_y = f64::from(pos.y - editor_rect.min.y - top_pad) + scroll_y;
                let target_row =
                    ((rel_y / line_h).floor().max(0.0) as usize).min(total_rows.saturating_sub(1));
                let (target_line, seg) = row_to_line(target_row);
                let base = row_base(target_row);
                let click_x = (pos.x - editor_rect.min.x - left_pad + scroll_x).max(0.0);
                let line_str = row_text(this, target_row, target_line);
                let line_len = line_str.chars().count();
                let (seg_start, seg_end) = seg_range(target_line, seg, line_len);
                let seg_limit =
                    wrap::seg_cursor_limit(seg_start, seg_end, is_last_seg(target_line, seg));
                let target_col = seg_start
                    + ui.fonts(|f| {
                        let mut best_col = 0usize;
                        let mut best_dist = click_x;
                        // 先頭から 1 文字ずつ伸ばした幅を、まとめてレイアウトした字形の位置から求める。
                        // 読む文字数は必要な分だけ倍々に増やす（クリック位置より先は見ない）
                        let mut chars =
                            line_str.chars().skip(seg_start).take(seg_limit - seg_start);
                        let mut text = String::new();
                        let mut glyph_ends: Vec<usize> = Vec::new();
                        let mut galley = None;
                        let mut idx = 0;
                        loop {
                            if idx == glyph_ends.len() {
                                let more = glyph_ends.len().max(256);
                                for c in chars.by_ref().take(more) {
                                    let before = glyph_ends.last().copied().unwrap_or(0);
                                    if c == '\t' {
                                        text.push_str("    ");
                                        glyph_ends.push(before + 4);
                                    } else {
                                        text.push(c);
                                        glyph_ends.push(before + 1);
                                    }
                                }
                                if idx == glyph_ends.len() {
                                    break;
                                }
                                galley = Some(f.layout_no_wrap(
                                    text.clone(),
                                    font_id.clone(),
                                    TEXT_WHITE,
                                ));
                            }
                            let w = galley
                                .as_ref()
                                .map_or(0.0, |g| prefix_width(g, glyph_ends[idx]));
                            let dist = (w - click_x).abs();
                            if dist < best_dist {
                                best_dist = dist;
                                best_col = idx + 1;
                            }
                            if w > click_x + this.font_size * 2.0 {
                                break;
                            }
                            idx += 1;
                        }
                        best_col
                    });
                (target_line, base + target_col)
            };

            if response.drag_started() {
                let origin = ctx
                    .input(|i| i.pointer.press_origin())
                    .or(response.interact_pointer_pos());
                if let Some(origin) = origin.filter(|p| editor_rect.contains(*p)) {
                    let pos = hit(self, origin);
                    self.select_mode = false;
                    let buf = self.cur_buf_mut();
                    if shift_held {
                        buf.begin_selection_if_none();
                    } else {
                        buf.anchor = Some(pos);
                    }
                    buf.set_cursor(pos.0, pos.1);
                }
            }
            if response.dragged() && self.cur_buf().anchor.is_some() {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let pos = hit(self, pointer);
                    self.cur_buf_mut().set_cursor(pos.0, pos.1);
                    self.need_scroll_to_cursor = true;
                }
            }

            if let Some(pointer) = response
                .interact_pointer_pos()
                .filter(|p| editor_rect.contains(*p))
            {
                // ダブルクリックで単語、トリプルクリックで1行を選択。
                // カーソルは選択の先頭に置き、選択の終端（次の行など）へ動かさない
                if response.triple_clicked() {
                    let pos = hit(self, pointer);
                    self.select_mode = false;
                    let buf = self.cur_buf_mut();
                    let (start, end) = buf.line_range(pos.0);
                    buf.select_range(end, start);
                } else if response.double_clicked() {
                    let pos = hit(self, pointer);
                    self.select_mode = false;
                    let buf = self.cur_buf_mut();
                    let (start, end) = buf.word_range_at(pos);
                    buf.select_range((pos.0, end), (pos.0, start));
                } else if response.clicked() {
                    let pos = hit(self, pointer);
                    self.select_mode = false;
                    let buf = self.cur_buf_mut();
                    if shift_held {
                        buf.begin_selection_if_none();
                    } else {
                        buf.clear_selection();
                    }
                    buf.set_cursor(pos.0, pos.1);
                }
            }
        }

        // Paint background & gutter
        let painter = ui.painter_at(avail_rect);
        window_style::bg_painter(&painter).rect_filled(avail_rect, CornerRadius::ZERO, bg(BG_NAVY));

        let gutter_rect = Rect::from_min_max(
            avail_rect.min,
            Pos2::new(avail_rect.min.x + gutter_w, avail_rect.max.y),
        );
        window_style::bg_painter(&painter).rect_filled(
            gutter_rect,
            CornerRadius::ZERO,
            bg(BG_GUTTER),
        );
        painter.line_segment(
            [
                Pos2::new(gutter_rect.max.x, avail_rect.min.y),
                Pos2::new(gutter_rect.max.x, avail_rect.max.y),
            ],
            Stroke::new(1.0_f32, GUTTER_SEP),
        );

        // Virtualized painting（表示行単位。折り返しなしなら 表示行 = 論理行）
        let first_row = (scroll_y / line_h).floor().max(0.0) as usize;
        let last_row = ((scroll_y + f64::from(viewport_h)) / line_h).ceil() as usize;
        let end_row = (last_row + 1).min(total_rows);

        let colorize = self.syntax_highlight && !huge;
        if colorize && first_row < end_row {
            use vz_core::highlight::HighlightUpdate;

            let visible = row_to_line(first_row).0..row_to_line(end_row - 1).0 + 1;
            let activity = ctx.input(|input| !input.raw.events.is_empty());
            let slot = self.cur_slot_mut();
            // ワーカーが結果を返したら再描画する（待つ間は定期的に描かない）
            slot.syntax.set_waker_once(|| {
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            });
            // 分割時は両ペインから別の表示範囲が渡るため、従来どおり表示行だけを扱う。
            let update = if slot.split.is_none() {
                slot.syntax.advance_frame(&slot.buffer, visible, activity)
            } else if slot.syntax.advance(&slot.buffer, visible) {
                HighlightUpdate::Working
            } else {
                HighlightUpdate::Idle
            };
            match update {
                HighlightUpdate::Working => {
                    // 起こし損ねたときの保険
                    ctx.request_repaint_after(Duration::from_millis(250));
                }
                HighlightUpdate::PrefetchAfter(delay) => ctx.request_repaint_after(delay),
                HighlightUpdate::Idle => {}
            }
        }
        // 対になる括弧は操作中のペインだけに示す
        let brackets = active.then(|| self.cur_slot_mut().bracket_pair()).flatten();
        let editor_painter = ui.painter_at(editor_rect);
        let gutter_painter = ui.painter_at(gutter_rect);
        let cur_line_now = self.cur_buf().cursor_line;
        let cur_col_now = self.cur_buf().cursor_col;
        let search_marks = self
            .cur_slot()
            .search_marks
            .as_ref()
            .filter(|(rev, _)| *rev == self.cur_buf().revision)
            .map(|(_, lines)| lines);
        let syntax = colorize.then(|| &self.cur_slot().syntax);
        let highlight = self.search.highlight();
        let multiline_highlights = self.search.multiline_highlights(self.cur_slot());
        // 折り返しで同じ論理行が続くとき、行の文字数と検索ヒット（行内のバイト位置）を使い回す。
        // 巨大ファイルは表示行ごとに読む窓が違うので使わない
        let mut line_cache: Option<RowLineCache> = None;
        let selection_range = self.cur_buf().selection_range();

        for row_idx in first_row..end_row {
            let (line_idx, seg) = row_to_line(row_idx);
            let y = editor_rect.min.y + top_pad + (row_idx as f64 * line_h - scroll_y) as f32;
            let is_current = line_idx == cur_line_now;
            // 巨大ファイルは窓だけを読む（base はその行の窓の先頭の文字位置）
            let base = row_base(row_idx);
            let full_line = row_text(self, row_idx, line_idx);
            let cached = line_cache
                .as_ref()
                .filter(|(cached_line, ..)| !huge && *cached_line == line_idx);
            let line_len = match cached {
                Some(&(_, len, _)) => len,
                None => full_line.chars().count(),
            };
            let (seg_start, seg_end) = seg_range(line_idx, seg, line_len);
            let last_seg = is_last_seg(line_idx, seg);
            let segment_byte = char_to_byte_idx(&full_line, seg_start);
            let line = &full_line[segment_byte..char_to_byte_idx(&full_line, seg_end)];

            if is_current {
                let line_bg_rect = Rect::from_min_size(
                    Pos2::new(editor_rect.min.x, y),
                    Vec2::new(editor_rect.width(), self.line_height),
                );
                window_style::bg_painter(&editor_painter).rect_filled(
                    line_bg_rect,
                    CornerRadius::ZERO,
                    bg(BG_ACTIVE_LINE),
                );
            }

            // 行番号は論理行の最初の表示行だけ
            if seg == 0 {
                if search_marks.is_some_and(|lines| lines.binary_search(&line_idx).is_ok()) {
                    gutter_painter.circle_filled(
                        Pos2::new(gutter_rect.max.x - 4.0, y + self.line_height * 0.5),
                        2.5,
                        TEXT_CYAN,
                    );
                }
                if show_line_numbers {
                    let num_str = format!("{:>width$}", line_idx + 1, width = line_digits);
                    gutter_painter.text(
                        Pos2::new(gutter_rect.max.x - 8.0, y + self.line_height * 0.5),
                        Align2::RIGHT_CENTER,
                        num_str,
                        FontId::monospace(gutter_font_size),
                        if is_current { TEXT_CYAN } else { TEXT_DIM_CYAN },
                    );
                }
            }

            let text_origin_x = editor_rect.min.x + left_pad - scroll_x;
            let text_y = y + (self.line_height - self.font_size) * 0.42;
            // 表示行を一度だけレイアウトし、字形の位置から幅を求める。
            let line_galley = std::cell::OnceCell::new();
            let x_of_glyphs = |glyphs: usize| -> f32 {
                if glyphs == 0 {
                    return 0.0;
                }
                let galley = line_galley.get_or_init(|| {
                    editor_painter.layout_no_wrap(
                        expand_tabs_for_display(line),
                        font_id.clone(),
                        TEXT_WHITE,
                    )
                });
                prefix_width(galley, glyphs)
            };
            let x_of = |byte: usize| x_of_glyphs(display_glyph_count(&line[..byte]));
            let preedit =
                (is_current && seg == cursor_seg && !self.ime_preedit.is_empty()).then(|| {
                    let byte = char_to_byte_idx(line, cur_col_now.saturating_sub(base + seg_start));
                    let galley = editor_painter.layout_no_wrap(
                        preedit_disp.clone(),
                        font_id.clone(),
                        PREEDIT_FG,
                    );
                    (byte, x_of(byte), galley)
                });
            let paint_background = |from: f32, to: f32, color| {
                let paint = |left: f32, right: f32| {
                    if left < right {
                        editor_painter.rect_filled(
                            Rect::from_min_max(
                                Pos2::new(text_origin_x + left, y + 1.0),
                                Pos2::new(text_origin_x + right, y + self.line_height - 1.0),
                            ),
                            CornerRadius::ZERO,
                            color,
                        );
                    }
                };
                if let Some((_, x, galley)) = &preedit {
                    let width = galley.size().x;
                    paint(from, to.min(*x));
                    paint(from.max(*x) + width, to + width);
                } else {
                    paint(from, to);
                }
            };

            for (_, col) in brackets
                .into_iter()
                .flat_map(|(a, b)| [a, b])
                .filter(|pos| pos.0 == line_idx)
            {
                let Some(col) = col
                    .checked_sub(base)
                    .filter(|col| (seg_start..seg_end).contains(col))
                else {
                    continue;
                };
                let from = char_to_byte_idx(line, col - seg_start);
                let to = char_to_byte_idx(line, col - seg_start + 1);
                paint_background(x_of(from), x_of(to), BRACKET_BG);
            }

            // 検索語のハイライト（表示中の行だけ照合する。巨大ファイルは読んだ窓の中だけ）
            let hits = highlight.map_or_else(Vec::new, |pattern| {
                if pattern.is_multiline() {
                    return multiline_highlights.map_or_else(Vec::new, |cached| {
                        cached.ranges(line_idx, segment_byte, line)
                    });
                }
                if huge {
                    return highlight_ranges(pattern, &full_line, seg_start, seg_end)
                        .into_iter()
                        .map(|(from, to)| {
                            (char_to_byte_idx(line, from), char_to_byte_idx(line, to))
                        })
                        .collect();
                }
                // 論理行のヒットを一度だけ求め、この表示行の範囲に切り詰める
                if !line_cache
                    .as_ref()
                    .is_some_and(|(cached_line, ..)| *cached_line == line_idx)
                {
                    let all = pattern
                        .matches(&full_line)
                        .filter(|hit| !hit.is_empty())
                        .map(|hit| (hit.start(), hit.end()))
                        .collect();
                    line_cache = Some((line_idx, line_len, all));
                }
                let all = line_cache.as_ref().map_or(&[][..], |(.., all)| all);
                clip_hits_to_segment(all, segment_byte, segment_byte + line.len()).collect()
            });
            if !huge && highlight.is_none_or(|p| p.is_multiline()) {
                line_cache = Some((line_idx, line_len, Vec::new()));
            }
            // ヒットは左から順に並ぶ。直前の境界から数え、行頭からの走査を繰り返さない。
            let (mut last_byte, mut glyphs) = (0, 0);
            let mut hit_x = |byte| {
                glyphs += display_glyph_count(&line[last_byte..byte]);
                last_byte = byte;
                x_of_glyphs(glyphs)
            };
            for &(from, to) in &hits {
                paint_background(hit_x(from), hit_x(to), SEARCH_HIT_BG);
            }

            // 範囲選択の背景（この表示行の範囲に切り詰める）
            let mut selection = 0..0;
            // 途中の行の終端は表示行の範囲（seg_end）で切り詰めるので、巨大ファイルは行全体を
            // 数えず usize::MAX で同じ結果になる（窓は行の base 以降に収まる）
            let selected = TextBuffer::line_selection_in(selection_range, line_idx, || {
                if huge {
                    usize::MAX
                } else {
                    line_len
                }
            });
            if let Some((from, to, newline)) = selected {
                let local_byte = |col: usize| {
                    char_to_byte_idx(
                        line,
                        col.saturating_sub(base).clamp(seg_start, seg_end) - seg_start,
                    )
                };
                selection = local_byte(from)..local_byte(to);
                let newline = newline && last_seg;
                let x0 = x_of(selection.start);
                let mut x1 = x_of(selection.end);
                if newline {
                    x1 += self.font_size * 0.5;
                }
                paint_background(x0, x1, SELECTION_BG);
            }

            let tokens = syntax.map_or(&[][..], |cache| cache.spans(line_idx));
            let layout_text = |span: Range<usize>| {
                if hits.is_empty() && tokens.is_empty() {
                    editor_painter.layout_no_wrap(
                        expand_tabs_for_display(&line[span]),
                        font_id.clone(),
                        TEXT_WHITE,
                    )
                } else {
                    editor_painter.layout_job(editor_text_job(
                        line,
                        span,
                        &hits,
                        selection.clone(),
                        &font_id,
                        (tokens, segment_byte),
                    ))
                }
            };

            // 窓で切れた長い行には改行記号を付けない
            let cut = huge && !huge_wrap && line_len >= window_cols;
            // 変換中の文字列より後ろの印は、その幅だけ右へずらす
            let preedit_shift = preedit.as_ref().map(|(byte, _, g)| (*byte, g.size().x));
            let mark_whitespace = self.show_whitespace && line.contains(['\t', '\u{3000}']);
            let has_newline = last_seg && line_idx + 1 < total_lines && !cut;
            let end_x = if let Some((byte_pos, _, g_pre)) = preedit {
                let mut cur_x = text_origin_x;

                if byte_pos > 0 {
                    let g = layout_text(0..byte_pos);
                    let w = g.size().x;
                    editor_painter.galley(Pos2::new(cur_x, text_y), g, TEXT_WHITE);
                    cur_x += w;
                }

                let pw = g_pre.size().x;
                let pre_rect = Rect::from_min_size(
                    Pos2::new(cur_x, y + 1.0),
                    Vec2::new(pw.max(4.0), (self.line_height - 2.0).max(4.0)),
                );
                editor_painter.rect_filled(pre_rect, CornerRadius::same(2), PREEDIT_BG);
                editor_painter.galley(Pos2::new(cur_x, text_y), g_pre, PREEDIT_FG);
                let underline_w = (self.font_size / 10.0).clamp(1.2, 3.0);
                editor_painter.line_segment(
                    [
                        Pos2::new(cur_x, y + self.line_height - 2.0),
                        Pos2::new(cur_x + pw, y + self.line_height - 2.0),
                    ],
                    Stroke::new(underline_w, PREEDIT_UNDERLINE),
                );
                cur_x += pw;

                if byte_pos < line.len() {
                    let g_after = layout_text(byte_pos..line.len());
                    let w = g_after.size().x;
                    editor_painter.galley(Pos2::new(cur_x, text_y), g_after, TEXT_WHITE);
                    cur_x += w;
                }
                cur_x
            } else {
                let galley = layout_text(0..line.len());
                if mark_whitespace {
                    // 印の位置は描いた文字の配置から求める（幅を測るためのレイアウトを増やさない）
                    let _ = line_galley.set(galley.clone());
                }
                let end_x = text_origin_x + galley.size().x;
                // 折り返しなしの長い行は、見えている文字（前後に少し余裕）の頂点だけを描く。
                // 頂点は行全体のレイアウトのものをそのまま使うので、表示は変わらない
                let margin = self.font_size * 4.0;
                let from_x = scroll_x - left_pad - margin;
                let cropped = (wrap.is_none() && !huge && line.len() > LONG_LINE_BYTES)
                    .then(|| {
                        crop_galley(&galley, from_x, from_x + editor_rect.width() + margin * 2.0)
                    })
                    .flatten()
                    .map(Arc::new);
                editor_painter.galley(
                    Pos2::new(text_origin_x, text_y),
                    cropped.unwrap_or(galley),
                    TEXT_WHITE,
                );
                end_x
            };

            if mark_whitespace {
                let mut glyphs = 0;
                for (byte, c) in line.char_indices() {
                    let cells = if c == '\t' { 4 } else { 1 };
                    if matches!(c, '\t' | '\u{3000}') {
                        let shift = preedit_shift
                            .filter(|&(from, _)| byte >= from)
                            .map_or(0.0, |(_, w)| w);
                        let left = text_origin_x + x_of_glyphs(glyphs) + shift;
                        if left > editor_rect.max.x {
                            break;
                        }
                        let right = text_origin_x + x_of_glyphs(glyphs + cells) + shift;
                        if right >= editor_rect.min.x {
                            let center_y = y + self.line_height * 0.5;
                            // 選択の背景は印の色に近いので、明るい色にする
                            let color = if selection.contains(&byte) {
                                TEXT_CYAN
                            } else {
                                TEXT_CR_MARK
                            };
                            if c == '\t' {
                                editor_painter.text(
                                    Pos2::new(left + 1.0, center_y),
                                    Align2::LEFT_CENTER,
                                    "›",
                                    FontId::monospace(marker_font_size),
                                    color,
                                );
                            } else {
                                let side = (right - left) * 0.7;
                                editor_painter.rect_stroke(
                                    Rect::from_center_size(
                                        Pos2::new((left + right) * 0.5, center_y),
                                        Vec2::splat(side),
                                    ),
                                    CornerRadius::ZERO,
                                    Stroke::new(1.0_f32, color),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                    }
                    glyphs += cells;
                }
            }

            if has_newline {
                editor_painter.text(
                    Pos2::new(end_x + 2.0, y + self.line_height * 0.5),
                    Align2::LEFT_CENTER,
                    "↵",
                    FontId::monospace(marker_font_size),
                    TEXT_CR_MARK,
                );
            }
        }

        // [EOF] marker
        let eof_y = editor_rect.min.y + top_pad + (total_rows as f64 * line_h - scroll_y) as f32;
        let eof_in_rows = !huge_wrap
            || huge_rows
                .last()
                .is_some_and(|r| r.last && r.line + 1 >= total_lines);
        if eof_in_rows
            && eof_y >= editor_rect.min.y - self.line_height
            && eof_y <= editor_rect.max.y
        {
            editor_painter.text(
                Pos2::new(
                    editor_rect.min.x + left_pad - scroll_x,
                    eof_y + self.line_height * 0.5,
                ),
                Align2::LEFT_CENTER,
                "[EOF]",
                FontId::monospace(marker_font_size),
                TEXT_EOF,
            );
        }

        // Cursor rendering (dynamically scaled to current font_size & line_height)
        let caret_x = editor_rect.min.x + left_pad + cursor_px_x + preedit_px_w - scroll_x;
        let caret_y = editor_rect.min.y + top_pad + (cursor_px_y - scroll_y) as f32;
        let caret_h = (self.line_height - 2.0).max(4.0);
        let caret_bar_w = (self.font_size / 8.0).clamp(1.5, 4.0);
        let cursor_rect = Rect::from_min_size(
            Pos2::new(caret_x, caret_y + 1.0),
            Vec2::new(cursor_w, caret_h),
        );

        if active && editor_rect.intersects(cursor_rect) && self.inline_prompt.is_none() {
            let t = ctx.input(|i| i.time);
            let blink_on = !self.ime_preedit.is_empty() || ((t * 1.8) as u64).is_multiple_of(2);
            if blink_on && self.overwrite_mode && self.ime_preedit.is_empty() {
                // 上書きモード: 文字の下半分を塗りつぶす
                let half = Rect::from_min_max(
                    Pos2::new(cursor_rect.min.x, cursor_rect.center().y),
                    cursor_rect.max,
                );
                editor_painter.rect_filled(half, CornerRadius::ZERO, CURSOR_FILL);
            } else if blink_on {
                // 挿入モード: 前の文字と今の文字の間に縦棒
                editor_painter.line_segment(
                    [
                        Pos2::new(caret_x, caret_y + 1.0),
                        Pos2::new(caret_x, caret_y + self.line_height - 1.0),
                    ],
                    Stroke::new(caret_bar_w, CURSOR_BAR),
                );
            }
            // 点滅の切り替わり（1/1.8 秒ごと）に合わせて再描画する。最小化中は描かない
            if !ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.request_repaint_after(caret_repaint_delay(t, !self.ime_preedit.is_empty()));
            }
        }

        // Report exact IME cursor area for Fcitx5 (tracks font_size & line_height accurately)
        if active
            && self.inline_prompt.is_none()
            && self.filer_modal.is_none()
            && self.open_menu.is_none()
            && !self.show_about
        {
            let preedit_start_x = editor_rect.min.x + left_pad + cursor_px_x - scroll_x;
            let max_ime_x = (editor_rect.max.x - 4.0).max(editor_rect.min.x);
            let max_ime_y = (editor_rect.max.y - self.line_height).max(editor_rect.min.y);
            let ime_x = preedit_start_x.clamp(editor_rect.min.x, max_ime_x);
            let ime_y = caret_y.clamp(editor_rect.min.y, max_ime_y);
            let ime_rect = Rect::from_min_size(
                Pos2::new(ime_x, ime_y),
                Vec2::new(preedit_px_w.max(cursor_w), self.line_height),
            );
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: ime_rect,
                    cursor_rect: ime_rect,
                });
            });
        }

        // Vertical scrollbar
        let sb_rect = Rect::from_min_max(
            Pos2::new(avail_rect.max.x - scrollbar_w, avail_rect.min.y),
            avail_rect.max,
        );
        window_style::bg_painter(&painter).rect_filled(sb_rect, CornerRadius::ZERO, bg(BG_GUTTER));
        // 巨大ファイルの折り返しは論理行の位置、それ以外はピクセルの位置で、つまみを置く
        let huge_lines = total_lines.max(1) as f32;
        // つまみの (高さ, 動ける範囲, 上端)
        let thumb = if huge_wrap {
            let top_line = huge_rows.first().map_or(0, |r| r.line);
            let thumb_h = (sb_rect.height() * (visible_rows as f32 / huge_lines))
                .clamp(24.0, sb_rect.height());
            let track_h = (sb_rect.height() - thumb_h).max(1.0);
            Some((
                thumb_h,
                track_h,
                sb_rect.min.y + top_line as f32 / huge_lines * track_h,
            ))
        } else if max_scroll_y > 0.0 {
            let ratio = (f64::from(viewport_h) / total_content_h).clamp(0.06, 1.0) as f32;
            let thumb_h = (sb_rect.height() * ratio).max(24.0);
            let track_h = (sb_rect.height() - thumb_h).max(1.0);
            Some((
                thumb_h,
                track_h,
                sb_rect.min.y + (scroll_y / max_scroll_y) as f32 * track_h,
            ))
        } else {
            None
        };
        if let Some((thumb_h, track_h, thumb_y)) = thumb {
            let thumb_rect = Rect::from_min_size(
                Pos2::new(sb_rect.min.x + 2.0, thumb_y),
                Vec2::new(scrollbar_w - 4.0, thumb_h),
            );
            painter.rect_filled(thumb_rect, CornerRadius::same(3), BORDER_BLUE);
            let sb_resp = ui.interact(
                sb_rect,
                ui.id().with((id_salt, "vscroll")),
                Sense::click_and_drag(),
            );
            if sb_resp.dragged() || sb_resp.clicked() {
                if let Some(pos) = sb_resp.interact_pointer_pos() {
                    let norm = ((pos.y - sb_rect.min.y - thumb_h * 0.5) / track_h).clamp(0.0, 1.0);
                    if huge_wrap {
                        let line =
                            ((norm * huge_lines) as usize).min(total_lines.saturating_sub(1));
                        self.cur_slot_mut().huge.wrap_top = (line, 0);
                    } else {
                        scroll_y = f64::from(norm) * max_scroll_y;
                    }
                }
            }
        }

        // 検索の一致がある行の目印（つまみの上に重ねる）
        if let Some(rows) = self.search.match_rows(self.cur_slot()) {
            let y_of = |line: usize| {
                let row = wrap.as_ref().map_or(line, |w| w.row_of(line, 0));
                let ratio = (row as f64 + 0.5) / total_rows.max(1) as f64;
                sb_rect.min.y + ratio as f32 * sb_rect.height()
            };
            for (top, bottom) in scrollbar_ticks(rows, y_of) {
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(sb_rect.min.x + 1.0, top),
                        Pos2::new(sb_rect.max.x - 1.0, bottom),
                    ),
                    CornerRadius::ZERO,
                    SEARCH_HIT_BG,
                );
            }
        }

        let slot = self.cur_slot_mut();
        slot.scroll_x = scroll_x;
        slot.huge.horizontal_col = hcol;
        if huge_wrap {
            slot.scroll_y = slot.huge.wrap_top.0 as f64 * line_h;
        } else {
            if huge {
                // 折り返しにしたときに同じ辺りから表示する
                slot.huge.wrap_top = ((scroll_y / line_h) as usize, 0);
            }
            slot.scroll_y = scroll_y;
        }
        if wrap.is_some() {
            slot.wrap = wrap;
        }
        split::PaneLayout {
            pressed: response.is_pointer_button_down_on(),
            text_x: editor_rect.min.x + left_pad - scroll_x,
            cell_w,
            caret_x,
            caret_w: cursor_w,
            min_x: editor_rect.min.x,
            max_x: editor_rect.max.x,
        }
    }
}

/// 折り返しで続く表示行が使い回す、論理行の (行番号, 文字数, 行全体の検索ヒット)。
type RowLineCache = (usize, usize, Vec<(usize, usize)>);

/// 重ならない検索ヒット（バイト位置、開始順）を表示行内のバイト範囲に切り詰める。
fn clip_hits_to_segment(
    hits: &[(usize, usize)],
    seg_start: usize,
    seg_end: usize,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    let first = hits.partition_point(|&(_, end)| end <= seg_start);
    hits[first..]
        .iter()
        .take_while(move |&&(start, _)| start < seg_end)
        .map(move |&(start, end)| {
            (
                start.max(seg_start) - seg_start,
                end.min(seg_end) - seg_start,
            )
        })
}

/// スクロールバーの検索の目印の高さ。
const TICK_HEIGHT: f32 = 2.0;

/// 一致がある行（昇順）から、目印を描く縦の範囲を求める。続く目印は 1 つにまとめ、
/// 一致が何行あっても、調べる数と描く数はスクロールバーの高さで決まる。
fn scrollbar_ticks(rows: &[usize], y_of: impl Fn(usize) -> f32) -> Vec<(f32, f32)> {
    let mut ticks: Vec<(f32, f32)> = Vec::new();
    let mut rest = rows;
    while let Some((&row, after)) = rest.split_first() {
        let y = y_of(row);
        let (top, bottom) = (y - TICK_HEIGHT * 0.5, y + TICK_HEIGHT * 0.5);
        match ticks.last_mut() {
            // 1px 未満のすき間は見分けられないのでつなぐ
            Some(last) if top < last.1 + 1.0 => last.1 = bottom,
            _ => ticks.push((top, bottom)),
        }
        rest = &after[after.partition_point(|&row| y_of(row) < y + TICK_HEIGHT)..];
    }
    ticks
}

fn display_glyph_count(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// これより長い行は、折り返しなしで見えている部分だけを描く（バイト数）。
const LONG_LINE_BYTES: usize = 1024;

/// 1 行のレイアウトの先頭 `glyphs` 文字分だけを `layout_no_wrap` したときの幅（`size().x`）。
/// 字形の位置は前の文字だけで決まるので、前方部分をレイアウトし直した値と同じになる。
fn prefix_width(galley: &egui::Galley, glyphs: usize) -> f32 {
    use egui::emath::GuiRounding;
    let Some(row) = galley.rows.first() else {
        return 0.0;
    };
    let Some(last) = glyphs.checked_sub(1).and_then(|i| row.glyphs.get(i)) else {
        return 0.0;
    };
    // galley_from_rows と同じく、範囲を GUI の刻みへ丸めてから無限幅で切り下げる
    let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(last.max_x().max(0.0), 0.0)).round_ui();
    rect.max.x.floor_ui() - rect.min.x
}

/// 1 行のレイアウトから、x が from_x..to_x にかかる文字の頂点だけを残した描画用の Galley を作る。
/// 頂点は元のものをそのまま使う（位置・色は行全体を描いたときと同じ）。文字の四角形
/// （頂点 4・添字 6）だけが左から並んでいるときに限り、そうでなければ None（行全体を描く）。
fn crop_galley(full: &egui::Galley, from_x: f32, to_x: f32) -> Option<egui::Galley> {
    use egui::epaint::{
        text::{Row, RowVisuals},
        Mesh,
    };
    let [row] = full.rows.as_slice() else {
        return None;
    };
    let mesh = &row.visuals.mesh;
    let vertices = &mesh.vertices;
    let quads = vertices.len() / 4;
    if vertices.len() % 4 != 0
        || mesh.indices.len() != quads * 6
        || row.visuals.glyph_vertex_range != (0..vertices.len())
    {
        return None;
    }
    // 四角形は左から並ぶので、二分探索で範囲を求める（v0 が左上、v1 が右上）
    let partition = |pred: &dyn Fn(usize) -> bool| {
        let (mut lo, mut hi) = (0, quads);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if pred(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let a = partition(&|k| vertices[k * 4 + 1].pos.x <= from_x);
    let b = partition(&|k| vertices[k * 4].pos.x < to_x).max(a);
    let base = (a * 4) as u32;
    let indices = mesh.indices[a * 6..b * 6]
        .iter()
        .map(|&i| i.checked_sub(base).filter(|&i| i < ((b - a) * 4) as u32))
        .collect::<Option<Vec<u32>>>()?;
    let mesh = Mesh {
        indices,
        vertices: vertices[a * 4..b * 4].to_vec(),
        texture_id: mesh.texture_id,
    };
    let mesh_bounds = mesh.calc_bounds();
    let (num_vertices, num_indices) = (mesh.vertices.len(), mesh.indices.len());
    Some(egui::Galley {
        job: full.job.clone(),
        rows: vec![Row {
            section_index_at_start: row.section_index_at_start,
            glyphs: Vec::new(),
            rect: row.rect,
            visuals: RowVisuals {
                mesh,
                mesh_bounds,
                glyph_index_start: 0,
                glyph_vertex_range: 0..num_vertices,
            },
            ends_with_newline: row.ends_with_newline,
        }],
        elided: full.elided,
        rect: full.rect,
        mesh_bounds,
        num_vertices,
        num_indices,
        pixels_per_point: full.pixels_per_point,
    })
}

/// キャレットの次の再描画までの時間。点滅は `t * 1.8` の整数部の偶奇で切り替わるので、
/// 次の切り替わりの直後に描く。IME の変換中は点滅しないので従来の間隔のまま。
fn caret_repaint_delay(t: f64, preedit: bool) -> std::time::Duration {
    if preedit {
        return std::time::Duration::from_millis(450);
    }
    let next = ((t * 1.8).floor() + 1.0) / 1.8;
    std::time::Duration::from_secs_f64((next - t).max(0.0) + 0.005)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollbar_ticks_merge_overlapping_rows() {
        // 1 行 0.5px で続く一致は 1 つの帯になる
        let rows: Vec<usize> = (0..=1000).collect();
        let ticks = scrollbar_ticks(&rows, |row| row as f32 * 0.5);
        assert_eq!(ticks, [(-1.0, 501.0)]);
        // 離れた行は別々に残る
        assert_eq!(
            scrollbar_ticks(&[1, 9], |row| row as f32),
            [(0.0, 2.0), (8.0, 10.0)]
        );
        assert!(scrollbar_ticks(&[], |row| row as f32).is_empty());
    }

    /// 長い行の見えている部分だけを描くとき、残す頂点は行全体のものと同じで、範囲にかかる
    /// 文字はすべて残る
    /// 一度のレイアウトから求めた幅は、前方部分を毎回レイアウトした幅と同じ
    #[test]
    fn prefix_width_matches_laying_out_each_prefix() {
        let line = "AVAWTo 猫と犬\tabc 日本語, ｶﾅ ①→x\t\tend;\u{1F600}ffi";
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            crate::fonts::configure_japanese_fonts(&ctx);
            ctx.set_pixels_per_point(ppp);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                ctx.fonts(|f| {
                    for size in [13.0, 17.0, 21.5] {
                        let font = FontId::monospace(size);
                        let text = expand_tabs_for_display(line);
                        let full = f.layout_no_wrap(text.clone(), font.clone(), TEXT_WHITE);
                        assert_eq!(prefix_width(&full, 0), 0.0);
                        for (n, (i, _)) in text.char_indices().skip(1).enumerate() {
                            let part =
                                f.layout_no_wrap(text[..i].to_string(), font.clone(), TEXT_WHITE);
                            assert_eq!(
                                prefix_width(&full, n + 1),
                                part.size().x,
                                "{ppp} {size} {n}"
                            );
                        }
                        let count = text.chars().count();
                        assert_eq!(prefix_width(&full, count), full.size().x);
                    }
                });
            });
        }
    }

    #[test]
    fn crop_galley_keeps_visible_vertices_unchanged() {
        let unit = "猫と犬\tabc 日本語テキスト, ｶﾅ ①→x\t\tend;";
        let line = unit.repeat(60);
        for ppp in [1.0, 1.25, 1.5] {
            let ctx = egui::Context::default();
            crate::fonts::configure_japanese_fonts(&ctx);
            ctx.set_pixels_per_point(ppp);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                ctx.fonts(|f| {
                    let font = FontId::monospace(17.0);
                    let at = unit.len() * 7;
                    let hits = [(3, 9), (at, at + unit.len())];
                    for full in [
                        f.layout_no_wrap(expand_tabs_for_display(&line), font.clone(), TEXT_WHITE),
                        f.layout_job(editor_text_job(
                            &line,
                            0..line.len(),
                            &hits,
                            0..0,
                            &font,
                            (&[], 0),
                        )),
                    ] {
                        let whole = &full.rows[0].visuals.mesh;
                        let mut from_x = -50.0;
                        while from_x < full.size().x + 50.0 {
                            let to_x = from_x + 700.0;
                            let part = crop_galley(&full, from_x, to_x).unwrap();
                            assert_eq!(part.rect, full.rect);
                            let mesh = &part.rows[0].visuals.mesh;
                            let start = whole
                                .vertices
                                .iter()
                                .position(|v| Some(v) == mesh.vertices.first())
                                .unwrap_or(0);
                            assert_eq!(
                                &whole.vertices[start..start + mesh.vertices.len()],
                                &mesh.vertices[..]
                            );
                            for (i, idx) in mesh.indices.iter().enumerate() {
                                assert_eq!(
                                    *idx as usize + start,
                                    whole.indices[start / 4 * 6 + i] as usize
                                );
                            }
                            for (k, quad) in whole.vertices.chunks(4).enumerate() {
                                let visible = quad[1].pos.x > from_x && quad[0].pos.x < to_x;
                                let kept =
                                    (start / 4..start / 4 + mesh.vertices.len() / 4).contains(&k);
                                assert!(!visible || kept, "ppp {ppp} from {from_x}: quad {k}");
                            }
                            from_x += 333.0;
                        }
                    }
                });
            });
        }
    }

    #[test]
    fn crop_galley_gives_up_on_multi_row_layout() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                let galley = f.layout_no_wrap("ab\ncd".into(), FontId::monospace(14.0), TEXT_WHITE);
                assert!(crop_galley(&galley, 0.0, 100.0).is_none());
                let empty = f.layout_no_wrap(String::new(), FontId::monospace(14.0), TEXT_WHITE);
                assert!(crop_galley(&empty, 0.0, 100.0).is_some_and(|g| g.num_vertices == 0));
            });
        });
    }

    #[test]
    fn clipped_line_hits_match_per_segment_highlight() {
        use vz_core::search::{SearchOptions, SearchPattern};
        let regex = SearchOptions {
            regex: true,
            ..SearchOptions::default()
        };
        let line = "猫abc猫\tdefabc猫猫xyzabcabc終";
        let len = line.chars().count();
        for pattern in [
            SearchPattern::new("abc", &SearchOptions::default()).unwrap(),
            SearchPattern::new("猫+", &regex).unwrap(),
            SearchPattern::new(r"c.?d", &regex).unwrap(),
            SearchPattern::new("$", &regex).unwrap(),
        ] {
            let all: Vec<_> = pattern
                .matches(line)
                .filter(|hit| !hit.is_empty())
                .map(|hit| (hit.start(), hit.end()))
                .collect();
            for seg_start in 0..=len {
                for seg_end in seg_start..=len {
                    let start_byte = char_to_byte_idx(line, seg_start);
                    let end_byte = char_to_byte_idx(line, seg_end);
                    let segment = &line[start_byte..end_byte];
                    let expected: Vec<_> = highlight_ranges(&pattern, line, seg_start, seg_end)
                        .into_iter()
                        .map(|(from, to)| {
                            (
                                char_to_byte_idx(segment, from),
                                char_to_byte_idx(segment, to),
                            )
                        })
                        .collect();
                    let clipped: Vec<_> =
                        clip_hits_to_segment(&all, start_byte, end_byte).collect();
                    assert_eq!(clipped, expected, "{seg_start}..{seg_end}");
                }
            }
        }
    }

    #[test]
    fn caret_repaint_lands_just_after_the_next_blink_toggle() {
        for t in [0.0, 0.1, 0.55, 0.556, 1.0, 12.345, 1000.2] {
            let d = super::caret_repaint_delay(t, false).as_secs_f64();
            assert!(d > 0.0 && d <= 1.0 / 1.8 + 0.006, "t={t} d={d}");
            let phase = |t: f64| (t * 1.8) as u64;
            assert_eq!(phase(t + d), phase(t) + 1, "t={t}");
        }
        assert_eq!(
            super::caret_repaint_delay(3.0, true),
            std::time::Duration::from_millis(450)
        );
    }

    #[test]
    fn search_hit_text_keeps_selected_characters_white() {
        let line = "前猫\t犬後";
        let font = FontId::monospace(16.0);
        let hits = [("前".len(), "前猫\t犬".len())];
        let selection = "前猫".len().."前猫\t".len();
        let job = editor_text_job(
            line,
            0..line.len(),
            &hits,
            selection.clone(),
            &font,
            (&[], 0),
        );
        let runs: Vec<_> = job
            .sections
            .iter()
            .map(|section| (&job.text[section.byte_range.clone()], section.format.color))
            .collect();
        assert_eq!(
            runs,
            [
                ("前", TEXT_WHITE),
                ("猫", SEARCH_HIT_FG),
                ("    ", TEXT_WHITE),
                ("犬", SEARCH_HIT_FG),
                ("後", TEXT_WHITE),
            ]
        );

        let after_ime = editor_text_job(
            line,
            "前猫\t".len()..line.len(),
            &hits,
            selection,
            &font,
            (&[], 0),
        );
        assert_eq!(after_ime.text, "犬後");
        assert_eq!(after_ime.sections[0].format.color, SEARCH_HIT_FG);
        assert_eq!(after_ime.sections[1].format.color, TEXT_WHITE);
    }

    #[test]
    fn syntax_under_search_selection_and_wrapped_ime_keeps_byte_positions() {
        use vz_core::highlight::HighlightKind;
        let segment = "猫\t犬";
        let offset = "行頭 ".len();
        let font = FontId::monospace(16.0);
        let tokens = [HighlightSpan {
            bytes: 0..offset + segment.len(),
            kind: HighlightKind::String,
        }];
        let selection = "猫".len().."猫\t".len();
        let hits = [(0, segment.len())];
        let job = editor_text_job(
            segment,
            0..segment.len(),
            &hits,
            selection.clone(),
            &font,
            (&tokens, offset),
        );
        let runs: Vec<_> = job
            .sections
            .iter()
            .map(|section| (&job.text[section.byte_range.clone()], section.format.color))
            .collect();
        assert_eq!(
            runs,
            [
                ("猫", SEARCH_HIT_FG),
                ("    ", syntax_color(HighlightKind::String)),
                ("犬", SEARCH_HIT_FG),
            ]
        );

        let after_ime = editor_text_job(
            segment,
            selection.start..segment.len(),
            &hits,
            selection,
            &font,
            (&tokens, offset),
        );
        assert_eq!(after_ime.text, "    犬");
        assert_eq!(
            after_ime.sections[0].format.color,
            syntax_color(HighlightKind::String)
        );
        assert_eq!(after_ime.sections[1].format.color, SEARCH_HIT_FG);
    }
}
