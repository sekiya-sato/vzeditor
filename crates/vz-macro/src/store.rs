//! マクロの一覧（`<設定フォルダ>/vzeditor/macros2.ini`）。全プロセスで 1 つのファイルを共有する。
//!
//! 旧版のキーマクロ（`macros.ini`）は書き換えない。新しいファイルが無ければ、ロックを取って旧ファイルを
//! 変換して作る。移行後に旧版のプロセスが旧ファイルを変えたら（`legacy_stamp` と違う）、
//! 新しいファイルに無い名前と、旧ファイル側の日時が新しいマクロだけを取り込む（削除は反映しない）。
//!
//! ```text
//! version=2
//! current=見出し付け
//! legacy_stamp=1733990000123456789-512
//! [macro]
//! name=見出し付け
//! date=2026-12-12 10:00
//! lang=rhai
//! =editor.move_home();
//! =editor.insert("## ");
//! ```

use crate::legacy;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MACRO_FILE: &str = "macros2.ini";
const LEGACY_FILE: &str = "macros.ini";
const VERSION: &str = "2";
pub const LANG_RHAI: &str = "rhai";

/// マクロ一覧を保存するファイル。
pub fn macros_path() -> Option<PathBuf> {
    vz_config::settings::app_dir().map(|d| d.join(MACRO_FILE))
}

/// 旧版のキーマクロのファイル（同じフォルダの `macros.ini`）。
fn legacy_path(file: &Path) -> PathBuf {
    file.with_file_name(LEGACY_FILE)
}

/// 保存したマクロ 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroRecord {
    pub name: String,
    /// 記録・保存日時（例: `2026-11-29 12:34`）
    pub recorded_at: String,
    pub lang: String,
    pub script: String,
}

