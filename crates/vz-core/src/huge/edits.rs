//! 未保存の編集内容の一時保存（リリースや Alt+Shift+F4 で状態を記録するとき）。
//! ピース列と、ピースが使う追加した文字だけを書き、元ファイルは書かない。
//! 元ファイルは、開いたまま、または最後に保存したファイル。
//! 復元するときは元ファイルを開き直し、一時保存したときと同じファイルなら当て直す。

use super::tree::{Piece, Src};
use super::{src_key, Change, HugeDoc, INDEX_CHUNK};
use crate::buffer::{file_stamp, FileStamp};
use crate::encoding::TextEncoding;
use memchr::memchr_iter;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 8] = b"VZEDIT1\n";
/// 保存したファイルに無くなった元の内容（保存前へ Undo したとき）を一時保存へ写す上限
const COPY_LIMIT: u64 = 64 << 20;

fn nanos(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos().min(u128::from(u64::MAX)) as u64)
}

fn put(w: &mut impl Write, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}

fn get(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// ディスク上のファイルを基準にした編集内容。
struct Edits {
    stamp: FileStamp,
    /// (追加した文字か, 開始位置, 長さ)。追加した文字でなければ、ファイル内の位置
    pieces: Vec<(bool, u64, u64)>,
    add: Vec<u8>,
}

impl Edits {
    fn push(&mut self, is_add: bool, start: u64, len: u64) {
        match self.pieces.last_mut() {
            Some((a, s, l)) if *a == is_add && *s + *l == start => *l += len,
            _ => self.pieces.push((is_add, start, len)),
        }
    }

    fn push_add(&mut self, bytes: &[u8]) {
        self.push(true, self.add.len() as u64, bytes.len() as u64);
        self.add.extend_from_slice(bytes);
    }
}

impl HugeDoc {
    /// 未保存の編集内容を out に書く。次のときは書かない（エラー）: ファイルを開いた（保存した）後に
    /// 外部で変わっている、保存していないすべて置換の結果を含む、文字コードを変えた保存の前まで戻している。
    pub fn write_edits(&self, out: &Path) -> io::Result<()> {
        let edits = self.edits()?;
        let mut w = BufWriter::new(File::create(out)?);
        self.put_edits(&mut w, &edits)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()
    }

    /// `write_edits` が書く内容（自動バックアップで裏のスレッドから書くため）。
    pub fn edits_bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.put_edits(&mut bytes, &self.edits()?)?;
        Ok(bytes)
    }

    /// 今のピースを、ディスク上のファイル内の範囲と、ファイルに無い文字に分ける。
    /// ピースは保存しても元の対応付けや追加ブロックを指すので、`disk.pieces` でファイル内の位置に直す。
    fn edits(&self) -> io::Result<Edits> {
        let stamp = self
            .disk
            .stamp
            .ok_or_else(|| bad("元ファイルの状態が分かりません"))?;
        if file_stamp(&self.disk.path) != Some(stamp) {
            return Err(bad("元ファイルが外部で変わっています"));
        }
        if !self.encoding.same_body(self.disk.encoding) {
            return Err(bad(
                "文字コードを変えて保存する前の内容に戻しているため一時保存できません",
            ));
        }
        let mut edits = Edits {
            stamp,
            pieces: Vec::new(),
            add: Vec::new(),
        };
        let mut copied = 0;
        let disk = &self.disk.pieces;
        for p in self.tree.pieces() {
            let end = p.start + p.len;
            let mut at = p.start;
            while at < end {
                // at を含むか、at より前にある最後のピース
                let next = disk
                    .partition_point(|(d, _)| (src_key(d.src), d.start) <= (src_key(p.src), at));
                let found = next
                    .checked_sub(1)
                    .map(|i| &disk[i])
                    .filter(|(d, _)| d.src == p.src && at < d.start + d.len);
                if let Some((d, offset)) = found {
                    let to = end.min(d.start + d.len);
                    edits.push(false, offset + (at - d.start), to - at);
                    at = to;
                    continue;
                }
                let to = disk
                    .get(next)
                    .filter(|(d, _)| d.src == p.src)
                    .map_or(end, |(d, _)| end.min(d.start));
                if let Src::File(i) = p.src {
                    if self.source(i).work_file {
                        return Err(bad("すべて置換の結果を含むため一時保存できません"));
                    }
                    copied += to - at;
                    if copied > COPY_LIMIT {
                        return Err(bad("保存前に戻した内容が大きすぎるため一時保存できません"));
                    }
                }
                edits.push_add(self.bytes(&Piece {
                    start: at,
                    len: to - at,
                    ..p
                }));
                at = to;
            }
        }
        Ok(edits)
    }

    fn put_edits(&self, mut w: &mut impl Write, edits: &Edits) -> io::Result<()> {
        w.write_all(MAGIC)?;
        put(&mut w, nanos(edits.stamp.0))?;
        put(&mut w, edits.stamp.1)?;
        let label = self.encoding.label().as_bytes();
        put(&mut w, label.len() as u64)?;
        w.write_all(label)?;
        w.write_all(if self.line_ending == "\r\n" {
            b"C"
        } else {
            b"L"
        })?;
        put(&mut w, edits.pieces.len() as u64)?;
        for &(is_add, start, len) in &edits.pieces {
            w.write_all(&[u8::from(is_add)])?;
            put(&mut w, start)?;
            put(&mut w, len)?;
        }
        put(&mut w, edits.add.len() as u64)?;
        w.write_all(&edits.add)
    }

    /// 元ファイルを開き直し、一時保存した編集内容を当て直す（Undo 1 回で元ファイルの内容に戻る）。
    /// 元ファイルが一時保存したときと違えばエラー。
    pub fn open_with_edits(path: &Path, edits: &Path) -> io::Result<Self> {
        let mut r = BufReader::new(File::open(edits)?);
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(bad("一時保存した編集内容の形式が違います"));
        }
        let (mtime, len) = (get(&mut r)?, get(&mut r)?);
        let now = file_stamp(path).ok_or_else(|| bad("元ファイルを開けません"))?;
        if (nanos(now.0), now.1) != (mtime, len) {
            return Err(bad(
                "元ファイルが一時保存の後に変わったため、未保存の編集を戻せません",
            ));
        }
        let label_len = get(&mut r)? as usize;
        let mut label = vec![0u8; label_len.min(64)];
        r.read_exact(&mut label)?;
        let encoding = TextEncoding::from_label(std::str::from_utf8(&label).unwrap_or(""))
            .ok_or_else(|| bad("文字コードが分かりません"))?;
        let mut eol = [0u8; 1];
        r.read_exact(&mut eol)?;
        let count = get(&mut r)? as usize;
        let mut raw = Vec::with_capacity(count.min(1 << 20));
        for _ in 0..count {
            let mut kind = [0u8; 1];
            r.read_exact(&mut kind)?;
            raw.push((kind[0] == 1, get(&mut r)?, get(&mut r)?));
        }
        let add_len = get(&mut r)? as usize;
        let mut add = Vec::with_capacity(add_len);
        r.by_ref().take(add_len as u64).read_to_end(&mut add)?;
        if add.len() != add_len {
            return Err(bad("一時保存した編集内容が途中で切れています"));
        }

        let mut doc = Self::open_with_chunk(path, INDEX_CHUNK)?;
        let file_len = doc.sources[0].as_ref().map_or(0, |s| s.map.len() as u64);
        let block = u32::try_from(doc.blocks.len()).map_err(|_| bad("追加ブロックが多すぎます"))?;
        let mut pieces = Vec::with_capacity(raw.len());
        for (is_add, start, len) in raw {
            let end = start
                .checked_add(len)
                .ok_or_else(|| bad("ピースの範囲が不正です"))?;
            let piece = if is_add {
                if end > add.len() as u64 {
                    return Err(bad("ピースの範囲が不正です"));
                }
                let nl = memchr_iter(b'\n', &add[start as usize..end as usize]).count() as u64;
                Piece {
                    src: Src::Add(block),
                    start,
                    len,
                    nl,
                    pending: false,
                }
            } else {
                if end > file_len {
                    return Err(bad("ピースの範囲が不正です"));
                }
                Piece {
                    src: Src::File(0),
                    start,
                    len,
                    nl: 0,
                    pending: true,
                }
            };
            pieces.push(piece);
        }
        // 記録した時点で ASCII 以外を入力していれば、文字コードは決まっていた
        doc.encoding_undecided &= encoding == TextEncoding::Utf8 && add.is_ascii();
        doc.encoding = encoding;
        doc.line_ending = if eol[0] == b'C' { "\r\n" } else { "\n" };
        // 追加した文字は 1 つのブロックにまとめる（容量ちょうどなので、以後の入力は新しいブロックへ）
        add.shrink_to_fit();
        doc.blocks.push(add);
        let old = doc.tree.pieces();
        doc.replace_run(0, old.len(), &pieces);
        doc.current.push(Change {
            pos: 0,
            old,
            new: pieces,
            reencode: None,
        });
        doc.snapshot();
        doc.resolve_pending();
        Ok(doc)
    }
}
