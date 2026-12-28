use super::*;

#[test]
fn file_properties_show_disk_size_and_copy_path_or_name() {
    let mut app = make_sakura_app("未保存の編集\n2行目");
    app.cur_buf_mut().encoding = TextEncoding::Utf8Bom;
    app.cur_buf_mut().line_ending = "\r\n";
    let ctx = egui::Context::default();
    let enabled = |app: &VzEditorApp| {
        app.build_menu_entries(TopMenu::File).iter().any(|item| {
            matches!(
                item,
                MenuEntry::Item {
                    action: MenuAction::FileProperties,
                    enabled: true,
                    ..
                }
            )
        })
    };
    assert!(!enabled(&app));
    let dir = std::env::temp_dir().join(format!("vz-properties-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let name = "日本語 test.txt";
    let path = dir.join(name);
    std::fs::write(&path, "あ").unwrap();
    app.cur_buf_mut().file_path = Some(path.canonicalize().unwrap());
    assert!(enabled(&app));
    app.execute_menu_action(&ctx, MenuAction::FileProperties);
    let Some(FilerModal::FileProperties { details, .. }) = &app.filer_modal else {
        panic!("プロパティが開かない");
    };
    assert!(details.contains("3バイト"));
    assert!(details.contains("文字コード　UTF-8 BOM"));
    assert!(details.contains("改行コード　CRLF"));
    assert!(details.contains("行数　　　　2行"));
    assert!(details.contains("作成日時") && details.contains("修正日時"));
    let frame = |app: &mut VzEditorApp, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
                events,
                ..Default::default()
            },
            |ctx| app.render_filer_modal(ctx),
        )
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    let full = path.canonicalize().unwrap();
    #[cfg(windows)]
    let full = vz_platform::shell::plain_path(&full);
    for (button, expected) in [
        ("フルパスをコピー", full.to_str().unwrap()),
        ("ファイル名をコピー", name),
    ] {
        let output = frame(&mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == button => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("コピーボタン");
        let click = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut app,
            vec![Event::PointerMoved(pos), click(true), click(false)],
        );
        assert_eq!(app.clipboard_out.as_deref(), Some(expected));
    }
    frame(&mut app, vec![key_event(Key::Escape, false)]);
    assert!(app.filer_modal.is_none());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    app.execute_menu_action(&ctx, MenuAction::FileProperties);
    assert!(
        matches!(&app.filer_modal, Some(FilerModal::FileProperties { details, .. }) if details.contains("取得できません"))
    );
}

#[test]
fn file_tab_list_grows_to_show_all_tabs_when_they_fit() {
    let mut app = make_test_app();
    app.open_top_menu(TopMenu::File);
    let tab_idx = app
        .build_menu_entries(TopMenu::File)
        .iter()
        .position(|entry| {
            matches!(
                entry,
                MenuEntry::Submenu {
                    label: "タブ一覧",
                    ..
                }
            )
        })
        .unwrap();
    app.open_submenu = Some(tab_idx);
    let ctx = app.egui_ctx.clone();
    let render = |app: &mut VzEditorApp, height| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, height))),
                ..Default::default()
            },
            |ctx| app.render_menu_bar(ctx),
        )
    };
    let _ = render(&mut app, 680.0);
    let _ = render(&mut app, 680.0);
    for _ in 1..12 {
        app.new_empty_buffer();
    }
    let visible = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == label
                    && shape.clip_rect.contains_rect(text.galley.rect.translate(text.pos.to_vec2())))
        })
    };
    let labels: Vec<_> = app
        .buffers
        .iter()
        .enumerate()
        .map(|(idx, slot)| format!("  {}", app.buffer_tab_title(idx, slot)))
        .collect();
    let assert_all_visible = |output: &egui::FullOutput| {
        for label in &labels {
            assert!(
                visible(output, label),
                "画面内に表示されていないタブ: {label}"
            );
        }
    };
    assert_all_visible(&render(&mut app, 680.0));
    let shorter = render(&mut app, 280.0);
    assert!(visible(&shorter, &labels[0]));
    assert!(!visible(&shorter, &labels[11]));
    assert_all_visible(&render(&mut app, 680.0));
}

