use super::*;

#[test]
fn test_browser_toggle_returns_to_previous_mode() {
    let mut app = make_test_app();
    app.toggle_browser();
    assert_eq!(app.mode, AppMode::Browser);
    app.toggle_browser();
    assert_eq!(app.mode, AppMode::Editor);

    // ファイラーから開いたらファイラーへ戻る
    app.enter_filer();
    app.toggle_browser();
    assert_eq!(app.mode, AppMode::Browser);
    app.toggle_browser();
    assert_eq!(app.mode, AppMode::Filer);
}

#[test]
fn test_browser_opens_edited_html_file() {
    let dir = std::env::temp_dir().join(format!("vz_browser_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let html = dir.join("page.html");
    std::fs::write(&html, "<p>hi</p>").unwrap();

    let mut app = make_test_app();
    app.open_file_in_buffer(html.clone());
    app.toggle_browser();
    assert_eq!(app.mode, AppMode::Browser);
    // WebView を作る前なので、作るときに開く URL として残る
    let url = app.browsers[0].pending_url.clone().expect("pending url");
    assert!(
        url.starts_with("file:///") && url.ends_with("/page.html"),
        "{url}"
    );
    assert_eq!(app.browsers[0].url_input, url);

    // 同じファイルは同じタブ、別の HTML は新しいタブで開く
    app.toggle_browser();
    app.toggle_browser();
    assert_eq!(app.browsers.len(), 1);
    let other = dir.join("other.html");
    std::fs::write(&other, "<p>2</p>").unwrap();
    app.toggle_browser();
    app.open_file_in_buffer(other);
    app.toggle_browser();
    assert_eq!(app.browsers.len(), 2);
    assert_eq!(app.active_browser, 1);
    assert!(app.browsers[1]
        .pending_url
        .as_deref()
        .unwrap()
        .ends_with("/other.html"));
    app.toggle_browser();
    let first = app.find_buffer_by_path(&html).expect("page.html");
    app.switch_buffer_to(first);
    app.toggle_browser();
    assert_eq!(app.active_browser, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_browser_url_input_is_normalized() {
    let mut app = make_test_app();
    app.toggle_browser();
    app.browsers[0].url_input = "localhost:5173".to_string();
    app.navigate_browser_input();
    assert_eq!(
        app.browsers[0].pending_url.as_deref(),
        Some("http://localhost:5173")
    );

    app.browsers[0].url_input = "not a url".to_string();
    app.navigate_browser_input();
    assert!(app.status_message.contains("URL を解釈できません"));
}

#[test]
fn test_browser_tabs_new_close_and_switch() {
    let mut app = make_test_app();
    app.toggle_browser();
    app.browser_tab_shortcut('T');
    app.browser_tab_shortcut('T');
    assert_eq!((app.browsers.len(), app.active_browser), (3, 2));
    // Ctrl+Tab は端から反対の端へ回る
    app.browser_tab_shortcut('N');
    assert_eq!(app.active_browser, 0);
    app.browser_tab_shortcut('P');
    assert_eq!(app.active_browser, 2);
    app.browser_tab_shortcut('P');
    assert_eq!(app.active_browser, 1);
    // 選択中より前を閉じても同じタブを選んだまま
    app.close_browser_tab(0);
    assert_eq!((app.browsers.len(), app.active_browser), (2, 0));
    // 最後のタブを閉じたら閉じてから前のタブ、全部閉じたら元の画面へ
    app.browser_tab_shortcut('N');
    app.browser_tab_shortcut('W');
    assert_eq!((app.browsers.len(), app.active_browser), (1, 0));
    assert_eq!(app.mode, AppMode::Browser);
    app.browser_tab_shortcut('W');
    assert!(app.browsers.is_empty());
    assert_eq!(app.mode, AppMode::Editor);
}

#[test]
fn test_browser_ctrl_keys_handled_in_browser_mode() {
    let mut app = make_test_app();
    app.toggle_browser();
    let ctx = egui::Context::default();
    let press = |app: &mut VzEditorApp, key: Key, m: egui::Modifiers| {
        let input = egui::RawInput {
            events: vec![key_with(key, m)],
            modifiers: m,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.handle_browser_events(ctx));
    };
    let (ctrl, cs) = (mods(true, false), mods(true, true));
    press(&mut app, Key::T, ctrl);
    assert_eq!((app.browsers.len(), app.active_browser), (2, 1));
    press(&mut app, Key::Tab, ctrl);
    assert_eq!(app.active_browser, 0);
    press(&mut app, Key::Tab, cs);
    assert_eq!(app.active_browser, 1);
    press(&mut app, Key::W, ctrl);
    assert_eq!(app.browsers.len(), 1);
}

#[test]
fn test_buffer_strip_and_browser_screen_render_headless() {
    let mut app = make_test_app();
    app.toggle_browser();
    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 680.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw_input, |ctx| {
        app.render_status_bar(ctx);
        app.render_buffer_strip(ctx, None);
        app.render_browser_canvas(ctx);
    });
    // ブラウザの領域がツールバーの下に決まる
    let rect = app.browser_view_rect.expect("view rect");
    assert!(rect.min.y > 24.0 && rect.width() > 500.0, "{rect:?}");
}

#[test]
fn test_terminal_closes_when_shell_exits() {
    let shell = if cfg!(windows) {
        vz_terminal::ShellCommand {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), "exit 0".into()],
        }
    } else {
        vz_terminal::ShellCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exit 0".into()],
        }
    };
    let mut app = make_test_app();
    app.terminal = Some(
        vz_terminal::Terminal::spawn(&shell, &std::env::temp_dir(), 24, 80, || {}).expect("spawn"),
    );
    app.mode = AppMode::Terminal;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.terminal.is_some() && std::time::Instant::now() < deadline {
        app.poll_terminal();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // ターミナルを閉じて（タブも消え）エディターへ戻る
    assert!(app.terminal.is_none());
    assert_eq!(app.mode, AppMode::Editor);
    assert!(app.status_message.contains("ターミナルを閉じました"));
}

#[test]
fn test_terminal_macro_keys_leave_ctrl_l_to_shell_and_record_input() {
    let mut app = make_test_app();
    app.mode = AppMode::Terminal;
    app.toggle_macro_recording();
    assert!(app.is_recording_macro());
    let ctrl = mods(true, false);
    let mut events = vec![
        key_with(Key::L, ctrl),
        Event::Text("ls".to_owned()),
        key_with(Key::L, mods(true, true)),
    ];
    app.take_terminal_macro_events(&mut events, egui::Modifiers::NONE);
    // Ctrl+L（画面消去）はシェルへ送る。Shift+Ctrl+L は取り除き、記録中なので実行しない
    assert_eq!(events.len(), 2);
    assert!(app.status_message.contains("記録中は実行できません"));
    let recorded = app.key_macro.recording.clone().unwrap();
    assert_eq!(
        recorded,
        [
            macros::MacroStep::Key {
                key: Key::L,
                modifiers: ctrl,
            },
            macros::MacroStep::Text("ls".to_owned()),
        ]
    );
    // ほかの画面の操作は記録しない
    app.mode = AppMode::Editor;
    type_editor(&mut app, "x");
    assert_eq!(app.key_macro.recording.as_ref().unwrap().len(), 2);
    app.mode = AppMode::Terminal;
    let mut events = vec![key_with(Key::M, mods(true, true))];
    app.take_terminal_macro_events(&mut events, egui::Modifiers::NONE);
    assert!(events.is_empty());
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::SaveMacro { .. })
    ));
    // 記録はスクリプトにする（Ctrl+L はキーのまま、文字は insert）
    assert_eq!(
        app.key_macro.pending_save.as_deref(),
        Some("editor.key(\"Ctrl+L\");\neditor.insert(\"ls\");\n")
    );
}

