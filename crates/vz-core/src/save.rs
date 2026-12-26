//! 保存の途中で失敗しても、元の内容か新しい内容のどちらかを残すための処理。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// target と同じフォルダに、保存用の一時ファイル `.<名前>.vzsave-<PID>-<番号>.tmp` を作る。
/// 既にあるファイルは、前の保存で残した内容かもしれないので使わない。
pub(crate) fn create_temp(target: &Path) -> io::Result<(File, PathBuf)> {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("vz");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if target.exists() {
        // 元ファイルの権限を写すまで、ほかの利用者に読ませない
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut n = 0;
    loop {
        let temp = target.with_file_name(format!(".{name}.vzsave-{}-{n}.tmp", std::process::id()));
        match options.open(&temp) {
            Ok(file) => return Ok((file, temp)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// 置き換えて保存する前に、元ファイルへ書き込めるか確かめる（rename は読み取り専用でも通ることがある）。
pub(crate) fn check_writable(target: &Path) -> io::Result<()> {
    match OpenOptions::new().write(true).open(target) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 置き換える元ファイルがあれば、その権限と所有者を temp に写す（Linux・macOS）。
#[cfg(unix)]
pub(crate) fn copy_permissions(target: &Path, temp: &Path) -> io::Result<()> {
    use std::os::unix::fs::{chown, MetadataExt};
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // 所有者を変えられるのは管理者だけ。グループだけでも写す（chown は権限の一部を消すので先に行う）
    if chown(temp, Some(meta.uid()), Some(meta.gid())).is_err() {
        let _ = chown(temp, None, Some(meta.gid()));
    }
    fs::set_permissions(temp, meta.permissions())
}

#[cfg(not(unix))]
pub(crate) fn copy_permissions(_target: &Path, _temp: &Path) -> io::Result<()> {
    Ok(())
}

/// content を path に書く。既存のファイルは、新しい内容を一時ファイルに書き切ってから上書きする。
/// 上書きの途中で失敗したら一時ファイルを残し、その場所をエラーに書く。
/// 置き換え（rename）ではないので、リンクや権限などの属性は元のまま残る。
pub(crate) fn overwrite(path: &Path, content: &[u8]) -> io::Result<()> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return fs::write(path, content);
    }
    let mut file = OpenOptions::new().write(true).open(path)?;
    let Ok((mut copy, temp)) = create_temp(path) else {
        // フォルダに書き込めないときは、直接上書きするしかない
        return write_over(&mut file, content);
    };
    let copied = copy.write_all(content).and_then(|()| copy.sync_all());
    drop(copy);
    if let Err(e) = copied {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    write_over(&mut file, content).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "{e}（書き込みの途中で失敗しました。保存しようとした内容は {} にあります）",
                temp.display()
            ),
        )
    })?;
    let _ = fs::remove_file(&temp);
    Ok(())
}

fn write_over(file: &mut File, content: &[u8]) -> io::Result<()> {
    file.write_all(content)?;
    file.set_len(content.len() as u64)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vz_save_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// 短くなる・長くなる・新しく作る保存のどれも、内容がそろい、一時ファイルとリンクの切断を残さない
    #[test]
    fn overwrite_keeps_links_and_leaves_no_temp() {
        let dir = test_dir("overwrite");
        let (path, link) = (dir.join("a.txt"), dir.join("b.txt"));
        overwrite(&path, b"first").unwrap();
        fs::hard_link(&path, &link).unwrap();
        for content in ["x", "longer content", ""] {
            overwrite(&path, content.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&link).unwrap(), content);
        }
        assert_eq!(names(&dir), ["a.txt", "b.txt"]);
        fs::remove_dir_all(dir).unwrap();
    }

    /// 書き込めないファイルは変えず、一時ファイルも残さない
    #[test]
    fn overwrite_refuses_readonly_files() {
        let dir = test_dir("readonly");
        let path = dir.join("a.txt");
        fs::write(&path, "old").unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        // 管理者（root）は読み取り専用でも書ける
        if OpenOptions::new().write(true).open(&path).is_err() {
            assert!(check_writable(&path).is_err());
            assert!(overwrite(&path, b"new").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        }
        fs::set_permissions(&path, original).unwrap();
        assert_eq!(names(&dir), ["a.txt"]);
        assert!(check_writable(&dir.join("none")).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    /// 前の保存で残した一時ファイルを上書きしない
    #[test]
    fn create_temp_never_reuses_a_file() {
        let dir = test_dir("temp");
        let target = dir.join("a.txt");
        let (_first, a) = create_temp(&target).unwrap();
        let (_second, b) = create_temp(&target).unwrap();
        assert_ne!(a, b);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copy_permissions_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("mode");
        let target = dir.join("a.sh");
        fs::write(&target, "x").unwrap();
        for mode in [0o755, 0o600] {
            fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
            let (_file, temp) = create_temp(&target).unwrap();
            assert_eq!(
                fs::metadata(&temp).unwrap().permissions().mode() & 0o777,
                0o600
            );
            copy_permissions(&target, &temp).unwrap();
            assert_eq!(
                fs::metadata(&temp).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
