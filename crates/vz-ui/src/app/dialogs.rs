//! ヘルプ、About、ファイラーの確認画面、パス入力欄。

use super::filer_view::filer_dir_label;
use super::*;

fn property_size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes}バイト");
    }
    let mut size = bytes as f64 / 1000.0;
    let mut unit = 'K';
    for next in ['M', 'G', 'T', 'P', 'E'] {
        // 小数第1位で丸めて1000になる場合は次の単位で表示する。
        if size < 999.95 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    format!("{bytes}バイト ({size:.1}{unit})")
}

/// 起動時に復元するか尋ねる文。`crashed` は記録 `count` 件のうち、異常終了前の自動バックアップの数。
fn saved_restore_text(count: usize, crashed: usize) -> String {
    match (count, crashed) {
        (0 | 1, 0) => "Alt+Shift+F4 で記録した状態が残っています。復元しますか？".into(),
        (0 | 1, _) => "VZ が正常に終了しなかったため、未保存の編集の\n自動バックアップが残っています。復元しますか？".into(),
        (_, 0) => format!(
            "Alt+Shift+F4 で記録した状態が {count} 件残っています。\n古いものから 1 件を復元しますか？"
        ),
        _ => format!(
            "復元できる状態が {count} 件残っています（うち {crashed} 件は\n異常終了前の自動バックアップ）。1 件を復元しますか？"
        ),
    }
}

/// 文字コードの選択肢。クリックか ↑↓ で選ぶ。
fn encoding_choices(ui: &mut egui::Ui, selected: &mut TextEncoding) {
    for enc in TextEncoding::ALL {
        ui.radio_value(
            selected,
            enc,
            egui::RichText::new(enc.label()).font(FontId::monospace(14.0)),
        );
    }
    let pos = TextEncoding::ALL
        .iter()
        .position(|e| e == selected)
        .unwrap_or(0);
    let n = TextEncoding::ALL.len();
    if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
        *selected = TextEncoding::ALL[(pos + 1) % n];
    }
    if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
        *selected = TextEncoding::ALL[(pos + n - 1) % n];
    }
}

