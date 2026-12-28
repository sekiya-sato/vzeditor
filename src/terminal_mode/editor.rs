use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use vz_core::buffer::{file_stamp, TextBuffer};
use vz_core::huge::search::{self, Matcher};
use vz_core::launch::OpenTarget;
use vz_core::search::{SearchOptions, SearchPattern, TextRange};
use vz_macro::api::{self, Value};
use vz_macro::record::{self, Step};
use vz_macro::store::{self, MacroEdit, MacroList, MacroRecord};
use vz_macro::{Limits, MacroHost, MacroRun};

#[derive(Default)]
pub(super) struct Document {
    pub buffer: TextBuffer,
    pub top: usize,
    pub left: usize,
}

pub(super) enum Action {
    Open,
    SaveAs,
    Search,
    ReplaceSearch,
    Replace,
    GoTo,
    /// 記録したマクロに名前を付けて保存する（空なら保存しない）
    SaveMacro,
    Close,
    Quit,
}

pub(super) struct Prompt {
    pub action: Action,
    pub input: String,
}

impl Prompt {
    pub fn label(&self) -> &'static str {
        match self.action {
            Action::Open => "開く",
            Action::SaveAs => "名前を付けて保存",
            Action::Search => "検索",
            Action::ReplaceSearch => "置換する文字列",
            Action::Replace => "置換後の文字列",
            Action::GoTo => "行番号",
            Action::SaveMacro => "マクロの名前（空なら保存しない）",
            Action::Close => "この文書の変更を破棄して閉じますか (y/N)",
            Action::Quit => "未保存の文書をすべて破棄して終了しますか (y/N)",
        }
    }

    pub fn is_confirm(&self) -> bool {
        matches!(self.action, Action::Close | Action::Quit)
    }
}

/// 実行するマクロ（名前が空なら保存していない記録）。
struct CurrentMacro {
    name: String,
    script: String,
}

/// 再生中に ESC が押されたか（端末の入力を覗く。テストでは押されない）。
pub(super) type EscapeCheck = fn() -> bool;

pub(super) struct Editor {
    pub documents: Vec<Document>,
    pub current: usize,
    pub message: String,
    pub prompt: Option<Prompt>,
    pub help: bool,
    pub help_top: usize,
    pub page_lines: usize,
    auto_indent: bool,
    clipboard: Option<String>,
    search: Option<SearchPattern>,
    recording: Option<Vec<Step>>,
    last_macro: Option<CurrentMacro>,
    /// マクロの保存先（GUI と共通の macros2.ini。None なら保存しない）
    macro_file: Option<PathBuf>,
    escape_pressed: EscapeCheck,
}

impl Editor {
    pub fn new(files: Vec<OpenTarget>) -> Self {
        let mut editor = Self {
            documents: Vec::new(),
            current: 0,
            message: String::new(),
            prompt: None,
            help: false,
            help_top: 0,
            page_lines: 1,
            auto_indent: true,
            clipboard: None,
            search: None,
            recording: None,
            last_macro: None,
            macro_file: None,
            escape_pressed: || false,
        };
        let mut errors = Vec::new();
        for OpenTarget { path, pos } in files {
            match (editor.open(&path), pos) {
                (Err(err), _) => errors.push(format!("{}: {err}", path.display())),
                (Ok(()), Some((line, col))) => editor.buffer_mut().set_cursor(line, col),
                (Ok(()), None) => {}
            }
        }
        if editor.documents.is_empty() {
            editor.documents.push(Document::default());
        }
        editor.current = 0;
        editor.message = errors.join(" / ");
        editor
    }

