use super::*;

#[test]
fn test_wrap_breaks_and_layout() {
    // 半角 1・全角 2 セル。全角が端に収まらなければ次の表示行へ送る
    assert_eq!(wrap_breaks("abcdefghij", 4), vec![4, 8]);
    assert_eq!(wrap_breaks("abc", 4), Vec::<usize>::new());
    assert_eq!(wrap_breaks("abcあい", 4), vec![3]);
    assert_eq!(wrap_breaks("abcあいう", 4), vec![3, 5]);
    assert_eq!(wrap_breaks("", 4), Vec::<usize>::new());

    let lines: Vec<String> = vec!["abcdefghij".into(), "".into(), "xy".into()];
    let w = WrapLayout::build(&lines, 4, 0);
    assert_eq!(w.total_rows(), 5);
    assert_eq!(w.line_of_row(0), (0, 0));
    assert_eq!(w.line_of_row(2), (0, 2));
    assert_eq!(w.line_of_row(3), (1, 0));
    assert_eq!(w.line_of_row(4), (2, 0));
    assert_eq!(w.seg_range(0, 1, 10), (4, 8));
    assert_eq!(w.seg_range(0, 2, 10), (8, 10));
    // 折り返し位置ちょうどは次の表示行、行末は最後の表示行
    assert_eq!(w.row_of(0, 4), 1);
    assert_eq!(w.row_of(0, 10), 2);
    assert!(w.is_last_seg(0, 2) && !w.is_last_seg(0, 1));
}

#[test]
fn test_word_wrap_cursor_moves_by_display_row() {
    let mut app = make_test_app();
    let mut buf = TextBuffer::new();
    buf.insert_text("abcdefghij\nxy");
    buf.set_cursor(0, 1);
    app.buffers = vec![BufferSlot::new(buf)];
    app.word_wrap = true;
    app.wrap_cols = 4;

    app.cursor_down();
    assert_eq!(app.cur_buf().cursor_pos(), (0, 5));
    app.cursor_down();
    assert_eq!(app.cur_buf().cursor_pos(), (0, 9));
    app.cursor_down();
    assert_eq!(app.cur_buf().cursor_pos(), (1, 1));
    app.cursor_up();
    app.cursor_up();
    assert_eq!(app.cur_buf().cursor_pos(), (0, 5));
    // 次の表示行の先頭に移らないよう、途中の表示行の終端は1文字手前
    app.cur_buf_mut().set_cursor(1, 2);
    app.cursor_up();
    app.cursor_up();
    assert_eq!(app.cur_buf().cursor_pos(), (0, 6));
    app.cur_buf_mut().set_cursor(0, 7);
    app.cursor_up();
    assert_eq!(app.cur_buf().cursor_pos(), (0, 3));

    // オフなら論理行単位
    app.toggle_word_wrap();
    assert!(!app.word_wrap);
    app.cur_buf_mut().set_cursor(0, 1);
    app.cursor_down();
    assert_eq!(app.cur_buf().cursor_pos(), (1, 1));

    // サクラ互換の ↓ も表示行単位
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("abcdefghij\nxy");
    app.word_wrap = true;
    app.wrap_cols = 4;
    let none = mods(false, false);
    run_editor(&ctx, &mut app, none, vec![key_with(Key::ArrowDown, none)]);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 4));
}

#[test]
fn test_markdown_view_toggle_and_cache() {
    let mut app = make_test_app();
    assert!(!app.is_markdown_view());

    app.toggle_markdown_view();
    assert!(app.is_markdown_view());
    assert!(app.cur_slot().markdown.scroll_dirty);

    app.cur_slot_mut().ensure_md_cache();
    assert_eq!(app.cur_slot().markdown.blocks.len(), 2);

    // Scroll clamping
    app.cur_slot_mut().markdown.max_scroll_y = 200.0;
    app.scroll_markdown_by(80.0);
    assert_eq!(app.cur_slot().markdown.scroll_y, 80.0);
    app.scroll_markdown_to_bottom();
    assert_eq!(app.cur_slot().markdown.scroll_y, 200.0);
    app.scroll_markdown_to_top();
    assert_eq!(app.cur_slot().markdown.scroll_y, 0.0);

    // Toggle back to Edit
    app.toggle_markdown_view();
    assert!(!app.is_markdown_view());
    assert!(app.need_scroll_to_cursor);
}

