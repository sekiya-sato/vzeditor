//! マクロ（記録 → スクリプト、実行、ESC 停止、Undo、一覧・編集）。

use super::*;

/// 名前と本文でマクロを作って保存する（一覧の先頭に入る）。
fn save_script(app: &mut VzEditorApp, name: &str, script: &str) {
    app.open_new_macro_editor();
    let Some(FilerModal::EditMacro(mut editor)) = app.filer_modal.take() else {
        panic!("新規作成ダイアログが開かない");
    };
    editor.name = name.to_owned();
    editor.text = script.to_owned();
    assert_eq!(app.save_edited_macro(&editor), Ok(()));
}

#[test]
fn test_macro_records_script_and_replays() {
    let none = mods(false, false);
    let ctrl_shift = mods(true, true);
    let mut app = make_sakura_app("abc\ndef\nghi\n");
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
    assert_eq!(
        app.key_macro.current.as_ref().unwrap().script,
        "editor.move_home();\neditor.insert(\"- \");\neditor.move_down();\n"
    );
    // 保存しなくても実行できる
    app.filer_modal = None;
    app.discard_recorded_macro();
    press(&mut app, Key::L, ctrl_shift);
    wait_macro(&mut app);
    press(&mut app, Key::L, ctrl_shift);
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[..3], ["- abc", "- def", "- ghi"]);
    assert_eq!(app.cur_buf().cursor_pos(), (3, 0));
    assert!(app.status_message.contains("実行しました"));
    // Undo 1 回で 1 回分の実行前に戻る
    app.menu_undo();
    assert_eq!(app.cur_buf().text_lines()[..3], ["- abc", "- def", "ghi"]);
    assert_eq!(app.cur_buf().cursor_pos(), (2, 0));
}

#[test]
fn test_macro_paste_uses_clipboard_copied_in_macro() {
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
    assert_eq!(
        app.key_macro.list.macros[0].script,
        "editor.copy();\neditor.move_down();\neditor.paste();\n"
    );
    app.cur_buf_mut().set_cursor(0, 0);
    app.clipboard_out = None;
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(
        app.cur_buf().text_lines()[..4],
        ["one", "one", "one", "two"]
    );
}

#[test]
fn test_recorded_steps_become_script() {
    let steps = [
        macros::MacroStep::Key {
            key: Key::ArrowDown,
            modifiers: mods(false, false),
        },
        macros::MacroStep::Key {
            key: Key::ArrowDown,
            modifiers: mods(false, false),
        },
        macros::MacroStep::Key {
            key: Key::Home,
            modifiers: mods(true, false),
        },
        macros::MacroStep::Key {
            key: Key::ArrowDown,
            modifiers: mods(false, true),
        },
        macros::MacroStep::Text("a".to_owned()),
        macros::MacroStep::Text("\"b\"".to_owned()),
        macros::MacroStep::Cut,
        macros::MacroStep::Copy(mods(true, true)),
        macros::MacroStep::Paste(mods(true, true)),
        macros::MacroStep::Paste(mods(false, true)),
    ];
    assert_eq!(
        macros::steps_to_script(&steps),
        "editor.move_down(2);\n\
         editor.move_top();\n\
         editor.key(\"Shift+Down\");\n\
         editor.insert(\"a\\\"b\\\"\");\n\
         editor.cut();\n\
         editor.key(\"Ctrl+Shift+C\");\n\
         editor.key(\"Ctrl+Shift+V\");\n\
         editor.paste();\n"
    );
}

#[test]
fn test_load_selects_macro_and_remove() {
    let mut app = make_sakura_app("x\n");
    save_script(&mut app, "one", "editor.insert(\"1\");");
    save_script(&mut app, "two", "editor.insert(\"2\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    // Ctrl+L で一覧（実行中の two が選ばれている）、古い one を読み込んで実行
    press(&mut app, Key::L, mods(true, false));
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::LoadMacro { selected: 0 })
    ));
    app.filer_modal = None;
    app.load_and_run_macro(1, 1);
    wait_macro(&mut app);
    assert_eq!(app.key_macro.list.current.as_deref(), Some("one"));
    assert_eq!(app.cur_buf().text_lines()[0], "21x");
    app.remove_saved_macro(1);
    assert!(app.key_macro.current.is_none());
    assert_eq!(app.key_macro.list.macros.len(), 1);
}