#[test]
fn test_terminal_tab_and_space_do_not_switch_to_editor() {
    for mut app in [make_test_app(), make_sakura_app("abc\n")] {
        app.buffers.push(BufferSlot::new(TextBuffer::new()));
        app.active_buf = 1;
        app.return_mode = AppMode::Editor;
        app.mode = AppMode::Terminal;
        let ctx = egui::Context::default();
        let none = egui::Modifiers::NONE;
        run_terminal_frame(&ctx, &mut app, none, Vec::new());
        // Tab でバッファ帯のタブへフォーカスが移り、Space / Enter で押されていた
        for _ in 0..3 {
            run_terminal_frame(&ctx, &mut app, none, vec![term_key_event(Key::Tab, none)]);
            run_terminal_frame(
                &ctx,
                &mut app,
                none,
                vec![term_key_event(Key::Space, none), Event::Text(" ".into())],
            );
            run_terminal_frame(&ctx, &mut app, none, vec![term_key_event(Key::Enter, none)]);
        }
        assert_eq!(app.mode, AppMode::Terminal);
        assert_eq!(app.active_buf, 1);
        assert_eq!(ctx.memory(|m| m.focused()), None);
    }
}

#[test]
fn test_terminal_ctrl_tab_returns_to_previous_screen() {
    let ctrl = egui::Modifiers::CTRL;
    for back in [AppMode::Editor, AppMode::Filer] {
        for mut app in [make_test_app(), make_sakura_app("abc\n")] {
            app.buffers.push(BufferSlot::new(TextBuffer::new()));
            app.return_mode = back;
            app.mode = AppMode::Terminal;
            let ctx = egui::Context::default();
            run_terminal_frame(&ctx, &mut app, ctrl, vec![term_key_event(Key::Tab, ctrl)]);
            assert_eq!(app.mode, back);
            // 同じフレームでエディターのバッファ切替（Ctrl+Tab）は起きない
            assert_eq!(app.active_buf, 0);
        }
    }
    // Ctrl+Shift+Tab はシェルへ送る（戻らない）
    let mut app = make_test_app();
    app.mode = AppMode::Terminal;
    let ctx = egui::Context::default();
    let cs = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    run_terminal_frame(&ctx, &mut app, cs, vec![term_key_event(Key::Tab, cs)]);
    assert_eq!(app.mode, AppMode::Terminal);
}

