//! メニューバーとサブメニューの描画、マウス操作の受付。

use super::super::*;

impl VzEditorApp {
    pub(in crate::app) fn render_menu_bar(&mut self, ctx: &egui::Context) {
        if self.open_menu.is_some() {
            // Keep IME off while navigating an open menu so arrows / Enter / ESC stay crisp
            ctx.output_mut(|o| o.ime = None);
        }

        let mut header_rects = TopMenu::ALL.map(|menu| (menu, Rect::NOTHING));
        let mut bar_rect = Rect::NOTHING;
        let mut clicked_header: Option<TopMenu> = None;
        let mut hovered_header: Option<TopMenu> = None;
        let mut font_cmd: Option<i8> = None;
        let mut win_cmd: Option<MenuAction> = None;

        egui::TopBottomPanel::top("menu_bar")
            .exact_height(24.0)
            .frame(
                egui::Frame::NONE
                    .fill(bg(MENU_BAR_BG))
                    .inner_margin(egui::Margin::symmetric(6, 1))
                    .stroke(Stroke::new(1.0_f32, GUTTER_SEP)),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                bar_rect = ui.max_rect();
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    for (slot_idx, &menu) in TopMenu::ALL.iter().enumerate() {
                        let label = menu.label();
                        let font = FontId::monospace(12.5);
                        let text_w = ui.fonts(|f| {
                            f.layout_no_wrap(label.to_string(), font.clone(), TEXT_WHITE)
                                .size()
                                .x
                        });
                        let btn_size = Vec2::new(text_w + 16.0, 20.0);
                        // Non-focusable click region so keyboard focus is NEVER stolen from editor/filer
                        let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::CLICK);
                        header_rects[slot_idx] = (menu, rect);

                        let is_open = self.open_menu == Some(menu);
                        if resp.hovered() {
                            hovered_header = Some(menu);
                        }
                        if resp.clicked() {
                            clicked_header = Some(menu);
                        }

                        if ui.is_rect_visible(rect) {
                            let painter = ui.painter();
                            if is_open || resp.hovered() {
                                let fill = if is_open {
                                    MENU_ITEM_HOVER
                                } else {
                                    MENU_BAR_HOVER
                                };
                                painter.rect(
                                    rect,
                                    CornerRadius::same(2),
                                    fill,
                                    Stroke::new(
                                        1.0_f32,
                                        if is_open { TEXT_CYAN } else { BORDER_BLUE },
                                    ),
                                    StrokeKind::Inside,
                                );
                            }
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                label,
                                font,
                                if is_open { TEXT_CYAN } else { TEXT_WHITE },
                            );
                        }
                    }

