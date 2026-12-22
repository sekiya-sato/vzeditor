//! プロジェクトモードの AI セッション表示（F4。Windows のみ）: 右のエディターの下に agentsview
//! （AI の開発セッションの一覧）を WebView で出す。WebView 自体は vz-browser。
//! プロジェクトタブは 1 つなので、表示もアプリに 1 つ。

use super::*;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use vz_browser::{BrowserEvent, EmbeddedBrowser};

/// AI セッション表示の最小の高さと、上のエディターに残す高さ。
const MIN_PANEL_H: f32 = 80.0;
const MIN_EDITOR_H: f32 = 100.0;
/// サーバーが止まっているとき、接続を確かめ直す間隔。
const RECHECK_INTERVAL: Duration = Duration::from_secs(5);

/// F4 の AI セッション表示を使える OS か（Windows のみ。ほかの OS の F4 は上下分割のまま）。
pub(super) fn agents_view_supported() -> bool {
    cfg!(windows)
}

/// agentsview のサーバーに接続できるか。
#[derive(Default)]
enum ServerCheck {
    #[default]
    Unknown,
    Checking(Receiver<bool>),
    Up,
    /// 止まっていた（確かめた時刻）
    Down(Instant),
}

#[derive(Default)]
pub(super) struct AgentsPanel {
    pub(super) visible: bool,
    view: Option<EmbeddedBrowser>,
    /// WebView を作れなかった理由（作り直さない）
    error: Option<String>,
    /// WebView を作るときに開く URL（状態の記録から戻したもの）
    pending_url: Option<String>,
    /// 最後に読み込んだ URL（WebView が無いときの記録用）
    last_url: Option<String>,
    /// WebView を開いたときのプロジェクトのルート（ルートが変わったら一覧を開き直す）
    loaded_for: Option<PathBuf>,
    server: ServerCheck,
    /// WebView を置く範囲（このフレームで描いたとき）
    rect: Option<Rect>,
    /// 次に表示したときにページへキー入力を渡す
    focus_page: bool,
    /// 一度でも表示した（状態の記録に行を書く）
    used: bool,
}

impl AgentsPanel {
    /// 状態の記録の行（一度も表示していなければ None）。
    pub(super) fn session_entry(&self) -> Option<SessionEntry> {
        if !self.used {
            return None;
        }
        let url = self
            .view
            .as_ref()
            .and_then(EmbeddedBrowser::url)
            .or_else(|| self.last_url.clone())
            .or_else(|| self.pending_url.clone())
            .filter(|u| u.starts_with("http"));
        Some(restore::tool_entry(
            EntryKind::AgentsView,
            self.visible,
            url.map(PathBuf::from),
        ))
    }

    /// 記録から戻す（WebView は表示するときに作る）。
    pub(super) fn restore(&mut self, url: Option<String>, visible: bool) {
        if !agents_view_supported() {
            return;
        }
        self.pending_url = url.filter(|u| !u.is_empty());
        self.visible = visible;
        self.used = true;
    }

    /// 次に表示したときにページへキー入力を渡すか（テスト用）。
    #[cfg(test)]
    pub(super) fn focus_requested(&self) -> bool {
        self.focus_page
    }

    /// 表示中・記録から戻した URL（テスト用）。
    #[cfg(all(test, windows))]
    pub(super) fn pending_url(&self) -> Option<&str> {
        self.pending_url.as_deref()
    }

    fn server_up(&self) -> bool {
        matches!(self.server, ServerCheck::Up)
    }
}

impl VzEditorApp {
    /// 開く URL: 設定の URL に、プロジェクトのルートのフォルダ名で絞り込む指定を付ける。
    fn agents_url(&self, root: &Path) -> String {
        with_project_filter(&self.agents_view_url, &file_name_or_path(root))
    }