#[test]
fn test_f11_copies_current_line_up_to_last_dot() {
    let none = mods(false, false);
    let title = "[sudekuma×塚上] 最凶貴族は死亡フラグを覆す 第01巻";
    let text = format!("先頭\r\n{title}.zip  DIR_ido8\\\r\n  名前だけ  \r\nその.次.tar.gz\r\n");
    for scheme in [KeyScheme::Sakura, KeyScheme::Vz] {
        let mut app = make_sakura_app(&text);
        app.key_scheme = scheme;
        for (line, expected) in [(1, title), (2, "  名前だけ  "), (3, "その.次.tar")] {
            app.cur_buf_mut().set_cursor(line, 2);
            let ctx = egui::Context::default();
            run_editor(&ctx, &mut app, none, vec![key_with(Key::F11, none)]);
            assert_eq!(app.clipboard_out.as_deref(), Some(expected));
            assert_eq!(app.internal_clipboard, expected);
            assert_eq!(app.cur_buf().cursor_pos(), (line, 2));
        }
    }
}

#[test]
fn test_huge_wrap_cache_matches_full_wrap() {
    let dir = std::env::temp_dir().join(format!("vz_app_hugewrap_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.txt");
    // 長い行（表示行が 1,024 を大きく超える）・全角・タブ・空行を混ぜる
    let long: String = (0..30_000)
        .map(|i| {
            if i % 7 == 0 {
                'あ'
            } else if i % 101 == 0 {
                '\t'
            } else {
                'x'
            }
        })
        .collect();
    let text = format!("short\n{long}\n\nあいうえおかきくけこ\nend");
    fs::write(&path, &text).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let cols = 10;
    let mut cache = wrap::HugeWrapCache::default();
    // 全部の表示行を先頭から取ると、通常の折り返し（wrap_breaks）と同じになる
    let mut expected = Vec::new();
    for (line, s) in text.split('\n').enumerate() {
        let br = wrap::wrap_breaks(s, cols);
        let len = s.chars().count();
        let mut starts = vec![0];
        starts.extend(br.iter().copied());
        for (seg, &st) in starts.iter().enumerate() {
            let last = seg + 1 == starts.len();
            let end = if last { len } else { starts[seg + 1] };
            expected.push(wrap::HugeRow {
                line,
                seg,
                start: st,
                end,
                last,
            });
        }
    }
    let all = cache.rows_from(&buf, cols, (0, 0), expected.len() + 5);
    assert_eq!(all, expected);
    // 途中の表示行から取っても同じ。前後への移動は互いに戻る
    for (i, row) in expected.iter().enumerate().step_by(997) {
        let got = cache.rows_from(&buf, cols, (row.line, row.seg), 3);
        assert_eq!(got[..], expected[i..(i + 3).min(expected.len())]);
        assert_eq!(
            cache.seg_of_col(&buf, cols, row.line, row.start),
            (row.seg, row.start)
        );
        let fwd = cache.forward(&buf, cols, (row.line, row.seg), 1500);
        let back_to = cache.back(&buf, cols, fwd, 1500);
        if i + 1500 < expected.len() {
            assert_eq!(back_to, (row.line, row.seg));
        }
    }
    // アプリ: 折り返しオンで下へ動かすと、長い行の中を表示行単位で進む
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("");
    app.word_wrap = true;
    app.wrap_cols = cols;
    app.buffers = vec![BufferSlot::new(buf)];
    let none = mods(false, false);
    run_editor(
        &ctx,
        &mut app,
        none,
        vec![
            key_with(Key::ArrowDown, none),
            key_with(Key::ArrowDown, none),
        ],
    );
    assert_eq!(app.cur_buf().cursor_pos(), (1, expected[2].start));
    drop(app);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_huge_buffer_keys_with_word_wrap_and_save() {
    let dir = std::env::temp_dir().join(format!("vz_app_huge_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.txt");
    fs::write(&path, "line0\nline1\nline2\n").unwrap();
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("");
    // 折り返し表示がオンでも、巨大ファイルは論理行で上下に動く
    app.word_wrap = true;
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    app.buffers = vec![BufferSlot::new(buf)];
    let none = mods(false, false);
    run_editor(
        &ctx,
        &mut app,
        none,
        vec![
            key_with(Key::ArrowDown, none),
            key_with(Key::ArrowDown, none),
            key_with(Key::End, none),
        ],
    );
    run_editor(&ctx, &mut app, none, vec![Event::Text("X".into())]);
    assert_eq!(app.cur_buf().cursor_pos(), (2, 6));
    assert_eq!(app.cur_buf().line(2), "line2X");
    assert!(app.cur_buf().dirty);
    // Markdown ビュー・行マークは使えない（メッセージだけ）
    app.toggle_markdown_view();
    assert!(!app.cur_slot().markdown.visible);

    // 保存は裏のスレッドで行い、終わったら未保存の印が消える
    app.trigger_save();
    assert!(app.cur_slot().huge.is_saving());
    // 保存中は編集できない
    run_editor(&ctx, &mut app, none, vec![Event::Text("Y".into())]);
    assert_eq!(app.cur_buf().line(2), "line2X");
    for _ in 0..200 {
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.poll_huge_buffers(ctx));
        if !app.cur_slot().huge.is_saving() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.cur_buf().dirty, "{}", app.status_message);
    assert_eq!(fs::read_to_string(&path).unwrap(), "line0\nline1\nline2X\n");
    // 保存後も Undo できる
    assert!(app.cur_buf_mut().undo());
    assert_eq!(app.cur_buf().line(2), "line2");
    drop(app);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_sakura_shift_select_and_replace() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("abcdef\nghi");
    let shift = mods(false, true);
    run_editor(
        &ctx,
        &mut app,
        shift,
        vec![
            key_with(Key::ArrowRight, shift),
            key_with(Key::ArrowRight, shift),
            key_with(Key::ArrowRight, shift),
        ],
    );
    assert_eq!(app.cur_buf().selected_text().as_deref(), Some("abc"));

    // 文字入力で選択範囲を置き換える
    run_editor(
        &ctx,
        &mut app,
        mods(false, false),
        vec![Event::Text("X".into())],
    );
    assert_eq!(app.cur_buf().text_lines(), vec!["Xdef", "ghi"]);

    // Shift なしの移動で選択は解除される
    run_editor(&ctx, &mut app, shift, vec![key_with(Key::End, shift)]);
    assert!(app.cur_buf().has_selection());
    run_editor(
        &ctx,
        &mut app,
        mods(false, false),
        vec![key_with(Key::ArrowLeft, mods(false, false))],
    );
    assert!(!app.cur_buf().has_selection());

    // Ctrl+Shift+End でファイル末尾まで選択
    let cs = mods(true, true);
    run_editor(
        &ctx,
        &mut app,
        cs,
        vec![
            key_with(Key::Home, mods(false, false)),
            key_with(Key::End, cs),
        ],
    );
    assert_eq!(app.cur_buf().selected_text().as_deref(), Some("Xdef\nghi"));
}

/// Enter は行頭の空白を引き継ぎ、Shift+Enter も同じ。自動インデントをオフにすると行頭から（両方式共通）。
#[test]
fn test_enter_auto_indent_both_schemes() {
    let ctx = egui::Context::default();
    let none = mods(false, false);
    let shift = mods(false, true);
    for sakura in [false, true] {
        let mut app = if sakura {
            make_sakura_app("\t\tこれはテスト")
        } else {
            let mut app = make_test_app();
            let mut buf = TextBuffer::new();
            buf.insert_text("\t\tこれはテスト");
            app.buffers = vec![BufferSlot::new(buf)];
            app
        };
        app.cur_buf_mut().move_line_end();
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Enter, none)]);
        assert_eq!(
            app.cur_buf().text_lines(),
            vec!["\t\tこれはテスト", "\t\t"],
            "sakura={sakura}"
        );
        assert_eq!(app.cur_buf().cursor_pos(), (1, 2));
        run_editor(&ctx, &mut app, none, vec![Event::Text("次".into())]);
        assert_eq!(app.cur_buf().text_lines()[1], "\t\t次");

        // Shift+Enter に別の割り当ては無く、Enter と同じく引き継ぐ
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::Enter, shift)]);
        assert_eq!(
            app.cur_buf().text_lines(),
            vec!["\t\tこれはテスト", "\t\t次", "\t\t"],
            "sakura={sakura}"
        );
        assert_eq!(app.cur_buf().cursor_pos(), (2, 2));

        // 自動インデントをオフにすると行頭から始める
        assert!(app.auto_indent);
        app.toggle_auto_indent();
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Enter, none)]);
        assert_eq!(app.cur_buf().text_lines()[3], "", "sakura={sakura}");
        assert_eq!(app.cur_buf().cursor_pos(), (3, 0));

        // 1回の Undo で Enter の改行とインデントがまとめて戻る
        for _ in 0..4 {
            app.cur_buf_mut().undo();
        }
        assert_eq!(
            app.cur_buf().text_lines(),
            vec!["\t\tこれはテスト"],
            "sakura={sakura}"
        );
    }
}

