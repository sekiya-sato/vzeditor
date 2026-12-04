use super::*;

#[test]
fn tortoisegit_sync_is_the_last_external_app_action() {
    let mut app = make_test_app();
    let last_item = |app: &VzEditorApp| {
        app.build_menu_entries(TopMenu::Tools)
            .into_iter()
            .find_map(|entry| match entry {
                MenuEntry::Submenu {
                    label: "他アプリ連携",
                    mut items,
                } => items.pop(),
                _ => None,
            })
            .unwrap()
    };
    assert!(matches!(last_item(&app), MenuEntry::Item {
        label: "TortoiseGitで同期",
        shortcut: "Alt+Shift+G",
        action: MenuAction::OpenTortoiseGitSync,
        enabled,
    } if enabled == cfg!(windows)));
    app.cur_buf_mut().file_path = None;
    assert!(matches!(
        last_item(&app),
        MenuEntry::Item { enabled: false, .. }
    ));
}

#[test]
fn test_send_prefix_keys() {
    let ctx = egui::Context::default();
    let mut app = make_test_app();
    // Alt+C は透過・最前面のキーと重ならない
    assert_eq!(
        window_style_key_action(
            Key::C,
            Some(Key::C),
            egui::Modifiers {
                alt: true,
                ..Default::default()
            }
        ),
        None
    );

    // Alt+C → 2打目待ち。C / X 以外は取り消し、文字も入力されない
    let run = |app: &mut VzEditorApp, events: Vec<Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.handle_send_keys(ctx));
    };
    run(
        &mut app,
        vec![key_event(Key::C, true), Event::Text("c".into())],
    );
    assert!(app.send_prefix);
    run(
        &mut app,
        vec![key_event(Key::D, false), Event::Text("d".into())],
    );
    assert!(!app.send_prefix);
    assert_eq!(app.status_message, "送信を取り消しました");
    assert!(app.pending_send.is_none());

    // 2打目待ちの間の IME 入力はエディターに入らない
    let before = app.cur_buf().text_lines().join("\n");
    let input = egui::RawInput {
        events: vec![key_event(Key::C, true)],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_events(ctx));
    assert!(app.send_prefix);
    let input = egui::RawInput {
        events: vec![
            Event::Ime(egui::ImeEvent::Preedit("ｃ".into())),
            Event::Ime(egui::ImeEvent::Commit("ｃ".into())),
            Event::Text("c".into()),
        ],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.handle_events(ctx));
    assert_eq!(app.cur_buf().text_lines().join("\n"), before);
    assert!(app.ime_preedit.is_empty());
    app.send_prefix = false;

    // 空のバッファでは送らない（2打目は Alt を押したままでもよい）
    app.buffers = vec![BufferSlot::new(TextBuffer::new())];
    run(&mut app, vec![key_event(Key::C, true)]);
    run(&mut app, vec![key_event(Key::X, true)]);
    assert!(!app.send_prefix);
    assert!(app.pending_send.is_none());
    assert!(app.status_message.contains("Codex へ送る文字がありません"));

    // 2打目の割り当て（P は GitHub Desktop の Push。実際の送信はテストで起こさない）
    let opts = |with_location, paste_only| SendOptions {
        with_location,
        paste_only,
    };
    let none = SendOptions::default();
    assert_eq!(
        send_target_for_key(Key::C, false, false),
        Some((SendTarget::ClaudeCode, none))
    );
    assert_eq!(
        send_target_for_key(Key::X, false, false),
        Some((SendTarget::Codex, none))
    );
    // Shift 付きは場所付き、V / B は貼り付けのみ
    assert_eq!(
        send_target_for_key(Key::C, false, true),
        Some((SendTarget::ClaudeCode, opts(true, false)))
    );
    assert_eq!(
        send_target_for_key(Key::X, false, true),
        Some((SendTarget::Codex, opts(true, false)))
    );
    assert_eq!(
        send_target_for_key(Key::V, false, false),
        Some((SendTarget::ClaudeCode, opts(false, true)))
    );
    assert_eq!(
        send_target_for_key(Key::B, false, true),
        Some((SendTarget::Codex, opts(true, true)))
    );
    assert_eq!(
        send_target_for_key(Key::P, false, false),
        Some((SendTarget::GitHubDesktop, none))
    );
    assert_eq!(
        send_target_for_key(Key::N, false, false),
        Some((SendTarget::ClaudeCodeNewSession, none))
    );
    assert_eq!(
        send_target_for_key(Key::M, false, false),
        Some((SendTarget::CodexNewSession, none))
    );
    assert_eq!(send_target_for_key(Key::N, true, false), None);
    assert_eq!(send_target_for_key(Key::P, true, false), None);
    assert_eq!(send_target_for_key(Key::V, true, false), None);
    assert_eq!(send_target_for_key(Key::D, false, false), None);
    // Alt+P は Markdown 切替（両方式共通）。Alt+C の後の P は handle_send_keys が先に取る
    assert_eq!(
        window_style_key_action(
            Key::P,
            Some(Key::P),
            egui::Modifiers {
                alt: true,
                ..Default::default()
            }
        ),
        Some(MenuAction::ToggleMarkdownView)
    );
}

