use super::*;

#[test]
fn test_external_change_detect_and_reload() {
    let dir = fresh_test_dir("vz_external_change");
    let path = dir.join("a.txt");
    fs::write(&path, "one\ntwo").unwrap();

    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.active_buf = 0;
    assert!(app.active_external_change().is_none());

    // 自分で保存した変更は外部の変更として扱わない
    app.cur_buf_mut().insert_text("x");
    let p = path.clone();
    app.cur_buf_mut().save_to_path(&p).unwrap();
    assert!(app.active_external_change().is_none());

    // 外部で変更されると検知する。「このまま」と答えた同じ変更は再度尋ねない
    fs::write(&path, "one\ntwo\nthree external").unwrap();
    let stamp = app
        .active_external_change()
        .expect("外部の変更を検知していない");
    app.buffers[0].ignored_stamp = Some(stamp);
    assert!(app.active_external_change().is_none());

    // 再読み込み（未保存の変更は破棄。元に戻すで戻せる）
    app.cur_buf_mut().insert_text("y");
    app.reload_buffer(0);
    assert_eq!(
        app.cur_buf().text_lines(),
        vec!["one", "two", "three external"]
    );
    assert!(!app.cur_buf().dirty);
    assert!(app.buffers[0].ignored_stamp.is_none());
    assert!(app.active_external_change().is_none());
    assert!(app.cur_buf_mut().undo());
    assert_eq!(app.cur_buf().text_lines(), vec!["xyone", "two"]);
    assert!(app.cur_buf().dirty);

    // 削除されたファイルは尋ねない
    fs::remove_file(&path).unwrap();
    assert!(app.active_external_change().is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_external_change_prompts_only_for_the_active_editor_tab() {
    let dir = std::env::temp_dir().join(format!("vz_external_active_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.txt");
    let second = dir.join("second.txt");
    fs::write(&first, "first").unwrap();
    fs::write(&second, "second").unwrap();
    let mut app = make_test_app();
    app.buffers = vec![
        BufferSlot::new(TextBuffer::from_file(&first).unwrap()),
        BufferSlot::new(TextBuffer::from_file(&second).unwrap()),
    ];
    fs::write(&second, "second edited outside").unwrap();

    let ctx = egui::Context::default();
    let check = |app: &mut VzEditorApp| {
        app.last_disk_check = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.check_external_changes(ctx)
        });
    };
    check(&mut app);
    assert_eq!(app.active_buf, 0);
    assert!(app.filer_modal.is_none());

    app.switch_buffer_to(1);
    app.enter_filer();
    check(&mut app);
    assert!(app.filer_modal.is_none());

    app.enter_editor();
    check(&mut app);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmReload { buf_idx: 1, .. })
    ));
    assert_eq!(app.cur_buf().line(0), "second");

    app.switch_buffer_to(0);
    let _ = ctx.run(egui::RawInput::default(), |ctx| app.render_filer_modal(ctx));
    assert!(app.filer_modal.is_none());
    app.switch_buffer_to(1);
    check(&mut app);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmReload { buf_idx: 1, .. })
    ));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_save_and_quit_does_not_overwrite_a_change_from_another_vz() {
    let dir = fresh_test_dir("vz_quit_external_change");
    let path = dir.join("background.txt");
    fs::write(&path, "base").unwrap();
    let mut app = make_test_app();
    let mut background = TextBuffer::from_file(&path).unwrap();
    background.insert_text("B");
    app.buffers = vec![
        BufferSlot::new(TextBuffer::new()),
        BufferSlot::new(background),
    ];
    app.active_buf = 0;
    // 別の VZ が同じファイルを保存した
    let mut other = TextBuffer::from_file(&path).unwrap();
    other.insert_text("A");
    other.save_to_path(&path).unwrap();

    let ctx = egui::Context::default();
    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "Abase");
    assert!(!app.quit_after_save && !app.allow_close);
    assert_eq!(app.active_buf, 1);
    let Some(FilerModal::ConfirmReload {
        buf_idx: 1, stamp, ..
    }) = app.filer_modal
    else {
        panic!("再読み込みの確認を出していない");
    };

    // 「このまま」と答えた後の保存は上書きする
    app.filer_modal = None;
    app.buffers[1].ignored_stamp = Some(stamp);
    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "Bbase");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_save_asks_before_overwriting_an_external_change() {
    let dir = fresh_test_dir("vz_save_external_change");
    let path = dir.join("active.txt");
    fs::write(&path, "base").unwrap();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.active_buf = 0;
    app.cur_buf_mut().insert_text("B");
    fs::write(&path, "outside").unwrap();

    app.trigger_save();
    assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
    assert!(app.cur_buf().dirty);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmReload { buf_idx: 0, .. })
    ));

    // 別名の保存先は対象外
    app.filer_modal = None;
    let other = dir.join("other.txt");
    app.perform_save(other.clone());
    assert_eq!(fs::read_to_string(&other).unwrap(), "Bbase");
    assert!(app.filer_modal.is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_close_buffer_clean_and_dirty() {
    let mut app = make_test_app();
    // Dirty buffer prompts for confirmation
    app.close_current_buffer();
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmCloseBuffer { .. })
    ));
    app.filer_modal = None;

    // Clean buffer closes immediately; last buffer resets to fresh [無題]
    app.cur_buf_mut().dirty = false;
    app.close_current_buffer();
    assert_eq!(app.buffers.len(), 1);
    assert_eq!(app.cur_buf().display_name(), "[無題]");
    assert!(!app.cur_buf().dirty);
}

