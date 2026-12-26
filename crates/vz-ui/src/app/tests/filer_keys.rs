use super::*;

#[test]
fn test_filer_f11_change_dir() {
    let dir = fresh_test_dir("vz_filer_change_dir");
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let mut app = make_test_app();
    app.mode = AppMode::Filer;
    app.filer_enter_dir(dir.clone()).unwrap();
    let base = app.filer.active_pane().current_dir.clone();

    // F11 で現在のフォルダを入れたダイアログを開く
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![key_event(Key::F11, false)],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_events(ctx));
    let Some(FilerModal::ChangeDir { input, .. }) = &app.filer_modal else {
        panic!("フォルダ移動のダイアログを開いていない");
    };
    assert_eq!(input, &super::filer_view::filer_dir_label(&base));
    app.filer_modal = None;

    // 相対パスで移り、.. で戻る
    app.filer_change_dir("sub");
    let current = app.filer.active_pane().current_dir.clone();
    assert!(current.ends_with("sub"), "{current:?}");
    app.filer_change_dir("..");
    assert_eq!(app.filer.active_pane().current_dir, base);

    // 存在しないフォルダは移らずエラーを表示する
    app.filer_change_dir("none");
    assert_eq!(app.filer.active_pane().current_dir, base);
    assert!(app.status_message.starts_with("フォルダ移動エラー"));

    // 絶対パス
    app.filer_change_dir(&sub.display().to_string());
    assert!(app.filer.active_pane().current_dir.ends_with("sub"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_filer_name_bar_shows_selected_name() {
    let dir = fresh_test_dir("vz_filer_name_bar");
    // Linux のファイル名の上限は 255 バイト（UTF-8 で 1 文字 3 バイト）
    let long = format!("{}.txt", "長いファイル名".repeat(10));
    fs::write(dir.join(&long), "x").unwrap();
    let mut app = make_test_app();
    app.mode = AppMode::Filer;
    app.filer_enter_dir(dir.clone()).unwrap();

    // 先頭は親フォルダ、次がファイル
    assert_eq!(app.filer_selected_name(), "..");
    app.filer.active_pane_mut().move_down();
    assert_eq!(app.filer_selected_name(), long);

    // F キー欄と一緒に描いても落ちない
    let ctx = egui::Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        app.render_fkey_bar(ctx);
        app.render_filer_canvas(ctx);
    });

    let _ = fs::remove_dir_all(&dir);
}

/// 開いているファイルは、名前変更・フォルダの移動の後も新しいパスに保存する
#[test]
fn test_open_buffers_follow_rename_and_move() {
    let dir = fresh_test_dir("vz_filer_follow");
    fs::create_dir_all(dir.join("d/in")).unwrap();
    for name in ["a.txt", "d/in/c.txt", "huge.txt"] {
        fs::write(dir.join(name), "x\n").unwrap();
    }
    let mut app = make_test_app();
    // ファイラーの正規化したパスと違う表記で開く
    // （Windows は、対応付け中の巨大ファイルを含むフォルダの名前を変えられない）
    let mut huge = TextBuffer::open_huge(&dir.join("huge.txt")).unwrap();
    huge.huge_mut().unwrap().wait_index();
    app.buffers = vec![
        BufferSlot::new(TextBuffer::from_file(&dir.join("a.txt")).unwrap()),
        BufferSlot::new(TextBuffer::from_file(&dir.join("d/in/c.txt")).unwrap()),
        BufferSlot::new(huge),
    ];
    let canon = fs::canonicalize(&dir).unwrap();
    for (old, new) in [("a.txt", "b.txt"), ("d", "e"), ("huge.txt", "big.txt")] {
        let src = canon.join(old);
        let open = app.buffers_under(&src);
        assert_eq!(open.len(), 1);
        let dst = rename_entry(&src, new).unwrap();
        app.relocate_buffers(open, &src, &dst, true);
    }
    let path = |app: &VzEditorApp, i: usize| app.buffers[i].buffer.file_path.clone().unwrap();
    assert_eq!(path(&app, 0), canon.join("b.txt"));
    assert_eq!(path(&app, 1), canon.join("e").join("in").join("c.txt"));
    // 巨大ファイルの未保存の編集も、新しい場所のファイルを基準に一時保存できる
    assert_eq!(path(&app, 2), canon.join("big.txt"));
    let buf = &mut app.buffers[2].buffer;
    buf.insert_text("y");
    buf.huge_edits_bytes().unwrap();
    drop(app);
    fs::remove_dir_all(&dir).unwrap();
}

/// 同名があれば確認画面に示し、実行したときだけ上書きする
#[test]
fn test_filer_move_confirms_overwrite() {
    let dir = fresh_test_dir("vz_filer_overwrite");
    let (left, right) = (dir.join("l"), dir.join("r"));
    for (side, text) in [(&left, "new"), (&right, "old")] {
        fs::create_dir(side).unwrap();
        fs::write(side.join("f.txt"), text).unwrap();
    }
    let mut app = make_test_app();
    app.mode = AppMode::Filer;
    app.filer.right.enter_dir(right.clone()).unwrap();
    app.filer.left.enter_dir(left.clone()).unwrap();
    app.filer.left.move_down();
    app.buffers = vec![BufferSlot::new(
        TextBuffer::from_file(&left.join("f.txt")).unwrap(),
    )];

    let ctx = egui::Context::default();
    let input = |key| egui::RawInput {
        events: vec![key_event(key, false)],
        ..Default::default()
    };
    for answer in [Key::Escape, Key::Enter] {
        let _ = ctx.run(input(Key::F5), |ctx| app.handle_events(ctx));
        let Some(FilerModal::ConfirmCopyOrMove { conflicts, .. }) = &app.filer_modal else {
            panic!("移動の確認を開いていない");
        };
        assert_eq!(conflicts, &[vec!["f.txt".to_string()]]);
        assert_eq!(fs::read_to_string(right.join("f.txt")).unwrap(), "old");
        let _ = ctx.run(input(answer), |ctx| app.render_filer_modal(ctx));
        assert!(app.filer_modal.is_none());
    }
    assert_eq!(app.status_message, "1件を移動しました");
    assert_eq!(fs::read_to_string(right.join("f.txt")).unwrap(), "new");
    assert!(!left.join("f.txt").exists());
    let moved = fs::canonicalize(&right).unwrap().join("f.txt");
    assert_eq!(app.cur_buf().file_path, Some(moved));
    drop(app);
    fs::remove_dir_all(&dir).unwrap();
}
