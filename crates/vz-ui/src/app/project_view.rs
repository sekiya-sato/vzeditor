//! プロジェクトモード: タブの 1 つとして、左にフォルダツリー、右に 1 ファイルだけのエディターを出す。

use super::*;
use vz_core::project::ProjectTree;
use vz_platform::dialog::spawn_folder_dialog;

/// ツリーの操作（描画の後でまとめて実行する）。
enum TreeAction {
    Toggle(PathBuf),
    Open(PathBuf),
    NewFile,
    NewDir,
    Refresh,
    CollapseAll,
    ChangeRoot,
}

const TOOL_BUTTON_W: f32 = 26.0;
const TOOL_BUTTON_GAP: f32 = 2.0;
/// ツリーの幅の初期値と最小値: ツールバーのボタン 5 個が並ぶ幅（左右の余白 4 と枠線を含む）。
const PROJECT_PANEL_MIN_W: f32 = TOOL_BUTTON_W * 5.0 + TOOL_BUTTON_GAP * 4.0 + 10.0;

/// ツールバーのアイコン（絵文字はフォントで形が崩れるので線で描く）。
#[derive(Clone, Copy)]
enum ToolIcon {
    NewFile,
    NewDir,
    Refresh,
    CollapseAll,
    ChangeRoot,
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
    }
}

impl VzEditorApp {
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
    pub(super) fn open_project(&mut self, root: PathBuf) {
        let tree = match ProjectTree::new(root.clone()) {
            Ok(tree) => tree,
            Err(e) => {
                self.status_message = format!("フォルダを開けません: {} ({e})", root.display());
                return;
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
        // 別のタブで開いていれば、未保存ならそのタブへ切り替え、保存済みなら閉じてこちらで開く
        if let Some(other) = self.find_buffer_by_path(&path).filter(|&i| i != idx) {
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
        let Some(idx) = self.project_slot_idx() else {
            return;
        };
        match TextBuffer::from_file(&path) {
            Ok(buf) => {
                self.record_file_history(&path, buf.encoding);
                let old = &mut self.buffers[idx];
                let mut slot = BufferSlot::new(buf);
                slot.tab_id = old.tab_id;
                slot.project = old.project.take();
                *old = slot;
                self.active_buf = idx;
                self.mode = AppMode::Editor;
                self.prefix = PrefixKey::None;
                self.ime_preedit.clear();
                self.need_scroll_to_cursor = true;
                self.mark_md_scroll_dirty();
                self.status_message = format!("開きました: {}", path.display());
            }
            Err(e) => {
                self.status_message = format!("読み込みエラー: {e}");
            }
        }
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
                                action = Some(if entry.is_dir {
                                    TreeAction::Toggle(entry.path.clone())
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
        }
    }
}