#[test]
fn test_sakura_enter_replaces_selection_with_indent() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("\tabc\ndef");
    app.cur_buf_mut().select_range((0, 2), (1, 1));
    let none = mods(false, false);
    run_editor(&ctx, &mut app, none, vec![key_with(Key::Enter, none)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["\ta", "\tef"]);
    assert!(!app.cur_buf().has_selection());
}

#[test]
fn test_sakura_new_close_and_unassigned_f5() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("abcdef\nghi");
    app.cur_buf_mut().dirty = false;
    let none = mods(false, false);

    // F5: 割り当てなし（カーソルも内容も変わらない）
    run_editor(&ctx, &mut app, none, vec![key_with(Key::F5, none)]);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 0));
    assert_eq!(app.cur_buf().text_lines(), vec!["abcdef", "ghi"]);

    // F2: 新規バッファ
    run_editor(&ctx, &mut app, none, vec![key_with(Key::F2, none)]);
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.active_buf, 1);

    // Shift+F4: ファイルを閉じる
    let shift = mods(false, true);
    run_editor(&ctx, &mut app, shift, vec![key_with(Key::F4, shift)]);
    assert_eq!(app.buffers.len(), 1);
    assert_eq!(app.cur_buf().text_lines(), vec!["abcdef", "ghi"]);
}

