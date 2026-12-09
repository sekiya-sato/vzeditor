//! キーマクロの一覧（`<設定フォルダ>/vzeditor/macros.ini`）。全プロセスで 1 つのファイルを共有する。
//!
//! 操作の中身（1 行 1 操作）は画面側が決める文字列で、ここでは改行などをエスケープして保存するだけ。
//! 新しく保存したものが先頭。`current` は Shift+Ctrl+L で実行するマクロ（最後に保存・読み込みしたもの）。
//!
//! ```text
//! current=見出し付け
//! [macro]
//! name=見出し付け
//! date=2026-11-29 12:34
//! =K - Home
//! =T ##
//! ```

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

const MACRO_FILE: &str = "macros.ini";

/// マクロ一覧を保存するファイル。
pub fn macros_path() -> Option<PathBuf> {
    crate::settings::app_dir().map(|d| d.join(MACRO_FILE))
}

/// 保存したキーマクロ 1 件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MacroRecord {
    pub name: String,
    /// 記録日時（例: `2026-11-29 12:34`）
    pub recorded_at: String,
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MacroList {
    /// Shift+Ctrl+L で実行するマクロの名前
    pub current: Option<String>,
    /// 新しい順
    pub macros: Vec<MacroRecord>,
}

/// 一覧への変更。
#[derive(Debug, Clone, Copy)]
pub enum MacroEdit<'a> {
    /// 同じ名前があれば置き換えて先頭へ。実行するマクロにもする
    Save(&'a MacroRecord),
    /// 実行するマクロにする（読み込み）
    Select(&'a str),
    Remove(&'a str),
    /// 編集: `old` の位置のまま置き換える（名前の変更を含む）。`old` が無ければ先頭へ。
    /// 実行するマクロだったら新しい名前を追う
    Replace {
        old: &'a str,
        record: &'a MacroRecord,
    },
}

impl MacroList {
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line == "[macro]" {
                list.macros.push(MacroRecord::default());
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(value) = decode(value) else {
                continue;
            };
            match (key, list.macros.last_mut()) {
                ("current", None) if !value.is_empty() => list.current = Some(value),
                ("name", Some(m)) => m.name = value,
                ("date", Some(m)) => m.recorded_at = value,
                ("", Some(m)) => m.steps.push(value),
                _ => {}
            }
        }
        // 名前の無いもの・重複は捨てる（先に書かれた方を残す）
        let mut seen: Vec<String> = Vec::new();
        list.macros.retain(|m| {
            let keep = !m.name.is_empty() && !seen.contains(&m.name);
            if keep {
                seen.push(m.name.clone());
            }
            keep
        });
        list
    }

    pub fn serialize(&self) -> String {
        let mut text = String::new();
        if let Some(current) = &self.current {
            push_value(&mut text, "current", current);
        }
        for m in &self.macros {
            text.push_str("[macro]\n");
            push_value(&mut text, "name", &m.name);
            push_value(&mut text, "date", &m.recorded_at);
            for step in &m.steps {
                push_value(&mut text, "", step);
            }
        }
        text
    }

    pub fn get(&self, name: &str) -> Option<&MacroRecord> {
        self.macros.iter().find(|m| m.name == name)
    }

    /// 実行するマクロ（`current` が一覧に無ければ None）。
    pub fn current_macro(&self) -> Option<&MacroRecord> {
        self.current.as_deref().and_then(|name| self.get(name))
    }

    pub fn apply(&mut self, edit: MacroEdit) {
        match edit {
            MacroEdit::Save(record) => {
                self.macros.retain(|m| m.name != record.name);
                self.macros.insert(0, record.clone());
                self.current = Some(record.name.clone());
            }
            MacroEdit::Select(name) => {
                if self.get(name).is_some() {
                    self.current = Some(name.to_owned());
                }
            }
            MacroEdit::Remove(name) => {
                self.macros.retain(|m| m.name != name);
                if self.current.as_deref() == Some(name) {
                    self.current = None;
                }
            }
            MacroEdit::Replace { old, record } => {
                // 新しい名前の別のマクロは消す（名前の重複を残さない）
                self.macros
                    .retain(|m| m.name == old || m.name != record.name);
                match self.macros.iter().position(|m| m.name == old) {
                    Some(i) => self.macros[i] = record.clone(),
                    None => self.macros.insert(0, record.clone()),
                }
                if self.current.as_deref() == Some(old) {
                    self.current = Some(record.name.clone());
                }
            }
        }
    }

    /// 読めなければ空の一覧。
    pub fn load_from(file: &Path) -> Self {
        fs::read_to_string(file)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// `file` を読み直して `edit` を当て、書き戻す。書き戻した後の一覧を返す。
    pub fn update(file: &Path, edit: MacroEdit) -> io::Result<Self> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        // 置き換えるファイルとは別のファイルで、読み込みから書き戻しまでを排他する。
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(file.with_extension("lock"))?;
        lock.lock()?;
        let mut list = match fs::read_to_string(file) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e),
        };
        if let MacroEdit::Replace { old, record } = edit {
            if old != record.name && list.get(&record.name).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("「{}」という名前のキーマクロは既にあります", record.name),
                ));
            }
        }
        list.apply(edit);
        let temp = file.with_extension(format!("ini.{}.tmp", std::process::id()));
        fs::write(&temp, list.serialize())?;
        if let Err(e) = fs::rename(&temp, file) {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        Ok(list)
    }
}

