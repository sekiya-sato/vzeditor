use chrono::{DateTime, Local};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivePane {
    Left,
    Right,
}

impl ActivePane {
    pub fn toggled(self) -> Self {
        match self {
            ActivePane::Left => ActivePane::Right,
            ActivePane::Right => ActivePane::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    NameAsc,
    NameDesc,
    ModifiedAsc,
    ModifiedDesc,
    SizeAsc,
    SizeDesc,
    ExtAsc,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            SortMode::NameAsc | SortMode::NameDesc => SortMode::ModifiedDesc,
            SortMode::ModifiedAsc | SortMode::ModifiedDesc => SortMode::SizeDesc,
            SortMode::SizeAsc | SortMode::SizeDesc => SortMode::ExtAsc,
            SortMode::ExtAsc => SortMode::NameAsc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortMode::NameAsc | SortMode::NameDesc => "名前順",
            SortMode::ModifiedAsc | SortMode::ModifiedDesc => "更新順",
            SortMode::SizeAsc | SortMode::SizeDesc => "サイズ順",
            SortMode::ExtAsc => "拡張子順",
        }
    }
}

#[derive(Clone, Copy)]
pub enum SortColumn {
    Name,
    Size,
    Modified,
}

impl SortColumn {
    fn modes(self) -> (SortMode, SortMode) {
        match self {
            Self::Name => (SortMode::NameAsc, SortMode::NameDesc),
            Self::Size => (SortMode::SizeAsc, SortMode::SizeDesc),
            Self::Modified => (SortMode::ModifiedAsc, SortMode::ModifiedDesc),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub modified_str: String,
}

pub struct FilerPane {
    pub current_dir: PathBuf,
    pub entries: Vec<FileEntry>,
    pub cursor: usize,
    pub scroll_y: f32,
    pub need_scroll_to_cursor: bool,
    pub marked: HashSet<PathBuf>,
    pub sort_mode: SortMode,
    header_sort_active: bool,
    /// 一覧を読んだときのフォルダの更新日時（項目の増減を知るため）
    dir_modified: Option<SystemTime>,
}

impl FilerPane {
    pub fn new(initial_dir: PathBuf) -> Self {
        let dir = fs::canonicalize(&initial_dir).unwrap_or(initial_dir);
        let mut pane = Self {
            current_dir: dir,
            entries: Vec::new(),
            cursor: 0,
            scroll_y: 0.0,
            need_scroll_to_cursor: false,
            marked: HashSet::new(),
            sort_mode: SortMode::NameAsc,
            header_sort_active: false,
            dir_modified: None,
        };
        let _ = pane.refresh();
        pane
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        let prev_name = self.entries.get(self.cursor).map(|e| e.name.clone());
        // 読んでいる間の変更を見落とさないよう、先に調べる
        let dir_modified = modified_time(&self.current_dir);
        let mut entries: Vec<FileEntry> = Vec::new();

        // Add parent directory entry `..` unless at filesystem root
        if let Some(parent) = self.current_dir.parent() {
            entries.push(FileEntry {
                name: "..".to_string(),
                path: parent.to_path_buf(),
                is_dir: true,
                is_parent: true,
                size: 0,
                modified: None,
                modified_str: String::new(),
            });
        }

        let mut children: Vec<FileEntry> = Vec::new();
        for dir_entry in fs::read_dir(&self.current_dir)? {
            let Ok(entry) = dir_entry else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = fs::metadata(&path).or_else(|_| entry.metadata());
            let (is_dir, size, modified) = match meta {
                Ok(m) => (m.is_dir(), m.len(), m.modified().ok()),
                Err(_) => (false, 0, None),
            };
            let modified_str = modified
                .map(format_system_time)
                .unwrap_or_else(|| "----/--/-- --:--".to_string());
            children.push(FileEntry {
                name,
                path,
                is_dir,
                is_parent: false,
                size,
                modified,
                modified_str,
            });
        }

        sort_entries(&mut children, self.sort_mode);
        entries.extend(children);

        // Remove marks for paths that no longer exist in this directory
        if !self.marked.is_empty() {
            let valid_paths: HashSet<&Path> = entries
                .iter()
                .filter(|e| !e.is_parent)
                .map(|e| e.path.as_path())
                .collect();
            self.marked.retain(|p| valid_paths.contains(p.as_path()));
        }

        self.entries = entries;
        self.dir_modified = dir_modified;

        // Restore cursor on previously focused item if present
        if let Some(name) = prev_name {
            if let Some(idx) = self.entries.iter().position(|e| e.name == name) {
                self.cursor = idx;
            }
        }
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        Ok(())
    }

    pub fn enter_dir(&mut self, dir: PathBuf) -> io::Result<()> {
        let canonical = fs::canonicalize(&dir).unwrap_or(dir);
        let prev_dir = std::mem::replace(&mut self.current_dir, canonical);
        let marked = std::mem::take(&mut self.marked);
        if let Err(e) = self.refresh() {
            // 一覧・カーソルは読めたときだけ変わるので、残りを戻せば元の表示になる
            self.current_dir = prev_dir;
            self.marked = marked;
            return Err(e);
        }
        // 前のフォルダのカーソル位置と同じ名前があっても、先頭から始める
        self.cursor = 0;
        self.scroll_y = 0.0;
        self.need_scroll_to_cursor = true;
        Ok(())
    }

    /// `name` の項目へカーソルを移す（無ければ動かさない）。
    pub fn select_name(&mut self, name: &str) {
        if let Some(idx) = self.entries.iter().position(|e| e.name == name) {
            self.cursor = idx;
            self.need_scroll_to_cursor = true;
        }
    }

    pub fn go_parent(&mut self) -> io::Result<bool> {
        let Some(parent) = self.current_dir.parent().map(|p| p.to_path_buf()) else {
            return Ok(false);
        };
        let old_name = self
            .current_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        self.enter_dir(parent)?;
        if let Some(name) = old_name {
            self.select_name(&name);
        }
        Ok(true)
    }

    pub fn selected_entry(&self) -> Option<&FileEntry> {
        self.entries.get(self.cursor)
    }

    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.need_scroll_to_cursor = true;
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.entries.len() {
            self.cursor += 1;
            self.need_scroll_to_cursor = true;
        }
    }

    pub fn move_page_up(&mut self, page_rows: usize) {
        self.cursor = self.cursor.saturating_sub(page_rows.max(1));
        self.need_scroll_to_cursor = true;
    }

    pub fn move_page_down(&mut self, page_rows: usize) {
        if !self.entries.is_empty() {
            self.cursor = (self.cursor + page_rows.max(1)).min(self.entries.len() - 1);
            self.need_scroll_to_cursor = true;
        }
    }

    pub fn move_top(&mut self) {
        self.cursor = 0;
        self.need_scroll_to_cursor = true;
    }

    pub fn move_bottom(&mut self) {
        if !self.entries.is_empty() {
            self.cursor = self.entries.len() - 1;
            self.need_scroll_to_cursor = true;
        }
    }

    /// Toggle mark on the current entry (`Space` key) and advance cursor down.
    pub fn toggle_mark_and_advance(&mut self) {
        if let Some(entry) = self.entries.get(self.cursor) {
            if !entry.is_parent && !self.marked.remove(&entry.path) {
                self.marked.insert(entry.path.clone());
            }
        }
        self.move_down();
    }

    pub fn cycle_sort(&mut self) -> SortMode {
        self.header_sort_active = false;
        self.sort_mode = self.sort_mode.next();
        let _ = self.refresh();
        self.need_scroll_to_cursor = true;
        self.sort_mode
    }

    pub fn column_sort_descending(&self, column: SortColumn) -> Option<bool> {
        let (ascending, descending) = column.modes();
        if !self.header_sort_active {
            None
        } else if self.sort_mode == ascending {
            Some(false)
        } else if self.sort_mode == descending {
            Some(true)
        } else {
            None
        }
    }

    pub fn sort_by_column(&mut self, column: SortColumn) {
        let (ascending, descending) = column.modes();
        self.sort_mode = if self.column_sort_descending(column) == Some(false) {
            descending
        } else {
            ascending
        };
        self.header_sort_active = true;

        let selected = self.selected_entry().map(|entry| entry.path.clone());
        let first_child = usize::from(self.entries.first().is_some_and(|entry| entry.is_parent));
        sort_entries(&mut self.entries[first_child..], self.sort_mode);
        if let Some(path) = selected {
            if let Some(cursor) = self.entries.iter().position(|entry| entry.path == path) {
                self.cursor = cursor;
                self.need_scroll_to_cursor = true;
            }
        }
    }

    fn refresh_or_leave(&mut self) {
        if self.refresh().is_ok() || self.current_dir.is_dir() {
            return;
        }
        let parent = self.current_dir.ancestors().find(|d| d.is_dir());
        if let Some(parent) = parent.map(Path::to_path_buf) {
            let _ = self.enter_dir(parent);
        }
    }

    /// Returns all marked entries, or if none are marked, the entry under the cursor (excluding `..`).
    pub fn target_entries(&self) -> Vec<FileEntry> {
        if !self.marked.is_empty() {
            self.entries
                .iter()
                .filter(|e| !e.is_parent && self.marked.contains(&e.path))
                .cloned()
                .collect()
        } else {
            self.selected_entry()
                .filter(|e| !e.is_parent)
                .cloned()
                .into_iter()
                .collect()
        }
    }
}

pub struct FilerState {
    pub left: FilerPane,
    pub right: FilerPane,
    pub active: ActivePane,
}

impl FilerState {
    pub fn new(initial_dir: PathBuf) -> Self {
        Self {
            left: FilerPane::new(initial_dir.clone()),
            right: FilerPane::new(initial_dir),
            active: ActivePane::Left,
        }
    }