    /// GUI と共通のマクロの保存先を使う。保存した「実行するマクロ」を読み込む。
    pub fn use_macro_file(&mut self, file: Option<PathBuf>, escape_pressed: EscapeCheck) {
        self.escape_pressed = escape_pressed;
        if let Some(file) = &file {
            let list = MacroList::load_from(file);
            self.last_macro = list.current_macro().map(|m| CurrentMacro {
                name: m.name.clone(),
                script: m.script.clone(),
            });
        }
        self.macro_file = file;
    }

    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        &mut self.documents[self.current].buffer
    }

    fn open(&mut self, path: &Path) -> io::Result<()> {
        let path = normalized_path(path)?;
        if let Some(index) = self
            .documents
            .iter()
            .position(|doc| doc.buffer.file_path.as_ref() == Some(&path))
        {
            self.current = index;
            return Ok(());
        }
        let buffer = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => TextBuffer::from_file(&path)?,
            Ok(_) => return Err(io::Error::other("通常ファイルを指定してください")),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut buffer = TextBuffer::new();
                buffer.file_path = Some(path);
                buffer
            }
            Err(err) => return Err(err),
        };
        if buffer.is_huge_for_encoding() {
            self.message = "文字コードが混在しています（触らない行は元のまま保存します）".into();
        }
        let doc = &self.documents;
        if doc.len() == 1 && doc[0].buffer.revision == 0 && doc[0].buffer.file_path.is_none() {
            self.documents[0].buffer = buffer;
            return Ok(());
        }
        self.documents.push(Document {
            buffer,
            ..Document::default()
        });
        self.current = self.documents.len() - 1;
        Ok(())
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        let path = normalized_path(path)?;
        if self.documents.iter().enumerate().any(|(index, doc)| {
            index != self.current && doc.buffer.file_path.as_ref() == Some(&path)
        }) {
            return Err(io::Error::other("同名の文書を編集中です"));
        }
        let buffer = self.buffer_mut();
        let same_file = buffer.file_path.as_ref() == Some(&path);
        if same_file && buffer.disk_stamp.is_some() {
            // 外部で削除されていれば、同じ名前で書き直せる
            let deleted = matches!(fs::symlink_metadata(&path),
                Err(err) if err.kind() == io::ErrorKind::NotFound);
            if !deleted && file_stamp(&path) != buffer.disk_stamp {
                return Err(io::Error::other(
                    "外部でファイルが変更されました。F8 で別名を指定してください",
                ));
            }
        } else {
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "同名のファイルがあります",
                    ))
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        buffer.save_to_path(&path)?;
        self.message = format!("保存しました {}", path.display());
        Ok(())
    }

    fn start_prompt(&mut self, action: Action) {
        self.prompt = Some(Prompt {
            action,
            input: String::new(),
        });
    }

    fn close(&mut self) {
        self.documents.remove(self.current);
        if self.documents.is_empty() {
            self.documents.push(Document::default());
        }
        self.current = self.current.min(self.documents.len() - 1);
    }

    pub fn paste(&mut self, text: &str) {
        if self.records_editing_input() {
            if let Some(steps) = &mut self.recording {
                steps.push(Step::Text(text.into()));
            }
        }
        self.apply_paste(text);
    }

    fn apply_paste(&mut self, text: &str) {
        self.message.clear();
        if let Some(prompt) = &mut self.prompt {
            if !prompt.is_confirm() {
                prompt
                    .input
                    .extend(text.chars().filter(|c| !c.is_control()));
            }
        } else if !self.help {
            self.buffer_mut().insert_text(text);
        }
    }

    pub fn key(&mut self, key: KeyEvent, stop: &AtomicBool) -> bool {
        use KeyCode::*;
        use KeyModifiers as Mods;
        let ctrl_shift = Mods::CONTROL | Mods::SHIFT;
        if !self.help
            && self.prompt.is_none()
            && (key.modifiers == Mods::ALT || key.modifiers == ctrl_shift)
        {
            match key.code {
                Char('m' | 'M') => {
                    if key.kind == KeyEventKind::Press {
                        self.toggle_recording();
                    }
                    return false;
                }
                Char('l' | 'L') => {
                    if key.kind == KeyEventKind::Press {
                        self.play_macro(stop);
                    }
                    return false;
                }
                _ => {}
            }
        }
        if self.records_editing_input() && (self.prompt.is_some() || is_macro_editing_key(key)) {
            if let (Some(steps), Some(step)) = (&mut self.recording, macro_step(key)) {
                steps.push(step);
            }
        }
        self.apply_key(key, stop)
    }

    fn records_editing_input(&self) -> bool {
        self.recording.is_some()
            && !self.help
            && self.prompt.as_ref().is_none_or(|prompt| {
                matches!(
                    prompt.action,
                    Action::Search | Action::ReplaceSearch | Action::Replace | Action::GoTo
                )
            })
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    fn toggle_recording(&mut self) {
        self.message = match self.recording.take() {
            Some(steps) if steps.is_empty() => "記録した操作がありません",
            Some(steps) => {
                // 保存しなくても、この記録を実行するマクロにする
                self.last_macro = Some(CurrentMacro {
                    name: String::new(),
                    script: record::to_script(&steps),
                });
                if self.macro_file.is_some() {
                    self.start_prompt(Action::SaveMacro);
                }
                "マクロの記録を終了しました（Alt+L で再生）"
            }
            None => {
                self.recording = Some(Vec::new());
                "マクロの記録を開始しました（Alt+M で終了）"
            }
        }
        .into();
    }

    /// 記録したマクロを名前を付けて保存する（GUI と共通の一覧の先頭へ）。
    fn save_macro(&mut self, name: &str) {
        let name = name.trim();
        let (Some(file), Some(current)) = (&self.macro_file, &mut self.last_macro) else {
            return;
        };
        if name.is_empty() {
            self.message = "マクロを保存せずに終了しました（Alt+L で再生）".into();
            return;
        }
        let record = MacroRecord {
            name: name.to_owned(),
            recorded_at: store::now_label(),
            lang: store::LANG_RHAI.to_owned(),
            script: current.script.clone(),
        };
        self.message = match MacroList::update(file, MacroEdit::Save(&record)) {
            Ok(_) => {
                current.name = record.name;
                format!("マクロ「{name}」を保存しました（Alt+L で再生）")
            }
            Err(err) => format!("マクロを保存できません: {err}"),
        };
    }

    /// マクロを実行する。ESC で止める。実行した変更は Ctrl+Z 1 回で戻る。
    fn play_macro(&mut self, stop: &AtomicBool) {
        if self.is_recording() {
            self.message = "マクロの記録を終了してから再生してください".into();
            return;
        }
        let Some(current) = &self.last_macro else {
            self.message = "先にマクロを記録してください".into();
            return;
        };
        let name = current.name.clone();
        let mut run = MacroRun::start(current.script.clone(), Limits::default());
        for doc in &mut self.documents {
            doc.buffer.begin_undo_group();
        }
        self.message.clear();
        let escape = self.escape_pressed;
        let result = {
            let mut host = TuiHost {
                editor: self,
                stop,
                select: false,
            };
            loop {
                if stop.load(Ordering::Relaxed) || escape() {
                    run.stop();
                }
                if let Some(result) = run.poll(&mut host, Duration::from_millis(20)) {
                    break result;
                }
            }
        };
        for doc in &mut self.documents {
            doc.buffer.end_undo_group();
        }
        let label = if name.is_empty() {
            "マクロ".to_owned()
        } else {
            format!("マクロ「{name}」")
        };
        match result {
            Ok(()) if self.message.is_empty() => self.message = format!("{label}を実行しました"),
            Ok(()) => {}
            Err(err) => {
                self.message = format!("{label}を中断しました: {err}（Ctrl+Z で実行前に戻せます）")
            }
        }
    }

    fn apply_key(&mut self, key: KeyEvent, stop: &AtomicBool) -> bool {
        if self.help {
            // 表示中の page_lines は端末の行数。末尾の行が画面の下端に来る位置で止める
            let page = self.page_lines;
            let last = super::screen::HELP.len().saturating_sub(page);
            match key.code {
                KeyCode::Esc | KeyCode::F(1) => self.help = false,
                KeyCode::Up => self.help_top = self.help_top.saturating_sub(1),
                KeyCode::Down => self.help_top = (self.help_top + 1).min(last),
                KeyCode::PageUp => self.help_top = self.help_top.saturating_sub(page),
                KeyCode::PageDown => self.help_top = (self.help_top + page).min(last),
                KeyCode::Home => self.help_top = 0,
                KeyCode::End => self.help_top = last,
                _ => {}
            }
            return false;
        }
        if self.prompt.is_some() {
            return self.prompt_key(key, stop);
        }

        self.message.clear();
        if let Some(search) = search_action(key) {
            match search {
                SearchKey::Prompt(action) => self.start_prompt(action),
                SearchKey::Find { up } => {
                    self.find(up, stop);
                }
            }
            return false;
        }
        use KeyCode::*;
        use KeyModifiers as Mods;
        let ctrl_shift = Mods::CONTROL | Mods::SHIFT;
        match (key.code, key.modifiers) {
            (F(1), _) => {
                self.help = true;
                self.help_top = 0;
            }
            (Char('n'), Mods::CONTROL) | (F(2), Mods::NONE) => {
                self.documents.push(Document::default());
                self.current = self.documents.len() - 1;
            }
            (Char('o'), Mods::CONTROL) => self.start_prompt(Action::Open),
            (Char('s'), Mods::CONTROL) | (F(10), Mods::NONE) => {
                if let Some(path) = self.buffer_mut().file_path.clone() {
                    if let Err(err) = self.save(&path) {
                        self.message = format!("保存: {err}");
                    }
                } else {
                    self.start_prompt(Action::SaveAs);
                }
            }
            (Char('s' | 'S'), mods) if mods == ctrl_shift => self.start_prompt(Action::SaveAs),
            (F(8), Mods::NONE) => self.start_prompt(Action::SaveAs),
            (Char('w'), Mods::CONTROL) | (F(4), Mods::SHIFT) => {
                if self.buffer_mut().dirty {
                    self.start_prompt(Action::Close);
                } else {
                    self.close();
                }
            }
            (Char('q'), Mods::CONTROL) => {
                if self.documents.iter().any(|doc| doc.buffer.dirty) {
                    self.start_prompt(Action::Quit);
                } else {
                    return true;
                }
            }
            (F(5), Mods::NONE) => {
                self.current = (self.current + self.documents.len() - 1) % self.documents.len()
            }
            (Tab | BackTab, mods) if mods == ctrl_shift => {
                self.current = (self.current + self.documents.len() - 1) % self.documents.len()
            }
            (F(6), Mods::NONE) | (Tab, Mods::CONTROL) => {
                self.current = (self.current + 1) % self.documents.len()
            }
            (Char('i'), Mods::ALT) => {
                self.auto_indent = !self.auto_indent;
                self.message = if self.auto_indent {
                    "自動インデント: オン".into()
                } else {
                    "自動インデント: オフ".into()
                };
            }
            (Char('a'), Mods::CONTROL) => self.buffer_mut().select_all(),
            (Char('c' | 'x'), Mods::CONTROL) => {
                let buffer = &mut self.documents[self.current].buffer;
                if let Some((start, end)) = buffer.selection_range() {
                    if let Err(e) = buffer.check_copy(start, end) {
                        self.message = e;
                    } else {
                        self.clipboard = Some(buffer.text_in_range(start, end));
                        if key.code == Char('x') {
                            buffer.delete_selection();
                        }
                    }
                }
            }
            (Char('v'), Mods::CONTROL) => {
                let buffer = &mut self.documents[self.current].buffer;
                if let Some(text) = &self.clipboard {
                    buffer.insert_text(text);
                }
            }
            (Char('z'), Mods::CONTROL) => {
                self.buffer_mut().undo();
            }
            (Char('y'), Mods::CONTROL) => {
                self.buffer_mut().redo();
            }
            (Enter, Mods::NONE | Mods::SHIFT) => {
                if self.auto_indent {
                    self.buffer_mut().insert_newline_with_indent();
                } else {
                    self.buffer_mut().insert_newline();
                }
            }
            (Tab, Mods::NONE) => self.buffer_mut().insert_text("\t"),
            (Backspace, Mods::NONE) => self.buffer_mut().backspace(),
            (Delete, Mods::NONE) => self.buffer_mut().delete_char_at_cursor(),
            (Esc, _) => self.buffer_mut().clear_selection(),
            (Char(c), mods) if (mods - Mods::SHIFT).is_empty() && !c.is_control() => {
                self.buffer_mut().insert_text(c.encode_utf8(&mut [0; 4]));
            }
            _ => self.move_cursor(key),
        }
        false
    }

    fn move_cursor(&mut self, key: KeyEvent) {
        use KeyCode::*;
        use KeyModifiers as Mods;
        let ctrl = key.modifiers.contains(Mods::CONTROL);
        let page = self.page_lines;
        let movement: fn(&mut TextBuffer) = match key.code {
            Left if ctrl => TextBuffer::move_word_left,
            Right if ctrl => TextBuffer::move_word_right,
            Left => TextBuffer::move_left,
            Right => TextBuffer::move_right,
            Up => TextBuffer::move_up,
            Down => TextBuffer::move_down,
            Home if ctrl => TextBuffer::move_doc_start,
            End if ctrl => TextBuffer::move_doc_end,
            Home => TextBuffer::move_line_start,
            End => TextBuffer::move_line_end,
            PageUp | PageDown => {
                self.prepare_movement(key.modifiers);
                if key.code == PageUp {
                    self.buffer_mut().move_page_up(page);
                } else {
                    self.buffer_mut().move_page_down(page);
                }
                return;
            }
            _ => return,
        };
        self.prepare_movement(key.modifiers);
        movement(self.buffer_mut());
    }

    fn prepare_movement(&mut self, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::SHIFT) {
            self.buffer_mut().begin_selection_if_none();
        } else {
            self.buffer_mut().clear_selection();
        }
    }

    fn prompt_key(&mut self, key: KeyEvent, stop: &AtomicBool) -> bool {
        let Some(prompt) = &mut self.prompt else {
            return false;
        };
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Char('y' | 'Y')
                if prompt.is_confirm() && (key.modifiers - KeyModifiers::SHIFT).is_empty() =>
            {
                let quit = matches!(prompt.action, Action::Quit);
                self.prompt = None;
                if quit {
                    return true;
                }
                self.close();
            }
            KeyCode::Enter | KeyCode::Char('n' | 'N') if prompt.is_confirm() => self.prompt = None,
            KeyCode::Backspace if !prompt.is_confirm() => {
                prompt.input.pop();
            }
            KeyCode::Char(c)
                if !prompt.is_confirm()
                    && (key.modifiers - KeyModifiers::SHIFT).is_empty()
                    && !c.is_control() =>
            {
                prompt.input.push(c);
            }
            KeyCode::Enter => {
                if let Some(prompt) = self.prompt.take() {
                    self.submit(prompt, stop);
                }
            }
            _ => {}
        }
        false
    }

    fn submit(&mut self, prompt: Prompt, stop: &AtomicBool) {
        let input = prompt.input;
        match prompt.action {
            Action::Open | Action::SaveAs if input.is_empty() => {
                self.message = "ファイル名を入力してください".into()
            }
            Action::Open => {
                if let Err(err) = self.open(Path::new(&input)) {
                    self.message = format!("{input}: {err}");
                }
            }
            Action::SaveAs => {
                if let Err(err) = self.save(Path::new(&input)) {
                    self.message = format!("保存: {err}");
                }
            }
            Action::Search | Action::ReplaceSearch => {
                match SearchPattern::new(&input, &SearchOptions::default()) {
                    Ok(pattern) => {
                        self.search = Some(pattern);
                        if matches!(prompt.action, Action::Search) {
                            self.find(false, stop);
                        } else {
                            self.start_prompt(Action::Replace);
                        }
                    }
                    Err(err) => self.message = err,
                }
            }
            Action::Replace => {
                if self.find(false, stop) {
                    if input.is_empty() {
                        self.buffer_mut().delete_selection();
                    } else {
                        self.buffer_mut().insert_text(&input);
                    }
                    self.message = "1 件置換しました".into();
                }
            }
            Action::GoTo => {
                let buf = self.buffer_mut();
                if let Ok(line) = input.parse::<usize>() {
                    if (1..=buf.line_count()).contains(&line) {
                        buf.clear_selection();
                        buf.set_cursor(line - 1, 0);
                        return;
                    }
                }
                self.message = format!("1〜{} の行番号を入力してください", buf.line_count());
            }
            Action::SaveMacro => self.save_macro(&input),
            Action::Close | Action::Quit => {}
        }
    }

    fn find(&mut self, up: bool, stop: &AtomicBool) -> bool {
        let buffer = &mut self.documents[self.current].buffer;
        let result = match &self.search {
            Some(pattern) => find(buffer, pattern, up, stop)
                .and_then(|hit| hit.ok_or_else(|| "見つかりませんでした".into())),
            None => Err("Ctrl+F で検索語を入力してください".into()),
        };
        match result {
            Ok((start, end)) => {
                buffer.select_range(start, end);
                true
            }
            Err(err) => {
                self.message = err;
                false
            }
        }
    }
}