#[test]
fn test_close_buffer_confirm_three_choices() {
    let dir = fresh_test_dir("vz_close_confirm");
    let path = dir.join("a.txt");
    let ctx = egui::Context::default();
    let input = |key| egui::RawInput {
        events: vec![key_event(key, false)],
        ..Default::default()
    };
    // (キー, 閉じたか, 保存したか)
    for (key, closed, saved) in [
        (Key::Escape, false, false),
        (Key::N, true, false),
        (Key::Enter, true, true),
        (Key::Y, true, true),
    ] {
        fs::write(&path, "old").unwrap();
        let mut app = make_test_app();
        let mut buf = TextBuffer::from_file(&path).unwrap();
        buf.insert_text("new ");
        app.buffers.push(BufferSlot::new(buf));
        app.active_buf = 1;
        app.close_current_buffer();
        let _ = ctx.run(input(key), |ctx| app.render_filer_modal(ctx));
        assert!(app.filer_modal.is_none(), "{key:?}");
        assert_eq!(app.buffers.len() == 1, closed, "{key:?}");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text == "new old", saved, "{key:?}");
        assert!(app.close_after_save.is_none(), "{key:?}");
    }

    // 保存を取り消した・失敗した（未保存のまま）なら閉じない
    let mut app = make_test_app();
    app.close_after_save = Some(app.cur_slot().tab_id);
    app.continue_save_and_close();
    assert_eq!(app.buffers.len(), 1);
    assert!(app.cur_buf().dirty);
    assert!(app.close_after_save.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_shift_f4_closes_buffer() {
    let shift = mods(false, true);
    for sakura in [false, true] {
        let mut app = if sakura {
            make_sakura_app("a")
        } else {
            make_test_app()
        };
        let mut second = TextBuffer::new();
        second.insert_text("b");
        second.dirty = false;
        app.buffers.push(BufferSlot::new(second));
        app.active_buf = 1;
        press(&mut app, Key::F4, mods(true, false));
        assert_eq!(app.buffers.len(), 2, "sakura={sakura}");
        press(&mut app, Key::F4, shift);
        assert_eq!(app.buffers.len(), 1, "sakura={sakura}");
        assert!(app.filer_modal.is_none());

        // 未保存なら確認ダイアログを出す
        app.cur_buf_mut().dirty = true;
        press(&mut app, Key::F4, shift);
        assert!(matches!(
            app.filer_modal,
            Some(FilerModal::ConfirmCloseBuffer { .. })
        ));
    }
}

#[test]
fn test_quit_confirm_for_new_buffer_input() {
    // 新規バッファは入力前なら確認なし
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    assert!(!app.has_any_dirty_buffer());

    // 新規バッファに文字を入力すると終了確認が出る
    app.cur_buf_mut().insert_text("あ");
    assert!(app.has_any_dirty_buffer());
    app.open_quit_confirm();
    assert!(matches!(app.filer_modal, Some(FilerModal::ConfirmQuit)));

    // 無題のバッファは保存先を尋ねる段階になる
    assert_eq!(
        app.save_dirty_buffers_for_quit(),
        QuitSaveStep::NeedSaveAs(0)
    );
}

#[test]
fn test_save_dirty_buffers_for_quit_saves_files() {
    let dir = std::env::temp_dir().join(format!("vz_quit_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("edited.txt");
    std::fs::write(
        &path, "old
",
    )
    .unwrap();

    let mut app = make_test_app();
    let mut buf = TextBuffer::from_file(&path).unwrap();
    buf.insert_text("new ");
    app.buffers = vec![BufferSlot::new(buf)];
    assert!(app.has_any_dirty_buffer());

    assert_eq!(app.save_dirty_buffers_for_quit(), QuitSaveStep::Done);
    assert!(!app.has_any_dirty_buffer());
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .starts_with("new old"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_open_paths_multiple_files_and_dir() {
    let dir = std::env::temp_dir().join(format!("vz_open_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.md");
    std::fs::write(&a, "aaa\n").unwrap();
    std::fs::write(&b, "# b\n").unwrap();

    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];

    // 複数ファイル: 未編集の [無題] を置き換えて2つ開き、最初のファイルを表示
    app.open_paths(vec![a.clone(), b.clone(), dir.join("missing.txt")], false);
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.active_buf, 0);
    assert_eq!(app.cur_buf().display_name(), "a.txt");
    assert!(app.status_message.contains("2 個のファイルを開きました"));
    assert!(app.status_message.contains("missing.txt"));

    // 同じファイルを再ドロップしても重複しない
    app.open_paths(vec![b.clone()], false);
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.active_buf, 1);

    // 存在しないパスは create_missing で新規ファイル
    app.open_paths(vec![dir.join("new.txt")], true);
    assert_eq!(app.buffers.len(), 3);
    assert!(!app.cur_buf().dirty);

    // フォルダだけならファイラーで移動
    app.open_paths(vec![dir.clone()], false);
    assert_eq!(app.mode, AppMode::Filer);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_filer_enter_opens_marked_files() {
    let dir = std::env::temp_dir().join(format!("vz_mark_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["m1.txt", "m2.txt", "m3.txt"] {
        std::fs::write(dir.join(name), name).unwrap();
    }
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app.filer = FilerState::new(dir.clone());
    {
        // ファイラーはフォルダを正規化するため、一覧の項目のパスでマークする
        let pane = app.filer.active_pane_mut();
        let targets: Vec<PathBuf> = pane
            .entries
            .iter()
            .filter(|e| e.name == "m1.txt" || e.name == "m3.txt")
            .map(|e| e.path.clone())
            .collect();
        assert_eq!(targets.len(), 2);
        pane.marked.extend(targets);
    }
    app.filer_open_selected();
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.mode, AppMode::Editor);
    assert!(app.filer.active_pane().marked.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_filer_shift_enter_does_not_open_in_editor() {
    let dir = std::env::temp_dir().join(format!("vz_run_test_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let mut app = make_test_app();
    app.filer = FilerState::new(dir.join("sub"));
    app.mode = AppMode::Filer;
    let pane = app.filer.active_pane_mut();
    pane.cursor = pane.entries.iter().position(|e| e.is_parent).unwrap();
    let before = pane.current_dir.clone();
    let shift_enter = Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![shift_enter],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_filer_events(ctx));
    // Shift+Enter は実行で、Enter（親フォルダへ移動・エディターで開く）にはならない。
    // 実際に OS で開く処理は副作用があるので、ここでは .. を対象にして呼び出し経路だけ確かめる。
    assert_eq!(app.mode, AppMode::Filer);
    assert_eq!(app.filer.active_pane().current_dir, before);
    assert!(app.status_message.contains("実行できません"));
    assert!(app.history.launched_files.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_filer_column_headers_sort_clicked_pane() {
    use vz_core::filer::SortMode;

    let mut app = make_test_app();
    let ctx = egui::Context::default();
    let frame = |app: &mut VzEditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 680.0))),
                events,
                ..Default::default()
            },
            |ctx| app.render_filer_canvas(ctx),
        )
    };
    let output = frame(&mut app, vec![]);
    let click = |app: &mut VzEditorApp, pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(app, vec![Event::PointerMoved(pos), button(true)]);
        frame(app, vec![button(false)]);
    };

    for (label, ascending, descending) in [
        ("名前", SortMode::NameAsc, SortMode::NameDesc),
        ("サイズ", SortMode::SizeAsc, SortMode::SizeDesc),
        ("更新日時", SortMode::ModifiedAsc, SortMode::ModifiedDesc),
    ] {
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label && text.pos.x > 600.0 => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        click(&mut app, pos);
        assert_eq!(app.filer.right.sort_mode, ascending);
        click(&mut app, pos);
        assert_eq!(app.filer.right.sort_mode, descending);
        assert_eq!(app.filer.left.sort_mode, SortMode::NameAsc);
    }
}

#[test]
fn test_filer_launch_history_records_successful_files_only() {
    let dir = std::env::temp_dir().join(format!("vz_launch_history_{}", std::process::id()));
    let subdir = dir.join("sub");
    fs::create_dir_all(&subdir).unwrap();
    let file = dir.join("sample.txt");
    fs::write(&file, "sample").unwrap();
    let history_file = dir.join("history.ini");
    let mut app = make_test_app();
    app.history_file = Some(history_file.clone());
    app.filer = FilerState::new(dir.clone());
    app.mode = AppMode::Filer;

    let pane = app.filer.active_pane_mut();
    pane.cursor = pane
        .entries
        .iter()
        .position(|entry| entry.name == "sample.txt")
        .unwrap();
    app.filer_run_selected(|_| Err("起動に失敗".into()));
    assert!(app.history.launched_files.is_empty());
    app.filer_run_selected(|path| {
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("sample.txt")));
        Ok(())
    });
    // 一時フォルダは 8.3 短縮名（Windows）やシンボリックリンク（macOS）を含むので、実体のパスで比較する。
    let launched: Vec<_> = app
        .history
        .launched_files
        .iter()
        .map(|path| fs::canonicalize(path).unwrap())
        .collect();
    assert_eq!(launched, [fs::canonicalize(&file).unwrap()]);

    let pane = app.filer.active_pane_mut();
    pane.cursor = pane
        .entries
        .iter()
        .position(|entry| entry.name == "sub")
        .unwrap();
    app.filer_run_selected(|path| {
        assert!(path.is_dir());
        Ok(())
    });
    assert_eq!(app.history.launched_files.len(), 1);
    assert!(app.history.files.is_empty());
    assert!(app.history.folders.is_empty());
    assert_eq!(History::load_from(&history_file), app.history);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_markdown_link_to_md_opens_in_vz() {
    let dir = fresh_test_dir("vz_md_link");
    fs::create_dir_all(dir.join("sub")).unwrap();
    let from = dir.join("a.md");
    fs::write(&from, "[b](sub/b%20c.md#x)").unwrap();
    fs::write(dir.join("sub").join("b c.md"), "# B").unwrap();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&from).unwrap())];
    app.cur_slot_mut().markdown.visible = true;
    let ctx = egui::Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        app.open_markdown_link(ctx, "sub/b%20c.md#x");
    });
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.active_buf, 1);
    assert!(app
        .cur_buf()
        .file_path
        .as_ref()
        .unwrap()
        .ends_with("b c.md"));
    assert!(app.cur_slot().markdown.visible);
    // 見つからない Markdown はブラウザへ渡さず知らせる
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        app.open_markdown_link(ctx, "none.md");
    });
    assert_eq!(app.buffers.len(), 2);
    assert!(app.status_message.contains("見つかりません"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_drag_file_tabs_in_the_buffer_strip() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    let dir = std::env::temp_dir().join(format!("vz_file_tab_order_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    app.buffers = ["first.txt", "second.txt", "third.txt"]
        .map(|name| {
            let path = dir.join(name);
            fs::write(&path, name).unwrap();
            BufferSlot::new(TextBuffer::from_file(&path).unwrap())
        })
        .into();
    app.active_buf = 1;
    app.cur_buf_mut().cursor_col = 4;

    let frame = |app: &mut VzEditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
                events,
                ..Default::default()
            },
            |ctx| app.render_buffer_strip(ctx, None),
        )
    };
    let tab_positions = |output: egui::FullOutput| {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().ends_with(".txt") => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let press = |app: &mut VzEditorApp, pos| {
        frame(app, vec![Event::PointerMoved(pos), button(pos, true)]);
    };
    let order = |app: &VzEditorApp| {
        app.buffers
            .iter()
            .map(|slot| slot.buffer.display_name())
            .collect::<Vec<_>>()
    };

    let tabs = tab_positions(frame(&mut app, vec![]));
    let (first, third) = (tabs[0], tabs[2]);
    press(&mut app, first);
    frame(&mut app, vec![Event::PointerMoved(third)]);
    assert_eq!(order(&app), ["first.txt", "second.txt", "third.txt"]);
    frame(&mut app, vec![button(third, false)]);
    assert_eq!(order(&app), ["second.txt", "third.txt", "first.txt"]);
    assert_eq!(app.active_buf, 0);
    assert_eq!(app.cur_buf().cursor_col, 4);

    // レイアウトを更新してから、右から左にも挿入する。
    let tabs = tab_positions(frame(&mut app, vec![]));
    let (left, right) = (tabs[0], tabs[2]);
    press(&mut app, right);
    frame(&mut app, vec![Event::PointerMoved(left)]);
    frame(&mut app, vec![button(left, false)]);
    assert_eq!(order(&app), ["first.txt", "second.txt", "third.txt"]);
    assert_eq!(app.active_buf, 1);

    let tabs = tab_positions(frame(&mut app, vec![]));
    let third = tabs[2];
    let outside = Pos2::new(third.x, 100.0);
    press(&mut app, third);
    frame(&mut app, vec![Event::PointerMoved(outside)]);
    frame(&mut app, vec![button(outside, false)]);
    assert_eq!(order(&app), ["first.txt", "second.txt", "third.txt"]);
    assert_eq!(app.active_buf, 1);

    press(&mut app, third);
    frame(&mut app, vec![button(third, false)]);
    assert_eq!(app.active_buf, 2);

    frame(&mut app, vec![button(third, true)]);
    frame(&mut app, vec![Event::PointerMoved(tabs[0])]);
    frame(&mut app, vec![button(tabs[0], false)]);
    assert_eq!(order(&app), ["third.txt", "first.txt", "second.txt"]);
    assert_eq!(app.active_buf, 0);

    let session_dir = dir.join("session");
    app.save_session(&session_dir).unwrap();
    let mut restored = make_test_app();
    restored.buffers = vec![BufferSlot::new(TextBuffer::new())];
    restored.restore_test_session(&session_dir);
    assert_eq!(order(&restored), ["third.txt", "first.txt", "second.txt"]);
    assert_eq!(restored.active_buf, 0);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_double_click_file_tab_copies_only_the_file_name() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    app.cur_buf_mut().file_path = None;
    let mut file = TextBuffer::new();
    let name = "議事録 final.md";
    file.file_path = Some(PathBuf::from("project").join(name));
    file.dirty = true;
    let mut slot = BufferSlot::new(file);
    slot.markdown.visible = true;
    app.buffers.push(slot);

    let frame = |app: &mut VzEditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
                events,
                ..Default::default()
            },
            |ctx| app.render_buffer_strip(ctx, None),
        )
    };
    let output = frame(&mut app, vec![]);
    let tab_center = |label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().contains(label) => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap()
    };
    let click = |app: &mut VzEditorApp, pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(app, vec![Event::PointerMoved(pos), button(true)]);
        frame(app, vec![button(false)]);
    };

    let file_tab = tab_center("議事録 final.md*[V]");
    click(&mut app, file_tab);
    assert_eq!(app.active_buf, 1);
    assert!(app.clipboard_out.is_none());
    click(&mut app, file_tab);
    assert_eq!(app.clipboard_out.take().as_deref(), Some(name));
    assert_eq!(app.internal_clipboard, name);

    let untitled_tab = tab_center("[無題]");
    click(&mut app, untitled_tab);
    click(&mut app, untitled_tab);
    assert_eq!(app.active_buf, 0);
    assert!(app.clipboard_out.is_none());
    assert_eq!(app.internal_clipboard, name);
}