    /// F4（プロジェクトタブ）: AI セッション表示の切替。表示してもキー入力はエディターに残す。
    pub(super) fn toggle_agents_panel(&mut self) {
        if !self.is_project_tab_active() || !agents_view_supported() {
            return;
        }
        let panel = &mut self.agents;
        panel.visible = !panel.visible;
        if !panel.visible {
            if let Some(view) = panel.view.as_mut() {
                view.set_visible(false);
            }
            self.status_message = "AI セッション表示: オフ".to_string();
            return;
        }
        panel.used = true;
        // 止まっていたら、すぐ確かめ直す
        if matches!(panel.server, ServerCheck::Down(_)) {
            panel.server = ServerCheck::Unknown;
        }
        self.status_message =
            "AI セッション表示: Alt+O でエディターと切替 / F4 で閉じる / 指示は Alt+C で送信"
                .to_string();
    }

    /// Alt+O: AI セッション表示があれば、エディター（分割なら上 → 下）→ AI セッション表示の順に移る。
    pub(super) fn switch_pane_or_agents(&mut self) {
        let agents = self.is_project_tab_active() && self.agents.visible;
        let top = self.cur_slot().split.as_ref().map(|s| s.active_top);
        if !agents || top == Some(true) {
            self.switch_split_pane();
            return;
        }
        self.agents.focus_page = true;
        self.status_message = "AI セッション表示へ（Alt+O でエディターへ戻る）".to_string();
    }

    /// AI セッション表示からエディターへ戻る（ページ上の Alt+O）。分割していれば上のペインへ。
    fn focus_editor_from_agents(&mut self) {
        if let Some(view) = self.agents.view.as_ref() {
            view.focus_parent();
        }
        self.agents.focus_page = false;
        if self
            .cur_slot()
            .split
            .as_ref()
            .is_some_and(|s| !s.active_top)
        {
            self.switch_split_pane();
        }
        self.status_message = "エディターへ戻りました".to_string();
    }

    /// 接続の確認を進める（止まっていれば一定時間ごとに確かめ直す）。
    fn poll_agents_server(&mut self, ctx: &egui::Context) {
        let panel = &mut self.agents;
        match &panel.server {
            ServerCheck::Unknown => {
                panel.server = match server_addr(&self.agents_view_url) {
                    Some(addr) => ServerCheck::Checking(spawn_server_check(addr, ctx)),
                    // http 以外（file: など）は確かめない
                    None => ServerCheck::Up,
                };
            }
            ServerCheck::Checking(rx) => match rx.try_recv() {
                Ok(true) => panel.server = ServerCheck::Up,
                Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    panel.server = ServerCheck::Down(Instant::now());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            },
            ServerCheck::Up => {}
            ServerCheck::Down(at) => {
                let next = *at + RECHECK_INTERVAL;
                let now = Instant::now();
                if now >= next {
                    panel.server = ServerCheck::Unknown;
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(next - now);
                }
            }
        }
    }