/// マクロを実行するときの本体。キーと同じ働きのコマンドは、そのキーとして流す。
struct TuiHost<'a> {
    editor: &'a mut Editor,
    stop: &'a AtomicBool,
    /// `editor.select_begin()` の後（移動で選択を広げる）
    select: bool,
}

impl MacroHost for TuiHost<'_> {
    fn execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String> {
        if self.editor.help {
            return Err("ヘルプの表示中は実行できません".into());
        }
        let spec = api::command(id).ok_or_else(|| format!("コマンド {id} はありません"))?;
        if let Some(key) = spec.key {
            let mut event = tui_key(key).ok_or_else(|| format!("キー {key} を読めません"))?;
            if self.select && id.starts_with("cursor.") {
                event.modifiers |= KeyModifiers::SHIFT;
            }
            let times = if spec.has_count() {
                api::int_arg(args, 0).max(0)
            } else {
                1
            };
            for _ in 0..times {
                self.editor.apply_key(event, self.stop);
            }
            return Ok(Value::Unit);
        }
        let editor = &mut *self.editor;
        match id {
            "search.find_clipboard" | "ui.alert" | "ui.confirm" => {
                return Err("このコマンドは GUI のエディター画面で使います".into());
            }
            "input.key" => {
                let key = api::str_arg(args, 0);
                let event = tui_key(key).ok_or_else(|| format!("キー {key} を読めません"))?;
                editor.apply_key(event, self.stop);
                return Ok(Value::Unit);
            }
            "edit.insert" => {
                editor.apply_paste(api::str_arg(args, 0));
                return Ok(Value::Unit);
            }
            "ui.message" => {
                editor.message = api::str_arg(args, 0).to_owned();
                return Ok(Value::Unit);
            }
            "query.open_files" => {
                return Ok(vz_macro::buffer::open_files(
                    editor.documents.iter().map(|doc| &doc.buffer),
                ));
            }
            _ => {}
        }
        if editor.prompt.is_some() {
            return Err(format!(
                "{} は入力欄を開いている間は使えません",
                spec.method
            ));
        }
        if id == "file.switch" {
            let found = vz_macro::buffer::find_buffer(
                editor.documents.iter().map(|doc| &doc.buffer),
                api::str_arg(args, 0),
            );
            if let Some(index) = found {
                editor.current = index;
                self.select = false;
            }
            return Ok(Value::Bool(found.is_some()));
        }
        let buffer = editor.buffer_mut();
        match id {
            "select.begin" => {
                buffer.begin_selection_if_none();
                self.select = true;
                Ok(Value::Unit)
            }
            "edit.delete_line" => {
                buffer.delete_current_line();
                Ok(Value::Unit)
            }
            "edit.duplicate_line" => {
                buffer.duplicate_line();
                Ok(Value::Unit)
            }
            _ => {
                if id == "select.clear" {
                    self.select = false;
                }
                vz_macro::buffer::buffer_command(buffer, id, args)
                    .unwrap_or_else(|| Err(format!("{} は端末モードでは使えません", spec.method)))
            }
        }
    }

    fn message(&mut self, text: &str) {
        self.editor.message = text.to_owned();
    }
}

