use super::index::{LineIndex, INDEX_CHUNK};
use super::search::chunk_bounds;
use super::{body_piece, detect_layout, Backing, Piece, Src};
use crate::buffer::{file_stamp, FileStamp};
use crate::encoding::{decode_mixed_line, EncodeError, TextEncoding, TranscodeError, Transcoder};
use crate::save::{check_writable, copy_permissions, create_temp};
use rayon::prelude::*;
use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// 保存したファイルの情報（`HugeDoc::saved_as` に渡す）。
pub struct SavedFile {
    /// 保存した直後のファイルの状態
    pub stamp: Option<FileStamp>,
    /// 本文のバイト列が変わる文字コードで保存したときの、保存したファイルの中身と行索引（本文が空なら None）
    pub(super) reencoded: Option<(Arc<Backing>, LineIndex)>,
    /// 本文のバイト列を変えて保存した（文字コードを変えたか、混在をそろえた）
    pub converted: bool,
    /// 文字コードを確認中のまま、元のバイトを変えずに保存した（保存の間に決まることがある）
    pub(super) encoding_undecided: bool,
    /// すべて置換の作業ファイルを rename して保存した
    pub renamed_work: bool,
}

/// 文書の文字コードと合わない行があるときの保存のしかた。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMixed {
    /// 書き込む前に調べ、あれば `MixedEncoding` のエラーにする
    Refuse,
    /// 元のバイトのまま書く（文字コードの系統を変える保存ではエラー）
    Keep,
    /// 行ごとに UTF-8 と Shift_JIS を判別し、保存する文字コードにそろえる
    Convert,
}

/// 文書の文字コードと合わない行がある（文字コードの混在か、判定の間違い）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixedEncoding {
    /// 文書の文字コード
    pub encoding: TextEncoding,
    /// 合わない行の数
    pub lines: u64,
    /// UTF-8 と Shift_JIS のどちらでも読めないバイトの数
    pub unreadable: u64,
}

impl std::fmt::Display for MixedEncoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} と合わない行が {} 行あります",
            self.encoding, self.lines
        )
    }
}

impl std::error::Error for MixedEncoding {}

fn encode_error(to: TextEncoding, e: EncodeError) -> io::Error {
    io::Error::other(format!(
        "「{}」は {to} で保存できません（文字コードを指定して保存で UTF-8 などに変えてください）",
        e.ch
    ))
}

/// 裏のスレッドで読む文書の写し。
pub struct DocSnapshot {
    maps: Vec<Option<Arc<Backing>>>,
    pub(super) add: Vec<u8>,
    pub(super) pieces: Vec<Piece>,
    /// starts[i] = ピース i の文書内の開始位置
    starts: Vec<u64>,
    pub encoding: TextEncoding,
    /// `encoding` が仮のもの（`HugeDoc::is_encoding_undecided`）
    pub(super) encoding_undecided: bool,
    pub line_ending: &'static str,
}

impl DocSnapshot {
    pub(super) fn new(
        maps: Vec<Option<Arc<Backing>>>,
        add: Vec<u8>,
        pieces: Vec<Piece>,
        encoding: TextEncoding,
        encoding_undecided: bool,
        line_ending: &'static str,
    ) -> Self {
        let mut starts = Vec::with_capacity(pieces.len());
        let mut acc = 0;
        for p in &pieces {
            starts.push(acc);
            acc += p.len;
        }
        Self {
            maps,
            add,
            pieces,
            starts,
            encoding,
            encoding_undecided,
            line_ending,
        }
    }

    /// 対応付けたファイル全体（BOM を除く）を 1 つのピースとする写し（Grep 用）。
    pub fn from_map(map: Arc<Backing>) -> Self {
        let (mut encoding, line_ending, base) = detect_layout(&map);
        if encoding == TextEncoding::Utf8 {
            // 先頭が ASCII だけなら、ASCII 以外が出てくる所まで調べる
            encoding = detect_after_ascii(&map).unwrap_or(encoding);
        }
        let pieces = body_piece(base, map.len() as u64).into_iter().collect();
        Self::new(
            vec![Some(map)],
            Vec::new(),
            pieces,
            encoding,
            false,
            line_ending,
        )
    }

    pub fn len(&self) -> u64 {
        self.starts
            .last()
            .zip(self.pieces.last())
            .map_or(0, |(s, p)| s + p.len)
    }