    /// プロジェクトタブの右のエディターの下に AI セッション表示の枠を描く（WebView は `sync_agents_panel`）。
    /// 左のツリーの後・エディターの前に呼ぶ（右側だけの幅になる）。
    pub(super) fn render_agents_panel(&mut self, ctx: &egui::Context) {
        self.agents.rect = None;
        if !(agents_view_supported() && self.is_project_tab_active() && self.agents.visible) {
            return;
        }
        self.poll_agents_server(ctx);
        let max_h = (ctx.available_rect().height() - MIN_EDITOR_H).max(MIN_PANEL_H);
        let message = if !vz_browser::is_supported() {
            Some("この OS では埋め込みブラウザを使えません。「外部ブラウザ」で開いてください。")
        } else if let Some(e) = self.agents.error.as_deref() {
            Some(e)
        } else {
            match self.agents.server {
                ServerCheck::Unknown | ServerCheck::Checking(_) => Some("agentsview に接続しています…"),
                ServerCheck::Down(_) => Some(
                    "agentsview に接続できません。agentsview を起動してください（起動すると自動で表示します）。",
                ),
                ServerCheck::Up => None,
            }
        }
        .map(str::to_owned);
        let down = matches!(self.agents.server, ServerCheck::Down(_));
        let mut nav: Option<i8> = None;
        let mut open_list = false;
        let mut open_external = false;
        let mut close = false;
        let mut retry = false;

        // 枠と余白を付けない（高さを保存した値と揃えるため）。上端の線は自分で描く
        let resp = egui::TopBottomPanel::bottom("agents_panel")
            .resizable(true)
            .show_separator_line(false)
            .default_height(self.agents_panel_height.clamp(MIN_PANEL_H, max_h))
            .height_range(MIN_PANEL_H..=max_h)
            .frame(egui::Frame::NONE.fill(bg(BG_NAVY)))
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                let top = ui.max_rect();
                egui::Frame::NONE
                    .fill(bg(BG_TAB_BAR))
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let font = FontId::monospace(13.0);
                            let btn = |ui: &mut egui::Ui, label: &str, tip: &str| {
                                ui.add(egui::Button::new(
                                    egui::RichText::new(label).font(font.clone()),
                                ))
                                .on_hover_text(tip)
                                .clicked()
                            };
                            ui.label(
                                egui::RichText::new("AI セッション")
                                    .font(font.clone())
                                    .color(TEXT_CYAN),
                            )
                            .on_hover_text(&self.agents_view_url);
                            if btn(ui, "一覧", "このプロジェクトのセッション一覧を開く")
                            {
                                open_list = true;
                            }
                            if btn(ui, "←", "戻る") {
                                nav = Some(-1);
                            }
                            if btn(ui, "→", "進む") {
                                nav = Some(1);
                            }
                            if btn(ui, "再読込", "再読み込み") {
                                nav = Some(0);
                            }
                            if down && btn(ui, "再試行", "agentsview への接続を確かめ直す")
                            {
                                retry = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if btn(ui, "×", "閉じる (F4)") {
                                        close = true;
                                    }
                                    if btn(ui, "外部ブラウザ", "既定のブラウザで開く")
                                    {
                                        open_external = true;
                                    }
                                    ui.label(
                                        egui::RichText::new("Alt+O 切替 / Alt+C 送信")
                                            .font(FontId::proportional(12.0))
                                            .color(TEXT_DIM_CYAN),
                                    );
                                },
                            );
                        });
                    });
                ui.painter()
                    .hline(top.x_range(), top.min.y, Stroke::new(1.0_f32, GUTTER_SEP));
                // WebView の場所を確保する（確保しないと、パネルの高さが上の帯の分まで縮む）
                let rest = ui.available_rect_before_wrap();
                ui.allocate_rect(rest, Sense::hover());
                if let Some(msg) = &message {
                    ui.painter().text(
                        rest.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        FontId::proportional(15.0),
                        TEXT_AMBER,
                    );
                }
                rest
            });
        self.agents.rect = Some(resp.inner);
        let h = resp.response.rect.height();
        if (h - self.agents_panel_height).abs() > 0.5 {
            self.agents_panel_height = h;
            self.save_settings_soon();
        }

        let root = self
            .cur_slot()
            .project
            .as_ref()
            .map(|t| t.root().to_path_buf());
        if retry {
            self.agents.server = ServerCheck::Unknown;
        }
        if close {
            self.toggle_agents_panel();
        }
        if let (true, Some(root), Some(view)) = (open_list, &root, self.agents.view.as_ref()) {
            view.load(&self.agents_url(root));
        }
        if let (Some(dir), Some(view)) = (nav, self.agents.view.as_ref()) {
            match dir {
                -1 => view.back(),
                1 => view.forward(),
                _ => view.reload(),
            }
        }
        if open_external {
            let url = self
                .agents
                .view
                .as_ref()
                .and_then(EmbeddedBrowser::url)
                .or_else(|| root.as_deref().map(|r| self.agents_url(r)));
            if let Some(url) = url {
                ctx.open_url(egui::OpenUrl::new_tab(&url));
                self.status_message = format!("外部ブラウザで開きました: {url}");
            }
        }
    }

    /// AI セッション表示の WebView の作成・位置・表示を画面に合わせ、ページからの知らせを処理する
    /// （毎フレーム、描画の後）。プロジェクトタブが無くなったら WebView も捨てる。
    pub(super) fn sync_agents_panel(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(root) = self
            .project_slot_idx()
            .and_then(|i| self.buffers[i].project.as_ref())
            .map(|t| t.root().to_path_buf())
        else {
            if self.agents.used {
                self.agents = AgentsPanel::default();
            }
            return;
        };
        let covered = self.webview_covered(ctx);
        let rect = self.agents.rect;
        let want = rect.is_some() && !covered && self.agents.server_up();
        let bounds = rect
            .map(|r| browser_view::to_bounds(r, ctx.pixels_per_point()))
            .unwrap_or_default();
        let list_url = self.agents_url(&root);
        let panel = &mut self.agents;

        if want && panel.view.is_none() && panel.error.is_none() && vz_browser::is_supported() {
            let data_dir = vz_config::settings::app_dir().map(|d| d.join("webview"));
            let url = panel.pending_url.take().unwrap_or_else(|| list_url.clone());
            let waker = ctx.clone();
            match EmbeddedBrowser::new(frame, bounds, Some(&url), data_dir, move || {
                waker.request_repaint()
            }) {
                Ok(view) => {
                    panel.view = Some(view);
                    panel.loaded_for = Some(root.clone());
                }
                Err(e) => {
                    self.status_message = format!("AI セッション表示の作成エラー: {e}");
                    panel.error = Some(e);
                }
            }
        }
        let Some(view) = panel.view.as_mut() else {
            return;
        };
        if want {
            view.set_bounds(bounds);
            // ルートを変えたら、そのプロジェクトの一覧を開き直す
            if panel.loaded_for.as_deref() != Some(root.as_path()) {
                view.load(&list_url);
                panel.loaded_for = Some(root);
            }
        }
        view.set_visible(want);
        if want && panel.focus_page {
            view.focus();
            panel.focus_page = false;
        }
        // ページの外（エディター・ツリーなど）をクリックしたら、キー入力を vz へ戻す
        if want {
            let clicked_outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| rect.is_some_and(|r| !r.contains(p)))
            });
            if clicked_outside {
                view.focus_parent();
            }
        }

        let mut shortcut: Option<char> = None;
        let mut new_windows: Vec<String> = Vec::new();
        for ev in view.poll_events() {
            match ev {
                BrowserEvent::Shortcut(c) => shortcut = Some(c),
                BrowserEvent::NewWindow(url) => new_windows.push(url),
                BrowserEvent::Loaded(url) => panel.last_url = Some(url),
                BrowserEvent::Loading(_) | BrowserEvent::TitleChanged(_) => {}
            }
        }
        // target="_blank" などは簡易ブラウザの新しいタブで開く（表示は切り替えない）
        if !new_windows.is_empty() {
            for url in new_windows {
                self.new_browser_tab(Some(url));
            }
            self.status_message = "リンクをブラウザのタブで開きました (Alt+B)".to_string();
        }
        match shortcut {
            Some('4') => self.toggle_agents_panel(),
            Some('O') => self.focus_editor_from_agents(),
            Some('B') => self.toggle_browser(),
            Some('K') => self.toggle_terminal(ctx),
            Some('E') => self.toggle_project_mode(),
            // タブ操作（Ctrl+T / Ctrl+W / Ctrl+Tab）は使わない
            _ => {}
        }
        if shortcut.is_some() {
            ctx.request_repaint();
        }
    }
}

