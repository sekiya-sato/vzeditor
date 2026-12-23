use std::{
    hint::black_box,
    ops::Range,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};
use vz_core::{
    buffer::TextBuffer,
    highlight::{HighlightCache, HighlightUpdate},
};

fn notified_cache() -> (HighlightCache, mpsc::Receiver<()>) {
    let (sender, wake) = mpsc::channel();
    let mut cache = HighlightCache::default();
    cache.set_waker_once(|| {
        Arc::new(move || {
            let _ = sender.send(());
        })
    });
    (cache, wake)
}

fn measure(
    label: &str,
    cache: &mut HighlightCache,
    buffer: &TextBuffer,
    rows: Range<usize>,
    wake: &mpsc::Receiver<()>,
) {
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
        wake.recv_timeout(Duration::from_secs(30)).unwrap();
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
    let (mut cache, wake) = notified_cache();
    measure("initial viewport", &mut cache, &buffer, 0..50, &wake);
    measure(
        "cold jump to end",
        &mut cache,
        &buffer,
        99_950..100_000,
        &wake,
    );
    measure("cached end", &mut cache, &buffer, 99_950..100_000, &wake);
    buffer.set_cursor(0, 0);
    buffer.insert_text("/*");
    measure(
        "first-line edit",
        &mut cache,
        &buffer,
        99_950..100_000,
        &wake,
    );
    assert_eq!(
        cache.spans(99_999)[0].kind,
        vz_core::highlight::HighlightKind::Comment
    );
    buffer.set_cursor(99_999, 0);
    buffer.insert_text("*/ ");
    measure(
        "last-line edit",
        &mut cache,
        &buffer,
        99_950..100_000,
        &wake,
    );

    let mut varied = TextBuffer::from_lines(
        (0..100_000)
            .map(|row| match row % 5 {
                0 => format!("fn compute_{row}(input: u32) -> Option<u32> {{"),
                1 => format!("    let value: Option<u32> = input.checked_add({row});"),
                2 => "    /* コメント".to_owned(),
                3 => "    続き */".to_owned(),
                _ => "    return value; } // done".to_owned(),
            })
            .collect(),
    );
    varied.file_path = Some("varied.rs".into());
    let (mut cold, cold_wake) = notified_cache();
    measure(
        "varied cold jump to end",
        &mut cold,
        &varied,
        99_950..100_000,
        &cold_wake,
    );
    let (mut warm, warm_wake) = notified_cache();
    loop {
        match warm.advance_frame(&varied, 0..50, false) {
            HighlightUpdate::Idle => break,
            HighlightUpdate::Working => warm_wake.recv_timeout(Duration::from_secs(30)).unwrap(),
            HighlightUpdate::PrefetchAfter(delay) => std::thread::sleep(delay),
        }
    }
    let nearby = 1950..2000;
    let (mut cold, cold_wake) = notified_cache();
    measure(
        "nearby jump without prefetch",
        &mut cold,
        &varied,
        nearby.clone(),
        &cold_wake,
    );
    measure(
        "nearby jump after prefetch",
        &mut warm,
        &varied,
        nearby,
        &warm_wake,
    );

    for (extension, line) in [
        ("yaml", "  item: 'value' # コメント"),
        (
            "sql",
            "SELECT account_id, 'value' FROM accounts WHERE active = 1;",
        ),
        (
            "py",
            "def example(value: int = 42): return value  # コメント",
        ),
        ("xml", "<Item Name=\"猫\" Count=\"42\" />"),
    ] {
        let mut buffer = TextBuffer::from_lines(vec![line.to_owned(); 100_000]);
        buffer.file_path = Some(format!("sample.{extension}").into());
        let (mut cache, wake) = notified_cache();
        measure(
            &format!("{extension} initial viewport"),
            &mut cache,
            &buffer,
            0..50,
            &wake,
        );
        measure(
            &format!("{extension} cold jump to end"),
            &mut cache,
            &buffer,
            99_950..100_000,
            &wake,
        );
        measure(
            &format!("{extension} cached end"),
            &mut cache,
            &buffer,
            99_950..100_000,
            &wake,
        );
    }
}