impl Default for MacroRecord {
    fn default() -> Self {
        Self {
            name: String::new(),
            recorded_at: String::new(),
            lang: LANG_RHAI.to_owned(),
            script: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MacroList {
    /// Shift+Ctrl+L で実行するマクロの名前
    pub current: Option<String>,
    /// 新しい順
    pub macros: Vec<MacroRecord>,
    /// 取り込んだときの旧ファイルの状態（更新日時のナノ秒-サイズ）
    pub legacy_stamp: Option<String>,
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
    /// 新しい形式のファイルを読む。`version=2` が無ければ旧形式として変換する。
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        let mut version = None;
        // 旧形式では `=` 行が 1 行 1 操作
        let mut steps: Vec<Vec<String>> = Vec::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line == "[macro]" {
                list.macros.push(MacroRecord::default());
                steps.push(Vec::new());
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(value) = decode(value) else {
                continue;
            };
            match (key, list.macros.last_mut()) {
                ("version", None) => version = Some(value),
                ("current", None) if !value.is_empty() => list.current = Some(value),
                ("legacy_stamp", None) if !value.is_empty() => list.legacy_stamp = Some(value),
                ("name", Some(m)) => m.name = value,
                ("date", Some(m)) => m.recorded_at = value,
                ("lang", Some(m)) => m.lang = value,
                ("", Some(_)) => {
                    if let Some(s) = steps.last_mut() {
                        s.push(value);
                    }
                }
                _ => {}
            }
        }
        let legacy = version.as_deref() != Some(VERSION);
        for (m, lines) in list.macros.iter_mut().zip(steps) {
            m.script = if legacy {
                legacy::convert(&lines)
            } else {
                lines.join("\n")
            };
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
        push_value(&mut text, "version", VERSION);
        if let Some(current) = &self.current {
            push_value(&mut text, "current", current);
        }
        if let Some(stamp) = &self.legacy_stamp {
            push_value(&mut text, "legacy_stamp", stamp);
        }
        for m in &self.macros {
            text.push_str("[macro]\n");
            push_value(&mut text, "name", &m.name);
            push_value(&mut text, "date", &m.recorded_at);
            push_value(&mut text, "lang", &m.lang);
            for line in m.script.split('\n') {
                push_value(&mut text, "", line);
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

    /// 旧ファイルのマクロを取り込む（新しいものだけ）。旧ファイルにしかない名前は、旧ファイルの順で先頭へ。
    fn import_legacy(&mut self, legacy: Self) {
        let mut added = Vec::new();
        for m in legacy.macros {
            match self.macros.iter_mut().find(|o| o.name == m.name) {
                Some(o) if m.recorded_at > o.recorded_at => *o = m,
                Some(_) => {}
                None => added.push(m),
            }
        }
        self.macros.splice(0..0, added);
        if self.current.as_ref().is_none_or(|c| self.get(c).is_none()) {
            self.current = legacy.current.filter(|c| self.get(c).is_some());
        }
    }

    /// 一覧を読む。新しいファイルが無い・旧ファイルが変わっていれば、ロックして取り込み、書き戻す。
    /// 読めなければ空の一覧。
    pub fn load_from(file: &Path) -> Self {
        Self::try_load_from(file).unwrap_or_default()
    }

    /// `load_from` と同じ。読めなければエラーを返す（ファイルが無いのは空の一覧）。
    pub fn try_load_from(file: &Path) -> io::Result<Self> {
        let read = read_list(file);
        let stamp = legacy_stamp(&legacy_path(file));
        match read {
            Ok(Some(list)) if stamp.is_none() || list.legacy_stamp == stamp => Ok(list),
            Ok(None) if stamp.is_none() => Ok(Self::default()),
            _ => Self::locked(file, |_| Ok(())),
        }
    }

    /// `file` を読み直して `edit` を当て、書き戻す。書き戻した後の一覧を返す。
    pub fn update(file: &Path, edit: MacroEdit) -> io::Result<Self> {
        Self::locked(file, |list| {
            if let MacroEdit::Replace { old, record } = edit {
                if old != record.name && list.get(&record.name).is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("「{}」という名前のマクロは既にあります", record.name),
                    ));
                }
            }
            list.apply(edit);
            Ok(())
        })
    }

    /// ロックを取り、読み直して（旧ファイルの取り込みを含む）`edit` を当て、変わっていれば書き戻す。
    fn locked(file: &Path, edit: impl FnOnce(&mut Self) -> io::Result<()>) -> io::Result<Self> {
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
        let legacy_file = legacy_path(file);
        let stamp = legacy_stamp(&legacy_file);
        let read = read_list(file)?;
        let mut list = read.clone().unwrap_or_default();
        if stamp.is_some() && list.legacy_stamp != stamp {
            // 旧版が書き込み中でも、旧版は一時ファイルから置き換えるので、読めたものは完全
            let legacy = fs::read_to_string(&legacy_file)
                .map(|t| Self::parse(&t))
                .unwrap_or_default();
            list.import_legacy(legacy);
            list.legacy_stamp = stamp;
        }
        edit(&mut list)?;
        if read.as_ref() != Some(&list) {
            let temp = file.with_extension(format!("ini.{}.tmp", std::process::id()));
            fs::write(&temp, list.serialize())?;
            if let Err(e) = fs::rename(&temp, file) {
                let _ = fs::remove_file(&temp);
                return Err(e);
            }
        }
        Ok(list)
    }
}

/// 新しい形式のファイルを読む（無ければ None）。
fn read_list(file: &Path) -> io::Result<Option<MacroList>> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(MacroList::parse(&text))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 旧ファイルの状態（更新日時のナノ秒-サイズ）。無ければ None。
fn legacy_stamp(file: &Path) -> Option<String> {
    let meta = fs::metadata(file).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(format!("{modified}-{}", meta.len()))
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

    fn record(name: &str, date: &str, script: &str) -> MacroRecord {
        MacroRecord {
            name: name.to_owned(),
            recorded_at: date.to_owned(),
            script: script.to_owned(),
            ..MacroRecord::default()
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("vz_macro_store_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_serialize_round_trip_with_escapes() {
        let mut list = MacroList::default();
        list.apply(MacroEdit::Save(&record(
            "a",
            "2026-12-01 10:00",
            "editor.insert(\"x=\\\\y\");\n// [macro]\n\nlet a = 1;\r",
        )));
        list.apply(MacroEdit::Save(&record("名前 b", "2026-12-01 10:01", "")));
        list.legacy_stamp = Some("1-2".into());
        let text = list.serialize();
        assert!(text.starts_with("version=2\n"));
        assert_eq!(MacroList::parse(&text), list);
        assert_eq!(list.current.as_deref(), Some("名前 b"));
    }

    #[test]
    fn test_parse_old_format_converts_steps() {
        let old =
            "current=見出し\n[macro]\nname=見出し\ndate=2026-11-29 12:34\n=K - Home\n=T ## \n";
        let list = MacroList::parse(old);
        assert_eq!(list.current.as_deref(), Some("見出し"));
        let m = list.get("見出し").unwrap();
        assert_eq!(m.recorded_at, "2026-11-29 12:34");
        assert_eq!(m.lang, LANG_RHAI);
        assert_eq!(m.script, "editor.move_home();\neditor.insert(\"## \");\n");
    }

    #[test]
    fn test_replace_keeps_position_and_follows_current() {
        let mut list = MacroList::default();
        for name in ["a", "b", "c"] {
            list.apply(MacroEdit::Save(&record(name, "", "")));
        }
        list.apply(MacroEdit::Select("b"));
        list.apply(MacroEdit::Replace {
            old: "b",
            record: &record("d", "", "x"),
        });
        let names: Vec<&str> = list.macros.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["c", "d", "a"]);
        assert_eq!(list.current.as_deref(), Some("d"));
        list.apply(MacroEdit::Remove("d"));
        assert_eq!(list.current, None);
    }

    #[test]
    fn test_migrates_legacy_file_once_without_touching_it() {
        let dir = TempDir::new("migrate");
        let file = dir.0.join(MACRO_FILE);
        let legacy = dir.0.join(LEGACY_FILE);
        let old = "current=a\n[macro]\nname=a\ndate=2026-11-01 00:00\n=K - Home\n";
        fs::write(&legacy, old).unwrap();

        let list = MacroList::load_from(&file);
        assert_eq!(list.current.as_deref(), Some("a"));
        assert_eq!(list.macros[0].script, "editor.move_home();\n");
        assert!(file.exists());
        // 旧ファイルはそのまま
        assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        // 2 回目は読むだけ（書き換えない）
        let written = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(MacroList::load_from(&file), list);
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), written);

        // 新しい版で編集した後に、旧版が旧ファイルへ足した・直したマクロは取り込む
        let mine = MacroList::update(
            &file,
            MacroEdit::Save(&record("mine", "2026-12-12 10:00", "editor.move_end();")),
        )
        .unwrap();
        assert_eq!(mine.macros.len(), 2);
        fs::write(
            &legacy,
            "current=a\n[macro]\nname=old\ndate=2026-12-12 11:00\n=T o\n\
             [macro]\nname=a\ndate=2026-12-12 11:00\n=K - End\n",
        )
        .unwrap();
        let list = MacroList::load_from(&file);
        let names: Vec<&str> = list.macros.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["old", "mine", "a"]);
        assert_eq!(list.get("a").unwrap().script, "editor.move_end();\n");
        // 新しい版の current（mine）を保つ
        assert_eq!(list.current.as_deref(), Some("mine"));
        assert_eq!(MacroList::load_from(&file), list);
        // 一時ファイルは残らない（新旧のファイルとロックだけ）
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }

    #[test]
    fn test_update_rejects_duplicate_rename_and_no_legacy_means_no_file() {
        let dir = TempDir::new("update");
        let file = dir.0.join(MACRO_FILE);
        assert_eq!(MacroList::load_from(&file), MacroList::default());
        assert!(!file.exists());
        MacroList::update(&file, MacroEdit::Save(&record("x", "", "1"))).unwrap();
        MacroList::update(&file, MacroEdit::Save(&record("y", "", "2"))).unwrap();
        let duplicate = MacroList::update(
            &file,
            MacroEdit::Replace {
                old: "y",
                record: &record("x", "", "3"),
            },
        );
        assert_eq!(duplicate.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(MacroList::load_from(&file).macros.len(), 2);
    }
}