    pub fn active_pane(&self) -> &FilerPane {
        match self.active {
            ActivePane::Left => &self.left,
            ActivePane::Right => &self.right,
        }
    }

    pub fn active_pane_mut(&mut self) -> &mut FilerPane {
        match self.active {
            ActivePane::Left => &mut self.left,
            ActivePane::Right => &mut self.right,
        }
    }

    pub fn inactive_pane(&self) -> &FilerPane {
        match self.active {
            ActivePane::Left => &self.right,
            ActivePane::Right => &self.left,
        }
    }

    /// 両方の窓を読み直す。表示中のフォルダが無くなっていれば、残っている上のフォルダへ移る。
    pub fn refresh_both(&mut self) {
        self.left.refresh_or_leave();
        self.right.refresh_or_leave();
    }

    /// 表示中のフォルダで項目が増減した（またはフォルダが無くなった）窓だけを読み直す。
    pub fn refresh_changed(&mut self) {
        for pane in [&mut self.left, &mut self.right] {
            if modified_time(&pane.current_dir) != pane.dir_modified {
                pane.refresh_or_leave();
            }
        }
    }
}

fn modified_time(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn sort_entries(entries: &mut [FileEntry], mode: SortMode) {
    // 比較ごとに小文字化しないよう、キーを 1 回だけ作って並べる（安定ソート）。
    // フォルダを常にファイルより前に置く（classic VZ / FDclone style）。
    match mode {
        SortMode::NameAsc => {
            entries.sort_by_cached_key(|e| (Reverse(e.is_dir), e.name.to_lowercase()))
        }
        SortMode::NameDesc => {
            entries.sort_by_cached_key(|e| (Reverse(e.is_dir), Reverse(e.name.to_lowercase())))
        }
        SortMode::ModifiedAsc => sort_entries_by(entries, |e| (e.modified.is_none(), e.modified)),
        SortMode::ModifiedDesc => sort_entries_by(entries, |e| Reverse(e.modified)),
        SortMode::SizeAsc => sort_entries_by(entries, |e| e.size),
        SortMode::SizeDesc => sort_entries_by(entries, |e| Reverse(e.size)),
        SortMode::ExtAsc => sort_entries_by(entries, |e| {
            Path::new(&e.name)
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_lowercase()
        }),
    }
}

fn sort_entries_by<K: Ord>(entries: &mut [FileEntry], key: impl Fn(&FileEntry) -> K) {
    entries.sort_by_cached_key(|e| (Reverse(e.is_dir), key(e), e.name.to_lowercase()));
}

fn format_system_time(st: SystemTime) -> String {
    let dt: DateTime<Local> = st.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

pub fn format_size(size: u64) -> String {
    if size < 10_000 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} K", size as f64 / 1024.0)
    } else if size < 1024 * 1024 * 1024 {
        format!("{:.1} M", size as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} G", size as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn validate_single_name(name: &str) -> io::Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || (cfg!(windows) && !is_valid_windows_name(trimmed))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "無効なファイル名です",
        ));
    }
    Ok(trimmed)
}

