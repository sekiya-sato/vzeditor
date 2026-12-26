//! 設定（背景・文字の不透明度、最前面固定、フォントサイズ、折り返し、印刷、ウィンドウの位置とサイズ）の保存と読み込み。
//!
//! 保存先:
//! - Windows: `%APPDATA%\vzeditor\settings.ini`
//! - macOS:   `~/Library/Application Support/vzeditor/settings.ini`
//! - Linux:   `$XDG_CONFIG_HOME/vzeditor/settings.ini`（未設定時 `~/.config`）

use std::io::Write;
use std::path::{Path, PathBuf};

/// 前回のウィンドウの位置とサイズ（前回のモニターで起動するため）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowGeometry {
    /// 外枠の左上（物理ピクセル。複数モニターの仮想画面座標）
    pub x: i32,
    pub y: i32,
    /// 内側のサイズ（論理ピクセル = egui のポイント）
    pub width: f32,
    pub height: f32,
    /// 保存時のモニターの拡大率（1.0 = 100%）
    pub scale: f32,
    /// 最大化していた（位置とサイズは元に戻したときのもの）
    pub maximized: bool,
}

/// プロジェクトモードの AI セッション表示（F4）で開く agentsview の既定の URL。
pub const DEFAULT_AGENTS_VIEW_URL: &str = "http://127.0.0.1:8080/sessions";

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub opacity: u8,
    pub text_opacity: u8,
    pub always_on_top: bool,
    pub font_size: f32,
    /// 長い行を折り返して表示する
    pub word_wrap: bool,
    /// 改行で行頭のタブ・半角スペースを引き継ぐ（既定オン）
    pub auto_indent: bool,
    /// 未保存の編集内容を定期的にバックアップする（既定オン。settings.ini でだけ変える）
    pub auto_backup: bool,
    /// 行番号を表示する（既定オン）
    pub line_numbers: bool,
    /// 全角スペース・タブの印を表示する（既定オン）
    pub show_whitespace: bool,
    pub syntax_highlight: bool,
    /// Markdown ビューの目次を表示する
    pub markdown_toc: bool,
    /// 印刷の用紙を横向きにする（false = A4 縦）
    pub print_landscape: bool,
    /// 印刷の本文の文字サイズ（ポイント。範囲は vz_print で収める）
    pub print_font_size: u8,
    /// 印刷のヘッダーにページ番号を出す
    pub print_page_numbers: bool,
    /// 印刷のヘッダーにファイル名と印刷日時を出す
    pub print_header: bool,
    /// 前回のウィンドウの位置とサイズ（未保存なら None = OS の既定位置）
    pub window: Option<WindowGeometry>,
    /// AI セッション表示（F4）で開く URL（プロジェクトの絞り込みはここに付ける）
    pub agents_view_url: String,
    /// AI セッション表示の高さ（論理ピクセル）
    pub agents_panel_height: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            opacity: 100,
            text_opacity: 100,
            always_on_top: false,
            font_size: 16.0,
            word_wrap: false,
            auto_indent: true,
            auto_backup: true,
            line_numbers: true,
            show_whitespace: true,
            syntax_highlight: true,
            markdown_toc: false,
            print_landscape: false,
            print_font_size: 10,
            print_page_numbers: true,
            print_header: true,
            window: None,
            agents_view_url: DEFAULT_AGENTS_VIEW_URL.to_string(),
            agents_panel_height: 300.0,
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let (mut wx, mut wy, mut ww, mut wh) = (None, None, None, None);
        let mut wscale = 1.0_f32;
        let mut wmax = false;
        let finite = |v: &str| v.parse::<f32>().ok().filter(|v| v.is_finite());
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "opacity" => s.opacity = value.parse().unwrap_or(s.opacity),
                "text_opacity" => s.text_opacity = value.parse().unwrap_or(s.text_opacity),
                "always_on_top" => s.always_on_top = value == "true",
                "word_wrap" => s.word_wrap = value == "true",
                "auto_indent" => s.auto_indent = value != "false",
                "auto_backup" => s.auto_backup = value != "false",
                "line_numbers" => s.line_numbers = value != "false",
                "show_whitespace" => s.show_whitespace = value != "false",
                "syntax_highlight" => s.syntax_highlight = value != "false",
                "markdown_toc" => s.markdown_toc = value == "true",
                "font_size" => s.font_size = finite(value).unwrap_or(s.font_size),
                "print_orientation" => s.print_landscape = value == "landscape",
                "print_font_size" => s.print_font_size = value.parse().unwrap_or(s.print_font_size),
                "print_page_numbers" => s.print_page_numbers = value != "false",
                "print_header" => s.print_header = value != "false",
                "window_x" => wx = value.parse::<i32>().ok(),
                "window_y" => wy = value.parse::<i32>().ok(),
                "window_width" => ww = finite(value).filter(|v| *v > 0.0),
                "window_height" => wh = finite(value).filter(|v| *v > 0.0),
                "window_scale" => wscale = finite(value).filter(|v| *v > 0.0).unwrap_or(wscale),
                "window_maximized" => wmax = value == "true",
                "agents_view_url" if !value.is_empty() => s.agents_view_url = value.to_string(),
                "agents_panel_height" => {
                    s.agents_panel_height = finite(value)
                        .filter(|v| *v > 0.0)
                        .unwrap_or(s.agents_panel_height)
                }
                _ => {}
            }
        }
        if let (Some(x), Some(y), Some(width), Some(height)) = (wx, wy, ww, wh) {
            s.window = Some(WindowGeometry {
                x,
                y,
                width,
                height,
                scale: wscale,
                maximized: wmax,
            });
        }
        s
    }

    pub fn serialize(&self) -> String {
        let mut text = format!(
            "opacity={}\ntext_opacity={}\nalways_on_top={}\nfont_size={}\nword_wrap={}\nauto_indent={}\nauto_backup={}\nline_numbers={}\nshow_whitespace={}\nsyntax_highlight={}\nmarkdown_toc={}\n",
            self.opacity,
            self.text_opacity,
            self.always_on_top,
            self.font_size,
            self.word_wrap,
            self.auto_indent,
            self.auto_backup,
            self.line_numbers,
            self.show_whitespace,
            self.syntax_highlight,
            self.markdown_toc
        );
        text.push_str(&format!(
            "print_orientation={}\nprint_font_size={}\nprint_page_numbers={}\nprint_header={}\n",
            if self.print_landscape {
                "landscape"
            } else {
                "portrait"
            },
            self.print_font_size,
            self.print_page_numbers,
            self.print_header
        ));
        text.push_str(&format!(
            "agents_view_url={}\nagents_panel_height={}\n",
            self.agents_view_url, self.agents_panel_height
        ));
        if let Some(w) = &self.window {
            text.push_str(&format!(
                "window_x={}
window_y={}
window_width={}
window_height={}
window_scale={}
window_maximized={}
",
                w.x, w.y, w.width, w.height, w.scale, w.maximized
            ));
        }
        text
    }

    pub fn load() -> Self {
        config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = config_path() else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_whole(&path, &self.serialize())
    }
}