#[test]
fn file_tab_list_switches_between_editor_terminal_and_browser() {
    let mut app = make_test_app();
    let none = egui::Modifiers::NONE;
    let ctx = app.egui_ctx.clone();
    let ctrl = mods(true, false);
    run_editor(&ctx, &mut app, ctrl, vec![key_with(Key::N, ctrl)]);
    assert_eq!(app.buffers.len(), 2);
    app.new_browser_tab(None);
    app.new_browser_tab(None);
    app.browsers[1].title = "Example".to_string();
    app.active_browser = 0;
    let shell = if cfg!(windows) {
        vz_terminal::ShellCommand {
            program: "cmd.exe".into(),
            args: vec!["/d".into(), "/q".into()],
        }
    } else {
        vz_terminal::ShellCommand {
            program: "/bin/sh".into(),
            args: vec!["-i".into()],
        }
    };
    app.terminal =
        Some(vz_terminal::Terminal::spawn(&shell, &std::env::temp_dir(), 24, 80, || {}).unwrap());
    app.mode = AppMode::Filer;

    let entries = app.build_menu_entries(TopMenu::File);
    let tab_idx = entries
        .windows(2)
        .position(|pair| {
            matches!(
                pair,
                [
                    MenuEntry::Submenu {
                        label: "最近起動したファイル",
                        ..
                    },
                    MenuEntry::Submenu {
                        label: "タブ一覧",
                        ..
                    },
                ]
            )
        })
        .unwrap()
        + 1;
    let MenuEntry::Submenu { items, .. } = &entries[tab_idx] else {
        panic!("タブ一覧がありません");
    };
    let labels: Vec<_> = items
        .iter()
        .map(|entry| match entry {
            MenuEntry::Tab {
                label,
                checked: false,
                ..
            } => label.as_str(),
            _ => panic!("ファイラーで選択中のタブはありません"),
        })
        .collect();
    assert_eq!(
        labels,
        ["1:notes.md*", "2:[無題]", "TERM", "B1", "B2:Example"]
    );

    let press = |app: &mut VzEditorApp, key| {
        let mut release = key_with(key, none);
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        let _ = ctx.run(
            egui::RawInput {
                events: vec![key_with(key, none), release],
                ..Default::default()
            },
            |ctx| app.handle_events(ctx),
        );
    };
    let select = |app: &mut VzEditorApp, row| {
        app.open_top_menu(TopMenu::File);
        app.menu_selected_idx = tab_idx;
        press(app, Key::ArrowRight);
        assert_eq!(app.open_submenu, Some(tab_idx));
        for _ in 0..row {
            press(app, Key::ArrowDown);
        }
        press(app, Key::Enter);
        assert_eq!(app.open_menu, None);
    };

    select(&mut app, 0);
    assert_eq!((app.mode, app.active_buf), (AppMode::Editor, 0));
    let revision = app.cur_buf().revision;
    run_editor(&ctx, &mut app, none, vec![Event::Text("x".to_owned())]);
    assert!(app.cur_buf().revision > revision);
    select(&mut app, 4);
    assert_eq!((app.mode, app.active_browser), (AppMode::Browser, 1));
    select(&mut app, 2);
    assert_eq!(app.mode, AppMode::Terminal);
    select(&mut app, 2);
    assert_eq!(app.mode, AppMode::Terminal);
    select(&mut app, 1);
    assert_eq!((app.mode, app.active_buf), (AppMode::Editor, 1));

    // ConPTY を閉じる前に、シェルを終了して出力を読み切る。
    app.terminal.as_mut().unwrap().write(b"exit\r");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.terminal.is_some() && std::time::Instant::now() < deadline {
        app.poll_terminal();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.terminal.is_none());
}

/// 全角スペース・タブの印は、表示をオンにした分だけ描く図形が増える
#[test]
fn edit_menu_switches_whitespace_marks() {
    let mut app = make_sakura_app("\ta　b　c");
    let ctx = egui::Context::default();
    let shapes = |app: &mut VzEditorApp| {
        ctx.run(egui::RawInput::default(), |ctx| {
            app.render_editor_canvas(ctx);
        })
        .shapes
        .len()
    };
    shapes(&mut app);
    let shown = shapes(&mut app);
    assert!(app.show_whitespace);
    app.execute_menu_action(&ctx, MenuAction::ToggleWhitespace);
    assert!(!app.show_whitespace);
    assert_eq!(shown - shapes(&mut app), 3);
}

#[test]
fn edit_menu_and_common_shortcut_switch_syntax_highlight() {
    let mut app = make_test_app();
    let ctx = app.egui_ctx.clone();
    let entries = app.build_menu_entries(TopMenu::Edit);
    assert!(entries.windows(2).any(|pair| matches!(
        pair,
        [
            MenuEntry::Item {
                action: MenuAction::ToggleSyntaxHighlight,
                shortcut: "Alt+Shift+H",
                ..
            },
            MenuEntry::Item {
                action: MenuAction::ToggleAutoIndent,
                ..
            },
        ]
    )));
    assert!(app.syntax_highlight);
    app.execute_menu_action(&ctx, MenuAction::ToggleSyntaxHighlight);
    assert!(!app.syntax_highlight);

    let modifiers = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    {
        let was_enabled = app.syntax_highlight;
        let input = egui::RawInput {
            modifiers,
            events: vec![key_with(Key::H, modifiers)],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.handle_events(ctx));
        assert_eq!(app.syntax_highlight, !was_enabled);
    }
}

fn viewport_info(outer: [f32; 4], ppp: f32, maximized: bool) -> egui::ViewportInfo {
    let rect = egui::Rect::from_min_max(
        egui::pos2(outer[0], outer[1]),
        egui::pos2(outer[2], outer[3]),
    );
    egui::ViewportInfo {
        native_pixels_per_point: Some(ppp),
        outer_rect: Some(rect),
        inner_rect: Some(rect.shrink2(egui::vec2(8.0, 16.0))),
        maximized: Some(maximized),
        minimized: Some(false),
        ..Default::default()
    }
}

