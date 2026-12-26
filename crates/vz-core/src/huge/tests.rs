use super::snapshot::save_by_rename;
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("vz_huge_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut v = Vec::new();
    for i in 0..3000 {
        match rng.below(10) {
            0 => {}
            1 => v.extend(std::iter::repeat_n(b'x', 3000)),
            _ => v.extend(format!("line {i} あいう").as_bytes()),
        }
        v.extend(b"\n");
    }
    v
}

fn model_line_start(m: &[u8], line: usize) -> Option<u64> {
    if line == 0 {
        return Some(0);
    }
    memchr_iter(b'\n', m).nth(line - 1).map(|i| i as u64 + 1)
}

fn check(doc: &HugeDoc, model: &[u8], rng: &mut Rng) {
    doc.tree.check();
    assert_eq!(doc.len(), model.len() as u64, "長さ");
    assert_eq!(doc.read(0, doc.len()).as_ref(), model, "内容");
    let lines = memchr_iter(b'\n', model).count() + 1;
    assert_eq!(doc.line_count(), lines, "行数");
    for _ in 0..10 {
        let l = rng.below(lines as u64 + 2) as usize;
        assert_eq!(doc.line_start(l), model_line_start(model, l), "行頭 {l}");
        if l < lines {
            let col = rng.below(doc.line_char_len(l) as u64 + 1) as usize;
            let off = doc.pos_to_offset(l, col).unwrap();
            assert_eq!(
                doc.offset_to_pos(off),
                Some((l, col)),
                "位置の往復 {l}:{col}"
            );
        }
    }
}

#[test]
fn test_random_edits_match_model() {
    let dir = TempDir::new("model");
    for seed in [1u64, 7, 42] {
        let orig = sample(seed);
        let path = dir.0.join(format!("orig{seed}.txt"));
        std::fs::write(&path, &orig).unwrap();
        let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
        doc.wait_index();
        let mut rng = Rng(seed);
        let mut model = orig.clone();
        let mut history = vec![model.clone()];
        let mut at = 0usize;
        check(&doc, &model, &mut rng);
        for step in 0..800 {
            match rng.below(10) {
                0..=3 => {
                    let pos = rng.below(model.len() as u64 + 1);
                    let text = match rng.below(3) {
                        0 => "\n".to_string(),
                        1 => format!("ins{step}\nあ\n"),
                        _ => format!("t{step}"),
                    };
                    doc.insert(pos, &text).unwrap();
                    model.splice(pos as usize..pos as usize, text.bytes());
                    let mut p = pos + text.len() as u64;
                    for _ in 0..rng.below(4) {
                        doc.insert(p, "ab").unwrap();
                        model.splice(p as usize..p as usize, *b"ab");
                        p += 2;
                    }
                }
                4..=5 => {
                    let pos = rng.below(model.len() as u64 + 1);
                    let limit = if rng.below(10) == 0 { 50_000 } else { 200 };
                    let end = (pos + rng.below(limit)).min(model.len() as u64);
                    doc.delete(pos, end).unwrap();
                    model.drain(pos as usize..end as usize);
                }
                6..=7 => {
                    if doc.snapshot() {
                        history.truncate(at + 1);
                        history.push(model.clone());
                        at += 1;
                    }
                }
                8 => {
                    if doc.snapshot() {
                        history.truncate(at + 1);
                        history.push(model.clone());
                        at += 1;
                    }
                    if doc.undo().is_some() {
                        at -= 1;
                        model = history[at].clone();
                    }
                }
                _ => {
                    if doc.snapshot() {
                        history.truncate(at + 1);
                        history.push(model.clone());
                        at += 1;
                    }
                    if doc.redo().is_some() {
                        at += 1;
                        model = history[at].clone();
                    }
                }
            }
            check(&doc, &model, &mut rng);
        }
    }
}

#[test]
fn test_typing_coalesces_and_undo_limit() {
    let dir = TempDir::new("typing");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, b"hello\nworld\n").unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    for (i, c) in "abcdefghij".chars().enumerate() {
        doc.insert(6 + i as u64, &c.to_string()).unwrap();
    }
    // 元のピースが 2 つに分かれ、間に入力のピースが 1 つ
    assert_eq!(doc.piece_count(), 3);
    assert_eq!(doc.line_text(1), "abcdefghijworld");
    doc.undo();
    assert_eq!(doc.line_text(1), "world");
    // Undo は 200 回まで
    for i in 0..(MAX_UNDO + 10) {
        doc.insert(0, &format!("{i}")).unwrap();
        doc.snapshot();
    }
    let mut n = 0;
    while doc.undo().is_some() {
        n += 1;
    }
    assert_eq!(n, MAX_UNDO);
}