/// `base` にプロジェクトの絞り込み（`project=名前`）を付ける。`base` に既に `project=` があれば付けない。
/// agentsview はフォルダ名の `-` を `_` に変えて登録するので、それに合わせる。
pub(super) fn with_project_filter(base: &str, project: &str) -> String {
    if project.is_empty() || base.contains("project=") {
        return base.to_string();
    }
    let (head, frag) = match base.find('#') {
        Some(i) => base.split_at(i),
        None => (base, ""),
    };
    let sep = if !head.contains('?') {
        "?"
    } else if head.ends_with('?') || head.ends_with('&') {
        ""
    } else {
        "&"
    };
    let project = encode_query(&project.replace('-', "_"));
    format!("{head}{sep}project={project}{frag}")
}

/// URL のクエリの値として使えるよう、英数字と `-_.~` 以外を `%XX` にする（UTF-8）。
fn encode_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 接続を確かめる `ホスト:ポート`。http / https 以外は None（確かめない）。
fn server_addr(url: &str) -> Option<String> {
    let (rest, port) = match url.strip_prefix("http://") {
        Some(r) => (r, 80),
        None => (url.strip_prefix("https://")?, 443),
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return None;
    }
    let has_port = if host.starts_with('[') {
        host.contains("]:")
    } else {
        host.contains(':')
    };
    Some(if has_port {
        host.to_string()
    } else {
        format!("{host}:{port}")
    })
}

