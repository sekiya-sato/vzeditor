use super::*;

#[test]
fn test_project_tab_keeps_other_tabs_and_toggles_back() {
    let dir = fresh_test_dir("vz_project_tab");
    fs::write(dir.join("a.txt"), "aaa").unwrap();
    let mut app = make_test_app();
    let first_tab = app.cur_slot().tab_id;
    app.project_return_tab = Some(first_tab);
    app.open_project(dir.clone());
    assert_eq!(app.buffers.len(), 2);
    assert!(app.is_project_tab_active());
    assert!(!app.cur_slot().is_untouched_untitled());

    // Alt+E: 前のタブへ戻り、もう一度でプロジェクトタブへ
    app.toggle_project_mode();
    assert_eq!(app.cur_slot().tab_id, first_tab);
    app.toggle_project_mode();
    assert!(app.is_project_tab_active());
    assert_eq!(app.buffers.len(), 2);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_project_open_file_replaces_single_buffer() {
    let dir = fresh_test_dir("vz_project_open");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    fs::write(&a, "aaa").unwrap();
    fs::write(&b, "bbb").unwrap();
    let mut app = make_test_app();
    app.open_project(dir.clone());
    let project_tab = app.cur_slot().tab_id;

    app.project_open_file(a.clone());
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));
    assert_eq!(app.cur_slot().tab_id, project_tab);
    assert!(app.cur_slot().project.is_some());

    // 未保存なら確認を出し、差し替えない
    app.cur_buf_mut().insert_text("x");
    app.project_open_file(b.clone());
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmProjectReplace { .. })
    ));
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));

    // 保存して開く: 保存してから b に差し替える
    app.filer_modal = None;
    app.save_and_open_in_project(b.clone());
    assert_eq!(fs::read_to_string(&a).unwrap(), "xaaa");
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(b.as_path()));
    assert_eq!(app.buffers.len(), 2);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_project_open_file_already_open_in_other_tab() {
    let dir = fresh_test_dir("vz_project_dup");
    let a = dir.join("a.txt");
    fs::write(&a, "aaa").unwrap();
    let mut app = make_test_app();
    assert!(app.open_file_in_buffer(a.clone()));
    app.open_project(dir.clone());
    assert_eq!(app.buffers.len(), 3);

    // 保存済みの別タブは閉じて、プロジェクトタブで開く
    app.project_open_file(a.clone());
    assert_eq!(app.buffers.len(), 2);
    assert!(app.is_project_tab_active());
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));

    // 未保存の別タブがあれば、そのタブへ切り替える
    let mut app = make_test_app();
    assert!(app.open_file_in_buffer(a.clone()));
    app.cur_buf_mut().insert_text("x");
    app.open_project(dir.clone());
    app.project_open_file(a.clone());
    assert_eq!(app.buffers.len(), 3);
    assert!(!app.is_project_tab_active());
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(a.as_path()));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_project_new_file_in_selected_folder() {
    let dir = fresh_test_dir("vz_project_new");
    fs::create_dir(dir.join("sub")).unwrap();
    let mut app = make_test_app();
    app.open_project(dir.clone());
    let sub = dir.join("sub");
    if let Some(tree) = app.cur_slot_mut().project.as_mut() {
        tree.select(sub.clone());
    }
    let current = app.cur_slot().project.as_ref().unwrap().current_dir();
    assert_eq!(current, sub);
    let created = create_file(&current, "new.txt").unwrap();
    app.project_after_create(&created);
    app.project_open_file(created.clone());
    let tree = app.cur_slot().project.as_ref().unwrap();
    assert!(tree.is_expanded(&sub));
    assert_eq!(tree.selected(), Some(created.as_path()));
    assert_eq!(app.cur_buf().file_path.as_deref(), Some(created.as_path()));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_project_tab_starts_without_line_numbers_and_narrow_tree() {
    let dir = fresh_test_dir("vz_line_numbers");
    let path = dir.join("long.txt");
    fs::write(&path, "x".repeat(400)).unwrap();
    let mut app = make_test_app();
    app.word_wrap = true;
    let ctx = egui::Context::default();
    let alt_shift = egui::Modifiers {
        alt: true,
        shift: true,
        ..Default::default()
    };
    let render = |app: &mut VzEditorApp, events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
            events,
            modifiers: alt_shift,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.handle_window_style_keys(ctx);
            app.render_project_panel(ctx);
            app.render_editor_canvas(ctx);
        });
        app.wrap_cols
    };
    let normal_tab = app.cur_slot().tab_id;
    let normal_with_numbers = render(&mut app, Vec::new());

    // プロジェクトタブは行番号なしで始まり、通常のタブの設定は変えない
    app.open_project(dir.clone());
    app.project_open_file(path);
    assert!(!app.line_numbers_visible());
    assert!(app.show_line_numbers);
    let project_without = render(&mut app, Vec::new());
    // ツリーはツールバーのボタンが並ぶ幅で始まる
    let tree =
        egui::containers::panel::PanelState::load(&ctx, egui::Id::new("project_tree")).unwrap();
    assert!(
        (176.0..=180.0).contains(&tree.rect.width()),
        "{}",
        tree.rect.width()
    );

    // Alt+Shift+L はプロジェクトタブだけ切り替える
    render(&mut app, vec![term_key_event(Key::L, alt_shift)]);
    assert!(app.line_numbers_visible());
    assert!(app.show_line_numbers);
    let project_with = render(&mut app, Vec::new());
    assert!(
        project_without > project_with,
        "{project_without} / {project_with}"
    );

    // 通常のタブへ戻ると、通常の設定のまま
    let idx = app
        .buffers
        .iter()
        .position(|s| s.tab_id == normal_tab)
        .unwrap();
    app.switch_buffer_to(idx);
    assert!(app.line_numbers_visible());
    assert_eq!(render(&mut app, Vec::new()), normal_with_numbers);
    app.toggle_line_numbers();
    assert!(!app.show_line_numbers);
    assert!(render(&mut app, Vec::new()) > normal_with_numbers);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_favorite_project_keys_switch_root_and_remove_only_registration() {
    let dir = fresh_test_dir("vz_favorite_projects");
    let first = dir.join("first");
    let missing = dir.join("missing");
    let second = dir.join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let mut app = make_test_app();
    app.history_file = Some(dir.join("history.ini"));
    app.open_project(first.clone());
    app.cur_buf_mut().insert_text("未保存");
    let tab = app.cur_slot().tab_id;
    app.record_history(&[
        Visit::AddFavoriteProject(&first),
        Visit::AddFavoriteProject(&missing),
        Visit::AddFavoriteProject(&second),
    ]);

    let press = |app: &mut VzEditorApp, path: &Path, key| {
        app.filer_modal = Some(FilerModal::FavoriteProjects {
            selected: Some(path.to_path_buf()),
            open_failed: false,
        });
        let _ = egui::Context::default().run(
            egui::RawInput {
                events: vec![term_key_event(key, egui::Modifiers::NONE)],
                ..Default::default()
            },
            |ctx| {
                app.handle_events(ctx);
                app.render_filer_modal(ctx);
            },
        );
    };

    press(&mut app, &missing, Key::Enter);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::FavoriteProjects {
            open_failed: true,
            ..
        })
    ));
    assert_eq!(app.cur_slot().project.as_ref().unwrap().root(), first);
    assert_eq!(
        app.history.favorite_projects,
        [first.clone(), missing.clone(), second.clone()]
    );

    press(&mut app, &second, Key::Enter);
    assert!(app.filer_modal.is_none());
    assert_eq!(app.cur_slot().project.as_ref().unwrap().root(), second);
    assert_eq!(app.cur_slot().tab_id, tab);
    assert!(app.cur_buf().dirty);
    assert_eq!(app.cur_buf().text_lines()[0], "未保存");

    app.reload_history();
    assert_eq!(
        app.history.favorite_projects,
        [second.clone(), first.clone(), missing.clone()]
    );
    press(&mut app, &second, Key::Delete);
    app.reload_history();
    assert_eq!(app.history.favorite_projects, [first, missing]);
    assert_eq!(app.cur_slot().project.as_ref().unwrap().root(), second);
    assert!(second.is_dir());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_session_restores_project_tab() {
    let dir = fresh_test_dir("vz_project_session");
    let root = dir.join("proj");
    fs::create_dir_all(root.join("src/sub")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    let session_dir = dir.join("session");

    // ファイルを開いたプロジェクトタブ: ルート・ファイル・開いていたフォルダ・行番号・表示中のタブを戻す
    let mut app = make_test_app();
    app.open_project(root.clone());
    let src = root.join("src");
    app.cur_slot_mut()
        .project
        .as_mut()
        .unwrap()
        .toggle(&src)
        .unwrap();
    app.project_open_file(src.join("main.rs"));
    app.toggle_line_numbers();
    app.save_session(&session_dir).unwrap();

    let mut app2 = make_test_app();
    app2.restore_test_session(&session_dir);
    // 最初からある 1 タブ + 記録した 2 タブ（通常のタブとプロジェクトタブ）
    assert_eq!(app2.buffers.len(), 3);
    assert_eq!(
        app2.buffers.iter().filter(|s| s.project.is_some()).count(),
        1
    );
    assert!(app2.is_project_tab_active());
    assert!(app2.line_numbers_visible());
    let tree = app2.cur_slot().project.as_ref().unwrap();
    assert_eq!(tree.root(), root.as_path());
    assert!(tree.is_expanded(&src));
    assert_eq!(
        app2.cur_buf().file_path.as_deref(),
        Some(src.join("main.rs").as_path())
    );

    // ファイルを開いていないプロジェクトタブも、表示していなかったタブとして戻す
    let mut app = make_test_app();
    app.open_project(root.clone());
    app.switch_buffer_to(0);
    app.save_session(&session_dir).unwrap();
    let mut app3 = make_test_app();
    app3.restore_test_session(&session_dir);
    assert_eq!(app3.buffers.len(), 3);
    assert!(!app3.is_project_tab_active());
    let idx = app3.project_slot_idx().unwrap();
    assert!(app3.buffers[idx].buffer.file_path.is_none());
    assert!(!app3.buffers[idx].buffer.dirty);
    assert!(!app3.project_line_numbers);
    fs::remove_dir_all(&dir).unwrap();
}

/// プロジェクトのツリーから OS で起動したファイルを「最近起動したファイル」に記録する（失敗は記録しない）。
#[test]
fn test_project_launch_file_records_history() {
    let dir = fresh_test_dir("vz_project_launch");
    let file = dir.join("doc.pdf");
    fs::write(&file, "x").unwrap();
    let mut app = make_test_app();
    app.history_file = Some(dir.join("history.ini"));
    app.open_project(dir.clone());

    app.project_launch_file(&file, |_| Err("起動に失敗".into()));
    assert!(app.status_message.contains("実行できません: doc.pdf"));
    assert!(app.history.launched_files.is_empty());

    app.project_launch_file(&file, |path| {
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("doc.pdf")));
        Ok(())
    });
    assert_eq!(app.status_message, "実行しました: doc.pdf");
    assert_eq!(app.history.launched_files.len(), 1);
    // 右のエディターでは開かない
    assert_ne!(app.cur_buf().file_path.as_deref(), Some(file.as_path()));
    fs::remove_dir_all(&dir).unwrap();
}