#[test]
fn test_next_window_geometry() {
    // 通常: 外枠の左上を物理ピクセル、内側サイズを論理ピクセルで覚える（2台目 150%）
    let info = viewport_info([-1000.0, 100.0, -200.0, 700.0], 1.5, false);
    let g = next_window_geometry(None, &info, 1.0).unwrap();
    assert_eq!((g.x, g.y, g.scale, g.maximized), (-1500, 150, 1.5, false));
    assert_eq!((g.width, g.height), (784.0, 568.0));

    // 最大化: 元のサイズと、最大化したモニター上の元の位置を残す
    let max = viewport_info([-1285.0, -5.0, 5.0, 715.0], 1.5, true);
    let m = next_window_geometry(Some(g), &max, 1.0).unwrap();
    assert_eq!(
        (m.x, m.y, m.width, m.height, m.maximized),
        (-1500, 150, 784.0, 568.0, true)
    );

    // 別のモニターで最大化: そのモニターの中央に置く
    let other = viewport_info([0.0, 0.0, 1920.0, 1040.0], 1.0, true);
    let o = next_window_geometry(Some(g), &other, 1.0).unwrap();
    assert_eq!((o.x, o.y, o.maximized), (568, 236, true));

    // 最小化中・情報なしは前の値を残す（None）
    let mut min = info.clone();
    min.minimized = Some(true);
    assert_eq!(next_window_geometry(Some(g), &min, 1.0), None);
    assert_eq!(
        next_window_geometry(Some(g), &egui::ViewportInfo::default(), 1.0),
        None
    );
}

#[test]
fn test_truncate_helpers() {
    assert!(matches!(truncate_path_left("abc", 5), Cow::Borrowed("abc")));
    assert_eq!(
        truncate_path_left("C:/work/日本語/file.txt", 12),
        ".../file.txt"
    );
    // 幅 2 の文字は予算（7 - 3 = 4）に 2 文字まで
    assert_eq!(truncate_path_left("ab日本語", 7), "...本語");
    assert!(matches!(
        truncate_display_right("abc", 3),
        Cow::Borrowed("abc")
    ));
    assert_eq!(truncate_display_right("日本語テキスト", 8), "日本語…");
}

#[test]
fn test_font_size_scaling_clamp_and_reset() {
    let mut app = make_test_app();
    assert_eq!(app.font_size, 16.0);
    assert_eq!(app.line_height, 23.0);

    app.zoom_in_font();
    assert_eq!(app.font_size, 18.0);
    assert!(app.line_height > 23.0);
    assert!(app.need_scroll_to_cursor);
    assert!(app.filer.left.need_scroll_to_cursor);
    assert!(app.filer.right.need_scroll_to_cursor);

    app.set_font_size(100.0);
    assert_eq!(app.font_size, MAX_FONT_SIZE);
    assert!(app.line_height >= MAX_FONT_SIZE + 4.0);

    app.set_font_size(2.0);
    assert_eq!(app.font_size, MIN_FONT_SIZE);
    assert!(app.line_height >= MIN_FONT_SIZE + 4.0);

    app.reset_font_size();
    assert_eq!(app.font_size, DEFAULT_FONT_SIZE);
    assert_eq!(app.line_height, calc_line_height(DEFAULT_FONT_SIZE));
}

#[test]
fn test_font_zoom_keys() {
    let mut app = make_test_app();
    let ctrl = egui::Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let ctrl_shift = egui::Modifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };

    assert!(app.handle_font_zoom_key(Key::Plus, ctrl));
    assert_eq!(app.font_size, 18.0);
    assert!(app.handle_font_zoom_key(Key::Equals, ctrl));
    assert_eq!(app.font_size, 20.0);
    assert!(app.handle_font_zoom_key(Key::Semicolon, ctrl_shift));
    assert_eq!(app.font_size, 22.0);
    assert!(app.handle_font_zoom_key(Key::Minus, ctrl));
    assert_eq!(app.font_size, 20.0);
    assert!(app.handle_font_zoom_key(Key::Num0, ctrl));
    assert_eq!(app.font_size, DEFAULT_FONT_SIZE);
}

#[test]
fn test_dynamic_window_title_formats() {
    let mut app = make_test_app();
    // Dirty named file
    assert_eq!(app.compute_window_title(), "*notes.md - VZ Editor");

    // Clean named file
    app.cur_buf_mut().dirty = false;
    assert_eq!(app.compute_window_title(), "notes.md - VZ Editor");

    // Untitled new buffer
    app.new_empty_buffer();
    assert_eq!(app.compute_window_title(), "[無題] - VZ Editor");

    // Dirty untitled buffer
    app.cur_buf_mut().insert_text("draft");
    assert_eq!(app.compute_window_title(), "*[無題] - VZ Editor");

    // Buffer switch updates title immediately
    app.switch_buffer_step(1);
    assert_eq!(app.compute_window_title(), "notes.md - VZ Editor");

    // 2-pane filer title reflects active pane directory
    app.enter_filer();
    let expected_dir = app.filer.active_pane().current_dir.display().to_string();
    assert_eq!(
        app.compute_window_title(),
        format!("[2画面ファイラー] {expected_dir} - VZ Editor")
    );
}