/// 別の VZ が書きかけの内容を読まないよう、一時ファイルに書いてから置き換える。
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    // シンボリックリンクなら、リンクを残して実体を置き換える
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target.parent().unwrap_or(Path::new("."));
    let replaced = tempfile::NamedTempFile::new_in(dir).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(&target).map_err(|e| e.error)
    });
    match replaced {
        Ok(_) => Ok(()),
        // 置き換えられない（ほかのプログラムが開いているなど）ときは、直接書く
        Err(_) => std::fs::write(target, text),
    }
}

fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(PathBuf::from)
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }
}

/// vz の設定フォルダ（`settings.ini` を置く場所）。
pub fn app_dir() -> Option<PathBuf> {
    config_dir().map(|d| d.join("vzeditor"))
}

pub fn config_path() -> Option<PathBuf> {
    app_dir().map(|d| d.join("settings.ini"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_write_whole_replaces_the_file_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        for text in [
            "opacity=70
",
            "x
",
        ] {
            write_whole(&path, text).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn test_settings_roundtrip() {
        let s = Settings {
            opacity: 70,
            text_opacity: 60,
            always_on_top: true,
            font_size: 20.0,
            word_wrap: true,
            auto_indent: false,
            auto_backup: false,
            line_numbers: false,
            show_whitespace: false,
            syntax_highlight: false,
            markdown_toc: true,
            print_landscape: true,
            print_font_size: 12,
            print_page_numbers: false,
            print_header: false,
            window: Some(WindowGeometry {
                x: -1920,
                y: 120,
                width: 900.5,
                height: 600.0,
                scale: 1.5,
                maximized: true,
            }),
            agents_view_url: "http://localhost:9000/sessions?a=1".to_string(),
            agents_panel_height: 240.5,
        };
        assert_eq!(Settings::parse(&s.serialize()), s);
        assert!(Settings::parse("line_numbers=false").syntax_highlight);
        assert!(Settings::parse("line_numbers=false").show_whitespace);
        assert!(!Settings::parse("line_numbers=false").markdown_toc);
        let no_window = Settings {
            window: None,
            ..s.clone()
        };
        assert_eq!(Settings::parse(&no_window.serialize()), no_window);
    }

    #[test]
    fn test_settings_window_needs_all_values() {
        // 位置かサイズが欠けていれば復元しない
        let s = Settings::parse(
            "window_x=10
window_y=20
window_width=800
",
        );
        assert_eq!(s.window, None);
        let s = Settings::parse(
            "window_x=10
window_y=20
window_width=800
window_height=0
",
        );
        assert_eq!(s.window, None);
        // 拡大率が無ければ 1.0
        let s = Settings::parse(
            "window_x=10
window_y=-5
window_width=800
window_height=500
",
        );
        let w = s.window.unwrap();
        assert_eq!((w.x, w.y, w.scale, w.maximized), (10, -5, 1.0, false));
    }

    #[test]
    fn test_settings_parse_ignores_garbage() {
        let s = Settings::parse("opacity=abc\nfoo=bar\nkey_scheme=vz\nalways_on_top=true\n");
        assert_eq!(s.opacity, 100);
        assert_eq!(s.text_opacity, 100);
        assert!(s.always_on_top);
        assert_eq!(s.font_size, 16.0);
        assert!(!s.word_wrap);
        // 自動インデントは既定オン
        assert!(s.auto_indent);
        // 行番号は既定で表示
        assert!(s.line_numbers);
        // 印刷は A4 縦・10pt・ページ番号とヘッダーあり
        assert!(!s.print_landscape);
        assert_eq!(s.print_font_size, 10);
        assert!(s.print_page_numbers);
        assert!(s.print_header);
        assert_eq!(s.window, None);
        // AI セッション表示は agentsview の既定の URL
        assert_eq!(s.agents_view_url, DEFAULT_AGENTS_VIEW_URL);
        assert_eq!(s.agents_panel_height, 300.0);
        // 空の URL・不正な高さは既定のまま
        let s = Settings::parse("agents_view_url=\nagents_panel_height=-1\n");
        assert_eq!(s.agents_view_url, DEFAULT_AGENTS_VIEW_URL);
        assert_eq!(s.agents_panel_height, 300.0);
    }
}