#[test]
fn test_undo_group_reverts_at_once() {
    let dir = TempDir::new("group");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, b"hello\n").unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    doc.insert(0, "0").unwrap();
    doc.begin_group();
    for i in 0..5 {
        doc.insert(1, &format!("{i}")).unwrap();
        // グループ中は区切らない
        assert!(!doc.snapshot());
    }
    doc.end_group();
    assert_eq!(doc.line_text(0), "043210hello");
    doc.undo();
    assert_eq!(doc.line_text(0), "0hello");
    doc.redo();
    assert_eq!(doc.line_text(0), "043210hello");
}

#[test]
fn test_editing_while_indexing() {
    let dir = TempDir::new("pending");
    let orig = sample(5);
    let path = dir.0.join("a.txt");
    std::fs::write(&path, &orig).unwrap();
    let mut doc = HugeDoc::open_manual(&path).unwrap();
    // 索引がまだ無い: 1 行だけ（終わりは分からない）
    assert!(doc.is_indexing());
    doc.feed_index(4096, 2);
    assert!(doc.is_indexing());
    let known = doc.line_count();
    let full_lines = memchr_iter(b'\n', &orig).count() + 1;
    assert!(known > 2 && known < full_lines, "known={known}");
    // 索引ができた範囲は編集できる
    let mut model = orig.clone();
    let off = doc.pos_to_offset(1, 2).unwrap();
    doc.insert(off, "[A]\n").unwrap();
    model.splice(off as usize..off as usize, *b"[A]\n");
    assert_eq!(doc.line_count(), known + 1);
    // 索引の範囲外は待つ
    let far = orig.len() as u64 - 10;
    assert_eq!(doc.insert(far, "x"), Err(EditError::Indexing));
    assert_eq!(doc.offset_to_pos(far), None);
    // 索引が完成すると、未確定のピースに改行数が入る
    doc.feed_index(4096, usize::MAX);
    assert!(!doc.is_indexing());
    let mut rng = Rng(3);
    check(&doc, &model, &mut rng);
    doc.insert(far + 4, "x").unwrap();
    model.splice(far as usize + 4..far as usize + 4, *b"x");
    check(&doc, &model, &mut rng);
    // 索引の作成中の編集も Undo できる
    doc.undo();
    doc.undo();
    assert_eq!(doc.read(0, doc.len()).as_ref(), &orig[..]);
}

#[test]
fn test_save_keeps_undo_and_converts_encoding() {
    let dir = TempDir::new("save");
    let path = dir.0.join("a.txt");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("一般書籍\r\n二行目\r\n");
    std::fs::write(&path, &sjis).unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    assert_eq!(doc.encoding, TextEncoding::ShiftJis);
    assert_eq!(doc.line_ending, "\r\n");
    assert_eq!(doc.line_text(0), "一般書籍");
    assert_eq!(doc.line_char_len(1), 3);
    // 2 行目の 2 文字目に挿入（改行は CRLF にそろう）
    let off = doc.pos_to_offset(1, 2).unwrap();
    doc.insert(off, "漢\n").unwrap();
    assert_eq!(doc.line_text(1), "二行漢");
    assert_eq!(doc.line_text(2), "目");
    assert_eq!(doc.insert(0, "😀"), Err(EditError::Unencodable('😀')));
    doc.snapshot();

    let (progress, cancel) = (AtomicU64::new(0), AtomicBool::new(false));
    doc.doc_snapshot()
        .save(
            &path,
            TextEncoding::ShiftJis,
            OnMixed::Refuse,
            &progress,
            &cancel,
        )
        .unwrap();
    let (expected, _, _) = encoding_rs::SHIFT_JIS.encode("一般書籍\r\n二行漢\r\n目\r\n");
    assert_eq!(std::fs::read(&path).unwrap(), expected.as_ref());
    // 保存後も古い対応付けから読めるので Undo できる
    doc.undo();
    assert_eq!(doc.line_text(1), "二行目");
    // UTF-8 BOM に変えて保存
    let out = dir.0.join("b.txt");
    doc.doc_snapshot()
        .save(
            &out,
            TextEncoding::Utf8Bom,
            OnMixed::Refuse,
            &progress,
            &cancel,
        )
        .unwrap();
    let mut want = b"\xEF\xBB\xBF".to_vec();
    want.extend("一般書籍\r\n二行目\r\n".as_bytes());
    assert_eq!(std::fs::read(&out).unwrap(), want);
    let names: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.contains("vzsave")), "{names:?}");
}