#[test]
fn test_ctrl_w_closes_file_and_ctrl_tab_switches_in_both_schemes() {
    for sakura in [false, true] {
        let ctx = egui::Context::default();
        let mut app = make_sakura_app("abc");
        if !sakura {
            app.key_scheme = KeyScheme::Vz;
        }
        let (none, ctrl, cs) = (mods(false, false), mods(true, false), mods(true, true));
        run_editor(&ctx, &mut app, none, vec![key_with(Key::F2, none)]);
        assert_eq!((app.buffers.len(), app.active_buf), (2, 1));

        // Ctrl+Tab / Ctrl+Shift+Tab: バッファ切替
        run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Tab, ctrl)]);
        assert_eq!(app.active_buf, 0, "sakura={sakura}");
        run_editor(&ctx, &mut app, cs, vec![key_with(Key::Tab, cs)]);
        assert_eq!(app.active_buf, 1, "sakura={sakura}");

        // Ctrl+Shift+W は割り当てなし（離さないと次の W がリピート扱いになる）
        let release_w = Event::Key {
            key: Key::W,
            physical_key: Some(Key::W),
            pressed: false,
            repeat: false,
            modifiers: cs,
        };
        run_editor(
            &ctx,
            &mut app,
            cs,
            vec![key_with(Key::W, cs), release_w.clone()],
        );
        assert_eq!(
            (app.buffers.len(), app.active_buf),
            (2, 1),
            "sakura={sakura}"
        );

        // Ctrl+W: ファイルを閉じる（未保存なら確認）
        run_editor(
            &ctx,
            &mut app,
            ctrl,
            vec![key_with(Key::W, ctrl), release_w],
        );
        assert_eq!(app.buffers.len(), 1, "sakura={sakura}");
        assert_eq!(app.cur_buf().text_lines(), vec!["abc"]);
        app.cur_buf_mut().insert_text("x");
        run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::W, ctrl)]);
        assert!(
            matches!(app.filer_modal, Some(FilerModal::ConfirmCloseBuffer { .. })),
            "sakura={sakura}"
        );
    }
}

#[test]
fn test_insert_key_toggles_overwrite_in_both_schemes() {
    for sakura in [false, true] {
        let ctx = egui::Context::default();
        let mut app = make_sakura_app("abcdef\nghi");
        if !sakura {
            app.key_scheme = KeyScheme::Vz;
        }
        let none = mods(false, false);
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Insert, none)]);
        assert!(app.overwrite_mode, "sakura={sakura}");

        // 上書き: カーソル位置の文字を置き換え、行末を越えたら追加する（改行は消さない）
        run_editor(&ctx, &mut app, none, vec![Event::Text("XY".into())]);
        assert_eq!(app.cur_buf().text_lines(), vec!["XYcdef", "ghi"]);
        app.cur_buf_mut().set_cursor(0, 5);
        run_editor(&ctx, &mut app, none, vec![Event::Text("123".into())]);
        assert_eq!(app.cur_buf().text_lines(), vec!["XYcde123", "ghi"]);

        // 貼り付けは挿入
        app.cur_buf_mut().set_cursor(1, 0);
        run_editor(&ctx, &mut app, none, vec![Event::Paste("P".into())]);
        assert_eq!(app.cur_buf().text_lines()[1], "Pghi");

        // もう一度 Ins で挿入に戻る
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Insert, none)]);
        assert!(!app.overwrite_mode);
        run_editor(&ctx, &mut app, none, vec![Event::Text("Z".into())]);
        assert_eq!(app.cur_buf().text_lines()[1], "PZghi");
    }
}

