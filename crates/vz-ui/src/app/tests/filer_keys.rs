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
