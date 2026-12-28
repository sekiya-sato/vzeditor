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

/// 表示行単位の上下移動（折り返し無しなら論理行単位）。
fn cursor_up(app: &mut VzEditorApp) {
    if !app.move_cursor_row(-1) {
        app.cur_buf_mut().move_up();
    }
}

fn cursor_down(app: &mut VzEditorApp) {
    if !app.move_cursor_row(1) {
        app.cur_buf_mut().move_down();
    }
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

    cursor_down(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 5));
    cursor_down(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 9));
    cursor_down(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (1, 1));
    cursor_up(&mut app);
    cursor_up(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 5));
    // 次の表示行の先頭に移らないよう、途中の表示行の終端は1文字手前
    app.cur_buf_mut().set_cursor(1, 2);
    cursor_up(&mut app);
    cursor_up(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 6));
    app.cur_buf_mut().set_cursor(0, 7);
    cursor_up(&mut app);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 3));

    // オフなら論理行単位
    app.toggle_word_wrap();
    assert!(!app.word_wrap);
    app.cur_buf_mut().set_cursor(0, 1);
    cursor_down(&mut app);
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
    {
        let mut app = make_sakura_app(&text);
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

/// Enter は行頭の空白を引き継ぎ、Shift+Enter も同じ。自動インデントをオフにすると行頭から。
#[test]
fn test_enter_auto_indent() {
    let ctx = egui::Context::default();
    let none = mods(false, false);
    let shift = mods(false, true);
    {
        let mut app = make_sakura_app("\t\tこれはテスト");
        app.cur_buf_mut().move_line_end();
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Enter, none)]);
        assert_eq!(app.cur_buf().text_lines(), vec!["\t\tこれはテスト", "\t\t"]);
        assert_eq!(app.cur_buf().cursor_pos(), (1, 2));
        run_editor(&ctx, &mut app, none, vec![Event::Text("次".into())]);
        assert_eq!(app.cur_buf().text_lines()[1], "\t\t次");

        // Shift+Enter に別の割り当ては無く、Enter と同じく引き継ぐ
        run_editor(&ctx, &mut app, shift, vec![key_with(Key::Enter, shift)]);
        assert_eq!(
            app.cur_buf().text_lines(),
            vec!["\t\tこれはテスト", "\t\t次", "\t\t"]
        );
        assert_eq!(app.cur_buf().cursor_pos(), (2, 2));

        // 自動インデントをオフにすると行頭から始める
        assert!(app.auto_indent);
        app.toggle_auto_indent();
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Enter, none)]);
        assert_eq!(app.cur_buf().text_lines()[3], "");
        assert_eq!(app.cur_buf().cursor_pos(), (3, 0));

        // 1回の Undo で Enter の改行とインデントがまとめて戻る
        for _ in 0..4 {
            app.cur_buf_mut().undo();
        }
        assert_eq!(app.cur_buf().text_lines(), vec!["\t\tこれはテスト"]);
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
fn test_sakura_new_close_and_f5_in_untitled() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("abcdef\nghi");
    app.cur_buf_mut().dirty = false;
    let none = mods(false, false);

    // F5: 無題では読み直すファイルがない（カーソルも内容も変わらない）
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
fn test_ctrl_w_closes_file_and_ctrl_tab_switches() {
    {
        let ctx = egui::Context::default();
        let mut app = make_sakura_app("abc");
        let (none, ctrl, cs) = (mods(false, false), mods(true, false), mods(true, true));
        run_editor(&ctx, &mut app, none, vec![key_with(Key::F2, none)]);
        assert_eq!((app.buffers.len(), app.active_buf), (2, 1));

        // Ctrl+Tab / Ctrl+Shift+Tab: バッファ切替
        run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::Tab, ctrl)]);
        assert_eq!(app.active_buf, 0);
        run_editor(&ctx, &mut app, cs, vec![key_with(Key::Tab, cs)]);
        assert_eq!(app.active_buf, 1);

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
        assert_eq!((app.buffers.len(), app.active_buf), (2, 1));

        // Ctrl+W: ファイルを閉じる（未保存なら確認）
        run_editor(
            &ctx,
            &mut app,
            ctrl,
            vec![key_with(Key::W, ctrl), release_w],
        );
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.cur_buf().text_lines(), vec!["abc"]);
        app.cur_buf_mut().insert_text("x");
        run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::W, ctrl)]);
        assert!(matches!(
            app.filer_modal,
            Some(FilerModal::ConfirmCloseBuffer { .. })
        ));
    }
}