#[test]
fn test_sakura_select_all_cut_undo_and_escape() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("one\ntwo");
    let ctrl = mods(true, false);
    run_editor(
        &ctx,
        &mut app,
        ctrl,
        vec![key_with(Key::A, ctrl), Event::Cut],
    );
    assert_eq!(app.cur_buf().text_lines(), vec![""]);
    assert_eq!(app.clipboard_out.as_deref(), Some("one\ntwo"));

    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Z, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["one", "two"]);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Y, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec![""]);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Z, ctrl)]);

    // 選択が無いときの Ctrl+C は現在行（改行付き）をコピー
    app.clipboard_out = None;
    app.cur_buf_mut().set_cursor(0, 1);
    run_editor(&ctx, &mut app, ctrl, vec![Event::Copy]);
    assert_eq!(app.clipboard_out.as_deref(), Some("one\n"));

    // Esc: 選択中は解除、選択が無ければファイラーへ
    let none = mods(false, false);
    let shift = mods(false, true);
    run_editor(
        &ctx,
        &mut app,
        shift,
        vec![key_with(Key::ArrowRight, shift)],
    );
    assert!(app.cur_buf().has_selection());
    run_editor(&ctx, &mut app, none, vec![key_with(Key::Escape, none)]);
    assert!(!app.cur_buf().has_selection());
    assert_eq!(app.mode, AppMode::Editor);
    run_editor(&ctx, &mut app, none, vec![key_with(Key::Escape, none)]);
    assert_eq!(app.mode, AppMode::Filer);
}

#[test]
fn test_sakura_line_and_word_cut_keys() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("first line\nsecond\nthird");
    let ctrl = mods(true, false);
    let cs = mods(true, true);
    // Ctrl+E: 行切り取り（改行込み）
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::E, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["second", "third"]);
    assert_eq!(app.clipboard_out.as_deref(), Some("first line\n"));
    // Ctrl+Shift+E: 行削除（クリップボードは変えない）
    app.clipboard_out = None;
    run_editor(&ctx, &mut app, cs, vec![key_with(Key::E, cs)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["third"]);
    assert!(app.clipboard_out.is_none());
    // Ctrl+K: 行末まで切り取り / Ctrl+U: 行頭まで
    app.cur_buf_mut().set_cursor(0, 2);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::K, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["th"]);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::U, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec![""]);
    // Ctrl+I: 行の二重化
    app.cur_buf_mut().insert_text("dup");
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::I, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["dup", "dup"]);
    // サクラ互換の Ctrl+G は Grep を開き、VZ の1文字削除は実行しない。
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::G, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["dup", "dup"]);
    assert!(app.search.is_open());
}

#[test]
fn test_sakura_paste_markdown_toggle_and_scheme_switch() {
    let ctx = egui::Context::default();
    let mut app = make_test_app(); // notes.md
    app.key_scheme = KeyScheme::Sakura;
    // Ctrl+Shift+V は egui では貼り付けとして届く → Markdown 切替
    let cs = mods(true, true);
    run_editor(&ctx, &mut app, cs, vec![Event::Paste("ignored".into())]);
    assert!(app.cur_slot().markdown.visible);
    run_editor(&ctx, &mut app, cs, vec![Event::Paste("ignored".into())]);
    assert!(!app.cur_slot().markdown.visible);

    // Ctrl+V は選択範囲を置き換える
    let ctrl = mods(true, false);
    run_editor(
        &ctx,
        &mut app,
        ctrl,
        vec![key_with(Key::A, ctrl), Event::Paste("new".into())],
    );
    assert_eq!(app.cur_buf().text_lines(), vec!["new"]);

    // VZ 互換へ切り替えると選択は解除され、Ctrl+E は上移動に戻る
    app.cur_buf_mut().select_all();
    app.toggle_key_scheme();
    assert_eq!(app.key_scheme, KeyScheme::Vz);
    assert!(!app.cur_buf().has_selection());
}

#[test]
fn test_sakura_ctrl_tab_switches_buffer_in_markdown_view() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("one");
    app.buffers.push(BufferSlot::new(TextBuffer::new()));
    app.cur_slot_mut().markdown.visible = true;
    let ctrl = mods(true, false);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Tab, ctrl)]);
    assert_eq!(app.active_buf, 1);
    // 戻った先（Markdown ビュー）でも Ctrl+Shift+Tab で切り替えられる
    app.cur_slot_mut().markdown.visible = true;
    let cs = mods(true, true);
    run_editor(&ctx, &mut app, cs, vec![key_with(Key::Tab, cs)]);
    assert_eq!(app.active_buf, 0);
    assert!(app.cur_slot().markdown.visible);
}

