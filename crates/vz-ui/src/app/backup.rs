//! 異常終了に備えて、未保存の編集内容を定期的に設定フォルダーへ書く。
//! 記録の形式と復元は「状態の記録」（restore.rs）と同じ。

use super::*;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vz_config::session::backup::{self, Store};

/// 変更してから書くまでの時間。大きな文書では、書くのにかかった時間に応じて延ばす。
const MIN_DELAY: Duration = Duration::from_secs(10);
const MAX_DELAY: Duration = Duration::from_secs(300);

/// 本文の識別（バッファの中身の番号, 文書リビジョン）。
type Content = (usize, u64);

pub(super) struct AutoBackup {
    session_dir: PathBuf,
    /// 最初に書くときに作る
    store: Option<Store>,
    /// 書いた（書いている）未保存の本文
    written: Vec<Content>,
    /// ディスクに本文が残っているか
    stored: bool,
    /// `written` の本文のファイル。変わっていない本文は書き直さない
    files: Vec<(Content, PathBuf)>,
    next_file: usize,
    due: Option<Instant>,
    delay: Duration,
    /// 書き込み中のスレッド。本文の取り出しからかかった時間も返す
    job: Option<JoinHandle<(Duration, std::io::Result<()>)>>,
}

impl AutoBackup {
    pub(super) fn new(session_dir: PathBuf) -> Self {
        Self {
            session_dir,
            store: None,
            written: Vec::new(),
            stored: false,
            files: Vec::new(),
            next_file: 0,
            due: None,
            delay: MIN_DELAY,
            job: None,
        }
    }

    /// 次のフレームで書く（復元した直後は、元の記録がもう無い）。
    pub(super) fn write_soon(&mut self) {
        self.due = Some(Instant::now());
    }

    /// 書き込みの終わりを受け取る。`wait` なら終わるまで待つ。
    fn finish_job(&mut self, wait: bool) -> std::io::Result<()> {
        let Some(job) = self.job.take_if(|job| wait || job.is_finished()) else {
            return Ok(());
        };
        let (elapsed, result) = job.join().unwrap_or_else(|_| {
            let error = std::io::Error::other("書き込みが中断しました");
            (MIN_DELAY, Err(error))
        });
        self.delay = (elapsed * 20).clamp(MIN_DELAY, MAX_DELAY);
        if result.is_err() {
            // どこまで書けたか分からないので、次はすべて書き直す
            self.written.clear();
            self.files.clear();
        }
        result
    }
}

impl VzEditorApp {
    /// 未保存の編集が変わっていれば、しばらく後にまとめて書く（毎フレーム呼ぶ）。
    pub(super) fn poll_backup(&mut self, ctx: &egui::Context) {
        let Some(mut backup) = self.backup.take() else {
            return;
        };
        let result = backup.finish_job(false).and_then(|()| {
            let wait = self.advance_backup(&mut backup, Instant::now())?;
            if let Some(wait) = wait {
                ctx.request_repaint_after(wait);
            } else if backup.job.is_some() {
                // 書き終わったか（失敗したか）を見に来る
                ctx.request_repaint_after(Duration::from_secs(1));
            }
            Ok(())
        });
        if let Err(e) = result {
            backup.due = Some(Instant::now() + backup.delay);
            self.status_message = format!("自動バックアップに失敗しました: {e}");
        }
        self.backup = Some(backup);
    }

    /// 必要なら書き始める。次に呼んでほしいまでの時間を返す。
    fn advance_backup(
        &mut self,
        backup: &mut AutoBackup,
        now: Instant,
    ) -> std::io::Result<Option<Duration>> {
        let unsaved: Vec<Content> = self
            .buffers
            .iter()
            .filter(|slot| slot.buffer.dirty)
            .map(|slot| (slot.content_id, slot.buffer.revision))
            .collect();
        if unsaved.is_empty() {
            backup.due = None;
            if !backup.stored {
                return Ok(None);
            }
            if backup.job.is_some() {
                return Ok(Some(Duration::from_millis(100)));
            }
            if let Some(store) = &backup.store {
                store.clear()?;
            }
            backup.stored = false;
            backup.written.clear();
            backup.files.clear();
            return Ok(None);
        }
        if unsaved == backup.written {
            backup.due = None;
            return Ok(None);
        }
        let due = *backup.due.get_or_insert(now + backup.delay);
        if now < due {
            return Ok(Some(due - now));
        }
        if backup.job.is_some() {
            return Ok(Some(Duration::from_millis(100)));
        }
        // 巨大ファイルの保存・置換の間は本文を取り出せない
        if self
            .buffers
            .iter()
            .any(|slot| slot.huge.is_saving() || slot.huge.is_replacing())
        {
            backup.due = Some(now + backup.delay);
            return Ok(Some(backup.delay));
        }
        self.start_backup(backup, unsaved)?;
        Ok(None)
    }

