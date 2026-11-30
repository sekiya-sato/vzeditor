use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use vz_core::buffer::{file_stamp, TextBuffer};
use vz_core::huge::search::{self, Matcher};
use vz_core::search::{SearchOptions, SearchPattern, TextRange};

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
            Action::Close => "この文書の変更を破棄して閉じますか (y/N)",
            Action::Quit => "未保存の文書をすべて破棄して終了しますか (y/N)",
        }
    }

    pub fn is_confirm(&self) -> bool {
        matches!(self.action, Action::Close | Action::Quit)
    }
}

pub(super) struct Editor {
    pub documents: Vec<Document>,
    pub current: usize,
    pub message: String,
    pub prompt: Option<Prompt>,
    pub help: bool,
    pub help_top: usize,
    pub page_lines: usize,
    clipboard: Option<String>,
    search: Option<SearchPattern>,
}

impl Editor {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let mut editor = Self {
            documents: Vec::new(),
            current: 0,
            message: String::new(),
            prompt: None,
            help: false,
            help_top: 0,
            page_lines: 1,
            clipboard: None,
            search: None,
        };
        let mut errors = Vec::new();
        for path in paths {
            if let Err(err) = editor.open(&path) {
                errors.push(format!("{}: {err}", path.display()));
            }
        }
        if editor.documents.is_empty() {
            editor.documents.push(Document::default());
        }
        editor.current = 0;
        editor.message = errors.join(" / ");
        editor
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
            if file_stamp(&path) != buffer.disk_stamp {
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
        if self.help {
            match key.code {
                KeyCode::Esc | KeyCode::F(1) => self.help = false,
                KeyCode::Up => self.help_top = self.help_top.saturating_sub(1),
                KeyCode::Down => {
                    self.help_top = (self.help_top + 1).min(super::screen::HELP.len() - 1)
                }
                _ => {}
            }
            return false;
        }
        if self.prompt.is_some() {
            return self.prompt_key(key, stop);
        }

        self.message.clear();
        use KeyCode::*;
        use KeyModifiers as Mods;
        match (key.code, key.modifiers) {
            (F(1), _) => {
                self.help = true;
                self.help_top = 0;
            }
            (Char('n'), Mods::CONTROL) => {
                self.documents.push(Document::default());
                self.current = self.documents.len() - 1;
            }
            (Char('o'), Mods::CONTROL) => self.start_prompt(Action::Open),
            (Char('s'), Mods::CONTROL) => {
                if let Some(path) = self.buffer_mut().file_path.clone() {
                    if let Err(err) = self.save(&path) {
                        self.message = format!("保存: {err}");
                    }
                } else {
                    self.start_prompt(Action::SaveAs);
                }
            }
            (F(8), _) => self.start_prompt(Action::SaveAs),
            (Char('w'), Mods::CONTROL) => {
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
            (F(5), _) => {
                self.current = (self.current + self.documents.len() - 1) % self.documents.len()
            }
            (F(6), _) => self.current = (self.current + 1) % self.documents.len(),
            (Char('f'), Mods::CONTROL) => self.start_prompt(Action::Search),
            (Char('g'), Mods::CONTROL) => self.start_prompt(Action::GoTo),
            (F(3), mods) => {
                self.find(mods.contains(Mods::SHIFT), stop);
            }
            (F(4), _) => self.start_prompt(Action::ReplaceSearch),
            (Char('a'), Mods::CONTROL) => self.buffer_mut().select_all(),
            (Char('c' | 'x'), Mods::CONTROL) => {
                if let Some(text) = self.buffer_mut().selected_text() {
                    self.clipboard = Some(text);
                    if key.code == Char('x') {
                        self.buffer_mut().delete_selection();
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
            (Enter, Mods::NONE) => self.buffer_mut().insert_newline(),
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