#[test]
fn test_tab_indents_selected_lines_both_schemes() {
    let ctx = egui::Context::default();
    let (none, shift) = (mods(false, false), mods(false, true));
    for sakura in [true, false] {
        let mut app = make_sakura_app("a\n    b\nc");
        if !sakura {
            app.key_scheme = KeyScheme::Vz;
        }
        // 1行目途中〜2行目途中を選択して Tab
        app.cur_buf_mut().select_range((0, 1), (1, 2));
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Tab, none)]);
        assert_eq!(app.cur_buf().line(0), "\ta");
        assert_eq!(app.cur_buf().line(1), "\t    b");
        assert_eq!(app.cur_buf().line(2), "c");
        assert!(app.cur_buf().has_selection());
        // Shift+Tab を2回で元の TAB と空白4つを除く
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::Tab, shift)]);
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::Tab, shift)]);
        assert_eq!(app.cur_buf().line(0), "a");
        assert_eq!(app.cur_buf().line(1), "b");
        // 選択なしの Tab は TAB 文字の挿入
        app.cur_buf_mut().clear_selection();
        app.cur_buf_mut().set_cursor(2, 1);
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Tab, none)]);
        assert_eq!(app.cur_buf().line(2), "c\t");
    }
}

/// Space / Shift+Space（複数行の選択時）、Alt+A / Alt+D、Alt+L / Alt+Shift+R を両方式で確かめる。
#[test]
fn test_selected_line_edits_both_schemes() {
    let ctx = egui::Context::default();
    let (none, shift) = (mods(false, false), mods(false, true));
    let alt = egui::Modifiers {
        alt: true,
        ..Default::default()
    };
    let alt_shift = egui::Modifiers {
        alt: true,
        shift: true,
        ..Default::default()
    };
    let space = |m| vec![key_with(Key::Space, m), Event::Text(" ".into())];
    let lines = |app: &VzEditorApp| -> Vec<String> {
        (0..app.cur_buf().line_count())
            .map(|i| app.cur_buf().line(i).to_string())
            .collect()
    };
    for sakura in [true, false] {
        let mut app = make_sakura_app("pear  \n  apple\nfig");
        if !sakura {
            app.key_scheme = KeyScheme::Vz;
        }
        // 1 行の中の選択では Space は空白で置き換える（サクラ互換）
        if sakura {
            app.cur_buf_mut().select_range((2, 0), (2, 1));
            run_editor(&ctx, &mut app, none, space(none));
            assert_eq!(app.cur_buf().line(2), " ig");
            app.cur_buf_mut().undo();
        }
        app.cur_buf_mut().select_range((0, 1), (2, 1));
        run_editor(&ctx, &mut app, none, space(none));
        assert_eq!(
            lines(&app),
            [" pear  ", "   apple", " fig"],
            "sakura={sakura}"
        );
        run_editor(&ctx, &mut app, shift, space(shift));
        assert_eq!(lines(&app), ["pear  ", "  apple", "fig"], "sakura={sakura}");

        // Alt 系は窓全体の共通キー（handle_events）で処理する
        let run_alt = |app: &mut VzEditorApp, key: Key, m: egui::Modifiers| {
            let input = egui::RawInput {
                events: vec![key_with(key, m)],
                modifiers: m,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.handle_events(ctx));
        };
        run_alt(&mut app, Key::D, alt);
        assert_eq!(lines(&app), ["pear  ", "fig", "  apple"], "sakura={sakura}");
        run_alt(&mut app, Key::A, alt);
        assert_eq!(lines(&app), ["  apple", "fig", "pear  "], "sakura={sakura}");
        run_alt(&mut app, Key::L, alt);
        assert_eq!(lines(&app), ["apple", "fig", "pear  "], "sakura={sakura}");
        run_alt(&mut app, Key::R, alt_shift);
        assert_eq!(lines(&app), ["apple", "fig", "pear"], "sakura={sakura}");
        assert!(app.cur_buf().has_selection(), "sakura={sakura}");

        // 選択なしの並べ替えは何もしない
        app.cur_buf_mut().clear_selection();
        run_alt(&mut app, Key::D, alt);
        assert_eq!(lines(&app), ["apple", "fig", "pear"], "sakura={sakura}");
        assert!(app.status_message.contains("2 行以上"), "sakura={sakura}");
    }
}

