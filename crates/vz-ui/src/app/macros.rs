//! マクロ（Shift+Ctrl+M で記録開始 / 終了、Shift+Ctrl+L で実行、Ctrl+L で読み込み）。
//!
//! マクロは Rhai のスクリプト（vz-macro）。記録はエディター・ターミナル画面のキー操作・文字入力・
//! 切り取り / コピー / 貼り付けを集め、終了時にスクリプトにする。実行はスクリプトを別スレッドで動かし、
//! コマンドを毎フレーム `poll_running_macro` で処理する（`MacroHost`）。キーと同じ働きのコマンドは、
//! 同じ処理（`process_editor_events` / `process_terminal_events`）へキーとして流す。
//! 実行中は ESC だけを受け取って止める。1 回の実行（複数回実行は全体）は Undo 1 回で戻る。
//! ブラウザはページのキーを WebView が直接受け取るため記録できない。

use super::*;
use std::sync::mpsc;
use std::time::Duration;
use vz_macro::api::{self, DeferredReply, PendingReply, Value};
use vz_macro::lint::{self, Finding, Level};
use vz_macro::record::{self, Step};
use vz_macro::store::{self, MacroEdit, MacroList, MacroRecord};
use vz_macro::{Limits, MacroError, MacroHost, MacroRun};

/// 読み込みダイアログでマクロ名に使う幅（半角の桁数。全角は 2 桁）。
const MACRO_NAME_COLS: usize = 48;
pub(super) const MAX_MACRO_REPEATS: usize = 100;
/// 1 フレームでマクロのコマンドを処理する時間
const MACRO_FRAME_BUDGET: Duration = Duration::from_millis(8);
/// 実行を始めたフレームで待つ時間（すぐ終わるマクロは 1 フレームで終える）
const MACRO_START_BUDGET: Duration = Duration::from_millis(50);
/// 実行中の表示を出すまでの時間
const MACRO_BUSY_AFTER: Duration = Duration::from_millis(500);
const MACRO_ABORTED: &str = "別の画面・ダイアログへ移ったので、マクロを中断しました";

/// 記録する 1 操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MacroStep {
    Key {
        key: Key,
        modifiers: egui::Modifiers,
    },
    /// 入力した文字（IME の確定を含む）
    Text(String),
    Cut,
    Copy(egui::Modifiers),
    Paste(egui::Modifiers),
}

impl MacroStep {
    fn to_step(&self) -> Step {
        let ctrl = |m: &egui::Modifiers| m.ctrl || m.command;
        match self {
            MacroStep::Key { key, modifiers } => Step::Key(record::key_name(
                ctrl(modifiers),
                modifiers.shift,
                modifiers.alt,
                key.name(),
            )),
            MacroStep::Text(text) => Step::Text(text.clone()),
            MacroStep::Cut => Step::Key("Ctrl+X".to_owned()),
            // Ctrl+Shift+C はコピーしない（サクラでは C/C++ ヘッダを開く）
            MacroStep::Copy(m) => Step::Key(record::key_name(true, m.shift, false, "C")),
            // Ctrl+Shift+V は Markdown の表示切替、Shift+Ins は貼り付け
            MacroStep::Paste(m) => {
                Step::Key(record::key_name(true, ctrl(m) && m.shift, false, "V"))
            }
        }
    }
}

/// 記録した操作をスクリプトにする。
pub(super) fn steps_to_script(steps: &[MacroStep]) -> String {
    let steps: Vec<Step> = steps.iter().map(MacroStep::to_step).collect();
    record::to_script(&steps)
}

/// キーの文字列（`Ctrl+Shift+Home`）を、画面へ流すイベントにする。
/// 切り取り・コピー・貼り付けのキーは egui と同じくイベントにする。
fn key_event(text: &str, paste_text: impl FnOnce() -> String) -> Option<(Event, egui::Modifiers)> {
    let chord = record::parse_key(text)?;
    let key = Key::from_name(chord.key)?;
    let modifiers = egui::Modifiers {
        alt: chord.alt,
        ctrl: chord.ctrl,
        shift: chord.shift,
        mac_cmd: false,
        command: chord.ctrl,
    };
    let plain = !chord.ctrl && !chord.alt;
    let event = match (key, chord.ctrl, chord.shift, chord.alt) {
        (Key::X, true, false, false) => Event::Cut,
        (Key::Delete, false, true, false) => Event::Cut,
        (Key::C, true, _, false) | (Key::Insert, true, false, false) => Event::Copy,
        (Key::V, true, _, false) => Event::Paste(paste_text()),
        (Key::Insert, false, true, false) if plain => Event::Paste(paste_text()),
        _ => Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        },
    };
    Some((event, modifiers))
}

/// マクロのキー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MacroCommand {
    /// Shift+Ctrl+M
    ToggleRecord,
    /// Shift+Ctrl+L
    Run,
    /// Ctrl+L
    Load,
}

/// `with_load` が false（ターミナル）なら Ctrl+L はマクロに使わない。
pub(super) fn macro_key_command(
    key: Key,
    m: egui::Modifiers,
    with_load: bool,
) -> Option<MacroCommand> {
    if !(m.ctrl || m.command) || m.alt {
        return None;
    }
    match (key, m.shift) {
        (Key::M, true) => Some(MacroCommand::ToggleRecord),
        (Key::L, true) => Some(MacroCommand::Run),
        (Key::L, false) if with_load => Some(MacroCommand::Load),
        _ => None,
    }
}

/// マクロを記録・実行できる画面。
pub(super) fn macro_mode(mode: AppMode) -> bool {
    matches!(mode, AppMode::Editor | AppMode::Terminal)
}

/// 実行するマクロ（名前が空なら保存していない記録）。
#[derive(Debug, Clone, Default)]
pub(super) struct CurrentMacro {
    pub name: String,
    pub script: String,
}

/// 実行中のマクロ。
pub(super) struct RunningMacro {
    run: MacroRun,
    name: String,
    script: String,
    /// 始めた画面（別の画面へ移ったら止める）
    mode: AppMode,
    /// 操作しているタブの tab_id（マクロ自身の操作以外で変わったら止める）
    tab_id: usize,
    /// この回を含めて残りの実行回数
    remaining: usize,
    count: usize,
}