/// 端末のキーを、マクロに記録する操作にする（文字は入力、ほかはキーの文字列）。
fn macro_step(key: KeyEvent) -> Option<Step> {
    use KeyCode::*;
    let mods = key.modifiers;
    let name = match key.code {
        Char(c) if (mods - KeyModifiers::SHIFT).is_empty() && !c.is_control() => {
            return Some(Step::Text(c.to_string()));
        }
        Char(' ') => "Space".to_owned(),
        Char(c) => c.to_uppercase().collect(),
        Up => "Up".into(),
        Down => "Down".into(),
        Left => "Left".into(),
        Right => "Right".into(),
        Home => "Home".into(),
        End => "End".into(),
        PageUp => "PageUp".into(),
        PageDown => "PageDown".into(),
        Enter => "Enter".into(),
        Backspace => "Backspace".into(),
        Delete => "Delete".into(),
        Insert => "Insert".into(),
        Tab | BackTab => "Tab".into(),
        Esc => "Escape".into(),
        F(n) => format!("F{n}"),
        _ => return None,
    };
    let shift = mods.contains(KeyModifiers::SHIFT) || key.code == BackTab;
    Some(Step::Key(record::key_name(
        mods.contains(KeyModifiers::CONTROL),
        shift,
        mods.contains(KeyModifiers::ALT),
        &name,
    )))
}