/// 別スレッドで `addr` へ接続できるか確かめ、結果を送って再描画を求める。
fn spawn_server_check(addr: String, ctx: &egui::Context) -> Receiver<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    let waker = ctx.clone();
    std::thread::spawn(move || {
        let up = addr.to_socket_addrs().is_ok_and(|mut addrs| {
            addrs.any(|a| TcpStream::connect_timeout(&a, Duration::from_millis(800)).is_ok())
        });
        let _ = tx.send(up);
        waker.request_repaint();
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_with_project_filter() {
        let base = "http://127.0.0.1:8080/sessions";
        assert_eq!(
            with_project_filter(base, "vzeditor"),
            "http://127.0.0.1:8080/sessions?project=vzeditor"
        );
        assert_eq!(
            with_project_filter("http://h/s?a=1#x", "my app"),
            "http://h/s?a=1&project=my%20app#x"
        );
        assert_eq!(
            with_project_filter("http://h/s?", "a"),
            "http://h/s?project=a"
        );
        // 日本語のフォルダ名は UTF-8 で符号化する
        assert_eq!(
            with_project_filter(base, "日本"),
            "http://127.0.0.1:8080/sessions?project=%E6%97%A5%E6%9C%AC"
        );
        // agentsview の登録名に合わせて `-` は `_` にする
        assert_eq!(
            with_project_filter("http://h/s", "cv10-codex"),
            "http://h/s?project=cv10_codex"
        );
        // 既に絞り込みがあれば付けない（`-` もそのまま）
        assert_eq!(
            with_project_filter("http://h/s?project=x-1", "y"),
            "http://h/s?project=x-1"
        );
    }

    #[test]
    fn test_server_addr() {
        assert_eq!(
            server_addr("http://127.0.0.1:8080/sessions").as_deref(),
            Some("127.0.0.1:8080")
        );
        assert_eq!(
            server_addr("http://localhost/x").as_deref(),
            Some("localhost:80")
        );
        assert_eq!(
            server_addr("https://example.com?q").as_deref(),
            Some("example.com:443")
        );
        assert_eq!(
            server_addr("http://[::1]:9000/").as_deref(),
            Some("[::1]:9000")
        );
        assert_eq!(server_addr("http://[::1]/").as_deref(), Some("[::1]:80"));
        assert_eq!(server_addr("file:///C:/a.html"), None);
        assert_eq!(server_addr("http:///x"), None);
    }
}