struct MacroDialog {
    text: String,
    confirm: bool,
    reply: DeferredReply,
    just_opened: bool,
}

#[derive(Default)]
pub(super) struct KeyMacro {
    /// 記録中の操作
    pub recording: Option<Vec<MacroStep>>,
    /// 記録を始めた画面（ほかの画面での操作は記録しない）
    pub recording_mode: Option<AppMode>,
    /// 記録を終えて保存を確認しているスクリプト
    pub pending_save: Option<String>,
    pub current: Option<CurrentMacro>,
    pub running: Option<RunningMacro>,
    dialog: Option<MacroDialog>,
    /// マクロのコマンドを処理している間（その操作は記録しない）
    pub playing: bool,
    /// 保存先（None ならファイルに保存しない。テスト用）
    pub file: Option<PathBuf>,
    /// 読み込みダイアログで表示する一覧
    pub list: MacroList,
    /// `list` を読んだ・書いたときの保存ファイルの状態（ほかの VZ での変更を見分ける）
    stamp: Option<MacroFileStamp>,
}

/// 保存ファイルと旧ファイルの（更新日時, サイズ）。
type MacroFileStamp = [Option<(std::time::SystemTime, u64)>; 2];

fn macro_file_stamp(file: &Path) -> MacroFileStamp {
    let stat = |path: &Path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    };
    [stat(file), stat(&store::legacy_path(file))]
}

impl KeyMacro {
    /// 起動時: 保存ファイル（無ければ旧 macros.ini から移行）の「実行するマクロ」を読み込む。
    pub(super) fn load(file: Option<PathBuf>) -> Self {
        let list = file
            .as_deref()
            .map(MacroList::load_from)
            .unwrap_or_default();
        let current = list.current_macro().map(current_from_record);
        let stamp = file.as_deref().map(macro_file_stamp);
        Self {
            current,
            file,
            list,
            stamp,
            ..Self::default()
        }
    }
}

/// 編集ダイアログの状態。
#[derive(Debug, Clone)]
pub(super) struct MacroEditor {
    /// 編集前の名前
    pub original: Option<String>,
    pub name: String,
    /// スクリプト
    pub text: String,
    /// 保存できなかった理由
    pub error: Option<String>,
    pub just_opened: bool,
    /// ヘルプ欄（F1）
    pub show_help: bool,
    pub help_filter: String,
    /// 「チェック」の結果と、そのときのスクリプト
    pub findings: Option<Vec<Finding>>,
    pub checked_text: String,
}

impl MacroEditor {
    fn new(original: Option<String>, name: String, text: String) -> Self {
        Self {
            original,
            name,
            text,
            error: None,
            just_opened: true,
            show_help: true,
            help_filter: String::new(),
            findings: None,
            checked_text: String::new(),
        }
    }
}

fn current_from_record(record: &MacroRecord) -> CurrentMacro {
    CurrentMacro {
        name: record.name.clone(),
        script: record.script.clone(),
    }
}

/// 名前付きのマクロの表示名。
fn macro_label(name: &str) -> String {
    if name.is_empty() {
        "マクロ".to_owned()
    } else {
        format!("マクロ「{name}」")
    }
}

impl VzEditorApp {
    /// マクロのコマンドを 1 つ実行する。
    fn macro_execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String> {
        let spec = api::command(id).ok_or_else(|| format!("コマンド {id} はありません"))?;
        if let Some(key) = spec.key {
            let times = if spec.has_count() {
                api::int_arg(args, 0).max(0)
            } else {
                1
            };
            for _ in 0..times {
                self.macro_key(key)?;
            }
            return Ok(Value::Unit);
        }
        match id {
            "input.key" => self.macro_key(api::str_arg(args, 0)).map(|()| Value::Unit),
            "edit.insert" => {
                let text = api::str_arg(args, 0);
                if self.mode == AppMode::Terminal {
                    self.process_terminal_events(
                        vec![Event::Text(text.to_owned())],
                        egui::Modifiers::NONE,
                    );
                } else if !text.is_empty() {
                    if self.view_mode_guard() {
                        return Err(self.status_message.clone());
                    }
                    self.select_mode = false;
                    self.type_text(text);
                    self.need_scroll_to_cursor = true;
                }
                Ok(Value::Unit)
            }
            "ui.message" => {
                self.status_message = api::str_arg(args, 0).to_owned();
                Ok(Value::Unit)
            }
            "search.replace_all" if self.view_mode_guard() => Err(self.status_message.clone()),
            "query.open_files" => Ok(vz_macro::buffer::open_files(
                self.buffers.iter().map(|slot| &slot.buffer),
            )),
            _ if self.mode != AppMode::Editor => {
                Err(format!("{} はエディター画面で使います", spec.method))
            }
            "file.switch" => {
                let found = vz_macro::buffer::find_buffer(
                    self.buffers.iter().map(|slot| &slot.buffer),
                    api::str_arg(args, 0),
                );
                if let Some(idx) = found {
                    self.select_mode = false;
                    self.switch_buffer_to(idx);
                }
                Ok(Value::Bool(found.is_some()))
            }
            "select.begin" => {
                self.cur_buf_mut().begin_selection_if_none();
                self.select_mode = true;
                Ok(Value::Unit)
            }
            "edit.delete_line" | "edit.duplicate_line" => {
                if self.view_mode_guard() {
                    return Err(self.status_message.clone());
                }
                if id == "edit.delete_line" {
                    self.cur_buf_mut().delete_current_line();
                } else {
                    self.sakura_duplicate_line();
                }
                self.need_scroll_to_cursor = true;
                Ok(Value::Unit)
            }
            _ => {
                if id == "select.clear" {
                    self.select_mode = false;
                }
                let result = vz_macro::buffer::buffer_command(self.cur_buf_mut(), id, args)
                    .unwrap_or_else(|| Err(format!("{} はここでは使えません", spec.method)));
                self.need_scroll_to_cursor = true;
                result
            }
        }
    }

    pub(super) fn is_recording_macro(&self) -> bool {
        self.key_macro.recording.is_some()
    }