#[test]
fn test_edit_saved_macro_checks_syntax_and_renames_in_place() {
    let mut app = make_sakura_app("x\n");
    save_script(&mut app, "one", "editor.insert(\"1\");");
    save_script(&mut app, "two", "editor.insert(\"2\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    // 一覧の先頭（実行中の two）を編集する
    app.open_macro_editor(0);
    let Some(FilerModal::EditMacro(mut editor)) = app.filer_modal.take() else {
        panic!("編集ダイアログが開かない");
    };
    assert_eq!(editor.original.as_deref(), Some("two"));
    assert_eq!(editor.text, "editor.insert(\"2\");");

    // 既にある名前・構文の誤り・空は保存しない
    editor.name = "one".to_owned();
    assert!(app.save_edited_macro(&editor).is_err());
    editor.name = "二".to_owned();
    editor.text = "editor.insert(\"3\");\neditor.move_home(".to_owned();
    let err = app.save_edited_macro(&editor).unwrap_err();
    assert!(err.starts_with("2 行"), "{err}");
    editor.text = "\n ".to_owned();
    assert!(app.save_edited_macro(&editor).is_err());
    assert_eq!(app.key_macro.list.macros[0].name, "two");

    editor.text = "editor.insert(\"3\");\r\neditor.move_top();".to_owned();
    assert_eq!(app.save_edited_macro(&editor), Ok(()));
    let names: Vec<&str> = app
        .key_macro
        .list
        .macros
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(names, ["二", "one"]);
    assert_eq!(
        app.key_macro.list.macros[0].script,
        "editor.insert(\"3\");\neditor.move_top();"
    );
    assert_eq!(app.key_macro.list.current.as_deref(), Some("二"));
    // Shift+Ctrl+L で編集後の内容を実行する
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[0], "23x");
}

#[test]
fn test_editing_selected_macro_updates_macro_to_run() {
    let mut app = make_sakura_app("x\n");
    save_script(&mut app, "one", "editor.insert(\"1\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    // 保存しない記録が実行するマクロになっても、一覧で選択中（*）は one
    app.toggle_macro_recording();
    type_editor(&mut app, "r");
    app.toggle_macro_recording();
    app.filer_modal = None;
    app.discard_recorded_macro();
    assert_eq!(app.key_macro.list.current.as_deref(), Some("one"));
    // 選択中の one を編集して保存すると、Shift+Ctrl+L は編集後の one を実行する
    app.open_macro_editor(0);
    let Some(FilerModal::EditMacro(mut editor)) = app.filer_modal.take() else {
        panic!("編集ダイアログが開かない");
    };
    editor.text = "editor.insert(\"2\");".to_owned();
    assert_eq!(app.save_edited_macro(&editor), Ok(()));
    assert_eq!(app.key_macro.current.as_ref().unwrap().name, "one");
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[0], "1r2x");
}