                    // 右端: 文字・背景の透過、最前面、フォントサイズ（どの画面でも同じ位置）
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        font_cmd = Self::paint_font_size_controls(ui, self.font_size);
                        ui.add_space(6.0);
                        win_cmd = Self::paint_window_style_controls(
                            ui,
                            self.bg_opacity,
                            self.text_opacity,
                            self.always_on_top,
                        );
                    });
                });
            });

        if win_cmd.is_some() || font_cmd.is_some() {
            self.open_menu = None;
            self.open_submenu = None;
        }
        if let Some(action) = win_cmd {
            self.execute_menu_action(ctx, action);
        }
        match font_cmd {
            Some(1) => self.zoom_in_font(),
            Some(-1) => self.zoom_out_font(),
            Some(_) => self.reset_font_size(),
            None => {}
        }

        if let Some(menu) = clicked_header {
            if self.open_menu == Some(menu) {
                self.open_menu = None;
            } else {
                self.open_top_menu(menu);
            }
        } else if let (Some(open), Some(hovered)) = (self.open_menu, hovered_header) {
            if open != hovered {
                self.open_top_menu(hovered);
            }
        }

        // Dropdown popup rendered on Foreground layer
        let mut triggered_action: Option<MenuAction> = None;
        let mut popup_rect = Rect::NOTHING;
        let mut submenu_rect = Rect::NOTHING;
        let mut submenu_anchor: Option<(usize, Rect)> = None;

        if let Some(active_menu) = self.open_menu {
            let anchor_rect = header_rects
                .iter()
                .find(|(m, _)| *m == active_menu)
                .map(|(_, r)| *r)
                .unwrap_or(bar_rect);
            let entries = self.build_menu_entries(active_menu);
            let popup_w = 302.0_f32;
            let row_h = 24.0_f32;
            let sep_h = 9.0_f32;
            let selected_idx = self.menu_selected_idx;

            let area_resp = egui::Area::new(egui::Id::new("lz_menu_popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(anchor_rect.min.x, bar_rect.max.y))
                .show(ctx, |ui| {
                    let frame_resp = Self::menu_popup_frame().show(ui, |ui| {
                        ui.set_width(popup_w);
                        ui.spacing_mut().item_spacing.y = 1.0;

                        for (idx, entry) in entries.iter().enumerate() {
                            match entry {
                                MenuEntry::Separator => {
                                    Self::paint_menu_separator(ui, popup_w, sep_h);
                                }
                                MenuEntry::Item {
                                    label,
                                    shortcut,
                                    action,
                                    enabled,
                                } => {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(popup_w, row_h),
                                        Sense::click(),
                                    );
                                    if resp.hovered() {
                                        self.menu_selected_idx = idx;
                                        self.open_submenu = None;
                                    }
                                    let is_selected = idx == selected_idx || resp.hovered();
                                    Self::paint_menu_row(
                                        ui,
                                        rect,
                                        label,
                                        shortcut,
                                        *enabled,
                                        is_selected,
                                    );
                                    if *enabled && resp.clicked() {
                                        triggered_action = Some(*action);
                                    }
                                    if matches!(
                                        action,
                                        MenuAction::OpenSearch(
                                            SearchDialog::Find
                                                | SearchDialog::Replace
                                                | SearchDialog::Grep
                                        )
                                    ) {
                                        resp.on_hover_text(super::search::HISTORY_HINT);
                                    }
                                }
                                MenuEntry::Recent { .. } | MenuEntry::Tab { .. } => {}
                                MenuEntry::Submenu { label, .. } => {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(popup_w, row_h),
                                        Sense::click(),
                                    );
                                    if (resp.hovered() || resp.clicked())
                                        && self.open_submenu != Some(idx)
                                    {
                                        self.open_submenu_at(&entries, idx);
                                    }
                                    let is_open = self.open_submenu == Some(idx);
                                    if is_open {
                                        submenu_anchor = Some((idx, rect));
                                    }
                                    let is_selected =
                                        idx == selected_idx || resp.hovered() || is_open;
                                    Self::paint_menu_row(ui, rect, label, "▶", true, is_selected);
                                }
                            }
                        }
                    });
                    popup_rect = frame_resp.response.rect;
                });
            if popup_rect == Rect::NOTHING {
                popup_rect = area_resp.response.rect;
            }

            // サブメニュー: 親項目の右に開く（画面の右端を越えるなら左に開く）
            if let Some((parent_idx, anchor)) = submenu_anchor {
                if let Some(MenuEntry::Submenu { items, .. }) = entries.get(parent_idx) {
                    let frame_pad = 4.0_f32;
                    let screen = ctx.screen_rect();
                    // 履歴やタブ名は、最も長い行に合わせて広げる（画面幅まで）
                    let text_w = items
                        .iter()
                        .filter_map(|e| match e {
                            MenuEntry::Recent { label, .. } | MenuEntry::Tab { label, .. } => {
                                Some(ctx.fonts(|f| {
                                    f.layout_no_wrap(
                                        recent_row_text(label),
                                        FontId::monospace(12.5),
                                        TEXT_WHITE,
                                    )
                                    .size()
                                    .x
                                }))
                            }
                            _ => None,
                        })
                        .fold(0.0_f32, f32::max);
                    // 入らないときは親メニューの左端から 1 文字分右に置き、親の項目を選べるようにする
                    let edge = ctx.fonts(|f| {
                        f.layout_no_wrap("M".to_string(), FontId::monospace(12.5), TEXT_WHITE)
                            .size()
                            .x
                    });
                    let (sub_w, x) = submenu_placement(
                        text_w + 24.0,
                        popup_rect,
                        screen,
                        frame_pad * 2.0 + 3.0,
                        edge,
                    );
                    let sub_selected = self.submenu_selected_idx;
                    let has_recent_items = matches!(items.first(), Some(MenuEntry::Recent { .. }));
                    let has_tabs = matches!(items.first(), Some(MenuEntry::Tab { .. }));
                    let pointer_moved = ctx.input(|input| input.pointer.delta() != Vec2::ZERO);
                    let row_gap = 1.0;
                    let frame_height = frame_pad * 2.0 + 3.0;
                    let max_height =
                        (screen.bottom() - bar_rect.bottom() - frame_height).max(row_h);
                    let rows_height =
                        items.len() as f32 * row_h + items.len().saturating_sub(1) as f32 * row_gap;
                    let scroll_tabs = rows_height > max_height;
                    let mut y = anchor.min.y - frame_pad;
                    if has_tabs {
                        y = y.min(screen.bottom() - rows_height.min(max_height) - frame_height);
                    }
                    let sub_resp = egui::Area::new(egui::Id::new("lz_menu_submenu"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(Pos2::new(x, y))
                        .constrain(false)
                        .show(ctx, |ui| {
                            Self::menu_popup_frame().show(ui, |ui| {
                                ui.set_width(sub_w);
                                ui.spacing_mut().item_spacing.y = row_gap;
                                if has_tabs {
                                    let follow_selection = scroll_tabs
                                        && ctx.input(|input| {
                                            [
                                                Key::ArrowDown,
                                                Key::ArrowUp,
                                                Key::ArrowRight,
                                                Key::Enter,
                                            ]
                                            .into_iter()
                                            .any(|key| input.key_pressed(key))
                                        });
                                    let mut draw_tabs = |ui: &mut egui::Ui| {
                                        let width = ui.available_width();
                                        for (idx, entry) in items.iter().enumerate() {
                                            let MenuEntry::Tab {
                                                label,
                                                action,
                                                checked,
                                            } = entry
                                            else {
                                                continue;
                                            };
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(width, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() && pointer_moved && !follow_selection
                                            {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let selected = idx == self.submenu_selected_idx;
                                            if selected && follow_selection {
                                                ui.scroll_to_rect(rect, None);
                                            }
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                &recent_row_text(label),
                                                "",
                                                true,
                                                selected,
                                            );
                                            if *checked {
                                                Self::paint_menu_check(ui, rect);
                                            }
                                            if resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                    };
                                    if scroll_tabs {
                                        // Area の前フレームの高さでスクロール領域が縮まないようにする。
                                        ui.set_max_height(max_height);
                                        egui::ScrollArea::vertical()
                                            .id_salt("tab_list")
                                            .min_scrolled_height(row_h)
                                            .max_height(max_height)
                                            .show(ui, draw_tabs);
                                    } else {
                                        draw_tabs(ui);
                                    }
                                    return;
                                }
                                if has_recent_items {
                                    ui.label("Delete  履歴から削除");
                                }
                                for (idx, entry) in items.iter().enumerate() {
                                    match entry {
                                        MenuEntry::Item {
                                            label,
                                            shortcut,
                                            action,
                                            enabled,
                                        } => {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(sub_w, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let is_selected = idx == sub_selected || resp.hovered();
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                label,
                                                shortcut,
                                                *enabled,
                                                is_selected,
                                            );
                                            if *enabled && resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                        MenuEntry::Recent {
                                            label,
                                            action,
                                            checked,
                                        } => {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(sub_w, row_h),
                                                Sense::click(),
                                            );
                                            if resp.hovered() && pointer_moved {
                                                self.submenu_selected_idx = idx;
                                            }
                                            let is_selected = idx == self.submenu_selected_idx;
                                            let text = elide_recent_row(
                                                &recent_row_text(label),
                                                sub_w - 20.0,
                                                &|s: &str| {
                                                    ui.fonts(|f| {
                                                        f.layout_no_wrap(
                                                            s.to_string(),
                                                            FontId::monospace(12.5),
                                                            TEXT_WHITE,
                                                        )
                                                        .size()
                                                        .x
                                                    })
                                                },
                                            );
                                            Self::paint_menu_row(
                                                ui,
                                                rect,
                                                &text,
                                                "",
                                                true,
                                                is_selected,
                                            );
                                            if *checked {
                                                Self::paint_menu_check(ui, rect);
                                            }
                                            if resp.clicked() {
                                                triggered_action = Some(*action);
                                            }
                                        }
                                        _ => Self::paint_menu_separator(ui, sub_w, sep_h),
                                    }
                                }
                            });
                        });
                    submenu_rect = sub_resp.response.rect;
                }
            }
        }

        if let Some(action) = triggered_action {
            self.execute_menu_action(ctx, action);
        } else if self.open_menu.is_some() && clicked_header.is_none() {
            // Close menu if the user clicked anywhere outside the menu bar and the popups
            let clicked_outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|pos| {
                        !bar_rect.contains(pos)
                            && !popup_rect.contains(pos)
                            && !submenu_rect.contains(pos)
                    })
            });
            if clicked_outside {
                self.open_menu = None;
            }
        }
    }

    fn menu_popup_frame() -> egui::Frame {
        egui::Frame::NONE
            .fill(MENU_POPUP_BG)
            .stroke(Stroke::new(1.5_f32, TEXT_CYAN))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(egui::Margin::symmetric(4, 4))
    }

    fn paint_menu_separator(ui: &mut egui::Ui, width: f32, height: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let y = rect.center().y;
        ui.painter().line_segment(
            [
                Pos2::new(rect.min.x + 6.0, y),
                Pos2::new(rect.max.x - 6.0, y),
            ],
            Stroke::new(1.0_f32, GUTTER_SEP),
        );
    }

    /// 履歴の行の左端の印（開いているファイル）。フォントに頼らず線で描く。
    fn paint_menu_check(ui: &egui::Ui, rect: Rect) {
        let x = rect.min.x + 6.0;
        let y = rect.center().y;
        ui.painter().add(egui::Shape::line(
            vec![
                Pos2::new(x, y),
                Pos2::new(x + 3.5, y + 3.5),
                Pos2::new(x + 10.0, y - 4.5),
            ],
            Stroke::new(2.0_f32, TEXT_CYAN),
        ));
    }

    /// メニューの 1 行（左に項目名、右にショートカットかサブメニューの ▶）。
    fn paint_menu_row(
        ui: &egui::Ui,
        rect: Rect,
        label: &str,
        shortcut: &str,
        enabled: bool,
        selected: bool,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        // 長い履歴のパスは行の右端で切る（枠の外へはみ出さない）
        let p = ui.painter_at(rect);
        if selected && enabled {
            p.rect_filled(rect, CornerRadius::same(2), MENU_ITEM_HOVER);
        }
        p.text(
            Pos2::new(rect.min.x + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(12.5),
            if enabled {
                TEXT_WHITE
            } else {
                MENU_TEXT_DISABLED
            },
        );
        if !shortcut.is_empty() {
            let sc_color = if !enabled {
                MENU_TEXT_DISABLED
            } else if selected {
                TEXT_CYAN
            } else {
                TEXT_DIM_CYAN
            };
            p.text(
                Pos2::new(rect.max.x - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                shortcut,
                FontId::monospace(11.5),
                sc_color,
            );
        }
    }

    /// メニューバー右端の [最前面] [透過 n%] 表示。クリックで切替、透過表示は右クリックで濃くする。
    fn paint_window_style_controls(
        ui: &mut egui::Ui,
        opacity: u8,
        text_opacity: u8,
        always_on_top: bool,
    ) -> Option<MenuAction> {
        let top_resp = ui
            .add(bar_button(
                egui::RichText::new(if always_on_top { "TOP" } else { "top" })
                    .font(FontId::monospace(12.5))
                    .strong(),
            ))
            .on_hover_text("最前面固定の切替 (Alt+T)");
        let top_cmd = top_resp.clicked().then_some(MenuAction::ToggleAlwaysOnTop);
        let op_cmd = opacity_button(
            ui,
            "背",
            opacity,
            "背景の不透明度: クリックで薄く / 右クリック・Shift+クリックで濃く (Alt+↓ / Alt+↑ / Alt+0)",
            [
                MenuAction::OpacityUp,
                MenuAction::OpacityDown,
                MenuAction::OpacityReset,
            ],
        );
        let text_cmd = opacity_button(
            ui,
            "字",
            text_opacity,
            "文字の不透明度: クリックで薄く / 右クリック・Shift+クリックで濃く (Alt+Shift+- / Alt+Shift++ / Alt+Shift+0)",
            [
                MenuAction::TextOpacityUp,
                MenuAction::TextOpacityDown,
                MenuAction::TextOpacityReset,
            ],
        );
        text_cmd.or(op_cmd).or(top_cmd)
    }

    fn paint_font_size_controls(ui: &mut egui::Ui, font_size: f32) -> Option<i8> {
        // Returns Some(-1) for shrink, Some(0) for reset, Some(1) for enlarge.
        // Rendered inside a right_to_left layout: add '+', then '16pt', then '-' so visually: [-] 16pt [+]
        let mut cmd: Option<i8> = None;

        if font_step_button(
            ui,
            "+",
            font_size < MAX_FONT_SIZE,
            "フォント拡大 (Ctrl++ / Ctrl+=)",
        ) {
            cmd = Some(1);
        }

        let pt_label = format!("{}pt", font_size.round() as i32);
        let pt_resp = ui
            .add(
                bar_button(
                    egui::RichText::new(pt_label)
                        .font(FontId::monospace(12.5))
                        .strong(),
                )
                .min_size(Vec2::new(40.0, 18.0)),
            )
            .on_hover_text("クリックでデフォルトサイズ (16pt) へリセット (Ctrl+0)");
        if pt_resp.clicked() {
            cmd = Some(0);
        }

        if font_step_button(ui, "-", font_size > MIN_FONT_SIZE, "フォント縮小 (Ctrl+-)") {
            cmd = Some(-1);
        }

        cmd
    }
}

/// メニューバー右端のボタンの共通の見た目。Tab のフォーカス移動では止まらない（クリック専用）。
fn bar_button(text: egui::RichText) -> egui::Button<'static> {
    egui::Button::new(text)
        .corner_radius(CornerRadius::same(2))
        .sense(Sense::CLICK)
}