#[test]
fn test_split_keeps_cursor_and_scroll_per_pane() {
    let mut app = make_sakura_app("a\nbb\nccc\ndddd\n");
    app.cur_buf_mut().set_cursor(3, 2);
    app.cur_slot_mut().scroll_y = 40.0;
    app.toggle_split();
    assert!(app.cur_slot().split.is_some());

    // 下のペインで移動・選択してから上のペインへ
    app.cur_buf_mut().set_cursor(1, 1);
    app.cur_buf_mut().anchor = Some((0, 0));
    app.cur_slot_mut().scroll_y = 0.0;
    app.switch_split_pane();
    assert_eq!(app.cur_buf().cursor_pos(), (3, 2));
    assert_eq!(app.cur_buf().anchor, None);
    assert_eq!(app.cur_slot().scroll_y, 40.0);
    assert!(app.cur_slot().split.as_ref().is_some_and(|s| s.active_top));

    // 上のペインで末尾の行を消しても、下のペインに戻ると位置は文書内に収まる
    app.cur_buf_mut().set_cursor(0, 0);
    app.cur_buf_mut().anchor = Some((4, 0));
    app.cur_buf_mut().delete_selection();
    app.switch_split_pane();
    let (line, col) = app.cur_buf().cursor_pos();
    assert!(line < app.cur_buf().line_count());
    assert!(col <= app.cur_buf().line_char_len(line));

    app.toggle_split();
    assert!(app.cur_slot().split.is_none());
}

#[test]
fn test_split_rects_keep_min_height() {
    let area = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(100.0, 406.0));
    let (top, sep, bottom) = split::split_rects(area, 0.5, 6.0, 50.0);
    assert_eq!(top.height(), 200.0);
    assert_eq!(sep.height(), 6.0);
    assert_eq!(bottom.max.y, 406.0);
    // 端まで動かしても最低の高さを残す
    let (top, _, bottom) = split::split_rects(area, 0.0, 6.0, 50.0);
    assert_eq!(top.height(), 50.0);
    assert_eq!(bottom.height(), 350.0);
    let (top, _, bottom) = split::split_rects(area, 1.0, 6.0, 50.0);
    assert_eq!(top.height(), 350.0);
    assert_eq!(bottom.height(), 50.0);
}

#[test]
fn test_split_render_uses_active_pane_height() {
    let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let mut app = make_sakura_app(&text);
    let ctx = egui::Context::default();
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(input(), |ctx| app.render_editor_canvas(ctx));
    let full = app.last_visible_lines;
    app.toggle_split();
    app.cur_buf_mut().set_cursor(150, 0);
    app.need_scroll_to_cursor = true;
    let _ = ctx.run(input(), |ctx| app.render_editor_canvas(ctx));
    let half = app.last_visible_lines;
    assert!(half < full && half >= full / 2 - 2, "{half} / {full}");
    // 下のペインだけがカーソルへスクロールし、上のペインは元の位置のまま
    assert!(app.cur_slot().scroll_y > 0.0);
    assert_eq!(
        app.cur_slot().split.as_ref().map(|s| s.other.scroll_y),
        Some(0.0)
    );
}

#[test]
fn test_split_ruler_ticks_and_visible_cols() {
    assert_eq!(split::ruler_tick_level(0), 2);
    assert_eq!(split::ruler_tick_level(5), 1);
    assert_eq!(split::ruler_tick_level(7), 0);
    assert_eq!(split::ruler_tick_level(120), 2);
    // 0 桁目が表示域の左端なら 0 桁目から、横スクロールで 2.5 桁ずれたら 3 桁目から
    assert_eq!(split::ruler_cols(100.0, 10.0, 100.0, 195.0), 0..10);
    assert_eq!(split::ruler_cols(75.0, 10.0, 100.0, 195.0), 3..13);
    // 表示域がない
    assert_eq!(split::ruler_cols(100.0, 10.0, 100.0, 90.0).len(), 0);
}

#[test]
fn test_f4_toggles_split_in_both_schemes() {
    let none = egui::Modifiers::default();
    for mut app in [make_test_app(), make_sakura_app("abc\ndef\n")] {
        press(&mut app, Key::F4, none);
        assert!(app.cur_slot().split.is_some());
        press(&mut app, Key::F4, mods(true, false));
        assert!(app.cur_slot().split.is_some());
        press(&mut app, Key::F4, none);
        assert!(app.cur_slot().split.is_none());
        assert_eq!(app.buffers.len(), 1);
    }
}

