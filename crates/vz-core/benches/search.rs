//! エディターの検索・置換の速さを測る（`cargo bench -p vz-core --bench search`）。
//! 約 60MB・100 万行の文書で、見つからない検索・行マーク・すべて置換を測る。

use std::time::{Duration, Instant};
use vz_core::buffer::TextBuffer;
use vz_core::search::{SearchOptions, SearchPattern};

fn best(mut f: impl FnMut() -> usize) -> (usize, Duration) {
    let mut best = Duration::MAX;
    let mut n = 0;
    for _ in 0..3 {
        let start = Instant::now();
        n = f();
        best = best.min(start.elapsed());
    }
    (n, best)
}

fn main() {
    let lines: Vec<String> = (0..1_000_000)
        .map(|i| {
            if i % 10 == 0 {
                format!("    let value_{i} = compute(input, &mut state); // 猫を数える")
            } else {
                format!("    let value_{i} = other(input, &mut state); // 計算する")
            }
        })
        .collect();
    let options = SearchOptions::default();
    let regex = SearchOptions {
        regex: true,
        ..Default::default()
    };
    let missing = SearchPattern::new("XyzzyNotFound", &options).unwrap();
    let cat = SearchPattern::new("猫", &options).unwrap();
    let call = SearchPattern::new(r"compute\((\w+)", &regex).unwrap();

    let mut buf = TextBuffer::from_lines(lines.clone());
    let (_, t) = best(|| usize::from(missing.find(&buf, false, true).is_some()));
    println!("find (not found, wrap)      {t:?}");
    let (n, t) = best(|| missing.matching_lines(buf.text_lines()).len());
    println!("marks (0 lines)             {t:?} {n}");
    let (n, t) = best(|| cat.matching_lines(buf.text_lines()).len());
    println!("marks (100k lines)          {t:?} {n}");
    let (n, t) = best(|| missing.replace_all(&mut buf, None, "x"));
    println!("replace_all (0 hits)        {t:?} {n}");
    let one = SearchPattern::new("value_500000 ", &options).unwrap();
    let (n, t) = best(|| {
        buf = TextBuffer::from_lines(lines.clone());
        let start = Instant::now();
        let n = one.replace_all(&mut buf, None, "value_x ");
        println!("  replace_all 1 hit          {:?}", start.elapsed());
        n
    });
    println!("replace_all 1 hit (incl. setup) {t:?} {n}");
    let (n, t) = best(|| {
        buf = TextBuffer::from_lines(lines.clone());
        let start = Instant::now();
        let n = cat.replace_all(&mut buf, None, "犬");
        println!("  replace_all literal        {:?}", start.elapsed());
        n
    });
    println!("replace_all literal (incl. setup) {t:?} {n}");
    let (n, t) = best(|| {
        buf = TextBuffer::from_lines(lines.clone());
        let start = Instant::now();
        let n = call.replace_all(&mut buf, None, "calc($1");
        println!("  replace_all captures       {:?}", start.elapsed());
        n
    });
    println!("replace_all captures (incl. setup) {t:?} {n}");

    // 改行をまたぐ検索を、本文を変えずに 10 回続けて次へ進める（F3 の連打）
    let multiline = SearchOptions {
        multiline: true,
        ..Default::default()
    };
    let across = SearchPattern::new("数える\n", &multiline).unwrap();
    buf = TextBuffer::from_lines(lines.clone());
    let (n, t) = best(|| {
        buf.set_cursor(0, 0);
        let mut hits = 0;
        for _ in 0..10 {
            if let Some((_, end)) = across.find(&buf, false, false) {
                buf.set_cursor(end.0, end.1);
                hits += 1;
            }
        }
        hits
    });
    println!("multiline find x10          {t:?} {n}");
}