#[test]
fn test_history_records_open_save_and_filer_moves() {
    let dir = std::env::temp_dir().join(format!("vz_history_app_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let a = dir.join("a.txt");
    let b = sub.join("b.txt");
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    let history_file = dir.join("history.ini");

    let mut app = make_test_app();
    app.history_file = Some(history_file.clone());
    assert!(app.open_file_in_buffer(a.clone()));
    assert!(app.open_file_in_buffer(b.clone()));
    // 開いているファイルへの切替も先頭へ移す
    assert!(app.open_file_in_buffer(a.clone()));
    let files: Vec<PathBuf> = app.history.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(files, vec![a.clone(), b.clone()]);
    assert_eq!(app.history.files[0].encoding, "UTF-8");
    assert_eq!(app.history.folders, vec![dir.clone(), sub.clone()]);

    // 名前を付けて保存も記録する
    let c = sub.join("c.txt");
    app.perform_save(c.clone());
    assert_eq!(app.history.files[0].path, c);
    assert_eq!(app.history.folders[0], sub);

    // ファイラーで入ったフォルダ・親フォルダを記録する
    app.filer_enter_dir(dir.clone()).unwrap();
    app.filer_enter_dir(sub.clone()).unwrap();
    let current = history::normalize(&app.filer.active_pane().current_dir).unwrap();
    assert!(history::same_path(&app.history.folders[0], &current));
    app.filer_go_parent();
    let parent = history::normalize(&app.filer.active_pane().current_dir).unwrap();
    assert!(history::same_path(&app.history.folders[0], &parent));

    // 他のプロセスと同じファイルを共有する
    assert_eq!(History::load_from(&history_file), app.history);

    // 状態の復元で開き直したファイルは記録しない
    let before = app.history.clone();
    let mut restored = restore::tool_entry(EntryKind::File, false, Some(b.clone()));
    restored.active = true;
    app.restore_entries(&[restored]);
    assert_eq!(app.history, before);
    assert!(!app.history_paused);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_recent_menus_open_history_entries() {
    let dir = fresh_test_dir("vz_history_menu");
    let a = dir.join("a.txt");
    fs::write(&a, "a").unwrap();
    let ctx = egui::Context::default();
    let press = |app: &mut VzEditorApp, key: Key| {
        let raw = egui::RawInput {
            events: vec![key_with(key, egui::Modifiers::NONE)],
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| app.handle_events(ctx));
    };
    let submenu = |app: &VzEditorApp, name: &str| -> (usize, Vec<MenuEntry>) {
        app.build_menu_entries(TopMenu::File)
            .into_iter()
            .enumerate()
            .find_map(|(i, e)| match e {
                MenuEntry::Submenu { label, items } if label == name => Some((i, items)),
                _ => None,
            })
            .unwrap()
    };

    let mut app = make_test_app();
    // 履歴が無ければ選べない 1 行だけ
    let (_, items) = submenu(&app, "最近使ったファイル");
    assert!(matches!(
        items.as_slice(),
        [MenuEntry::Item { enabled: false, .. }]
    ));

    for i in 0..40 {
        app.history.apply(Visit::File(
            &dir.join(format!("missing{i}.txt")),
            "Shift_JIS",
        ));
    }
    app.history.apply(Visit::File(&a, "UTF-8"));
    app.history.apply(Visit::Folder(&dir));
    let (file_idx, items) = submenu(&app, "最近使ったファイル");
    assert_eq!(items.len(), 36);
    let MenuEntry::Recent { label, checked, .. } = &items[0] else {
        panic!("history row expected");
    };
    assert_eq!(label, &format!("0 {}  [UTF-8]", a.display()));
    assert!(!checked);
    assert!(matches!(&items[10], MenuEntry::Recent { label, .. } if label.starts_with("A ")));
    assert!(matches!(&items[35], MenuEntry::Recent { label, .. } if label.starts_with("Z ")));

    // アクセスキー 0 で開き、開いているファイルに印が付く
    app.open_top_menu(TopMenu::File);
    app.menu_selected_idx = file_idx;
    press(&mut app, Key::ArrowRight);
    assert_eq!(app.open_submenu, Some(file_idx));
    press(&mut app, Key::Num0);
    assert_eq!(app.open_menu, None);
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));
    let (_, items) = submenu(&app, "最近使ったファイル");
    assert!(matches!(&items[0], MenuEntry::Recent { checked: true, .. }));

    // 無いファイルは開かずに知らせる
    let buffers = app.buffers.len();
    let missing = app.history.files[1].clone();
    app.execute_menu_action(&ctx, MenuAction::OpenRecentFile(1));
    assert_eq!(app.buffers.len(), buffers);
    assert!(app.status_message.starts_with("ファイルが見つかりません"));
    assert_eq!(app.history.files[0], missing);

    // フォルダーはファイラーで開く
    app.history.apply(Visit::Folder(&dir.join("missing")));
    let (folder_idx, items) = submenu(&app, "最近使ったフォルダー");
    assert!(
        matches!(&items[1], MenuEntry::Recent { label, checked: false, .. } if label == &format!("1 {}", dir.display()))
    );
    app.open_top_menu(TopMenu::File);
    app.open_submenu = Some(folder_idx);
    app.submenu_selected_idx = 1;
    press(&mut app, Key::Enter);
    assert_eq!(app.mode, AppMode::Filer);
    assert_eq!(app.history.folders[0], dir);
    // 一時フォルダがジャンクションやシンボリックリンクを経由していても、実体のパスで比較する。
    assert_eq!(
        app.filer.active_pane().current_dir,
        dir.canonicalize().unwrap()
    );

    let missing_launch = dir.join("missing.exe");
    app.history.apply(Visit::LaunchFile(&missing_launch));
    app.history.apply(Visit::LaunchFile(&a));
    let (launch_idx, items) = submenu(&app, "最近起動したファイル");
    assert!(matches!(
        &items[1],
        MenuEntry::Recent { label, .. } if label == &format!("1 {}", missing_launch.display())
    ));
    app.open_top_menu(TopMenu::File);
    app.open_submenu = Some(launch_idx);
    press(&mut app, Key::Num1);
    assert_eq!(app.open_menu, None);
    assert_eq!(app.history.launched_files, [missing_launch, a]);
    assert!(app.status_message.starts_with("ファイルが見つかりません"));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_favorite_buffer_and_folder_are_marked_in_recent_menus() {
    let dir = fresh_test_dir("vz_history_favorite");
    let a = dir.join("a.txt");
    fs::write(&a, "a").unwrap();
    let mut app = make_test_app();
    app.open_file_in_buffer(a.clone());
    app.history.apply(Visit::File(&dir.join("b.txt"), "UTF-8"));
    app.toggle_favorite_buffer(app.active_buf);
    assert!(app.status_message.starts_with("お気に入りにしました"));
    app.toggle_favorite_folder(dir.clone());
    let labels = |app: &VzEditorApp, name: &str| -> Vec<String> {
        app.build_menu_entries(TopMenu::File)
            .into_iter()
            .find_map(|e| match e {
                MenuEntry::Submenu { label, items } if label == name => Some(items),
                _ => None,
            })
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Recent { label, .. } => Some(label),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        labels(&app, "最近使ったファイル")[0],
        format!("0 ★{}  [UTF-8]", a.display())
    );
    assert_eq!(
        labels(&app, "最近使ったフォルダー")[0],
        format!("0 ★{}", dir.display())
    );

    // もう一度で外れる。無題のバッファはお気に入りにできない
    app.toggle_favorite_buffer(app.active_buf);
    assert!(app.status_message.starts_with("お気に入りから外しました"));
    assert_eq!(app.history.favorite_files, 0);
    app.new_empty_buffer();
    app.toggle_favorite_buffer(app.active_buf);
    assert_eq!(app.status_message, "無題のバッファはお気に入りにできません");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_delete_removes_selected_recent_entries_and_saves_history() {
    let dir = std::env::temp_dir().join(format!("vz_history_delete_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("history.ini");
    let recent_file = dir.join("a.txt");
    fs::write(&recent_file, "a").unwrap();
    let newer_file = dir.join("b.txt");
    let newer_folder = dir.join("newer");
    let ctx = egui::Context::default();
    {
        let mut app = make_test_app();
        app.history_file = Some(file.clone());
        app.record_history(&[
            Visit::File(&recent_file, "UTF-8"),
            Visit::File(&newer_file, "UTF-8"),
            Visit::Folder(&dir),
            Visit::Folder(&newer_folder),
            Visit::LaunchFile(&recent_file),
            Visit::LaunchFile(&newer_file),
        ]);
        app.open_top_menu(TopMenu::File);
        let entries = app.build_menu_entries(TopMenu::File);
        for name in [
            "最近使ったファイル",
            "最近使ったフォルダー",
            "最近起動したファイル",
        ] {
            app.open_submenu = entries.iter().position(
                |entry| matches!(entry, MenuEntry::Submenu { label, .. } if *label == name),
            );
            assert!(app.open_submenu.is_some());
            app.submenu_selected_idx = 1;
            let mut release = key_with(Key::Delete, egui::Modifiers::NONE);
            if let Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            let _ = ctx.run(
                egui::RawInput {
                    events: vec![key_with(Key::Delete, egui::Modifiers::NONE), release],
                    ..Default::default()
                },
                |ctx| app.handle_events(ctx),
            );
            assert_eq!(app.open_menu, Some(TopMenu::File));
            assert!(app.open_submenu.is_some());
            assert_eq!(app.submenu_selected_idx, 0);
        }
        assert_eq!(app.history.files.len(), 1);
        assert_eq!(app.history.files[0].path, newer_file);
        assert_eq!(app.history.folders, vec![newer_folder.clone()]);
        assert_eq!(
            app.history.launched_files,
            std::slice::from_ref(&newer_file)
        );
        assert_eq!(History::load_from(&file), app.history);
        assert!(recent_file.is_file());
        assert!(dir.is_dir());
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// ページ内リンクと `別ファイル.md#見出し` は、位置を測ってから見出しへスクロールする
#[test]
fn test_markdown_heading_links_scroll_to_heading() {
    let dir = fresh_test_dir("vz_md_anchor");
    fs::create_dir_all(&dir).unwrap();
    let filler = "本文\n\n".repeat(80);
    let from = dir.join("a.md");
    fs::write(&from, format!("# 先頭\n\n{filler}## 目的 地\n\n{filler}")).unwrap();
    let other = dir.join("b.md");
    fs::write(&other, format!("# B\n\n{filler}## Step 2\n\n{filler}")).unwrap();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&from).unwrap())];
    app.cur_slot_mut().markdown.visible = true;
    app.markdown_toc = true;
    let ctx = egui::Context::default();
    let frame = |app: &mut VzEditorApp, url: Option<&str>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            if let Some(url) = url {
                app.open_markdown_link(ctx, url);
            }
            app.render_markdown_canvas(ctx);
        });
    };

    // 目次は上端の見出しを示す。開いた直後は最初の見出し
    frame(&mut app, None);
    frame(&mut app, None);
    assert_eq!(app.cur_slot().markdown.toc_current, Some(0));
    for (url, buffer, heading) in [
        ("#%E7%9B%AE%E7%9A%84-%E5%9C%B0", 0, 1),
        ("#先頭", 0, 0),
        ("b.md#step-2", 1, 1),
    ] {
        frame(&mut app, Some(url));
        for _ in 0..3 {
            frame(&mut app, None);
        }
        assert_eq!(app.active_buf, buffer, "{url}");
        let view = &app.cur_slot().markdown;
        assert_eq!(view.jump, None, "{url}");
        assert_eq!(view.toc_current, Some(heading), "{url}");
        assert_eq!(view.scroll_y > 500.0, heading == 1, "{url}");
    }

    let scroll = app.cur_slot().markdown.scroll_y;
    frame(&mut app, Some("#none"));
    assert_eq!(app.cur_slot().markdown.scroll_y, scroll);
    assert!(app.status_message.contains("見出しが見つかりません"));
    frame(&mut app, Some("#"));
    assert_eq!(app.cur_slot().markdown.scroll_y, 0.0);
    let _ = fs::remove_dir_all(&dir);
}

/// Markdown ビューの 1 フレーム。マウスの操作などを渡せる
fn md_frame(app: &mut VzEditorApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 600.0),
        )),
        time: Some(time),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.render_markdown_canvas(ctx));
}