#[test]
fn test_send_text_selection_and_location() {
    let mut app = make_test_app();
    let mut buf = TextBuffer::from_lines(vec![
        "fn a() {".to_string(),
        "    1".to_string(),
        "}".to_string(),
        String::new(),
    ]);
    buf.file_path = Some(std::path::PathBuf::from("/src/a.rs"));
    app.buffers = vec![BufferSlot::new(buf)];

    // 選択が無ければバッファ全体（末尾の空行は除く）。場所付きは行番号なし
    assert_eq!(app.send_text(false).as_deref(), Some("fn a() {\n    1\n}"));
    assert_eq!(
        app.send_text(true).as_deref(),
        Some("/src/a.rs\n```rs\nfn a() {\n    1\n}\n```")
    );

    // 2 行目全体と 3 行目の先頭まで選ぶと、3 行目は含めない
    app.cur_buf_mut().select_range((1, 0), (2, 0));
    assert_eq!(app.send_text(false).as_deref(), Some("    1"));
    assert_eq!(
        app.send_text(true).as_deref(),
        Some("/src/a.rs:2\n```rs\n    1\n```")
    );

    // 1 行目の途中から 3 行目まで
    app.cur_buf_mut().select_range((0, 3), (2, 1));
    assert_eq!(
        app.send_text(true).as_deref(),
        Some("/src/a.rs:1-3\n```rs\na() {\n    1\n}\n```")
    );

    // 空白だけの選択は送らない
    app.cur_buf_mut().select_range((3, 0), (3, 0));
    assert!(app.cur_buf().selection_range().is_none());
    app.buffers = vec![BufferSlot::new(TextBuffer::from_lines(vec![
        "  ".to_string(),
        "x".to_string(),
    ]))];
    app.cur_buf_mut().select_range((0, 0), (0, 2));
    assert_eq!(app.send_text(false), None);
}

#[test]
fn test_send_whole_buffer_over_limit_asks_first() {
    let mut app = make_test_app();
    let text: String = (1..=send::SEND_CONFIRM_LINES)
        .map(|i| {
            format!(
                "line {i}
"
            )
        })
        .collect();
    app.cur_buf_mut().insert_text(&text);
    app.cur_buf_mut().clear_selection();
    app.start_send(SendTarget::ClaudeCode, SendOptions::default());
    // 送らずに確認画面を出す（本文の行数は末尾の空行を除いて数える）
    assert!(app.pending_send.is_none());
    match &app.filer_modal {
        Some(FilerModal::ConfirmSendBuffer { target, lines, .. }) => {
            assert_eq!(*target, SendTarget::ClaudeCode);
            assert_eq!(*lines, send::SEND_CONFIRM_LINES + 3);
        }
        other => panic!("確認画面が出ていない: {other:?}"),
    }
    // キャンセルすると送らずに閉じる
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.render_filer_modal(ctx));
    assert!(app.filer_modal.is_none());
    assert!(app.pending_send.is_none());
    assert_eq!(app.status_message, "送信を取り消しました");
}