    /// [off, off+len) を読む。1 つのピースの中なら写さずに返す。
    pub fn read(&self, off: u64, len: u64) -> Cow<'_, [u8]> {
        let len = len.min(self.len().saturating_sub(off));
        if len == 0 {
            return Cow::Borrowed(&[]);
        }
        let mut i = self.starts.partition_point(|&s| s <= off) - 1;
        let skip = off - self.starts[i];
        let p = &self.pieces[i];
        if skip + len <= p.len {
            return Cow::Borrowed(&self.bytes(p)[skip as usize..(skip + len) as usize]);
        }
        let mut out = Vec::with_capacity(len as usize);
        let mut skip = skip as usize;
        while (out.len() as u64) < len && i < self.pieces.len() {
            let b = &self.bytes(&self.pieces[i])[skip..];
            let take = b.len().min(len as usize - out.len());
            out.extend_from_slice(&b[..take]);
            skip = 0;
            i += 1;
        }
        Cow::Owned(out)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn bytes(&self, p: &Piece) -> &[u8] {
        let (s, e) = (p.start as usize, (p.start + p.len) as usize);
        match p.src {
            Src::File(i) => &self.maps[i as usize].as_ref().expect("対応付けが無い")[s..e],
            Src::Add(_) => &self.add[s..e],
        }
    }

    /// ピースの中身を順に返す。
    pub fn spans(&self) -> impl Iterator<Item = &[u8]> {
        self.pieces.iter().map(|p| self.bytes(p))
    }

