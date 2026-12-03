//! 配色（PC-98 / VZ 風）とチェックボックスの描画。

use eframe::egui::{self, Color32, CornerRadius, Stroke, StrokeKind};

// --- PC-98 / VZ Editor Color Palette ---
pub(super) const BG_NAVY: Color32 = Color32::from_rgb(8, 24, 56); // #081838
pub(super) const BG_ACTIVE_LINE: Color32 = Color32::from_rgb(14, 38, 84);
pub(super) const BG_GUTTER: Color32 = Color32::from_rgb(6, 19, 46);
pub(super) const BG_TAB_BAR: Color32 = Color32::from_rgb(9, 28, 66);
pub(super) const BG_TAB_ACTIVE: Color32 = Color32::from_rgb(24, 66, 134);
pub(super) const BG_TAB_INACTIVE: Color32 = Color32::from_rgb(12, 34, 78);

pub(super) const BORDER_BLUE: Color32 = Color32::from_rgb(42, 98, 168);
pub(super) const BORDER_ACTIVE_PANE: Color32 = Color32::from_rgb(90, 212, 255);
pub(super) const GUTTER_SEP: Color32 = Color32::from_rgb(26, 62, 118);

pub(super) const STATUS_BG: Color32 = Color32::from_rgb(15, 42, 92);
pub(super) const STATUS_BADGE_BG: Color32 = Color32::from_rgb(64, 210, 255);
pub(super) const STATUS_BADGE_FILER_BG: Color32 = Color32::from_rgb(255, 206, 86);
pub(super) const STATUS_BADGE_VIEW_BG: Color32 = Color32::from_rgb(56, 204, 152);
pub(super) const STATUS_BADGE_FG: Color32 = Color32::from_rgb(6, 20, 48);

pub(super) const FKEY_BAR_BG: Color32 = Color32::from_rgb(10, 28, 64);
pub(super) const FKEY_NUM_BG: Color32 = Color32::from_rgb(46, 140, 208);
pub(super) const FKEY_NUM_FILER_BG: Color32 = Color32::from_rgb(36, 138, 168);
pub(super) const BUTTON_BG: Color32 = Color32::from_rgb(0x36, 0x57, 0x7D);
pub(super) const BUTTON_TEXT: Color32 = Color32::WHITE;
pub(super) const BUTTON_HOVER: Color32 = Color32::from_rgb(0x47, 0x6B, 0x94);
pub(super) const BUTTON_PRESSED: Color32 = Color32::from_rgb(0x24, 0x43, 0x65);
pub(super) const FOCUS_BORDER: Color32 = Color32::from_rgb(0x90, 0xCA, 0xF9);
pub(super) const FOCUS_STROKE: Stroke = Stroke {
    width: 1.0,
    color: FOCUS_BORDER,
};
const CHECKBOX_BG: Color32 = DIALOG_INPUT_BG;
const CHECKBOX_BORDER: Color32 = Color32::from_rgb(0x9C, 0xB8, 0xD6);
const CHECKBOX_CHECKED: Color32 = DIALOG_ACCENT;
const CHECKBOX_MARK: Color32 = Color32::WHITE;

// --- ダイアログ（濃紺・黒い入力欄・水色アクセント） ---
/// ダイアログの枠・見出し下線・強調ボタンの枠
const DIALOG_ACCENT: Color32 = Color32::from_rgb(0x2C, 0xB8, 0xE8);
/// 入力欄・チェックボックスの地
const DIALOG_INPUT_BG: Color32 = Color32::from_rgb(2, 8, 20);
/// 通常ボタン・入力欄の枠
const DIALOG_BUTTON_BORDER: Color32 = Color32::from_rgb(0x4A, 0x8C, 0xBE);
/// 強調ボタン（Enter で実行する操作）の地
const DIALOG_PRIMARY_BG: Color32 = Color32::from_rgb(0x1C, 0x5E, 0x94);