#[test]
fn test_replace_result_saved_by_rename() {
    let dir = TempDir::new("rename");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "x cat\ny cat\n").unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    assert_eq!(doc.whole_work_file(), None);
    // すべて置換の結果を作業ファイルとして取り込む
    let work = dir.0.join(".a.txt.vzwork-test.tmp");
    std::fs::write(&work, "x dog\ny dog\n").unwrap();
    doc.adopt_work_file(&work).unwrap();
    doc.wait_index();
    assert_eq!(doc.whole_work_file().as_deref(), Some(work.as_path()));
    // rename だけで保存し、作業ファイルを元ファイルとして扱う
    save_by_rename(&work, &path).unwrap();
    doc.promote_work_file(&work, &path);
    assert!(!work.exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "x dog\ny dog\n");
    assert_eq!(doc.whole_work_file(), None);
    // 保存後も置換前に戻せる
    doc.undo();
    assert_eq!(doc.line_text(0), "x cat");
    doc.redo();
    assert_eq!(doc.line_text(1), "y dog");
    drop(doc);
    // 元ファイルとして扱うので、閉じても消さない
    assert!(path.exists());
}

#[test]
fn test_heap_backing_when_mmap_fails() {
    let dir = TempDir::new("heap");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "one\ntwo\nthree").unwrap();
    let mut doc = HugeDoc::open_heap_for_test(&path).unwrap();
    doc.wait_index();
    assert!(doc.is_heap_backed());
    assert_eq!(doc.line_count(), 3);
    doc.insert(doc.pos_to_offset(1, 3).unwrap(), "!").unwrap();
    doc.snapshot();
    let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
    doc.doc_snapshot()
        .save(&path, TextEncoding::Utf8, OnMixed::Refuse, &p, &c)
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo!\nthree");
    doc.undo();
    assert_eq!(doc.line_text(1), "two");
}

#[test]
fn test_unsaved_edits_written_and_restored() {
    let dir = TempDir::new("edits");
    let path = dir.0.join("a.txt");
    let orig = sample(11);
    std::fs::write(&path, &orig).unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    doc.insert(doc.pos_to_offset(3, 2).unwrap(), "あいう\n追加")
        .unwrap();
    doc.delete(100, 5000).unwrap();
    doc.snapshot();
    let edited = doc.read(0, doc.len()).into_owned();
    let edits = dir.0.join("a.vzedit");
    doc.write_edits(&edits).unwrap();
    drop(doc);

    let mut back = HugeDoc::open_with_edits(&path, &edits).unwrap();
    back.wait_index();
    assert_eq!(back.read(0, back.len()).as_ref(), &edited[..]);
    assert!(back.is_modified());
    let mut rng = Rng(5);
    check(&back, &edited, &mut rng);
    // Undo 1 回で元ファイルの内容に戻る
    back.undo();
    assert_eq!(back.read(0, back.len()).as_ref(), &orig[..]);
    drop(back);

    // 元ファイルが変わっていたら戻さない
    std::fs::write(&path, b"changed\n").unwrap();
    assert!(HugeDoc::open_with_edits(&path, &edits).is_err());
}

#[test]
fn test_long_line_columns() {
    let dir = TempDir::new("long");
    let path = dir.0.join("a.txt");
    let mut data = "あ".repeat(100_000).into_bytes();
    data.extend(b"\nshort\n");
    std::fs::write(&path, &data).unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    assert_eq!(doc.line_char_len(0), 100_000);
    let seg = doc.line_segment(0, 90_000, 5);
    assert_eq!(seg, "あああああ");
    assert_eq!(doc.pos_to_offset(0, 90_000), Some(270_000));
    assert_eq!(doc.offset_to_pos(270_000), Some((0, 90_000)));
    doc.insert(270_000, "X").unwrap();
    assert_eq!(doc.line_segment(0, 89_999, 3), "あXあ");
}