impl VzEditorApp {
    pub(super) fn render_help_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }
        // 閉じるのは F1 / ESC のみ（handle_events）。中はホイール・スクロールバー・PageUp / PageDown / Home / End で縦スクロール
        let scroll_key = self.help_scroll_key.take();
        let title = match self.mode {
            AppMode::Editor => "VZ Editor - エディタ キーバインド (F1 / ESC で閉じる)",
            AppMode::Filer => "VZ Filer - 2画面ファイラー操作 (F1 / ESC で閉じる)",
            AppMode::Terminal => "VZ Terminal - ターミナル操作 (F1 / ESC で閉じる)",
            AppMode::Browser => "VZ Browser - 簡易ブラウザ操作 (F1 / ESC で閉じる)",
        };
        let max_h = (ctx.screen_rect().height() - 120.0).max(80.0);
        modal_window(ctx, title, TEXT_CYAN).show(ctx, |ui| {
                let rows: &[(&str, &str)] = match self.mode {
                    AppMode::Editor => &[
                        ("Ctrl+N・F2 / Ctrl+O", "新規作成 / 開く"),
                        ("Ctrl+S / Ctrl+Shift+S", "上書き保存 / 名前を付けて保存"),
                        ("F5 / Alt+Enter", "ファイルを再読み込み / プロパティ"),
                        ("Ctrl+W / Shift+F4", "ファイルを閉じる (プロジェクトタブはファイルだけ閉じ、無題なら閉じる)"),
                        ("Ins", "挿入 / 上書きの切替 (上書き時はカーソルが下半分)"),
                        ("Enter", "改行 (自動インデント時は行頭の空白を引き継ぐ。編集メニューで切替)"),
                        ("Backspace / Delete", "カーソルの左 / 右の文字を削除（選択中は選択範囲を削除）"),
                        ("Ctrl+Z / Ctrl+Y", "元に戻す / やり直し"),
                        ("Ctrl+X / Ctrl+C / Ctrl+V", "切り取り / コピー / 貼り付け (F7 / F8 / F9)"),
                        ("Shift+Del / Ctrl+Ins・Shift+F8 / Shift+Ins", "切り取り / コピー / 貼り付け"),
                        ("Shift+移動キー / F6", "範囲選択 / 範囲選択開始"),
                        ("Ctrl+A", "すべて選択 (ダブル / トリプルクリックで単語 / 行を選択)"),
                        ("Tab / Shift+Tab（選択中）", "タブを入力（選択中はインデント） / 逆インデント"),
                        ("Space / Shift+Space（複数行の選択中）", "選択行の先頭に空白 1 つを足す / 除く"),
                        ("Alt+A / Alt+D", "選択行を昇順 / 降順に並べ替え (編集メニュー)"),
                        ("Alt+L / Alt+Shift+R", "行頭 / 行末の空白を削除 (選択行。無ければ現在行)"),
                        ("Alt+Shift+↑ / ↓", "行を上 / 下へ移動 (選択行。無ければ現在行)"),
                        ("Alt+M", "連続する重複行を 1 行にまとめる (選択行)"),
                        ("Ctrl+Alt+F5", "TAB を空白 4 つに変換 (選択行。無ければ現在行)"),
                        ("Alt+; / Alt+:", "日付 / 時刻を挿入"),
                        ("矢印 / Home・End / PageUp・PageDown", "カーソル移動 / 行頭・行末 / 1 ページ移動"),
                        ("Ctrl+← → / Ctrl+Home End", "単語移動 / ファイル先頭・末尾"),
                        ("Ctrl+↑・↓ / Ctrl+PageUp・PageDown", "画面を上下にスクロール / 半ページ移動"),
                        ("Ctrl+H", "カーソル行を画面の中央へ"),
                        ("Ctrl+E / Ctrl+Shift+E", "行切り取り / 行削除"),
                        ("Ctrl+K / Ctrl+U / Ctrl+D", "行末まで / 行頭まで / 単語を切り取り (Shift で削除)"),
                        ("Ctrl+BkSp / Ctrl+Del", "カーソルから単語の左端 / 右端まで削除"),
                        ("Ctrl+I / Shift+F10", "行の複製"),
                        ("Ctrl+\\ / Ctrl+^", "フルパス / フルパス:行:桁 をコピー (US 配列の位置コピーは Ctrl+')"),
                        ("F11", "特殊行コピー（最後の「.」の手前まで。「.」がなければ行全体）"),
                        ("F12", "「ファイル」メニューへ (← → で他のメニュー、F12 / Esc で閉じる)"),
                        ("Ctrl+Shift+F1", "About を開く"),
                        ("Ctrl+F・R・G・J / Alt+F・R・G・J", "検索 / 置換 / Grep / 行ジャンプ"),
                        ("Ctrl+[ / Ctrl+]", "カーソル位置の括弧の対へ移動"),
                        ("F3 / Shift+F3", "次を検索 / 前を検索 (Alt+N / Alt+Shift+N も可)"),
                        ("Alt+F3", "クリップボードの文字列を既定の条件で下→上に検索 (見つからなければダイアログを表示)"),
                        ("Shift+F5", "検索ハイライトのオン / オフ"),
                        ("↑ / ↓（検索・置換・Grep の入力欄）", "空欄から履歴を表示 / 空欄まで戻る"),
                        ("Shift+Ctrl+M / Shift+Ctrl+L / Ctrl+L", "マクロ（Rhai）の記録開始・終了 / 実行 / 一覧 (新規作成・複数回実行・F2 編集・Delete 削除。実行中は ESC で停止)"),
                        ("Ctrl+Tab / Ctrl+Shift+Tab", "バッファ切替"),
                        ("Ctrl+Shift+V / Alt+P", "Markdown 編集 / ビュー切替"),
                        ("Alt+E", "プロジェクトモード (左パネルでファイル検索・お気に入りプロジェクト) / 前のタブへ戻る"),
                        ("Shift+クリック（プロジェクトのツリー）", "md・txt 以外のファイルを OS の関連付けで実行"),
                        ("Ctrl+クリック（プロジェクトのツリー）", "ファイル・フォルダのフルパスをコピー"),
                        ("Enter / Delete（お気に入りプロジェクト一覧）", "選択したルートを開く / お気に入りから削除"),
                        ("Ctrl+P", "印刷（A4 縦 / 横。確認ダイアログでプリンター・ページを選ぶ）"),
                        ("Ctrl++ / Ctrl+- / Ctrl+0", "フォントサイズ (Ctrl+ホイールも可)"),
                        ("Esc", "選択解除 / 2画面ファイラーへ切替"),
                        ("Alt+T / Alt+↑↓0", "最前面固定 / 背景の濃さ"),
                        ("Alt+W", "長い行の折り返し表示の切替"),
                        ("Alt+Shift+H", "シンタックスハイライトの切替 (編集メニュー)"),
                        ("Alt+Shift+L", "行番号の表示 / 非表示 (編集メニュー。プロジェクトタブは非表示で始まり、タブごとに切替)"),
                        ("F4 / Alt+S / Alt+O", "上下に分割・分割解除 / もう一方のペインへ (境界のドラッグで高さ変更)"),
                        ("F4（プロジェクトタブ・Windows）", "AI セッション表示 (agentsview) の切替。Alt+O でエディターと行き来、分割は Alt+S"),
                        ("Alt+Shift+「+」「-」「0」", "文字の濃さ"),
                        ("Alt+Shift+F4", "状態を記録して終了 (Shift を押して起動で復元)"),
                        ("Alt+C → C / Alt+C → X", "Claude Code / Codex へ送信 (選択範囲、無ければバッファ全体)"),
                        ("Alt+C → V / Alt+C → B", "Claude Code / Codex へ貼り付けのみ (送信キーは押さない)"),
                        ("Alt+C → Shift+C / X / V / B", "上の各操作をファイルの場所 (絶対パス:行) 付きで"),
                        ("Alt+C → N / Alt+C → M", "Claude Code / Codex で新規セッション (Ctrl+N)"),
                        ("Alt+C → P", "GitHub Desktop のカレントリポジトリを Push"),
                        ("Alt+Shift+G", "開いているファイルのリポジトリを TortoiseGit で開く (Windows)"),
                        ("Alt+K / Alt+B", "ターミナル / ブラウザ (編集中の HTML を表示) の切替"),
                        ("ファイル→文字コードを指定して保存", "UTF-8 / UTF-8 BOM / Shift_JIS で保存"),
                        ("タブを Shift+クリック", "ファイルをお気に入りにする / 外す (履歴の先頭に固定)"),
                        ("128MB 以上のファイル", "巨大ファイルモード (Markdown ビュー・行マークなし)"),
                        ("Esc (巨大ファイルの検索・置換中)", "検索・すべて置換を中止"),
                        ("ファイルをドロップ", "複数ファイルをまとめてバッファで開く"),
                    ],
                    AppMode::Filer => &[
                        ("Ctrl+E / X (↑ / ↓)", "ファイルカーソル移動"),
                        ("PageUp・PageDown / Ctrl+R", "1 ページ移動 / 1 ページ上へ"),
                        ("Home / End", "一覧の先頭 / 末尾へ移動"),
                        ("Shift+Del", "Ctrl+X と同じく下へ移動"),
                        ("Tab / Ctrl+S / D (← / →)", "左右ペイン（アクティブ窓）切替"),
                        ("Enter / Ctrl+M / ダブルクリック", "フォルダ移動・ファイルを開く (マーク時はまとめて開く)"),
                        ("フォルダ名を Shift+クリック", "フォルダをお気に入りにする / 外す (履歴の先頭に固定)"),
                        ("Shift+Enter", "OS の関連付けで実行してファイルを起動履歴に記録（フォルダは OS で開く）"),
                        ("BackSpace / Ctrl+H", "親ディレクトリへ移動"),
                        ("Space", "ファイルマーク（複数選択・反転表示）"),
                        ("Ctrl++ / Ctrl+- / Ctrl+0", "フォントサイズ拡大 / 縮小 / リセット"),
                        ("F2 / F3 / F7", "リネーム / 新規ファイル作成 / フォルダ作成"),
                        ("F4 / F5 / F6", "反対側窓へコピー / 移動 / 削除"),
                        ("F8", "ソート順切替（名前/更新/サイズ/拡張子）"),
                        ("ESC / F9", "エディタ画面へ戻る"),
                        ("F10", "アプリケーション終了"),
                        ("F11", "フォルダ移動（移動先のフォルダを入力。相対パス可）"),
                        ("F12", "「ファイル」メニューへ (← → で他のメニュー、F12 / Esc で閉じる)"),
                        ("Alt+T / Alt+↑・↓・0", "最前面固定 / 背景の濃さ変更・透過解除"),
                        ("Alt+Shift+「+」「-」「0」", "文字の濃さ変更 / 透過解除"),
                        ("Alt+Shift+F4", "状態を記録して終了 (Shift を押して起動で復元)"),
                        ("Alt+K / Alt+B", "ターミナル / ブラウザの切替"),
                    ],
                    AppMode::Terminal => &[
                        ("Ctrl+Tab / Alt+K", "元の画面 (エディター / ファイラー) へ戻る"),
                        ("Alt+B", "ブラウザへ切替"),
                        ("Tab・Space・Esc・F1～F12・その他のキー", "シェルへ送る (Ctrl+C は中断)。ヘルプはメニューから開く"),
                        ("Ctrl+V / Shift+Ins", "貼り付け"),
                        ("マウスでドラッグ", "離した時点で選択範囲をコピー"),
                        ("Ctrl+Shift+C", "選択範囲（無ければ画面）の文字をコピー"),
                        ("Shift+Ctrl+M / Shift+Ctrl+L", "マクロの記録開始・終了 / 実行 (読み込みはマクロメニュー。Ctrl+L はシェルへ)"),
                        ("ホイール", "履歴 (スクロールバック) を表示。キー入力で最新へ"),
                        ("exit", "シェルを終了するとターミナルを閉じる (Alt+K で新しく起動)"),
                        ("Alt+T / Alt+↑↓0 / Alt+C", "透過・最前面・送信は共通 (シェルへは送らない。Alt+W / S / O はシェルへ送る)"),
                        ("Alt+Shift+「+」「-」「0」 / Alt+Shift+F4", "文字の濃さ / 状態を記録して終了"),
                    ],
                    AppMode::Browser => &[
                        ("Alt+B", "元の画面へ戻る (エディターで HTML 編集中なら Alt+B で表示・再読込、無ければ新しいタブ)"),
                        ("Alt+K", "ターミナルへ切替"),
                        ("Ctrl+T / Ctrl+W", "新しいタブ / このタブを閉じる (最後のタブで元の画面へ)"),
                        ("Ctrl+Tab / Ctrl+Shift+Tab", "次 / 前のタブ (バッファ帯のタブのクリックでも切替)"),
                        ("URL 欄 + Enter", "URL・ファイルのパス・localhost:ポートを開く"),
                        ("F5 / Alt+← / Alt+→", "再読み込み / 戻る / 進む"),
                        ("Alt+T / Alt+↑・↓・0", "最前面固定 / 背景の濃さ変更・透過解除"),
                        ("Alt+Shift+「+」「-」「0」 / Alt+Shift+F4", "文字の濃さ / 状態を記録して終了"),
                        ("外部ブラウザ", "表示中のページを既定のブラウザで開く"),
                    ],
                };
                let menu_rows = [
                    ("PageUp・PageDown / Home・End（このヘルプ）", "1 ページ分スクロール / 先頭・末尾へ"),
                    ("↑・↓ / ←・→ / Enter / Esc", "メニュー移動 / メニュー切替・サブメニュー開閉 / 確定 / 閉じる"),
                    ("ファイル・フォルダー・起動の履歴", "Enter・0～9・A～Z で開く／実行して先頭へ移動。Delete で選択中の履歴を削除"),
                ];
                let editor_rows = [
                    ("Markdown ビューの ↑・↓ / PageUp・PageDown / Space", "上下にスクロール / 1 ページ分スクロール / 1 ページ下へ"),
                    ("Markdown ビューの Home / End", "先頭 / 末尾へスクロール"),
                    ("Markdown ビューの ドラッグ / Ctrl+A / Ctrl+C", "表示した文字を選択 / すべて選択 / 選択範囲をコピー (選択なしは全文の Markdown)"),
                    ("Markdown ビューの Ctrl+F / F3 / Shift+F3", "ビューのまま検索 / 次を検索 / 前を検索"),
                    ("検索・置換ダイアログの Enter / Shift+Enter", "次 / 前を検索（F3 / Shift+F3 も可）"),
                    ("Grep・行ジャンプの Enter", "Grep を開始 / 指定行へ移動"),
                    ("印刷設定の ←・→ / ↑・↓", "用紙の向きを切替 / 文字サイズを変更"),
                    ("印刷設定の Space / H / A / PageUp・PageDown", "ページ番号の表示を切替 / ヘッダー（ファイル名・日時）の切替 / 全ページ・指定範囲の切替 / プリンターの切替"),
                    ("印刷設定の Enter・Y / Esc・N", "印刷 / キャンセル"),
                ];
                let editor_rows = if self.mode == AppMode::Editor {
                    editor_rows.as_slice()
                } else {
                    &[]
                };
                let all_rows = || rows.iter().chain(editor_rows).chain(&menu_rows);
                let font = FontId::monospace(13.5);
                let (key_max, desc_max) = ui.fonts(|f| {
                    let width = |text: &str| {
                        f.layout_no_wrap(text.to_owned(), font.clone(), TEXT_WHITE).size().x
                    };
                    all_rows().fold((0.0f32, 0.0f32), |(k, d), &(key, desc)| {
                        (k.max(width(key)), d.max(width(desc)))
                    })
                });
                // 画面に収まる幅で、ショートカットは切らずに説明を折り返す。
                let (key_w, desc_w) =
                    help_column_widths(ctx.screen_rect().width(), key_max, desc_max);
                let mut output = egui::ScrollArea::vertical()
                    .id_salt("vz_help_scroll")
                    .max_height(max_h)
                    .show(ui, |ui| {
                        for &(k, desc) in all_rows() {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = HELP_COLUMN_GAP;
                                let column = |ui: &mut egui::Ui, width: f32, text: egui::RichText| {
                                    ui.allocate_ui(Vec2::new(width, 0.0), |ui| {
                                        ui.set_width(width);
                                        ui.add(egui::Label::new(text).wrap());
                                    });
                                };
                                column(
                                    ui,
                                    key_w,
                                    egui::RichText::new(k)
                                        .font(font.clone())
                                        .strong()
                                        .color(TEXT_CYAN),
                                );
                                column(
                                    ui,
                                    desc_w,
                                    egui::RichText::new(desc).font(font.clone()).color(TEXT_WHITE),
                                );
                            });
                            ui.add_space(6.0);
                        }
                    });
                if let Some(key) = scroll_key {
                    output.state.offset.y = help_scroll_offset(
                        key,
                        output.state.offset.y,
                        output.inner_rect.height(),
                        output.content_size.y,
                    );
                    output.state.store(ctx, output.id);
                    ctx.request_repaint();
                }
            });
    }

    pub(super) fn render_about_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            self.about_click_armed = false;
            return;
        }
        ctx.output_mut(|o| o.ime = None);

        let mut open = self.show_about;
        // どこをクリックしても閉じる（リンクのクリックは除く）
        let mut close_clicked = self.about_click_armed && ctx.input(|i| i.pointer.any_click());
        self.about_click_armed = true;
        let mut link_clicked = false;

        egui::Window::new("Rust VZ Editor について (バージョン情報)")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(dialog_frame(&ctx.style(), TEXT_CYAN).inner_margin(egui::Margin::same(16)))
            .show(ctx, |ui| {
                dialog_style(ui.style_mut());
                ui.set_min_width(456.0);

                // Logo & version header
                ui.horizontal(|ui| {
                    egui::Frame::NONE
                        .fill(STATUS_BADGE_BG)
                        .corner_radius(CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("VZ")
                                    .font(FontId::monospace(22.0))
                                    .strong()
                                    .color(STATUS_BADGE_FG),
                            );
                        });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Rust VZ Editor")
                                .font(FontId::monospace(20.0))
                                .strong()
                                .color(TEXT_CYAN),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "Version {APP_VERSION}  Build At {}",
                                build_at()
                            ))
                            .font(FontId::monospace(13.5))
                            .strong()
                            .color(TEXT_AMBER),
                        );
                    });
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                ui.label(
                    egui::RichText::new(
                        "Rust + egui 製の高速ネイティブ GUI VZ 風エディター sakuraキー版",
                    )
                    .font(FontId::monospace(13.0))
                    .color(TEXT_WHITE),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "背面透過・最前面固定・ESC 2画面ファイラー・Markdown ビュー対応",
                    )
                    .font(FontId::monospace(12.0))
                    .color(TEXT_DIM_CYAN),
                );

                ui.add_space(10.0);
                // 2つの表の1列目の幅をそろえる（License / Copyright と Repository）
                const LABEL_WIDTH: f32 = 90.0;
                egui::Grid::new("about_meta_grid")
                    .num_columns(2)
                    .min_col_width(LABEL_WIDTH)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(about_text("License:", TEXT_DIM_CYAN));
                        ui.label(about_text("MIT License", TEXT_WHITE));
                        ui.end_row();

                        ui.label(about_text("Copyright:", TEXT_DIM_CYAN));
                        ui.label(about_text(
                            "(c) 2026 Touryu Tamane , (c) 2026 Sekiya Sato",
                            TEXT_WHITE,
                        ));
                        ui.end_row();
                    });

                ui.add_space(10.0);
                egui::Grid::new("about_link_grid")
                    .num_columns(2)
                    .min_col_width(LABEL_WIDTH)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(about_text("Repository:", TEXT_DIM_CYAN));
                        link_clicked |= ui
                            .hyperlink_to(
                                egui::RichText::new(FORK_REPO_URL)
                                    .font(FontId::monospace(12.5))
                                    .color(TEXT_CYAN),
                                FORK_REPO_URL,
                            )
                            .clicked();
                        ui.end_row();
                    });

                ui.add_space(14.0);
                // 行の高さをボタン1つ分にする（with_layout は残りの高さを全部使い、ダイアログが縦に伸びる）
                let row = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if ui.button("閉じる (ESC / Enter / クリック)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter))
                        {
                            close_clicked = true;
                        }
                    },
                );
            });

        self.show_about = open && (link_clicked || !close_clicked);
    }

    pub(super) fn open_file_properties(&mut self) {
        let buf = self.cur_buf();
        let Some(file) = buf.file_path.as_deref() else {
            self.status_message = "ファイル名がないためプロパティを表示できません".into();
            return;
        };
        let path = match std::path::absolute(file) {
            Ok(path) => path,
            Err(err) => {
                self.status_message = format!("フルパスを取得できません: {err}");
                return;
            }
        };
        let disk = match path.metadata() {
            Ok(meta) if meta.is_file() => {
                let time = |value: std::io::Result<std::time::SystemTime>| match value {
                    Ok(t) => chrono::DateTime::<chrono::Local>::from(t)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string(),
                    Err(_) => "取得不可".to_owned(),
                };
                format!(
                    "サイズ　　{}\n作成日時　{}\n修正日時　{}",
                    property_size(meta.len()),
                    time(meta.created()),
                    time(meta.modified())
                )
            }
            Ok(_) => "通常のファイルではありません".to_owned(),
            Err(err) => format!("ファイル情報を取得できません: {err}"),
        };
        let lines = if buf.huge().is_some_and(|doc| doc.is_indexing()) {
            "集計中".to_owned()
        } else {
            format!("{}行", buf.line_count())
        };
        let details = format!(
            "{disk}\n文字コード　{}\n改行コード　{}\n行数　　　　{lines}",
            buf.encoding,
            line_ending_label(buf.line_ending)
        );
        #[cfg(windows)]
        let path = vz_platform::shell::plain_path(&path);
        self.filer_modal = Some(FilerModal::FileProperties { path, details });
    }

    pub(super) fn render_filer_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.filer_modal.take() else {
            return;
        };
        modal_backdrop(ctx);

        let mut keep_modal = true;

        match &mut modal {
            FilerModal::FileProperties { path, details } => {
                modal_window(ctx, "プロパティ", TEXT_DIM_CYAN).show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 48.0).clamp(160.0, 480.0));
                    egui::ScrollArea::vertical()
                        .max_height(160.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(format!(
                                    "ファイル名　{}",
                                    file_name_or_path(path)
                                ))
                                .wrap(),
                            );
                            ui.add(
                                egui::Label::new(format!("フルパス　{}", path.display())).wrap(),
                            );
                        });
                    ui.separator();
                    ui.label(details.as_str());
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("フルパスをコピー").clicked() {
                            self.copy_to_clipboard(path.display().to_string());
                        }
                        if ui.button("ファイル名をコピー").clicked() {
                            self.copy_to_clipboard(file_name_or_path(path));
                        }
                        if ui.button("閉じる (Esc)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            keep_modal = false;
                        }
                    });
                });
            }
            FilerModal::Rename {
                src,
                input,
                just_opened,
            } => {
                let (do_submit, do_cancel) = name_input_dialog(
                    ctx,
                    "リネーム (F2)",
                    format!("対象: {}", src.display()),
                    None,
                    input,
                    just_opened,
                    "変更 (Enter)",
                );

                if do_submit {
                    keep_modal = false;
                    let open = self.buffers_under(src);
                    match rename_entry(src, input) {
                        Ok(new_path) => {
                            self.relocate_buffers(open, src, &new_path, true);
                            self.filer.refresh_both();
                            if let Some(name) = new_path.file_name() {
                                let name = name.to_string_lossy();
                                self.filer.active_pane_mut().select_name(&name);
                            }
                            self.status_message =
                                format!("リネームしました: {}", new_path.display());
                        }
                        Err(e) => {
                            self.status_message = format!("リネームエラー: {e}");
                        }
                    }
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "リネームをキャンセルしました".to_string();
                }
            }

            FilerModal::NewFile {
                dir,
                input,
                just_opened,
                project,
            } => {
                let (do_submit, do_cancel) = name_input_dialog(
                    ctx,
                    "新規ファイル作成 (F3)",
                    format!("作成先: {}", dir.display()),
                    Some("新しいファイル名を入力 (例: memo.txt)"),
                    input,
                    just_opened,
                    "作成して開く (Enter)",
                );

                if do_submit {
                    keep_modal = false;
                    match create_file(dir, input) {
                        Ok(created_path) => {
                            self.filer.refresh_both();
                            if *project {
                                self.project_after_create(&created_path);
                                self.project_open_file(created_path);
                            } else {
                                self.open_file_in_buffer(created_path);
                            }
                        }
                        Err(e) => {
                            self.status_message = format!("新規作成エラー: {e}");
                        }
                    }
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "新規作成をキャンセルしました".to_string();
                }
            }

            FilerModal::NewDir {
                dir,
                input,
                just_opened,
                project,
            } => {
                let (do_submit, do_cancel) = name_input_dialog(
                    ctx,
                    "新規フォルダ作成 (F7)",
                    format!("作成先: {}", dir.display()),
                    Some("新しいフォルダ名を入力"),
                    input,
                    just_opened,
                    "作成 (Enter)",
                );

                if do_submit {
                    keep_modal = false;
                    match create_dir(dir, input) {
                        Ok(created_dir) => {
                            self.filer.refresh_both();
                            if *project {
                                self.project_after_create(&created_dir);
                            }
                            self.status_message =
                                format!("フォルダを作成しました: {}", created_dir.display());
                        }
                        Err(e) => {
                            self.status_message = format!("フォルダ作成エラー: {e}");
                        }
                    }
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "フォルダ作成をキャンセルしました".to_string();
                }
            }

            FilerModal::ChangeDir { input, just_opened } => {
                let base = self.filer.active_pane().current_dir.clone();
                let (do_submit, do_cancel) = name_input_dialog(
                    ctx,
                    "フォルダ移動 (F11)",
                    format!("現在: {}", filer_dir_label(&base)),
                    Some("移動先のフォルダを入力 (相対パスは現在のフォルダから)"),
                    input,
                    just_opened,
                    "移動 (Enter)",
                );

                if do_submit {
                    keep_modal = false;
                    self.filer_change_dir(input);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "フォルダ移動をキャンセルしました".to_string();
                }
            }

            FilerModal::SaveMacro { input, just_opened } => {
                let (do_submit, do_cancel) = name_input_dialog(
                    ctx,
                    "マクロの記録終了",
                    "名前を付けて保存します（保存しなくても Shift+Ctrl+L で実行できます）"
                        .to_string(),
                    Some("マクロの名前（同じ名前は上書き）"),
                    input,
                    just_opened,
                    "保存 (Enter)",
                );
                if do_submit {
                    keep_modal = !self.save_recorded_macro(input);
                } else if do_cancel {
                    keep_modal = false;
                    self.discard_recorded_macro();
                }
            }

            FilerModal::LoadMacro { selected } => {
                keep_modal = self.render_macro_list_modal(ctx, selected);
            }

            FilerModal::EditMacro(editor) => {
                keep_modal = self.render_macro_edit_modal(ctx, editor);
            }

            FilerModal::RepeatMacro {
                selected,
                input,
                just_opened,
                invalid,
            } => {
                let limit = macros::MAX_MACRO_REPEATS;
                let caption = if *invalid {
                    format!("1〜{limit} の整数を入力してください")
                } else {
                    let name = &self.key_macro.list.macros[*selected].name;
                    format!("「{name}」を実行する回数 (1〜{limit})")
                };
                let (submit, cancel) = name_input_dialog(
                    ctx,
                    "マクロの複数回実行",
                    caption,
                    None,
                    input,
                    just_opened,
                    "実行 (Enter)",
                );
                if cancel {
                    self.filer_modal = Some(FilerModal::LoadMacro {
                        selected: *selected,
                    });
                    keep_modal = false;
                } else if submit {
                    match input.trim().parse::<usize>() {
                        Ok(count) if (1..=limit).contains(&count) => {
                            self.load_and_run_macro(*selected, count);
                            keep_modal = false;
                        }
                        _ => {
                            *invalid = true;
                            *just_opened = true;
                        }
                    }
                }
            }

            FilerModal::ConfirmCopyOrMove {
                is_move,
                targets,
                dst_dir,
                conflicts,
            } => {
                let op_name = if *is_move { "移動" } else { "コピー" };
                let mut do_exec = false;
                let mut do_cancel = false;

                modal_window(ctx, format!("ファイル{op_name}確認"), TEXT_CYAN).show(ctx, |ui| {
                    ui.set_min_width(440.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "{}件の項目を反対側ペインへ{op_name}しますか？",
                            targets.len()
                        ))
                        .font(FontId::monospace(14.0))
                        .color(TEXT_WHITE),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("宛先: {}", dst_dir.display()))
                            .font(FontId::monospace(13.0))
                            .color(TEXT_CYAN),
                    );
                    ui.add_space(4.0);
                    for entry in targets.iter().take(6) {
                        ui.label(
                            egui::RichText::new(format!("  - {}", entry.name))
                                .font(FontId::monospace(12.5))
                                .color(TEXT_AMBER),
                        );
                    }
                    more_items_label(ui, targets.len());
                    let names: Vec<&String> = conflicts.iter().flatten().collect();
                    if !names.is_empty() {
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "宛先に同名の項目が {}件 あります。上書きすると元に戻せません。",
                                names.len()
                            ))
                            .font(FontId::monospace(14.0))
                            .color(TEXT_AMBER),
                        );
                        for name in names.iter().take(6) {
                            ui.label(
                                egui::RichText::new(format!("  ! {name}"))
                                    .font(FontId::monospace(12.5))
                                    .color(TEXT_WHITE),
                            );
                        }
                        more_items_label(ui, names.len());
                    }
                    ui.add_space(10.0);
                    let yes = if names.is_empty() {
                        "実行 (Enter / Y)"
                    } else {
                        "上書きして実行 (Enter / Y)"
                    };
                    (do_exec, do_cancel) = yes_no_row(ui, yes);
                });

                if do_exec {
                    keep_modal = false;
                    let op = FilerOp::Transfer {
                        is_move: *is_move,
                        dst_dir: dst_dir.clone(),
                        // 確認画面に出した項目だけを上書きする（その後にできた同名はエラーにする）
                        overwrite: conflicts.iter().map(|names| !names.is_empty()).collect(),
                    };
                    self.start_filer_op(op, targets);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = format!("{op_name}をキャンセルしました");
                }
            }

            FilerModal::RunningOp(run) => {
                keep_modal = self.render_running_op(ctx, run);
            }

            FilerModal::OpErrors { title, errors } => {
                keep_modal = filer_op::render_op_errors(ctx, title, errors);
            }

            FilerModal::ConfirmDelete { targets } => {
                let mut do_exec = false;
                let mut do_cancel = false;

                modal_window(ctx, "削除確認 (F6)", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "以下の {}件 を完全に削除します。よろしいですか？",
                            targets.len()
                        ))
                        .font(FontId::monospace(14.0))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(4.0);
                    for entry in targets.iter().take(6) {
                        let kind = if entry.is_dir { "[DIR] " } else { "" };
                        ui.label(
                            egui::RichText::new(format!("  - {kind}{}", entry.name))
                                .font(FontId::monospace(13.0))
                                .color(TEXT_WHITE),
                        );
                    }
                    more_items_label(ui, targets.len());
                    ui.add_space(10.0);
                    (do_exec, do_cancel) = yes_no_row(ui, "削除実行 (Enter / Y)");
                });

                if do_exec {
                    keep_modal = false;
                    self.start_filer_op(FilerOp::Delete, targets);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "削除をキャンセルしました".to_string();
                }
            }

            FilerModal::ConfirmCloseBuffer { buf_idx, name } => {
                let mut do_save_close = false;
                let mut do_close = false;
                let mut do_cancel = false;
                let target_idx = *buf_idx;
                modal_window(ctx, "ファイルを閉じる確認", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "「{name}」には未保存の変更があります。保存して閉じますか？"
                        ))
                        .font(FontId::monospace(13.5))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(primary_button("保存して閉じる (Enter / Y)"))
                            .clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
                        {
                            do_save_close = true;
                        }
                        if ui.button("そのまま閉じる (N)").clicked()
                            || ui.input(|i| i.key_pressed(Key::N))
                        {
                            do_close = true;
                        }
                        if ui.button("キャンセル (ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            do_cancel = true;
                        }
                    });
                });

                if do_save_close {
                    keep_modal = false;
                    self.save_and_close_buffer(target_idx);
                } else if do_close {
                    keep_modal = false;
                    self.close_file_in_buffer(target_idx);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "ファイルを閉じるのをキャンセルしました".to_string();
                }
            }

            FilerModal::FindProjectFile(search) => {
                keep_modal = self.render_project_file_search(ctx, search);
            }

            FilerModal::FavoriteProjects {
                selected,
                open_failed,
            } => {
                keep_modal = self.render_favorite_projects(ctx, selected, open_failed);
            }

            FilerModal::ConfirmProjectReplace { path, name } => {
                let mut do_save_open = false;
                let mut do_open = false;
                let mut do_cancel = false;
                modal_window(ctx, "ファイルを切り替える確認", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "「{name}」には未保存の変更があります。保存してから「{}」を開きますか？",
                            file_name_or_path(path)
                        ))
                        .font(FontId::monospace(13.5))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("保存して開く (Enter / Y)")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
                        {
                            do_save_open = true;
                        }
                        if ui.button("保存せずに開く (N)").clicked()
                            || ui.input(|i| i.key_pressed(Key::N))
                        {
                            do_open = true;
                        }
                        if ui.button("キャンセル (ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            do_cancel = true;
                        }
                    });
                });
                if do_save_open {
                    keep_modal = false;
                    self.save_and_open_in_project(std::mem::take(path));
                } else if do_open {
                    keep_modal = false;
                    self.load_into_project(std::mem::take(path));
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "ファイルの切り替えをキャンセルしました".to_string();
                }
            }

            FilerModal::ChooseEncoding { selected, message } => {
                let mut do_save = false;
                let mut do_cancel = false;
                modal_window(ctx, "文字コードを指定して保存", TEXT_CYAN).show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        egui::RichText::new(self.cur_buf().display_name())
                            .font(FontId::monospace(12.5))
                            .color(TEXT_DIM_CYAN),
                    );
                    ui.add_space(4.0);
                    encoding_choices(ui, selected);
                    if !message.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(message.as_str())
                                .font(FontId::monospace(12.5))
                                .color(TEXT_AMBER),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("保存 (Enter)")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter))
                        {
                            do_save = true;
                        }
                        if ui.button("キャンセル (ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            do_cancel = true;
                        }
                    });
                });
                if do_save {
                    match self.save_with_encoding(*selected) {
                        Ok(()) => keep_modal = false,
                        Err(e) => *message = e,
                    }
                } else if do_cancel {
                    keep_modal = false;
                }
            }
            FilerModal::ConfirmOverwriteSave {
                tab_id,
                path,
                encoding,
            } => {
                let mut answer = None;
                modal_window(ctx, "上書きの確認", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    let text = |text: String, color| {
                        egui::RichText::new(text)
                            .font(FontId::monospace(13.0))
                            .color(color)
                    };
                    ui.label(text(path.display().to_string(), TEXT_DIM_CYAN));
                    ui.add_space(4.0);
                    ui.label(text(
                        "保存先に既にファイルがあります。今の内容で上書きしますか？".into(),
                        TEXT_AMBER,
                    ));
                    ui.add_space(8.0);
                    // 直前の Enter（入力欄の確定）で上書きしないよう、Enter は割り当てない
                    ui.horizontal(|ui| {
                        if ui.button("上書き (Y)").clicked() || ui.input(|i| i.key_pressed(Key::Y))
                        {
                            answer = Some(true);
                        }
                        if ui.add(primary_button("キャンセル (ESC / N)")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N))
                        {
                            answer = Some(false);
                        }
                    });
                });
                match answer {
                    Some(true) => {
                        keep_modal = false;
                        self.overwrite_confirmed(*tab_id, std::mem::take(path), *encoding);
                    }
                    Some(false) => {
                        keep_modal = false;
                        self.quit_after_save = false;
                        self.status_message = "保存をキャンセルしました".into();
                    }
                    None => {}
                }
            }
            FilerModal::ConfirmHardLinkSave {
                tab_id,
                path,
                encoding,
            } => {
                let mut answer = None;
                modal_window(ctx, "保存の確認 - ハードリンク", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        egui::RichText::new(path.display().to_string())
                            .font(FontId::monospace(12.5))
                            .color(TEXT_DIM_CYAN),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "このファイルにはハードリンクがあります。巨大ファイルは置き換えて保存するため、\nリンクが切れ、このファイルだけが新しい内容になります。保存しますか？",
                        )
                        .font(FontId::monospace(13.0))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("保存 (Enter / Y)")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
                        {
                            answer = Some(true);
                        }
                        if ui.button("キャンセル (ESC / N)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N))
                        {
                            answer = Some(false);
                        }
                    });
                });
                match answer {
                    Some(true) => {
                        keep_modal = false;
                        let (path, encoding) = (path.clone(), *encoding);
                        if let Some(idx) = self.buffers.iter().position(|s| s.tab_id == *tab_id) {
                            self.start_huge_save(idx, path, encoding, OnMixed::Refuse);
                        }
                    }
                    Some(false) => {
                        keep_modal = false;
                        self.quit_after_save = false;
                        self.status_message = "保存をキャンセルしました".into();
                    }
                    None => {}
                }
            }
            FilerModal::ConfirmMixedSave {
                tab_id,
                path,
                encoding,
                selected,
                mixed,
            } => {
                let mut answer = None;
                // 本文のバイト列を変えない保存のときだけ、そのまま保存できる
                let can_keep = mixed.encoding.same_body(*encoding);
                modal_window(ctx, "保存の確認 - 文字コード", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(460.0);
                    let text = |text: String, color| {
                        egui::RichText::new(text)
                            .font(FontId::monospace(13.0))
                            .color(color)
                    };
                    ui.label(text(path.display().to_string(), TEXT_DIM_CYAN));
                    ui.add_space(4.0);
                    ui.label(text(
                        format!(
                            "{mixed}。\n文字コードの判定が違うか、複数の文字コードが混在しています。"
                        ),
                        TEXT_AMBER,
                    ));
                    if mixed.unreadable > 0 {
                        ui.label(text(
                            format!(
                                "UTF-8 と Shift_JIS のどちらでも読めないバイトが {} 個あります。そろえると「�」に変わります。",
                                mixed.unreadable
                            ),
                            TEXT_AMBER,
                        ));
                    }
                    ui.add_space(6.0);
                    ui.label(text(
                        "そろえる文字コード（行ごとに UTF-8 と Shift_JIS を判別します）:".into(),
                        TEXT_CYAN,
                    ));
                    encoding_choices(ui, selected);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if can_keep
                            && (ui.add(primary_button("そのまま保存 (Enter)")).clicked()
                                || ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            answer = Some(Some((*encoding, OnMixed::Keep)));
                        }
                        if ui.button("そろえて保存 (C)").clicked()
                            || ui.input(|i| i.key_pressed(Key::C))
                        {
                            answer = Some(Some((*selected, OnMixed::Convert)));
                        }
                        if ui.button("キャンセル (ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            answer = Some(None);
                        }
                    });
                });
                if let Some(answer) = answer {
                    keep_modal = false;
                    let idx = self.buffers.iter().position(|s| s.tab_id == *tab_id);
                    match idx.zip(answer) {
                        Some((idx, (encoding, on_mixed))) => {
                            self.start_huge_save(idx, path.clone(), encoding, on_mixed);
                        }
                        None => {
                            self.cancel_after_save();
                            self.status_message = "保存をキャンセルしました".into();
                        }
                    }
                }
            }
            FilerModal::ConfirmSendBuffer {
                target,
                opts,
                lines,
            } => {
                let (target, opts, lines) = (*target, *opts, *lines);
                let verb = if opts.paste_only {
                    "貼り付け"
                } else {
                    "送信"
                };
                let mut do_send = false;
                let mut do_cancel = false;
                modal_window(ctx, format!("{verb}の確認"), TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "選択範囲がありません。バッファ全体（{lines} 行）を {} へ{verb}しますか？",
                            target.label()
                        ))
                        .font(FontId::monospace(13.5))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(primary_button(&format!("{verb}する (Enter / Y)")))
                            .clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
                        {
                            do_send = true;
                        }
                        if ui.button("キャンセル (N / ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::N) || i.key_pressed(Key::Escape))
                        {
                            do_cancel = true;
                        }
                    });
                });
                if do_send {
                    keep_modal = false;
                    self.send_buffer_text(target, opts);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = format!("{verb}を取り消しました");
                }
            }

            FilerModal::ConfirmQuit => {
                let mut do_save_quit = false;
                let mut do_quit = false;
                let mut do_cancel = false;
                modal_window(ctx, "終了確認 - 未保存の変更", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        egui::RichText::new("次のバッファに未保存の変更があります。保存しますか？")
                            .font(FontId::monospace(13.5))
                            .color(TEXT_AMBER),
                    );
                    ui.add_space(6.0);
                    for slot in self.buffers.iter().filter(|s| s.buffer.dirty) {
                        ui.label(
                            egui::RichText::new(format!("  * {}", slot.buffer.display_name()))
                                .font(FontId::monospace(13.0))
                                .color(TEXT_WHITE),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("保存して終了 (Enter / Y)")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y))
                        {
                            do_save_quit = true;
                        }
                        if ui.button("保存せず終了 (N)").clicked()
                            || ui.input(|i| i.key_pressed(Key::N))
                        {
                            do_quit = true;
                        }
                        if ui.button("キャンセル (ESC)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            do_cancel = true;
                        }
                    });
                });

                if do_save_quit {
                    keep_modal = false;
                    self.quit_after_save = true;
                    self.continue_save_and_quit(ctx);
                } else if do_quit {
                    keep_modal = false;
                    self.close_now(ctx);
                } else if do_cancel {
                    keep_modal = false;
                    self.status_message = "終了をキャンセルしました".to_string();
                }
            }

            FilerModal::ConfirmPrint {
                printers,
                printer,
                pages,
                range,
                shown,
            } => {
                let shown = *shown;
                keep_modal = self.render_print_dialog(ctx, printers, printer, pages, range, shown);
            }
            FilerModal::ConfirmReload {
                buf_idx,
                stamp,
                shown,
            } => {
                let (idx, stamp) = (*buf_idx, *stamp);
                if self.mode != AppMode::Editor || idx != self.active_buf {
                    return;
                }
                // 表示直後の打鍵（入力中の Enter や Y）では答えない
                let keys_ok = shown.elapsed() >= std::time::Duration::from_millis(400);
                let mut do_reload = false;
                let mut do_keep = false;
                let (name, path, dirty) = self
                    .buffers
                    .get(idx)
                    .map(|s| {
                        (
                            s.buffer.display_name(),
                            s.buffer
                                .file_path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default(),
                            s.buffer.dirty,
                        )
                    })
                    .unwrap_or_default();
                modal_window(ctx, "外部での変更", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "「{name}」が外部で変更されました。再読み込みしますか？"
                        ))
                        .font(FontId::monospace(13.5))
                        .color(TEXT_AMBER),
                    );
                    ui.label(
                        egui::RichText::new(path)
                            .font(FontId::monospace(12.5))
                            .color(TEXT_DIM_CYAN),
                    );
                    if dirty {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(self.discard_on_reload_text(idx))
                                .font(FontId::monospace(13.0))
                                .color(TEXT_WHITE),
                        );
                        ui.label(
                            egui::RichText::new(
                                "「このまま」の後に保存すると、外部の変更を上書きします",
                            )
                            .font(FontId::monospace(13.0))
                            .color(TEXT_WHITE),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("再読み込み (Y)").clicked()
                            || (keys_ok && ui.input(|i| i.key_pressed(Key::Y)))
                        {
                            do_reload = true;
                        }
                        if ui.button("このまま (ESC / N)").clicked()
                            || (keys_ok
                                && ui
                                    .input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N)))
                        {
                            do_keep = true;
                        }
                    });
                });

                if do_reload {
                    keep_modal = false;
                    self.reload_buffer(idx);
                } else if do_keep {
                    keep_modal = false;
                    if let Some(slot) = self.buffers.get_mut(idx) {
                        slot.ignored_stamp = Some(stamp);
                    }
                    self.status_message = format!("外部での変更を読み込みませんでした: {name}");
                } else if idx >= self.buffers.len() {
                    keep_modal = false;
                }
            }

            FilerModal::ConfirmDiscardReload { buf_idx } => {
                let idx = *buf_idx;
                if self.mode != AppMode::Editor || idx != self.active_buf {
                    return;
                }
                let name = self.cur_buf().display_name();
                let warning = self.discard_on_reload_text(idx);
                let mut answer = None;
                modal_window(ctx, "再読み込み", TEXT_AMBER).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "「{name}」をディスク上の内容で読み直しますか？"
                        ))
                        .font(FontId::monospace(13.5))
                        .color(TEXT_AMBER),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(warning)
                            .font(FontId::monospace(13.0))
                            .color(TEXT_WHITE),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("再読み込み (Y)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Y))
                        {
                            answer = Some(true);
                        }
                        if ui.button("キャンセル (ESC / N)").clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N))
                        {
                            answer = Some(false);
                        }
                    });
                });
                if let Some(reload) = answer {
                    keep_modal = false;
                    if reload {
                        self.reload_buffer(idx);
                    } else {
                        self.status_message = "再読み込みをキャンセルしました".into();
                    }
                }
            }

            FilerModal::ConfirmSavedRestore {
                count,
                crashed,
                shown,
            } => {
                let keys_ok = shown.elapsed() >= std::time::Duration::from_millis(400);
                let mut answer = None;
                modal_window(ctx, "記録した状態の復元", TEXT_CYAN).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    let text = saved_restore_text(*count, *crashed);
                    ui.label(
                        egui::RichText::new(text)
                            .font(FontId::monospace(13.5))
                            .color(TEXT_WHITE),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("復元する (Enter / Y)")).clicked()
                            || (keys_ok
                                && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Y)))
                        {
                            answer = Some(SavedRestoreAnswer::Restore);
                        }
                        if ui.button("復元しない (ESC / N)").clicked()
                            || (keys_ok
                                && ui
                                    .input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::N)))
                        {
                            answer = Some(SavedRestoreAnswer::Keep);
                        }
                        let discard = if *count > 1 {
                            format!("{count} 件とも破棄 (D)")
                        } else {
                            "破棄 (D)".to_string()
                        };
                        if ui.button(discard).clicked()
                            || (keys_ok && ui.input(|i| i.key_pressed(Key::D)))
                        {
                            answer = Some(SavedRestoreAnswer::Discard);
                        }
                    });
                });
                if let Some(answer) = answer {
                    keep_modal = false;
                    if let Some(dir) = session::session_dir() {
                        self.answer_saved_restore(ctx, &session::saved_dir(&dir), answer);
                    }
                }
            }

            FilerModal::ResolveConflict { path, diff, shown } => {
                let keys_ok = shown.elapsed() >= std::time::Duration::from_millis(400);
                let mut choice: Option<Option<bool>> = None;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                modal_window(ctx, "外部の変更との衝突", TEXT_AMBER)
                    .show(ctx, |ui| {
                        ui.set_min_width(640.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "「{name}」は前回の保存して終了のとき外部で変更されていたため、上書きしていません。"
                            ))
                            .font(FontId::monospace(13.5))
                            .color(TEXT_AMBER),
                        );
                        ui.label(
                            egui::RichText::new(
                                "vz の編集内容は [無題] バッファに残しています。どちらを採用しますか？",
                            )
                            .font(FontId::monospace(13.5))
                            .color(TEXT_AMBER),
                        );
                        ui.label(
                            egui::RichText::new(path.display().to_string())
                                .font(FontId::monospace(12.5))
                                .color(TEXT_DIM_CYAN),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("差分:  - ファイル（外部の変更）だけの行   + vz の編集だけの行")
                                .font(FontId::monospace(12.5))
                                .color(TEXT_WHITE),
                        );
                        egui::ScrollArea::both()
                            .max_height(360.0)
                            .max_width(760.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                const MAX_LINES: usize = 3000;
                                for (kind, text) in diff.iter().take(MAX_LINES) {
                                    let color = match kind {
                                        DiffKind::Removed => Color32::from_rgb(255, 128, 128),
                                        DiffKind::Added => Color32::from_rgb(128, 232, 144),
                                        DiffKind::Skip => TEXT_DIM_CYAN,
                                        DiffKind::Same => TEXT_WHITE,
                                    };
                                    ui.label(
                                        egui::RichText::new(text)
                                            .font(FontId::monospace(12.5))
                                            .color(color),
                                    );
                                }
                                if diff.len() > MAX_LINES {
                                    ui.label(
                                        egui::RichText::new(format!("... 他 {} 行", diff.len() - MAX_LINES))
                                            .font(FontId::monospace(12.5))
                                            .color(TEXT_DIM_CYAN),
                                    );
                                }
                            });
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("vz の内容で上書き保存 (V)").clicked()
                                || (keys_ok && ui.input(|i| i.key_pressed(Key::V)))
                            {
                                choice = Some(Some(true));
                            }
                            if ui.button("ファイルの内容を採用 (F)").clicked()
                                || (keys_ok && ui.input(|i| i.key_pressed(Key::F)))
                            {
                                choice = Some(Some(false));
                            }
                            if ui.button("あとで決める (ESC)").clicked()
                                || (keys_ok && ui.input(|i| i.key_pressed(Key::Escape)))
                            {
                                choice = Some(None);
                            }
                        });
                    });

                if let Some(choice) = choice {
                    keep_modal = false;
                    self.resolve_conflict(path, choice);
                }
            }
        }

        if keep_modal {
            self.filer_modal = Some(modal);
        }
    }

    pub(super) fn render_inline_path_prompt(&mut self, ctx: &egui::Context) {
        let mut submit_path: Option<PathBuf> = None;
        let mut cancel = false;

        if let Some(prompt) = &mut self.inline_prompt {
            let title = if prompt.html_tab.is_some() {
                "HTML へ書き出し (ファイルパスを入力)"
            } else if prompt.is_save {
                "名前を付けて保存 (ファイルパスを入力)"
            } else {
                "ファイルを開く (ファイルパスを入力)"
            };
            modal_window(ctx, title, TEXT_CYAN).show(ctx, |ui| {
                ui.set_min_width(440.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut prompt.path_input)
                        .font(FontId::monospace(14.0))
                        .desired_width(420.0),
                );
                if prompt.just_opened {
                    resp.request_focus();
                    prompt.just_opened = false;
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary_button("実行 (Enter)")).clicked()
                        || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        let trimmed = prompt.path_input.trim();
                        if !trimmed.is_empty() {
                            submit_path = Some(PathBuf::from(trimmed));
                        }
                    }
                    if ui.button("キャンセル (ESC)").clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        cancel = true;
                    }
                });
            });
        }

        if let Some(path) = submit_path {
            let Some(prompt) = self.inline_prompt.take() else {
                return;
            };
            if let Some(tab_id) = prompt.html_tab {
                self.export_html(tab_id, &path);
            } else if let Some(target) = prompt.save_target {
                self.save_to_chosen_path(target, path, true);
            } else {
                self.open_file_in_buffer(path);
            }
        } else if cancel {
            self.inline_prompt = None;
            self.quit_after_save = false;
            self.status_message = "キャンセルしました".to_string();
        }
    }
}