fn markdown_app(text: &str) -> VzEditorApp {
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_text(text))];
    app.cur_slot_mut().markdown.visible = true;
    app
}

/// ビューのまま表示した文字を検索し、見えていない一致・横に長いコードと表の中までスクロールする
#[test]
fn test_markdown_view_search_scrolls_to_hits() {
    let filler = "本文\n\n".repeat(200);
    let table: String = (0..300).map(|i| format!("| r{i} | x |\n")).collect();
    let mut app = markdown_app(&format!(
        "# 先頭\n\n**目**印 1\n\n{filler}| a | b |\n|---|---|\n{table}\n{filler}```text\n{}目印 2\n```\n",
        "x ".repeat(400)
    ));
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut settle = |app: &mut VzEditorApp| {
        for _ in 0..6 {
            time += 0.1;
            md_frame(app, &ctx, time, Vec::new());
        }
    };
    settle(&mut app);
    let selected = |app: &VzEditorApp| app.markdown_selected_text().unwrap_or_default();

    app.open_search_dialog(SearchDialog::Find);
    app.search.query = "目印".into();
    app.repeat_search(false);
    settle(&mut app);
    // 書式の境目をまたいでも、表示した文字で一致する
    assert!(app.is_markdown_view());
    assert_eq!(selected(&app), "目印");
    assert_eq!(app.cur_slot().markdown.scroll_y, 0.0);

    app.repeat_search(false);
    settle(&mut app);
    let view = &app.cur_slot().markdown;
    assert!(view.scroll_y > view.max_scroll_y - 600.0);
    assert_eq!(view.jump, None);

    app.search.query = "r250".into();
    app.repeat_search(true);
    settle(&mut app);
    let row = app.cur_slot().markdown.scroll_y;
    app.search.query = "r10".into();
    app.repeat_search(true);
    settle(&mut app);
    assert_eq!(selected(&app), "r10");
    let first = app.cur_slot().markdown.scroll_y;
    assert!(row - first > 3000.0, "{first} {row}");

    app.search.query = "無い語".into();
    app.repeat_search(false);
    assert!(app.status_message.contains("見つかりません"));
    assert!(app.is_markdown_view());

    // 置換のダイアログでは、これまでどおり編集画面で探す
    app.search.close();
    app.open_search_dialog(SearchDialog::Replace);
    app.search.query = "r10".into();
    app.repeat_search(false);
    assert!(!app.is_markdown_view());
    assert_eq!(app.cur_buf().selected_text().as_deref(), Some("r10"));
}