    /// 本文を文字コード `to` で順に書き出す（BOM は付けない）。
    pub fn write_body(
        &self,
        w: &mut impl Write,
        to: TextEncoding,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        let mut transcoder = Transcoder::new(self.encoding, to);
        let mut done = 0u64;
        let count = self.pieces.len();
        for (i, span) in self.spans().enumerate() {
            check_cancel(cancel)?;
            // 大きなピースは 4MB ずつ変換する
            let parts = span.chunks(4 << 20);
            let n = span.len().div_ceil(4 << 20).max(1);
            for (j, part) in parts.enumerate() {
                let last = i + 1 == count && j + 1 == n;
                let out = transcoder.push(part, last).map_err(|e| match e {
                    TranscodeError::Unencodable(e) => encode_error(to, e),
                    TranscodeError::Malformed => io::Error::other(format!(
                        "{} として読めないバイトがあります",
                        self.encoding
                    )),
                })?;
                w.write_all(out)?;
                done += part.len() as u64;
                progress.store(done, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// 文書の文字コードと合わない行を調べる。無ければ None。
    pub fn find_mixed(&self, cancel: &AtomicBool) -> io::Result<Option<MixedEncoding>> {
        let mut mixed = MixedEncoding {
            encoding: self.encoding,
            lines: 0,
            unreadable: 0,
        };
        for group in self.line_groups() {
            check_cancel(cancel)?;
            let found: Vec<(u64, u64)> = group
                .par_iter()
                .map(|&(s, e)| {
                    let chunk = self.read(s, e - s);
                    let bad = chunk
                        .split(|&b| b == b'\n')
                        .filter(|line| !self.encoding.fits_line(line));
                    bad.fold((0, 0), |(lines, unreadable), line| {
                        (
                            lines + 1,
                            unreadable + decode_mixed_line(line, self.encoding).1,
                        )
                    })
                })
                .collect();
            for (lines, unreadable) in found {
                mixed.lines += lines;
                mixed.unreadable += unreadable;
            }
        }
        Ok((mixed.lines > 0).then_some(mixed))
    }

    /// 行ごとに UTF-8 と Shift_JIS を判別し、文字コード `to` にそろえて書き出す（BOM は付けない）。
    fn write_converted(
        &self,
        w: &mut impl Write,
        to: TextEncoding,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        for group in self.line_groups() {
            check_cancel(cancel)?;
            let outputs: Vec<io::Result<Vec<u8>>> = group
                .par_iter()
                .map(|&(s, e)| {
                    let chunk = self.read(s, e - s);
                    let mut out = Vec::with_capacity(chunk.len());
                    for line in chunk.split_inclusive(|&b| b == b'\n') {
                        let (text, _) = decode_mixed_line(line, self.encoding);
                        out.extend_from_slice(&to.encode(&text).map_err(|e| encode_error(to, e))?);
                    }
                    Ok(out)
                })
                .collect();
            for out in outputs {
                w.write_all(&out?)?;
            }
            if let Some(&(_, end)) = group.last() {
                progress.store(end, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// 行の境界にそろえたチャンクを、並列に処理する数ずつ返す。
    fn line_groups(&self) -> impl Iterator<Item = Vec<(u64, u64)>> {
        let size = rayon::current_num_threads().max(1) * 2;
        let chunks = chunk_bounds(self, 0, self.len());
        let count = chunks.len().div_ceil(size);
        (0..count).map(move |i| chunks[i * size..chunks.len().min((i + 1) * size)].to_vec())
    }

    /// 本文のバイト列が変わる文字コードで書き出したファイルを対応付け、行索引を作る。
    fn open_reencoded(
        &self,
        path: &Path,
        to: TextEncoding,
        converted: bool,
    ) -> io::Result<Option<(Arc<Backing>, LineIndex)>> {
        if !converted || self.is_empty() {
            return Ok(None);
        }
        let map = Arc::new(Backing::open(&File::open(path)?, path)?);
        let index = LineIndex::build(&map, to.bom().len() as u64, INDEX_CHUNK);
        Ok(Some((map, index)))
    }

    /// 保存先と同じフォルダの一時ファイルへ順に書き出し、rename で置き換える。
    /// 元ファイルの対応付けは外さない（古い対応付けから読み続けられるので Undo も残る）。
    /// シンボリックリンクなら、リンク先の実体を置き換える。
    pub fn save(
        &self,
        path: &Path,
        to: TextEncoding,
        on_mixed: OnMixed,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<SavedFile> {
        if self.encoding_undecided && to != self.encoding {
            return Err(io::Error::other(
                "文字コードを確認中です。索引ができてから文字コードを変えてください",
            ));
        }
        // 確認中は ASCII しか入力できず、元のバイトのまま書けば壊れない
        if on_mixed == OnMixed::Refuse && !self.encoding_undecided {
            if let Some(mixed) = self.find_mixed(cancel)? {
                return Err(io::Error::other(mixed));
            }
        }
        let converted = on_mixed == OnMixed::Convert || !self.encoding.same_body(to);
        let target = save_target(path)?;
        check_writable(&target)?;
        let (file, temp) = create_temp(&target)?;
        let result = (|| {
            let mut w = BufWriter::with_capacity(8 << 20, file);
            w.write_all(to.bom())?;
            if on_mixed == OnMixed::Convert {
                self.write_converted(&mut w, to, progress, cancel)?;
            } else {
                self.write_body(&mut w, to, progress, cancel)?;
            }
            w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            // 置き換える前に済ませ、失敗しても元ファイルを残す
            let saved = SavedFile {
                stamp: file_stamp(&temp),
                reencoded: self.open_reencoded(&temp, to, converted)?,
                converted,
                encoding_undecided: self.encoding_undecided,
                renamed_work: false,
            };
            copy_permissions(&target, &temp)?;
            std::fs::rename(&temp, &target)?;
            Ok(saved)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }

    /// 本文全体が作業ファイル work にあるとき、それを rename するだけで保存する。
    /// 保存先が別のドライブなら rename できないので、全体を書き出す。
    pub fn save_work_file(
        &self,
        work: &Path,
        path: &Path,
        on_mixed: OnMixed,
        progress: &AtomicU64,
        cancel: &AtomicBool,
    ) -> io::Result<SavedFile> {
        if on_mixed == OnMixed::Refuse {
            if let Some(mixed) = self.find_mixed(cancel)? {
                return Err(io::Error::other(mixed));
            }
        }
        match save_by_rename(work, path) {
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                self.save(path, self.encoding, OnMixed::Keep, progress, cancel)
            }
            result => result,
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::other("保存を中止しました"));
    }
    Ok(())
}

/// ASCII 以外が最初に出てくる辺り（行の境界にそろえた範囲）で文字コードを判定する。ASCII だけなら None。
fn detect_after_ascii(map: &[u8]) -> Option<TextEncoding> {
    const BLOCK: usize = 1 << 20;
    let block = map.chunks(BLOCK).position(|b| !b.is_ascii())? * BLOCK;
    let start = memchr::memrchr(b'\n', &map[..block]).map_or(0, |i| i + 1);
    let end = (block + BLOCK).min(map.len());
    let end = memchr::memchr(b'\n', &map[end..]).map_or(map.len(), |i| end + i);
    TextEncoding::detect_by_lines(&map[start..end])
}

/// 保存先の実体（シンボリックリンクならリンク先）。
fn save_target(path: &Path) -> io::Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path),
        _ => Ok(path.to_path_buf()),
    }
}

/// すべて置換の作業ファイルを、ディスクへ書き切ってから保存先へ rename する（全体を書き出さない保存）。
pub(super) fn save_by_rename(work: &Path, path: &Path) -> io::Result<SavedFile> {
    // Windows はディスクへの書き切り（FlushFileBuffers）に書き込みの権限が要る
    std::fs::OpenOptions::new()
        .write(true)
        .open(work)?
        .sync_all()?;
    let target = save_target(path)?;
    check_writable(&target)?;
    copy_permissions(&target, work)?;
    let stamp = file_stamp(work);
    std::fs::rename(work, target)?;
    Ok(SavedFile {
        stamp,
        reencoded: None,
        converted: false,
        encoding_undecided: false,
        renamed_work: true,
    })
}