/// ヘルプの 2 列の間隔。
const HELP_COLUMN_GAP: f32 = 18.0;

/// ヘルプの列幅（ショートカット, 説明）。画面幅に収め、足りなければ説明を狭めて折り返す。
/// ショートカットは画面の半分までは切らずに表示する。
fn help_column_widths(screen_w: f32, key_max: f32, desc_max: f32) -> (f32, f32) {
    // ウィンドウの枠・余白とスクロールバーの分
    let avail = (screen_w - 80.0).max(200.0) - HELP_COLUMN_GAP;
    let key_w = key_max.min(avail * 0.5).ceil();
    let desc_w = desc_max.min(avail - key_w).max(60.0).ceil();
    (key_w, desc_w)
}

/// キーを押した後のヘルプのスクロール位置。1 ページは表示の高さから約 1 行を引いた分。
fn help_scroll_offset(key: Key, offset: f32, view_h: f32, content_h: f32) -> f32 {
    let page = (view_h - 24.0).max(24.0);
    let max = (content_h - view_h).max(0.0);
    let target = match key {
        Key::PageUp => offset - page,
        Key::PageDown => offset + page,
        Key::Home => 0.0,
        Key::End => max,
        _ => offset,
    };
    target.clamp(0.0, max)
}

/// About の表の文字（等幅 12.5）。
fn about_text(text: &str, color: Color32) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::monospace(12.5))
        .color(color)
}