#[test]
fn test_macro_list_reloads_changes_from_other_window() {
    use vz_macro::store::{MacroEdit, MacroList, MacroRecord};
    let dir = fresh_test_dir("vz_macro_reload");
    let file = dir.join("macros2.ini");
    let mut app = make_sakura_app("x\n");
    app.key_macro = macros::KeyMacro::load(Some(file.clone()));
    save_script(&mut app, "one", "editor.insert(\"1\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    let record = |name: &str, script: &str| MacroRecord {
        name: name.to_owned(),
        script: script.to_owned(),
        ..MacroRecord::default()
    };
    // ほかの VZ で編集。一覧を開くまでは前の内容で実行する
    let edited = record("one", "editor.insert(\"2\");");
    MacroList::update(
        &file,
        MacroEdit::Replace {
            old: "one",
            record: &edited,
        },
    )
    .unwrap();
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[0], "11x");
    // Ctrl+L で読み直し、実行するマクロも編集後になる
    app.open_macro_list();
    app.filer_modal = None;
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[0], "112x");
    // 名前の変更にも従い、削除されたら実行しない
    let renamed = record("uno", "editor.insert(\"3\");");
    MacroList::update(
        &file,
        MacroEdit::Replace {
            old: "one",
            record: &renamed,
        },
    )
    .unwrap();
    app.open_macro_list();
    app.filer_modal = None;
    assert_eq!(app.key_macro.current.as_ref().unwrap().name, "uno");
    MacroList::update(&file, MacroEdit::Remove("uno")).unwrap();
    app.open_macro_list();
    app.filer_modal = None;
    assert!(app.key_macro.current.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_macro_list_reloads_same_size_and_time_edit() {
    use vz_macro::store::MacroList;
    let dir = fresh_test_dir("vz_macro_same_stamp");
    let file = dir.join("macros2.ini");
    let mut app = make_sakura_app("x\n");
    app.key_macro = macros::KeyMacro::load(Some(file.clone()));
    save_script(&mut app, "one", "editor.insert(\"1\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    // ほかの VZ が、サイズも更新日時も変えずに書き換えた
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("\"1\"", "\"2\"")).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    app.open_macro_list();
    app.filer_modal = None;
    let script = |app: &VzEditorApp| app.key_macro.current.as_ref().unwrap().script.clone();
    assert_eq!(script(&app), "editor.insert(\"2\");");
    // 読めない間は今の一覧と実行するマクロを残す
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(MacroList::try_load_from(&file).is_err());
    app.open_macro_list();
    app.filer_modal = None;
    assert_eq!(app.key_macro.list.macros.len(), 1);
    assert_eq!(script(&app), "editor.insert(\"2\");");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_repeat_runs_and_undo_reverts_all_rounds() {
    let mut app = make_sakura_app("x\n");
    save_script(&mut app, "prefix", "editor.insert(\"1\");");
    app.load_and_run_macro(0, 0);
    assert_eq!(app.cur_buf().text_lines()[0], "x");
    app.load_and_run_macro(0, 3);
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines()[0], "111x");
    assert!(app.status_message.contains("3 回実行しました"));
    app.menu_undo();
    assert_eq!(app.cur_buf().text_lines()[0], "x");
}

#[test]
fn test_repeat_macro_stops_at_dialog_on_last_step() {
    let mut app = make_sakura_app("x\n");
    save_script(
        &mut app,
        "close",
        "editor.insert(\"1\");\neditor.key(\"Shift+F4\");",
    );
    app.load_and_run_macro(0, 3);
    wait_macro(&mut app);
    assert!(matches!(
        app.filer_modal,
        Some(FilerModal::ConfirmCloseBuffer { .. })
    ));
    assert_eq!(app.cur_buf().text_lines()[0], "1x");
    assert!(
        app.status_message.contains("中断"),
        "{}",
        app.status_message
    );
    assert!(!app.is_running_macro());
    assert!(!app.key_macro.playing);
}

#[test]
fn test_escape_stops_infinite_loop_and_undo_reverts_partial_edits() {
    let mut app = make_sakura_app("x\n");
    app.key_macro.current = Some(macros::CurrentMacro {
        name: "loop".to_owned(),
        script: "editor.insert(\"a\");\nloop { }".to_owned(),
    });
    app.run_current_macro();
    assert!(app.is_running_macro());
    let ctx = egui::Context::default();
    let frame = |app: &mut VzEditorApp, key: Key| {
        let input = egui::RawInput {
            events: vec![key_with(key, mods(false, false))],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.poll_running_macro(ctx);
            app.handle_events(ctx);
        });
    };
    // 実行中はエディターのキーを受け付けない
    frame(&mut app, Key::Home);
    assert!(app.is_running_macro());
    assert_eq!(app.cur_buf().cursor_pos(), (0, 1));
    frame(&mut app, Key::Escape);
    wait_macro(&mut app);
    assert!(!app.is_running_macro());
    assert!(
        app.status_message.contains("ESC で停止しました"),
        "{}",
        app.status_message
    );
    // ESC でファイラーへ移らない
    assert_eq!(app.mode, AppMode::Editor);
    assert_eq!(app.cur_buf().text_lines()[0], "ax");
    app.menu_undo();
    assert_eq!(app.cur_buf().text_lines()[0], "x");
}