#[test]
fn test_menu_navigation_and_editor_keys_when_closed() {
    let mut app = make_test_app();
    let ctx = egui::Context::default();

    // 1. When menu is closed, editor keys (↑) must work normally
    app.cur_buf_mut().set_cursor(1, 0);
    let raw_up = egui::RawInput {
        events: vec![Event::Key {
            key: Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(raw_up, |ctx| app.handle_events(ctx));
    assert_eq!(app.cur_buf().cursor_line, 0);

    // 2. When menu is open, ESC closes the menu WITHOUT switching to Filer!
    app.open_top_menu(TopMenu::File);
    assert_eq!(app.open_menu, Some(TopMenu::File));
    assert_eq!(app.mode, AppMode::Editor);

    // ArrowRight moves to Edit menu
    let raw_right = egui::RawInput {
        events: vec![Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(raw_right, |ctx| app.handle_events(ctx));
    assert_eq!(app.open_menu, Some(TopMenu::Edit));

    // ESC closes menu and stays in Editor mode
    let raw_esc = egui::RawInput {
        events: vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(raw_esc, |ctx| app.handle_events(ctx));
    assert_eq!(app.open_menu, None);
    assert_eq!(app.mode, AppMode::Editor);

    // 3. Now that menu is closed, ESC switches immediately to 2-pane Filer!
    let raw_esc2 = egui::RawInput {
        events: vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(raw_esc2, |ctx| app.handle_events(ctx));
    assert_eq!(app.mode, AppMode::Filer);
}

#[test]
fn test_help_and_about_close_on_click() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    let click = |pos: Pos2| -> egui::RawInput {
        let ev = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
            events: vec![Event::PointerMoved(pos), ev(true), ev(false)],
            ..Default::default()
        }
    };
    let pos = Pos2::new(20.0, 20.0);
    let frame = |app: &mut VzEditorApp| {
        let _ = ctx.run(click(pos), |ctx| {
            app.render_help_overlay(ctx);
            app.render_about_dialog(ctx);
        });
    };
    // ヘルプはクリックでは閉じない（スクロールバー操作のため）
    app.show_help = true;
    frame(&mut app);
    frame(&mut app);
    assert!(app.show_help);
    app.show_help = false;

    app.show_about = true;
    // 開いたフレームのクリック（メニュー操作など）では閉じない
    frame(&mut app);
    assert!(app.show_about);
    // 次のクリックで閉じる
    frame(&mut app);
    assert!(!app.show_about);
}

#[test]
fn test_help_closes_only_by_f1_or_esc_in_all_modes() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    let press = |key: Key| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
        events: vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    for mode in [
        AppMode::Editor,
        AppMode::Filer,
        AppMode::Terminal,
        AppMode::Browser,
    ] {
        app.mode = mode;
        for key in [Key::F1, Key::Escape] {
            app.show_help = true;
            let _ = ctx.run(press(Key::A), |ctx| app.handle_events(ctx));
            assert!(app.show_help, "{mode:?} {key:?}");
            let _ = ctx.run(press(key), |ctx| app.handle_events(ctx));
            assert!(!app.show_help, "{mode:?} {key:?}");
            assert_eq!(app.mode, mode);
        }
    }
}

#[test]
fn test_help_scrolls_by_page_and_home_end_keys() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    app.mode = AppMode::Editor;
    app.show_help = true;
    // キーを処理したフレームで描いた、見えている最初の項目の位置（スクロール量の代わり）
    let mut top_after = |key: Option<Key>| {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
            ..Default::default()
        };
        input
            .events
            .extend(key.map(|key| key_with(key, egui::Modifiers::NONE)));
        let _ = ctx.run(input.clone(), |ctx| {
            app.handle_events(ctx);
            app.render_help_overlay(ctx);
        });
        assert!(app.show_help);
        // 位置の変更は次のフレームの描画に出る
        input.events.clear();
        let out = ctx.run(input, |ctx| app.render_help_overlay(ctx));
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("Ctrl+N・F2") => Some(t.pos.y),
                _ => None,
            })
            .next()
    };
    top_after(None);
    let start = top_after(None);
    assert!(start.is_some());
    // 先頭の項目は、下へ送ると画面外に出て描かれない
    assert_eq!(top_after(Some(Key::PageUp)), start);
    assert_eq!(top_after(Some(Key::PageDown)), None);
    assert_eq!(top_after(Some(Key::PageUp)), start);
    assert_eq!(top_after(Some(Key::End)), None);
    assert_eq!(top_after(Some(Key::PageUp)), None);
    assert_eq!(top_after(Some(Key::Home)), start);
}