/// 行末より前かの判定・切り詰めが、行全体を数えた結果と同じになる（長い行・短い行・編集後・範囲外の行）
#[test]
fn test_col_before_end_matches_char_len() {
    let dir = TempDir::new("colend");
    let path = dir.0.join("a.txt");
    let mut data = "あaい".repeat(9_000).into_bytes();
    data.extend("\nshort 猫\n\nx".as_bytes());
    std::fs::write(&path, &data).unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    let check = |doc: &HugeDoc| {
        for line in 0..doc.line_count() + 2 {
            let len = doc.line_char_len(line);
            let mut cols: Vec<usize> = (0..12).chain(len.saturating_sub(12)..len + 12).collect();
            cols.extend([
                4095, 4096, 4097, 8191, 8192, 12_288, 20_000, 26_999, 27_000, 27_001,
            ]);
            for col in cols {
                assert_eq!(
                    doc.col_before_end(line, col),
                    col < len,
                    "{line}:{col} / {len}"
                );
                assert_eq!(
                    doc.clamp_col(line, col),
                    col.min(len),
                    "{line}:{col} / {len}"
                );
            }
        }
    };
    check(&doc);
    doc.insert(doc.pos_to_offset(0, 13_000).unwrap(), "長い行に\n挿入")
        .unwrap();
    check(&doc);
    // 文字位置を使わない位置確認は、行頭から数えて確認したときと同じ結果
    for off in [0, 1, 3, 40_000, doc.len(), doc.len() + 5] {
        assert_eq!(
            doc.check_resolved(off).is_ok(),
            doc.offset_to_pos(off).is_some()
        );
    }
}

/// Shift_JIS のファイルを UTF-8 で保存した後も、表示・編集・次の保存・Undo が正しく続けられる
#[test]
fn test_editing_continues_after_saving_in_another_encoding() {
    use crate::buffer::TextBuffer;
    let dir = TempDir::new("reencode");
    let path = dir.0.join("a.txt");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("一般書籍\r\n二行目\r\n");
    std::fs::write(&path, &sjis).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    buf.set_cursor(1, 3);
    buf.insert_text("追加");
    buf.save_to_path_as(&path, TextEncoding::Utf8).unwrap();
    buf.huge_mut().unwrap().wait_index();
    assert_eq!(buf.encoding, TextEncoding::Utf8);
    assert!(!buf.dirty);
    assert_eq!(buf.line(0), "一般書籍");
    assert_eq!(buf.line(1), "二行目追加");
    assert_eq!(buf.cursor_pos(), (1, 5));

    // Shift_JIS で表せない文字も入力でき、次の保存も UTF-8 でそろう
    buf.set_cursor(0, 4);
    buf.insert_text("😀");
    buf.save_to_path(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "一般書籍😀\r\n二行目追加\r\n"
    );
    buf.undo();
    assert_eq!(buf.line(0), "一般書籍");
    assert!(buf.dirty);
}

/// 保存（上書き・名前を付けて）の後に編集しても、未保存の編集を一時保存して復元できる
#[test]
fn test_edits_after_saving_written_and_restored() {
    use crate::buffer::TextBuffer;
    let dir = TempDir::new("edits_saved");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("一行目\r\n二行目\r\n");
    for (name, encoding) in [
        ("a.txt", TextEncoding::ShiftJis),
        ("b.txt", TextEncoding::ShiftJis),
        ("a.txt", TextEncoding::Utf8),
        ("b.txt", TextEncoding::Utf8Bom),
    ] {
        let path = dir.0.join("a.txt");
        std::fs::write(&path, &sjis).unwrap();
        let mut buf = TextBuffer::open_huge(&path).unwrap();
        buf.huge_mut().unwrap().wait_index();
        buf.insert_text("保存前");
        let saved = dir.0.join(name);
        buf.save_to_path_as(&saved, encoding).unwrap();
        buf.huge_mut().unwrap().wait_index();
        buf.set_cursor(1, 0);
        buf.insert_text("保存後");
        let edits = dir.0.join("a.vzedit");
        buf.write_huge_edits(&edits)
            .unwrap_or_else(|e| panic!("{name} {encoding}: {e}"));
        drop(buf);

        let mut back = TextBuffer::open_huge_with_edits(&saved, &edits).unwrap();
        back.huge_mut().unwrap().wait_index();
        assert_eq!(back.encoding, encoding);
        assert_eq!(back.line(0), "保存前一行目", "{name} {encoding}");
        assert_eq!(back.line(1), "保存後二行目", "{name} {encoding}");
        drop(back);
    }
}