/// 名前を 1 行で入力するダイアログ（リネーム・新規ファイル・新規フォルダ・フォルダ移動）。(確定, 取消) を返す。
fn name_input_dialog(
    ctx: &egui::Context,
    title: &str,
    caption: String,
    hint: Option<&str>,
    input: &mut String,
    just_opened: &mut bool,
    submit_label: &str,
) -> (bool, bool) {
    let mut do_submit = false;
    let mut do_cancel = false;
    modal_window(ctx, title, TEXT_CYAN).show(ctx, |ui| {
        ui.set_min_width(420.0);
        ui.label(
            egui::RichText::new(caption)
                .font(FontId::monospace(12.5))
                .color(TEXT_DIM_CYAN),
        );
        ui.add_space(4.0);
        let mut edit = egui::TextEdit::singleline(input);
        if let Some(hint) = hint {
            edit = edit.hint_text(hint);
        }
        let resp = ui.add(edit.font(FontId::monospace(14.0)).desired_width(400.0));
        if *just_opened {
            resp.request_focus();
            *just_opened = false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            do_submit = true;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(primary_button(submit_label)).clicked() {
                do_submit = true;
            }
            if ui.button("キャンセル (ESC)").clicked() || ui.input(|i| i.key_pressed(Key::Escape))
            {
                do_cancel = true;
            }
        });
    });
    (do_submit, do_cancel)
}

