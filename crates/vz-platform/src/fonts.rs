//! 日本語フォントの候補（ファイルのパスと TTC の番号）。画面（vz-ui の `fonts`）と印刷で共用する。

use std::path::{Path, PathBuf};

/// 見つかった日本語フォントの候補を優先順に返す（等幅を先に。重複なし）。
/// 呼び出し側は最初に使えた 1 件を選ぶので、Linux の fc-match は必要になった分だけ順に起動する。
pub fn japanese_font_candidates() -> impl Iterator<Item = (PathBuf, u32)> {
    #[cfg(not(any(windows, target_os = "macos")))]
    let queried = [
        "Noto Sans Mono CJK JP",
        "IPAGothic",
        "VL Gothic",
        "TakaoGothic",
        "Noto Sans CJK JP",
        "monospace:lang=ja",
        "sans-serif:lang=ja",
    ]
    .into_iter()
    .filter_map(query_fc_match)
    .filter(|cand| looks_japanese(&cand.0));
    #[cfg(any(windows, target_os = "macos"))]
    let queried = std::iter::empty::<(PathBuf, u32)>();
    let fallbacks = static_font_fallbacks()
        .into_iter()
        .filter(|cand| cand.0.exists());
    let mut seen: Vec<(PathBuf, u32)> = Vec::new();
    queried.chain(fallbacks).filter(move |cand| {
        if seen.contains(cand) {
            return false;
        }
        seen.push(cand.clone());
        true
    })
}

/// fontconfig（`fc-match`）でパターンに合うフォントのファイルと TTC の番号を得る。
#[cfg(not(any(windows, target_os = "macos")))]
fn query_fc_match(pattern: &str) -> Option<(PathBuf, u32)> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}\n", pattern])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let path = PathBuf::from(lines.next()?.trim());
    let index = lines
        .next()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if path.as_os_str().is_empty() || !path.exists() {
        return None;
    }
    Some((path, index))
}

/// パターンに合わないとき fc-match が返す日本語以外のフォントを除く。
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn looks_japanese(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase();
    [
        "cjk", "ipa", "vl-", "takao", "japanese", "noto", "droid", "wqy", "unifont", "hiragino",
        "mplus", "biz", "hackgen", "udev", "plemol",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

/// OS ごとの日本語フォント候補（優先順）。等幅フォントを先に並べる。
fn static_font_fallbacks() -> Vec<(PathBuf, u32)> {
    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:/Windows"));
        let mut dirs = vec![windir.join("Fonts")];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
        let mut v = Vec::new();
        for dir in &dirs {
            for (file, index) in [
                ("BIZ-UDGothicR.ttc", 0), // BIZ UDゴシック（等幅）
                ("HackGen-Regular.ttf", 0),
                ("PlemolJP-Regular.ttf", 0),
                ("msgothic.ttc", 0), // MS ゴシック（等幅）
                ("YuGothM.ttc", 0),
                ("meiryo.ttc", 0),
            ] {
                v.push((dir.join(file), index));
            }
        }
        v
    }
    #[cfg(target_os = "macos")]
    {
        [
            ("/Library/Fonts/Osaka.ttf", 0),
            ("/System/Library/Fonts/Supplemental/Osaka.ttf", 0),
            ("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
        ]
        .iter()
        .map(|&(p, i)| (PathBuf::from(p), i))
        .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        [
            ("/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf", 0),
            (
                "/usr/share/fonts/truetype/vlgothic/VL-Gothic-Regular.ttf",
                0,
            ),
            ("/usr/share/fonts/truetype/takao-gothic/TakaoGothic.ttf", 0),
            ("/usr/share/fonts/truetype/fonts-japanese-gothic.ttf", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 5),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 5),
            (
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                0,
            ),
        ]
        .iter()
        .map(|&(p, i)| (PathBuf::from(p), i))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_exist_and_are_unique() {
        let all: Vec<_> = japanese_font_candidates().collect();
        for (i, cand) in all.iter().enumerate() {
            assert!(cand.0.exists(), "{}", cand.0.display());
            assert!(!all[..i].contains(cand), "重複: {}", cand.0.display());
        }
        // 先頭だけ取り出しても、全件の先頭と同じ候補になる
        assert_eq!(japanese_font_candidates().next(), all.first().cloned());
    }
}