/// ドラッグ・ダブルクリックで選択してコピーし、Esc で解除する。選択が無ければ全文をコピーする
#[test]
fn test_markdown_view_selection_copy() {
    let source = "abc def\n\nghi **jkl**";
    let mut app = markdown_app(source);
    let ctx = egui::Context::default();
    md_frame(&mut app, &ctx, 0.0, Vec::new());
    md_frame(&mut app, &ctx, 0.1, Vec::new());
    let button = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    app.sakura_copy();
    assert_eq!(app.clipboard_out.as_deref(), Some(source));

    // 余白から余白まで引くと、間の文字がすべて入る
    let (from, to) = (egui::pos2(5.0, 25.0), egui::pos2(880.0, 500.0));
    md_frame(
        &mut app,
        &ctx,
        1.0,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    md_frame(&mut app, &ctx, 1.1, vec![egui::Event::PointerMoved(to)]);
    md_frame(&mut app, &ctx, 1.2, Vec::new());
    md_frame(&mut app, &ctx, 1.3, vec![button(to, false)]);
    md_frame(&mut app, &ctx, 1.4, Vec::new());
    app.sakura_copy();
    assert_eq!(app.clipboard_out.as_deref(), Some("abc def\n\nghi jkl"));

    app.handle_sakura_key(egui::Key::Escape, egui::Modifiers::NONE, true);
    assert!(!app.markdown_has_selection());
    assert_eq!(app.mode, AppMode::Editor);

    let word = egui::pos2(40.0, 25.0);
    for i in 0..2 {
        let time = 3.0 + f64::from(i) * 0.1;
        md_frame(
            &mut app,
            &ctx,
            time,
            vec![egui::Event::PointerMoved(word), button(word, true)],
        );
        md_frame(&mut app, &ctx, time + 0.05, vec![button(word, false)]);
    }
    assert_eq!(app.markdown_selected_text().as_deref(), Some("abc"));

    app.handle_sakura_key(egui::Key::A, egui::Modifiers::CTRL, true);
    assert_eq!(
        app.markdown_selected_text().as_deref(),
        Some("abc def\n\nghi jkl")
    );
    // 文書が変われば、古い選択は残さない
    app.cur_buf_mut().insert_text("x");
    md_frame(&mut app, &ctx, 5.0, Vec::new());
    assert!(!app.markdown_has_selection());
}

/// 段落の途中から表のセルまで、上下どちらへ引いても同じ範囲になる
#[test]
fn test_markdown_view_drag_between_blocks() {
    let mut app = markdown_app("abc def\n\n- item\n\n|h1|h2|\n|--|-:|\n|x y|z w|\n\nend");
    let ctx = egui::Context::default();
    md_frame(&mut app, &ctx, 0.0, Vec::new());
    md_frame(&mut app, &ctx, 0.1, Vec::new());
    // 描いた文字の位置から、押す点と離す点を決める
    let find = |app: &mut VzEditorApp, label: &str| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        };
        let full = ctx.run(input, |ctx| app.render_markdown_canvas(ctx));
        full.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap()
    };
    let from = find(&mut app, "abc def").center();
    let to = find(&mut app, "x y").right_center() + egui::vec2(30.0, 0.0);
    for (from, to, time) in [(from, to, 1.0), (to, from, 3.0)] {
        let button = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        md_frame(
            &mut app,
            &ctx,
            time,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        for step in 1..=5 {
            let pos = from + (to - from) * (step as f32 / 5.0);
            let events = vec![egui::Event::PointerMoved(pos)];
            md_frame(&mut app, &ctx, time + 0.1 * f64::from(step), events);
        }
        md_frame(&mut app, &ctx, time + 0.6, vec![button(to, false)]);
        let text = app.markdown_selected_text().unwrap();
        let (head, rest) = text.split_once('\n').unwrap();
        assert!(
            "abc def".ends_with(head) && (3..=4).contains(&head.len()),
            "{text}"
        );
        assert_eq!(rest, "\nitem\n\nh1\th2\nx y");
    }
}

