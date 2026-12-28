use super::*;
use vz_core::search::{SearchOptions, SearchPattern};

/// 編集のたびに作り直した場合と、変わった行だけ作り直した場合の折り返しが一致するか。
fn assert_wrap_matches_full_build(app: &mut VzEditorApp, cols: usize, what: &str) {
    app.ensure_wrap_layout(cols);
    let buf = &app.buffers[app.active_buf].buffer;
    let expected = WrapLayout::build(buf.text_lines(), cols, buf.revision);
    let actual = app.buffers[app.active_buf].wrap.as_ref().unwrap();
    assert_eq!(actual.rev, expected.rev, "{what}");
    assert_eq!(actual.breaks, expected.breaks, "{what}");
    assert_eq!(actual.row_start, expected.row_start, "{what}");
}

#[test]
fn wrap_layout_rebuilds_only_changed_lines_with_same_result() {
    let mut app = make_test_app();
    let cols = 8;
    let text = (0..30)
        .map(|i| format!("{i:02} 猫と犬 abcdefghijklmnopqrstuvwxyz {}", "x".repeat(i)))
        .collect::<Vec<_>>()
        .join("\n");
    *app.cur_buf_mut() = TextBuffer::from_text(&text);
    assert_wrap_matches_full_build(&mut app, cols, "初回");

    type Edit = fn(&mut TextBuffer);
    let edits: [(&str, Edit); 15] = [
        ("入力", |b| {
            b.set_cursor(3, 5);
            b.insert_text("ABCDEFGHIJ");
        }),
        ("改行を含む入力", |b| {
            b.set_cursor(10, 2);
            b.insert_text("1\n2\n3333333333333");
        }),
        ("Enter", |b| {
            b.set_cursor(0, 4);
            b.insert_newline();
        }),
        ("行頭で BS（行の結合）", |b| {
            b.set_cursor(5, 0);
            b.backspace();
        }),
        ("行末で Del（行の結合）", |b| {
            let len = b.line_char_len(7);
            b.set_cursor(7, len);
            b.delete_char_at_cursor();
        }),
        ("行の削除", |b| {
            b.set_cursor(12, 0);
            b.delete_current_line();
        }),
        ("最終行の削除", |b| {
            let last = b.line_count() - 1;
            b.set_cursor(last, 0);
            b.delete_current_line();
        }),
        ("複数行の選択を削除", |b| {
            b.select_range((2, 3), (9, 4));
            b.delete_selection();
        }),
        ("行の複製", |b| {
            b.set_cursor(4, 0);
            b.duplicate_line();
        }),
        ("Undo", |b| {
            b.undo();
        }),
        ("Undo 2 回", |b| {
            b.undo();
            b.undo();
        }),
        ("Redo", |b| {
            b.redo();
        }),
        ("すべて置換", |b| {
            let p = SearchPattern::new("abc", &SearchOptions::default()).unwrap();
            p.replace_all(b, None, "<\n>");
        }),
        ("内容の入れ替え", |b| {
            b.replace_all(vec!["short".into(), "x".repeat(40)]);
        }),
        ("入れ替えの Undo", |b| {
            b.undo();
        }),
    ];
    for (what, edit) in edits {
        edit(app.cur_buf_mut());
        assert_wrap_matches_full_build(&mut app, cols, what);
    }

    // 描画の間に何度も編集した（記録の上限を超えた）ときは全体を作り直す
    for i in 0..40 {
        let buf = app.cur_buf_mut();
        buf.set_cursor(i % 5, 1);
        buf.insert_text(if i % 2 == 0 { "\n" } else { "yyyyyyyyyy" });
    }
    assert_wrap_matches_full_build(&mut app, cols, "多数の編集");

    // 幅が変わったら全体を作り直す
    assert_wrap_matches_full_build(&mut app, 13, "幅の変更");
}

/// 1 文字ずつ数えた折り返し位置（`wrap_breaks` の速い経路と比べる）。
fn slow_wrap_breaks(line: &str, cols: usize) -> Vec<usize> {
    let mut breaks = Vec::new();
    let mut acc = 0;
    for (i, c) in line.chars().enumerate() {
        let w = vz_core::buffer::char_display_width(c);
        if acc > 0 && acc + w > cols {
            breaks.push(i);
            acc = 0;
        }
        acc += w;
    }
    breaks
}

#[test]
fn wrap_breaks_fast_paths_match_counting() {
    let lines = [
        "",
        "abcdefgh",
        "\t",
        "a\tb\tc",
        "猫ab猫",
        "é□☎\u{301}x",
        "\u{1}\u{7f}a",
    ];
    for line in lines {
        for cols in 1..=24 {
            assert_eq!(
                wrap_breaks(line, cols),
                slow_wrap_breaks(line, cols),
                "{line:?} {cols}"
            );
        }
    }
    // 速い経路の前提: 全角で描く曖昧幅の文字でも、タブ以外の幅は UTF-8 のバイト数を超えない
    assert!(('\0'..=char::MAX).filter(|&c| c != '\t').all(|c| {
        let ambiguous = vz_core::buffer::is_ambiguous_width(c);
        let width = vz_core::buffer::char_display_width(c);
        width.max(1 + usize::from(ambiguous)) <= c.len_utf8()
    }));
}

#[test]
fn wrap_layout_change_matches_full_build() {
    let base: Vec<String> = ["abcdefgh", "ab", "猫猫猫", "", "xyz"]
        .map(String::from)
        .to_vec();
    // （変更後の行, 先頭の変更行, 末尾の変わっていない行数）: 行数・表示行数が同じ・増える・減る
    let cases: [(&[&str], usize, usize); 6] = [
        (&["abcdefgh", "abc", "猫猫猫", "", "xyz"], 1, 3),
        (&["abcdefgh", "abcdefgh", "猫猫猫", "", "xyz"], 1, 3),
        (&["ab", "abcdefgh", "猫猫猫", "", "xyz"], 0, 3),
        (&["abcdefgh", "ab", "猫", "", "xyz"], 2, 2),
        (&["abcdefgh", "ab", "猫猫猫", "", "xyzxyz"], 4, 0),
        (&["abcdefgh", "xyz"], 1, 1),
    ];
    for (lines, first, tail) in cases {
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        let mut layout = wrap::WrapLayout::build(&base, 4, 1);
        layout.apply_change(&lines, first, tail, 2);
        let full = wrap::WrapLayout::build(&lines, 4, 2);
        assert_eq!(layout.breaks, full.breaks, "{lines:?}");
        assert_eq!(layout.row_start, full.row_start, "{lines:?}");
        assert_eq!(layout.rev, 2);
    }
}
