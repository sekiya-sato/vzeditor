use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::{Arc, Once};

/// Load a system Japanese monospace font into egui's font definitions to prevent tofu (missing glyphs).
/// 候補の探索（fontconfig・OS ごとの既定パス）は `vz_platform::fonts` と共用する。
pub fn configure_japanese_fonts(ctx: &egui::Context) -> Option<String> {
    let mut fonts = FontDefinitions::default();
    let mut loaded: Option<String> = None;

    // Loading the single best Japanese monospace font keeps startup instant and RAM minimal.
    for (path, index) in vz_platform::fonts::japanese_font_candidates() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let name = "ja_font".to_string();
        let mut font_data = FontData::from_owned(bytes);
        font_data.index = index;
        fonts.font_data.insert(name.clone(), Arc::new(font_data));
        // Insert the Japanese font at the front of Monospace and Proportional font families.
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.clone());
        }
        loaded = Some(format!("{} (index {index})", path.display()));
        break;
    }

    ctx.set_fonts(fonts);
    loaded
}

/// 曖昧幅の文字のうち、等幅フォントが全角の幅で描くもの。
/// 半角（`M`）の 1.5 倍より広い送り幅を全角とする。フォントに無い文字は代わりに描く字形で測る。
pub fn measure_wide_ambiguous(fonts: &egui::text::Fonts) -> Vec<char> {
    let font = FontId::monospace(16.0);
    let half = fonts.glyph_width(&font, 'M');
    vz_core::buffer::ambiguous_width_chars()
        .filter(|&c| fonts.glyph_width(&font, c) > half * 1.5)
        .collect()
}

/// 曖昧幅の文字を画面のフォントで測り、エディターの桁（折り返し・上下移動）と印刷の升目に反映する。
/// `configure_japanese_fonts` の後、フォントが使えるフレームで呼ぶ。測るのはプロセスで 1 回だけ。
pub fn apply_ambiguous_widths(ctx: &egui::Context) {
    static MEASURED: Once = Once::new();
    MEASURED.call_once(|| {
        let wide = ctx.fonts(measure_wide_ambiguous);
        vz_core::buffer::set_wide_ambiguous(wide.iter().copied());
        vz_print::set_wide_ambiguous(wide);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 日本語フォントでは □※ を全角、é を半角で描くので、測った結果もそうなる
    #[test]
    fn measure_wide_ambiguous_follows_japanese_font() {
        let ctx = egui::Context::default();
        if configure_japanese_fonts(&ctx).is_none() {
            return; // 日本語フォントの無い環境
        }
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let wide = ctx.fonts(measure_wide_ambiguous);
            for c in ['□', '※'] {
                assert!(wide.contains(&c), "{c}");
            }
            assert!(!wide.contains(&'é'));
            assert!(wide.iter().all(|&c| vz_core::buffer::is_ambiguous_width(c)));
        });
    }
}