    pub(super) fn is_running_macro(&self) -> bool {
        self.key_macro.running.is_some()
    }

    /// マクロの操作として処理しているところか。
    pub(super) fn is_playing_macro(&self) -> bool {
        self.key_macro.playing
    }

    /// ダイアログ・メニューなどが開いていて、マクロを続けられない。
    fn macro_blocked(&self) -> bool {
        self.filer_modal.is_some()
            || self.pending_dialog.is_some()
            || self.inline_prompt.is_some()
            || self.search.is_open()
            || self.show_about
            || self.open_menu.is_some()
    }

    /// キーを今の画面へ流す。
    fn macro_key(&mut self, text: &str) -> Result<(), String> {
        let (event, modifiers) = key_event(text, || {
            // マクロ内でコピーした文字列は、まだ OS のクリップボードに書き出していない
            self.clipboard_out
                .clone()
                .unwrap_or_else(|| self.clipboard_text())
        })
        .ok_or_else(|| format!("キー {text} を読めません"))?;
        if self.mode == AppMode::Terminal {
            self.process_terminal_events(vec![event], modifiers);
        } else {
            self.process_editor_events(vec![event], modifiers);
        }
        Ok(())
    }

    /// 記録中なら操作を加える（実行中の操作は記録しない）。
    pub(super) fn record_macro_step(&mut self, step: MacroStep) {
        if self.key_macro.playing || self.key_macro.recording_mode != Some(self.mode) {
            return;
        }
        if let Some(steps) = &mut self.key_macro.recording {
            steps.push(step);
        }
    }

    pub(super) fn run_macro_command(&mut self, command: MacroCommand) {
        match command {
            MacroCommand::ToggleRecord => self.toggle_macro_recording(),
            MacroCommand::Run => self.run_current_macro(),
            MacroCommand::Load => self.open_macro_list(),
        }
    }

    pub(super) fn toggle_macro_recording(&mut self) {
        if self.key_macro.playing || self.is_running_macro() {
            return;
        }
        let Some(steps) = self.key_macro.recording.take() else {
            if !macro_mode(self.mode) {
                self.status_message = "マクロはエディター・ターミナル画面で記録します".to_string();
                return;
            }
            self.key_macro.recording = Some(Vec::new());
            self.key_macro.recording_mode = Some(self.mode);
            self.status_message = "マクロの記録を開始しました（Shift+Ctrl+M で終了）".to_string();
            return;
        };
        if steps.is_empty() {
            self.status_message = "記録した操作が無いので、マクロの記録を終了しました".to_string();
            return;
        }
        let script = steps_to_script(&steps);
        // 保存しなくても、この記録を実行するマクロにする
        self.key_macro.current = Some(CurrentMacro {
            name: String::new(),
            script: script.clone(),
        });
        self.key_macro.pending_save = Some(script);
        self.filer_modal = Some(FilerModal::SaveMacro {
            input: String::new(),
            just_opened: true,
        });
    }