#[test]
fn test_markdown_html_export_writes_current_text() {
    let dir = fresh_test_dir("vz_md_export");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("a.md");
    fs::write(&source, "# 題\n\n本文\n").unwrap();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&source).unwrap())];
    app.cur_buf_mut().set_cursor(2, 2);
    app.cur_buf_mut().insert_text("を編集中");
    assert!(app.can_export_html());
    let tab_id = app.cur_slot().tab_id;

    let (send, receive) = std::sync::mpsc::channel();
    app.pending_dialog = Some(receive);
    app.html_export = Some((tab_id, dir.join("a.html")));
    send.send(DialogResult::SavePath(Some(dir.join("a.html"))))
        .unwrap();
    app.poll_dialog();
    let html = fs::read_to_string(dir.join("a.html")).unwrap();
    assert!(html.contains("<title>題</title>"), "{html}");
    assert!(html.contains("<p>本文を編集中</p>"), "{html}");
    assert!(app.html_export.is_none());
    assert!(app.cur_buf().dirty, "本文は保存しない");
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(source.as_path()));

    // 開いている Markdown は上書きしない
    app.export_html(tab_id, &source);
    assert_eq!(fs::read_to_string(&source).unwrap(), "# 題\n\n本文\n");
    assert!(app.status_message.contains("書き出せません"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn launch_targets_open_at_the_requested_position() {
    let dir = fresh_test_dir("vz_launch_goto");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    fs::write(&a, "one\ntwo\nthree").unwrap();
    fs::write(&b, "あいう\nえお").unwrap();
    let target = |path: &Path, pos| OpenTarget {
        path: path.to_path_buf(),
        pos,
    };
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app.open_targets(vec![
        target(&a, Some((1, 2))),
        target(&b, Some((99, 99))),
        target(&dir.join("new.txt"), Some((5, 0))),
    ]);
    // 最初のファイルを表示し、範囲外の位置は文書の中へ収める
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));
    let cursors: Vec<_> = app.buffers.iter().map(|s| s.buffer.cursor_pos()).collect();
    assert_eq!(cursors, [(1, 2), (1, 2), (0, 0)]);
    assert!(app.need_scroll_to_cursor);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_menu_reload_warns_only_when_changes_would_be_lost() {
    let dir = fresh_test_dir("vz_menu_reload");
    let path = dir.join("a.txt");
    fs::write(&path, "one").unwrap();
    let ctx = egui::Context::default();
    let reload_item = |app: &VzEditorApp| {
        let items = app.build_menu_entries(TopMenu::File);
        let at = |want: MenuAction| {
            items
                .iter()
                .position(|item| matches!(item, MenuEntry::Item { action, .. } if *action == want))
        };
        let (open, reload) = (at(MenuAction::OpenFile), at(MenuAction::ReloadFile));
        assert_eq!(reload, open.map(|i| i + 1));
        matches!(items[reload.unwrap()], MenuEntry::Item { enabled, .. } if enabled)
    };
    let press = |app: &mut VzEditorApp, key: Key| {
        let events = vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.render_filer_modal(ctx));
    };

    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app.active_buf = 0;
    assert!(!reload_item(&app));
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    assert!(reload_item(&app));

    // 未保存の変更が無ければ、尋ねずに読み直す
    fs::write(&path, "two").unwrap();
    app.execute_menu_action(&ctx, MenuAction::ReloadFile);
    assert!(app.filer_modal.is_none());
    assert_eq!(app.cur_buf().text_lines(), vec!["two"]);

    // 未保存の変更があれば警告し、キャンセルでは何も変えない
    app.cur_buf_mut().insert_text("x");
    app.execute_menu_action(&ctx, MenuAction::ReloadFile);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmDiscardReload { buf_idx: 0 })
    ));
    press(&mut app, Key::N);
    assert!(app.filer_modal.is_none());
    assert_eq!(app.cur_buf().text_lines(), vec!["xtwo"]);
    assert!(app.cur_buf().dirty);

    // 「再読み込み」で破棄し、元に戻すで取り戻せる
    app.execute_menu_action(&ctx, MenuAction::ReloadFile);
    press(&mut app, Key::Y);
    assert!(app.filer_modal.is_none());
    assert_eq!(app.cur_buf().text_lines(), vec!["two"]);
    assert!(!app.cur_buf().dirty);
    assert!(app.cur_buf_mut().undo());
    assert_eq!(app.cur_buf().text_lines(), vec!["xtwo"]);

    // 読めないときは内容を残す
    fs::remove_file(&path).unwrap();
    app.reload_buffer(0);
    assert_eq!(app.cur_buf().text_lines(), vec!["xtwo"]);
    assert!(app.status_message.starts_with("再読み込みできません"));

    // 巨大ファイルは「元に戻す」で戻せないことを伝える
    fs::write(&path, "abc\n").unwrap();
    app.buffers = vec![BufferSlot::new(TextBuffer::open_huge(&path).unwrap())];
    app.cur_buf_mut().huge_mut().unwrap().wait_index();
    app.cur_buf_mut().insert_text("x");
    app.execute_menu_action(&ctx, MenuAction::ReloadFile);
    assert!(app.discard_on_reload_text(0).contains("戻せません"));
    press(&mut app, Key::Y);
    // 小さく、混在もないので、読み直すと通常の表示になる
    assert!(!app.cur_buf().is_huge() && !app.cur_buf().dirty);
    assert_eq!(app.cur_buf().text_lines(), ["abc", ""]);
    app.buffers.clear();
    app.buffers.push(BufferSlot::new(TextBuffer::new()));
    fs::remove_dir_all(&dir).unwrap();
}

