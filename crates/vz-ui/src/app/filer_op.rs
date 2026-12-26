//! ファイラーのコピー・移動・削除。別スレッドで動かし、進み具合と失敗した項目を画面に出す。

use super::*;
use std::collections::HashSet;
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use vz_core::filer::{copy_entry, delete_entry, move_entry};

/// これより早く終わる処理では、進み具合の画面を出さない
const QUICK: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub(super) enum FilerOp {
    /// `overwrite` は項目ごとの、同名を上書きしてよいか
    Transfer {
        is_move: bool,
        dst_dir: PathBuf,
        overwrite: Vec<bool>,
    },
    Delete,
}

impl FilerOp {
    fn name(&self) -> &'static str {
        match self {
            FilerOp::Transfer { is_move: true, .. } => "移動",
            FilerOp::Transfer { is_move: false, .. } => "コピー",
            FilerOp::Delete => "削除",
        }
    }

    fn run(&self, index: usize, path: &Path, cancel: &AtomicBool) -> io::Result<()> {
        match self {
            FilerOp::Transfer {
                is_move,
                dst_dir,
                overwrite,
            } => {
                let run = if *is_move { move_entry } else { copy_entry };
                run(path, dst_dir, overwrite[index], cancel).map(|_| ())
            }
            FilerOp::Delete => delete_entry(path),
        }
    }
}

#[derive(Debug)]
struct Item {
    name: String,
    path: PathBuf,
    /// 移動する項目を開いているバッファ（`buffers_under`）
    open: Vec<(usize, PathBuf)>,
    /// 終わっていなければ None
    result: Option<Result<(), String>>,
}

/// 実行中の処理。画面（`FilerModal::RunningOp`）に出している間、ほかの操作は受け付けない。
#[derive(Debug)]
pub(super) struct RunningOp {
    op: Arc<FilerOp>,
    items: Vec<Item>,
    cancel: Arc<AtomicBool>,
    results: Receiver<(usize, Result<(), String>)>,
}

impl RunningOp {
    fn start(op: FilerOp, items: Vec<Item>) -> Self {
        let op = Arc::new(op);
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, results) = mpsc::channel();
        let paths: Vec<PathBuf> = items.iter().map(|item| item.path.clone()).collect();
        let (job, stop) = (Arc::clone(&op), Arc::clone(&cancel));
        std::thread::spawn(move || {
            for (index, path) in paths.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let result = match job.run(index, path, &stop) {
                    // 中止した項目は「残り」として扱う
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => return,
                    result => result.map_err(|e| e.to_string()),
                };
                if sender.send((index, result)).is_err() {
                    return;
                }
            }
        });
        Self {
            op,
            items,
            cancel,
            results,
        }
    }

    /// 届いた結果を記録する。`until` まで待ち、すべて終わっていれば true。
    fn poll(&mut self, until: Instant) -> bool {
        loop {
            let wait = until.saturating_duration_since(Instant::now());
            match self.results.recv_timeout(wait) {
                Ok((index, result)) => self.items[index].result = Some(result),
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }
}

impl VzEditorApp {
    pub(super) fn is_filer_op_running(&self) -> bool {
        matches!(self.filer_modal, Some(FilerModal::RunningOp(_)))
    }

    /// 確認の済んだ処理を始める。すぐに終わらなければ、進み具合の画面を出す。
    pub(super) fn start_filer_op(&mut self, op: FilerOp, targets: &[FileEntry]) {
        let is_move = matches!(op, FilerOp::Transfer { is_move: true, .. });
        let items = targets
            .iter()
            .map(|entry| Item {
                name: entry.name.clone(),
                path: entry.path.clone(),
                open: if is_move {
                    self.buffers_under(&entry.path)
                } else {
                    Vec::new()
                },
                result: None,
            })
            .collect();
        let mut run = RunningOp::start(op, items);
        if run.poll(Instant::now() + QUICK) {
            self.finish_filer_op(&mut run);
        } else {
            self.filer_modal = Some(FilerModal::RunningOp(run));
        }
    }

    /// 進み具合の画面。続けて出すなら true を返す。
    pub(super) fn render_running_op(&mut self, ctx: &egui::Context, run: &mut RunningOp) -> bool {
        if run.poll(Instant::now()) {
            self.finish_filer_op(run);
            return false;
        }
        let name = run.op.name();
        let total = run.items.len();
        let done = run.items.iter().filter(|i| i.result.is_some()).count();
        let cancelling = run.cancel.load(Ordering::Relaxed);
        modal_window(ctx, format!("{name}中"), TEXT_CYAN).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    egui::RichText::new(format!("{done} / {total}件 完了"))
                        .font(FontId::monospace(14.0))
                        .color(TEXT_WHITE),
                );
            });
            if let Some(item) = run.items.iter().find(|i| i.result.is_none()) {
                let text = egui::RichText::new(&item.name)
                    .font(FontId::monospace(12.5))
                    .color(TEXT_AMBER);
                ui.add(egui::Label::new(text).truncate());
            }
            ui.add_space(10.0);
            if cancelling {
                ui.label("中止しています（処理中のファイルが終わるまで待ちます）");
            } else if ui.button("中止 (ESC)").clicked() || ui.input(|i| i.key_pressed(Key::Escape))
            {
                run.cancel.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint_after(QUICK);
        true
    }

    /// 後始末: パスの付け替え、終わった項目のマーク解除、一覧の更新、結果の表示。
    fn finish_filer_op(&mut self, run: &mut RunningOp) {
        let name = run.op.name();
        let cancelled = run.cancel.load(Ordering::Relaxed);
        let mut done = HashSet::new();
        let mut errors = Vec::new();
        let mut rest = 0;
        for item in &mut run.items {
            let ok = matches!(item.result, Some(Ok(())));
            if let FilerOp::Transfer { dst_dir, .. } = &*run.op {
                if let Some(file_name) = item.path.file_name() {
                    let open = std::mem::take(&mut item.open);
                    self.relocate_buffers(open, &item.path, &dst_dir.join(file_name), ok);
                }
            }
            match item.result.take() {
                Some(Ok(())) => {
                    done.insert(&item.path);
                }
                Some(Err(e)) => errors.push(format!("{}: {e}", item.name)),
                None if cancelled => rest += 1,
                None => errors.push(format!("{}: 処理が異常終了しました", item.name)),
            }
        }
        // 失敗・中止した項目はマークを残し、やり直せるようにする
        let marked = &mut self.filer.active_pane_mut().marked;
        marked.retain(|path| !done.contains(path));
        self.filer.refresh_both();

        self.status_message = if errors.is_empty() && rest == 0 {
            format!("{}件を{name}しました", done.len())
        } else {
            let mut text = format!("{name}: {}件完了", done.len());
            if !errors.is_empty() {
                text += &format!(" / {}件失敗", errors.len());
            }
            if rest > 0 {
                text += &format!(" / 中止（残り{rest}件）");
            }
            text
        };
        if !errors.is_empty() {
            self.filer_modal = Some(FilerModal::OpErrors {
                title: format!("{name}できなかった項目"),
                errors,
            });
        }
    }
}

