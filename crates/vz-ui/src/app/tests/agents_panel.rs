//! プロジェクトタブの AI セッション表示（F4。Windows のみ）。WebView は作らず、キーと状態だけを見る。

use super::*;

#[test]
fn test_f4_toggles_agents_panel_only_in_project_tab() {
    let dir = fresh_test_dir("vz_agents_f4");
    let none = mods(false, false);
    let mut app = make_test_app();

    // 通常のタブの F4 は上下分割
    press(&mut app, Key::F4, none);
    assert!(app.cur_slot().split.is_some());
    press(&mut app, Key::F4, none);
    assert!(app.cur_slot().split.is_none());

    app.open_project(dir.clone());
    press(&mut app, Key::F4, none);
    if cfg!(windows) {
        // プロジェクトタブの F4 は AI セッション表示。分割はしない（Alt+S で分割できる）
        assert!(app.agents.visible);
        assert!(app.cur_slot().split.is_none());
        // 表示してもキー入力はエディターのまま
        assert!(!app.agents.focus_requested());
        app.toggle_split();
        assert!(app.cur_slot().split.is_some());
        press(&mut app, Key::F4, none);
        assert!(!app.agents.visible);
    } else {
        // ほかの OS は上下分割のまま
        assert!(!app.agents.visible);
        assert!(app.cur_slot().split.is_some());
    }

    // 通常のタブでは表示を変えない
    app.switch_buffer_to(0);
    app.toggle_agents_panel();
    assert!(!app.agents.visible);
    fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn test_alt_o_moves_between_editor_panes_and_agents_panel() {
    let dir = fresh_test_dir("vz_agents_alt_o");
    let mut app = make_test_app();
    app.open_project(dir.clone());

    // 表示していなければ、今までどおりペインの切替だけ
    app.switch_pane_or_agents();
    assert!(!app.agents.focus_requested());

    app.toggle_agents_panel();
    app.switch_pane_or_agents();
    assert!(app.agents.focus_requested());

    // 分割中: 上のペイン → 下のペイン → AI セッション表示
    let mut app = make_test_app();
    app.open_project(dir.clone());
    app.toggle_agents_panel();
    app.toggle_split();
    app.switch_split_pane();
    assert!(app.cur_slot().split.as_ref().unwrap().active_top);
    app.switch_pane_or_agents();
    assert!(!app.cur_slot().split.as_ref().unwrap().active_top);
    assert!(!app.agents.focus_requested());
    app.switch_pane_or_agents();
    assert!(app.agents.focus_requested());
    fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn test_session_restores_agents_panel_and_url() {
    let dir = fresh_test_dir("vz_agents_session");
    let root = dir.join("proj");
    fs::create_dir_all(&root).unwrap();
    let session_dir = dir.join("session");
    let url = "http://127.0.0.1:8080/sessions/efb5134b-5fe9-44f4-a989-361a8427c713?project=proj";

    // 一度も表示していなければ行を書かない
    let mut app = make_test_app();
    app.open_project(root.clone());
    app.save_session(&session_dir).unwrap();
    let (entries, _) = session::read_session(&session_dir).unwrap();
    assert!(!entries.iter().any(|e| e.kind == EntryKind::AgentsView));

    // 表示中のセッションの URL と、表示していたかを戻す
    app.agents.restore(Some(url.to_string()), true);
    app.save_session(&session_dir).unwrap();
    let mut app2 = make_test_app();
    app2.restore_test_session(&session_dir);
    assert!(app2.is_project_tab_active());
    assert!(app2.agents.visible);
    assert_eq!(app2.agents.pending_url(), Some(url));
    fs::remove_dir_all(&dir).unwrap();
}