/// ダイアログの外枠（角丸・水色の枠と淡い光彩）。`stroke` は枠の色。
pub(super) fn dialog_frame(style: &egui::Style, stroke: Color32) -> egui::Frame {
    egui::Frame::window(style)
        .fill(STATUS_BG)
        .stroke(Stroke::new(1.5_f32, stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .shadow(egui::Shadow {
            offset: [0, 0],
            blur: 16,
            spread: 0,
            color: stroke.gamma_multiply(0.35),
        })
}

/// ダイアログ内の部品（入力欄・ボタン・区切り線・余白）の見た目。
pub(super) fn dialog_style(style: &mut egui::Style) {
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(12.0, 4.0);
    let visuals = &mut style.visuals;
    visuals.extreme_bg_color = DIALOG_INPUT_BG;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, DIALOG_ACCENT);
    for (widget, border) in [
        (&mut visuals.widgets.inactive, DIALOG_BUTTON_BORDER),
        (&mut visuals.widgets.hovered, FOCUS_BORDER),
        (&mut visuals.widgets.active, FOCUS_BORDER),
    ] {
        widget.bg_fill = DIALOG_INPUT_BG;
        widget.bg_stroke = Stroke::new(1.0_f32, border);
        widget.corner_radius = CornerRadius::same(4);
    }
}

/// Enter で実行する操作のボタン（地を明るくし、枠を水色にする）。
pub(super) fn primary_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(label)
        .fill(DIALOG_PRIMARY_BG)
        .stroke(Stroke::new(1.0_f32, DIALOG_ACCENT))
}

pub(super) fn themed_checkbox<'a>(
    checked: &'a mut bool,
    text: impl Into<egui::WidgetText> + 'a,
) -> impl egui::Widget + 'a {
    move |ui: &mut egui::Ui| {
        let spacing = ui.spacing();
        let text_offset = spacing.icon_width + spacing.icon_spacing;
        let text = text.into().into_galley(
            ui,
            None,
            ui.available_width() - text_offset,
            egui::TextStyle::Button,
        );
        let size = (text.size() + egui::vec2(text_offset, 0.0))
            .max(spacing.interact_size)
            .max(egui::Vec2::splat(
                spacing.interact_size.y.max(spacing.icon_width),
            ));
        let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
        if response.clicked() {
            *checked = !*checked;
            response.mark_changed();
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                *checked,
                text.text(),
            )
        });
        if ui.is_rect_visible(rect) {
            let (mark, icon) = ui.spacing().icon_rectangles(rect);
            let painter = ui.painter();
            let fill = if *checked {
                CHECKBOX_CHECKED
            } else {
                CHECKBOX_BG
            };
            painter.rect_filled(icon, CornerRadius::same(2), fill);
            if !*checked {
                painter.rect_stroke(
                    icon,
                    CornerRadius::same(2),
                    Stroke::new(1.0_f32, CHECKBOX_BORDER),
                    StrokeKind::Inside,
                );
            }
            if *checked {
                painter.add(egui::Shape::line(
                    vec![mark.left_center(), mark.center_bottom(), mark.right_top()],
                    Stroke::new(2.0_f32, CHECKBOX_MARK),
                ));
            }
            if response.has_focus() {
                painter.rect_stroke(
                    icon.expand(2.0),
                    CornerRadius::same(3),
                    FOCUS_STROKE,
                    StrokeKind::Outside,
                );
            }
            let text_pos = egui::pos2(
                rect.left() + text_offset,
                rect.center().y - text.size().y * 0.5,
            );
            painter.galley(text_pos, text, BUTTON_TEXT);
        }
        response
    }
}

pub(super) const FILER_HDR_ACTIVE: Color32 = Color32::from_rgb(18, 56, 114);
pub(super) const FILER_HDR_INACTIVE: Color32 = Color32::from_rgb(11, 32, 72);
pub(super) const FILER_COL_HDR: Color32 = Color32::from_rgb(9, 26, 60);
pub(super) const FILER_ROW_CURSOR_ACTIVE: Color32 = Color32::from_rgb(28, 82, 156);
pub(super) const FILER_ROW_CURSOR_INACTIVE: Color32 = Color32::from_rgb(16, 44, 92);
pub(super) const FILER_ROW_MARKED: Color32 = Color32::from_rgb(62, 54, 18);
pub(super) const FILER_ROW_MARKED_CURSOR: Color32 = Color32::from_rgb(88, 76, 24);