/// できなかった項目の一覧。続けて出すなら true を返す。
pub(super) fn render_op_errors(ctx: &egui::Context, title: &str, errors: &[String]) -> bool {
    let mut close = false;
    modal_window(ctx, title, TEXT_AMBER).show(ctx, |ui| {
        ui.set_width((ctx.screen_rect().width() - 48.0).clamp(160.0, 600.0));
        egui::ScrollArea::vertical()
            .max_height(240.0)
            .show(ui, |ui| {
                for error in errors {
                    let text = egui::RichText::new(error)
                        .font(FontId::monospace(12.5))
                        .color(TEXT_WHITE);
                    ui.add(egui::Label::new(text).wrap());
                }
            });
        ui.add_space(10.0);
        close = ui.add(primary_button("閉じる (Enter / ESC)")).clicked()
            || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
    });
    !close
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::make_test_app;

    #[test]
    fn escape_cancels_and_the_window_stays_open_until_the_job_stops() {
        let dir = std::env::temp_dir().join(format!("vz_filer_cancel_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["a", "b"] {
            fs::write(dir.join(name), name).unwrap();
        }
        let mut app = make_test_app();
        app.mode = AppMode::Filer;
        app.filer.left.enter_dir(dir.clone()).unwrap();
        app.filer.left.move_down();
        for _ in 0..2 {
            app.filer.left.toggle_mark_and_advance();
        }
        let items = app.filer.left.target_entries().into_iter();
        let items = items.map(|entry| Item {
            name: entry.name,
            path: entry.path,
            open: Vec::new(),
            result: None,
        });
        let (sender, results) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        app.filer_modal = Some(FilerModal::RunningOp(RunningOp {
            op: Arc::new(FilerOp::Delete),
            items: items.collect(),
            cancel: Arc::clone(&cancel),
            results,
        }));

        // 1 件目が終わり、2 件目の途中で中止する
        sender.send((0, Ok(()))).unwrap();
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.events.push(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        });
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.events.push(egui::ViewportEvent::Close);
        let _ = ctx.run(input, |ctx| {
            app.handle_close_request(ctx);
            app.render_filer_modal(ctx);
        });
        assert!(cancel.load(Ordering::Relaxed));
        assert!(app.is_filer_op_running() && !app.allow_close);

        drop(sender);
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.render_filer_modal(ctx));
        assert!(app.filer_modal.is_none());
        assert_eq!(app.status_message, "削除: 1件完了 / 中止（残り1件）");
        assert_eq!(app.filer.left.marked.len(), 1);
        drop(app);
        fs::remove_dir_all(&dir).unwrap();
    }
}