/// 文字コードを変えた保存をまたいで、Undo / Redo と保存ができる
#[test]
fn test_undo_and_redo_across_an_encoding_change() {
    use crate::buffer::TextBuffer;
    let dir = TempDir::new("reencode_undo");
    let path = dir.0.join("a.txt");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("一行目\n二行目\n");
    std::fs::write(&path, &sjis).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let text = |buf: &TextBuffer| {
        (0..buf.line_count())
            .map(|i| buf.line(i).into_owned() + "|")
            .collect::<String>()
    };
    // 文字コードを変えない文書と、同じ操作で同じ内容・カーソル位置になる
    let plain_path = dir.0.join("plain.txt");
    std::fs::write(&plain_path, "一行目\n二行目\n").unwrap();
    let mut plain = TextBuffer::open_huge(&plain_path).unwrap();
    plain.huge_mut().unwrap().wait_index();
    for b in [&mut buf, &mut plain] {
        b.set_cursor(0, 3);
        b.insert_text("甲");
        b.set_cursor(1, 1);
        b.insert_text("乙");
        b.undo();
    }
    // やり直しが残った状態で保存する
    buf.save_to_path_as(&path, TextEncoding::Utf8Bom).unwrap();
    plain.save_to_path(&plain_path).unwrap();
    assert!(!buf.dirty);
    let disk =
        |encoding: TextEncoding| encoding.decode(&std::fs::read(&path).unwrap()).into_owned();
    assert_eq!(disk(TextEncoding::Utf8Bom), "一行目甲\n二行目\n");
    for (step, (redo, expected)) in [
        (true, "一行目甲|二乙行目||"),
        (false, "一行目甲|二行目||"),
        (false, "一行目|二行目||"),
        (false, "一行目|二行目||"),
        (true, "一行目甲|二行目||"),
        (true, "一行目甲|二乙行目||"),
        (false, "一行目甲|二行目||"),
    ]
    .into_iter()
    .enumerate()
    {
        let moved = [&mut buf, &mut plain].map(|b| if redo { b.redo() } else { b.undo() });
        assert_eq!(moved[0], moved[1], "{step}");
        assert_eq!(text(&buf), expected, "{step}");
        assert_eq!(text(&plain), expected, "{step}");
        assert_eq!(buf.cursor_pos(), plain.cursor_pos(), "{step}");
        assert_eq!(buf.dirty, plain.dirty, "{step}");
    }

    // 保存前まで戻しても、保存する文字コードは変えた後のまま
    buf.undo();
    assert!(buf.huge_edits_bytes().is_err());
    assert_eq!(buf.encoding, TextEncoding::Utf8Bom);
    buf.save_to_path(&path).unwrap();
    assert_eq!(disk(TextEncoding::Utf8Bom), "一行目\n二行目\n");
    buf.set_cursor(1, 0);
    buf.insert_text("😀");
    assert_eq!(text(&buf), "一行目|😀二行目||");
    // 表せない文字があれば Shift_JIS では保存できず、ファイルも文書も変わらない
    assert!(buf.save_to_path_as(&path, TextEncoding::ShiftJis).is_err());
    assert_eq!(disk(TextEncoding::Utf8Bom), "一行目\n二行目\n");
    assert_eq!(text(&buf), "一行目|😀二行目||");
    buf.undo();
    buf.save_to_path_as(&path, TextEncoding::ShiftJis).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), sjis.as_ref());
    assert_eq!(text(&buf), "一行目|二行目||");

    // 空の文書でも文字コードを変えられる
    buf.select_all();
    buf.delete_selection();
    buf.save_to_path_as(&path, TextEncoding::Utf8).unwrap();
    buf.insert_text("😀");
    assert_eq!(text(&buf), "😀|");
    buf.undo();
    buf.undo();
    assert_eq!(text(&buf), "一行目|二行目||");
}

