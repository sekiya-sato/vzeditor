//! プロジェクトモード: タブの 1 つとして、左にフォルダツリー、右に 1 ファイルだけのエディターを出す。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::Arc;
use vz_core::project::{project_files, ProjectTree};
use vz_platform::dialog::spawn_folder_dialog;

const FILE_MATCH_LIMIT: usize = 100;

/// Shift+クリックでも OS で起動せず、右のエディターで開くファイル（.md・.txt。大文字小文字は区別しない）。
fn opens_in_editor(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt"))
}

#[derive(Debug)]
struct ProjectFile {
    relative: PathBuf,
    label: String,
    search_key: String,
}

type ProjectFileScan = std::io::Result<(Vec<ProjectFile>, bool)>;

#[derive(Debug)]
pub(super) struct ProjectFileSearch {
    root: PathBuf,
    pending: Option<Receiver<ProjectFileScan>>,
    cancelled: Arc<AtomicBool>,
    files: Vec<ProjectFile>,
    limited: bool,
    error: Option<String>,
    query: String,
    matches: Vec<usize>,
    selected: usize,
    just_opened: bool,
}

impl ProjectFileSearch {
    fn new(root: PathBuf, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker_root = root.clone();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new().spawn(move || {
            let result = project_files(&worker_root, &worker_cancelled).map(|(paths, limited)| {
                let files = paths
                    .into_iter()
                    .map(|relative| {
                        let label = relative
                            .to_string_lossy()
                            .replace(std::path::MAIN_SEPARATOR, "/");
                        let search_key = label.to_lowercase();
                        ProjectFile {
                            relative,
                            label,
                            search_key,
                        }
                    })
                    .collect();
                (files, limited)
            });
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        let error = spawn
            .err()
            .map(|e| format!("ファイル一覧を読み込めません: {e}"));
        Self {
            root,
            pending: error.is_none().then_some(rx),
            cancelled,
            files: Vec::new(),
            limited: false,
            error,
            query: String::new(),
            matches: Vec::new(),
            selected: 0,
            just_opened: true,
        }
    }

    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        match pending.try_recv() {
            Ok(Ok((files, limited))) => {
                self.files = files;
                self.limited = limited;
                self.filter();
            }
            Ok(Err(error)) => self.error = Some(format!("ファイル一覧を読み込めません: {error}")),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("ファイル一覧の読み込みが中断されました".to_owned());
            }
        }
        self.pending = None;
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        let query = if cfg!(windows) {
            query.replace('\\', "/")
        } else {
            query
        };
        self.matches.clear();
        self.matches.extend(
            self.files
                .iter()
                .enumerate()
                .filter(|(_, file)| file.search_key.contains(&query))
                .map(|(index, _)| index)
                .take(FILE_MATCH_LIMIT + 1),
        );
        self.selected = 0;
    }
}

