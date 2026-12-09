//! キーマクロ（Shift+Ctrl+M で記録開始 / 終了、Shift+Ctrl+L で実行、Ctrl+L で読み込み）。
//!
//! エディター・ターミナル画面のキー操作・文字入力・切り取り / コピー / 貼り付けを記録し、
//! 同じ処理（`process_editor_events` / `process_terminal_events`）へ流し直して再現する。
//! 貼り付けは再生時のクリップボードを使う。ターミナルでは Ctrl+L をシェルへ送る（画面消去）ので、
//! 読み込みはメニューから行う。ブラウザはページのキーを WebView が直接受け取るため記録できない。

use super::*;
use vz_config::macros::{self, MacroEdit, MacroList, MacroRecord};

/// 読み込みダイアログでマクロ名に使う幅（半角の桁数。全角は 2 桁）。
const MACRO_NAME_COLS: usize = 48;
pub(super) const MAX_MACRO_REPEATS: usize = 100;

/// 記録する 1 操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MacroStep {
    Key {
        key: Key,
        modifiers: egui::Modifiers,
        repeat: bool,
    },
    /// 入力した文字（IME の確定を含む）
    Text(String),
    Cut,
    Copy(egui::Modifiers),
    Paste(egui::Modifiers),
}

impl MacroStep {
    /// 保存用の 1 行（例: `K CS L`、`T abc`）。
    pub(super) fn encode(&self) -> String {
        match self {
            MacroStep::Key {
                key,
                modifiers,
                repeat,
            } => {
                let mut mods = encode_modifiers(*modifiers);
                if *repeat {
                    mods.push('R');
                }
                format!("K {mods} {}", key.name())
            }
            MacroStep::Text(text) => format!("T {text}"),
            MacroStep::Cut => "X".to_owned(),
            MacroStep::Copy(m) => format!("C {}", encode_modifiers(*m)),
            MacroStep::Paste(m) => format!("V {}", encode_modifiers(*m)),
        }
    }

    pub(super) fn decode(line: &str) -> Option<Self> {
        if let Some(text) = line.strip_prefix("T ") {
            return Some(MacroStep::Text(text.to_owned()));
        }
        let mut parts = line.split(' ');
        let kind = parts.next()?;
        let mods = parts.next().unwrap_or("-");
        Some(match kind {
            "K" => MacroStep::Key {
                key: Key::from_name(parts.next()?)?,
                modifiers: decode_modifiers(mods),
                repeat: mods.contains('R'),
            },
            "X" => MacroStep::Cut,
            "C" => MacroStep::Copy(decode_modifiers(mods)),
            "V" => MacroStep::Paste(decode_modifiers(mods)),
            _ => return None,
        })
    }
}

/// Ctrl（macOS の Cmd を含む）・Shift・Alt を `CSA` の文字で表す。どれも無ければ `-`。
fn encode_modifiers(m: egui::Modifiers) -> String {
    let mut text = String::new();
    if m.ctrl || m.command {
        text.push('C');
    }
    if m.shift {
        text.push('S');
    }
    if m.alt {
        text.push('A');
    }
    if text.is_empty() {
        text.push('-');
    }
    text
}

fn decode_modifiers(text: &str) -> egui::Modifiers {
    let ctrl = text.contains('C');
    egui::Modifiers {
        alt: text.contains('A'),
        ctrl,
        shift: text.contains('S'),
        mac_cmd: false,
        command: ctrl,
    }
}

/// キーマクロのキー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MacroCommand {
    /// Shift+Ctrl+M
    ToggleRecord,
    /// Shift+Ctrl+L
    Run,
    /// Ctrl+L
    Load,
}

/// `with_load` が false（ターミナル）なら Ctrl+L はキーマクロに使わない。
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

/// キーマクロを記録・実行できる画面。
pub(super) fn macro_mode(mode: AppMode) -> bool {
    matches!(mode, AppMode::Editor | AppMode::Terminal)
}

/// 実行するマクロ（名前が空なら保存していない記録）。
#[derive(Debug, Clone, Default)]
pub(super) struct CurrentMacro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

#[derive(Debug, Default)]
pub(super) struct KeyMacro {
    /// 記録中の操作
    pub recording: Option<Vec<MacroStep>>,
    /// 記録を始めた画面（ほかの画面での操作は記録しない）
    pub recording_mode: Option<AppMode>,
    /// 記録を終えて保存を確認している操作
    pub pending_save: Option<Vec<MacroStep>>,
    pub current: Option<CurrentMacro>,
    pub playing: bool,
    /// 保存先（None ならファイルに保存しない。テスト用）
    pub file: Option<PathBuf>,
    /// 読み込みダイアログで表示する一覧
    pub list: MacroList,
}