/// ランダムな編集・Undo・Redo・保存を重ねても、一時保存した編集内容を保存先に当て直すと同じ内容になる
#[test]
fn test_edits_match_model_after_saves_and_undo() {
    use crate::buffer::TextBuffer;
    let dir = TempDir::new("edits_model");
    let mut rng = Rng(9);
    let path = dir.0.join("a.txt");
    std::fs::write(&path, sample(9)).unwrap();
    let mut buf = TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let mut file = path.clone();
    for step in 0..300u64 {
        let line = rng.below(buf.line_count() as u64) as usize;
        buf.set_cursor(line, rng.below(5) as usize);
        match rng.below(8) {
            0..=2 => buf.insert_text(&format!("追加{step}\n")),
            3 => {
                buf.begin_selection_if_none();
                buf.set_cursor(line + rng.below(20) as usize, 2);
                buf.delete_selection();
            }
            4..=5 => {
                buf.undo();
            }
            6 => {
                buf.redo();
            }
            _ => {
                file = dir.0.join(format!("{}.txt", rng.below(3)));
                let encoding = [TextEncoding::Utf8, TextEncoding::Utf8Bom][rng.below(2) as usize];
                buf.save_to_path_as(&file, encoding).unwrap();
            }
        }
        let edits = dir.0.join("a.vzedit");
        buf.write_huge_edits(&edits).unwrap();
        let back = HugeDoc::open_with_edits(&file, &edits).unwrap();
        let doc = buf.huge().unwrap();
        assert_eq!(back.len(), doc.len(), "{step}");
        assert_eq!(back.read(0, back.len()), doc.read(0, doc.len()), "{step}");
    }
}

/// すべて置換の結果を保存した後の編集も一時保存できる（保存前はできない）
#[test]
fn test_edits_after_saving_replace_result() {
    let dir = TempDir::new("edits_replace");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "x cat\n").unwrap();
    let mut doc = HugeDoc::open_with_chunk(&path, 4096).unwrap();
    doc.wait_index();
    let work = dir.0.join(".a.txt.vzwork-test.tmp");
    std::fs::write(&work, "x dog\n").unwrap();
    doc.adopt_work_file(&work).unwrap();
    doc.wait_index();
    assert!(doc.edits_bytes().is_err());
    let rev = doc.current_rev();
    let saved = save_by_rename(&work, &path).unwrap();
    doc.promote_work_file(&work, &path);
    doc.saved_as(&path, TextEncoding::Utf8, rev, saved);
    doc.insert(0, "new ").unwrap();
    let edits = dir.0.join("a.vzedit");
    doc.write_edits(&edits).unwrap();
    let mut back = HugeDoc::open_with_edits(&path, &edits).unwrap();
    back.wait_index();
    assert_eq!(back.line_text(0), "new x dog");
}

/// 履歴の上限を超えて編集すると、Undo で戻し切っても開いた時点には戻らないので、未保存のままにする
#[test]
fn undo_beyond_the_limit_stays_modified() {
    let dir = TempDir::new("undo_limit");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "abc\n").unwrap();
    let mut doc = HugeDoc::open(&path).unwrap();
    doc.wait_index();
    for _ in 0..MAX_UNDO {
        doc.insert(0, "x").unwrap();
        doc.snapshot();
    }
    while doc.undo().is_some() {}
    assert!(!doc.is_modified());
    while doc.redo().is_some() {}
    doc.insert(0, "y").unwrap();
    while doc.undo().is_some() {}
    assert_eq!(doc.read(0, doc.len()).as_ref(), b"xabc\n");
    assert!(doc.is_modified());
}

/// Undo グループの途中で保存しても、その後の変更は未保存とみなす
#[test]
fn edits_after_saving_inside_a_group_are_modified() {
    let dir = TempDir::new("group_save");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, "abc\n").unwrap();
    let mut buf = crate::buffer::TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    buf.begin_undo_group();
    buf.insert_text("X");
    buf.save_to_path(&path).unwrap();
    assert!(!buf.dirty);
    buf.insert_text("Y");
    assert!(buf.dirty);
    buf.end_undo_group();
    assert!(buf.dirty && buf.huge().unwrap().is_modified());
}

fn save_doc(doc: &mut HugeDoc, path: &Path, to: TextEncoding, on_mixed: OnMixed) -> io::Result<()> {
    let rev = doc.current_rev();
    let (p, c) = (AtomicU64::new(0), AtomicBool::new(false));
    let saved = doc.doc_snapshot().save(path, to, on_mixed, &p, &c)?;
    doc.saved_as(path, to, rev, saved);
    Ok(())
}

fn mixed_error(error: &io::Error) -> MixedEncoding {
    *error.get_ref().unwrap().downcast_ref().unwrap()
}

