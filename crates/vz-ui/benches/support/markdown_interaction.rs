//! ヘッドレスで Markdown ビューを開く・スクロールする・幅を変えるときの描画時間を測る。
//! cargo test --release -p vz-ui markdown_interaction -- --ignored --nocapture --test-threads=1

use super::*;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[test]
#[ignore = "手動の応答性ベンチマーク"]
fn markdown_interaction() {
    let mixed: String = (0..3_000)
        .map(|i| {
            format!(
                "## 見出し {i}\n\n本文 {i} の段落です。[リンク](https://example.com/{i}) と **太字** と `code`。\n\n\
                 - 項目 A\n- [x] 済み\n\n> 引用 {i}\n\n```rust\nfn main() {{ println!(\"{i}\"); }}\n```\n\n\
                 | a | b |\n|---|---|\n| 1 | {i} |\n\n"
            )
        })
        .collect();
    let code: String = std::iter::once("```rust\n".to_owned())
        .chain((0..5_000).map(|i| format!("    let value_{i} = compute(input, {i}); // 計算\n")))
        .chain(["```\n".to_owned()])
        .collect();
    let table: String = std::iter::once("| 番号 | 名前 | 説明 |\n|---|---|---|\n".to_owned())
        .chain((0..2_000).map(|i| format!("| {i} | `name_{i}` | 説明の **文章** {i} |\n")))
        .collect();
    for (label, source) in [
        ("mixed 3,000 sections", mixed),
        ("code block 5,000 lines", code),
        ("table 2,000 rows", table),
        // 閉じない記号が続く長い行
        ("unclosed marks 60 KB", "_abc x_y ".repeat(6_700)),
    ] {
        measure(label, &source);
    }
}

fn measure(label: &str, source: &str) {
    let mut app = make_sakura_app(source);
    app.cur_buf_mut().file_path = Some("benchmark.md".into());
    app.cur_slot_mut().markdown.visible = true;
    let ctx = egui::Context::default();
    let frame = |app: &mut VzEditorApp, width: f32| {
        let start = Instant::now();
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 680.0))),
                ..Default::default()
            },
            |ctx| app.render_markdown_canvas(ctx),
        );
        black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
        start.elapsed()
    };
    let _ = ctx.run(egui::RawInput::default(), |_| {});
    let open = frame(&mut app, 1024.0);
    // コードの色分けが届くまで待つ
    std::thread::sleep(Duration::from_millis(1500));
    for _ in 0..10 {
        frame(&mut app, 1024.0);
    }
    let mut scroll: Vec<Duration> = (0..120)
        .map(|_| {
            app.scroll_markdown_by(48.0);
            frame(&mut app, 1024.0)
        })
        .collect();
    let mut resize: Vec<Duration> = (0..10)
        .map(|i| frame(&mut app, 700.0 + i as f32 * 8.0))
        .collect();
    scroll.sort_unstable();
    resize.sort_unstable();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{label}: open={:.2} ms, scroll p50={:.3} p95={:.3} ms, resize p50={:.2} ms",
        ms(open),
        ms(scroll[scroll.len() / 2]),
        ms(scroll[scroll.len() * 95 / 100]),
        ms(resize[resize.len() / 2]),
    );
}