#[cfg(test)]
mod tests {
    use super::{help_column_widths, property_size};

    #[test]
    fn property_size_uses_decimal_units() {
        assert_eq!(property_size(0), "0バイト");
        assert_eq!(property_size(999), "999バイト");
        assert_eq!(property_size(1000), "1000バイト (1.0K)");
        assert_eq!(property_size(4940), "4940バイト (4.9K)");
        assert_eq!(property_size(999_999), "999999バイト (1.0M)");
        assert_eq!(property_size(1_280_000_000), "1280000000バイト (1.3G)");
    }

    #[test]
    fn test_help_column_widths_fit_screen() {
        // 広い画面では両方とも内容の幅
        assert_eq!(help_column_widths(1600.0, 300.0, 500.0), (300.0, 500.0));
        // 狭い画面ではショートカットはそのまま、説明を狭める
        let (key, desc) = help_column_widths(700.0, 300.0, 500.0);
        assert_eq!(key, 300.0);
        assert!(key + desc + 18.0 <= 700.0 - 80.0 + 1.0);
        // さらに狭いとショートカットも画面の半分まで
        let (key, desc) = help_column_widths(400.0, 300.0, 500.0);
        assert!(key <= 160.0 && key + desc + 18.0 <= 400.0 - 80.0 + 1.0);
    }
}