#[test]
fn test_shift_f5_toggles_search_highlight_in_both_schemes() {
    let shift = mods(false, true);
    for scheme in [KeyScheme::Vz, KeyScheme::Sakura] {
        let mut app = make_sakura_app("abc\ndef\n");
        app.key_scheme = scheme;
        app.cur_buf_mut().select_range((0, 0), (0, 2));

        press(&mut app, Key::F3, mods(true, false));
        assert!(app.search.highlight_enabled());
        let ctx = egui::Context::default();
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::F5, shift)]);
        assert!(!app.search.highlight_enabled());
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 0), (0, 2))));
        // 押しっぱなしでは反転しない。
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::F5, shift)]);
        assert!(!app.search.highlight_enabled());

        press(&mut app, Key::F5, shift);
        assert!(app.search.highlight_enabled());
    }
}

// --- キーマクロ ---

#[test]
fn test_key_macro_records_and_replays_in_both_schemes() {
    let none = mods(false, false);
    let ctrl_shift = mods(true, true);
    for scheme in [KeyScheme::Sakura, KeyScheme::Vz] {
        let mut app = make_sakura_app("abc\ndef\nghi\n");
        app.key_scheme = scheme;
        press(&mut app, Key::M, ctrl_shift);
        assert!(app.is_recording_macro());
        // 行頭に "- " を入れて次の行へ
        press(&mut app, Key::Home, none);
        type_editor(&mut app, "- ");
        press(&mut app, Key::ArrowDown, none);
        press(&mut app, Key::M, ctrl_shift);
        assert!(!app.is_recording_macro());
        assert!(matches!(
            app.filer_modal,
            Some(FilerModal::SaveMacro { .. })
        ));
        // 保存しなくても実行できる
        app.filer_modal = None;
        app.discard_recorded_macro();
        press(&mut app, Key::L, ctrl_shift);
        press(&mut app, Key::L, ctrl_shift);
        assert_eq!(
            app.cur_buf().text_lines()[..3],
            ["- abc", "- def", "- ghi"],
            "{scheme:?}"
        );
        assert_eq!(app.cur_buf().cursor_pos(), (3, 0));
    }
}

#[test]
fn test_key_macro_paste_uses_clipboard_copied_in_macro() {
    let mut app = make_sakura_app("one\ntwo\n");
    app.toggle_macro_recording();
    let ctx = egui::Context::default();
    // Ctrl+C（選択なしは現在行）→ ↓ → Ctrl+V
    run_editor(&ctx, &mut app, mods(true, false), vec![Event::Copy]);
    press(&mut app, Key::ArrowDown, mods(false, false));
    run_editor(
        &ctx,
        &mut app,
        mods(true, false),
        vec![Event::Paste("one\n".to_owned())],
    );
    app.toggle_macro_recording();
    assert!(app.save_recorded_macro("dup"));
    app.filer_modal = None;
    assert_eq!(app.key_macro.list.macros[0].name, "dup");
    app.cur_buf_mut().set_cursor(0, 0);
    app.clipboard_out = None;
    app.run_current_macro();
    assert_eq!(
        app.cur_buf().text_lines()[..4],
        ["one", "one", "one", "two"]
    );
}

#[test]
fn test_key_macro_steps_round_trip_and_load_selects_macro() {
    let steps = [
        macros::MacroStep::Key {
            key: Key::ArrowDown,
            modifiers: mods(true, true),
            repeat: true,
        },
        macros::MacroStep::Text(" a b ".to_owned()),
        macros::MacroStep::Cut,
        macros::MacroStep::Copy(mods(true, false)),
        macros::MacroStep::Paste(mods(true, true)),
    ];
    for step in &steps {
        assert_eq!(
            macros::MacroStep::decode(&step.encode()).as_ref(),
            Some(step)
        );
    }
    assert_eq!(macros::MacroStep::decode("K - 存在しないキー"), None);

    let mut app = make_sakura_app("x\n");
    app.toggle_macro_recording();
    type_editor(&mut app, "1");
    app.toggle_macro_recording();
    app.save_recorded_macro("one");
    app.toggle_macro_recording();
    type_editor(&mut app, "2");
    app.toggle_macro_recording();
    app.save_recorded_macro("two");
    app.filer_modal = None;
    // Ctrl+L で一覧（実行中の two が選ばれている）、古い one を読み込んで実行
    press(&mut app, Key::L, mods(true, false));
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::LoadMacro { selected: 0 })
    ));
    app.filer_modal = None;
    app.load_and_run_macro(1);
    assert_eq!(app.key_macro.list.current.as_deref(), Some("one"));
    assert_eq!(app.cur_buf().text_lines()[0], "121x");
    app.remove_saved_macro(1);
    assert!(app.key_macro.current.is_none());
    assert_eq!(app.key_macro.list.macros.len(), 1);
}