/// 透過 n% のボタン。`[濃く, 薄く, 解除]` のうち、クリックで薄く（最小なら解除）、
/// 右クリック・Shift+クリックで濃くする動作を返す。
fn opacity_button(
    ui: &mut egui::Ui,
    prefix: &str,
    value: u8,
    hover: &str,
    [up, down, reset]: [MenuAction; 3],
) -> Option<MenuAction> {
    let resp = ui
        .add(bar_button(
            egui::RichText::new(format!("{prefix}{value:>3}%")).font(FontId::monospace(12.5)),
        ))
        .on_hover_text(hover);
    // Shift+クリックは右クリックと同じく濃くする
    let shift = ui.input(|i| i.modifiers.shift);
    if resp.secondary_clicked() || (shift && resp.clicked()) {
        Some(up)
    } else if resp.clicked() {
        Some(if value <= window_style::MIN_OPACITY {
            reset
        } else {
            down
        })
    } else {
        None
    }
}

/// フォントサイズの [+] / [-] ボタン。`active` でなければ薄く表示する。クリックされたら true。
fn font_step_button(ui: &mut egui::Ui, label: &str, active: bool, hover: &str) -> bool {
    ui.add_enabled(
        active,
        bar_button(
            egui::RichText::new(label)
                .font(FontId::monospace(12.5))
                .strong(),
        )
        .min_size(Vec2::new(18.0, 18.0)),
    )
    .on_hover_text(hover)
    .on_disabled_hover_text(hover)
    .clicked()
}