#[test]
fn test_headless_render_all_modes_and_font_sizes() {
    let mut app = make_test_app();
    // Load real README.md content into the buffer
    let readme = include_str!("../../../../../tests/fixtures/markdown_sample.md");
    *app.cur_buf_mut() = TextBuffer::from_lines(readme.lines().map(String::from).collect());
    app.cur_buf_mut().revision += 1;
    app.ime_preedit = "にほんご".to_string();
    app.ime_active = true;

    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
        ..Default::default()
    };

    for &size in &[MIN_FONT_SIZE, DEFAULT_FONT_SIZE, MAX_FONT_SIZE] {
        app.set_font_size(size);

        // 1. Editor Edit Mode (including menu bar, active IME preedit & IME rect output)
        app.mode = AppMode::Editor;
        app.cur_slot_mut().markdown.visible = false;
        app.open_menu = None;
        app.show_about = false;
        let out_edit = ctx.run(raw_input.clone(), |ctx| {
            app.render_menu_bar(ctx);
            app.render_status_bar(ctx);
            app.render_buffer_strip(ctx, None);
            app.render_fkey_bar(ctx);
            app.render_editor_canvas(ctx);
            app.sync_window_title(ctx);
        });
        let ime = out_edit
            .platform_output
            .ime
            .expect("IME output must be set in Edit mode");
        assert!(
            (ime.cursor_rect.height() - app.line_height).abs() < 0.01,
            "IME cursor rect height must track line_height at {size}pt"
        );

        // 2. Markdown View Mode (IME must be disabled, content scrollable)
        app.cur_slot_mut().markdown.visible = true;
        app.cur_slot_mut().markdown.scroll_dirty = true;
        let out_md = ctx.run(raw_input.clone(), |ctx| {
            app.render_menu_bar(ctx);
            app.render_status_bar(ctx);
            app.render_buffer_strip(ctx, None);
            app.render_fkey_bar(ctx);
            app.render_markdown_canvas(ctx);
            app.sync_window_title(ctx);
        });
        assert!(
            out_md.platform_output.ime.is_none(),
            "IME should be disabled in Markdown View mode"
        );
        assert!(
            app.cur_slot().markdown.max_scroll_y > 0.0,
            "README.md should be scrollable in Markdown View mode at {size}pt"
        );

        // 3. 2-Pane Filer Mode
        app.mode = AppMode::Filer;
        let out_filer = ctx.run(raw_input.clone(), |ctx| {
            app.render_menu_bar(ctx);
            app.render_status_bar(ctx);
            app.render_fkey_bar(ctx);
            app.render_filer_canvas(ctx);
            app.sync_window_title(ctx);
        });
        assert!(out_filer.platform_output.ime.is_none());
    }

    // 4. Open each TopMenu dropdown + About dialog headlessly
    app.mode = AppMode::Editor;
    app.cur_slot_mut().markdown.visible = false;
    for &menu in &TopMenu::ALL {
        app.open_top_menu(menu);
        let _ = ctx.run(raw_input.clone(), |ctx| {
            app.render_menu_bar(ctx);
            app.render_status_bar(ctx);
            app.render_fkey_bar(ctx);
            app.render_editor_canvas(ctx);
        });
    }
    app.open_menu = None;
    app.show_about = true;
    let _ = ctx.run(raw_input, |ctx| {
        app.render_menu_bar(ctx);
        app.render_status_bar(ctx);
        app.render_fkey_bar(ctx);
        app.render_editor_canvas(ctx);
        app.render_about_dialog(ctx);
    });
}

#[test]
fn test_window_style_opacity_and_menu() {
    let mut app = make_test_app();
    assert_eq!(app.bg_opacity, 100);
    app.change_bg_opacity(-10);
    assert_eq!(app.bg_opacity, 90);
    for _ in 0..20 {
        app.change_bg_opacity(-10);
    }
    assert_eq!(app.bg_opacity, window_style::MIN_OPACITY);
    app.set_bg_opacity(window_style::MAX_OPACITY);
    assert_eq!(app.bg_opacity, 100);

    let has = |app: &VzEditorApp, label: &str| {
        app.build_menu_entries(TopMenu::Tools)
            .iter()
            .any(|e| matches!(e, MenuEntry::Item { label: l, .. } if *l == label))
    };
    assert!(has(&app, "最前面に固定"));
    app.always_on_top = true;
    assert!(has(&app, "最前面固定を解除"));
}

#[test]
fn test_tools_submenu_keyboard() {
    let mut app = make_test_app();
    let ctx = egui::Context::default();
    let press = |app: &mut VzEditorApp, key: Key| {
        let raw = egui::RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| app.handle_events(ctx));
    };

    let entries = app.build_menu_entries(TopMenu::Tools);
    let labels: Vec<&str> = entries
        .iter()
        .filter_map(|e| match e {
            MenuEntry::Submenu { label, .. } => Some(*label),
            _ => None,
        })
        .collect();
    assert_eq!(
        labels,
        [
            "ブラウザ",
            "背景透過",
            "文字透過",
            "フォント",
            "他アプリ連携"
        ]
    );
    let font_idx = entries
        .iter()
        .position(|e| {
            matches!(
                e,
                MenuEntry::Submenu {
                    label: "フォント",
                    ..
                }
            )
        })
        .unwrap();

    assert!(matches!(
        entries.get(font_idx.wrapping_sub(1)),
        Some(MenuEntry::Submenu {
            label: "文字透過",
            ..
        })
    ));

    // フォントへ移動し → で開く。← で閉じ、Enter で開き直す
    app.open_top_menu(TopMenu::Tools);
    while app.menu_selected_idx != font_idx {
        press(&mut app, Key::ArrowDown);
    }
    press(&mut app, Key::ArrowRight);
    assert_eq!(app.open_submenu, Some(font_idx));
    assert_eq!(app.open_menu, Some(TopMenu::Tools));
    press(&mut app, Key::ArrowLeft);
    assert_eq!(app.open_submenu, None);
    assert_eq!(app.open_menu, Some(TopMenu::Tools));
    press(&mut app, Key::Enter);
    assert_eq!(app.open_submenu, Some(font_idx));

    // 縮小を選んで実行するとメニューが閉じる
    press(&mut app, Key::ArrowDown);
    press(&mut app, Key::Enter);
    assert!(app.font_size < DEFAULT_FONT_SIZE);
    assert_eq!(app.open_menu, None);
    assert_eq!(app.open_submenu, None);

    // Esc はサブメニューだけを閉じる
    app.open_top_menu(TopMenu::Tools);
    while app.menu_selected_idx != font_idx {
        press(&mut app, Key::ArrowDown);
    }
    press(&mut app, Key::Enter);
    press(&mut app, Key::Escape);
    assert_eq!(app.open_submenu, None);
    assert_eq!(app.open_menu, Some(TopMenu::Tools));

    // 描画（サブメニューを開いた状態）
    press(&mut app, Key::Enter);
    let raw_input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw_input, |ctx| app.render_menu_bar(ctx));
    assert_eq!(app.open_submenu, Some(font_idx));
}

