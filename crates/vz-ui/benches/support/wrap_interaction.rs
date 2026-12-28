//! 大きな文書の折り返し表示で、全体の行割りと、編集後の作り直しにかかる時間を測る。
//! cargo test --release -p vz-ui wrap_interaction -- --ignored --nocapture --test-threads=1

use super::*;
use std::time::{Duration, Instant};

#[test]
#[ignore = "手動の応答性ベンチマーク"]
fn wrap_interaction() {
    let ascii = "    let value = other(input, &mut state); // compute the next value\n";
    let mixed = "\tlet value = f(x);　// 猫を数えて、次の値を計算する処理。折り返しを確かめる\n";
    for (name, line) in [("ascii", ascii), ("mixed", mixed)] {
        for cols in [40, 200] {
            let mut app = make_test_app();
            app.word_wrap = true;
            app.buffers = vec![BufferSlot::new(TextBuffer::from_text(
                &line.repeat(1_000_000),
            ))];
            let build = (0..3)
                .map(|_| {
                    app.buffers[0].wrap = None;
                    let start = Instant::now();
                    app.ensure_wrap_layout(cols);
                    start.elapsed()
                })
                .min()
                .unwrap_or(Duration::ZERO);
            // 先頭の行への 1 文字の入力（幅 200 では表示行数が変わらない）
            let mut edits: Vec<Duration> = (0..50)
                .map(|_| {
                    app.cur_buf_mut().insert_text("a");
                    let start = Instant::now();
                    app.ensure_wrap_layout(cols);
                    start.elapsed()
                })
                .collect();
            edits.sort_unstable();
            println!(
                "{name}, 1M lines, cols={cols}: build {build:?}, edit p50 {:?} max {:?}",
                edits[25], edits[49]
            );
        }
    }
}