/// キーの文字列（`Ctrl+Home`）を端末のキーにする。
fn tui_key(text: &str) -> Option<KeyEvent> {
    use KeyCode::*;
    let chord = record::parse_key(text)?;
    let name = chord.key.strip_prefix("Arrow").unwrap_or(chord.key);
    let code = match name {
        "Up" => Up,
        "Down" => Down,
        "Left" => Left,
        "Right" => Right,
        "Home" => Home,
        "End" => End,
        "PageUp" => PageUp,
        "PageDown" => PageDown,
        "Enter" => Enter,
        "Backspace" => Backspace,
        "Delete" => Delete,
        "Insert" => Insert,
        "Tab" if chord.shift => BackTab,
        "Tab" => Tab,
        "Escape" | "Esc" => Esc,
        "Space" => Char(' '),
        _ => match name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
            Some(n) => F(n),
            None => {
                let mut chars = name.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Char(if chord.shift && !chord.ctrl && !chord.alt {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                })
            }
        },
    };
    let mut mods = KeyModifiers::NONE;
    for (on, m) in [
        (chord.ctrl, KeyModifiers::CONTROL),
        (chord.shift, KeyModifiers::SHIFT),
        (chord.alt, KeyModifiers::ALT),
    ] {
        if on {
            mods |= m;
        }
    }
    Some(KeyEvent::new(code, mods))
}

