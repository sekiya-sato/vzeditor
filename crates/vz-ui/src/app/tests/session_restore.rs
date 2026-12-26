use super::*;

#[test]
fn test_save_session_and_restore() {
    let dir = fresh_test_dir("vz_session_app");
    let saved_path = dir.join("a.txt");
    let dirty_path = dir.join("b.md");
    fs::write(&saved_path, "one\ntwo\nthree").unwrap();
    fs::write(&dirty_path, "# old\r\nbody\nlast\r").unwrap();
    let session_dir = dir.join("session");

    let mut app = make_test_app();
    app.buffers.clear();
    app.buffers
        .push(BufferSlot::new(TextBuffer::from_file(&saved_path).unwrap()));
    app.buffers[0].buffer.set_cursor(2, 3);
    let mut b = TextBuffer::from_file(&dirty_path).unwrap();
    b.set_cursor(0, 5);
    b.insert_text(" new");
    app.buffers.push(BufferSlot::new(b));
    app.buffers[1].markdown.visible = true;
    let mut u = TextBuffer::new();
    u.insert_text("無題の内容\n2行目");
    app.buffers.push(BufferSlot::new(u));
    app.buffers.push(BufferSlot::new(TextBuffer::new())); // 未編集の無題は残さない
    app.active_buf = 2;

    app.save_session(&session_dir).unwrap();
    // パスのある未保存バッファも元ファイルには書き込まない。
    assert_eq!(
        fs::read_to_string(&dirty_path).unwrap(),
        "# old\r\nbody\nlast\r"
    );
    assert!(app.buffers[1].buffer.dirty);

    let mut app2 = make_test_app();
    app2.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app2.active_buf = 0;
    app2.restore_test_session(&session_dir);
    assert_eq!(app2.buffers.len(), 3);
    assert_eq!(
        app2.buffers[0].buffer.file_path.as_deref(),
        Some(saved_path.as_path())
    );
    assert_eq!(app2.buffers[0].buffer.cursor_pos(), (2, 3));
    assert!(app2.buffers[1].markdown.visible);
    let mut restored_text = Vec::new();
    app2.buffers[1]
        .buffer
        .write_text(&mut restored_text)
        .unwrap();
    assert_eq!(restored_text, b"# old new\r\nbody\nlast\r");
    assert!(app2.buffers[1].buffer.dirty);
    let u2 = &app2.buffers[2].buffer;
    assert!(u2.file_path.is_none() && u2.dirty);
    assert_eq!(u2.text_lines(), vec!["無題の内容", "2行目"]);
    assert_eq!(app2.active_buf, 2);
    // 状態ファイルと一時保存ファイルは消える
    assert_eq!(fs::read_dir(&session_dir).unwrap().count(), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_save_session_keeps_huge_edits_without_writing_original() {
    let dir = fresh_test_dir("vz_session_huge");
    let path = dir.join("big.log");
    let session_dir = dir.join("session");
    fs::write(&path, "line0\nline1\nline2\n").unwrap();

    let mut app = make_test_app();
    let mut b = TextBuffer::open_huge(&path).unwrap();
    b.huge_mut().unwrap().wait_index();
    b.set_cursor(1, 5);
    b.insert_text("-vz");
    app.buffers = vec![BufferSlot::new(b)];
    app.active_buf = 0;
    app.save_session(&session_dir).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "line0\nline1\nline2\n");
    drop(app);

    let mut app2 = make_test_app();
    app2.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app2.active_buf = 0;
    app2.restore_test_session(&session_dir);
    let buf = &mut app2.cur_slot_mut().buffer;
    assert!(buf.is_huge(), "{}", app2.status_message);
    let buf = &mut app2.cur_slot_mut().buffer;
    buf.huge_mut().unwrap().wait_index();
    assert_eq!(buf.line(1), "line1-vz");
    assert!(buf.dirty);
    // 一時保存した編集内容は当て直した後に消す
    assert!(fs::read_dir(&session_dir)
        .map(|d| d
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().ends_with(".vzedit")))
        .unwrap_or(true));
    drop(app2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_save_session_reports_failure_when_huge_edits_cannot_be_kept() {
    let dir = std::env::temp_dir().join(format!("vz_session_huge_failed_{}", std::process::id()));
    let session_dir = dir.join("session");
    fs::create_dir_all(session::huge_edits_path(&session_dir, 0)).unwrap();
    let path = dir.join("big.log");
    fs::write(&path, "original\n").unwrap();

    let mut app = make_test_app();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    buf.insert_text("edit ");
    app.buffers = vec![BufferSlot::new(buf)];

    let err = app.save_session(&session_dir).unwrap_err();
    assert!(err.to_string().contains("編集内容の一時保存"));
    assert!(!session_dir.join("session.ini").exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original\n");
    assert_eq!(app.cur_buf().line(0), "edit original");
    assert!(app.cur_buf().dirty);
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_huge_hard_links_in_both_quit_paths() {
    let dir = std::env::temp_dir().join(format!("vz_quit_huge_links_{}", std::process::id()));
    let session_dir = dir.join("session");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.log");
    let link = dir.join("link.log");
    fs::write(&path, "original\n").unwrap();
    fs::hard_link(&path, &link).unwrap();

    let mut app = make_test_app();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    buf.insert_text("edit ");
    app.buffers = vec![BufferSlot::new(buf)];

    // 外部コマンドの経路では、リンクを保ったまま編集内容を復元する。
    app.save_session(&session_dir).unwrap();
    assert_eq!(vz_platform::file_info::hard_link_count(&path), Some(2));
    assert_eq!(fs::read_to_string(&link).unwrap(), "original\n");
    drop(app);

    let mut app = make_test_app();
    // 既定のバッファ（notes.md）を「保存して終了」で作業フォルダに書かない
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app.restore_test_session(&session_dir);
    app.cur_buf_mut().huge_mut().unwrap().wait_index();
    assert_eq!(app.cur_buf().line(0), "edit original");
    assert!(app.cur_buf().dirty);

    // 画面の「保存して終了」では、確認を待っている間は上書きしない。
    let ctx = egui::Context::default();
    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    app.continue_save_and_quit(&ctx);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmHardLinkSave { .. })
    ));
    assert!(!app.cur_slot().huge.is_saving());
    assert!(!app.allow_close);
    assert_eq!(vz_platform::file_info::hard_link_count(&path), Some(2));

    let input = |key| egui::RawInput {
        events: vec![key_event(key, false)],
        ..Default::default()
    };
    let _ = ctx.run(input(Key::Escape), |ctx| app.render_filer_modal(ctx));
    assert!(!app.quit_after_save);
    assert!(app.cur_buf().dirty);
    assert_eq!(vz_platform::file_info::hard_link_count(&path), Some(2));

    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    let _ = ctx.run(input(Key::Enter), |ctx| app.render_filer_modal(ctx));
    assert!(app.cur_slot().huge.is_saving());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.cur_slot().huge.is_saving() {
        assert!(std::time::Instant::now() < deadline);
        app.continue_save_and_quit(&ctx);
        app.poll_huge_buffers(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.continue_save_and_quit(&ctx);
    assert!(app.allow_close);
    assert_eq!(fs::read_to_string(&path).unwrap(), "edit original\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), "original\n");
    assert_eq!(vz_platform::file_info::hard_link_count(&path), Some(1));
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn test_save_session_preserves_a_pending_conflict() {
    let dir = fresh_test_dir("vz_session_conflict");
    let path = dir.join("README.md");
    let session_dir = dir.join("session");
    fs::write(&path, "a\nb\nc").unwrap();

    let mut app = make_test_app();
    fs::write(&path, "a\nb\nc\nexternal line").unwrap();
    let original = TextBuffer::from_file(&path).unwrap();
    let mut conflict = BufferSlot::new(TextBuffer::new());
    conflict.buffer.insert_text("a-vz\nb\nc");
    conflict.conflict_of = Some(path.clone());
    app.buffers = vec![BufferSlot::new(original), conflict];
    app.active_buf = 0;

    app.save_session(&session_dir).unwrap();
    // 外部の変更は上書きしない
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\nc\nexternal line");

    let mut app2 = make_test_app();
    app2.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app2.active_buf = 0;
    app2.restore_test_session(&session_dir);
    // ファイルは外部の内容で開き、vz の編集内容は無題バッファに残る
    assert_eq!(app2.buffers.len(), 2);
    assert_eq!(
        app2.buffers[0].buffer.text_lines(),
        vec!["a", "b", "c", "external line"]
    );
    assert!(!app2.buffers[0].buffer.dirty);
    let u = &app2.buffers[1];
    assert!(u.buffer.file_path.is_none() && u.buffer.dirty);
    assert_eq!(u.buffer.text_lines(), vec!["a-vz", "b", "c"]);
    assert_eq!(u.conflict_of.as_deref(), Some(path.as_path()));
    assert_eq!(app2.conflict_queue, vec![path.clone()]);

    // 確認ダイアログには差分を出す
    let queued = app2.conflict_queue.remove(0);
    app2.open_conflict_dialog(queued);
    match &app2.filer_modal {
        Some(FilerModal::ResolveConflict { diff, .. }) => {
            assert!(diff
                .iter()
                .any(|(k, t)| *k == DiffKind::Removed && t.ends_with("- external line")));
            assert!(diff
                .iter()
                .any(|(k, t)| *k == DiffKind::Added && t.ends_with("+ a-vz")));
        }
        _ => panic!("衝突の確認ダイアログが開いていない"),
    }
    app2.filer_modal = None;

    // あとで決める: 次の保存して終了でも確認を引き継ぐ
    app2.resolve_conflict(&path, None);
    assert_eq!(app2.buffers.len(), 2);
    app2.save_session(&session_dir).unwrap();
    let mut app3 = make_test_app();
    app3.buffers = vec![BufferSlot::new(TextBuffer::new())];
    app3.restore_test_session(&session_dir);
    assert_eq!(app3.conflict_queue, vec![path.clone()]);
    assert_eq!(app3.buffers.len(), 2);

    // vz の内容を採用: ファイルを上書きし、無題バッファを閉じる
    app3.resolve_conflict(&path, Some(true));
    assert_eq!(fs::read_to_string(&path).unwrap(), "a-vz\nb\nc");
    assert_eq!(app3.buffers.len(), 1);
    assert!(!app3.cur_buf().dirty);
    assert_eq!(app3.cur_buf().text_lines(), vec!["a-vz", "b", "c"]);

    // ファイルの内容を採用: 無題バッファを閉じるだけ
    app2.resolve_conflict(&path, Some(false));
    assert_eq!(app2.buffers.len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), "a-vz\nb\nc");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_session_restores_browser_tabs() {
    let dir = std::env::temp_dir().join(format!("vz_browser_tabs_session_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let session_dir = dir.join("session");

    let mut app = make_test_app();
    app.toggle_browser();
    app.browsers[0].url_input = "localhost:3000".to_string();
    app.navigate_browser_input();
    app.new_browser_tab(Some("https://example.com/".to_string()));
    app.new_browser_tab(None);
    app.switch_browser_tab(-1);
    // ブラウザを表示していなくても選択中のタブを残す
    app.toggle_browser();
    app.save_session(&session_dir).unwrap();

    let mut app2 = make_test_app();
    app2.restore_test_session(&session_dir);
    assert_eq!(app2.mode, AppMode::Editor);
    let urls: Vec<_> = app2
        .browsers
        .iter()
        .map(|t| t.pending_url.as_deref())
        .collect();
    assert_eq!(
        urls,
        [
            Some("http://localhost:3000"),
            Some("https://example.com/"),
            None
        ]
    );
    assert_eq!(app2.active_browser, 1);

    // 表示していたタブは画面ごと戻る
    app2.show_browser_tab(2);
    app2.save_session(&session_dir).unwrap();
    let mut app3 = make_test_app();
    app3.restore_test_session(&session_dir);
    assert_eq!(app3.mode, AppMode::Browser);
    assert_eq!((app3.browsers.len(), app3.active_browser), (3, 2));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_session_restores_filer_directories_and_view() {
    let dir = std::env::temp_dir().join(format!("vz_filer_session_{}", std::process::id()));
    let session_dir = dir.join("session");
    let left = dir.join("左 pane");
    let right = dir.join("右 pane");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();

    let mut app = make_test_app();
    app.filer.left.enter_dir(left.clone()).unwrap();
    app.filer.right.enter_dir(right.clone()).unwrap();
    app.enter_filer();
    app.save_session(&session_dir).unwrap();

    let mut restored = make_test_app();
    let initial_right = restored.filer.right.current_dir.clone();
    restored.restore_test_session(&session_dir);
    assert_eq!(restored.mode, AppMode::Filer);
    assert_eq!(
        restored.filer.left.current_dir,
        left.canonicalize().unwrap()
    );
    assert_eq!(
        restored.filer.right.current_dir,
        right.canonicalize().unwrap()
    );

    app.enter_editor();
    app.save_session(&session_dir).unwrap();
    std::fs::remove_dir(&right).unwrap();

    let mut restored = make_test_app();
    restored.restore_test_session(&session_dir);
    assert_eq!(restored.mode, AppMode::Editor);
    restored.enter_filer();
    assert_eq!(
        restored.filer.left.current_dir,
        left.canonicalize().unwrap()
    );
    assert_eq!(restored.filer.right.current_dir, initial_right);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_session_restores_browser_and_terminal() {
    let dir = std::env::temp_dir().join(format!("vz_tool_session_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let session_dir = dir.join("session");

    // ブラウザを表示したまま保存して終了
    let mut app = make_test_app();
    app.toggle_browser();
    app.browsers[0].url_input = "localhost:5173/app".to_string();
    app.navigate_browser_input();
    app.save_session(&session_dir).unwrap();

    let mut app2 = make_test_app();
    app2.restore_test_session(&session_dir);
    assert_eq!(app2.mode, AppMode::Browser);
    assert_eq!(app2.browsers.len(), 1);
    assert_eq!(
        app2.browsers[0].pending_url.as_deref(),
        Some("http://localhost:5173/app")
    );
    assert_eq!(app2.return_mode, AppMode::Editor);

    // ターミナルは起動したフォルダで、最初のフレームに起動し直す（フォルダが無ければ戻さない）
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let entries = vec![
        restore::tool_entry(EntryKind::Terminal, true, Some(work.clone())),
        restore::tool_entry(EntryKind::Browser, false, None),
    ];
    session::write_session(&session_dir, &entries, &SessionWindow::default()).unwrap();
    let mut app3 = make_test_app();
    app3.restore_test_session(&session_dir);
    assert_eq!(app3.mode, AppMode::Terminal);
    assert_eq!(app3.pending_terminal_cwd.as_deref(), Some(work.as_path()));
    assert_eq!(app3.browsers.len(), 1);
    assert_eq!(app3.browsers[0].pending_url, None);

    let gone = dir.join("gone");
    session::write_session(
        &session_dir,
        &[restore::tool_entry(EntryKind::Terminal, true, Some(gone))],
        &SessionWindow::default(),
    )
    .unwrap();
    let mut app4 = make_test_app();
    app4.restore_test_session(&session_dir);
    assert_eq!(app4.mode, AppMode::Editor);
    assert_eq!(app4.pending_terminal_cwd, None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_save_state_keeps_files_and_restores_one_by_one() {
    let dir = fresh_test_dir("vz_saved_state");
    let saved = dir.join("saved");
    // UTF-8 BOM のファイルを編集したまま記録する
    let path = dir.join("bom.txt");
    fs::write(&path, b"\xEF\xBB\xBFold").unwrap();

    let mut app = make_test_app();
    let mut b = TextBuffer::from_file(&path).unwrap();
    assert_eq!(b.encoding, TextEncoding::Utf8Bom);
    b.set_cursor(0, 3);
    b.insert_text(" new");
    app.buffers = vec![BufferSlot::new(b)];
    app.active_buf = 0;
    let geometry = WindowGeometry {
        x: 2000,
        y: 50,
        width: 900.0,
        height: 600.0,
        scale: 1.25,
        maximized: false,
    };
    app.window_geometry = Some(geometry);
    app.save_state_to(&saved).unwrap();
    // ファイルは上書きしない
    assert_eq!(fs::read(&path).unwrap(), b"\xEF\xBB\xBFold");

    // 2 つ目の vz の記録（同じ PID は連番で残る）
    let mut other = make_test_app();
    let mut u = TextBuffer::new();
    u.insert_text("無題");
    other.buffers = vec![BufferSlot::new(u)];
    other.active_buf = 0;
    other.save_state_to(&saved).unwrap();

    let mut restored = make_test_app();
    restored.restore_saved_state_from(&saved);
    let r = &restored.cur_slot().buffer;
    assert_eq!(r.file_path.as_deref(), Some(path.as_path()));
    assert_eq!(r.text_lines(), vec!["old new"]);
    assert!(r.dirty);
    assert_eq!(r.encoding, TextEncoding::Utf8Bom);
    assert_eq!(r.cursor_pos(), (0, 7));
    // 読み込み時の状態も戻るので、閉じている間の外部変更に気付ける
    assert!(r.disk_stamp.is_some());
    assert!(r.changed_on_disk().is_none());
    // 記録した vz の位置へ合わせる。テストのアプリはウィンドウが無く、仮想デスクトップは取得できないので戻さない
    assert_eq!(restored.pending_window_restore, Some(geometry));
    assert_eq!(restored.window_geometry, Some(geometry));
    assert_eq!(restored.pending_desktop_restore, None);

    // 次の起動では 2 つ目の記録が戻り、その後は何も残らない
    let mut second = make_test_app();
    second.restore_saved_state_from(&saved);
    assert!(second
        .buffers
        .iter()
        .any(|slot| slot.buffer.text_lines() == vec!["無題"]));
    // 位置の無い vz の記録では、起動時の位置のまま
    assert_eq!(second.pending_window_restore, None);
    assert_eq!(fs::read_dir(&saved).unwrap().count(), 0);
    let mut third = make_test_app();
    let before = third.buffers.len();
    third.restore_saved_state_from(&saved);
    assert_eq!(third.buffers.len(), before);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_startup_asks_to_restore_remaining_saved_state() {
    let dir = fresh_test_dir("vz_saved_ask");
    let saved = dir.join("saved");
    let ctx = egui::Context::default();

    // 記録が無ければ尋ねない
    let mut app = make_test_app();
    app.ask_saved_restore(&saved, 0);
    assert!(app.filer_modal.is_none());

    let mut recorder = make_test_app();
    let mut u = TextBuffer::new();
    u.insert_text("記録");
    recorder.buffers = vec![BufferSlot::new(u)];
    recorder.active_buf = 0;
    recorder.save_state_to(&saved).unwrap();

    // 復元しないと答えると記録は残る
    let mut app = make_test_app();
    app.ask_saved_restore(&saved, 0);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmSavedRestore { count: 1, .. })
    ));
    app.filer_modal = None;
    app.answer_saved_restore(&ctx, &saved, SavedRestoreAnswer::Keep);
    assert_eq!(session::saved_state_count(&saved), 1);

    // 復元すると答えると戻り、記録は無くなる
    let mut app = make_test_app();
    app.answer_saved_restore(&ctx, &saved, SavedRestoreAnswer::Restore);
    assert!(app
        .buffers
        .iter()
        .any(|slot| slot.buffer.text_lines() == vec!["記録"]));
    assert_eq!(session::saved_state_count(&saved), 0);

    // 破棄すると答えると、残っている記録はすべて消え、何も戻さない
    recorder.save_state_to(&saved).unwrap();
    recorder.save_state_to(&saved).unwrap();
    let writing = session::begin_saved_state(&saved).unwrap();
    let mut app = make_test_app();
    let before = app.buffers.len();
    app.answer_saved_restore(&ctx, &saved, SavedRestoreAnswer::Discard);
    assert_eq!(app.buffers.len(), before);
    assert_eq!(session::saved_state_count(&saved), 0);
    // 書き込み中のフォルダは消さない
    assert!(writing.exists());

    let _ = fs::remove_dir_all(&dir);
}

/// 文字コードが混ざったファイルは通常の大きさでも開け、保存する前に確認し、元のままかそろえて保存できる
#[test]
fn test_mixed_encoding_is_confirmed_before_saving() {
    let dir = fresh_test_dir("vz_mixed_encoding_save");
    let path = dir.join("mixed.txt");
    let sjis = TextEncoding::ShiftJis.encode("漢字\n").unwrap();
    let body = ["日本語\n".as_bytes(), &sjis].concat();
    fs::write(&path, &body).unwrap();
    let mut app = make_test_app();
    app.buffers.clear();
    assert!(app.open_file_in_buffer(path.clone()));
    assert!(app.status_message.contains("混在"));
    app.cur_buf_mut().huge_mut().unwrap().wait_index();
    app.cur_buf_mut().insert_text("x");
    let ctx = egui::Context::default();
    let wait = |app: &mut VzEditorApp| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.cur_slot().huge.is_saving() && app.filer_modal.is_none() {
            assert!(std::time::Instant::now() < deadline);
            app.poll_huge_buffers(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let press = |app: &mut VzEditorApp, key| {
        let input = egui::RawInput {
            events: vec![key_event(key, false)],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.render_filer_modal(ctx));
    };
    let is_asking =
        |app: &VzEditorApp| matches!(app.filer_modal, Some(FilerModal::ConfirmMixedSave { .. }));

    // 取り消すと何も書かず、終了も取りやめる
    app.quit_after_save = true;
    app.continue_save_and_quit(&ctx);
    wait(&mut app);
    assert!(is_asking(&app) && app.quit_after_save);
    assert_eq!(fs::read(&path).unwrap(), body);
    press(&mut app, Key::Escape);
    assert!(app.filer_modal.is_none() && !app.quit_after_save && !app.allow_close);
    assert!(app.cur_buf().dirty && !app.cur_slot().huge.is_saving());

    // そのまま保存すると、編集した所のほかは元のバイトのまま
    app.trigger_save();
    wait(&mut app);
    assert!(is_asking(&app));
    press(&mut app, Key::Enter);
    wait(&mut app);
    assert!(app.filer_modal.is_none() && !app.cur_buf().dirty);
    assert_eq!(fs::read(&path).unwrap(), [b"x", &body[..]].concat());

    // 選んだ文字コードにそろえて保存する（↓ で UTF-8 BOM、もう一度で Shift_JIS）
    app.trigger_save();
    wait(&mut app);
    press(&mut app, Key::ArrowDown);
    press(&mut app, Key::ArrowDown);
    press(&mut app, Key::C);
    wait(&mut app);
    assert_eq!(app.cur_buf().encoding, TextEncoding::ShiftJis);
    let want = TextEncoding::ShiftJis.encode("x日本語\n漢字\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), &want[..]);
    // そろえた後は確認しない
    app.trigger_save();
    wait(&mut app);
    assert!(app.filer_modal.is_none());
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

/// 未保存の本文を読めなければ、記録を消さずに残して次に試し直す。戻せたら、開いていた変更なしのタブと入れ替える
#[test]
fn test_unreadable_unsaved_text_stays_in_the_record() {
    let dir = fresh_test_dir("vz_unreadable_restore");
    let path = dir.join("a.txt");
    fs::write(&path, "disk\n").unwrap();
    let saved = session::saved_dir(&dir);
    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.cur_buf_mut().insert_text("edited ");
    let record = app.save_state_to(&saved).unwrap();
    let temp = session::temp_path(&record, 0);
    let text = fs::read(&temp).unwrap();
    fs::write(&temp, b"\xFF\xFF").unwrap();

    let mut app = make_test_app();
    app.buffers = vec![BufferSlot::new(TextBuffer::from_file(&path).unwrap())];
    app.restore_saved_state_from(&saved);
    assert!(!app.has_any_dirty_buffer());
    assert!(app.status_message.contains("a.txt"));
    assert_eq!(session::saved_state_count(&saved), 1);

    fs::write(&temp, text).unwrap();
    app.restore_saved_state_from(&saved);
    assert_eq!(app.buffers.len(), 1);
    assert_eq!(app.cur_buf().line(0), "edited disk");
    assert!(app.cur_buf().dirty);
    assert_eq!(session::saved_state_count(&saved), 0);
    fs::remove_dir_all(dir).unwrap();
}

/// 変更なしの巨大ファイルを別名で保存している間に閉じる・終了しても、保存が終わるのを待つ
#[test]
fn test_closing_waits_for_a_huge_save() {
    let dir = fresh_test_dir("vz_close_while_saving");
    let path = dir.join("big.txt");
    fs::write(&path, "body\n").unwrap();
    let ctx = egui::Context::default();
    let finish = |app: &mut VzEditorApp| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.cur_slot().huge.is_saving() {
            assert!(std::time::Instant::now() < deadline);
            app.poll_huge_buffers(&ctx);
            app.continue_after_huge_save(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.continue_after_huge_save(&ctx);
    };
    let open = || {
        let mut buf = TextBuffer::open_huge(&path).unwrap();
        buf.huge_mut().unwrap().wait_index();
        let mut app = make_test_app();
        app.buffers = vec![BufferSlot::new(buf)];
        app
    };

    let mut app = open();
    let copy = dir.join("copy1.txt");
    app.perform_save(copy.clone());
    app.request_quit(&ctx);
    assert!(!app.allow_close && app.quit_when_saved);
    finish(&mut app);
    assert!(app.allow_close);
    assert_eq!(fs::read_to_string(&copy).unwrap(), "body\n");

    let mut app = open();
    let copy = dir.join("copy2.txt");
    app.perform_save(copy.clone());
    app.close_current_buffer();
    assert!(app.cur_buf().is_huge());
    finish(&mut app);
    assert!(!app.cur_buf().is_huge());
    assert_eq!(fs::read_to_string(&copy).unwrap(), "body\n");

    // 保存できなければ、閉じずに理由を出す
    let mut app = open();
    app.perform_save(dir.join("missing").join("copy.txt"));
    app.request_quit(&ctx);
    finish(&mut app);
    assert!(!app.allow_close && !app.quit_when_saved);
    assert!(app.status_message.contains("保存エラー"));
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}