impl Drop for ProjectFileSearch {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_editor_only_md_and_txt() {
        for name in ["a.md", "b.TXT", "c.Md"] {
            assert!(opens_in_editor(Path::new(name)), "{name}");
        }
        for name in ["a.pdf", "b.exe", "c.rs", "noext", "d.markdown"] {
            assert!(!opens_in_editor(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn project_search_opens_filtered_file_through_unsaved_confirmation() {
        let root = std::env::temp_dir().join(format!("vz_file_search_{}", std::process::id()));
        let nested = root.join("Nested");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("資料.txt");
        std::fs::write(&file, "内容").unwrap();
        std::fs::write(root.join("other.txt"), "").unwrap();

        let mut app = super::super::tests::make_test_app();
        app.open_project(root.clone());
        app.cur_buf_mut().insert_text("未保存");
        let ctx = egui::Context::default();
        let mut search = ProjectFileSearch::new(root.clone(), &ctx);
        let (files, limited) = search
            .pending
            .take()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        search.files = files;
        search.limited = limited;
        search.query = "nested/資料".to_owned();
        search.filter();
        assert_eq!(search.matches.len(), 1);
        app.filer_modal = Some(FilerModal::FindProjectFile(search));
        let event = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event],
                ..Default::default()
            },
            |ctx| app.render_filer_modal(ctx),
        );
        assert!(
            matches!(app.filer_modal, Some(FilerModal::ConfirmProjectReplace { ref path, .. }) if path == &file)
        );
        assert_eq!(app.cur_buf().text_lines()[0], "未保存");
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// ツリーの操作（描画の後でまとめて実行する）。
enum TreeAction {
    Toggle(PathBuf),
    Open(PathBuf),
    /// Shift+クリック: OS の関連付けで起動する（.md・.txt 以外のファイル）
    Launch(PathBuf),
    /// Ctrl+クリック: フルパスをクリップボードへコピーする（ファイル・フォルダ）
    CopyPath(PathBuf),
    NewFile,
    NewDir,
    Refresh,
    CollapseAll,
    ChangeRoot,
    FavoriteProjects,
}

const TOOL_BUTTON_W: f32 = 26.0;
const TOOL_BUTTON_GAP: f32 = 2.0;
/// ツリーの幅の初期値と最小値: ツールバーのボタン 6 個が並ぶ幅（左右の余白 4 と枠線を含む）。
const PROJECT_PANEL_MIN_W: f32 = TOOL_BUTTON_W * 6.0 + TOOL_BUTTON_GAP * 5.0 + 10.0;

/// ツールバーのアイコン（絵文字はフォントで形が崩れるので線で描く）。
#[derive(Clone, Copy)]
enum ToolIcon {
    NewFile,
    NewDir,
    Refresh,
    CollapseAll,
    ChangeRoot,
    FavoriteProjects,
}

fn paint_tool_icon(painter: &egui::Painter, r: Rect, icon: ToolIcon) {
    let stroke = Stroke::new(1.3_f32, TEXT_WHITE);
    let accent = Stroke::new(1.6_f32, TEXT_CYAN);
    let p = |x: f32, y: f32| Pos2::new(r.min.x + r.width() * x, r.min.y + r.height() * y);
    let plus = |painter: &egui::Painter| {
        painter.line_segment([p(0.62, 0.78), p(1.0, 0.78)], accent);
        painter.line_segment([p(0.81, 0.58), p(0.81, 0.98)], accent);
    };
    let folder = |painter: &egui::Painter| {
        let pts = vec![
            p(0.0, 0.15),
            p(0.35, 0.15),
            p(0.45, 0.3),
            p(0.9, 0.3),
            p(0.9, 0.95),
            p(0.0, 0.95),
        ];
        painter.add(egui::Shape::closed_line(pts, stroke));
    };
    match icon {
        ToolIcon::NewFile => {
            let pts = vec![
                p(0.5, 1.0),
                p(0.15, 1.0),
                p(0.15, 0.0),
                p(0.55, 0.0),
                p(0.8, 0.25),
                p(0.8, 0.5),
            ];
            painter.add(egui::Shape::line(pts, stroke));
            plus(painter);
        }
        ToolIcon::NewDir => {
            folder(painter);
            painter.rect_filled(
                Rect::from_min_max(p(0.55, 0.55), p(1.05, 1.0)),
                CornerRadius::ZERO,
                BUTTON_BG,
            );
            plus(painter);
        }
        ToolIcon::Refresh => {
            let c = r.center();
            let rad = r.height().min(r.width()) * 0.45;
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = -0.6 + 4.9 * i as f32 / 16.0;
                    Pos2::new(c.x + rad * a.cos(), c.y + rad * a.sin())
                })
                .collect();
            let tip = pts[0];
            painter.add(egui::Shape::line(pts, stroke));
            painter.line_segment([tip, Pos2::new(tip.x, tip.y - rad * 0.7)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x - rad * 0.7, tip.y)], stroke);
        }
        ToolIcon::CollapseAll => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.1, 0.05), p(0.9, 0.95)),
                CornerRadius::same(1),
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([p(0.3, 0.5), p(0.7, 0.5)], accent);
        }
        ToolIcon::ChangeRoot => {
            folder(painter);
            painter.line_segment([p(0.25, 0.7), p(0.65, 0.7)], accent);
            painter.line_segment([p(0.5, 0.55), p(0.65, 0.7)], accent);
            painter.line_segment([p(0.5, 0.85), p(0.65, 0.7)], accent);
        }
        ToolIcon::FavoriteProjects => {
            let points = (0..10)
                .map(|i| {
                    let angle = i as f32 * std::f32::consts::PI / 5.0;
                    let radius = if i % 2 == 0 { 0.48 } else { 0.21 };
                    p(0.5 + radius * angle.sin(), 0.5 - radius * angle.cos())
                })
                .collect();
            painter.add(egui::Shape::closed_line(points, accent));
        }
    }
}