#[test]
fn test_insert_key_toggles_overwrite() {
    {
        let ctx = egui::Context::default();
        let mut app = make_sakura_app("abcdef\nghi");
        let none = mods(false, false);
        run_editor(&ctx, &mut app, none, vec![key_with(Key::Insert, none)]);
        assert!(app.overwrite_mode);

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
    // Ctrl+G は Grep を開き、文字は削除しない。
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::G, ctrl)]);
    assert_eq!(app.cur_buf().text_lines(), vec!["dup", "dup"]);
    assert!(app.search.is_open());
}

#[test]
fn test_sakura_paste_and_markdown_toggle() {
    let ctx = egui::Context::default();
    let mut app = make_test_app(); // notes.md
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
fn test_tab_indents_selected_lines() {
    let ctx = egui::Context::default();
    let (none, shift) = (mods(false, false), mods(false, true));
    {
        let mut app = make_sakura_app("a\n    b\nc");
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

/// Space / Shift+Space（複数行の選択時）、Alt+A / Alt+D、Alt+L / Alt+Shift+R を確かめる。
#[test]
fn test_selected_line_edits() {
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
    {
        let mut app = make_sakura_app("pear  \n  apple\nfig");
        // 1 行の中の選択では Space は空白で置き換える（サクラ互換）
        app.cur_buf_mut().select_range((2, 0), (2, 1));
        run_editor(&ctx, &mut app, none, space(none));
        assert_eq!(app.cur_buf().line(2), " ig");
        app.cur_buf_mut().undo();
        app.cur_buf_mut().select_range((0, 1), (2, 1));
        run_editor(&ctx, &mut app, none, space(none));
        assert_eq!(lines(&app), [" pear  ", "   apple", " fig"]);
        run_editor(&ctx, &mut app, shift, space(shift));
        assert_eq!(lines(&app), ["pear  ", "  apple", "fig"]);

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
        assert_eq!(lines(&app), ["pear  ", "fig", "  apple"]);
        run_alt(&mut app, Key::A, alt);
        assert_eq!(lines(&app), ["  apple", "fig", "pear  "]);
        run_alt(&mut app, Key::L, alt);
        assert_eq!(lines(&app), ["apple", "fig", "pear  "]);
        run_alt(&mut app, Key::R, alt_shift);
        assert_eq!(lines(&app), ["apple", "fig", "pear"]);
        assert!(app.cur_buf().has_selection());

        // 選択なしの並べ替えは何もしない
        app.cur_buf_mut().clear_selection();
        run_alt(&mut app, Key::D, alt);
        assert_eq!(lines(&app), ["apple", "fig", "pear"]);
        assert!(app.status_message.contains("2 行以上"));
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
fn test_f4_toggles_split() {
    let none = egui::Modifiers::default();
    {
        let mut app = make_sakura_app("abc\ndef\n");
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
fn test_shift_f5_toggles_search_highlight() {
    let shift = mods(false, true);
    {
        let mut app = make_sakura_app("abc\ndef\n");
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

#[test]
fn ctrl_brackets_jump_between_the_pair() {
    let ctrl = mods(true, false);
    let mut app = make_sakura_app("if (a[0]) {\n  「あ」\n}\n");
    app.cur_buf_mut().set_cursor(0, 10);
    press(&mut app, Key::OpenBracket, ctrl);
    assert_eq!(app.cur_buf().cursor_pos(), (2, 0));
    press(&mut app, Key::CloseBracket, ctrl);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 10));
    assert_eq!(app.cur_buf().text_lines()[0], "if (a[0]) {");

    // F6 の範囲選択モードでは選択を広げる
    press(&mut app, Key::F6, mods(false, false));
    press(&mut app, Key::CloseBracket, ctrl);
    assert_eq!(app.cur_buf().selection_range(), Some(((0, 10), (2, 0))));
    press(&mut app, Key::Escape, mods(false, false));

    // 括弧が無ければ動かず、理由を出す
    app.cur_buf_mut().set_cursor(0, 1);
    press(&mut app, Key::CloseBracket, ctrl);
    assert_eq!(app.cur_buf().cursor_pos(), (0, 1));
    assert!(app.status_message.contains("括弧がありません"));

    // 強調する組は、カーソルと文書が変わると求め直す
    app.cur_buf_mut().set_cursor(0, 3);
    assert_eq!(app.cur_slot_mut().bracket_pair(), Some(((0, 3), (0, 8))));
    app.cur_buf_mut().set_cursor(0, 0);
    assert_eq!(app.cur_slot_mut().bracket_pair(), None);
    app.cur_buf_mut().insert_text("(");
    assert_eq!(app.cur_slot_mut().bracket_pair(), None);
}

/// 巨大ファイルで上限（16MB）を超えるコピー・切り取りは、本文もクリップボードも変えずに知らせる
#[test]
fn test_huge_copy_and_cut_over_the_limit_do_nothing() {
    let dir = std::env::temp_dir().join(format!("vz_app_hugecopy_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.log");
    let line = format!("{}\n", "x".repeat(1023));
    fs::write(&path, line.repeat(16 * 1024 + 1)).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let len = buf.huge().unwrap().len();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(buf)];
    app.active_buf = 0;
    app.internal_clipboard = "前の内容".into();
    app.cur_buf_mut().select_all();

    for cut in [false, true] {
        app.status_message.clear();
        if cut {
            app.sakura_cut();
        } else {
            app.sakura_copy();
        }
        assert_eq!(app.internal_clipboard, "前の内容", "cut={cut}");
        assert_eq!(app.clipboard_out, None, "cut={cut}");
        assert_eq!(app.cur_buf().huge().unwrap().len(), len, "cut={cut}");
        assert!(!app.cur_buf().dirty);
        assert!(app.cur_buf().has_selection());
        assert!(
            app.status_message.contains("16MB"),
            "{}",
            app.status_message
        );
    }

    // 範囲の削除はできる
    app.cur_buf_mut().delete_selection();
    assert_eq!(app.cur_buf().huge().unwrap().len(), 0);
    drop(app);
    fs::remove_dir_all(&dir).unwrap();
}

/// 巨大ファイルの折り返し表示でも Ctrl+↓ / ↑ で 1 行ずつスクロールする
#[test]
fn test_ctrl_arrows_scroll_wrapped_huge_files() {
    let dir = std::env::temp_dir().join(format!("vz_huge_ctrl_scroll_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.txt");
    fs::write(&path, "line\n".repeat(300)).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let mut app = make_test_app();
    app.word_wrap = true;
    app.buffers = vec![BufferSlot::new(buf)];
    for (key, top) in [(Key::ArrowDown, 1), (Key::ArrowDown, 2), (Key::ArrowUp, 1)] {
        let ctx = egui::Context::default();
        let ctrl = egui::Modifiers::CTRL;
        run_editor(&ctx, &mut app, ctrl, vec![key_with(key, ctrl)]);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.render_editor_canvas(ctx);
        });
        assert_eq!(app.cur_slot().huge.wrap_top, (top, 0));
    }
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_line_edit_and_insert_keys() {
    let ctx = egui::Context::default();
    let mut app = make_sakura_app("one\ntwo\ntwo\n\tx\n");
    let alt = egui::Modifiers::ALT;
    let alt_shift = alt | egui::Modifiers::SHIFT;
    let ctrl_alt = alt | mods(true, false);
    let frame = |app: &mut VzEditorApp, m: egui::Modifiers, key: Key| {
        let input = egui::RawInput {
            modifiers: m,
            // Alt と一緒に届く文字は本文に入れない
            events: vec![key_with(key, m), Event::Text("…".into())],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.handle_events(ctx));
    };
    app.cur_buf_mut().set_cursor(0, 1);
    frame(&mut app, alt_shift, Key::ArrowDown);
    assert_eq!(app.cur_buf().text_lines()[..2], ["two", "one"]);
    assert_eq!(app.cur_buf().cursor_pos(), (1, 1));
    frame(&mut app, alt_shift, Key::ArrowUp);
    assert_eq!(app.cur_buf().text_lines()[..2], ["one", "two"]);
    frame(&mut app, alt_shift, Key::ArrowUp);
    assert_eq!(app.status_message, "これより上へは移動できません");

    frame(&mut app, alt, Key::M);
    assert!(app.status_message.contains("2 行以上"));
    app.cur_buf_mut().select_all();
    frame(&mut app, alt, Key::M);
    assert_eq!(app.cur_buf().text_lines(), ["one", "two", "\tx", ""]);

    app.cur_buf_mut().clear_selection();
    app.cur_buf_mut().set_cursor(2, 1);
    frame(&mut app, ctrl_alt, Key::F5);
    assert_eq!(app.cur_buf().line(2), "    x");
    assert_eq!(app.cur_buf().cursor_pos(), (2, 4));

    app.cur_buf_mut().set_cursor(3, 0);
    frame(&mut app, alt, Key::Semicolon);
    let date = app.cur_buf().line(3).into_owned();
    assert!(
        chrono::NaiveDate::parse_from_str(&date, "%Y/%m/%d").is_ok(),
        "{date}"
    );
    app.cur_buf_mut().select_line(3);
    frame(&mut app, alt, Key::Colon);
    let time = app.cur_buf().line(3).into_owned();
    assert!(
        chrono::NaiveTime::parse_from_str(&time, "%H:%M:%S").is_ok(),
        "{time}"
    );
}

#[test]
fn test_copy_path_and_location_keys() {
    let mut app = make_sakura_app("one\ntwo");
    let ctrl = mods(true, false);
    press(&mut app, Key::Backslash, ctrl);
    assert_eq!(app.clipboard_out, None);
    assert!(app.status_message.contains("無題"));

    app.cur_buf_mut().file_path = Some(PathBuf::from(r"\\?\C:\work\a.txt"));
    app.cur_buf_mut().set_cursor(1, 2);
    press(&mut app, Key::Backslash, ctrl);
    assert_eq!(app.clipboard_out.as_deref(), Some(r"C:\work\a.txt"));
    press(&mut app, Key::Quote, ctrl);
    assert_eq!(app.clipboard_out.as_deref(), Some(r"C:\work\a.txt:2:3"));

    // 「=」のキーは、JIS 配列（「^」のキー）のときだけ位置のコピー
    use crate::app::keys::is_copy_location_key;
    assert!(is_copy_location_key(Key::Equals, || true));
    assert!(!is_copy_location_key(Key::Equals, || false));
    assert!(!is_copy_location_key(Key::Plus, || true));
}

#[test]
fn test_ctrl_h_centers_cursor_line() {
    let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let mut app = make_sakura_app(&text);
    let ctx = egui::Context::default();
    let render = |app: &mut VzEditorApp| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.render_editor_canvas(ctx));
    };
    render(&mut app);
    for wrap in [false, true] {
        app.word_wrap = wrap;
        app.cur_buf_mut().set_cursor(100, 0);
        press(&mut app, Key::H, mods(true, false));
        render(&mut app);
        let line_h = f64::from(app.line_height);
        let above = (100.0 * line_h - app.cur_slot().scroll_y) / line_h;
        let half = app.last_visible_lines as f64 / 2.0;
        assert!((above - half).abs() <= 1.0, "{above} / {half}");
        assert!(!app.center_cursor_line);
        // 先頭の行では、文書の先頭より上へは動かない
        app.cur_buf_mut().set_cursor(0, 0);
        press(&mut app, Key::H, mods(true, false));
        render(&mut app);
        assert_eq!(app.cur_slot().scroll_y, 0.0);
    }
    assert_eq!(app.cur_buf().line_count(), 201);
}
