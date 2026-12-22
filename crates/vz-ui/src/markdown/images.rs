//! Markdown ビューの画像。画像だけの段落にあるローカルの画像（PNG・BMP）を別スレッドで
//! 読み、テクスチャにして持つ。読めない画像（Web 上・未対応の形式・見つからない）は文字で表示する。

use super::MdInline;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// 持つ画像の幅・高さの上限（画素）。大きい画像は縦横比を保って縮める
const MAX_IMAGE_SIDE: u32 = 2048;

enum ImageState {
    Loading,
    Ready(TextureHandle),
    Failed,
}

type Loaded = (PathBuf, Option<ColorImage>);

/// 読み込んだ画像（バッファごと）。画像ファイルのパスで引く。
pub struct MdImageCache {
    /// 相対パスの基準にする Markdown ファイル
    base: Option<PathBuf>,
    entries: HashMap<PathBuf, ImageState>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
}

impl Default for MdImageCache {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            base: None,
            entries: HashMap::new(),
            tx,
            rx,
        }
    }
}

impl MdImageCache {
    /// 相対パスの基準のファイルを設定する。変わったら読み込んだ画像を捨てる。
    pub fn set_base(&mut self, base: Option<&Path>) {
        if self.base.as_deref() != base {
            self.base = base.map(Path::to_path_buf);
            self.entries.clear();
        }
    }

    /// 読み終わった画像をテクスチャにする。新しく表示できる画像があれば true。
    pub(super) fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        while let Ok((path, image)) = self.rx.try_recv() {
            // 基準が変わって捨てた画像は無視する
            let Some(entry) = self.entries.get_mut(&path) else {
                continue;
            };
            *entry = match image {
                Some(image) => {
                    let name = path.to_string_lossy();
                    ImageState::Ready(ctx.load_texture(name, image, TextureOptions::LINEAR))
                }
                None => ImageState::Failed,
            };
            changed = true;
        }
        changed
    }

    /// url の画像のテクスチャ。まだ読んでいなければ読み始め、読み終わるまでと
    /// 表示できない画像は None。
    pub(super) fn texture(&mut self, ctx: &egui::Context, url: &str) -> Option<&TextureHandle> {
        let path = image_path(self.base.as_deref(), url)?;
        let state = self.entries.entry(path).or_insert_with_key(|path| {
            let path = path.clone();
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let image = decode_image(&path);
                // 受け取る側（バッファ）が閉じていれば送れなくてよい
                let _ = tx.send((path, image));
                ctx.request_repaint();
            });
            ImageState::Loading
        });
        match state {
            ImageState::Ready(texture) => Some(texture),
            ImageState::Loading | ImageState::Failed => None,
        }
    }
}

/// 画像だけ（空白と改行は除く）の段落なら、その画像の (代替テキスト, URL)。
pub(super) fn image_only(inlines: &[MdInline]) -> Option<Vec<(&str, &str)>> {
    let mut images = Vec::new();
    for node in inlines {
        match node {
            MdInline::Image { alt, url } => images.push((alt.as_str(), url.as_str())),
            MdInline::Text(text) if text.trim().is_empty() => {}
            MdInline::LineBreak => {}
            _ => return None,
        }
    }
    (!images.is_empty()).then_some(images)
}

/// 表示できる画像（ローカルで、読める形式の拡張子）ならそのパス。
pub(super) fn image_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let path = local_file_path(base, url)?;
    image::ImageFormat::from_path(&path)
        .is_ok_and(|format| format.reading_enabled())
        .then_some(path)
}

/// 画像ファイルを読み、大きければ縮める。読めなければ None。
pub(super) fn decode_image(path: &Path) -> Option<ColorImage> {
    let mut image = image::open(path).ok()?;
    if image.width() > MAX_IMAGE_SIDE || image.height() > MAX_IMAGE_SIDE {
        image = image.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE);
    }
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Markdown のリンク先がローカルのファイルならそのパスを返す。相対パスは `base`
/// （リンク元のファイル）のフォルダから解決し、`#見出し`・`?…` と `%XX` を外す。
/// `http:` などファイル以外のスキームや、ページ内リンク（`#…` だけ）は None。
pub(crate) fn local_file_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let end = url.find(['#', '?']).unwrap_or(url.len());
    let mut target = &url[..end];
    if let Some(rest) = target
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("file://"))
        .map(|_| &target[7..])
    {
        // file:///C:/x.md → C:/x.md、file:///home/x.md → /home/x.md
        let drive = rest.as_bytes().get(2) == Some(&b':') && rest.starts_with('/');
        target = if drive { &rest[1..] } else { rest };
    } else if let Some((scheme, _)) = target.split_once(':') {
        // C:\x.md のドライブ名（1 文字）はスキームではない
        let is_scheme = scheme.len() > 1
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if is_scheme {
            return None;
        }
    }
    if target.is_empty() {
        return None;
    }
    let path = PathBuf::from(percent_decode(target));
    match base.and_then(Path::parent) {
        Some(dir) if path.is_relative() => Some(dir.join(path)),
        _ => Some(path),
    }
}

/// `%XX` を元のバイトに戻す（UTF-8 として解釈し、不正なら置換文字）。
pub(super) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .filter(|_| bytes[i] == b'%')
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(b) = hex {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(alt: &str, url: &str) -> MdInline {
        MdInline::Image {
            alt: alt.into(),
            url: url.into(),
        }
    }

    #[test]
    fn image_only_accepts_paragraphs_of_images() {
        let inlines = vec![
            image("画面", "a.png"),
            MdInline::Text(" ".into()),
            MdInline::LineBreak,
            image("", "b.bmp"),
        ];
        assert_eq!(
            image_only(&inlines),
            Some(vec![("画面", "a.png"), ("", "b.bmp")])
        );
        let mixed = vec![MdInline::Text("説明 ".into()), image("画面", "a.png")];
        assert_eq!(image_only(&mixed), None);
        assert_eq!(image_only(&[MdInline::Text("  ".into())]), None);
    }

    #[test]
    fn image_path_resolves_local_supported_images() {
        let base = Path::new("/doc/README.md");
        assert_eq!(
            image_path(Some(base), "docs/screen%20shot.PNG"),
            Some(PathBuf::from("/doc").join("docs/screen shot.PNG"))
        );
        assert_eq!(
            image_path(None, "file:///C:/x/y.bmp"),
            Some(PathBuf::from("C:/x/y.bmp"))
        );
        assert_eq!(image_path(Some(base), "https://example.com/a.png"), None);
        // 読めない形式・拡張子なしは文字で表示する
        assert_eq!(image_path(Some(base), "a.svg"), None);
        assert_eq!(image_path(Some(base), "a.jpg"), None);
        assert_eq!(image_path(Some(base), "a"), None);
    }

    #[test]
    fn decode_image_reads_and_shrinks_large_images() {
        let dir = std::env::temp_dir().join(format!("vz_md_image_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.png");
        let large = dir.join("large.png");
        let broken = dir.join("broken.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
            .save(&small)
            .unwrap();
        image::RgbaImage::new(MAX_IMAGE_SIDE * 2, 8)
            .save(&large)
            .unwrap();
        std::fs::write(&broken, b"not a png").unwrap();

        let decoded = decode_image(&small).map(|i| i.size);
        let shrunk = decode_image(&large).map(|i| i.size);
        let failed = decode_image(&broken).is_none();
        let missing = decode_image(&dir.join("missing.png")).is_none();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(decoded, Some([3, 2]));
        assert_eq!(shrunk, Some([MAX_IMAGE_SIDE as usize, 4]));
        assert!(failed);
        assert!(missing);
    }
}