    /// 記録終了のダイアログで名前を付けて保存する。
    pub(super) fn save_recorded_macro(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.status_message = "マクロの名前を入力してください".to_string();
            return false;
        }
        let Some(script) = self.key_macro.pending_save.take() else {
            return true;
        };
        let record = MacroRecord {
            name: name.to_owned(),
            recorded_at: store::now_label(),
            lang: store::LANG_RHAI.to_owned(),
            script,
        };
        if let Err(error) = self.update_macro_list(MacroEdit::Save(&record)) {
            self.key_macro.pending_save = Some(record.script);
            self.status_message = error;
            return false;
        }
        self.key_macro.current = Some(current_from_record(&record));
        self.status_message = format!("マクロ「{name}」を保存しました（Shift+Ctrl+L で実行）");
        true
    }

    pub(super) fn discard_recorded_macro(&mut self) {
        self.key_macro.pending_save = None;
        self.status_message =
            "マクロを保存せずに終了しました（Shift+Ctrl+L で実行できます）".to_string();
    }

    fn update_macro_list(&mut self, edit: MacroEdit) -> Result<(), String> {
        match &self.key_macro.file {
            Some(file) => {
                self.key_macro.list = MacroList::update(file, edit)
                    .map_err(|e| format!("マクロを保存できません: {e}"))?;
                self.key_macro.stamp = Some(macro_file_stamp(file));
            }
            None => self.key_macro.list.apply(edit),
        }
        Ok(())
    }

    /// ほかの VZ で保存ファイルが変わっていたら一覧を読み直し、実行するマクロも最新の内容にする。
    fn reload_changed_macros(&mut self) {
        let Some(file) = &self.key_macro.file else {
            return;
        };
        let stamp = macro_file_stamp(file);
        if self.key_macro.stamp == Some(stamp) {
            return;
        }
        self.key_macro.list = MacroList::load_from(file);
        // 読み込みで旧ファイルを取り込んで書き戻すこともあるので、読んだ後の状態を覚える
        self.key_macro.stamp = Some(macro_file_stamp(file));
        // 名前の無い記録はそのまま。一覧から消えていたら（名前の変更・削除）、一覧の「実行するマクロ」に従う
        let Some(name) = self
            .key_macro
            .current
            .as_ref()
            .map(|c| c.name.as_str())
            .filter(|name| !name.is_empty())
        else {
            return;
        };
        let list = &self.key_macro.list;
        let record = list.get(name).or_else(|| list.current_macro());
        self.key_macro.current = record.map(current_from_record);
    }

    pub(super) fn run_current_macro(&mut self) {
        self.run_current_macro_times(1);
    }

    fn run_current_macro_times(&mut self, count: usize) {
        if self.is_recording_macro() {
            self.status_message = "マクロの記録中は実行できません".to_string();
            return;
        }
        let Some(current) = self.key_macro.current.clone() else {
            self.status_message =
                "実行するマクロがありません（Shift+Ctrl+M で記録、Ctrl+L で読み込み）".to_string();
            return;
        };
        self.start_macro(current.name, current.script, count);
    }

    /// 実行を始める。すぐ終わるマクロはこの中で終える。
    fn start_macro(&mut self, name: String, script: String, count: usize) {
        if self.is_running_macro() || self.key_macro.playing {
            return;
        }
        if !macro_mode(self.mode) {
            self.status_message = "マクロはエディター・ターミナル画面で実行します".to_string();
            return;
        }
        // 開いている文書は、それぞれ Undo 1 回で実行前に戻せるようにする
        for slot in &mut self.buffers {
            slot.buffer.begin_undo_group();
        }
        self.status_message.clear();
        self.key_macro.running = Some(RunningMacro {
            run: MacroRun::start(script.clone(), Limits::default()),
            name,
            script,
            mode: self.mode,
            tab_id: self.cur_slot().tab_id,
            remaining: count,
            count,
        });
        self.poll_macro(MACRO_START_BUDGET);
    }

    /// 毎フレーム: 実行中のマクロを進める。ESC で止める。
    pub(super) fn poll_running_macro(&mut self, ctx: &egui::Context) {
        let Some(running) = &self.key_macro.running else {
            return;
        };
        if self.macro_dialog_open() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            running.run.stop();
            self.cancel_macro_finds();
        }
        if self.poll_macro(MACRO_FRAME_BUDGET) {
            if self.macro_dialog_open() {
                ctx.request_repaint();
                return;
            }
            if let Some(running) = &self.key_macro.running {
                if running.run.elapsed() >= MACRO_BUSY_AFTER && !running.run.is_stopping() {
                    self.status_message = format!(
                        "{}を実行しています（ESC で停止）",
                        macro_label(&running.name)
                    );
                }
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn macro_dialog_open(&self) -> bool {
        self.key_macro.dialog.is_some()
    }

    pub(super) fn render_macro_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.key_macro.dialog else {
            return;
        };
        // マクロ一覧で実行に使った Enter を、新しいダイアログで受け取らない。
        let ready = !std::mem::take(&mut dialog.just_opened);
        let (accept, cancel) = ctx.input_mut(|input| {
            let mut accept = false;
            let mut cancel = false;
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
                    return true;
                }
                match key {
                    Key::Enter if !modifiers.shift => {
                        accept |= ready && !repeat;
                        // フォーカス中のボタンは Enter で操作できる。
                        ready && !repeat
                    }
                    Key::Y if dialog.confirm => {
                        accept |= ready && !repeat;
                        false
                    }
                    Key::N if dialog.confirm => {
                        cancel |= ready && !repeat;
                        false
                    }
                    Key::Escape if !modifiers.shift => {
                        cancel |= ready && !repeat;
                        false
                    }
                    _ => true,
                }
            });
            (accept, cancel)
        });
        let reply = egui::Modal::new(egui::Id::new("macro_dialog"))
            .frame(dialog_frame(&ctx.style(), TEXT_CYAN))
            .show(ctx, |ui| {
                dialog_style(ui.style_mut());
                ui.set_width((ctx.screen_rect().width() - 48.0).clamp(160.0, 420.0));
                ui.heading(if dialog.confirm { "確認" } else { "通知" });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 130.0).max(80.0))
                    .show(ui, |ui| ui.label(&dialog.text));
                if dialog.confirm {
                    ui.horizontal(|ui| {
                        let continued = ui.button("継続 (Enter / Y)").clicked();
                        let cancelled = ui.button("中止 (N / Esc)").clicked();
                        if cancel || cancelled {
                            Some(false)
                        } else if accept || continued {
                            Some(true)
                        } else {
                            None
                        }
                    })
                    .inner
                } else {
                    (ui.button("OK (Enter / Esc)").clicked() || accept || cancel).then_some(true)
                }
            })
            .inner;
        if let Some(continued) = reply {
            self.answer_macro_dialog(continued);
            ctx.request_repaint();
        }
    }

    fn answer_macro_dialog(&mut self, continued: bool) {
        if let Some(dialog) = self.key_macro.dialog.take() {
            let reply = if dialog.confirm {
                Value::Bool(continued)
            } else {
                Value::Unit
            };
            let _ = dialog.reply.send(Ok(reply));
        }
    }

    /// `budget` の間マクロを進める。まだ実行中なら true。
    pub(super) fn poll_macro(&mut self, budget: Duration) -> bool {
        let Some(mut running) = self.key_macro.running.take() else {
            return false;
        };
        self.key_macro.playing = true;
        let mode = running.mode;
        let result = running.run.poll(
            &mut RunningHost {
                app: self,
                mode,
                tab_id: &mut running.tab_id,
            },
            budget,
        );
        self.key_macro.playing = false;
        match result {
            None => {
                self.key_macro.running = Some(running);
                true
            }
            Some(result) => self.finish_macro_round(running, result),
        }
    }

    /// 1 回分が終わった。残りがあれば次の回を始める。まだ実行中なら true。
    fn finish_macro_round(
        &mut self,
        mut running: RunningMacro,
        result: Result<(), MacroError>,
    ) -> bool {
        self.key_macro.dialog = None;
        let blocked = self.mode != running.mode || self.macro_blocked();
        let result = match result {
            Ok(()) if blocked && running.remaining > 1 => Err(MACRO_ABORTED.to_owned()),
            Ok(()) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if result.is_ok() && running.remaining > 1 {
            running.remaining -= 1;
            running.run = MacroRun::start(running.script.clone(), Limits::default());
            self.key_macro.running = Some(running);
            return true;
        }
        for slot in &mut self.buffers {
            slot.buffer.end_undo_group();
        }
        let label = macro_label(&running.name);
        match result {
            Ok(()) if self.status_message.is_empty() => {
                self.status_message = if running.count > 1 {
                    format!("{label}を {} 回実行しました", running.count)
                } else {
                    format!("{label}を実行しました")
                };
            }
            Ok(()) => {}
            Err(error) => {
                let done = running.count - running.remaining;
                let round = if running.count > 1 {
                    format!("（{} 回目）", done + 1)
                } else {
                    String::new()
                };
                self.status_message =
                    format!("{label}を中断しました{round}: {error}（Ctrl+Z で実行前に戻せます）");
            }
        }
        false
    }

    /// ターミナル画面: マクロのキー（Shift+Ctrl+M / L）を取り除いて実行し、残りを記録する。
    pub(super) fn take_terminal_macro_events(
        &mut self,
        events: &mut Vec<Event>,
        modifiers_now: egui::Modifiers,
    ) {
        let mut commands = Vec::new();
        events.retain(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat,
                ..
            } => match macro_key_command(*key, *modifiers, false) {
                Some(command) => {
                    if !repeat {
                        commands.push(command);
                    }
                    false
                }
                None => true,
            },
            _ => true,
        });
        if self.is_recording_macro() {
            let idle = self.ime_preedit.is_empty();
            for event in events.iter() {
                let step = match event {
                    Event::Text(text) if idle && !modifiers_now.alt => {
                        MacroStep::Text(text.clone())
                    }
                    Event::Ime(ImeEvent::Commit(text)) => MacroStep::Text(text.clone()),
                    Event::Paste(_) => MacroStep::Paste(modifiers_now),
                    Event::Copy => MacroStep::Copy(modifiers_now),
                    Event::Cut => MacroStep::Cut,
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if idle => MacroStep::Key {
                        key: *key,
                        modifiers: *modifiers,
                    },
                    _ => continue,
                };
                self.record_macro_step(step);
            }
        }
        for command in commands {
            if !self.key_macro.playing {
                self.run_macro_command(command);
            }
        }
    }

    /// Ctrl+L: 保存したマクロの一覧を開く。
    pub(super) fn open_macro_list(&mut self) {
        if self.is_recording_macro() {
            self.status_message = "マクロの記録中は読み込めません".to_string();
            return;
        }
        if self.is_running_macro() {
            return;
        }
        self.reload_changed_macros();
        let selected = self
            .key_macro
            .list
            .current
            .as_deref()
            .and_then(|name| {
                self.key_macro
                    .list
                    .macros
                    .iter()
                    .position(|m| m.name == name)
            })
            .unwrap_or(0);
        self.filer_modal = Some(FilerModal::LoadMacro { selected });
    }

    /// 一覧で選んだマクロを読み込んで実行する。
    pub(super) fn load_and_run_macro(&mut self, idx: usize, count: usize) {
        if !(1..=MAX_MACRO_REPEATS).contains(&count) || (count > 1 && self.mode != AppMode::Editor)
        {
            return;
        }
        let Some(record) = self.key_macro.list.macros.get(idx).cloned() else {
            return;
        };
        if let Err(error) = self.update_macro_list(MacroEdit::Select(&record.name)) {
            self.status_message = error;
            return;
        }
        self.key_macro.current = Some(current_from_record(&record));
        self.run_current_macro_times(count);
    }

    pub(super) fn remove_saved_macro(&mut self, idx: usize) {
        let Some(name) = self.key_macro.list.macros.get(idx).map(|m| m.name.clone()) else {
            return;
        };
        if let Err(error) = self.update_macro_list(MacroEdit::Remove(&name)) {
            self.status_message = error;
            return;
        }
        if self
            .key_macro
            .current
            .as_ref()
            .is_some_and(|c| c.name == name)
        {
            self.key_macro.current = None;
        }
        self.status_message = format!("マクロ「{name}」を削除しました");
    }

    /// 一覧の `idx` 番目を編集するダイアログを開く。
    pub(super) fn open_macro_editor(&mut self, idx: usize) {
        let Some(record) = self.key_macro.list.macros.get(idx) else {
            return;
        };
        let editor = MacroEditor::new(
            Some(record.name.clone()),
            record.name.clone(),
            record.script.clone(),
        );
        self.filer_modal = Some(FilerModal::EditMacro(editor));
    }

    pub(super) fn open_new_macro_editor(&mut self) {
        let editor = MacroEditor::new(None, String::new(), String::new());
        self.filer_modal = Some(FilerModal::EditMacro(editor));
    }

    /// 編集したマクロを保存する。保存できなければ理由を返す。
    pub(super) fn save_edited_macro(&mut self, editor: &MacroEditor) -> Result<(), String> {
        let name = editor.name.trim();
        if name.is_empty() {
            return Err("マクロの名前を入力してください".to_owned());
        }
        if editor.original.as_deref() != Some(name) && self.key_macro.list.get(name).is_some() {
            return Err(format!("「{name}」という名前のマクロは既にあります"));
        }
        if editor.text.trim().is_empty() {
            return Err("スクリプトを入力してください".to_owned());
        }
        let script = editor.text.replace("\r\n", "\n");
        vz_macro::check(&script).map_err(|e| e.to_string())?;
        let record = MacroRecord {
            name: name.to_owned(),
            recorded_at: store::now_label(),
            lang: store::LANG_RHAI.to_owned(),
            script,
        };
        let old = editor.original.as_deref().unwrap_or_default();
        // 一覧で選択中（*）のマクロか、実行するマクロを編集したら、実行するマクロを編集後の内容にする
        let selected = !old.is_empty()
            && (self.key_macro.list.current.as_deref() == Some(old)
                || self
                    .key_macro
                    .current
                    .as_ref()
                    .is_some_and(|c| c.name == old));
        self.update_macro_list(MacroEdit::Replace {
            old,
            record: &record,
        })?;
        if selected {
            self.key_macro.current = Some(current_from_record(&record));
        }
        self.status_message = format!("マクロ「{name}」を保存しました");
        Ok(())
    }

    /// 「チェック」: 構文・書き方を調べ、今の文書の写しで試しに実行する（本物の文書は変えない）。
    pub(super) fn check_edited_macro(&self, editor: &mut MacroEditor) {
        let script = editor.text.replace("\r\n", "\n");
        let buf = self.cur_buf();
        let (lines, cursor) = if buf.is_huge() || self.mode != AppMode::Editor {
            (Vec::new(), (0, 0))
        } else {
            let lines = buf.text_lines().iter().map(|l| l.to_string()).collect();
            (lines, buf.cursor_pos())
        };
        let mut findings = lint::check_script(&script, lines, cursor);
        if buf.is_huge() {
            findings.push(Finding {
                level: Level::Info,
                line: None,
                message: "巨大ファイルでは、空の文書で試しに実行しました".to_owned(),
            });
        }
        editor.checked_text = editor.text.clone();
        editor.findings = Some(findings);
    }

    /// 編集を終えて、読み込みダイアログへ戻る（`name` のマクロを選ぶ）。
    fn back_to_macro_list(&mut self, name: &str) {
        let list = &self.key_macro.list.macros;
        let selected = list.iter().position(|m| m.name == name).unwrap_or(0);
        self.filer_modal = Some(FilerModal::LoadMacro { selected });
    }

    /// 編集ダイアログ（Ctrl+Enter で保存、ESC で取り消し、F1 でヘルプ）。開いたままなら true。
    pub(super) fn render_macro_edit_modal(
        &mut self,
        ctx: &egui::Context,
        editor: &mut MacroEditor,
    ) -> bool {
        let (mut save, mut cancel, help) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, Key::Enter),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
                i.consume_key(egui::Modifiers::NONE, Key::F1),
            )
        });
        if help {
            editor.show_help = !editor.show_help;
        }
        let title = if editor.original.is_some() {
            "マクロの編集"
        } else {
            "マクロの新規作成"
        };
        let script_id = egui::Id::new("vz_macro_script");
        let mut snippet: Option<&'static str> = None;
        let mut check = false;
        modal_window(ctx, title, TEXT_CYAN).show(ctx, |ui| {
            let font = FontId::monospace(13.0);
            let cell = cell_width(ui, &font);
            let caption = |ui: &mut egui::Ui, text: &str| {
                ui.label(
                    egui::RichText::new(text)
                        .font(FontId::monospace(12.5))
                        .color(TEXT_DIM_CYAN),
                );
            };
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((cell * 64.0).max(440.0));
                    caption(ui, "名前");
                    let name = ui.add(
                        egui::TextEdit::singleline(&mut editor.name)
                            .font(FontId::monospace(14.0))
                            .desired_width(f32::INFINITY),
                    );
                    if editor.just_opened {
                        name.request_focus();
                        editor.just_opened = false;
                    }
                    ui.add_space(6.0);
                    caption(ui, "スクリプト（Rhai）");
                    egui::ScrollArea::both()
                        .id_salt("vz_macro_script_scroll")
                        .max_height(360.0)
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                // 行番号（エラーの行を探しやすくする）
                                let lines = editor.text.split('\n').count().max(1);
                                let numbers: Vec<String> =
                                    (1..=lines).map(|n| format!("{n:>3}")).collect();
                                ui.label(
                                    egui::RichText::new(numbers.join("\n"))
                                        .font(font.clone())
                                        .color(TEXT_DIM_CYAN),
                                );
                                ui.add(
                                    egui::TextEdit::multiline(&mut editor.text)
                                        .id(script_id)
                                        .font(font.clone())
                                        .code_editor()
                                        .desired_rows(16)
                                        .desired_width(cell * 58.0),
                                );
                            });
                        });
                    ui.add_space(4.0);
                    for line in [
                        "例: editor.move_home(); editor.insert(\"// \"); editor.move_down();",
                        "F1: ヘルプの表示 / 非表示（一覧をクリックするとカーソル位置に例を入れます）",
                        "チェック: 文法と動作を調べ、不具合を起こしそうな所を警告します",
                        "実行中は ESC で停止。実行した変更は Ctrl+Z 1 回で戻せます",
                    ] {
                        caption(ui, line);
                    }
                    if let Some(findings) = &editor.findings {
                        ui.add_space(4.0);
                        render_findings(ui, findings, editor.checked_text != editor.text);
                    }
                    if let Some(error) = &editor.error {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(error)
                                .font(FontId::monospace(13.0))
                                .color(TEXT_AMBER),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button("チェック")
                            .on_hover_text("文法と動作を調べます（今の文書の写しで試しに実行。文書は変わりません）")
                            .clicked()
                        {
                            check = true;
                        }
                        if ui.add(primary_button("保存 (Ctrl+Enter)")).clicked() {
                            save = true;
                        }
                        if ui.button("キャンセル (ESC)").clicked() {
                            cancel = true;
                        }
                        let label = if editor.show_help {
                            "ヘルプを隠す (F1)"
                        } else {
                            "ヘルプ (F1)"
                        };
                        if ui.button(label).clicked() {
                            editor.show_help = !editor.show_help;
                        }
                    });
                });
                if editor.show_help {
                    ui.separator();
                    snippet = render_macro_help(ui, &mut editor.help_filter, cell);
                }
            });
        });
        if let Some(snippet) = snippet {
            insert_at_cursor(ctx, script_id, &mut editor.text, snippet);
        }
        if check {
            self.check_edited_macro(editor);
        }
        if save {
            return match self.save_edited_macro(editor) {
                Ok(()) => {
                    self.back_to_macro_list(editor.name.trim());
                    false
                }
                Err(e) => {
                    editor.error = Some(e);
                    true
                }
            };
        }
        if cancel {
            self.back_to_macro_list(editor.original.as_deref().unwrap_or_default());
            return false;
        }
        true
    }

    /// 読み込みダイアログ（↑↓ で選択、Enter で実行、F2 で編集、Delete で削除、ESC で閉じる）。開いたままなら true。
    pub(super) fn render_macro_list_modal(
        &mut self,
        ctx: &egui::Context,
        selected: &mut usize,
    ) -> bool {
        let count = self.key_macro.list.macros.len();
        *selected = (*selected).min(count.saturating_sub(1));
        let mut run: Option<usize> = None;
        let mut remove: Option<usize> = None;
        let mut edit: Option<usize> = None;
        let mut repeat = false;
        let mut create = false;
        let mut close = false;
        ctx.input(|i| {
            if i.key_pressed(Key::ArrowUp) {
                *selected = selected.saturating_sub(1);
            }
            if i.key_pressed(Key::ArrowDown) {
                *selected = (*selected + 1).min(count.saturating_sub(1));
            }
            if count > 0 && i.key_pressed(Key::Enter) {
                run = Some(*selected);
            }
            if count > 0 && i.key_pressed(Key::Delete) {
                remove = Some(*selected);
            }
            if count > 0 && i.key_pressed(Key::F2) {
                edit = Some(*selected);
            }
            if i.key_pressed(Key::Escape) {
                close = true;
            }
        });
        modal_window(ctx, "マクロの読み込み (Ctrl+L)", TEXT_CYAN).show(ctx, |ui| {
            // 印・名前（半角 MACRO_NAME_COLS 桁、全角は 2 桁）・記録日時の位置をそろえる
            let font = FontId::monospace(13.0);
            let cell = cell_width(ui, &font);
            let row_h = ui.fonts(|f| f.row_height(&font)) + 6.0;
            let date_x = cell * (2 + MACRO_NAME_COLS + 2) as f32;
            let row_w = date_x + cell * 16.0 + 8.0;
            ui.set_min_width(row_w.max(440.0));
            ui.label(
                egui::RichText::new(if count == 0 {
                    "保存したマクロがありません"
                } else {
                    "選んだマクロを読み込んで実行します"
                })
                .font(FontId::monospace(12.5))
                .color(TEXT_DIM_CYAN),
            );
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for (idx, m) in self.key_macro.list.macros.iter().enumerate() {
                        let current = self.key_macro.list.current.as_deref() == Some(&m.name);
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(row_w, row_h), Sense::click());
                        let painter = ui.painter_at(rect);
                        if idx == *selected {
                            let sel = ui.visuals().selection;
                            painter.rect(
                                rect,
                                CornerRadius::same(2),
                                sel.bg_fill,
                                sel.stroke,
                                StrokeKind::Inside,
                            );
                        } else if resp.hovered() {
                            let fill = ui.visuals().widgets.hovered.weak_bg_fill;
                            painter.rect_filled(rect, CornerRadius::same(2), fill);
                        }
                        let x = rect.min.x + 4.0;
                        let y = rect.center().y;
                        let name = truncate_display_right(&m.name, MACRO_NAME_COLS);
                        let mark = if current { "*" } else { " " };
                        // 名前は日付の手前で切る（全角の字形が 2 桁より広いフォントでも重ねない）
                        let mut name_clip = rect;
                        name_clip.max.x = x + date_x - cell;
                        let cols = [
                            (0.0, mark, rect),
                            (cell * 2.0, name.as_ref(), name_clip),
                            (date_x, m.recorded_at.as_str(), rect),
                        ];
                        for (dx, text, clip) in cols {
                            painter.with_clip_rect(clip).text(
                                Pos2::new(x + dx, y),
                                Align2::LEFT_CENTER,
                                text,
                                font.clone(),
                                TEXT_WHITE,
                            );
                        }
                        let resp = resp.on_hover_text(&m.name);
                        if resp.clicked() {
                            *selected = idx;
                        }
                        if resp.double_clicked() {
                            run = Some(idx);
                        }
                    }
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(count > 0, primary_button("実行 (Enter)"))
                    .clicked()
                {
                    run = Some(*selected);
                }
                if self.mode == AppMode::Editor
                    && ui
                        .add_enabled(count > 0, egui::Button::new("複数回実行…"))
                        .clicked()
                {
                    repeat = true;
                }
                if ui.button("新規作成…").clicked() {
                    create = true;
                }
                if ui
                    .add_enabled(count > 0, egui::Button::new("編集 (F2)"))
                    .clicked()
                {
                    edit = Some(*selected);
                }
                if ui
                    .add_enabled(count > 0, egui::Button::new("削除 (Delete)"))
                    .clicked()
                {
                    remove = Some(*selected);
                }
                if ui.button("閉じる (ESC)").clicked() {
                    close = true;
                }
            });
        });
        if close {
            return false;
        }
        if create {
            self.open_new_macro_editor();
            return false;
        }
        if repeat {
            self.filer_modal = Some(FilerModal::RepeatMacro {
                selected: *selected,
                input: String::new(),
                just_opened: true,
                invalid: false,
            });
            return false;
        }
        if let Some(idx) = edit {
            self.open_macro_editor(idx);
            return false;
        }
        if let Some(idx) = remove {
            self.remove_saved_macro(idx);
            return true;
        }
        if let Some(idx) = run {
            // ダイアログを閉じてから実行する（開いたままだと実行がすぐ止まる）
            self.filer_modal = None;
            self.load_and_run_macro(idx, 1);
            return false;
        }
        true
    }
}

