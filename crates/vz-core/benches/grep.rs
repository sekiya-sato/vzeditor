//! Grep の速さを測る（`cargo bench -p vz-core --bench grep`）。
//! 引数でフォルダーを渡すとそこを、省略すると一時フォルダーに作った約 200MB のファイル群を調べる。

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use vz_core::grep::{self, GrepOptions, GrepOutput};
use vz_core::search::{SearchOptions, SearchPattern};

fn main() {
    let arg = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let generated = std::env::temp_dir().join(format!("vz-bench-grep-{}", std::process::id()));
    let root = match &arg {
        Some(dir) => Path::new(dir).to_path_buf(),
        None => {
            make_corpus(&generated);
            generated.clone()
        }
    };
    for (query, output) in [
        ("XyzzyNotFound", GrepOutput::Line),
        ("fn [a-z_]+ompute", GrepOutput::Line),
        ("猫", GrepOutput::Match),
    ] {
        let options = GrepOptions {
            root: root.clone(),
            recursive: true,
            include: grep::file_patterns("*").unwrap(),
            exclude_files: grep::file_patterns("").unwrap(),
            exclude_dirs: grep::file_patterns(".git;target").unwrap(),
            output,
            first_only: false,
        };
        let search = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let pattern = SearchPattern::new(query, &search).unwrap();
        let cancel = AtomicBool::new(false);
        // 1 回目でファイルをキャッシュに載せ、2 回目以降の最短を記録する
        grep::grep(&pattern, &options, &cancel);
        let mut best = None;
        let mut hits = 0;
        for _ in 0..3 {
            let start = Instant::now();
            hits = grep::grep(&pattern, &options, &cancel).hits.len();
            let elapsed = start.elapsed();
            best = Some(best.map_or(elapsed, |b: std::time::Duration| b.min(elapsed)));
        }
        println!("{query:<20} hits={hits:<5} {:?}", best.unwrap());
    }
    if arg.is_none() {
        let _ = std::fs::remove_dir_all(&generated);
    }
}

/// 約 64KB のファイルを 50 フォルダー × 64 個（約 200MB）作る。一致はまれにしか入れない。
fn make_corpus(root: &Path) {
    let mut text = String::new();
    let mut i = 0;
    while text.len() < 64 << 10 {
        text.push_str(&format!(
            "    let value_{i} = compute_{i}(input, &mut state); // 計算する\n"
        ));
        i += 1;
    }
    for dir in 0..50 {
        let dir_path = root.join(format!("d{dir:02}"));
        std::fs::create_dir_all(&dir_path).unwrap();
        for file in 0..64 {
            let mut body = text.clone();
            if file % 16 == 0 {
                body.push_str("fn recompute() {} // 猫\n");
            }
            std::fs::write(dir_path.join(format!("f{file:02}.rs")), body).unwrap();
        }
    }
}