impl VzEditorApp {
    pub(super) fn render_project_file_search(
        &mut self,
        ctx: &egui::Context,
        search: &mut ProjectFileSearch,
    ) -> bool {
        search.poll();
        let (mut open, mut cancel, up, down) = ctx.input_mut(|i| {
            let mods = egui::Modifiers::NONE;
            (
                i.consume_key(mods, Key::Enter),
                i.consume_key(mods, Key::Escape),
                i.consume_key(mods, Key::ArrowUp),
                i.consume_key(mods, Key::ArrowDown),
            )
        });
        modal_window(ctx, "プロジェクトのファイルを探す", TEXT_CYAN).show(ctx, |ui| {
            ui.set_width(480.0);
            let input = ui.add(
                egui::TextEdit::singleline(&mut search.query)
                    .hint_text("ファイル名または相対パス")
                    .desired_width(f32::INFINITY),
            );
            if search.just_opened {
                input.request_focus();
                search.just_opened = false;
            }
            let changed = input.changed();
            if changed {
                search.filter();
            }
            let count = search.matches.len().min(FILE_MATCH_LIMIT);
            if up {
                search.selected = search.selected.saturating_sub(1);
            } else if down {
                search.selected = (search.selected + 1).min(count.saturating_sub(1));
            }
            if let Some(error) = &search.error {
                ui.label(error);
            } else if search.pending.is_some() {
                ui.label("ファイル一覧を読み込み中…");
            } else if count == 0 {
                ui.label("一致するファイルがありません");
            }
            if search.limited {
                ui.label("最初の 50,000 ファイルを検索対象にしています");
            }
            if search.matches.len() > FILE_MATCH_LIMIT {
                ui.label("先頭の 100 件を表示しています。名前で絞り込めます");
            }
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for (row, &index) in search.matches.iter().take(count).enumerate() {
                        let label = &search.files[index].label;
                        let response = ui
                            .add(
                                egui::Button::new(label)
                                    .selected(search.selected == row)
                                    .truncate(),
                            )
                            .on_hover_text(label);
                        if search.selected == row && (up || down || changed) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            search.selected = row;
                        }
                        if response.double_clicked() {
                            open = true;
                        }
                    }
                });
            ui.horizontal(|ui| {
                open |= ui
                    .add_enabled(count > 0, primary_button("開く (Enter)"))
                    .clicked();
                cancel |= ui.button("閉じる (ESC)").clicked();
            });
        });
        if cancel {
            return false;
        }
        if open
            && self
                .cur_slot()
                .project
                .as_ref()
                .is_some_and(|tree| tree.root() == search.root)
        {
            if let Some(&index) = search.matches.get(search.selected) {
                let path = search.root.join(&search.files[index].relative);
                self.apply_tree_action(TreeAction::Open(path));
                return false;
            }
        }
        true
    }

    pub(super) fn render_favorite_projects(
        &mut self,
        ctx: &egui::Context,
        selected: &mut Option<PathBuf>,
        open_failed: &mut bool,
    ) -> bool {
        let Some(tree) = self.cur_slot().project.as_ref() else {
            return false;
        };
        let (mut open, mut remove) = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::NONE, Key::Enter),
                input.consume_key(egui::Modifiers::NONE, Key::Delete),
            )
        });
        let mut add = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("favorite_projects"))
            .frame(dialog_frame(&ctx.style(), TEXT_CYAN))
            .show(ctx, |ui| {
                dialog_style(ui.style_mut());
                ui.set_width((ctx.screen_rect().width() - 48.0).clamp(160.0, 520.0));
                ui.heading("お気に入りプロジェクト");
                ui.horizontal(|ui| {
                    add = ui
                        .button("追加")
                        .on_hover_text("現在のルートを登録")
                        .clicked();
                    remove |= ui
                        .add_enabled(selected.is_some(), egui::Button::new("削除 (Delete)"))
                        .clicked();
                });
                ui.separator();
                if self.history.favorite_projects.is_empty() {
                    ui.label("お気に入りプロジェクトはありません");
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 160.0).clamp(80.0, 300.0))
                    .show(ui, |ui| {
                        for path in &self.history.favorite_projects {
                            let label = path.to_string_lossy();
                            let row = ui
                                .add(
                                    egui::Button::new(label.as_ref())
                                        .selected(selected.as_ref() == Some(path))
                                        .truncate(),
                                )
                                .on_hover_text(label.as_ref());
                            if row.clicked() {
                                *selected = Some(path.clone());
                                *open_failed = false;
                            }
                            open |= row.double_clicked();
                        }
                    });
                if *open_failed {
                    ui.colored_label(TEXT_AMBER, &self.status_message);
                }
                ui.horizontal(|ui| {
                    open |= ui
                        .add_enabled(selected.is_some(), primary_button("開く (Enter)"))
                        .clicked();
                    close = ui.button("閉じる (ESC)").clicked();
                });
            });
        if close || modal.should_close() {
            return false;
        }
        if add {
            let root = tree.root().to_path_buf();
            self.record_history(&[Visit::AddFavoriteProject(&root)]);
            *open_failed = false;
        } else if remove {
            if let Some(path) = selected.take() {
                self.record_history(&[Visit::RemoveFavoriteProject(&path)]);
                *open_failed = false;
            }
        } else if open {
            if let Some(path) = selected {
                if self.open_project(path.clone()) {
                    self.record_history(&[Visit::UseFavoriteProject(path)]);
                    return false;
                }
                *open_failed = true;
            }
        }
        true
    }

    /// プロジェクトタブの位置。
    pub(super) fn project_slot_idx(&self) -> Option<usize> {
        self.buffers.iter().position(|s| s.project.is_some())
    }

    pub(super) fn is_project_tab_active(&self) -> bool {
        self.mode == AppMode::Editor && self.cur_slot().project.is_some()
    }

    /// ツール→プロジェクトモード / Alt+E。
    /// プロジェクトタブを表示中なら前のタブへ戻り、あれば切り替え、無ければフォルダを選んで作る。
    pub(super) fn toggle_project_mode(&mut self) {
        if self.is_project_tab_active() {
            let back = self
                .project_return_tab
                .and_then(|id| self.buffers.iter().position(|s| s.tab_id == id))
                .or_else(|| self.buffers.iter().position(|s| s.project.is_none()));
            match back {
                Some(idx) => self.switch_buffer_to(idx),
                None => self.status_message = "他に開いているタブはありません".to_string(),
            }
            return;
        }
        if self.mode == AppMode::Editor {
            self.project_return_tab = Some(self.cur_slot().tab_id);
        }
        if let Some(idx) = self.project_slot_idx() {
            self.enter_editor();
            self.switch_buffer_to(idx);
        } else {
            self.choose_project_root();
        }
    }

    /// ルートにするフォルダを OS のダイアログで選ぶ（結果は poll_dialog から open_project へ）。
    fn choose_project_root(&mut self) {
        if self.pending_dialog.is_some() {
            return;
        }
        let initial = self
            .project_slot_idx()
            .and_then(|i| self.buffers[i].project.as_ref())
            .map(|t| t.root().to_path_buf())
            .or_else(|| {
                self.cur_buf()
                    .file_path
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            })
            .unwrap_or_else(|| self.filer.active_pane().current_dir.clone());
        self.status_message = "プロジェクトのフォルダを選択中...".to_string();
        self.pending_dialog = Some(spawn_folder_dialog(Some(&initial)));
    }

    /// `root` をプロジェクトのルートにする。プロジェクトタブが無ければ作り、あればルートだけ替える。
    pub(super) fn open_project(&mut self, root: PathBuf) -> bool {
        let tree = match ProjectTree::new(root.clone()) {
            Ok(tree) => tree,
            Err(e) => {
                self.status_message = format!("フォルダを開けません: {} ({e})", root.display());
                return false;
            }
        };
        self.mode = AppMode::Editor;
        if let Some(idx) = self.project_slot_idx() {
            self.buffers[idx].project = Some(tree);
            self.switch_buffer_to(idx);
        } else {
            let mut slot = BufferSlot::new(TextBuffer::new());
            slot.project = Some(tree);
            self.add_buffer_slot(slot);
            // プロジェクトタブは行番号を隠して始める（Alt+Shift+L で表示）
            self.project_line_numbers = false;
        }
        self.status_message = format!("プロジェクト: {}", root.display());
        true
    }

    /// ツリーで選んだファイルを右のエディターに開く。未保存なら確認する。
    pub(super) fn project_open_file(&mut self, path: PathBuf) {
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        let canon = canonical_or_self(&path);
        let slot = &self.buffers[idx];
        if slot
            .buffer
            .file_path
            .as_deref()
            .is_some_and(|p| same_file(p, &path, &canon))
        {
            return;
        }
        let other = self.find_buffer_by_path(&path).filter(|&i| i != idx);
        if [Some(idx), other].into_iter().flatten().any(|i| {
            let huge = &self.buffers[i].huge;
            huge.is_saving() || huge.is_replacing()
        }) {
            self.status_message = "保存・置換が終わってから開いてください".into();
            return;
        }
        // 別のタブで開いていれば、未保存ならそのタブへ切り替え、保存済みなら閉じてこちらで開く
        if let Some(other) = other {
            if self.buffers[other].buffer.dirty {
                self.switch_buffer_to(other);
                self.status_message = format!(
                    "未保存の変更があるタブで開いています: {}",
                    file_name_or_path(&path)
                );
                return;
            }
            self.force_close_buffer(other);
        }
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        self.active_buf = idx;
        if self.buffers[idx].buffer.dirty {
            let name = self.buffers[idx].buffer.display_name();
            self.filer_modal = Some(FilerModal::ConfirmProjectReplace { path, name });
            return;
        }
        self.load_into_project(path);
    }

    /// 「保存して開く」: 保存し、保存できたら開く。無題なら保存先を尋ねる。
    pub(super) fn save_and_open_in_project(&mut self, path: PathBuf) {
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        self.active_buf = idx;
        self.project_open_after_save = Some(path);
        self.trigger_save();
        self.continue_project_open();
    }

    /// 保存の完了を待ってから開く。保存できなかった・取り消したときは開かずにやめる。
    pub(super) fn continue_project_open(&mut self) {
        if self.project_open_after_save.is_none()
            || self.pending_dialog.is_some()
            || self.inline_prompt.is_some()
            || self.filer_modal.is_some()
        {
            return;
        }
        let Some(idx) = self.project_slot_idx() else {
            self.project_open_after_save = None;
            return;
        };
        if self.buffers[idx].huge.is_saving() {
            return;
        }
        let Some(path) = self.project_open_after_save.take() else {
            return;
        };
        if !self.buffers[idx].buffer.dirty {
            self.active_buf = idx;
            self.load_into_project(path);
        }
    }

    /// プロジェクトタブのバッファを `path` の内容に差し替える（ツリーとタブの識別は残す）。
    pub(super) fn load_into_project(&mut self, path: PathBuf) {
        if self.project_slot_idx().is_none() {
            return;
        }
        match TextBuffer::from_file(&path) {
            Ok(buf) => {
                self.record_file_history(&path, buf.encoding);
                let note = if buf.is_huge_for_encoding() {
                    super::files::MIXED_NOTE
                } else {
                    ""
                };
                self.replace_project_buffer(buf);
                self.status_message = format!("開きました: {}{note}", path.display());
            }
            Err(e) => {
                self.status_message = format!("読み込みエラー: {e}");
            }
        }
    }

    /// プロジェクトタブのバッファを `buf` に差し替える（ツリーとタブの識別は残す）。
    pub(super) fn replace_project_buffer(&mut self, buf: TextBuffer) {
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        let old = &mut self.buffers[idx];
        let mut slot = BufferSlot::new(buf);
        slot.tab_id = old.tab_id;
        slot.project = old.project.take();
        *old = slot;
        self.active_buf = idx;
        self.mode = AppMode::Editor;
        self.ime_preedit.clear();
        self.need_scroll_to_cursor = true;
        self.mark_md_scroll_dirty();
    }

    /// 新規作成の後: ツリーを読み直し、作った項目を見せて選ぶ。
    pub(super) fn project_after_create(&mut self, created: &Path) {
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        if let Some(tree) = self.buffers[idx].project.as_mut() {
            if let Some(parent) = created.parent() {
                let _ = tree.expand_to(parent);
            }
            let _ = tree.refresh();
            tree.select(created.to_path_buf());
        }
    }

    /// 左のフォルダツリー（エディターより先に描く）。
    pub(super) fn render_project_panel(&mut self, ctx: &egui::Context) {
        let Some(tree) = self.cur_slot().project.as_ref() else {
            return;
        };
        let scale = self.font_size / DEFAULT_FONT_SIZE;
        let font = FontId::proportional((14.0 * scale).clamp(9.0, 30.0));
        let row_h = (font.size * 1.6).round();
        let indent = (font.size * 1.1).round();
        let open_file = self.cur_buf().file_path.clone();
        let root = tree.root().to_path_buf();
        let root_name = file_name_or_path(&root);
        let selected = tree.selected().map(Path::to_path_buf);
        let mut action: Option<TreeAction> = None;
        let mut find_file = false;

        egui::SidePanel::left("project_tree")
            .resizable(true)
            .default_width(PROJECT_PANEL_MIN_W)
            .width_range(PROJECT_PANEL_MIN_W..=800.0)
            .frame(
                egui::Frame::NONE
                    .fill(bg(BG_GUTTER))
                    .inner_margin(egui::Margin::same(4))
                    .stroke(Stroke::new(1.0_f32, GUTTER_SEP)),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(window_style::text_alpha());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = TOOL_BUTTON_GAP;
                    let buttons = [
                        (
                            ToolIcon::NewFile,
                            "ファイル作成（選択中のフォルダに）",
                            TreeAction::NewFile,
                        ),
                        (
                            ToolIcon::NewDir,
                            "フォルダ作成（選択中のフォルダに）",
                            TreeAction::NewDir,
                        ),
                        (
                            ToolIcon::Refresh,
                            "リフレッシュ（一覧を読み直す）",
                            TreeAction::Refresh,
                        ),
                        (
                            ToolIcon::CollapseAll,
                            "すべて閉じる",
                            TreeAction::CollapseAll,
                        ),
                        (
                            ToolIcon::ChangeRoot,
                            "ルートフォルダを変更",
                            TreeAction::ChangeRoot,
                        ),
                        (
                            ToolIcon::FavoriteProjects,
                            "お気に入りプロジェクト",
                            TreeAction::FavoriteProjects,
                        ),
                    ];
                    for (icon, tip, act) in buttons {
                        let resp =
                            ui.add(egui::Button::new("").min_size(Vec2::new(TOOL_BUTTON_W, 22.0)));
                        paint_tool_icon(ui.painter(), resp.rect.shrink2(Vec2::new(6.0, 4.0)), icon);
                        if resp.on_hover_text(tip).clicked() {
                            action = Some(act);
                        }
                    }
                });
                find_file = ui.button("ファイルを探す…").clicked();
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(root_name.to_uppercase())
                        .font(font.clone())
                        .strong()
                        .color(TEXT_CYAN),
                )
                .on_hover_text(root.display().to_string());
                ui.separator();

                let rows = tree.visible_rows();
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, rows.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let width = ui.available_width();
                        for row in &rows[range] {
                            let entry = row.entry;
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click());
                            let is_selected = selected.as_deref() == Some(entry.path.as_path());
                            let is_open = open_file.as_deref() == Some(entry.path.as_path());
                            let fill = if is_selected {
                                FILER_ROW_CURSOR_ACTIVE
                            } else if resp.hovered() {
                                FILER_ROW_CURSOR_INACTIVE
                            } else {
                                Color32::TRANSPARENT
                            };
                            let painter = ui.painter();
                            painter.rect_filled(rect, CornerRadius::ZERO, fill);
                            let x = rect.min.x + 4.0 + indent * row.depth as f32;
                            if entry.is_dir {
                                // 閉じていれば「>」、開いていれば「v」の山形
                                let c = Pos2::new(x + indent * 0.4, rect.center().y);
                                let h = font.size * 0.22;
                                let pts = if row.expanded {
                                    vec![
                                        c + Vec2::new(-h * 1.4, -h * 0.7),
                                        c + Vec2::new(0.0, h * 0.7),
                                        c + Vec2::new(h * 1.4, -h * 0.7),
                                    ]
                                } else {
                                    vec![
                                        c + Vec2::new(-h * 0.7, -h * 1.4),
                                        c + Vec2::new(h * 0.7, 0.0),
                                        c + Vec2::new(-h * 0.7, h * 1.4),
                                    ]
                                };
                                painter.add(egui::Shape::line(
                                    pts,
                                    Stroke::new(1.3_f32, TEXT_DIM_CYAN),
                                ));
                            }
                            let color = if is_open {
                                TEXT_AMBER
                            } else if entry.is_dir {
                                TEXT_CYAN
                            } else {
                                TEXT_WHITE
                            };
                            painter.text(
                                Pos2::new(x + indent, rect.center().y),
                                Align2::LEFT_CENTER,
                                &entry.name,
                                font.clone(),
                                color,
                            );
                            if resp.clicked() {
                                let (shift, ctrl) =
                                    ui.input(|i| (i.modifiers.shift, i.modifiers.command));
                                action = Some(if ctrl {
                                    TreeAction::CopyPath(entry.path.clone())
                                } else if entry.is_dir {
                                    TreeAction::Toggle(entry.path.clone())
                                } else if shift && !opens_in_editor(&entry.path) {
                                    TreeAction::Launch(entry.path.clone())
                                } else {
                                    TreeAction::Open(entry.path.clone())
                                });
                            }
                        }
                    });
            });

        if let Some(action) = action {
            self.apply_tree_action(action);
        }
        if find_file && self.filer_modal.is_none() {
            self.filer_modal = Some(FilerModal::FindProjectFile(ProjectFileSearch::new(
                root, ctx,
            )));
        }
    }

    /// ツリーのファイルを OS の関連付けで実行し、成功したら「最近起動したファイル」に記録する。
    pub(super) fn project_launch_file(
        &mut self,
        path: &Path,
        launch: fn(&Path) -> Result<(), String>,
    ) {
        let name = file_name_or_path(path);
        match launch(path) {
            Ok(()) => {
                self.status_message = format!("実行しました: {name}");
                self.record_history(&[Visit::LaunchFile(path)]);
            }
            Err(e) => self.status_message = format!("実行できません: {name}（{e}）"),
        }
    }

    /// ツリーの項目のフルパス（Windows は `\\?\` を外す）をクリップボードへコピーする。
    pub(super) fn project_copy_path(&mut self, path: &Path) {
        #[cfg(windows)]
        let path = vz_platform::shell::plain_path(path);
        let text = path.to_string_lossy().into_owned();
        self.status_message = format!("パスをコピーしました: {text}");
        self.copy_to_clipboard(text);
    }

    fn apply_tree_action(&mut self, action: TreeAction) {
        let Some(tree) = self.cur_slot_mut().project.as_mut() else {
            return;
        };
        match action {
            TreeAction::Toggle(dir) => {
                tree.select(dir.clone());
                if let Err(e) = tree.toggle(&dir) {
                    self.status_message = format!("フォルダを開けません: {e}");
                }
            }
            TreeAction::Open(path) => {
                tree.select(path.clone());
                self.project_open_file(path);
            }
            TreeAction::Launch(path) => {
                tree.select(path.clone());
                self.project_launch_file(&path, vz_platform::shell::open_with_os);
            }
            TreeAction::CopyPath(path) => {
                tree.select(path.clone());
                self.project_copy_path(&path);
            }
            TreeAction::NewFile => {
                let dir = tree.current_dir();
                self.filer_modal = Some(FilerModal::NewFile {
                    dir,
                    input: String::new(),
                    just_opened: true,
                    project: true,
                });
            }
            TreeAction::NewDir => {
                let dir = tree.current_dir();
                self.filer_modal = Some(FilerModal::NewDir {
                    dir,
                    input: String::new(),
                    just_opened: true,
                    project: true,
                });
            }
            TreeAction::Refresh => {
                self.status_message = match tree.refresh() {
                    Ok(()) => "フォルダの一覧を読み直しました".to_string(),
                    Err(e) => format!("フォルダを読めません: {e}"),
                };
            }
            TreeAction::CollapseAll => tree.collapse_all(),
            TreeAction::ChangeRoot => self.choose_project_root(),
            TreeAction::FavoriteProjects => {
                if self.filer_modal.is_none() && self.pending_dialog.is_none() {
                    self.reload_history();
                    self.filer_modal = Some(FilerModal::FavoriteProjects {
                        selected: None,
                        open_failed: false,
                    });
                }
            }
        }
    }
}