#[test]
fn test_window_style_keys_do_not_overlap() {
    let m = |alt: bool, shift: bool, ctrl: bool| egui::Modifiers {
        alt,
        shift,
        ctrl,
        command: ctrl,
        ..Default::default()
    };
    let alt = m(true, false, false);
    let alt_shift = m(true, true, false);
    let ctrl = m(false, false, true);

    // Alt: 背景・最前面
    assert_eq!(
        window_style_key_action(Key::T, Some(Key::T), alt),
        Some(MenuAction::ToggleAlwaysOnTop)
    );
    assert_eq!(
        window_style_key_action(Key::ArrowUp, None, alt),
        Some(MenuAction::OpacityUp)
    );
    assert_eq!(
        window_style_key_action(Key::Num0, Some(Key::Num0), alt),
        Some(MenuAction::OpacityReset)
    );
    assert_eq!(
        window_style_key_action(Key::W, Some(Key::W), alt),
        Some(MenuAction::ToggleWordWrap)
    );
    assert_eq!(
        window_style_key_action(Key::W, Some(Key::W), alt_shift),
        None
    );
    // Alt+S / Alt+O: 上下分割の切替 / もう一方のペインへ
    assert_eq!(
        window_style_key_action(Key::S, Some(Key::S), alt),
        Some(MenuAction::ToggleSplit)
    );
    assert_eq!(
        window_style_key_action(Key::O, Some(Key::O), alt),
        Some(MenuAction::SwitchSplitPane)
    );
    assert_eq!(
        window_style_key_action(Key::S, Some(Key::S), alt_shift),
        None
    );
    assert_eq!(window_style_key_action(Key::O, Some(Key::O), ctrl), None);
    // Alt+Shift+F4: 状態を記録して終了（Alt+F4 は OS の終了のまま）
    assert_eq!(
        window_style_key_action(Key::F4, Some(Key::F4), alt_shift),
        Some(MenuAction::SaveStateAndQuit)
    );
    assert_eq!(window_style_key_action(Key::F4, Some(Key::F4), alt), None);
    // Alt+K / Alt+B: ターミナル / ブラウザ（Shift・Ctrl 付きは対象外）
    assert_eq!(
        window_style_key_action(Key::K, Some(Key::K), alt),
        Some(MenuAction::ToggleTerminal)
    );
    assert_eq!(
        window_style_key_action(Key::B, Some(Key::B), alt),
        Some(MenuAction::ToggleBrowser)
    );
    assert_eq!(
        window_style_key_action(Key::K, Some(Key::K), alt_shift),
        None
    );
    assert_eq!(window_style_key_action(Key::B, Some(Key::B), ctrl), None);
    for (key, dialog) in [
        (Key::F, SearchDialog::Find),
        (Key::R, SearchDialog::Replace),
        (Key::G, SearchDialog::Grep),
        (Key::J, SearchDialog::Jump),
    ] {
        assert_eq!(
            window_style_key_action(key, Some(key), alt),
            Some(MenuAction::OpenSearch(dialog))
        );
        assert_eq!(window_style_key_action(key, Some(key), ctrl), None);
        assert_eq!(
            window_style_key_action(key, Some(key), alt_shift),
            match key {
                Key::G => cfg!(windows).then_some(MenuAction::OpenTortoiseGitSync),
                Key::R => Some(MenuAction::TrimWhitespace(false)),
                _ => None,
            }
        );
    }
    assert_eq!(
        window_style_key_action(Key::N, None, alt),
        Some(MenuAction::RepeatSearch(false))
    );
    assert_eq!(
        window_style_key_action(Key::N, None, alt_shift),
        Some(MenuAction::RepeatSearch(true))
    );
    // Alt+F3: クリップボードの文字列を検索（Alt+Shift+F3・Ctrl+F3 は対象外）
    assert_eq!(
        window_style_key_action(Key::F3, Some(Key::F3), alt),
        Some(MenuAction::FindClipboard)
    );
    assert_eq!(
        window_style_key_action(Key::F3, Some(Key::F3), alt_shift),
        None
    );
    assert_eq!(window_style_key_action(Key::F3, Some(Key::F3), ctrl), None);

    // Alt+Enter: プロパティ（Shift・Ctrl 付きは対象外）
    assert_eq!(
        window_style_key_action(Key::Enter, Some(Key::Enter), alt),
        Some(MenuAction::FileProperties)
    );
    assert_eq!(
        window_style_key_action(Key::Enter, Some(Key::Enter), alt_shift),
        None
    );
    assert_eq!(
        window_style_key_action(Key::Enter, Some(Key::Enter), ctrl),
        None
    );

    // Alt+P: Markdown 切替。Alt+Shift+P・Ctrl+P（印刷）は対象外。Alt+±は奪わない
    assert_eq!(
        window_style_key_action(Key::P, Some(Key::P), alt),
        Some(MenuAction::ToggleMarkdownView)
    );
    assert_eq!(
        window_style_key_action(Key::P, Some(Key::P), alt_shift),
        None
    );
    assert_eq!(window_style_key_action(Key::P, Some(Key::P), ctrl), None);
    // Alt+Shift+L: 行番号の表示切替。Alt+L は行頭の空白削除、Ctrl+L（マクロの読み込み）は対象外
    assert_eq!(
        window_style_key_action(Key::H, Some(Key::H), alt_shift),
        Some(MenuAction::ToggleSyntaxHighlight)
    );
    assert_eq!(window_style_key_action(Key::H, Some(Key::H), alt), None);
    assert_eq!(window_style_key_action(Key::H, Some(Key::H), ctrl), None);

    assert_eq!(
        window_style_key_action(Key::L, Some(Key::L), alt_shift),
        Some(MenuAction::ToggleLineNumbers)
    );
    assert_eq!(window_style_key_action(Key::L, Some(Key::L), ctrl), None);
    // Alt+A / Alt+D: 選択行の昇順 / 降順の並べ替え、Alt+L / Alt+Shift+R: 行頭 / 行末の空白削除
    for (key, mods, action) in [
        (Key::A, alt, MenuAction::SortLines(false)),
        (Key::D, alt, MenuAction::SortLines(true)),
        (Key::L, alt, MenuAction::TrimWhitespace(true)),
        (Key::R, alt_shift, MenuAction::TrimWhitespace(false)),
    ] {
        assert_eq!(window_style_key_action(key, Some(key), mods), Some(action));
        assert_eq!(window_style_key_action(key, Some(key), ctrl), None);
    }
    assert_eq!(
        window_style_key_action(Key::A, Some(Key::A), alt_shift),
        None
    );
    assert_eq!(
        window_style_key_action(Key::D, Some(Key::D), alt_shift),
        None
    );
    // Alt+E: プロジェクトモード。Alt+Shift+E・Ctrl+E は対象外
    assert_eq!(
        window_style_key_action(Key::E, Some(Key::E), alt),
        Some(MenuAction::ToggleProjectMode)
    );
    assert_eq!(
        window_style_key_action(Key::E, Some(Key::E), alt_shift),
        None
    );
    assert_eq!(window_style_key_action(Key::E, Some(Key::E), ctrl), None);
    assert_eq!(
        window_style_key_action(Key::Minus, Some(Key::Minus), alt),
        None
    );

    // Alt+Shift: 文字（US 配列 / JIS 配列）
    assert_eq!(
        window_style_key_action(Key::Plus, Some(Key::Equals), alt_shift),
        Some(MenuAction::TextOpacityUp)
    );
    assert_eq!(
        window_style_key_action(Key::Plus, Some(Key::Semicolon), alt_shift),
        Some(MenuAction::TextOpacityUp)
    );
    assert_eq!(
        window_style_key_action(Key::Minus, Some(Key::Minus), alt_shift),
        Some(MenuAction::TextOpacityDown)
    );
    // JIS: Shift+「-」は論理キー '=' になるが物理キーで「-」と判定
    assert_eq!(
        window_style_key_action(Key::Equals, Some(Key::Minus), alt_shift),
        Some(MenuAction::TextOpacityDown)
    );
    assert_eq!(
        window_style_key_action(Key::Num0, Some(Key::Num0), alt_shift),
        Some(MenuAction::TextOpacityReset)
    );
    // Alt+Shift+↑↓ は行の移動、Alt+Shift+T は最前面に流れない
    for (key, down) in [(Key::ArrowUp, false), (Key::ArrowDown, true)] {
        assert_eq!(
            window_style_key_action(key, Some(key), alt_shift),
            Some(MenuAction::MoveLines(down))
        );
        assert_eq!(window_style_key_action(key, Some(key), ctrl), None);
    }
    // Alt+M: 重複行の削除、Ctrl+Alt+F5: TAB の変換、Alt+; / Alt+:: 日付 / 時刻（文字の濃さの Shift 付きと別）
    let ctrl_alt = m(true, false, true);
    for (key, phys, mods, action) in [
        (Key::M, Key::M, alt, Some(MenuAction::RemoveDuplicateLines)),
        (Key::M, Key::M, alt_shift, None),
        (Key::F5, Key::F5, ctrl_alt, Some(MenuAction::TabsToSpaces)),
        (Key::F5, Key::F5, alt, None),
        (Key::F5, Key::F5, m(true, true, true), None),
        (Key::M, Key::M, ctrl_alt, None),
        (
            Key::Semicolon,
            Key::Semicolon,
            alt,
            Some(MenuAction::InsertDate),
        ),
        // JIS 配列の「:」と US 配列の「'」
        (Key::Colon, Key::Quote, alt, Some(MenuAction::InsertTime)),
        (Key::Quote, Key::Quote, alt, Some(MenuAction::InsertTime)),
    ] {
        assert_eq!(
            window_style_key_action(key, Some(phys), mods),
            action,
            "{key:?}"
        );
    }
    assert_eq!(
        window_style_key_action(Key::T, Some(Key::T), alt_shift),
        None
    );

    // Ctrl 系（VZ キー・フォントサイズ）は対象外、フォントズームは Alt 併用で反応しない
    assert_eq!(
        window_style_key_action(Key::Plus, Some(Key::Equals), ctrl),
        None
    );
    assert_eq!(
        window_style_key_action(Key::Num0, Some(Key::Num0), m(true, true, true)),
        None
    );
    let mut app = make_test_app();
    assert!(!app.handle_font_zoom_key(Key::Plus, alt_shift));
    assert!(!app.handle_font_zoom_key(Key::Minus, alt_shift));

    app.change_text_opacity(-10);
    assert_eq!(app.text_opacity, 90);
    app.set_text_opacity(0);
    assert_eq!(app.text_opacity, window_style::MIN_OPACITY);
}