/// サブメニューの幅と左端。`want_w` は中身の幅、`chrome` は枠（余白と線）の左右の合計、
/// `edge` は 1 文字分の幅。親メニューの右に開き、入らなければ左に開く。
/// どちらにも入らなければ、親メニューの左端から 1 文字分右に置き（親メニューの左端を
/// 見えるままにして、マウスで親の項目を選べるようにする）、幅を画面の右端に収める。
fn submenu_placement(
    want_w: f32,
    parent: Rect,
    screen: Rect,
    chrome: f32,
    edge: f32,
) -> (f32, f32) {
    const MIN_W: f32 = 326.0;
    let w = want_w.max(MIN_W);
    let right = parent.max.x - 2.0;
    let right_room = screen.max.x - edge - right - chrome;
    if w <= right_room {
        return (w, right);
    }
    let left_room = parent.min.x + 2.0 - chrome - (screen.min.x + edge);
    if w <= left_room {
        return (w, parent.min.x - w - chrome + 2.0);
    }
    // 全文が入らなくても最小幅が入れば隣に出す（長いパスは先頭を省略する）
    if right_room >= MIN_W {
        return (right_room, right);
    }
    if left_room >= MIN_W {
        return (left_room, parent.min.x - left_room - chrome + 2.0);
    }
    let x = (parent.min.x + edge).max(screen.min.x + edge);
    let max_w = (screen.max.x - edge - x - chrome).max(40.0);
    (w.min(max_w), x)
}

