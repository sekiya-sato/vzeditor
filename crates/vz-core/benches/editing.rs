//! 複数行の貼り付け・表示幅の計算・フォルダ一覧の速さを測る（`cargo bench -p vz-core --bench editing`）。

use std::hint::black_box;
use std::time::{Duration, Instant};
use vz_core::buffer::{char_display_width, TextBuffer};
use vz_core::filer::FilerPane;
use vz_core::project::ProjectTree;

fn best(mut f: impl FnMut() -> Duration) -> Duration {
    (0..3).map(|_| f()).min().unwrap_or_default()
}

fn main() {
    let lines = |n: usize| -> Vec<String> {
        (0..n)
            .map(|i| format!("    let value_{i} = other(input, &mut state); // 計算する"))
            .collect()
    };
    for (doc, paste) in [(1_000, 10_000), (100_000, 10_000), (1_000_000, 1_000)] {
        let text = lines(paste).join("\n");
        let mut buf = TextBuffer::from_lines(lines(doc));
        let t = best(|| {
            buf.set_cursor(0, 4);
            let start = Instant::now();
            buf.insert_text(&text);
            let t = start.elapsed();
            buf.undo();
            t
        });
        println!("paste {paste} lines into {doc} lines  {t:?}");
    }

    let source = lines(1_000_000);
    let t = best(|| {
        let start = Instant::now();
        let sum: usize = source
            .iter()
            .flat_map(|l| l.chars())
            .map(char_display_width)
            .sum();
        black_box(sum);
        start.elapsed()
    });
    println!("display width of 1M lines  {t:?}");

    let dir = std::env::temp_dir().join(format!("vz_bench_editing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..5_000 {
        std::fs::write(dir.join(format!("File_{i}.txt")), "x").unwrap();
    }
    let mut pane = FilerPane::new(dir.clone());
    let t = best(|| {
        let start = Instant::now();
        pane.refresh().unwrap();
        start.elapsed()
    });
    println!("filer refresh (5000 files)  {t:?}");
    let t = best(|| {
        let start = Instant::now();
        black_box(ProjectTree::new(dir.clone()).unwrap());
        start.elapsed()
    });
    println!("project tree (5000 files)  {t:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
