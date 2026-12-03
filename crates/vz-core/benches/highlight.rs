//! シンタックスハイライトの速さを測る（`cargo bench -p vz-core --bench highlight`）。
//! 約 10 万行の Rust ファイルで、表示範囲だけの解析であることを確認する。

use std::time::{Duration, Instant};
use vz_core::highlight::{HighlightCache, HighlightLanguage};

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

/// 1 回だけ測る（編集後の取り直しなど、2 回目以降が warm になってしまう場合）。
fn once(mut f: impl FnMut() -> usize) -> (usize, Duration) {
    let start = Instant::now();
    let n = f();
    (n, start.elapsed())
}

fn main() {
    let lines: Vec<String> = (0..100_000)
        .map(|i| {
            if i % 10 == 0 {
                format!("    let value_{i} = compute(input, &mut state); // 猫を数える")
            } else if i % 25 == 0 {
                "    /* ブロックコメントの始まり".to_string()
            } else if i % 25 == 1 {
                "       まだコメントの中 */ let done = true;".to_string()
            } else {
                format!("    let value_{i} = other(input, &mut state); // 計算する")
            }
        })
        .collect();
    let lang = Some(HighlightLanguage::Rust);

    // 初回: 最終行まで解析する（先頭から順に 1 回だけ。表示範囲だけならここが上限）。
    // キャッシュは測るたびに作り直す（2 回目以降は warm になるため）。
    let (n, t) = best(|| {
        let mut cache = HighlightCache::new();
        cache.line_spans(&lines, 1, lang, 99_999).len()
    });
    println!("cold fill to last line (spans {n}) {t:?}");

    // 2 回目: キャッシュ済みの行は解析しない
    let mut cache = HighlightCache::new();
    cache.line_spans(&lines, 1, lang, 99_999);
    let (n, t) = best(|| cache.line_spans(&lines, 1, lang, 99_999).len());
    println!("warm last line (spans {n})          {t:?}");

    // 先頭付近のスクロール（表示範囲 50 行分。あらかじめ 50050 行目まで解析しておく）
    cache.line_spans(&lines, 1, lang, 50_049);
    let (n, t) = best(|| {
        (50_000..50_050)
            .map(|i| cache.line_spans(&lines, 1, lang, i).len())
            .sum::<usize>()
    });
    println!("warm 50 visible lines (spans {n})   {t:?}");

    // 先頭行を編集して最終行を表示: 変わった行から後だけ取り直す（warm-up は測らない）
    let mut edited = lines.clone();
    edited[0] = "/* コメント開始".to_string();
    let mut ts = Vec::new();
    let mut n = 0;
    for _ in 0..3 {
        let mut warm = HighlightCache::new();
        warm.line_spans(&lines, 1, lang, 99_999);
        let (m, t) = once(|| warm.line_spans(&edited, 2, lang, 99_999).len());
        n = m;
        ts.push(t);
    }
    println!(
        "edit line 0, then last line (spans {n}) {:?}",
        ts.iter().min().unwrap()
    );

    // 最終行付近を編集して最終行を表示: 取り直しは末尾だけ
    let mut edited2 = edited.clone();
    edited2[99_999] = "    let last = 42; // 終わり".to_string();
    let mut ts = Vec::new();
    for _ in 0..3 {
        let mut warm = HighlightCache::new();
        warm.line_spans(&edited, 2, lang, 99_999);
        let (m, t) = once(|| warm.line_spans(&edited2, 3, lang, 99_999).len());
        n = m;
        ts.push(t);
    }
    println!(
        "edit last line, then last line (spans {n}) {:?}",
        ts.iter().min().unwrap()
    );

    // 切り分け: syntect の parse_line だけ（スコープ変換・区間生成なし）
    {
        use syntect::parsing::{ParseState, SyntaxSet};
        let ss = SyntaxSet::load_defaults_nonewlines();
        let syntax = ss.find_syntax_by_extension("rs").unwrap();
        let (n, t) = best(|| {
            let mut state = ParseState::new(syntax);
            let mut count = 0;
            for line in &lines {
                count += state.parse_line(line, &ss).unwrap().len();
            }
            count
        });
        println!("parse_line only (ops {n}) {t:?}");
    }
}