pub(super) const TEXT_WHITE: Color32 = Color32::from_rgb(234, 244, 255);
pub(super) const TEXT_CYAN: Color32 = Color32::from_rgb(112, 232, 255);
pub(super) const TEXT_DIM_CYAN: Color32 = Color32::from_rgb(88, 146, 204);
pub(super) const TEXT_CR_MARK: Color32 = Color32::from_rgb(56, 110, 168);
pub(super) const TEXT_EOF: Color32 = Color32::from_rgb(76, 178, 224);
pub(super) const TEXT_AMBER: Color32 = Color32::from_rgb(255, 220, 96);

// --- シンタックスハイライト（濃紺の地に映える 5 色） ---
pub(super) const HL_KEYWORD: Color32 = Color32::from_rgb(255, 122, 158);
pub(super) const HL_STRING: Color32 = Color32::from_rgb(158, 206, 106);
pub(super) const HL_COMMENT: Color32 = Color32::from_rgb(110, 138, 168);
pub(super) const HL_NUMBER: Color32 = Color32::from_rgb(255, 198, 109);
pub(super) const HL_TYPE: Color32 = Color32::from_rgb(130, 220, 255);

/// ハイライトの種類に対応する文字色。
pub(super) fn highlight_color(kind: vz_core::highlight::HighlightKind) -> Color32 {
    use vz_core::highlight::HighlightKind;
    match kind {
        HighlightKind::Keyword => HL_KEYWORD,
        HighlightKind::String => HL_STRING,
        HighlightKind::Comment => HL_COMMENT,
        HighlightKind::Number => HL_NUMBER,
        HighlightKind::Type => HL_TYPE,
    }
}

pub(super) const CURSOR_FILL: Color32 = Color32::from_rgba_premultiplied(80, 220, 255, 110);
pub(super) const CURSOR_BAR: Color32 = Color32::from_rgb(120, 244, 255);
/// 範囲選択の背景色
pub(super) const SELECTION_BG: Color32 = Color32::from_rgb(38, 108, 190);
/// 検索語のハイライトの背景色（#FFF176）
pub(super) const SEARCH_HIT_BG: Color32 = Color32::from_rgb(255, 241, 118);
pub(super) const SEARCH_HIT_FG: Color32 = BG_NAVY;
pub(super) const PREEDIT_BG: Color32 = Color32::from_rgb(28, 72, 134);
pub(super) const PREEDIT_FG: Color32 = Color32::from_rgb(255, 246, 160);
pub(super) const PREEDIT_UNDERLINE: Color32 = Color32::from_rgb(112, 236, 255);

pub(super) const MENU_BAR_BG: Color32 = Color32::from_rgb(7, 21, 50);
pub(super) const MENU_BAR_HOVER: Color32 = Color32::from_rgb(20, 56, 114);
pub(super) const MENU_POPUP_BG: Color32 = Color32::from_rgb(10, 30, 70);
pub(super) const MENU_ITEM_HOVER: Color32 = Color32::from_rgb(26, 74, 146);
pub(super) const MENU_TEXT_DISABLED: Color32 = Color32::from_rgb(74, 108, 152);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkbox_click_draws_the_checked_fill_and_mark_in_the_same_frame() {
        let ctx = egui::Context::default();
        let mut checked = false;
        let mut rect = egui::Rect::NOTHING;
        let initial = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                rect = ui.add(themed_checkbox(&mut checked, "チェック")).rect;
            });
        });
        assert!(initial.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == CHECKBOX_BG)
        }));

        let pos = rect.center();
        let frame = ctx.run(
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add(themed_checkbox(&mut checked, "チェック"));
                });
            },
        );
        assert!(checked);
        assert!(frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == CHECKBOX_CHECKED)
        }));
        assert!(frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Path(path)
                if matches!(path.stroke.color, egui::epaint::ColorMode::Solid(color) if color == CHECKBOX_MARK))
        }));
    }
}