impl KeyMacro {
    /// 起動時: 保存ファイルの「実行するマクロ」を読み込む。
    pub(super) fn load(file: Option<PathBuf>) -> Self {
        let list = file
            .as_deref()
            .map(MacroList::load_from)
            .unwrap_or_default();
        let current = list.current_macro().map(current_from_record);
        Self {
            current,
            file,
            list,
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
    /// 1 行 1 操作（保存形式のまま）
    pub text: String,
    /// 保存できなかった理由
    pub error: Option<String>,
    pub just_opened: bool,
}

/// 編集ダイアログの文字列を操作の並びにする。空白だけの行は飛ばす。
/// 読めない行があれば、その行番号（1 始まり）を返す。
pub(super) fn parse_macro_text(text: &str) -> Result<Vec<MacroStep>, usize> {
    let mut steps = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        steps.push(MacroStep::decode(line).ok_or(i + 1)?);
    }
    Ok(steps)
}

fn current_from_record(record: &MacroRecord) -> CurrentMacro {
    CurrentMacro {
        name: record.name.clone(),
        steps: record
            .steps
            .iter()
            .filter_map(|s| MacroStep::decode(s))
            .collect(),
    }
}

impl VzEditorApp {
    pub(super) fn is_recording_macro(&self) -> bool {
        self.key_macro.recording.is_some()
    }

    /// 記録中なら操作を加える（再生中の操作は記録しない）。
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
        if self.key_macro.playing {
            return;
        }
        let Some(steps) = self.key_macro.recording.take() else {
            if !macro_mode(self.mode) {
                self.status_message =
                    "キーマクロはエディター・ターミナル画面で記録します".to_string();
                return;
            }
            self.key_macro.recording = Some(Vec::new());
            self.key_macro.recording_mode = Some(self.mode);
            self.status_message =
                "キーマクロの記録を開始しました（Shift+Ctrl+M で終了）".to_string();
            return;
        };
        if steps.is_empty() {
            self.status_message = "記録した操作が無いので、キーマクロを終了しました".to_string();
            return;
        }
        // 保存しなくても、この記録を実行するマクロにする
        self.key_macro.current = Some(CurrentMacro {
            name: String::new(),
            steps: steps.clone(),
        });
        self.key_macro.pending_save = Some(steps);
        self.filer_modal = Some(FilerModal::SaveMacro {
            input: String::new(),
            just_opened: true,
        });
    }