/// `poll` 中の本体。始めた画面から移った・ダイアログが開いたら、以後のコマンドを断る。
struct RunningHost<'a> {
    app: &'a mut VzEditorApp,
    mode: AppMode,
    tab_id: &'a mut usize,
}

impl RunningHost<'_> {
    /// 始めた画面から移った・ダイアログが開いた・利用者がタブを替えたので続けられない。
    fn interrupted(&self) -> bool {
        self.app.mode != self.mode
            || self.app.macro_blocked()
            || (self.mode == AppMode::Editor && self.app.cur_slot().tab_id != *self.tab_id)
    }
}

impl MacroHost for RunningHost<'_> {
    fn execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String> {
        if self.interrupted() {
            return Err(MACRO_ABORTED.to_owned());
        }
        let result = self.app.macro_execute(id, args);
        *self.tab_id = self.app.cur_slot().tab_id;
        result
    }

    fn message(&mut self, text: &str) {
        self.app.status_message = text.to_owned();
    }

    fn defer(&mut self, id: &str, args: &[Value]) -> Result<Option<PendingReply>, String> {
        if !matches!(id, "search.find_clipboard" | "ui.alert" | "ui.confirm") {
            return Ok(None);
        }
        if self.interrupted() {
            return Err(MACRO_ABORTED.to_owned());
        }
        if self.mode != AppMode::Editor {
            return Err("このコマンドは GUI のエディター画面で使います".into());
        }
        let (sender, receiver) = mpsc::channel();
        if id == "search.find_clipboard" {
            let text = self
                .app
                .clipboard_out
                .clone()
                .unwrap_or_else(|| self.app.clipboard_text());
            let query = text.lines().next().unwrap_or_default();
            let found = if query.is_empty() {
                Some(false)
            } else {
                self.app
                    .search_with_default_options(query, Some(sender.clone()))?
            };
            if let Some(found) = found {
                let _ = sender.send(Ok(Value::Bool(found)));
            }
        } else {
            self.app.key_macro.dialog = Some(MacroDialog {
                text: api::str_arg(args, 0).to_owned(),
                confirm: id == "ui.confirm",
                reply: sender,
                just_opened: true,
            });
        }
        Ok(Some(receiver))
    }
}