/// 履歴の行の印の幅を空けた表示文字列。
fn recent_row_text(label: &str) -> String {
    format!("  {label}")
}

/// 幅 `avail` に入らない履歴の行は、アクセスキーを残してパスの先頭側を「…」で省略する。
/// できるだけパスの区切りで切り、ファイル名だけでも入らなければ文字単位で切る。
fn elide_recent_row(text: &str, avail: f32, width: &dyn Fn(&str) -> f32) -> String {
    if width(text) <= avail {
        return text.to_string();
    }
    // "  0 " までを残す
    let head_len = text
        .char_indices()
        .filter(|(_, c)| *c == ' ')
        .nth(2)
        .map_or(0, |(i, _)| i + 1);
    let (head, rest) = text.split_at(head_len);
    let candidate = |i: usize| format!("{head}…{}", &rest[i..]);
    let separators = rest
        .char_indices()
        .filter(|(_, c)| matches!(c, '\\' | '/'))
        .map(|(i, _)| i);
    for i in separators {
        let s = candidate(i);
        if width(&s) <= avail {
            return s;
        }
    }
    let bounds: Vec<usize> = rest.char_indices().map(|(i, _)| i).collect();
    // 省略位置が後ろほど短くなるので、入る最初の位置を二分探索する
    let pos = bounds.partition_point(|&i| width(&candidate(i)) > avail);
    candidate(bounds.get(pos).copied().unwrap_or(rest.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_submenu_placement_keeps_left_margin() {
        let screen = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 600.0));
        let parent = Rect::from_min_max(Pos2::new(0.0, 20.0), Pos2::new(300.0, 400.0));
        // 短ければ親の右に開く
        assert_eq!(
            submenu_placement(200.0, parent, screen, 11.0, 8.0),
            (326.0, 298.0)
        );
        // 全文は入らなくても右に最小幅が入れば、右端まで使って親の隣に開く
        let parent = Rect::from_min_max(Pos2::new(4.0, 20.0), Pos2::new(300.0, 400.0));
        assert_eq!(
            submenu_placement(5000.0, parent, screen, 11.0, 8.0),
            (483.0, 298.0)
        );
        // 隣に最小幅も入らなければ親メニューの左端から 1 文字分右に置き、右端も画面に収める
        let narrow = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 600.0));
        let (w, x) = submenu_placement(5000.0, parent, narrow, 11.0, 8.0);
        assert_eq!(x, 12.0);
        assert_eq!(x + w + 11.0, 600.0 - 8.0);
        // 親メニューが右寄りで、左に開けば入るなら左に開く
        let parent = Rect::from_min_max(Pos2::new(500.0, 20.0), Pos2::new(700.0, 400.0));
        assert_eq!(
            submenu_placement(400.0, parent, screen, 11.0, 8.0),
            (400.0, 91.0)
        );
    }

    #[test]
    fn test_elide_recent_row_keeps_key_and_file_name() {
        let width = |s: &str| s.chars().count() as f32;
        let text = recent_row_text(r"0 C:\a\bb\ccc\file.txt  [UTF-8]");
        // 入るならそのまま
        assert_eq!(elide_recent_row(&text, 100.0, &width), text);
        // パスの区切りで先頭側を省略する
        assert_eq!(
            elide_recent_row(&text, 27.0, &width),
            r"  0 …\ccc\file.txt  [UTF-8]"
        );
        // ファイル名も入らなければ文字単位で切る
        assert_eq!(elide_recent_row(&text, 14.0, &width), "  0 …  [UTF-8]");
        assert_eq!(elide_recent_row(&text, 17.0, &width), "  0 …txt  [UTF-8]");
    }
}