/// 先頭 1MB が ASCII だけのファイルは、索引を作りながら文字コードを決める
#[test]
fn encoding_after_an_ascii_head_is_decided_by_the_index() {
    let dir = TempDir::new("late_encoding");
    let path = dir.0.join("a.txt");
    let head = b"ascii line\r\n".repeat(DETECT_SAMPLE / 12 + 100);
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本語の行\r\n");
    for (tail, expected) in [
        (&sjis[..], TextEncoding::ShiftJis),
        ("日本語の行\r\n".as_bytes(), TextEncoding::Utf8),
        (b"only ascii\r\n", TextEncoding::Utf8),
        (b"\xFF\xFF\r\n", TextEncoding::Utf8),
    ] {
        std::fs::write(&path, [&head[..], tail].concat()).unwrap();
        let mut buf = crate::buffer::TextBuffer::open_huge(&path).unwrap();
        // 決まるまでは ASCII だけ入力でき、文字コードも変えられない
        let doc = buf.huge_mut().unwrap();
        assert!(doc.is_encoding_undecided());
        assert_eq!(doc.insert(0, "あ"), Err(EditError::EncodingUnknown));
        doc.insert(0, "x").unwrap();
        let out = dir.0.join("out.txt");
        let _ = std::fs::remove_file(&out);
        assert!(save_doc(doc, &out, TextEncoding::ShiftJis, OnMixed::Refuse).is_err());
        assert!(!out.exists());
        // 確認中に保存しても元のバイトのまま書き、後で決まった文字コードを使う
        save_doc(doc, &out, TextEncoding::Utf8, OnMixed::Refuse).unwrap();
        assert_eq!(
            std::fs::read(&out).unwrap(),
            [b"x", &head[..], tail].concat()
        );
        doc.wait_index();
        assert!(!doc.is_encoding_undecided());
        assert_eq!(doc.encoding, expected);
        buf.poll();
        assert_eq!(buf.encoding, expected);
        let doc = buf.huge_mut().unwrap();
        doc.insert(0, "あ").unwrap();
        save_doc(doc, &out, expected, OnMixed::Keep).unwrap();
        let want = [&expected.encode("あx").unwrap(), &head[..], tail].concat();
        assert_eq!(std::fs::read(&out).unwrap(), want);
        // Grep も同じ文字コードで読む
        let map = Arc::new(Backing::Heap([&head[..], tail].concat()));
        assert_eq!(DocSnapshot::from_map(map).encoding, expected);
    }
}

/// UTF-8 に少しだけ壊れたバイトがあっても、Shift_JIS と取り違えない
#[test]
fn a_few_broken_bytes_do_not_change_the_detected_encoding() {
    let dir = TempDir::new("broken_utf8");
    let path = dir.0.join("a.txt");
    let body = [
        "正しい行\n".as_bytes(),
        b"broken \xFF\n",
        "正しい行\n".as_bytes(),
    ]
    .concat();
    std::fs::write(&path, body).unwrap();
    let doc = HugeDoc::open(&path).unwrap();
    assert_eq!(doc.encoding, TextEncoding::Utf8);
}

/// 文字コードが混ざった文書は書く前に知らせ、元のままか、そろえて保存できる
#[test]
fn mixed_encodings_are_reported_kept_or_converted() {
    let dir = TempDir::new("mixed");
    let path = dir.0.join("a.txt");
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("漢字ｶﾅ\n");
    let utf8 = "日本語\n".as_bytes();
    let text = "日本語\n漢字ｶﾅ\n日本語\n";
    let body = [utf8, &sjis, utf8].concat();
    // どちらの文字コードと判定していても、合わない行を見つける
    for doc_encoding in [TextEncoding::Utf8, TextEncoding::ShiftJis] {
        for to in TextEncoding::ALL {
            std::fs::write(&path, &body).unwrap();
            let mut doc = HugeDoc::open(&path).unwrap();
            doc.wait_index();
            assert_eq!(doc.encoding, TextEncoding::Utf8);
            doc.set_encoding(doc_encoding);
            doc.insert(0, "x").unwrap();
            let edited = [b"x", &body[..]].concat();
            let error = save_doc(&mut doc, &path, to, OnMixed::Refuse).unwrap_err();
            let bad = if doc_encoding == TextEncoding::Utf8 {
                1
            } else {
                2
            };
            assert_eq!(
                mixed_error(&error),
                MixedEncoding {
                    encoding: doc_encoding,
                    lines: bad,
                    unreadable: 0
                }
            );
            assert_eq!(std::fs::read(&path).unwrap(), body);

            let kept = dir.0.join("kept.txt");
            if doc_encoding.same_body(to) {
                save_doc(&mut doc, &kept, to, OnMixed::Keep).unwrap();
                assert_eq!(std::fs::read(&kept).unwrap(), [to.bom(), &edited].concat());
            } else if doc_encoding == TextEncoding::Utf8 {
                assert!(save_doc(&mut doc, &kept, to, OnMixed::Keep).is_err());
            }
            let _ = std::fs::remove_file(&kept);

            save_doc(&mut doc, &path, to, OnMixed::Convert).unwrap();
            let want = to.encode(&format!("x{text}")).unwrap().into_owned();
            assert_eq!(std::fs::read(&path).unwrap(), [to.bom(), &want].concat());
            // 保存後の文書はそろえた内容を指し、保存前へも戻せる
            assert_eq!(doc.read(0, doc.len()).as_ref(), want);
            assert_eq!(doc.line_text(1), "漢字ｶﾅ");
            assert!(!doc.is_modified());
            doc.undo();
            assert_eq!(doc.read(0, doc.len()).as_ref(), body);
            assert!(doc.is_modified());
            doc.redo();
            assert!(!doc.is_modified());
            assert_eq!(doc.read(0, doc.len()).as_ref(), want);
        }
    }
}

