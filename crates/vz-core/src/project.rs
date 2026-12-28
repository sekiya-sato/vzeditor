//! プロジェクトモードのフォルダツリー（ルート配下を展開して表示する）。

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use walkdir::WalkDir;

const PROJECT_FILE_LIMIT: usize = 50_000;

/// ツリーの展開状態にかかわらず、検索に使う相対パスを集める。
pub fn project_files(root: &Path, cancelled: &AtomicBool) -> io::Result<(Vec<PathBuf>, bool)> {
    fs::read_dir(root)?;
    let walker = WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || !matches!(
                    entry.file_name().to_str(),
                    Some(".git" | ".svn" | ".vs" | "target")
                )
        });
    let mut files = Vec::new();
    for entry in walker {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_file() {
            if files.len() == PROJECT_FILE_LIMIT {
                return Ok((files, true));
            }
            if let Ok(path) = entry.path().strip_prefix(root) {
                files.push(path.to_path_buf());
            }
        }
    }
    Ok((files, false))
}

/// フォルダ内の 1 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// 表示する 1 行（ルート直下が深さ 0）。
#[derive(Debug, Clone, Copy)]
pub struct TreeRow<'a> {
    pub entry: &'a TreeEntry,
    pub depth: usize,
    pub expanded: bool,
}

/// ルートフォルダと、展開しているフォルダ・読み込んだ一覧・選択中の項目。
#[derive(Debug, Clone)]
pub struct ProjectTree {
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    children: HashMap<PathBuf, Vec<TreeEntry>>,
    selected: Option<PathBuf>,
}

impl ProjectTree {
    /// `root` の一覧を読み込む。読めなければエラー。
    pub fn new(root: PathBuf) -> io::Result<Self> {
        let entries = read_entries(&root)?;
        let mut children = HashMap::new();
        children.insert(root.clone(), entries);
        Ok(Self {
            root,
            expanded: BTreeSet::new(),
            children,
            selected: None,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn is_expanded(&self, dir: &Path) -> bool {
        self.expanded.contains(dir)
    }

    pub fn has_expanded(&self) -> bool {
        !self.expanded.is_empty()
    }

    /// 項目を選ぶ（フォルダならカレントフォルダになる）。
    pub fn select(&mut self, path: PathBuf) {
        self.selected = Some(path);
    }

    /// 新規作成の起点: 選択中のフォルダ、ファイルならその親、無ければルート。
    pub fn current_dir(&self) -> PathBuf {
        let Some(sel) = &self.selected else {
            return self.root.clone();
        };
        if self.is_known_dir(sel) {
            return sel.clone();
        }
        match sel.parent() {
            Some(p) if p.starts_with(&self.root) => p.to_path_buf(),
            _ => self.root.clone(),
        }
    }

    fn is_known_dir(&self, path: &Path) -> bool {
        path == self.root
            || self
                .children
                .values()
                .flatten()
                .any(|e| e.is_dir && e.path == path)
    }

    /// フォルダを開く / 閉じる。開くときは一覧を読み直す。
    pub fn toggle(&mut self, dir: &Path) -> io::Result<()> {
        if self.expanded.remove(dir) {
            return Ok(());
        }
        let entries = read_entries(dir)?;
        self.children.insert(dir.to_path_buf(), entries);
        self.expanded.insert(dir.to_path_buf());
        Ok(())
    }

    /// `dir` とルートまでの親をすべて開く（作成した項目を見せる）。
    pub fn expand_to(&mut self, dir: &Path) -> io::Result<()> {
        if !dir.starts_with(&self.root) {
            return Ok(());
        }
        for ancestor in dir.ancestors() {
            if ancestor == self.root || !ancestor.starts_with(&self.root) {
                break;
            }
            if !self.expanded.contains(ancestor) {
                let entries = read_entries(ancestor)?;
                self.children.insert(ancestor.to_path_buf(), entries);
                self.expanded.insert(ancestor.to_path_buf());
            }
        }
        Ok(())
    }

    /// 開いているフォルダ（状態の記録用。浅い順）。
    pub fn expanded_dirs(&self) -> impl Iterator<Item = &Path> {
        self.expanded.iter().map(PathBuf::as_path)
    }

    /// 記録していたフォルダを開いた状態に戻す（親の開閉はそのまま）。ルートの外・読めないフォルダは無視する。
    pub fn restore_expanded(&mut self, dir: &Path) {
        if dir == self.root || !dir.starts_with(&self.root) {
            return;
        }
        if let Ok(entries) = read_entries(dir) {
            self.children.insert(dir.to_path_buf(), entries);
            self.expanded.insert(dir.to_path_buf());
        }
    }

    /// 開いているフォルダをすべて閉じる。
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
    }

    /// ルートと開いているフォルダの一覧を読み直す。無くなったフォルダは閉じる。
    pub fn refresh(&mut self) -> io::Result<()> {
        let root_entries = read_entries(&self.root)?;
        self.children.clear();
        self.children.insert(self.root.clone(), root_entries);
        let expanded: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        for dir in expanded {
            match read_entries(&dir) {
                Ok(entries) => {
                    self.children.insert(dir, entries);
                }
                Err(_) => {
                    self.expanded.remove(&dir);
                }
            }
        }
        if self
            .selected
            .as_deref()
            .is_some_and(|p| p != self.root && !p.exists())
        {
            self.selected = None;
        }
        Ok(())
    }

    /// 表示する行（親が開いている項目だけ、上から順に）。
    pub fn visible_rows(&self) -> Vec<TreeRow<'_>> {
        let mut rows = Vec::new();
        self.push_rows(&self.root, 0, &mut rows);
        rows
    }

    fn push_rows<'a>(&'a self, dir: &Path, depth: usize, rows: &mut Vec<TreeRow<'a>>) {
        let Some(entries) = self.children.get(dir) else {
            return;
        };
        for entry in entries {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            rows.push(TreeRow {
                entry,
                depth,
                expanded,
            });
            if expanded {
                self.push_rows(&entry.path, depth + 1, rows);
            }
        }
    }
}