#[test]
fn test_script_api_reads_and_edits_document() {
    let mut app = make_sakura_app("foo\nbar\nfoo\n");
    app.key_macro.current = Some(macros::CurrentMacro {
        name: String::new(),
        script: r#"
            let n = 0;
            while editor.find("foo") {
                editor.insert("FOO" + n);
                n += 1;
            }
            editor.goto_line(2);
            editor.move_end();
            editor.insert(" " + editor.line_count() + " " + editor.line_text(1));
            editor.select_line();
            if editor.has_selection() { editor.message("選択: " + editor.selected_text().len()); }
        "#
        .to_owned(),
    });
    app.run_current_macro();
    wait_macro(&mut app);
    assert_eq!(
        app.cur_buf().text_lines()[..3],
        ["FOO0", "bar 4 FOO0", "FOO1"]
    );
    assert_eq!(app.status_message, "選択: 11");
    // エラーは行を示して止まり、そこまでの変更は Undo 1 回で戻る
    app.key_macro.current = Some(macros::CurrentMacro {
        name: "bad".to_owned(),
        script: "editor.insert(\"z\");\neditor.goto_line(\"x\");".to_owned(),
    });
    app.run_current_macro();
    wait_macro(&mut app);
    assert!(
        app.status_message.contains("2 行"),
        "{}",
        app.status_message
    );
    assert!(app.status_message.contains("中断"));
    app.menu_undo();
    assert_eq!(app.cur_buf().text_lines()[1], "bar 4 FOO0");
}

#[test]
fn test_check_button_warns_without_touching_document() {
    let mut app = make_sakura_app("a\nb\n");
    app.open_new_macro_editor();
    let Some(FilerModal::EditMacro(mut editor)) = app.filer_modal.take() else {
        panic!("新規作成ダイアログが開かない");
    };
    editor.text = "editor.move_home();\neditor.insert(\"// \");\neditor.move_down();".to_owned();
    app.check_edited_macro(&mut editor);
    let findings = editor.findings.clone().unwrap();
    assert!(
        findings
            .iter()
            .all(|f| f.level == vz_macro::lint::Level::Info),
        "{findings:?}"
    );
    // 試しの実行は写しで行い、本物の文書は変えない
    assert_eq!(app.cur_buf().text_lines()[..2], ["a", "b"]);

    editor.text =
        "editor.key(\"Ctrl+W\");\nwhile editor.find(\"a\") { editor.move_top(); }".to_owned();
    app.check_edited_macro(&mut editor);
    let findings = editor.findings.clone().unwrap();
    let warnings: Vec<_> = findings
        .iter()
        .filter(|f| f.level == vz_macro::lint::Level::Warning)
        .collect();
    assert_eq!(warnings.len(), 2, "{findings:?}");
    assert_eq!(warnings[0].line, Some(1));
    assert!(warnings[1].message.contains("無限ループ"));
    assert_eq!(app.cur_buf().text_lines()[..2], ["a", "b"]);
}

#[test]
fn test_macro_switches_buffer_by_file_name() {
    let mut app = make_sakura_app("x\n");
    let mut named = |path: &str, text: &str| {
        let mut buf = TextBuffer::from_lines(vec![text.to_owned()]);
        buf.file_path = Some(PathBuf::from(path));
        app.buffers.push(BufferSlot::new(buf));
    };
    named("work/dir-commic.txt", "dir");
    named("work/memo.txt", "memo");
    app.switch_buffer_to(1);
    let script = r#"
        if editor.file_name() == "dir-commic.txt" {
            if editor.switch_file("memo.txt") && editor.file_name() == "memo.txt" {
                editor.move_end();
                editor.insert(" ok");
            }
            if !editor.switch_file("none.txt") { editor.insert("!"); }
            editor.switch_file("commic");
        }
    "#;
    save_script(&mut app, "switch", script);
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    assert_eq!(app.buffers[2].buffer.text_lines()[0], "memo ok!");
    assert_eq!(app.active_buf, 1);
    // 名前が違えば何もしない
    app.switch_buffer_to(0);
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    assert_eq!(app.active_buf, 0);
    assert_eq!(app.buffers[2].buffer.text_lines()[0], "memo ok!");
}