/// プロジェクトタブの Ctrl+W はファイルだけを閉じてタブを残し、無題のときはタブごと閉じる。
#[test]
fn test_ctrl_w_in_project_tab_closes_file_only() {
    let dir = fresh_test_dir("vz_project_ctrl_w");
    let a = dir.join("a.txt");
    fs::write(&a, "aaa").unwrap();
    let mut app = make_test_app();
    app.open_project(dir.clone());
    let project_tab = app.cur_slot().tab_id;
    app.project_open_file(a.clone());

    // 保存済み: ファイルだけ閉じて、プロジェクトタブを無題で残す
    press(&mut app, Key::W, mods(true, false));
    assert_eq!(app.buffers.len(), 2);
    assert_eq!(app.cur_slot().tab_id, project_tab);
    assert!(app.cur_slot().project.is_some());
    assert!(app.cur_buf().file_path.is_none());

    // 未保存: 確認の「そのまま閉じる」でもタブは残す
    app.project_open_file(a.clone());
    app.cur_buf_mut().insert_text("x");
    app.close_current_buffer();
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmCloseBuffer { .. })
    ));
    app.filer_modal = None;
    app.close_file_in_buffer(app.active_buf);
    assert!(app.cur_slot().project.is_some());
    assert!(app.cur_buf().file_path.is_none());
    assert!(!app.cur_buf().dirty);
    assert_eq!(fs::read_to_string(&a).unwrap(), "aaa");

    // 無題（保存済み）のときはタブごと閉じる
    press(&mut app, Key::W, mods(true, false));
    assert_eq!(app.buffers.len(), 1);
    assert!(app.project_slot_idx().is_none());
    fs::remove_dir_all(&dir).unwrap();
}

/// ツリーの Ctrl+クリックでフルパスをコピーする（開かない）。
#[test]
fn test_project_copy_full_path() {
    let dir = fresh_test_dir("vz_project_copy_path");
    let a = dir.join("a.txt");
    fs::write(&a, "aaa").unwrap();
    let mut app = make_test_app();
    app.open_project(dir.clone());
    app.project_copy_path(&a);
    let copied = app.clipboard_out.clone().unwrap();
    assert!(!copied.starts_with(r"\\?\"), "{copied}");
    assert!(copied.ends_with("a.txt"), "{copied}");
    assert_eq!(
        fs::canonicalize(&copied).unwrap(),
        fs::canonicalize(&a).unwrap()
    );
    assert!(app.cur_buf().file_path.is_none());
    assert!(app.status_message.contains("パスをコピー"));
    fs::remove_dir_all(&dir).unwrap();
}