/// フォルダの一覧（フォルダが先、名前は大文字小文字を区別せずに並べる）。
fn read_entries(dir: &Path) -> io::Result<Vec<TreeEntry>> {
    let mut entries: Vec<TreeEntry> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| {
            let path = e.path();
            // リンクは先を調べる。それ以外は一覧で得た種類で足り、項目ごとに開かない
            let is_dir = match e.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                _ => path.is_dir(),
            };
            TreeEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                path,
                is_dir,
            }
        })
        .collect();
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vz_project_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/sub")).unwrap();
        fs::create_dir_all(dir.join("Docs")).unwrap();
        fs::write(dir.join("b.txt"), "").unwrap();
        fs::write(dir.join("A.md"), "").unwrap();
        fs::write(dir.join("src/main.rs"), "").unwrap();
        dir
    }

    fn names(tree: &ProjectTree) -> Vec<(usize, String)> {
        tree.visible_rows()
            .iter()
            .map(|r| (r.depth, r.entry.name.clone()))
            .collect()
    }

    #[test]
    fn test_project_tree_toggle_and_collapse() {
        let root = temp_root("toggle");
        let mut tree = ProjectTree::new(root.clone()).unwrap();
        let top = |n: &str| (0, n.to_string());
        assert_eq!(
            names(&tree),
            vec![top("Docs"), top("src"), top("A.md"), top("b.txt")]
        );
        let src = root.join("src");
        tree.toggle(&src).unwrap();
        assert_eq!(
            names(&tree),
            vec![
                top("Docs"),
                top("src"),
                (1, "sub".to_string()),
                (1, "main.rs".to_string()),
                top("A.md"),
                top("b.txt"),
            ]
        );
        tree.toggle(&src).unwrap();
        assert_eq!(names(&tree).len(), 4);
        tree.toggle(&src).unwrap();
        tree.toggle(&src.join("sub")).unwrap();
        assert!(tree.has_expanded());
        tree.collapse_all();
        assert_eq!(names(&tree).len(), 4);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_project_tree_current_dir_and_refresh() {
        let root = temp_root("current");
        let mut tree = ProjectTree::new(root.clone()).unwrap();
        assert_eq!(tree.current_dir(), root);
        let src = root.join("src");
        tree.select(src.clone());
        assert_eq!(tree.current_dir(), src);
        tree.toggle(&src).unwrap();
        tree.select(src.join("main.rs"));
        assert_eq!(tree.current_dir(), src);
        tree.select(root.join("A.md"));
        assert_eq!(tree.current_dir(), root);

        // 外部で追加・削除したものはリフレッシュで反映する
        fs::write(src.join("new.rs"), "").unwrap();
        fs::remove_file(root.join("A.md")).unwrap();
        tree.refresh().unwrap();
        let rows = names(&tree);
        assert!(rows.contains(&(1, "new.rs".to_string())));
        assert!(!rows.iter().any(|(_, n)| n == "A.md"));
        assert_eq!(tree.selected(), None);

        // 開いていたフォルダが消えたら閉じる
        fs::remove_dir_all(&src).unwrap();
        tree.refresh().unwrap();
        assert!(!tree.has_expanded());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_project_tree_restore_expanded() {
        let root = temp_root("restore");
        let mut tree = ProjectTree::new(root.clone()).unwrap();
        let sub = root.join("src/sub");
        // 親が閉じていても、開いていた記録だけを戻す
        tree.restore_expanded(&sub);
        tree.restore_expanded(&root.join("missing"));
        tree.restore_expanded(&std::env::temp_dir());
        assert_eq!(
            tree.expanded_dirs().collect::<Vec<_>>(),
            vec![sub.as_path()]
        );
        assert_eq!(names(&tree).len(), 4);
        tree.restore_expanded(&root.join("src"));
        assert!(names(&tree).contains(&(1, "main.rs".to_string())));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_project_tree_expand_to() {
        let root = temp_root("expand");
        let mut tree = ProjectTree::new(root.clone()).unwrap();
        tree.expand_to(&root.join("src/sub")).unwrap();
        assert!(tree.is_expanded(&root.join("src")));
        assert!(tree.is_expanded(&root.join("src/sub")));
        assert!(!tree.is_expanded(&root));
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn test_project_files_find_nested_files_and_skip_excluded_directories() {
        let root = temp_root("find");
        for directory in ["nested", ".git", "target"] {
            fs::create_dir(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("file.txt"), "").unwrap();
        }
        let cancelled = AtomicBool::new(false);
        let (files, limited) = project_files(&root, &cancelled).unwrap();
        assert_eq!(
            files,
            [
                PathBuf::from("A.md"),
                PathBuf::from("b.txt"),
                PathBuf::from("nested").join("file.txt"),
                PathBuf::from("src").join("main.rs"),
            ]
        );
        assert!(!limited);
        cancelled.store(true, Ordering::Relaxed);
        assert!(project_files(&root, &cancelled).unwrap().0.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    /// フォルダへのリンク（Windows はジャンクション）もフォルダとして先に並べる。
    #[test]
    fn linked_folder_is_listed_as_folder() {
        let root = temp_root("link");
        let link = root.join("zlink");
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("Docs"), &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(root.join("Docs"))
            .output()
            .unwrap()
            .status
            .success());
        let entries = read_entries(&root).unwrap();
        let link = entries.iter().find(|e| e.name == "zlink").unwrap();
        assert!(link.is_dir);
        let first_file = entries.iter().position(|e| !e.is_dir).unwrap();
        assert!(entries[first_file..].iter().all(|e| !e.is_dir));
        fs::remove_dir_all(&root).unwrap();
    }
}