fn is_macro_editing_key(key: KeyEvent) -> bool {
    if search_action(key).is_some() {
        return true;
    }
    use KeyCode::*;
    use KeyModifiers as Mods;
    match (key.code, key.modifiers) {
        (Char('a' | 'c' | 'v' | 'x' | 'y' | 'z'), Mods::CONTROL)
        | (Enter, Mods::NONE | Mods::SHIFT)
        | (Tab | Backspace | Delete, Mods::NONE)
        | (Left | Right | Up | Down | Home | End | PageUp | PageDown | Esc, _) => true,
        (Char(c), mods) => (mods - Mods::SHIFT).is_empty() && !c.is_control(),
        _ => false,
    }
}

enum SearchKey {
    Prompt(Action),
    Find { up: bool },
}

fn search_action(key: KeyEvent) -> Option<SearchKey> {
    use KeyCode::*;
    use KeyModifiers as Mods;
    use SearchKey::*;
    let alt_shift = Mods::ALT | Mods::SHIFT;
    Some(match (key.code, key.modifiers) {
        (Char('f'), Mods::CONTROL | Mods::ALT) => Prompt(Action::Search),
        (Char('j'), Mods::CONTROL | Mods::ALT) | (Char('g'), Mods::CONTROL) => Prompt(Action::GoTo),
        (Char('r'), Mods::CONTROL | Mods::ALT) | (F(4), Mods::NONE) => {
            Prompt(Action::ReplaceSearch)
        }
        (F(3), Mods::NONE) | (Char('n'), Mods::ALT) => Find { up: false },
        (F(3), Mods::SHIFT) => Find { up: true },
        (Char('n' | 'N'), mods) if mods == alt_shift => Find { up: true },
        _ => return None,
    })
}

fn normalized_path(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or(err)?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent.canonicalize()?.join(name))
        }
        Err(err) => Err(err),
    }
}

