//! ヘッドレスで編集キーとスクロールから描画までの時間を測る。
//! cargo test --release -p vz-ui highlight_interaction -- --ignored --nocapture --test-threads=1

use super::*;
use std::hint::black_box;
use std::time::{Duration, Instant};

#[test]
#[ignore = "手動の応答性ベンチマーク"]
fn highlight_interaction() {
    measure_interaction(false);
    measure_interaction(true);
}

fn measure_interaction(warm: bool) {
    let source: String = (0..20_000)
        .map(|i| format!("fn item_{i}() {{ /* コメント\n続き */ let x = 42; }}\n"))
        .collect();

    for enabled in [false, true] {
        let mut typing = Vec::new();
        let mut scrolling = Vec::new();
        let mut history = Vec::new();
        for _ in 0..5 {
            let mut app = make_sakura_app(&source);
            app.cur_buf_mut().file_path = Some("benchmark.rs".into());
            app.syntax_highlight = enabled;
            let ctx = egui::Context::default();
            let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0));
            let frame = |app: &mut VzEditorApp, events| {
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(window),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        app.handle_editor_events(ctx);
                        app.render_editor_canvas(ctx);
                    },
                );
                black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
            };
            frame(&mut app, Vec::new());
            frame(&mut app, vec![Event::PointerMoved(window.center())]);
            app.cur_buf_mut()
                .set_cursor(if warm { 1500 } else { 39_950 }, 0);
            if warm && enabled {
                let slot = app.cur_slot_mut();
                // 両版で同じ表示範囲の着色が済んでから計測する。
                while slot.syntax.advance(&slot.buffer, 1350..1650) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert!(!slot.syntax.spans(1500).is_empty());
            }
            app.need_scroll_to_cursor = true;
            frame(&mut app, Vec::new());

            let mut scrolled = false;
            for i in 0..128 {
                if !warm {
                    let start = Instant::now();
                    frame(&mut app, vec![Event::Text("猫".into())]);
                    if i >= 8 {
                        typing.push(start.elapsed());
                    }
                }

                let previous_scroll = app.cur_slot().scroll_y;
                let start = Instant::now();
                frame(
                    &mut app,
                    vec![Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(0.0, if i % 16 < 8 { 48.0 } else { -48.0 }),
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                if i >= 8 {
                    scrolling.push(start.elapsed());
                }
                scrolled |= app.cur_slot().scroll_y != previous_scroll;
            }
            if warm {
                for i in 0..128 {
                    let start = Instant::now();
                    frame(&mut app, vec![Event::Text("猫".into())]);
                    if i >= 8 {
                        typing.push(start.elapsed());
                    }
                }
                let modifiers = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
                for i in 0..128 {
                    let key = if i % 2 == 0 { Key::Z } else { Key::Y };
                    let position = app.cur_buf().cursor_pos();
                    let start = Instant::now();
                    frame(&mut app, vec![key_with(key, modifiers)]);
                    if i >= 8 {
                        history.push(start.elapsed());
                    }
                    assert_ne!(app.cur_buf().cursor_pos(), position);
                }
            }
            assert!(app.cur_buf().dirty);
            assert!(scrolled);
        }

        fn report(label: &str, enabled: bool, samples: &mut [Duration]) {
            samples.sort_unstable();
            let percentile =
                |p: usize| samples[(samples.len() - 1) * p / 100].as_secs_f64() * 1000.0;
            println!(
                "{label}, syntax={enabled}: p95={:.3} ms, p99={:.3} ms ({} frames)",
                percentile(95),
                percentile(99),
                samples.len(),
            );
        }

        let condition = if warm { "warm" } else { "cold" };
        report(&format!("{condition} typing"), enabled, &mut typing);
        report(&format!("{condition} scrolling"), enabled, &mut scrolling);
        if warm {
            report("warm undo/redo", enabled, &mut history);
        }
    }
}