/// Windows で使える名前か。`:` は別のドライブや代替データストリームを指してしまう。
fn is_valid_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = |prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered("COM")
        || numbered("LPT");
    !reserved
        && !name.ends_with('.')
        && !name.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c))
}

/// 1 回のコピー・移動の間に持ち回る状態。
struct Job<'a> {
    /// 真になったら、処理中のファイルが終わったところで中止する
    cancel: &'a AtomicBool,
    /// 別のドライブへの移動（更新日時も写す）
    is_move: bool,
    /// 宛先に作れなかったリンク
    failed_links: Vec<String>,
}

impl Job<'_> {
    fn check_cancel(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "中止しました"));
        }
        Ok(())
    }

    /// リンクそのものを写す。ただし、ファイルへのリンクは中身を写す。
    fn copy_item(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        self.check_cancel()?;
        let ty = fs::symlink_metadata(src)?.file_type();
        if ty.is_dir() {
            self.copy_dir(src, dst)
        } else if ty.is_symlink() && !src.is_file() {
            // フォルダへのリンクをたどると、循環や余分なコピーになる
            if let Err(e) = replace_file(dst, |out| copy_link(src, &ty, out)) {
                self.failed_links.push(format!("{}（{e}）", src.display()));
            }
            Ok(())
        } else {
            self.copy_file(src, dst)
        }
    }

    /// `src` の中身を `dst` へ写す（`src` 自身がリンクならリンク先の中身）。
    fn copy_dir(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            self.copy_item(&entry.path(), &dst.join(entry.file_name()))?;
        }
        self.keep_time(src, dst);
        Ok(())
    }

    fn copy_file(&self, src: &Path, dst: &Path) -> io::Result<()> {
        replace_file(dst, |out| fs::copy(src, out).map(|_| ()))?;
        self.keep_time(src, dst);
        Ok(())
    }

    /// 移動なら更新日時を引き継ぐ（Windows のファイルは `fs::copy` が引き継ぐ）。
    fn keep_time(&self, src: &Path, dst: &Path) {
        if cfg!(unix) && self.is_move {
            if let (Some(time), Ok(file)) = (modified_time(src), fs::File::open(dst)) {
                let _ = file.set_modified(time);
            }
        }
    }

    fn finish(self) -> io::Result<()> {
        if self.failed_links.is_empty() {
            return Ok(());
        }
        let kept = if self.is_move {
            "。移動元は残しました"
        } else {
            ""
        };
        Err(io::Error::other(format!(
            "リンクを作れません（ほかはコピー済み{kept}）: {}",
            self.failed_links.join("、")
        )))
    }
}

#[cfg(unix)]
fn copy_link(src: &Path, _ty: &fs::FileType, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(src)?, dst)
}

#[cfg(windows)]
fn copy_link(src: &Path, ty: &fs::FileType, dst: &Path) -> io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file, FileTypeExt};
    let target = fs::read_link(src)?;
    if ty.is_symlink_dir() {
        symlink_dir(target, dst)
    } else {
        symlink_file(target, dst)
    }
}