/// どちらの文字コードでも読めないバイトは数を知らせ、そろえると U+FFFD になる
#[test]
fn unreadable_bytes_are_counted() {
    let dir = TempDir::new("unreadable");
    let path = dir.0.join("a.txt");
    std::fs::write(&path, b"ok\n\xE3\x81\x82 \xFF\xFF\n").unwrap();
    let mut doc = HugeDoc::open(&path).unwrap();
    doc.wait_index();
    let error = save_doc(&mut doc, &path, TextEncoding::Utf8, OnMixed::Refuse).unwrap_err();
    assert_eq!(
        (mixed_error(&error).lines, mixed_error(&error).unreadable),
        (1, 2)
    );
    // Shift_JIS では U+FFFD を表せないので、元のファイルを変えずにエラーにする
    assert!(save_doc(&mut doc, &path, TextEncoding::ShiftJis, OnMixed::Convert).is_err());
    assert!(std::fs::read(&path).unwrap().ends_with(b"\xFF\xFF\n"));
    save_doc(&mut doc, &path, TextEncoding::Utf8, OnMixed::Convert).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "ok\nあ \u{FFFD}\u{FFFD}\n"
    );
}

/// 読めないバイトを含む行は、行の編集で書き直さない
#[test]
fn line_edits_refuse_unreadable_lines() {
    let dir = TempDir::new("unreadable_edit");
    let path = dir.0.join("a.txt");
    let body = b"\xE3\x81\x82 ok\nbad \xFF\n";
    std::fs::write(&path, body).unwrap();
    let mut buf = crate::buffer::TextBuffer::open_huge(&path).unwrap();
    buf.huge_mut().unwrap().wait_index();
    let content = |buf: &crate::buffer::TextBuffer| {
        let h = buf.huge().unwrap();
        h.read(0, h.len()).into_owned()
    };
    buf.set_cursor(1, 0);
    buf.duplicate_line();
    assert_eq!(content(&buf), body);
    assert!(buf.take_error().is_some());
    buf.select_all();
    buf.indent_selection(false);
    assert_eq!(content(&buf), body);
    assert!(buf.take_error().is_some());
    buf.clear_selection();
    buf.set_cursor(0, 0);
    buf.duplicate_line();
    assert!(content(&buf).starts_with("あ ok\nあ ok\n".as_bytes()));
}

/// 入力した直後（まとめる前）にすべて置換の結果を取り込んでも、結果が片付けられない
#[test]
fn replace_result_is_kept_right_after_typing() {
    let dir = TempDir::new("adopt_after_typing");
    let path = dir.0.join("a.txt");
    std::fs::write(
        &path, "cat
",
    )
    .unwrap();
    let mut doc = HugeDoc::open(&path).unwrap();
    doc.wait_index();
    doc.insert(0, "x").unwrap();
    let work = dir.0.join("work.tmp");
    std::fs::write(
        &work, "xdog
",
    )
    .unwrap();
    doc.adopt_work_file(&work).unwrap();
    doc.wait_index();
    assert_eq!(doc.line_text(0), "xdog");
    doc.undo();
    assert_eq!(doc.line_text(0), "xcat");
    doc.undo();
    assert_eq!(doc.line_text(0), "cat");
}
