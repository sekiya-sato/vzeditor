use std::{
    hint::black_box,
    ops::Range,
    time::{Duration, Instant},
};
use vz_core::{buffer::TextBuffer, highlight::HighlightCache};

fn measure(label: &str, cache: &mut HighlightCache, buffer: &TextBuffer, rows: Range<usize>) {
    let mut slices = 0;
    let mut max_slice = Duration::ZERO;
    let started = Instant::now();
    loop {
        let start = Instant::now();
        let more = cache.advance(black_box(buffer), rows.clone());
        max_slice = max_slice.max(start.elapsed());
        slices += 1;
        if !more {
            break;
        }
        // GUI ではこの間に入力や描画を処理する。初回の構文定義は別スレッドで準備する。
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!black_box(cache.spans(rows.end - 1)).is_empty());
    println!(
        "{label}: total={:?}, max_slice={max_slice:?}, slices={slices}",
        started.elapsed()
    );
}

fn main() {
    let mut buffer = TextBuffer::from_lines(vec![
        "    let value: Option<u32> = Some(42); // comment".into();
        100_000
    ]);
    buffer.file_path = Some("sample.rs".into());
    let mut cache = HighlightCache::default();
    measure("initial viewport", &mut cache, &buffer, 0..50);
    measure("cold jump to end", &mut cache, &buffer, 99_950..100_000);
    measure("cached end", &mut cache, &buffer, 99_950..100_000);
    buffer.set_cursor(0, 0);
    buffer.insert_text("/*");
    measure("first-line edit", &mut cache, &buffer, 99_950..100_000);
    assert_eq!(
        cache.spans(99_999)[0].kind,
        vz_core::highlight::HighlightKind::Comment
    );
    buffer.set_cursor(99_999, 0);
    buffer.insert_text("*/ ");
    measure("last-line edit", &mut cache, &buffer, 99_950..100_000);
}