#[test]
fn test_macro_clipboard_search_and_dialog_gate_transfer() {
    for (query, key, modifiers, expected) in [
        ("Search Title\n未使用", Key::Y, egui::Modifiers::SHIFT, true),
        ("search title", Key::Enter, egui::Modifiers::NONE, true),
        ("search title", Key::N, egui::Modifiers::NONE, false),
        ("search title", Key::Escape, egui::Modifiers::NONE, false),
        ("missing", Key::Enter, egui::Modifiers::NONE, false),
        ("", Key::Escape, egui::Modifiers::NONE, false),
    ] {
        let mut app = make_sakura_app("先頭\nSearch Title.zip\n");
        app.cur_buf_mut().file_path = Some(PathBuf::from("dir-commic.txt"));
        let mut memo = TextBuffer::from_lines(vec!["前".into(), "".into(), "後".into()]);
        memo.file_path = Some(PathBuf::from("memo-20220913.txt"));
        app.buffers.push(BufferSlot::new(memo));
        app.clipboard_out = Some(query.into());
        save_script(
            &mut app,
            "検索して転記",
            r#"
                if !editor.find_clipboard() {
                    editor.alert("見つかりませんでした");
                    return;
                }
                if !editor.confirm("転記しますか？") { return; }
                editor.key("F11");
                editor.switch_file("memo-20220913.txt");
                editor.goto_line(2);
                editor.paste();
                editor.insert("\n");
            "#,
        );
        app.load_and_run_macro(0, 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !app.macro_dialog_open() && std::time::Instant::now() < deadline {
            app.poll_macro(std::time::Duration::from_millis(10));
        }
        assert!(app.macro_dialog_open(), "query={query:?}");
        assert!(app.poll_macro(std::time::Duration::ZERO));
        assert_eq!(app.clipboard_out.as_deref(), Some(query));
        assert_eq!(app.buffers[1].buffer.text_lines(), ["前", "", "後"]);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.render_macro_dialog(ctx)
        });
        let _ = ctx.run(
            egui::RawInput {
                events: vec![key_with(key, modifiers)],
                modifiers,
                ..Default::default()
            },
            |ctx| app.render_macro_dialog(ctx),
        );
        assert!(!app.macro_dialog_open(), "query={query:?}, key={key:?}");
        wait_macro(&mut app);
        if expected {
            assert_eq!(app.cur_buf().text_lines(), ["前", "Search Title", "", "後"]);
            app.menu_undo();
        }
        assert_eq!(app.buffers[1].buffer.text_lines(), ["前", "", "後"]);
    }
}

#[test]
fn test_macro_dialog_ignores_opening_and_repeated_enter() {
    let mut app = make_sakura_app("本文");
    save_script(
        &mut app,
        "確認",
        r#"if editor.confirm("続けますか？") { editor.insert("ok"); }"#,
    );
    app.load_and_run_macro(0, 1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !app.macro_dialog_open() && std::time::Instant::now() < deadline {
        app.poll_macro(std::time::Duration::from_millis(10));
    }
    assert!(app.macro_dialog_open());
    let ctx = egui::Context::default();
    for key in [Key::Enter, Key::Enter, Key::N] {
        let _ = ctx.run(
            egui::RawInput {
                events: vec![key_with(key, egui::Modifiers::NONE)],
                ..Default::default()
            },
            |ctx| app.render_macro_dialog(ctx),
        );
        assert_eq!(app.macro_dialog_open(), key != Key::N);
    }
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().text_lines(), ["本文"]);
}

/// 実行中に利用者がタブを替えたら止め、別の文書を書き換えない。Markdown ビューではすべて置換もしない
#[test]
fn test_macro_stops_when_the_user_switches_tabs() {
    let mut app = make_sakura_app("one");
    app.add_buffer(TextBuffer::from_text("two"));
    app.active_buf = 0;
    save_script(&mut app, "loop", "loop { editor.insert(\"x\"); }");
    app.load_and_run_macro(0, 1);
    assert!(app.is_running_macro());
    app.switch_buffer_to(1);
    wait_macro(&mut app);
    assert!(app.status_message.contains("中断"));
    assert_eq!(app.cur_buf().line(0), "two");
    assert!(!app.is_running_macro());

    app.cur_buf_mut().file_path = Some(PathBuf::from("a.md"));
    app.cur_slot_mut().markdown.visible = true;
    save_script(&mut app, "replace", "editor.replace_all(\"two\", \"2\");");
    app.load_and_run_macro(0, 1);
    wait_macro(&mut app);
    assert_eq!(app.cur_buf().line(0), "two");
}
