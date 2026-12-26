//! 検索ハイライト中の文字入力とスクロールで、1 フレームにかかる時間をヘッドレスで測る。
//! 全角スペース・タブを含む文書で、検索なし / あり、折り返しなし / あり を比べる。
//! cargo test --release -p vz-ui search_interaction -- --ignored --nocapture --test-threads=1

use super::*;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[test]
#[ignore = "手動の応答性ベンチマーク"]
fn search_interaction() {
    let lines = |n: usize| -> String {
        (0..n)
            .map(|i| format!("\t\tlet value_{i} = f(x);　// 猫　{i}\n"))
            .collect()
    };
    let long_line = "\tab　猫".repeat(20_000);
    for (name, source, frames) in [
        ("2k lines", lines(2_000), 200),
        ("1M lines", lines(1_000_000), 60),
        ("long line", long_line, 60),
    ] {
        for (query, multiline) in [("", false), ("猫", false), ("猫", true)] {
            for wrap in [false, true] {
                // 複数行の検索と 100 万行の折り返しは、既存の処理が支配的なので組み合わせない
                if wrap && (multiline || name == "1M lines") {
                    continue;
                }
                measure(name, &source, frames, query, multiline, wrap);
            }
        }
    }
}

fn measure(name: &str, source: &str, frames: usize, query: &str, multiline: bool, wrap: bool) {
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_text(source))];
    app.word_wrap = wrap;
    let ctx = egui::Context::default();
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0));
    let mut settle = 0;
    let frame = |app: &mut VzEditorApp, events| {
        let start = Instant::now();
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(window),
                events,
                ..Default::default()
            },
            |ctx| {
                app.handle_editor_events(ctx);
                let slot = &app.buffers[app.active_buf];
                app.search.poll_multiline_highlight(ctx, slot);
                app.search.poll_match_count(ctx, slot);
                app.render_status_bar(ctx);
                app.render_editor_canvas(ctx);
            },
        );
        black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
        start.elapsed()
    };
    frame(&mut app, Vec::new());
    if !query.is_empty() {
        app.search.query = query.into();
        app.search.options.multiline = multiline;
        app.repeat_search(false);
        // 件数を数え終えるまでの時間と、その間の 1 フレームの最大
        let mut longest = Duration::ZERO;
        let begin = Instant::now();
        while settle < 3
            || app
                .search
                .match_count_text(app.cur_slot())
                .is_some_and(|text| text.contains("集計中"))
        {
            longest = longest.max(frame(&mut app, Vec::new()));
            settle += 1;
        }
        println!(
            "  counted in {:?}: longest frame {longest:?} ({settle} frames)",
            begin.elapsed()
        );
    }
    frame(&mut app, vec![Event::PointerMoved(window.center())]);
    let mut idle = Vec::new();
    let mut scrolling = Vec::new();
    let mut typing = Vec::new();
    for i in 0..frames {
        idle.push(frame(&mut app, Vec::new()));
        let delta = if i % 16 < 8 { -48.0 } else { 48.0 };
        scrolling.push(frame(
            &mut app,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, delta),
                modifiers: egui::Modifiers::NONE,
            }],
        ));
    }
    for _ in 0..frames {
        typing.push(frame(&mut app, vec![Event::Text("a".into())]));
    }
    let report = |samples: &mut Vec<Duration>| {
        samples.sort_unstable();
        let at = |p: usize| samples[(samples.len() - 1) * p / 100].as_secs_f64() * 1000.0;
        format!("{:.3}/{:.3}", at(50), at(95))
    };
    println!(
        "{name}, query={query:?}, multiline={multiline}, wrap={wrap}: p50/p95 ms idle {} scroll {} type {}",
        report(&mut idle),
        report(&mut scrolling),
        report(&mut typing),
    );
}