#[test]
fn test_f12_opens_file_menu_and_filer() {
    let none = mods(false, false);
    {
        let mut app = make_sakura_app("abc");
        let ctx = egui::Context::default();
        run_editor(&ctx, &mut app, none, vec![key_with(Key::F12, none)]);
        assert_eq!(app.open_menu, Some(TopMenu::File));
        assert_eq!(app.cur_buf().cursor_pos(), (0, 0));
        // 開いている間の F12 は閉じる（同じ Context だと押したままの repeat になる）
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![key_with(Key::F12, none)],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.handle_menu_events(ctx));
        assert_eq!(app.open_menu, None);
    }
    let mut app = make_test_app();
    app.mode = AppMode::Filer;
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![key_with(Key::F12, none)],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_filer_events(ctx));
    assert_eq!(app.open_menu, Some(TopMenu::File));
    assert_eq!(app.mode, AppMode::Filer);
}

#[test]
fn light_system_theme_keeps_dialog_controls_readable() {
    fn has_white_text(shape: &egui::Shape, label: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => {
                text.galley.text() == label
                    && matches!(
                        text.override_text_color.unwrap_or(text.fallback_color),
                        TEXT_WHITE | BUTTON_TEXT
                    )
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_white_text(shape, label)),
            _ => false,
        }
    }

    let mut app = make_test_app();
    let ctx = egui::Context::default();
    VzEditorApp::configure_visuals(&ctx);
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
        system_theme: Some(egui::Theme::Light),
        ..Default::default()
    };

    for (dialog, labels) in [
        (SearchDialog::Find, ["検索条件", "正規表現", "下検索"]),
        (SearchDialog::Replace, ["置換後", "正規表現", "すべて置換"]),
        (
            SearchDialog::Grep,
            ["検索場所", "サブフォルダーも検索", "該当行"],
        ),
        (SearchDialog::Jump, ["行番号", "改行単位", "ジャンプ"]),
    ] {
        app.open_search_dialog(dialog);
        let _ = ctx.run(input.clone(), |ctx| app.render_search_dialog(ctx));
        let frame = ctx.run(input.clone(), |ctx| app.render_search_dialog(ctx));
        for label in labels {
            assert!(
                frame.shapes.iter().any(|s| has_white_text(&s.shape, label)),
                "{dialog:?}: {label} needs white text under the light system theme"
            );
        }
        app.search.close();
    }

    app.inline_prompt = Some(InlinePathPrompt {
        is_save: false,
        html_tab: None,
        save_target: None,
        path_input: "sample.txt".into(),
        just_opened: true,
    });
    let _ = ctx.run(input.clone(), |ctx| app.render_inline_path_prompt(ctx));
    let frame = ctx.run(input, |ctx| app.render_inline_path_prompt(ctx));
    for label in ["sample.txt", "実行 (Enter)", "キャンセル (ESC)"] {
        assert!(
            frame.shapes.iter().any(|s| has_white_text(&s.shape, label)),
            "File dialog: {label} needs white text under the light system theme"
        );
    }
}

#[test]
fn font_size_and_opacity_changes_are_saved_together_later() {
    let mut app = make_test_app();
    // テストでは保存しない（利用者の設定を書き換えない）
    app.set_font_size(app.font_size + 1.0);
    app.change_bg_opacity(-10);
    assert!(app.settings_save_at.is_none());

    // 保存する設定のときは、書かずに予定だけ立て、ほかの保存で予定を消す
    app.persist_settings = true;
    app.set_font_size(app.font_size + 1.0);
    let first = app.settings_save_at.expect("保存の予定");
    app.change_text_opacity(-10);
    assert!(app.settings_save_at.expect("保存の予定") >= first);
    app.persist_settings = false;
    app.save_settings();
    assert!(app.settings_save_at.is_none());
}