    fn start_backup(
        &mut self,
        backup: &mut AutoBackup,
        unsaved: Vec<Content>,
    ) -> std::io::Result<()> {
        let started = Instant::now();
        let dir = match &backup.store {
            Some(store) => store.dir(),
            None => backup
                .store
                .insert(Store::create(&backup.session_dir)?)
                .dir(),
        }
        .to_path_buf();
        let mut new_files = Vec::new();
        let mut kept = Vec::new();
        let mut skipped = Vec::new();
        let entries = self.session_entries(&mut |idx| {
            let slot = &self.buffers[idx];
            let content = (slot.content_id, slot.buffer.revision);
            if let Some(file) = backup.files.iter().find(|(c, _)| *c == content) {
                kept.push(file.clone());
                return Ok(Some(file.1.clone()));
            }
            let bytes = if slot.buffer.is_huge() {
                match slot.buffer.huge_edits_bytes() {
                    Ok(bytes) => bytes,
                    // すべて置換の後などは編集内容だけを取り出せない。ほかのファイルは残す
                    Err(e) => {
                        skipped.push(format!("{}: {e}", slot.buffer.display_name()));
                        return Ok(None);
                    }
                }
            } else {
                let mut bytes = Vec::new();
                slot.buffer.write_text(&mut bytes)?;
                bytes
            };
            backup.next_file += 1;
            let path = dir.join(format!("backup-{}.txt", backup.next_file));
            new_files.push((path.clone(), bytes));
            kept.push((content, path.clone()));
            Ok(Some(path))
        })?;
        if !skipped.is_empty() {
            self.status_message = format!(
                "自動バックアップできないファイルがあります（保存してください）: {}",
                skipped.join(" / ")
            );
        }
        // 仮想デスクトップは取得に時間がかかることがあるので、位置だけを残す
        let window = SessionWindow {
            monitor: self.window_geometry.map(|geometry| session::MonitorState {
                geometry,
                name: None,
            }),
            desktop: None,
        };
        let thread = std::thread::Builder::new()
            .name("vz-backup".into())
            .spawn(move || {
                let result = backup::write(&dir, &new_files, &entries, &window);
                (started.elapsed(), result)
            })?;
        backup.job = Some(thread);
        backup.files = kept;
        backup.written = unsaved;
        backup.stored = true;
        backup.due = None;
        Ok(())
    }

    /// 終了処理。確認を経て閉じるときだけバックアップを消し、それ以外で未保存の編集があれば残す。
    pub(super) fn close_backup(&mut self) {
        let Some(mut backup) = self.backup.take() else {
            return;
        };
        let _ = backup.finish_job(true);
        if !self.allow_close && self.has_any_dirty_buffer() {
            return;
        }
        if let Some(store) = backup.store {
            // 消せなくても終了は続ける。残った分は次の起動で復元を尋ねる
            let _ = store.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::make_test_app;
    use super::*;

    fn app_with(session_dir: &Path, texts: &[&str]) -> VzEditorApp {
        let mut app = make_test_app();
        app.buffers = texts
            .iter()
            .map(|text| {
                let mut buf = TextBuffer::new();
                buf.insert_text(text);
                BufferSlot::new(buf)
            })
            .collect();
        app.backup = Some(AutoBackup::new(session_dir.to_path_buf()));
        app
    }

    /// 書く時刻まで進めて、書き終わるまで待つ。
    fn run_backup(app: &mut VzEditorApp) {
        let mut backup = app.backup.take().unwrap();
        let now = Instant::now();
        app.advance_backup(&mut backup, now).unwrap();
        app.advance_backup(&mut backup, now + MAX_DELAY).unwrap();
        backup.finish_job(true).unwrap();
        app.backup = Some(backup);
    }

    /// 終了処理をせずに終わる（ロックだけが外れる）。
    fn crash(app: VzEditorApp) {
        drop(app);
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unsaved_text_survives_a_crash() {
        let dir = test_dir("vz_backup_crash");
        let path = dir.join("a.txt");
        fs::write(&path, "disk").unwrap();
        let mut app = app_with(&dir, &["無題の文\r\n2 行目"]);
        let mut file = TextBuffer::from_file(&path).unwrap();
        file.insert_text("edit ");
        app.buffers.push(BufferSlot::new(file));
        run_backup(&mut app);
        // 変えていないタブの本文は書き直さない
        let untitled = app.backup.as_ref().unwrap().files[0].clone();
        app.buffers[1].buffer.insert_text("more ");
        run_backup(&mut app);
        assert_eq!(app.backup.as_ref().unwrap().files[0], untitled);
        assert_eq!(backup::collect_crashed(&dir), 0);
        crash(app);

        assert_eq!(backup::collect_crashed(&dir), 1);
        let mut restored = make_test_app();
        restored.restore_saved_state_from(&session::saved_dir(&dir));
        let texts: Vec<_> = restored
            .buffers
            .iter()
            .filter(|s| s.buffer.dirty)
            .map(|s| s.buffer.text_lines().join("/"))
            .collect();
        assert!(texts.contains(&"無題の文/2 行目".to_string()), "{texts:?}");
        assert!(texts.contains(&"edit more disk".to_string()), "{texts:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "disk");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backup_waits_and_disappears_when_everything_is_saved_or_closed() {
        let dir = test_dir("vz_backup_saved");
        let mut app = app_with(&dir, &["text"]);
        let mut backup = app.backup.take().unwrap();
        let now = Instant::now();
        // 変更の直後は書かない
        assert_eq!(
            app.advance_backup(&mut backup, now).unwrap(),
            Some(MIN_DELAY)
        );
        assert!(backup.store.is_none());
        app.backup = Some(backup);
        run_backup(&mut app);
        assert!(app.backup.as_ref().unwrap().stored);

        app.cur_buf_mut()
            .save_to_path(&dir.join("saved.txt"))
            .unwrap();
        run_backup(&mut app);
        assert!(!app.backup.as_ref().unwrap().stored);
        app.cur_buf_mut().insert_text("again");
        run_backup(&mut app);

        // 確認して閉じると残らない
        app.allow_close = true;
        app.close_backup();
        assert_eq!(fs::read_dir(dir.join("backup")).unwrap().count(), 0);
        assert_eq!(backup::collect_crashed(&dir), 0);

        // 確認を経ずに終わるときは残す
        let mut app = app_with(&dir, &["text"]);
        run_backup(&mut app);
        app.close_backup();
        assert_eq!(backup::collect_crashed(&dir), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