/// `write` で `dst` を作る。同名があれば、作り終えてから置き換える（途中で失敗しても元の内容を残す）。
fn replace_file(dst: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let replace = fs::symlink_metadata(dst).is_ok();
    let out = if replace {
        dst.with_file_name(format!(".vzcopy-{}.tmp", std::process::id()))
    } else {
        dst.to_path_buf()
    };
    let result = write(&out).and_then(|()| {
        if replace {
            fs::rename(&out, dst)
        } else {
            Ok(())
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&out);
    }
    result
}

/// コピー・移動（`op` は "コピー" / "移動"）の前の確認。宛先のパスを返す。
fn check_transfer(src: &Path, dst_dir: &Path, op: &str) -> io::Result<PathBuf> {
    let name = src.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{op}元ファイル名が取得できません"),
        )
    })?;
    if !dst_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{op}先のフォルダがありません: {}", dst_dir.display()),
        ));
    }
    let dst = dst_dir.join(name);

    let canon_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let canon_dst_dir = fs::canonicalize(dst_dir).unwrap_or_else(|_| dst_dir.to_path_buf());
    if canon_src == canon_dst_dir.join(name) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{op}元と{op}先が同じです"),
        ));
    }
    if src.is_dir() && canon_dst_dir.starts_with(&canon_src) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("ディレクトリを自身の配下へ{op}できません"),
        ));
    }
    Ok(dst)
}

/// `src` を `dst_dir` へコピー（移動）すると上書きされるファイルと、統合されるフォルダの名前
/// （`dst_dir` からの相対）。上書きや統合ができない同名の項目があればエラー。
pub fn transfer_conflicts(src: &Path, dst_dir: &Path, is_move: bool) -> io::Result<Vec<String>> {
    let op = if is_move { "移動" } else { "コピー" };
    let dst = check_transfer(src, dst_dir, op)?;
    let mut found = Vec::new();
    if fs::symlink_metadata(&dst).is_ok() && src.is_dir() {
        found.push(format!(
            "{}（フォルダを統合）",
            relative_name(&dst, dst_dir)
        ));
    }
    // コピーでは、選んだ項目そのものがリンクならリンク先の中身を写す
    collect_conflicts(src, &dst, dst_dir, !is_move, &mut found)?;
    Ok(found)
}

fn relative_name(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn collect_conflicts(
    src: &Path,
    dst: &Path,
    base: &Path,
    follow_link: bool,
    found: &mut Vec<String>,
) -> io::Result<()> {
    match fs::symlink_metadata(dst) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    let refuse = |reason: &str| {
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{reason}: {}", relative_name(dst, base)),
        ))
    };
    let is_dir = src.is_dir();
    if is_dir != dst.is_dir() {
        return refuse("ファイルとフォルダで同じ名前の項目があります");
    }
    if !is_dir {
        found.push(relative_name(dst, base));
        return Ok(());
    }
    if !follow_link && fs::symlink_metadata(src)?.is_symlink() {
        return refuse("フォルダへのリンクは同名のフォルダに統合できません");
    }
    // 宛先がリンクで元のフォルダの中を指していると、元の中身を壊す
    if fs::canonicalize(dst)?.starts_with(fs::canonicalize(src)?) {
        return refuse("宛先が元のフォルダを指しています");
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let child = dst.join(entry.file_name());
        collect_conflicts(&entry.path(), &child, base, false, found)?;
    }
    Ok(())
}

/// 書き込む前に全体を調べ、上書きしない（`overwrite` が偽の）ときに同名があればエラーにする。
fn prepare_transfer(
    src: &Path,
    dst_dir: &Path,
    is_move: bool,
    overwrite: bool,
) -> io::Result<PathBuf> {
    let conflicts = transfer_conflicts(src, dst_dir, is_move)?;
    match conflicts.first() {
        Some(name) if !overwrite => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("同名の項目があります: {name}"),
        )),
        _ => check_transfer(src, dst_dir, if is_move { "移動" } else { "コピー" }),
    }
}

/// ファイル・フォルダを `dst_dir` へコピーする。同名は `overwrite` のときだけ上書き・統合する。
/// `cancel` が真になると、処理中のファイルが終わったところで `Interrupted` を返す。
pub fn copy_entry(
    src: &Path,
    dst_dir: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
) -> io::Result<PathBuf> {
    let dst = prepare_transfer(src, dst_dir, false, overwrite)?;
    copy_to(src, &dst, false, cancel)?;
    Ok(dst)
}

fn copy_to(src: &Path, dst: &Path, is_move: bool, cancel: &AtomicBool) -> io::Result<()> {
    let mut job = Job {
        cancel,
        is_move,
        failed_links: Vec::new(),
    };
    let existed = fs::symlink_metadata(dst).is_ok();
    let result = if !is_move && src.is_dir() {
        job.copy_dir(src, dst)
    } else {
        job.copy_item(src, dst)
    };
    if result.is_err() && !existed && src.is_dir() {
        // 今回作った半端なフォルダを残さない
        let _ = fs::remove_dir_all(dst);
    }
    result?;
    job.finish()
}

/// ファイル・フォルダを `dst_dir` へ移動する（別のドライブへはコピーして元を消す）。
/// 同名と `cancel` の扱いは [`copy_entry`] と同じ。
pub fn move_entry(
    src: &Path,
    dst_dir: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
) -> io::Result<PathBuf> {
    let dst = prepare_transfer(src, dst_dir, true, overwrite)?;
    move_to(src, &dst, cancel)?;
    Ok(dst)
}

fn move_to(src: &Path, dst: &Path, cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "中止しました"));
    }
    if src.is_dir() && dst.is_dir() {
        // 統合: 中身を 1 つずつ移す。途中で失敗しても、各ファイルはどちらかに残る
        for entry in fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()? {
            move_to(&entry.path(), &dst.join(entry.file_name()), cancel)?;
        }
        return fs::remove_dir(src);
    }
    if same_inode(src, dst) {
        // 同じ実体のハードリンクへの rename は何もしないので、元の名前だけを消す
        return fs::remove_file(src);
    }
    match fs::rename(src, dst) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => move_by_copy(src, dst, cancel),
        result => result,
    }
}

