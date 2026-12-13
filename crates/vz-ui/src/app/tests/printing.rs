use super::*;

#[test]
fn test_ctrl_p_prints_instead_of_markdown_toggle() {
    let ctx = egui::Context::default();
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    let ctrl_p = Event::Key {
        key: Key::P,
        physical_key: Some(Key::P),
        pressed: true,
        repeat: false,
        modifiers: ctrl,
    };
    {
        let mut app = make_sakura_app("abc\n");
        run_editor(&ctx, &mut app, ctrl, vec![ctrl_p.clone()]);
        // Markdown 切替ではなく印刷の確認（プリンターが無ければその旨を表示）
        assert!(!app.is_markdown_view());
        let opened = matches!(app.filer_modal, Some(FilerModal::ConfirmPrint { .. }));
        assert!(
            opened || app.status_message.contains("プリンター"),
            "{}",
            app.status_message
        );
        // Markdown ビュー中の Ctrl+P も印刷
        app.filer_modal = None;
        app.toggle_markdown_view();
        run_editor(&ctx, &mut app, ctrl, vec![ctrl_p.clone()]);
        assert!(app.is_markdown_view());
    }
}

#[test]
fn test_initial_printer_prefers_last_then_default() {
    use crate::app::print::initial_printer;
    let printers = ["A".to_string(), "B".to_string(), "C".to_string()];
    assert_eq!(initial_printer(&printers, Some("C"), Some("B")), 2);
    // 前回のプリンターが無くなっていれば既定
    assert_eq!(initial_printer(&printers, Some("X"), Some("B")), 1);
    assert_eq!(initial_printer(&printers, None, Some("B")), 1);
    // どちらも無ければ先頭
    assert_eq!(initial_printer(&printers, None, Some("X")), 0);
    assert_eq!(initial_printer(&printers, None, None), 0);
}

#[test]
fn test_print_layout_uses_current_buffer_and_setup() {
    let mut app = make_sakura_app("1\n2\n3\n");
    let doc = app.layout_for_print().unwrap();
    assert_eq!(doc.pages.len(), 1);
    assert_eq!(doc.pages[0].lines().len(), 4);
    assert!(doc.setup.page_numbers);
    app.print_setup.page_numbers = false;
    app.print_setup.orientation = Orientation::Landscape;
    let doc = app.layout_for_print().unwrap();
    assert_eq!(doc.page_label(0), None);
    assert_eq!(doc.setup.orientation, Orientation::Landscape);
}

#[test]
fn test_print_layout_without_header() {
    let mut app = make_sakura_app("1\n2\n3\n");
    assert!(app.print_setup.header);
    app.print_setup.header = false;
    let doc = app.layout_for_print().unwrap();
    // ファイル名と日時を省き、ページ番号だけ残る
    assert_eq!(doc.header_items(0), vec![doc.header_items(0)[0].clone()]);
    assert_eq!(doc.header_items(0)[0].1, "1 / 1");
}

#[test]
fn test_print_layout_in_markdown_view_uses_view_image() {
    use vz_print::{PrintItem, PrintPage};
    let mut app = make_test_app();
    // 編集モードは行番号付きの行
    let doc = app.layout_for_print().unwrap();
    assert!(matches!(doc.pages[0], PrintPage::Lines(_)));
    // ビューモードはビューの見た目（記号は描画に変わり、行番号は無い）
    app.toggle_markdown_view();
    let doc = app.layout_for_print().unwrap();
    assert_eq!(doc.pages.len(), 1);
    let PrintPage::Items(items) = &doc.pages[0] else {
        panic!("図のページではない");
    };
    let texts: String = items
        .iter()
        .filter_map(|i| match i {
            PrintItem::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains("Title") && texts.contains("Bold"), "{texts}");
    assert!(!texts.contains('#') && !texts.contains('*') && !texts.contains('`'));
    assert!(doc.pages[0].lines().is_empty());
}