/// 「チェック」の結果。エラー・警告が無ければその旨を出す。
fn render_findings(ui: &mut egui::Ui, findings: &[Finding], stale: bool) {
    let font = FontId::monospace(12.5);
    let problems = findings.iter().filter(|f| f.level != Level::Info).count();
    let (head, color) = if problems == 0 {
        ("チェック: 問題は見つかりませんでした".to_owned(), TEXT_CYAN)
    } else {
        (
            format!("チェック: {problems} 件の問題があります"),
            TEXT_AMBER,
        )
    };
    ui.label(egui::RichText::new(head).font(font.clone()).color(color));
    if stale {
        ui.label(
            egui::RichText::new("（チェックの後にスクリプトを変更しました）")
                .font(font.clone())
                .color(TEXT_DIM_CYAN),
        );
    }
    egui::ScrollArea::vertical()
        .id_salt("vz_macro_findings")
        .max_height(110.0)
        .show(ui, |ui| {
            for finding in findings {
                let color = match finding.level {
                    Level::Error | Level::Warning => TEXT_AMBER,
                    Level::Info => TEXT_DIM_CYAN,
                };
                ui.label(
                    egui::RichText::new(finding.to_string())
                        .font(font.clone())
                        .color(color),
                );
            }
        });
}

/// Rhai の書き方の短い例（ヘルプ欄の先頭）。
const RHAI_BASICS: &[(&str, &str)] = &[
    ("変数", "let n = 3;  n += 1;"),
    ("文字列", "let s = \"abc\" + n;  s.len()  s.contains(\"b\")"),
    (
        "条件",
        "if editor.file_ext() == \"md\" { } else if editor.cursor_line() > 10 { }",
    ),
    (
        "切り替え",
        "if editor.switch_file(\"memo.txt\") { editor.move_bottom(); }",
    ),
    (
        "繰り返し",
        "for i in 0..10 { }   while cond { }   loop { break; }",
    ),
    ("関数", "fn indent(s) { \"  \" + s }"),
    ("出力", "print(\"ステータスバーに出す\");"),
];