fn move_by_copy(src: &Path, dst: &Path, cancel: &AtomicBool) -> io::Result<()> {
    copy_to(src, dst, true, cancel)?;
    delete_entry(src).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("コピーは終わりましたが、移動元を削除できません: {e}"),
        )
    })
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => !a.is_dir() && (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Windows の rename は、同じ実体のハードリンクでも元の名前を消す。
#[cfg(not(unix))]
fn same_inode(_a: &Path, _b: &Path) -> bool {
    false
}

/// 削除する。リンクは、リンク先が無くてもリンクだけを消す。
pub fn delete_entry(path: &Path) -> io::Result<()> {
    let ty = fs::symlink_metadata(path)?.file_type();
    #[cfg(windows)]
    if std::os::windows::fs::FileTypeExt::is_symlink_dir(&ty) {
        return fs::remove_dir(path);
    }
    if ty.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn rename_entry(src: &Path, new_name: &str) -> io::Result<PathBuf> {
    let valid = validate_single_name(new_name)?;
    let parent = src.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "親ディレクトリが見つかりません",
        )
    })?;
    let dst = parent.join(valid);
    if dst == src {
        return Ok(dst);
    }
    // 大文字小文字を区別しない環境では、大文字小文字だけの変更で自分自身が見つかる
    let itself = || -> io::Result<bool> {
        let old = src.file_name().unwrap_or_default().to_string_lossy();
        if old.to_lowercase() != valid.to_lowercase() {
            return Ok(false);
        }
        for entry in fs::read_dir(parent)? {
            if entry?.file_name() == valid {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if fs::symlink_metadata(&dst).is_ok() && !itself()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "同名のファイルまたはフォルダが既に存在します",
        ));
    }
    fs::rename(src, &dst)?;
    Ok(dst)
}

pub fn create_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let valid = validate_single_name(name)?;
    let dst = dir.join(valid);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dst)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                io::Error::new(e.kind(), "同名のファイルが既に存在します")
            }
            _ => e,
        })?;
    Ok(dst)
}

pub fn create_dir(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let valid = validate_single_name(name)?;
    let dst = dir.join(valid);
    fs::create_dir(&dst)?;
    Ok(dst)
}