    /// 記録終了のダイアログで名前を付けて保存する。
    pub(super) fn save_recorded_macro(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            self.status_message = "キーマクロの名前を入力してください".to_string();
            return false;
        }
        let Some(steps) = self.key_macro.pending_save.take() else {
            return true;
        };
        let record = MacroRecord {
            name: name.to_owned(),
            recorded_at: macros::now_label(),
            steps: steps.iter().map(MacroStep::encode).collect(),
        };
        if let Err(error) = self.update_macro_list(MacroEdit::Save(&record)) {
            self.key_macro.pending_save = Some(steps);
            self.status_message = error;
            return false;
        }
        self.key_macro.current = Some(CurrentMacro {
            name: record.name,
            steps,
        });
        self.status_message = format!("キーマクロ「{name}」を保存しました（Shift+Ctrl+L で実行）");
        true
    }

    pub(super) fn discard_recorded_macro(&mut self) {
        self.key_macro.pending_save = None;
        self.status_message =
            "キーマクロを保存せずに終了しました（Shift+Ctrl+L で実行できます）".to_string();
    }

    fn update_macro_list(&mut self, edit: MacroEdit) -> Result<(), String> {
        match &self.key_macro.file {
            Some(file) => {
                self.key_macro.list = MacroList::update(file, edit)
                    .map_err(|e| format!("キーマクロを保存できません: {e}"))?;
            }
            None => self.key_macro.list.apply(edit),
        }
        Ok(())
    }

    pub(super) fn run_current_macro(&mut self) {
        self.run_current_macro_times(1);
    }

    fn run_current_macro_times(&mut self, count: usize) {
        if self.is_recording_macro() {
            self.status_message = "キーマクロの記録中は実行できません".to_string();
            return;
        }
        let Some(current) = self.key_macro.current.clone() else {
            self.status_message =
                "実行するキーマクロがありません（Shift+Ctrl+M で記録、Ctrl+L で読み込み）"
                    .to_string();
            return;
        };
        self.play_macro(&current.steps, count);
        if self.status_message.is_empty() {
            self.status_message = if count > 1 {
                format!("キーマクロ「{}」を {count} 回実行しました", current.name)
            } else if current.name.is_empty() {
                "キーマクロを実行しました".to_string()
            } else {
                format!("キーマクロ「{}」を実行しました", current.name)
            };
        }
    }

    /// 操作を今の画面（エディター / ターミナル）へ順に流す。別の画面・ダイアログへ移ったらそこで止める。
    fn play_macro(&mut self, steps: &[MacroStep], count: usize) {
        let mode = self.mode;
        if !macro_mode(mode) {
            self.status_message = "キーマクロはエディター・ターミナル画面で実行します".to_string();
            return;
        }
        self.key_macro.playing = true;
        self.status_message.clear();
        for step in (0..count).flat_map(|_| steps) {
            let (event, modifiers) = match step {
                MacroStep::Key {
                    key,
                    modifiers,
                    repeat,
                } => (
                    Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed: true,
                        repeat: *repeat,
                        modifiers: *modifiers,
                    },
                    *modifiers,
                ),
                MacroStep::Text(text) => (
                    Event::Ime(ImeEvent::Commit(text.clone())),
                    egui::Modifiers::NONE,
                ),
                MacroStep::Cut => (Event::Cut, egui::Modifiers::COMMAND),
                MacroStep::Copy(m) => (Event::Copy, *m),
                MacroStep::Paste(m) => {
                    // マクロ内でコピーした文字列は、まだ OS のクリップボードに書き出していない
                    let text = self
                        .clipboard_out
                        .clone()
                        .unwrap_or_else(|| self.clipboard_text());
                    (Event::Paste(text), *m)
                }
            };
            if mode == AppMode::Terminal {
                self.process_terminal_events(vec![event], modifiers);
            } else {
                self.process_editor_events(vec![event], modifiers);
            }
            if self.mode != mode
                || self.filer_modal.is_some()
                || self.pending_dialog.is_some()
                || self.inline_prompt.is_some()
                || self.search.is_open()
                || self.show_about
                || self.open_menu.is_some()
            {
                self.status_message =
                    "別の画面・ダイアログへ移ったので、キーマクロを中断しました".to_string();
                break;
            }
        }
        self.key_macro.playing = false;
    }

    /// ターミナル画面: キーマクロのキー（Shift+Ctrl+M / L）を取り除いて実行し、残りを記録する。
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
                        repeat,
                        ..
                    } if idle => MacroStep::Key {
                        key: *key,
                        modifiers: *modifiers,
                        repeat: *repeat,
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
            self.status_message = "キーマクロの記録中は読み込めません".to_string();
            return;
        }
        if let Some(file) = &self.key_macro.file {
            self.key_macro.list = MacroList::load_from(file);
        }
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
        self.status_message = format!("キーマクロ「{name}」を削除しました");
    }

    /// 一覧の `idx` 番目を編集するダイアログを開く。
    pub(super) fn open_macro_editor(&mut self, idx: usize) {
        let Some(record) = self.key_macro.list.macros.get(idx) else {
            return;
        };
        // 1 行 1 操作で見せるので、改行を含む操作は編集できない
        if record.steps.iter().any(|s| s.contains(['\r', '\n'])) {
            self.status_message = format!(
                "キーマクロ「{}」は改行を含む操作があるため編集できません",
                record.name
            );
            return;
        }
        self.filer_modal = Some(FilerModal::EditMacro(MacroEditor {
            original: Some(record.name.clone()),
            name: record.name.clone(),
            text: record.steps.join("\n"),
            error: None,
            just_opened: true,
        }));
    }

    pub(super) fn open_new_macro_editor(&mut self) {
        self.filer_modal = Some(FilerModal::EditMacro(MacroEditor {
            original: None,
            name: String::new(),
            text: String::new(),
            error: None,
            just_opened: true,
        }));
    }

    /// 編集したマクロを保存する。保存できなければ理由を返す。
    pub(super) fn save_edited_macro(&mut self, editor: &MacroEditor) -> Result<(), String> {
        let name = editor.name.trim();
        if name.is_empty() {
            return Err("マクロの名前を入力してください".to_owned());
        }
        if editor.original.as_deref() != Some(name) && self.key_macro.list.get(name).is_some() {
            return Err(format!("「{name}」という名前のキーマクロは既にあります"));
        }
        let steps = parse_macro_text(&editor.text)
            .map_err(|line| format!("{line} 行目の操作を読めません"))?;
        if steps.is_empty() {
            return Err("操作を 1 つ以上入力してください".to_owned());
        }
        let record = MacroRecord {
            name: name.to_owned(),
            recorded_at: macros::now_label(),
            // 修飾キーの順などを保存形式にそろえる
            steps: steps.iter().map(MacroStep::encode).collect(),
        };
        self.update_macro_list(MacroEdit::Replace {
            old: editor.original.as_deref().unwrap_or_default(),
            record: &record,
        })?;
        if let Some(current) = &mut self.key_macro.current {
            if editor.original.as_deref() == Some(&current.name) {
                *current = CurrentMacro {
                    name: record.name,
                    steps,
                };
            }
        }
        self.status_message = format!("キーマクロ「{name}」を保存しました");
        Ok(())
    }

    /// 編集を終えて、読み込みダイアログへ戻る（`name` のマクロを選ぶ）。
    fn back_to_macro_list(&mut self, name: &str) {
        let list = &self.key_macro.list.macros;
        let selected = list.iter().position(|m| m.name == name).unwrap_or(0);
        self.filer_modal = Some(FilerModal::LoadMacro { selected });
    }

    /// 編集ダイアログ（Ctrl+Enter で保存、ESC で取り消し）。開いたままなら true。
    pub(super) fn render_macro_edit_modal(
        &mut self,
        ctx: &egui::Context,
        editor: &mut MacroEditor,
    ) -> bool {
        let (mut save, mut cancel) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, Key::Enter),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        let title = if editor.original.is_some() {
            "キーマクロの編集"
        } else {
            "キーマクロの新規作成"
        };
        modal_window(ctx, title, TEXT_CYAN).show(ctx, |ui| {
            let font = FontId::monospace(13.0);
            let width = cell_width(ui, &font) * (MACRO_NAME_COLS + 20) as f32;
            ui.set_min_width(width.max(440.0));
            let caption = |ui: &mut egui::Ui, text: &str| {
                ui.label(
                    egui::RichText::new(text)
                        .font(FontId::monospace(12.5))
                        .color(TEXT_DIM_CYAN),
                );
            };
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
            caption(ui, "操作（1 行 1 操作）");
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut editor.text)
                            .font(font.clone())
                            .desired_rows(12)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.add_space(4.0);
            for line in [
                "K 修飾 キー … キー（例: K - Home、K CS L、K C ArrowDown）",
                "T 文字 … 文字の入力（T の後の空白 1 つより後ろ全部）",
                "X … 切り取り　C 修飾 … コピー　V 修飾 … 貼り付け",
                "修飾: C=Ctrl S=Shift A=Alt R=キーリピート -=なし",
            ] {
                caption(ui, line);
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
                if ui.add(primary_button("保存 (Ctrl+Enter)")).clicked() {
                    save = true;
                }
                if ui.button("キャンセル (ESC)").clicked() {
                    cancel = true;
                }
            });
        });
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
        modal_window(ctx, "キーマクロの読み込み (Ctrl+L)", TEXT_CYAN).show(ctx, |ui| {
            // 印・名前（半角 MACRO_NAME_COLS 桁、全角は 2 桁）・記録日時の位置をそろえる
            let font = FontId::monospace(13.0);
            let cell = cell_width(ui, &font);
            let row_h = ui.fonts(|f| f.row_height(&font)) + 6.0;
            let date_x = cell * (2 + MACRO_NAME_COLS + 2) as f32;
            let row_w = date_x + cell * 16.0 + 8.0;
            ui.set_min_width(row_w.max(440.0));
            ui.label(
                egui::RichText::new(if count == 0 {
                    "保存したキーマクロがありません"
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
            // 開けなかったら一覧のまま
            return self.filer_modal.is_none();
        }
        if let Some(idx) = remove {
            self.remove_saved_macro(idx);
            return true;
        }
        if let Some(idx) = run {
            // ダイアログを閉じてから実行する（開いたままだと再生がすぐ止まる）
            self.filer_modal = None;
            self.load_and_run_macro(idx, 1);
            return false;
        }
        true
    }
}