/// ヘルプ欄。クリックされたコマンドの例を返す。
fn render_macro_help(ui: &mut egui::Ui, filter: &mut String, cell: f32) -> Option<&'static str> {
    let mut picked = None;
    let small = FontId::monospace(12.0);
    ui.vertical(|ui| {
        ui.set_width((cell * 52.0).max(360.0));
        ui.label(
            egui::RichText::new("マクロのヘルプ")
                .font(FontId::monospace(13.5))
                .color(TEXT_CYAN),
        );
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("絞り込み")
                    .font(small.clone())
                    .color(TEXT_DIM_CYAN),
            );
            ui.add(
                egui::TextEdit::singleline(filter)
                    .font(small.clone())
                    .desired_width(f32::INFINITY),
            );
        });
        egui::ScrollArea::vertical()
            .id_salt("vz_macro_help_scroll")
            .max_height(430.0)
            .show(ui, |ui| {
                let needle = filter.trim().to_lowercase();
                if needle.is_empty() {
                    for (title, example) in RHAI_BASICS {
                        ui.label(
                            egui::RichText::new(format!("{title}: {example}"))
                                .font(small.clone())
                                .color(TEXT_WHITE),
                        );
                    }
                    ui.label(
                        egui::RichText::new("vz.execute(\"cursor.home\") のように ID でも呼べます")
                            .font(small.clone())
                            .color(TEXT_DIM_CYAN),
                    );
                    ui.separator();
                }
                for spec in api::COMMANDS {
                    let text =
                        format!("{} {} {}", spec.method, spec.id, spec.summary).to_lowercase();
                    if !needle.is_empty() && !text.contains(&needle) {
                        continue;
                    }
                    let resp = ui
                        .vertical(|ui| {
                            ui.label(
                                egui::RichText::new(spec.signature())
                                    .font(small.clone())
                                    .color(TEXT_WHITE),
                            );
                            ui.label(
                                egui::RichText::new(format!("  {}  [{}]", spec.summary, spec.id))
                                    .font(small.clone())
                                    .color(TEXT_DIM_CYAN),
                            );
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_text(spec.example);
                    if resp.clicked() {
                        picked = Some(spec.example);
                    }
                    ui.add_space(2.0);
                }
            });
    });
    picked
}