#[test]
fn test_terminal_leaves_editor_only_alt_keys_to_shell() {
    let alt = egui::Modifiers::ALT;
    let mut app = make_test_app();
    app.mode = AppMode::Terminal;
    let wrap = app.word_wrap;
    let ctx = egui::Context::default();
    let mut left = Vec::new();
    let _ = ctx.run(
        egui::RawInput {
            events: vec![
                term_key_event(Key::W, alt),
                term_key_event(Key::S, alt),
                term_key_event(Key::O, alt),
                term_key_event(Key::H, alt | egui::Modifiers::SHIFT),
            ],
            modifiers: alt,
            ..Default::default()
        },
        |ctx| {
            app.handle_window_style_keys(ctx);
            left = ctx.input(|i| i.events.clone());
        },
    );
    assert_eq!(left.len(), 4);
    assert!(app.syntax_highlight);
    assert_eq!(app.word_wrap, wrap);
    // Alt+Shift+L（行番号）もシェルへ送る
    let alt_shift = egui::Modifiers {
        alt: true,
        shift: true,
        ..Default::default()
    };
    let _ = ctx.run(
        egui::RawInput {
            events: vec![term_key_event(Key::L, alt_shift)],
            modifiers: alt_shift,
            ..Default::default()
        },
        |ctx| {
            app.handle_window_style_keys(ctx);
            left = ctx.input(|i| i.events.clone());
        },
    );
    assert_eq!(left.len(), 1);
    assert!(app.show_line_numbers);
    // エディターでは今まで通り VZ が取る
    app.mode = AppMode::Editor;
    let _ = ctx.run(
        egui::RawInput {
            events: vec![term_key_event(Key::W, alt)],
            modifiers: alt,
            ..Default::default()
        },
        |ctx| {
            app.handle_window_style_keys(ctx);
            left = ctx.input(|i| i.events.clone());
        },
    );
    assert!(left.is_empty());
    assert_ne!(app.word_wrap, wrap);
}

/// Tab・Space が実際にシェルへ届く: 「echo」Space「vztab」Tab Enter で、補完したファイル名が出力される。
#[test]
fn test_terminal_sends_tab_and_space_to_shell() {
    let shell = if cfg!(windows) {
        vz_terminal::ShellCommand {
            program: "cmd.exe".into(),
            args: vec!["/k".into()],
        }
    } else {
        vz_terminal::ShellCommand {
            program: "bash".into(),
            args: vec!["--norc".into(), "--noprofile".into(), "-i".into()],
        }
    };
    let dir = std::env::temp_dir().join(format!("vz_term_tab_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("vztabfile.txt"), "x").unwrap();

    let mut app = make_test_app();
    app.terminal = Some(vz_terminal::Terminal::spawn(&shell, &dir, 24, 80, || {}).expect("spawn"));
    app.mode = AppMode::Terminal;
    let wait_for = |app: &mut VzEditorApp, pred: &dyn Fn(&str) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            app.poll_terminal();
            if app
                .terminal
                .as_ref()
                .is_some_and(|t| pred(&t.visible_text()))
            {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        false
    };
    // プロンプトが出るまで待つ
    assert!(wait_for(&mut app, &|s| !s.trim().is_empty()));

    let ctx = egui::Context::default();
    let none = egui::Modifiers::NONE;
    let frames = vec![
        vec![Event::Text("echo".into())],
        vec![term_key_event(Key::Space, none), Event::Text(" ".into())],
        vec![Event::Text("vztab".into())],
        vec![term_key_event(Key::Tab, none)],
    ];
    for events in frames {
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| app.handle_events(ctx),
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // 補完の結果が出てから Enter
    assert!(wait_for(&mut app, &|s| s.contains("vztabfile.txt")));
    let _ = ctx.run(
        egui::RawInput {
            events: vec![term_key_event(Key::Enter, none)],
            ..Default::default()
        },
        |ctx| app.handle_events(ctx),
    );
    let ok = wait_for(&mut app, &|s| {
        s.lines().any(|l| l.trim() == "vztabfile.txt")
    });
    let screen = app
        .terminal
        .as_ref()
        .map(|t| t.visible_text())
        .unwrap_or_default();
    assert_eq!(app.mode, AppMode::Terminal);
    app.terminal = None;
    let _ = fs::remove_dir_all(&dir);
    assert!(ok, "画面: {screen}");
}