/// 記録日時に使う今の日時（ローカル時刻）。
pub fn now_label() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

fn push_value(text: &mut String, key: &str, value: &str) {
    text.push_str(key);
    text.push('=');
    text.push_str(
        &value
            .replace('\\', "\\\\")
            .replace('\r', "\\r")
            .replace('\n', "\\n"),
    );
    text.push('\n');
}

fn decode(value: &str) -> Option<String> {
    let mut text = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        text.push(if ch == '\\' {
            match chars.next()? {
                '\\' => '\\',
                'r' => '\r',
                'n' => '\n',
                _ => return None,
            }
        } else {
            ch
        });
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, steps: &[&str]) -> MacroRecord {
        MacroRecord {
            name: name.to_owned(),
            recorded_at: "2026-11-29 12:34".to_owned(),
            steps: steps.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn test_serialize_round_trip_with_escapes() {
        let mut list = MacroList::default();
        list.apply(MacroEdit::Save(&record("a", &["K - Home", "T x=\\y\r\n"])));
        list.apply(MacroEdit::Save(&record("名前 b", &["T [macro]", "T "])));
        assert_eq!(MacroList::parse(&list.serialize()), list);
        assert_eq!(list.current.as_deref(), Some("名前 b"));
        assert_eq!(list.macros[0].name, "名前 b");
        assert_eq!(MacroList::parse(""), MacroList::default());
    }

    #[test]
    fn test_save_same_name_replaces_and_remove_clears_current() {
        let mut list = MacroList::default();
        list.apply(MacroEdit::Save(&record("a", &["T 1"])));
        list.apply(MacroEdit::Save(&record("b", &["T 2"])));
        list.apply(MacroEdit::Save(&record("a", &["T 3"])));
        assert_eq!(list.macros.len(), 2);
        assert_eq!(list.macros[0].steps, ["T 3"]);
        list.apply(MacroEdit::Select("b"));
        assert_eq!(list.current_macro().map(|m| m.name.as_str()), Some("b"));
        list.apply(MacroEdit::Select("無い"));
        assert_eq!(list.current.as_deref(), Some("b"));
        list.apply(MacroEdit::Remove("b"));
        assert_eq!(list.current, None);
        assert_eq!(list.macros.len(), 1);
    }

    #[test]
    fn test_replace_keeps_position_and_follows_current() {
        let mut list = MacroList::default();
        list.apply(MacroEdit::Save(&record("a", &["T 1"])));
        list.apply(MacroEdit::Save(&record("b", &["T 2"])));
        list.apply(MacroEdit::Save(&record("c", &["T 3"])));
        list.apply(MacroEdit::Select("b"));
        // b を d に名前を変えて編集: 位置（2 番目）のまま、実行するマクロも追う
        list.apply(MacroEdit::Replace {
            old: "b",
            record: &record("d", &["T 4"]),
        });
        let names: Vec<&str> = list.macros.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["c", "d", "a"]);
        assert_eq!(list.macros[1].steps, ["T 4"]);
        assert_eq!(list.current.as_deref(), Some("d"));
        // 消えていたものは先頭へ
        list.apply(MacroEdit::Replace {
            old: "無い",
            record: &record("e", &["T 5"]),
        });
        assert_eq!(list.macros[0].name, "e");
        assert_eq!(list.current.as_deref(), Some("d"));
    }

    #[test]
    fn test_update_merges_macros_saved_by_other_process() {
        let dir = std::env::temp_dir().join(format!("vz_macros_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join(MACRO_FILE);
        MacroList::update(&file, MacroEdit::Save(&record("other", &["T o"]))).unwrap();
        let mine = MacroList::update(&file, MacroEdit::Save(&record("mine", &["T m"]))).unwrap();
        assert_eq!(mine.macros.len(), 2);
        let duplicate = MacroList::update(
            &file,
            MacroEdit::Replace {
                old: "",
                record: &record("other", &["T changed"]),
            },
        );
        assert_eq!(duplicate.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(MacroList::load_from(&file), mine);
        // 一時ファイルは残らない（macros.ini と lock だけ）
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