/// フォルダ移動で入力したパスを解決する。前後の空白と `"` を除き、相対パスは `base` から辿る。
/// `..`・`.` は文字列のまま畳む（`\\?\` 付きのパスは OS が `..` を解釈しないため）。
pub fn resolve_dir_input(base: &Path, input: &str) -> io::Result<PathBuf> {
    let trimmed = input.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "移動先のフォルダを入力してください",
        ));
    }
    let mut dir = base.to_path_buf();
    for component in Path::new(trimmed).components() {
        match component {
            Component::ParentDir => {
                dir.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) => dir = PathBuf::from(component.as_os_str()),
            other => dir.push(other),
        }
    }
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("フォルダが見つかりません: {}", dir.display()),
        ));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_sort_entries_order() {
        let t = |secs: u64| Some(UNIX_EPOCH + std::time::Duration::from_secs(secs));
        let e = |name: &str, is_dir: bool, size: u64, modified| FileEntry {
            name: name.to_string(),
            path: PathBuf::from(name),
            is_dir,
            is_parent: false,
            size,
            modified,
            modified_str: String::new(),
        };
        let base = vec![
            e("b.txt", false, 10, t(2)),
            e("A.md", false, 30, t(1)),
            e("zdir", true, 0, t(5)),
            e("a.TXT", false, 10, None),
            e("Adir", true, 0, t(9)),
            e("c.md", false, 30, t(2)),
        ];
        let names = |mode| {
            let mut v = base.clone();
            sort_entries(&mut v, mode);
            v.into_iter().map(|e| e.name).collect::<Vec<_>>()
        };
        assert_eq!(
            names(SortMode::NameAsc),
            ["Adir", "zdir", "A.md", "a.TXT", "b.txt", "c.md"]
        );
        assert_eq!(
            names(SortMode::NameDesc),
            ["zdir", "Adir", "c.md", "b.txt", "a.TXT", "A.md"]
        );
        assert_eq!(
            names(SortMode::ModifiedAsc),
            ["zdir", "Adir", "A.md", "b.txt", "c.md", "a.TXT"]
        );
        assert_eq!(
            names(SortMode::ModifiedDesc),
            ["Adir", "zdir", "b.txt", "c.md", "A.md", "a.TXT"]
        );
        assert_eq!(
            names(SortMode::SizeAsc),
            ["Adir", "zdir", "a.TXT", "b.txt", "A.md", "c.md"]
        );
        assert_eq!(
            names(SortMode::SizeDesc),
            ["Adir", "zdir", "A.md", "c.md", "a.TXT", "b.txt"]
        );
        assert_eq!(
            names(SortMode::ExtAsc),
            ["Adir", "zdir", "A.md", "c.md", "a.TXT", "b.txt"]
        );
    }

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lz_editor_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_filer_pane_navigation_mark_and_file_ops() {
        let root = make_temp_dir("ops");
        let left_dir = root.join("left");
        let right_dir = root.join("right");
        fs::create_dir_all(&left_dir).unwrap();
        fs::create_dir_all(&right_dir).unwrap();

        let f1 = create_file(&left_dir, "alpha.txt").unwrap();
        fs::write(&f1, "hello").unwrap();
        let sub = create_dir(&left_dir, "sub").unwrap();
        let _f2 = create_file(&sub, "nested.txt").unwrap();

        let mut pane = FilerPane::new(left_dir.clone());
        // Entries: `..`, `sub` (dir first), `alpha.txt`
        assert_eq!(pane.entries.len(), 3);
        assert!(pane.entries[0].is_parent);
        assert_eq!(pane.entries[1].name, "sub");
        assert!(pane.entries[1].is_dir);
        assert_eq!(pane.entries[2].name, "alpha.txt");

        // Mark `alpha.txt`
        pane.cursor = 2;
        pane.toggle_mark_and_advance();
        assert_eq!(pane.marked.len(), 1);
        assert_eq!(pane.target_entries().len(), 1);

        pane.sort_by_column(SortColumn::Name);
        assert_eq!(pane.sort_mode, SortMode::NameAsc);
        pane.sort_by_column(SortColumn::Name);
        assert_eq!(pane.sort_mode, SortMode::NameDesc);
        assert!(pane.entries[0].is_parent);
        assert_eq!(pane.selected_entry().unwrap().name, "alpha.txt");
        assert!(pane.marked.contains(&pane.selected_entry().unwrap().path));
        pane.sort_by_column(SortColumn::Size);
        assert_eq!(pane.sort_mode, SortMode::SizeAsc);
        pane.sort_by_column(SortColumn::Name);
        assert_eq!(pane.sort_mode, SortMode::NameAsc);
        assert_eq!(pane.cycle_sort(), SortMode::ModifiedDesc);
        pane.sort_by_column(SortColumn::Modified);
        assert_eq!(pane.sort_mode, SortMode::ModifiedAsc);

        // Copy to right_dir
        let copied = copy_entry(&f1, &right_dir, false, &GO).unwrap();
        assert!(copied.exists());
        assert_eq!(fs::read_to_string(&copied).unwrap(), "hello");

        // Rename copied file
        let renamed = rename_entry(&copied, "beta.txt").unwrap();
        assert!(renamed.exists());
        assert!(!copied.exists());

        // Move `sub` directory to right_dir
        let moved_sub = move_entry(&sub, &right_dir, false, &GO).unwrap();
        assert!(moved_sub.join("nested.txt").exists());
        assert!(!sub.exists());

        // Delete moved_sub
        delete_entry(&moved_sub).unwrap();
        assert!(!moved_sub.exists());

        let _ = fs::remove_dir_all(&root);
    }

    /// 中止しない
    static GO: AtomicBool = AtomicBool::new(false);

    /// 左右のフォルダを作り、正規化したパスを返す。
    fn two_dirs(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = fs::canonicalize(make_temp_dir(tag)).unwrap();
        let (left, right) = (root.join("l"), root.join("r"));
        fs::create_dir(&left).unwrap();
        fs::create_dir(&right).unwrap();
        (root, left, right)
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn same_names_are_overwritten_only_when_allowed() {
        for is_move in [false, true] {
            let (root, left, right) = two_dirs(&format!("overwrite_{is_move}"));
            let run = if is_move { move_entry } else { copy_entry };
            fs::write(left.join("f"), "new").unwrap();
            fs::write(right.join("f"), "old").unwrap();
            for side in [&left, &right] {
                fs::create_dir_all(side.join("s/in")).unwrap();
            }
            fs::write(left.join("s/in/a"), "new a").unwrap();
            fs::write(left.join("s/b"), "new b").unwrap();
            fs::write(right.join("s/in/a"), "old a").unwrap();
            fs::write(right.join("s/keep"), "keep").unwrap();

            for name in ["f", "s"] {
                let error = run(&left.join(name), &right, false, &GO).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            }
            assert_eq!(read(right.join("f")), "old");
            assert_eq!(read(right.join("s/in/a")), "old a");
            assert!(!right.join("s/b").exists() && left.join("s/b").exists());
            let nested = Path::new("s").join("in").join("a").display().to_string();
            assert_eq!(
                transfer_conflicts(&left.join("s"), &right, is_move).unwrap(),
                ["s（フォルダを統合）".to_string(), nested]
            );

            for name in ["f", "s"] {
                run(&left.join(name), &right, true, &GO).unwrap();
                assert_eq!(left.join(name).exists(), !is_move);
            }
            assert_eq!(read(right.join("f")), "new");
            assert_eq!(read(right.join("s/in/a")), "new a");
            assert_eq!(read(right.join("s/b")), "new b");
            assert_eq!(read(right.join("s/keep")), "keep");
            assert_eq!(fs::read_dir(&right).unwrap().count(), 2);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn mismatched_kinds_and_missing_destinations_are_refused() {
        let (root, left, right) = two_dirs("refuse");
        fs::create_dir(left.join("x")).unwrap();
        fs::write(left.join("x/a"), "a").unwrap();
        fs::write(right.join("x"), "file").unwrap();
        for run in [copy_entry, move_entry] {
            assert!(run(&left.join("x"), &right, true, &GO).is_err());
            assert!(run(&right.join("x"), &left, true, &GO).is_err());
            assert!(run(&left.join("x"), &right.join("gone"), true, &GO).is_err());
        }
        assert_eq!(read(right.join("x")), "file");
        assert_eq!(read(left.join("x/a")), "a");
        assert!(!right.join("gone").exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// 使用中のファイルがあって移動できないとき、元も宛先も変えない
    #[cfg(windows)]
    #[test]
    fn a_locked_file_keeps_the_whole_folder_in_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, left, right) = two_dirs("locked");
        fs::create_dir(left.join("s")).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(left.join("s").join(name), name).unwrap();
        }
        let mut options = fs::OpenOptions::new();
        // 1 = 読み取りだけ共有、0 = 共有しない（コピーもできない）
        let lock = options.read(true).share_mode(1).open(left.join("s/b"));
        assert!(move_entry(&left.join("s"), &right, false, &GO).is_err());
        drop(lock.unwrap());
        let lock = options.share_mode(0).open(left.join("s/b"));
        assert!(copy_entry(&left.join("s"), &right, false, &GO).is_err());
        drop(lock.unwrap());
        assert_eq!(fs::read_dir(left.join("s")).unwrap().count(), 3);
        assert!(!right.join("s").exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// 宛先が元と同じ実体を指すリンクでも、中身を失わない
    #[cfg(unix)]
    #[test]
    fn links_to_the_source_do_not_destroy_it() {
        use std::os::unix::fs::symlink;
        let (root, left, right) = two_dirs("links");
        fs::create_dir(left.join("s")).unwrap();
        fs::write(left.join("s/a"), "a").unwrap();
        symlink(left.join("s"), right.join("s")).unwrap();
        for run in [copy_entry, move_entry] {
            assert!(run(&left.join("s"), &right, true, &GO).is_err());
            assert_eq!(read(left.join("s/a")), "a");
        }
        for name in ["hard", "soft"] {
            fs::write(left.join(name), name).unwrap();
        }
        fs::hard_link(left.join("hard"), right.join("hard")).unwrap();
        symlink(left.join("soft"), right.join("soft")).unwrap();
        for name in ["hard", "soft"] {
            copy_entry(&left.join(name), &right, true, &GO).unwrap();
            assert_eq!(read(left.join(name)), name);
            assert_eq!(read(right.join(name)), name);
        }
        fs::remove_file(right.join("hard")).unwrap();
        fs::hard_link(left.join("hard"), right.join("hard")).unwrap();
        move_entry(&left.join("hard"), &right, true, &GO).unwrap();
        assert!(!left.join("hard").exists());
        assert_eq!(read(right.join("hard")), "hard");
        // 大文字小文字だけが違う別のファイルには変えられない
        fs::write(left.join("abc"), "1").unwrap();
        fs::write(left.join("ABC"), "2").unwrap();
        if fs::read_dir(&left).unwrap().count() == 4 {
            assert!(rename_entry(&left.join("abc"), "ABC").is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_change_only_in_case_and_invalid_names_are_refused() {
        let (root, left, _) = two_dirs("names");
        let file = create_file(&left, "abc.txt").unwrap();
        create_file(&left, "other.txt").unwrap();
        assert!(create_file(&left, "abc.txt").is_err());
        assert!(rename_entry(&file, "other.txt").is_err());
        rename_entry(&file, "ABC.txt").unwrap();
        let names: Vec<_> = fs::read_dir(&left)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(names.iter().any(|n| n == "ABC.txt"), "{names:?}");
        assert_eq!(names.len(), 2);
        for name in [
            "note:1.txt",
            "C:zz.txt",
            "a?",
            "dot.",
            "nul",
            "com1.txt",
            "a\tb",
        ] {
            assert!(!is_valid_windows_name(name), "{name}");
            assert_eq!(create_file(&left, name).is_err(), cfg!(windows), "{name}");
        }
        for name in ["comet.txt", "com10", ".gitignore", "日本語 (1).txt"] {
            assert!(is_valid_windows_name(name), "{name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_pane_leaves_a_folder_that_no_longer_exists() {
        let (root, left, right) = two_dirs("gone");
        let mut filer = FilerState::new(right.join("."));
        let sub = left.join("a/b");
        fs::create_dir_all(&sub).unwrap();
        filer.left.enter_dir(sub).unwrap();
        fs::remove_dir_all(left.join("a")).unwrap();
        filer.refresh_both();
        assert_eq!(filer.left.current_dir, left);
        assert_eq!(filer.right.current_dir, right);
        fs::remove_dir_all(root).unwrap();
    }

    /// フォルダへのリンクを作る（Windows は権限の要らないジャンクション）。
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let plain = |p: &Path| p.display().to_string().replace(r"\\?\", "");
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J", &plain(link), &plain(target)])
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    fn a_link_in_a_folder_does_not_stop_the_copy() {
        let (root, left, right) = two_dirs("link_inside");
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("t"), "t").unwrap();
        fs::create_dir(left.join("s")).unwrap();
        link_dir(&target, &left.join("s/link"));
        link_dir(&root.join("missing"), &left.join("s/broken"));
        for name in ["a", "z"] {
            fs::write(left.join("s").join(name), name).unwrap();
        }
        let result = copy_entry(&left.join("s"), &right, false, &GO);
        assert_eq!(read(right.join("s/a")), "a");
        assert_eq!(read(right.join("s/z")), "z");
        match result {
            Ok(_) => {
                let link = fs::symlink_metadata(right.join("s/link")).unwrap();
                assert!(link.is_symlink());
                assert_eq!(read(right.join("s/link/t")), "t");
                assert!(fs::symlink_metadata(right.join("s/broken")).is_ok());
            }
            // Windows では、権限が無いとリンクを作れない。作れなかったリンクを知らせる
            Err(e) => {
                assert_eq!(std::env::consts::OS, "windows", "{e}");
                let message = e.to_string();
                assert!(message.contains("link") && message.contains("broken"));
            }
        }
        // リンクの削除はリンク先に触れず、切れたリンクも消せる
        delete_entry(&left.join("s/link")).unwrap();
        delete_entry(&left.join("s/broken")).unwrap();
        assert_eq!(read(target.join("t")), "t");
        assert_eq!(fs::read_dir(left.join("s")).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    /// 別のドライブへの移動（コピーして元を消す）は、更新日時を引き継ぐ
    #[test]
    fn a_move_by_copy_keeps_the_modified_time() {
        let (root, left, right) = two_dirs("move_time");
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::create_dir(left.join("s")).unwrap();
        let file = fs::File::create(left.join("s/a")).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        let stop = AtomicBool::new(true);
        let error = move_by_copy(&left.join("s"), &right.join("s"), &stop).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(left.join("s/a").exists() && !right.join("s").exists());
        move_by_copy(&left.join("s"), &right.join("s"), &GO).unwrap();
        assert!(!left.join("s").exists());
        assert_eq!(modified_time(&right.join("s/a")), Some(old));
        fs::remove_dir_all(root).unwrap();
    }

    /// 別のファイルシステム（/dev/shm）へ、リンクを含むフォルダを移動して統合する
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_moves_to_another_filesystem() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let (root, left, _) = two_dirs("cross");
        let shm = Path::new("/dev/shm");
        let device = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
        if device(shm).is_none() || device(shm) == device(&root) {
            fs::remove_dir_all(root).unwrap();
            return;
        }
        let right = shm.join(format!("vz_filer_cross_{}", std::process::id()));
        for dir in [left.join("s"), left.join("new"), right.join("s")] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(left.join("s/a"), "new").unwrap();
        fs::write(right.join("s/a"), "old").unwrap();
        fs::write(right.join("s/keep"), "keep").unwrap();
        symlink("missing", left.join("new/link")).unwrap();
        move_entry(&left.join("s"), &right, true, &GO).unwrap();
        move_entry(&left.join("new"), &right, false, &GO).unwrap();
        assert_eq!(fs::read_dir(&left).unwrap().count(), 0);
        assert_eq!(read(right.join("s/a")), "new");
        assert_eq!(read(right.join("s/keep")), "keep");
        let link = fs::read_link(right.join("new/link")).unwrap();
        assert_eq!(link, Path::new("missing"));
        fs::remove_dir_all(right).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_behind() {
        let (root, left, right) = two_dirs("cancel");
        fs::create_dir(left.join("s")).unwrap();
        fs::write(left.join("s/a"), "a").unwrap();
        let stop = AtomicBool::new(true);
        for run in [copy_entry, move_entry] {
            let error = run(&left.join("s"), &right, false, &stop).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            assert_eq!(read(left.join("s/a")), "a");
            assert_eq!(fs::read_dir(&right).unwrap().count(), 0);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cursor_and_marks_survive_failures_and_changes() {
        let (root, left, _) = two_dirs("cursor");
        fs::create_dir_all(left.join("m/m")).unwrap();
        fs::create_dir(left.join("m/a")).unwrap();
        for name in ["b", "x"] {
            fs::write(left.join(name), name).unwrap();
        }
        let mut pane = FilerPane::new(left.clone());
        pane.select_name("x");
        pane.toggle_mark_and_advance();
        assert!(pane.enter_dir(left.join("missing")).is_err());
        assert_eq!(pane.current_dir, left);
        assert_eq!(pane.marked.len(), 1);
        assert_eq!(pane.selected_entry().unwrap().name, "x");

        // 同じ名前の項目があっても、入ったフォルダの先頭から始める
        pane.select_name("m");
        pane.enter_dir(left.join("m")).unwrap();
        assert_eq!(pane.cursor, 0);

        pane.need_scroll_to_cursor = false;
        pane.cycle_sort();
        assert!(pane.need_scroll_to_cursor);

        // 項目の増減を見つけて読み直す
        let mut filer = FilerState::new(left.clone());
        let count = filer.left.entries.len();
        filer.refresh_changed();
        assert_eq!(filer.left.entries.len(), count);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(left.join("new"), "").unwrap();
        filer.refresh_changed();
        assert_eq!(filer.left.entries.len(), count + 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_resolve_dir_input() {
        let root = std::env::temp_dir().join(format!("vz_resolve_dir_{}", std::process::id()));
        let base = root.join("base");
        let other = root.join("other");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(root.join("file.txt"), "").unwrap();

        // 絶対パス・引用符と空白付き
        let quoted = format!("  \"{}\"  ", other.display());
        assert_eq!(resolve_dir_input(&base, &quoted).unwrap(), other);
        // 相対パス（.. と . を畳む）
        assert_eq!(resolve_dir_input(&base, "../other/.").unwrap(), other);
        assert_eq!(resolve_dir_input(&base, "..").unwrap(), root);
        // 正規化したパス（Windows は \\?\ 付き）からも辿れる
        let canonical_base = fs::canonicalize(&base).unwrap();
        assert_eq!(
            resolve_dir_input(&canonical_base, "../other").unwrap(),
            fs::canonicalize(&other).unwrap()
        );
        // 空・存在しない・ファイル
        assert!(resolve_dir_input(&base, "  ").is_err());
        assert!(resolve_dir_input(&base, "../none").is_err());
        assert!(resolve_dir_input(&base, "../file.txt").is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