/// 複数行入力のカーソル位置に `snippet`（と改行）を入れ、カーソルをその後ろへ置く。
fn insert_at_cursor(ctx: &egui::Context, id: egui::Id, text: &mut String, snippet: &str) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    let chars = text.chars().count();
    let at = state
        .cursor
        .char_range()
        .map_or(chars, |r| r.primary.index.min(chars));
    let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
    let insert = format!("{snippet}\n");
    text.insert_str(byte, &insert);
    let cursor = egui::text::CCursor::new(at + insert.chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_key_event_maps_clipboard_keys_to_events() {
        let paste = || "p".to_owned();
        assert!(matches!(key_event("Ctrl+X", paste), Some((Event::Cut, _))));
        assert!(matches!(
            key_event("Shift+Delete", paste),
            Some((Event::Cut, _))
        ));
        assert!(matches!(key_event("Ctrl+C", paste), Some((Event::Copy, _))));
        assert!(matches!(
            key_event("Ctrl+Insert", paste),
            Some((Event::Copy, _))
        ));
        assert!(matches!(
            key_event("Shift+Insert", paste),
            Some((Event::Paste(ref t), _)) if t == "p"
        ));
        let Some((Event::Key { key, modifiers, .. }, _)) = key_event("Ctrl+Shift+Home", paste)
        else {
            panic!("キーにならない");
        };
        assert_eq!(key, Key::Home);
        assert!(modifiers.ctrl && modifiers.shift && !modifiers.alt);
        assert!(key_event("Ctrl+存在しない", paste).is_none());
    }
}