/// F5 で再読み込み、Alt+Enter でプロパティ（エディター画面だけ）
#[test]
fn test_f5_reloads_and_alt_enter_shows_properties() {
    let dir = fresh_test_dir("vz_reload_properties_keys");
    let path = dir.join("a.txt");
    fs::write(&path, "one").unwrap();
    let send = |app: &mut VzEditorApp, event: Event, modifiers: egui::Modifiers| {
        let input = egui::RawInput {
            events: vec![event],
            modifiers,
            ..Default::default()
        };
        // 離していないキーは egui がリピート扱いにするので、毎回新しい Context で送る
        let ctx = egui::Context::default();
        let _ = ctx.run(input, |ctx| app.handle_events(ctx));
    };
    let none = egui::Modifiers::NONE;
    let alt = egui::Modifiers::ALT;

    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.active_buf = 0;
    fs::write(&path, "two").unwrap();
    // Ctrl+F5 では読み直さない
    let ctrl = mods(true, false);
    send(&mut app, key_with(Key::F5, ctrl), ctrl);
    assert_eq!(app.cur_buf().text_lines(), ["one"]);
    send(&mut app, key_with(Key::F5, none), none);
    assert_eq!(app.cur_buf().text_lines(), ["two"]);
    assert!(app.filer_modal.is_none());

    // 未保存の変更があれば確認する
    app.cur_buf_mut().insert_text("x");
    send(&mut app, key_with(Key::F5, none), none);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmDiscardReload { buf_idx: 0 })
    ));
    assert_eq!(app.cur_buf().text_lines(), ["xtwo"]);
    app.filer_modal = None;

    // Alt+Enter は改行を入れずにプロパティを開く
    send(&mut app, key_event(Key::Enter, true), alt);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::FileProperties { .. })
    ));
    assert_eq!(app.cur_buf().text_lines(), ["xtwo"]);
    app.filer_modal = None;

    // ファイラーでは開かない
    app.mode = AppMode::Filer;
    send(&mut app, key_event(Key::Enter, true), alt);
    assert!(app.filer_modal.is_none());
    assert_eq!(app.mode, AppMode::Filer);

    // 無題では理由を表示する
    app.mode = AppMode::Editor;
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    send(&mut app, key_with(Key::F5, none), none);
    assert!(app.status_message.contains("再読み込みできません"));
    send(&mut app, key_event(Key::Enter, true), alt);
    assert!(app.filer_modal.is_none());
    assert!(app.status_message.contains("プロパティを表示できません"));
    fs::remove_dir_all(&dir).unwrap();
}