fn find(
    buffer: &TextBuffer,
    pattern: &SearchPattern,
    up: bool,
    stop: &AtomicBool,
) -> Result<Option<TextRange>, String> {
    let Some(huge) = buffer.huge() else {
        return Ok(pattern.find(buffer, up, true));
    };
    if huge.is_indexing() {
        return Err("巨大ファイルの索引を作成しています".into());
    }
    let cursor = buffer.cursor_pos();
    let (start, end) = buffer.selection_range().unwrap_or((cursor, cursor));
    let origin = if up { start } else { end };
    let Some(offset) = huge.pos_to_offset(origin.0, origin.1) else {
        return Ok(None);
    };
    let matcher = Matcher::new(pattern, huge.encoding)?;
    let Some((start, end)) = search::find(&huge.doc_snapshot(), &matcher, offset, up, true, stop)
    else {
        return Ok(None);
    };
    Ok(huge.offset_to_pos(start).zip(huge.offset_to_pos(end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_scrolls_by_line_page_and_to_both_ends() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        editor.key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE), &stop);
        editor.page_lines = 10;
        let last = super::super::screen::HELP.len() - 10;
        for (code, top) in [
            (KeyCode::PageUp, 0),
            (KeyCode::PageDown, 10),
            (KeyCode::Down, 11),
            (KeyCode::PageUp, 1),
            (KeyCode::End, last),
            (KeyCode::PageDown, last),
            (KeyCode::Down, last),
            (KeyCode::Home, 0),
        ] {
            editor.key(KeyEvent::new(code, KeyModifiers::NONE), &stop);
            assert_eq!(editor.help_top, top, "{code:?}");
            assert!(editor.help);
        }
        // 全体が収まる端末ではスクロールしない
        editor.page_lines = 200;
        editor.key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &stop);
        assert_eq!(editor.help_top, 0);
    }

    #[test]
    fn shift_f4_closes_the_current_document() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        let close = KeyEvent::new(KeyCode::F(4), KeyModifiers::SHIFT);

        editor.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE), &stop);
        editor.key(KeyEvent::new(KeyCode::F(4), KeyModifiers::CONTROL), &stop);
        assert_eq!(editor.documents.len(), 2);

        editor.paste("未保存");
        editor.key(close, &stop);
        assert!(matches!(
            editor.prompt.as_ref().map(|prompt| &prompt.action),
            Some(Action::Close)
        ));
        editor.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &stop);
        assert_eq!(editor.documents.len(), 1);
    }

    #[test]
    fn enter_inherits_indent_by_default_and_alt_i_toggles_it() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let toggle = KeyEvent::new(KeyCode::Char('i'), KeyModifiers::ALT);

        editor.paste(" \t本文");
        editor.key(enter, &stop);
        assert_eq!(editor.buffer_mut().line(1), " \t");

        editor.key(toggle, &stop);
        assert!(!editor.auto_indent);
        editor.key(enter, &stop);
        assert_eq!(editor.buffer_mut().line(2), "");

        editor.key(toggle, &stop);
        editor.paste("\t本文");
        editor.key(enter, &stop);
        assert_eq!(editor.buffer_mut().line(3), "\t");
    }

    #[test]
    fn search_replace_and_go_to_work_through_their_keys() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        editor.paste("先頭\n検索語\n末尾の検索語");
        let press = |editor: &mut Editor, code, mods| {
            editor.key(KeyEvent::new(code, mods), &stop);
        };
        use KeyCode::*;
        use KeyModifiers as Mods;

        press(&mut editor, Char('f'), Mods::CONTROL);
        editor.paste("検索語");
        press(&mut editor, Enter, Mods::NONE);
        assert_eq!(
            editor.buffer_mut().selection_range(),
            Some(((1, 0), (1, 3)))
        );
        press(&mut editor, F(3), Mods::NONE);
        assert_eq!(
            editor.buffer_mut().selection_range(),
            Some(((2, 3), (2, 6)))
        );
        press(&mut editor, F(3), Mods::SHIFT);
        assert_eq!(
            editor.buffer_mut().selection_range(),
            Some(((1, 0), (1, 3)))
        );

        press(&mut editor, Char('r'), Mods::CONTROL);
        editor.paste("検索語");
        press(&mut editor, Enter, Mods::NONE);
        editor.paste("置換後");
        press(&mut editor, Enter, Mods::NONE);
        assert_eq!(editor.buffer_mut().line(2), "末尾の置換後");

        press(&mut editor, Char('j'), Mods::ALT);
        editor.paste("2");
        press(&mut editor, Enter, Mods::NONE);
        assert_eq!(editor.buffer_mut().cursor_pos(), (1, 0));
        assert_eq!(editor.buffer_mut().selection_range(), None);
    }

    #[test]
    fn macro_keys_record_and_replay_editing_without_document_commands() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        let ctrl_shift = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        let record = KeyEvent::new(KeyCode::Char('M'), ctrl_shift);
        let play = KeyEvent::new(KeyCode::Char('L'), ctrl_shift);
        let alt_m = KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT);
        let alt_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT);

        editor.key(record, &stop);
        assert!(editor.is_recording());
        editor.paste("あ");
        editor.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE), &stop);
        editor.key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE), &stop);
        editor.key(alt_m, &stop);
        assert!(!editor.is_recording());
        assert_eq!(editor.documents.len(), 2);

        editor.key(play, &stop);
        editor.key(alt_l, &stop);
        assert_eq!(editor.documents.len(), 2);
        assert_eq!(editor.buffer_mut().line(0), "bあbあb");
        assert_eq!(
            editor.last_macro.as_ref().map(|m| m.script.as_str()),
            Some("editor.insert(\"あb\");\n")
        );
        // 2 回分の実行は、それぞれ Undo 1 回で戻る
        let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        editor.key(undo, &stop);
        assert_eq!(editor.buffer_mut().line(0), "bあb");
    }

    #[test]
    fn save_recreates_deleted_file_but_keeps_external_changes() {
        let dir = std::env::temp_dir().join(format!("vz_tui_deleted_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = normalized_path(&dir.join("a.txt")).unwrap();
        fs::write(
            &path, "abc
",
        )
        .unwrap();
        let mut editor = Editor::new(Vec::new());
        editor.documents = vec![Document {
            buffer: TextBuffer::from_file(&path).unwrap(),
            ..Document::default()
        }];
        editor.current = 0;
        editor.buffer_mut().insert_text("x");

        fs::write(
            &path,
            "changed outside
",
        )
        .unwrap();
        assert!(editor.save(&path).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "changed outside
"
        );

        fs::remove_file(&path).unwrap();
        editor.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "xabc
"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn macro_records_keys_as_script_and_saves_to_shared_file() {
        let stop = AtomicBool::new(false);
        let dir = std::env::temp_dir().join(format!("vz_tui_macro_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("macros2.ini");
        let mut editor = Editor::new(Vec::new());
        editor.use_macro_file(Some(file.clone()), || false);
        editor.paste("abc\ndef");
        editor.buffer_mut().set_cursor(0, 0);
        let press = |editor: &mut Editor, code, mods| {
            editor.key(KeyEvent::new(code, mods), &stop);
        };
        use KeyCode::*;
        use KeyModifiers as Mods;
        press(&mut editor, Char('m'), Mods::ALT);
        press(&mut editor, Home, Mods::NONE);
        press(&mut editor, Char('-'), Mods::NONE);
        press(&mut editor, Down, Mods::NONE);
        press(&mut editor, End, Mods::SHIFT);
        press(&mut editor, Char('m'), Mods::ALT);
        // 名前を入れて保存する
        assert!(matches!(
            editor.prompt.as_ref().map(|p| &p.action),
            Some(Action::SaveMacro)
        ));
        editor.paste("行頭");
        press(&mut editor, Enter, Mods::NONE);
        let list = MacroList::load_from(&file);
        assert_eq!(list.current.as_deref(), Some("行頭"));
        assert_eq!(
            list.macros[0].script,
            "editor.move_home();\neditor.insert(\"-\");\neditor.move_down();\neditor.key(\"Shift+End\");\n"
        );
        // 新しい起動でも、保存したマクロを実行できる
        let mut other = Editor::new(Vec::new());
        other.use_macro_file(Some(file.clone()), || false);
        other.paste("xy\nzw");
        other.buffer_mut().set_cursor(0, 1);
        press(&mut other, Char('l'), Mods::ALT);
        assert_eq!(other.buffer_mut().line(0), "-xy");
        assert_eq!(other.buffer_mut().selected_text().as_deref(), Some("w"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn macro_script_commands_and_escape_stop() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        editor.paste("foo\nbar");
        editor.last_macro = Some(CurrentMacro {
            name: String::new(),
            script: "editor.goto_line(2); editor.select_begin(); editor.move_end(); \
                     editor.message(editor.selected_text() + editor.line_count());"
                .into(),
        });
        editor.play_macro(&stop);
        assert_eq!(editor.message, "bar2");
        // 無限ループは ESC（停止の確認）で止まる
        editor.last_macro = Some(CurrentMacro {
            name: "loop".into(),
            script: "editor.insert(\"!\"); loop {}".into(),
        });
        // 何度か確かめた後に ESC が押されたことにする（insert の後）
        static CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        editor.escape_pressed = || CHECKS.fetch_add(1, Ordering::Relaxed) >= 5;
        editor.play_macro(&stop);
        assert!(
            editor.message.contains("ESC で停止しました"),
            "{}",
            editor.message
        );
        assert_eq!(editor.buffer_mut().line(1), "!");
        editor.key(
            KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
            &stop,
        );
        assert_eq!(editor.buffer_mut().line(1), "bar");
        assert_eq!(
            tui_key("Ctrl+Shift+Home"),
            Some(KeyEvent::new(
                KeyCode::Home,
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ))
        );
        assert_eq!(
            tui_key("Shift+a"),
            Some(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT))
        );
        assert_eq!(
            tui_key("Ctrl+ArrowLeft"),
            Some(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL))
        );
        assert_eq!(tui_key("Ctrl+Nothing"), None);
    }

    #[test]
    fn macro_switches_document_by_file_name() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        editor.key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
            &stop,
        );
        editor.documents[0].buffer.file_path = Some(PathBuf::from("dir-commic.txt"));
        editor.documents[1].buffer.file_path = Some(PathBuf::from("memo.txt"));
        editor.current = 0;
        editor.last_macro = Some(CurrentMacro {
            name: String::new(),
            script: "if editor.file_name() == \"dir-commic.txt\" && editor.switch_file(\"memo\") \
                     { editor.message(editor.file_name() + editor.switch_file(\"x.txt\")); }"
                .into(),
        });
        editor.play_macro(&stop);
        assert_eq!(editor.message, "memo.txtfalse");
        assert_eq!(editor.current, 1);
    }

    #[test]
    fn quitting_checks_inactive_documents_and_cancels_without_losing_edits() {
        let stop = AtomicBool::new(false);
        let mut editor = Editor::new(Vec::new());
        editor.paste("既存の編集");
        editor.key(
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
            &stop,
        );
        let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert!(!editor.key(quit, &stop));
        assert!(matches!(
            editor.prompt.as_ref().map(|prompt| &prompt.action),
            Some(Action::Quit)
        ));
        assert!(!editor.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &stop));
        assert_eq!(editor.documents[0].buffer.line(0), "既存の編集");
        assert!(editor.documents[0].buffer.dirty);
        assert!(!editor.key(quit, &stop));
        assert!(editor.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &stop));
    }
}