/// 保存先を選んでいる間にタブを切り替えても、尋ねたときのタブを選んだ文字コードで保存する
#[test]
fn test_save_dialog_saves_the_tab_that_asked() {
    let dir = fresh_test_dir("vz_save_target");
    let mut app = make_test_app();
    app.buffers = ["first\n", "second\n"]
        .map(|text| {
            let mut buf = TextBuffer::from_text(text);
            buf.dirty = true;
            BufferSlot::new(buf)
        })
        .into();
    app.active_buf = 0;
    let answer = |app: &mut VzEditorApp, result| {
        let (send, receive) = std::sync::mpsc::channel();
        send.send(result).unwrap();
        app.pending_dialog = Some(receive);
        app.poll_dialog();
    };
    let target = |app: &VzEditorApp, idx: usize, encoding| {
        Some(SaveTarget {
            content_id: app.buffers[idx].content_id,
            encoding,
        })
    };

    // 取り消しても文字コードは変わらない
    let sjis = Some(TextEncoding::ShiftJis);
    app.save_target = target(&app, 0, sjis);
    answer(&mut app, DialogResult::SavePath(None));
    assert_eq!(app.buffers[0].buffer.encoding, TextEncoding::Utf8);

    app.save_target = target(&app, 0, sjis);
    app.active_buf = 1;
    let path = dir.join("a.txt");
    answer(&mut app, DialogResult::SavePath(Some(path.clone())));
    assert_eq!(fs::read_to_string(&path).unwrap(), "first\n");
    assert_eq!(app.buffers[0].buffer.file_path.as_deref(), Some(&*path));
    assert_eq!(app.buffers[0].buffer.encoding, TextEncoding::ShiftJis);
    assert!(app.buffers[1].buffer.dirty && app.buffers[1].buffer.file_path.is_none());
    assert_eq!(app.active_buf, 1);

    // 組み込みの入力欄に切り替わっても覚えている。「保存して閉じる」は入力を待つ
    app.close_after_save = Some(app.buffers[1].tab_id);
    app.save_target = target(&app, 1, None);
    answer(&mut app, DialogResult::Unavailable { is_save: true });
    app.continue_save_and_close();
    assert!(app.close_after_save.is_some());
    let prompt = app.inline_prompt.take().unwrap();
    app.active_buf = 0;
    app.save_to_chosen_path(prompt.save_target.unwrap(), dir.join("b.txt"), true);
    assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "second\n");
    app.continue_save_and_close();
    assert_eq!(app.buffers.len(), 1);

    // 尋ねたタブが閉じられていれば何も書かない
    let other = dir.join("c.txt");
    app.save_target = Some(SaveTarget {
        content_id: usize::MAX,
        encoding: None,
    });
    answer(&mut app, DialogResult::SavePath(Some(other.clone())));
    assert!(!other.exists());
    fs::remove_dir_all(dir).unwrap();
}

/// 開いた後にほかのプログラムが作ったファイルや、入力欄で指定した既存のファイルは、確認してから上書きする。
/// 別のタブで開いているファイルには保存しない
#[test]
fn test_save_confirms_before_overwriting_another_file() {
    let dir = fresh_test_dir("vz_overwrite_confirm");
    let ctx = egui::Context::default();
    let press = |app: &mut VzEditorApp, key| {
        let input = egui::RawInput {
            events: vec![key_event(key, false)],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.render_filer_modal(ctx));
    };
    let is_asking = |app: &VzEditorApp| {
        matches!(
            app.filer_modal,
            Some(FilerModal::ConfirmOverwriteSave { .. })
        )
    };
    let new = dir.join("new.txt");
    let mut app = make_test_app();
    app.open_paths(vec![new.clone()], true);
    app.cur_buf_mut().insert_text("mine");
    fs::write(&new, "theirs").unwrap();
    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    assert!(is_asking(&app) && app.quit_after_save);
    press(&mut app, Key::Escape);
    assert!(app.filer_modal.is_none() && !app.quit_after_save && app.cur_buf().dirty);
    assert_eq!(fs::read_to_string(&new).unwrap(), "theirs");
    app.trigger_save();
    // 続けて押した Enter では上書きしない
    press(&mut app, Key::Enter);
    assert!(is_asking(&app));
    press(&mut app, Key::Y);
    assert_eq!(fs::read_to_string(&new).unwrap(), "mine");
    assert!(!app.cur_buf().dirty);
    app.trigger_save();
    assert!(app.filer_modal.is_none());

    let other = dir.join("other.txt");
    fs::write(&other, "other").unwrap();
    let target = SaveTarget {
        content_id: app.cur_slot().content_id,
        encoding: None,
    };
    app.save_to_chosen_path(target, other.clone(), true);
    assert!(is_asking(&app));
    press(&mut app, Key::N);

    app.open_paths(vec![other.clone()], true);
    let opened = app.active_buf;
    app.cur_buf_mut().insert_text("edited ");
    app.save_to_chosen_path(target, other.clone(), true);
    app.save_to_chosen_path(target, other.clone(), false);
    assert!(app.filer_modal.is_none());
    assert!(app.status_message.contains("別のタブ"));
    assert_eq!(fs::read_to_string(&other).unwrap(), "other");
    assert!(app.buffers[opened].buffer.dirty);

    // 衝突した内容を別の名前で保存したら、衝突として扱うのをやめる
    let mut buf = TextBuffer::from_text("conflict");
    buf.dirty = true;
    app.add_buffer(buf);
    app.cur_slot_mut().conflict_of = Some(other);
    app.perform_save(dir.join("resolved.txt"));
    assert!(app.cur_slot().conflict_of.is_none());
    fs::remove_dir_all(dir).unwrap();
}

/// 左のタブが閉じても表示中のタブは変わらない
#[test]
fn test_closing_a_left_tab_keeps_the_active_tab() {
    let mut app = make_test_app();
    app.buffers = ["a", "b", "c"]
        .map(|text| BufferSlot::new(TextBuffer::from_text(text)))
        .into();
    app.active_buf = 1;
    app.force_close_buffer(0);
    assert_eq!(app.cur_buf().line(0), "b");
    app.force_close_buffer(1);
    assert_eq!(app.cur_buf().line(0), "b");
}

/// 無題に入力して Undo で空に戻しても、終了せずにやり直せる
#[test]
fn test_undoing_to_empty_does_not_quit() {
    let mut app = make_sakura_app("");
    let ctx = egui::Context::default();
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app.type_text("a");
    app.close_if_workspace_emptied(&ctx);
    app.menu_undo();
    assert!(!app.cur_buf().dirty);
    app.close_if_workspace_emptied(&ctx);
    assert!(!app.allow_close);
    app.menu_redo();
    assert_eq!(app.cur_buf().line(0), "a");
}

/// Markdown ビューの表示中も Ctrl+S で保存できる
#[test]
fn test_markdown_view_saves_with_ctrl_s() {
    let dir = fresh_test_dir("vz_md_view_save");
    let path = dir.join("a.md");
    fs::write(&path, "# a\n").unwrap();
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.type_text("x");
    app.cur_slot_mut().markdown.visible = true;
    assert!(app.handle_sakura_key(Key::S, egui::Modifiers::CTRL, true));
    assert_eq!(fs::read_to_string(&path).unwrap(), "x# a\n");
    assert!(!app.cur_buf().dirty);
    fs::remove_dir_all(dir).unwrap();
}
