mod brackets;
mod editing;
mod history;
mod movement;

use crate::encoding::{decode_mixed_line, TextEncoding};
use crate::huge::{HugeDoc, OnMixed, SavedFile, HUGE_FILE_THRESHOLD};
use crate::search::JoinedText;
use history::{LineUndo, UndoEntry};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    AsciiWord,
    AsciiPunct,
    Hiragana,
    Katakana,
    Cjk,
    Other,
}

fn classify_char(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_ascii_alphanumeric() || c == '_' {
        CharClass::AsciiWord
    } else if c.is_ascii_punctuation() {
        CharClass::AsciiPunct
    } else if ('\u{3040}'..='\u{309F}').contains(&c) {
        CharClass::Hiragana
    } else if ('\u{30A0}'..='\u{30FF}').contains(&c) || ('\u{FF65}'..='\u{FF9F}').contains(&c) {
        CharClass::Katakana
    } else if ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c) {
        CharClass::Cjk
    } else {
        CharClass::Other
    }
}

/// 曖昧幅の文字のうち全角で描くもの（U+0000〜U+FFFF のビット集合）。
/// 画面のフォントで測って `set_wide_ambiguous` で決める。設定しなければすべて半角。
static WIDE_AMBIGUOUS: [AtomicU64; 0x10000 / 64] = [const { AtomicU64::new(0) }; 0x10000 / 64];

/// East Asian Width が曖昧（A）で、フォントによって半角にも全角にもなる文字か。
/// unicode-width の CJK 幅はギリシャ文字・キリル文字を半角とするので、その A の範囲は別に加える。
pub fn is_ambiguous_width(c: char) -> bool {
    c.width() == Some(1)
        && (c.width_cjk() == Some(2) || matches!(c, 'Α'..='Ω' | 'α'..='ω' | 'Ё' | 'А'..='я' | 'ё'))
}

/// 全角で描くかどうかを測る対象の曖昧幅の文字（基本多言語面のみ）。
pub fn ambiguous_width_chars() -> impl Iterator<Item = char> {
    ('\u{A1}'..='\u{FFFF}').filter(|&c| is_ambiguous_width(c))
}

/// 全角で描く曖昧幅の文字を設定し直す（それ以外の曖昧幅の文字は半角に戻る）。
pub fn set_wide_ambiguous(chars: impl IntoIterator<Item = char>) {
    for word in &WIDE_AMBIGUOUS {
        word.store(0, Ordering::Relaxed);
    }
    for c in chars {
        let i = c as usize;
        if i < 0x10000 && is_ambiguous_width(c) {
            WIDE_AMBIGUOUS[i / 64].fetch_or(1 << (i % 64), Ordering::Relaxed);
        }
    }
}

/// `set_wide_ambiguous` で全角とした曖昧幅の文字か。
pub fn is_wide_ambiguous(c: char) -> bool {
    let i = c as usize;
    i < 0x10000 && WIDE_AMBIGUOUS[i / 64].load(Ordering::Relaxed) & (1 << (i % 64)) != 0
}

/// Visual column width of a single character in a monospace terminal/editor grid.
/// 曖昧幅の文字は、画面のフォントが全角で描くものを 2 とする（`set_wide_ambiguous`）。
pub fn char_display_width(c: char) -> usize {
    if c == '\t' {
        4
    } else if c.is_ascii() {
        1
    } else {
        let w = c.width().unwrap_or(1).max(1);
        if w == 1 && is_wide_ambiguous(c) {
            2
        } else {
            w
        }
    }
}

/// Convert a character index in a line string to its byte index.
pub fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

/// Expand tabs to spaces for consistent visual width display.
pub fn expand_tabs_for_display(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\t' {
            out.push_str("    ");
        } else {
            out.push(c);
        }
    }
    out
}

const MAX_UNDO_HISTORY: usize = 200;
/// 巨大ファイルで表示桁を数える上限（これより右は文字数を桁とみなす）
const HUGE_VISUAL_COL_LIMIT: usize = 200_000;
/// 巨大ファイルの単語移動で、カーソルの前後に見る文字数
const HUGE_WORD_WINDOW: usize = 65_536;

/// ディスク上のファイルの状態（更新日時, サイズ）。外部での変更の検知に使う。
pub type FileStamp = (SystemTime, u64);

/// ファイルの現在の状態。読めなければ None。
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// ファイルを読み、改行を `\n` にそろえて行に分ける（元の改行コードも返す）。
/// 文字コードは自動で判定する（UTF-8・UTF-8 BOM・Shift_JIS）。混在していれば行ごとに判別する。
pub fn read_lines(path: &Path) -> io::Result<(Vec<String>, &'static str)> {
    let doc = match load_document(path)? {
        Loaded::Normal(doc, _) => doc,
        Loaded::Mixed(bytes) => {
            let encoding = TextEncoding::detect_by_lines(&bytes).unwrap_or_default();
            let mut text = String::with_capacity(bytes.len());
            for line in bytes.split_inclusive(|&b| b == b'\n') {
                text.push_str(&decode_mixed_line(line, encoding).0);
            }
            NormalDocument::parse(text.strip_prefix('\u{FEFF}').unwrap_or(&text))
        }
    };
    Ok((doc.lines, doc.line_ending))
}

enum Loaded {
    Normal(NormalDocument, TextEncoding),
    /// 文字コードが混在しているか、読めないバイトがある（ファイルの中身のまま）
    Mixed(Vec<u8>),
}

fn load_document(path: &Path) -> io::Result<Loaded> {
    let bytes = fs::read(path)?;
    let decoded = TextEncoding::decode_document(&bytes)?
        .map(|(encoding, text)| Loaded::Normal(NormalDocument::parse(&text), encoding));
    Ok(decoded.unwrap_or(Loaded::Mixed(bytes)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineBreak {
    Default,
    Lf,
    CrLf,
    Cr,
}

impl LineBreak {
    fn as_str(self, default: &str) -> &str {
        match self {
            Self::Default => default,
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

struct NormalDocument {
    lines: Vec<String>,
    breaks: Vec<LineBreak>,
    line_ending: &'static str,
}

impl NormalDocument {
    fn parse(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut breaks = Vec::new();
        let (mut lf, mut crlf, mut cr) = (0, 0, 0);
        let mut start = 0;
        let bytes = text.as_bytes();
        let mut positions = memchr::memchr2_iter(b'\r', b'\n', bytes).peekable();
        while let Some(end) = positions.next() {
            lines.push(text[start..end].to_owned());
            start = end + 1;
            let ending = if bytes[end] == b'\n' {
                lf += 1;
                LineBreak::Lf
            } else if positions.peek() == Some(&start) && bytes[start] == b'\n' {
                positions.next();
                start += 1;
                crlf += 1;
                LineBreak::CrLf
            } else {
                cr += 1;
                LineBreak::Cr
            };
            breaks.push(ending);
        }
        // 末尾改行の後には空行を持つ。最終行自身には改行が無い。
        lines.push(text[start..].to_owned());
        breaks.push(LineBreak::Default);
        let line_ending = if crlf > lf && crlf > cr {
            "\r\n"
        } else if cr > lf && cr > crlf {
            "\r"
        } else {
            "\n"
        };
        Self {
            lines,
            breaks,
            line_ending,
        }
    }
}

/// 行を `encoding` のバイト列にする（BOM と改行コードを含む）。
/// 表せない文字があれば、その位置（1 始まりの行・桁）を書いたエラーにする。
pub fn encode_lines(
    lines: &[String],
    line_ending: &str,
    encoding: TextEncoding,
) -> io::Result<Vec<u8>> {
    encode_document(lines, &[], line_ending, encoding)
}

fn encode_document(
    lines: &[String],
    breaks: &[LineBreak],
    line_ending: &str,
    encoding: TextEncoding,
) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(lines.iter().map(|l| l.len() + 2).sum());
    out.extend_from_slice(encoding.bom());
    let separators = std::iter::once("").chain(output_line_breaks(lines, breaks, line_ending));
    for (i, (line, separator)) in lines.iter().zip(separators).enumerate() {
        out.extend_from_slice(separator.as_bytes());
        let bytes = encoding
            .encode(line)
            .map_err(|e| unencodable_error(encoding, i, e))?;
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

fn output_line_breaks<'a>(
    lines: &'a [String],
    breaks: &'a [LineBreak],
    default: &'a str,
) -> impl Iterator<Item = &'a str> {
    let mut previous = "";
    lines
        .iter()
        .take(lines.len().saturating_sub(1))
        .enumerate()
        .map(move |(i, line)| {
            let ending = breaks
                .get(i)
                .map_or(default, |ending| ending.as_str(default));
            // 空行の前後が CR と LF なら、CRLF 1個と解釈されないよう後ろを CRLF にする。
            let output = if previous == "\r" && line.is_empty() && ending == "\n" {
                "\r\n"
            } else {
                ending
            };
            previous = output;
            output
        })
}

/// 表せない文字のエラー（`line` は 0 始まり）。
pub fn unencodable_error(
    encoding: TextEncoding,
    line: usize,
    e: crate::encoding::EncodeError,
) -> io::Error {
    io::Error::other(format!(
        "{}行{}桁の「{}」は {encoding} で保存できません（ファイル→文字コードを指定して保存で UTF-8 などに変えてください）",
        line + 1,
        e.index + 1,
        e.ch,
    ))
}

/// 改行（\r\n・\r）を \n にそろえる。\r が無ければコピーしない。
pub(crate) fn normalize_newlines(s: &str) -> Cow<'_, str> {
    if s.contains('\r') {
        Cow::Owned(s.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(s)
    }
}

/// コピー・切り取りでクリップボードへ渡す上限（巨大ファイル）
pub const CLIPBOARD_LIMIT: u64 = 16 << 20;

/// テキストのバッファ。中身は行の配列（通常ファイルモード）か、
/// 巨大ファイルモードの `HugeDoc`（Piece Tree）のどちらか。画面側はどちらも同じ API で扱う。
pub struct TextBuffer {
    /// 通常ファイルモードの行（巨大ファイルモードでは使わない）
    pub(crate) lines: Vec<String>,
    /// 各行の直後にある改行。最終行の値は書き出さない。
    breaks: Vec<LineBreak>,
    /// 巨大ファイルモードの文書
    huge: Option<HugeDoc>,
    /// 巨大ファイルで編集できなかった理由（画面側が取り出してステータスに出す）
    error: Option<String>,
    /// 巨大ファイルで、続けて入力している位置（Undo を 1 回にまとめる）
    typing_at: Option<TextPos>,
    /// 0-indexed current line
    pub cursor_line: usize,
    /// 0-indexed character column within `lines[cursor_line]`
    pub cursor_col: usize,
    /// Remembered visual column for vertical diamond movement (Ctrl+E / Ctrl+X)
    preferred_visual_col: Option<usize>,
    pub file_path: Option<PathBuf>,
    pub dirty: bool,
    /// Monotonically increasing revision incremented on every text mutation (for view caches)
    pub revision: u64,
    // 最近の編集位置。離れていたタブは古い結果を破棄して再開する。
    /// 版の範囲ごとの変更行（先頭の変更行, 末尾から数えて変わっていない行数）。
    line_changes: VecDeque<(Range<u64>, usize, usize)>,
    pub encoding: TextEncoding,
    /// 巨大ファイルで `encoding` が仮のもの（索引ができると決まる）
    encoding_undecided: bool,
    pub line_ending: &'static str,
    undo_stack: VecDeque<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    /// Undo グループ（マクロの実行）中に積んだ履歴。閉じるときに 1 件にまとめる。
    undo_group: Option<Vec<LineUndo>>,
    /// 範囲選択の起点（行, 文字位置）。カーソルとの間が選択範囲。None なら選択なし。
    /// 編集操作と検索結果の選択に使う。
    pub anchor: Option<(usize, usize)>,
    /// 読み込み・保存した時点のファイルの状態（外部での変更の検知用）。未作成なら None。
    pub disk_stamp: Option<FileStamp>,
    /// 改行をまたぐ検索用に行をつないだ本文と、その版。版が変わったら作り直す
    joined: RefCell<Option<(u64, Arc<JoinedText>)>>,
}

/// 文書内の位置（行, 文字位置）。
pub type TextPos = (usize, usize);

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            breaks: vec![LineBreak::Default],
            huge: None,
            error: None,
            typing_at: None,
            cursor_line: 0,
            cursor_col: 0,
            preferred_visual_col: None,
            file_path: None,
            dirty: false,
            revision: 0,
            line_changes: VecDeque::new(),
            encoding: TextEncoding::Utf8,
            encoding_undecided: false,
            line_ending: "\n",
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            undo_group: None,
            anchor: None,
            disk_stamp: None,
            joined: RefCell::new(None),
        }
    }

    /// テキストの内容から作る（無題・テスト用）。
    pub fn from_lines(lines: Vec<String>) -> Self {
        let mut buf = Self::new();
        if !lines.is_empty() {
            buf.breaks = vec![LineBreak::Default; lines.len()];
            buf.lines = lines;
        }
        buf
    }

    /// UTF-8 の本文を、元の改行を保持した通常バッファにする。
    pub fn from_text(text: &str) -> Self {
        let doc = NormalDocument::parse(text);
        Self {
            lines: doc.lines,
            breaks: doc.breaks,
            line_ending: doc.line_ending,
            ..Self::new()
        }
    }

    /// 通常バッファの本文を UTF-8 で書き出す。一時保存・タブ移動で使う。
    pub fn write_text(&self, mut out: impl io::Write) -> io::Result<()> {
        let separators = std::iter::once("").chain(output_line_breaks(
            &self.lines,
            &self.breaks,
            self.line_ending,
        ));
        for (line, separator) in self.lines.iter().zip(separators) {
            out.write_all(separator.as_bytes())?;
            out.write_all(line.as_bytes())?;
        }
        Ok(())
    }

    /// ファイルを開く。`HUGE_FILE_THRESHOLD` 以上なら巨大ファイルモードにする。
    /// 文字コードが混在しているときも、触らない行を元のバイトのまま保存できる巨大ファイルモードにする。
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let stamp = file_stamp(path);
        if stamp.is_some_and(|(_, len)| len >= HUGE_FILE_THRESHOLD) {
            return Self::open_huge(path);
        }
        let (doc, encoding) = match load_document(path)? {
            Loaded::Normal(doc, encoding) => (doc, encoding),
            Loaded::Mixed(bytes) => {
                let mut buf = Self::from_huge_doc(HugeDoc::from_bytes(path, bytes)?, path);
                buf.disk_stamp = stamp;
                return Ok(buf);
            }
        };
        Ok(Self {
            lines: doc.lines,
            breaks: doc.breaks,
            file_path: Some(path.to_path_buf()),
            revision: 1,
            encoding,
            line_ending: doc.line_ending,
            disk_stamp: stamp,
            ..Self::new()
        })
    }

    /// 巨大ファイルモードで開く（大きさに関わらず。テストでも使う）。
    pub fn open_huge(path: &Path) -> io::Result<Self> {
        Ok(Self::from_huge_doc(HugeDoc::open(path)?, path))
    }

    /// 巨大ファイルを開き、一時保存した未保存の編集内容を当て直す（状態の復元）。
    pub fn open_huge_with_edits(path: &Path, edits: &Path) -> io::Result<Self> {
        let mut buf = Self::from_huge_doc(HugeDoc::open_with_edits(path, edits)?, path);
        buf.dirty = true;
        Ok(buf)
    }

    /// 巨大ファイルの未保存の編集内容を一時保存する（保存して終了で保存できなかったとき）。
    pub fn write_huge_edits(&self, out: &Path) -> io::Result<()> {
        self.huge
            .as_ref()
            .ok_or_else(|| io::Error::other("巨大ファイルではありません"))?
            .write_edits(out)
    }

    /// `write_huge_edits` が書く内容。
    pub fn huge_edits_bytes(&self) -> io::Result<Vec<u8>> {
        self.huge
            .as_ref()
            .ok_or_else(|| io::Error::other("巨大ファイルではありません"))?
            .edits_bytes()
    }

    fn from_huge_doc(doc: HugeDoc, path: &Path) -> Self {
        let mut buf = Self::new();
        buf.encoding = doc.encoding;
        buf.encoding_undecided = doc.is_encoding_undecided();
        buf.line_ending = doc.line_ending;
        buf.huge = Some(doc);
        buf.file_path = Some(path.to_path_buf());
        buf.disk_stamp = file_stamp(path);
        buf.revision = 1;
        buf
    }

    /// 巨大ファイルモードか。
    pub fn is_huge(&self) -> bool {
        self.huge.is_some()
    }

    /// 大きさではなく、文字コードの混在のために巨大ファイルモードで開いたか。
    pub fn is_huge_for_encoding(&self) -> bool {
        self.huge.is_some()
            && self
                .disk_stamp
                .is_some_and(|(_, len)| len < HUGE_FILE_THRESHOLD)
    }

    pub fn huge(&self) -> Option<&HugeDoc> {
        self.huge.as_ref()
    }

    pub fn huge_mut(&mut self) -> Option<&mut HugeDoc> {
        self.huge.as_mut()
    }

    /// 行を改行でつないだ本文（改行をまたぐ検索・置換・ハイライト用）。同じ版の間は作り直さない。
    /// 通常ファイルモードだけで使う。
    pub fn joined_text(&self) -> Arc<JoinedText> {
        let mut cache = self.joined.borrow_mut();
        if let Some((_, joined)) = cache.as_ref().filter(|(revision, joined)| {
            *revision == self.revision && joined.line_count() == self.lines.len()
        }) {
            return Arc::clone(joined);
        }
        let joined = Arc::new(JoinedText::new(&self.lines));
        *cache = Some((self.revision, Arc::clone(&joined)));
        joined
    }

    /// 巨大ファイルの索引を取り込む（毎フレーム呼ぶ）。行が増えたら true。
    pub fn poll(&mut self) -> bool {
        let grew = self.huge.as_mut().is_some_and(HugeDoc::poll_index);
        self.sync_undecided_encoding();
        if grew {
            self.revision = self.revision.wrapping_add(1);
        }
        grew
    }

    /// 索引を作りながら判定した文字コードを、保存する文字コードにも使う。
    fn sync_undecided_encoding(&mut self) {
        let Some(h) = &self.huge else {
            return;
        };
        if self.encoding_undecided && !h.is_encoding_undecided() {
            self.encoding = h.encoding;
        }
        self.encoding_undecided = h.is_encoding_undecided();
    }

    /// 編集できなかった理由を取り出す（巨大ファイル）。
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    /// 行の数（巨大ファイルの索引の作成中は、位置が確定した行まで）。
    pub fn line_count(&self) -> usize {
        match &self.huge {
            Some(h) => h.line_count(),
            None => self.lines.len(),
        }
    }

    /// 行の文字列。範囲外は空。巨大ファイルの長い行は丸ごと読むので、表示には `line_segment` を使う。
    pub fn line(&self, i: usize) -> Cow<'_, str> {
        match &self.huge {
            Some(h) => h.line_text(i),
            None => self
                .lines
                .get(i)
                .map_or(Cow::Borrowed(""), |l| Cow::Borrowed(l.as_str())),
        }
    }

    /// 行の start_col 文字目から最大 max_cols 文字（表示用）。
    pub fn line_segment(&self, i: usize, start_col: usize, max_cols: usize) -> Cow<'_, str> {
        match &self.huge {
            Some(h) => Cow::Owned(h.line_segment(i, start_col, max_cols)),
            None => {
                let line = self.lines.get(i).map_or("", String::as_str);
                let a = char_to_byte_idx(line, start_col);
                let rest = &line[a..];
                let b = char_to_byte_idx(rest, max_cols);
                Cow::Borrowed(&rest[..b])
            }
        }
    }

    /// 通常ファイルモードの行（巨大ファイルモードでは空）。Markdown・すべて置換など、
    /// 巨大ファイルでは使わない機能とテスト用。
    pub fn text_lines(&self) -> &[String] {
        if self.huge.is_some() {
            &[]
        } else {
            &self.lines
        }
    }

    /// 読み込み・保存の後に外部でファイルが変更されていれば、現在の状態を返す。
    /// 未作成のファイル・読めないファイル（削除された場合を含む）は None。
    pub fn changed_on_disk(&self) -> Option<FileStamp> {
        let known = self.disk_stamp?;
        let now = file_stamp(self.file_path.as_deref()?)?;
        (now != known).then_some(now)
    }

    /// ディスク上の本文と改行がバッファと同じか。読めなければ false。
    pub fn same_as_disk(&self) -> bool {
        let Some(path) = self.file_path.as_deref() else {
            return false;
        };
        self.same_document_on_disk(path)
    }

    pub fn same_document_on_disk(&self, path: &Path) -> bool {
        // 巨大ファイルは読み比べない（変わったものとして扱う）
        self.huge.is_none()
            && load_document(path).is_ok_and(|loaded| {
                let Loaded::Normal(doc, _) = loaded else {
                    return false;
                };
                doc.lines == self.lines
                    && output_line_breaks(&self.lines, &self.breaks, self.line_ending)
                        .eq(output_line_breaks(&doc.lines, &doc.breaks, doc.line_ending))
            })
    }

    /// ファイルを読み直す（外部での変更の取り込み）。読む前の内容は Ctrl+Z で戻せる。
    pub fn reload_from_disk(&mut self) -> io::Result<()> {
        let path = self
            .file_path
            .clone()
            .ok_or_else(|| io::Error::other("ファイル名がありません"))?;
        let mut disk = Self::from_file(&path)?;
        if self.huge.is_some() || disk.huge.is_some() {
            // 巨大ファイルモードが関わるときは開き直す（編集内容と Undo の履歴は捨てる）
            let (line, col) = self.cursor_pos();
            disk.revision = self.revision + 1;
            *self = disk;
            self.set_cursor(line, col);
            return Ok(());
        }
        self.mark_history_dirty();
        self.replace_document_lines(
            std::mem::take(&mut disk.lines),
            std::mem::take(&mut disk.breaks),
            true,
        );
        self.record_encoding_change(self.encoding);
        self.line_ending = disk.line_ending;
        self.encoding = disk.encoding;
        self.disk_stamp = disk.disk_stamp;
        self.dirty = false;
        self.after_replace_all();
        Ok(())
    }

    /// 内容を `lines` に置き換えて未保存にする（Ctrl+Z で戻せる）。
    pub fn replace_all(&mut self, lines: Vec<String>) {
        if self.huge.is_some() {
            self.error = Some("巨大ファイルでは内容を丸ごと置き換えられません".into());
            return;
        }
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        let breaks = vec![LineBreak::Default; lines.len()];
        self.replace_document_lines(lines, breaks, self.dirty);
        self.dirty = true;
        self.after_replace_all();
    }

    /// 復元した編集内容を取り込む。改行も復元元どおりに引き継ぐ。
    pub fn replace_from_buffer(&mut self, source: &Self) -> io::Result<()> {
        if self.huge.is_some() || source.huge.is_some() {
            return Err(io::Error::other(
                "巨大ファイルでは内容を丸ごと置き換えられません",
            ));
        }
        self.replace_document_lines(source.lines.clone(), source.breaks.clone(), self.dirty);
        self.line_ending = source.line_ending;
        self.dirty = true;
        self.after_replace_all();
        Ok(())
    }

    /// 行ごとに検索して置換した結果を、1回のUndoで戻せるよう取り込む。
    /// 最初と最後の変わった行の間だけを作り直す（その外の行は複製しない）。
    pub(crate) fn replace_search_lines(&mut self, changed: Vec<(usize, String)>) {
        let (Some(&(first, _)), Some(&(last, _))) = (changed.first(), changed.last()) else {
            return;
        };
        let mut lines = Vec::with_capacity(last + 1 - first + changed.len());
        let mut breaks = Vec::with_capacity(lines.capacity());
        let mut next = first;
        for (i, replaced) in changed {
            lines.extend_from_slice(&self.lines[next..i]);
            breaks.extend_from_slice(&self.breaks[next..i]);
            if replaced.contains('\n') {
                lines.extend(replaced.split('\n').map(str::to_owned));
                breaks.resize(lines.len() - 1, LineBreak::Default);
            } else {
                lines.push(replaced);
            }
            // 元の行の直後の改行は、置換結果の最後の行へ引き継ぐ。
            breaks.push(self.breaks[i]);
            next = i + 1;
        }
        self.replace_line_range(first..last + 1, lines, breaks, self.dirty);
        self.dirty = true;
        self.after_replace_all();
    }

    pub(crate) fn search_line_breaks(&self) -> &[LineBreak] {
        &self.breaks
    }

    pub(crate) fn apply_search_replacement(&mut self, lines: Vec<String>, breaks: Vec<LineBreak>) {
        self.replace_document_lines(lines, breaks, self.dirty);
        self.dirty = true;
        self.after_replace_all();
    }

    /// 版を進め、変わった行 start..end（変更後の行番号）を記録する。
    fn bump_line_revision(&mut self, start: usize, end: usize) {
        let before = self.revision;
        self.revision = self.revision.wrapping_add(1);
        self.joined.get_mut().take();
        self.record_line_change(before, start, end);
    }

    fn record_line_change(&mut self, before: u64, start: usize, end: usize) {
        const LIMIT: usize = 16;
        if self.line_changes.len() == LIMIT {
            self.line_changes.pop_front();
        }
        let unchanged_tail = self.lines.len().saturating_sub(end.max(start));
        self.line_changes
            .push_back((before..self.revision, start, unchanged_tail));
    }

    /// 指定の版以降で変更された最初の行。履歴の範囲外なら先頭から見直す。
    pub(crate) fn first_changed_line(&self, since: u64) -> Option<usize> {
        self.changed_lines_since(since).map(|(first, _)| first)
    }

    /// 指定の版以降の変更範囲（先頭の変更行, 末尾から数えて変わっていない行数）。
    /// 同じ版なら None。履歴の範囲外なら全体 `(0, 0)` を返す（表示のキャッシュの作り直し用）。
    pub fn changed_lines_since(&self, since: u64) -> Option<(usize, usize)> {
        if since == self.revision {
            return None;
        }
        let mut current = self.revision;
        let mut first = usize::MAX;
        let mut tail = usize::MAX;
        for (revisions, start, unchanged_tail) in self.line_changes.iter().rev() {
            if revisions.end != current {
                break;
            }
            first = first.min(*start);
            tail = tail.min(*unchanged_tail);
            current = revisions.start;
            if current == since {
                return Some((first, tail));
            }
        }
        Some((0, 0))
    }

    /// 内容を丸ごと入れ替えた後の共通処理（選択解除、カーソルを範囲内へ）。
    fn after_replace_all(&mut self) {
        self.anchor = None;
        let (line, col) = (self.cursor_line, self.cursor_col);
        self.set_cursor(line, col);
    }

    pub fn save_to_path(&mut self, path: &Path) -> io::Result<()> {
        self.sync_undecided_encoding();
        self.save_to_path_as(path, self.encoding)
    }

    /// 文字コードを `encoding` にして保存する。保存できたら、以後の保存もその文字コードにする。
    pub fn save_to_path_as(&mut self, path: &Path, encoding: TextEncoding) -> io::Result<()> {
        if let Some(h) = self.huge.as_mut() {
            // 巨大ファイル: 一時ファイルへ順に書き出して置き換える（この関数はその場で待つ。
            // 画面からは裏のスレッドで保存し、終わったら `finish_huge_save` を呼ぶ）
            let rev = h.current_rev();
            let snap = h.doc_snapshot();
            let (progress, cancel) = (
                std::sync::atomic::AtomicU64::new(0),
                std::sync::atomic::AtomicBool::new(false),
            );
            let saved = {
                // 確認を出せないので、同じ文字コードなら元のバイトのまま書く
                let on_mixed = if snap.encoding.same_body(encoding) {
                    OnMixed::Keep
                } else {
                    OnMixed::Refuse
                };
                snap.save(path, encoding, on_mixed, &progress, &cancel)?
            };
            self.finish_huge_save(path, encoding, rev, saved);
            return Ok(());
        }
        let content = encode_document(&self.lines, &self.breaks, self.line_ending, encoding)?;
        crate::save::overwrite(path, &content)?;
        self.encoding = encoding;
        self.disk_stamp = file_stamp(path);
        self.file_path = Some(path.to_path_buf());
        self.dirty = false;
        self.mark_history_saved();
        Ok(())
    }

    /// 巨大ファイルのすべて置換の結果（作業ファイル）を中身にする。Undo 1 回で戻る。
    pub fn adopt_huge_work_file(&mut self, path: &Path) -> io::Result<()> {
        let Some(h) = self.huge.as_mut() else {
            return Ok(());
        };
        h.adopt_work_file(path)?;
        self.dirty = h.is_modified();
        self.anchor = None;
        self.typing_at = None;
        self.revision = self.revision.wrapping_add(1);
        let (line, col) = self.cursor_pos();
        self.set_cursor(line, col);
        Ok(())
    }

    /// 巨大ファイルの保存が終わったときの処理（`rev` は保存を始めたときの `HugeDoc::current_rev`）。
    pub fn finish_huge_save(
        &mut self,
        path: &Path,
        encoding: TextEncoding,
        rev: u64,
        saved: SavedFile,
    ) {
        self.disk_stamp = saved.stamp;
        if let Some(h) = self.huge.as_mut() {
            h.saved_as(path, encoding, rev, saved);
            self.dirty = h.is_modified();
            self.encoding = h.encoding;
        }
        self.file_path = Some(path.to_path_buf());
    }

    /// 開いているファイルの名前・場所が変わった（中身は同じ）。
    pub fn relocate(&mut self, path: &Path) {
        if let Some(h) = self.huge.as_mut() {
            h.set_disk_path(path);
        }
        self.file_path = Some(path.to_path_buf());
    }

    pub fn display_name(&self) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "[無題]".to_string())
    }

    /// Returns true if the buffer's file path has a Markdown extension (`.md` or `.markdown`).
    pub fn is_markdown(&self) -> bool {
        self.file_path
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
            })
    }

    pub fn current_line_str(&self) -> Cow<'_, str> {
        self.line(self.cursor_line)
    }

    pub fn line_char_len(&self, line_idx: usize) -> usize {
        match &self.huge {
            Some(h) => h.line_char_len(line_idx),
            None => self.lines.get(line_idx).map_or(0, |l| l.chars().count()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 曖昧幅の文字は、全角に設定したものだけが幅 2 になる（他のテストと重ならない ¶ で確かめる）
    #[test]
    fn wide_ambiguous_chars_take_two_columns() {
        for c in ['¶', '□', 'α', '※', '①'] {
            assert!(
                is_ambiguous_width(c),
                "{c} {:?} {:?}",
                c.width(),
                c.width_cjk()
            );
        }
        assert!(!is_ambiguous_width('a') && !is_ambiguous_width('あ') && !is_ambiguous_width('ｶ'));
        assert!(ambiguous_width_chars().all(|c| c as u32 >= 0xA1 && is_ambiguous_width(c)));
        assert!(ambiguous_width_chars().any(|c| c == '※'));

        assert_eq!(char_display_width('¶'), 1);
        set_wide_ambiguous(['¶', 'あ', 'a']);
        assert_eq!(char_display_width('¶'), 2);
        // 曖昧幅でない文字は設定しても変わらない
        assert_eq!((char_display_width('あ'), char_display_width('a')), (2, 1));
        assert!(!is_wide_ambiguous('a'));
        set_wide_ambiguous([]);
        assert_eq!(char_display_width('¶'), 1);
    }

    #[test]
    fn mixed_breaks_round_trip_through_replace_all_and_history() {
        use crate::search::{SearchOptions, SearchPattern};

        let dir = std::env::temp_dir().join(format!("vz-mixed-breaks-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixed.txt");
        let original = b"a\r\nb\nc\r\nd\re";
        fs::write(&path, original).unwrap();
        let mut buf = TextBuffer::from_file(&path).unwrap();
        buf.save_to_path(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let pattern = SearchPattern::new("b", &SearchOptions::default()).unwrap();
        assert_eq!(pattern.replace_all(&mut buf, None, "b\nnew"), 1);
        let replaced = b"a\r\nb\r\nnew\nc\r\nd\re";
        buf.save_to_path(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), replaced);
        assert!(buf.undo());
        assert!(!buf.same_as_disk());
        let mut text = Vec::new();
        buf.write_text(&mut text).unwrap();
        assert_eq!(text, original);
        assert!(buf.redo());
        assert!(buf.same_as_disk());
        assert!(!buf.dirty);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blank_line_between_cr_and_lf_survives_serialization() {
        let mut buf = TextBuffer::from_text("a\rx\nb");
        buf.set_cursor(1, 1);
        buf.backspace();
        let mut text = Vec::new();
        buf.write_text(&mut text).unwrap();
        assert_eq!(text, b"a\r\r\nb");
        assert_eq!(
            TextBuffer::from_text("a\r\r\nb").text_lines(),
            ["a", "", "b"]
        );
        assert!(buf.undo());
        text.clear();
        buf.write_text(&mut text).unwrap();
        assert_eq!(text, b"a\rx\nb");
    }

    #[test]
    fn test_undo_history_cap_and_redo() {
        let mut buf = TextBuffer::new();
        for _ in 0..(MAX_UNDO_HISTORY + 5) {
            buf.insert_text("x");
        }
        let mut undone = 0;
        while buf.undo() {
            undone += 1;
        }
        assert_eq!(undone, MAX_UNDO_HISTORY);
        assert_eq!(buf.lines[0].len(), 5);
        assert!(buf.redo());
        assert_eq!(buf.lines[0].len(), 6);
        // 改行コードをそろえる（CR が無ければコピーしない）
        assert_eq!(normalize_newlines("a\r\nb\rc"), "a\nb\nc");
        assert!(matches!(normalize_newlines("a\nb"), Cow::Borrowed(_)));
    }

    #[test]
    fn test_shift_jis_open_edit_save() {
        let dir = std::env::temp_dir().join(format!("vz_sjis_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sjis.txt");
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("一般書籍 ホビー\r\n二行目");
        fs::write(&path, &sjis).unwrap();

        let mut buf = TextBuffer::from_file(&path).unwrap();
        assert_eq!(buf.encoding, TextEncoding::ShiftJis);
        assert_eq!(buf.lines, vec!["一般書籍 ホビー", "二行目"]);
        assert!(buf.same_as_disk());
        buf.set_cursor(1, 3);
        buf.insert_text("です");
        buf.save_to_path(&path).unwrap();
        let (expected, _, _) = encoding_rs::SHIFT_JIS.encode("一般書籍 ホビー\r\n二行目です");
        assert_eq!(fs::read(&path).unwrap(), expected.as_ref());

        // Shift_JIS で表せない文字は保存せず、位置を知らせる
        buf.insert_text("😀");
        let err = buf.save_to_path(&path).unwrap_err().to_string();
        assert!(err.contains("2行6桁"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), expected.as_ref());
        // UTF-8 に変えて保存すると、以後も UTF-8
        buf.save_to_path_as(&path, TextEncoding::Utf8Bom).unwrap();
        assert_eq!(buf.encoding, TextEncoding::Utf8Bom);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"\xEF\xBB\xBF"));
        assert_eq!(
            TextBuffer::from_file(&path).unwrap().encoding,
            TextEncoding::Utf8Bom
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mixed_encoding_file_opens_and_keeps_untouched_bytes() {
        let dir = std::env::temp_dir().join(format!("vz_mixed_small_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixed.txt");
        let sjis = encoding_rs::SHIFT_JIS
            .encode("日本語ホビー\n")
            .0
            .into_owned();
        // どちらでも通して読めないもの、BOM 付き、全体を Shift_JIS として読めてしまうもの
        let broken = [&b"\x82\n"[..], "日本語の行\n".as_bytes(), &sjis].concat();
        let bom = [&b"\xEF\xBB\xBF"[..], "日本語の行\n".as_bytes(), &sjis].concat();
        let garbled = ["ああ\n".as_bytes(), &sjis].concat();
        for (bytes, sjis_line) in [(broken, 2), (bom, 1), (garbled, 1)] {
            fs::write(&path, &bytes).unwrap();
            let mut buf = TextBuffer::from_file(&path).unwrap();
            assert!(buf.is_huge_for_encoding());
            assert_eq!(read_lines(&path).unwrap().0[sjis_line], "日本語ホビー");
            buf.huge_mut().unwrap().wait_index();
            // 混在をそろえずに保存すると、触っていない行は元のバイトのまま
            let last = buf.line_count() - 1;
            buf.set_cursor(last, 0);
            buf.insert_text("x");
            buf.save_to_path(&path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), [&bytes[..], b"x"].concat());
        }
        // 開いている間も、ほかのプログラムが切り詰められる。直れば再読み込みで通常の表示に戻る
        let mut buf = TextBuffer::from_file(&path).unwrap();
        fs::write(&path, "直した\n").unwrap();
        buf.reload_from_disk().unwrap();
        assert!(!buf.is_huge() && !buf.dirty);
        assert_eq!(buf.text_lines(), ["直した", ""]);
        fs::write(&path, &sjis[..3]).unwrap();
        buf.reload_from_disk().unwrap();
        assert!(buf.is_huge_for_encoding());
        drop(buf);
        // 混在のない Shift_JIS は、これまでどおり通常の表示で開く
        fs::write(&path, &sjis).unwrap();
        assert!(!TextBuffer::from_file(&path).unwrap().is_huge());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_huge_mode_uses_same_editing_api() {
        let dir = std::env::temp_dir().join(format!("vz_huge_buf_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.txt");
        fs::write(&path, "abc\r\n  def\r\nghi").unwrap();
        let mut buf = TextBuffer::open_huge(&path).unwrap();
        buf.huge_mut().unwrap().wait_index();
        assert!(buf.is_huge());
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.line(1), "  def");
        assert_eq!(buf.line_ending, "\r\n");

        // 続けて入力すると Undo は 1 回で戻る
        buf.set_cursor(0, 3);
        for c in ["x", "y", "z"] {
            buf.insert_text(c);
        }
        assert_eq!(buf.line(0), "abcxyz");
        assert!(buf.dirty);
        buf.set_cursor(1, 5);
        buf.insert_newline_with_indent();
        assert_eq!((buf.line(1), buf.line(2)), ("  def".into(), "  ".into()));
        assert_eq!(buf.cursor_pos(), (2, 2));
        buf.backspace();
        buf.backspace();
        buf.backspace();
        assert_eq!(buf.line(1), "  def");
        assert_eq!(buf.line_count(), 3);
        buf.set_cursor(1, 0);
        buf.select_range((1, 0), (2, 1));
        assert_eq!(buf.selected_text().as_deref(), Some("  def\ng"));
        buf.delete_selection();
        assert_eq!(buf.line(1), "hi");
        buf.duplicate_line();
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.line(2), "hi");
        while buf.undo() {}
        assert_eq!(buf.line(0), "abc");
        assert_eq!(buf.line(2), "ghi");
        assert!(!buf.dirty);
        assert!(buf.redo());
        assert!(buf.dirty);

        buf.save_to_path(&path).unwrap();
        assert!(!buf.dirty);
        assert_eq!(fs::read_to_string(&path).unwrap(), "abcxyz\r\n  def\r\nghi");
        // 選択行の並べ替え・空白削除・インデントも同じ API で動く
        buf.select_range((0, 1), (2, 1));
        assert!(buf.sort_selected_lines(true));
        assert_eq!((buf.line(0), buf.line(1)), ("ghi".into(), "abcxyz".into()));
        assert_eq!(buf.line(2), "  def");
        assert_eq!(buf.selection_range(), Some(((0, 0), (2, 5))));
        assert!(buf.trim_line_whitespace(true));
        assert_eq!(buf.line(2), "def");
        assert!(buf.space_indent_selection(false));
        assert_eq!(buf.line(0), " ghi");
        buf.clear_selection();
        buf.set_cursor(0, 0);
        assert!(buf.trim_line_whitespace(true));
        assert_eq!(buf.line(0), "ghi");
        assert!(buf.undo() && buf.undo() && buf.undo() && buf.undo());
        // 行の移動・重複行の削除・TAB の変換
        buf.set_cursor(0, 2);
        assert!(buf.move_selected_lines(true));
        assert_eq!(
            (buf.line(0), buf.line(1)),
            ("  def".into(), "abcxyz".into())
        );
        assert_eq!(buf.cursor_pos(), (1, 2));
        assert!(buf.move_selected_lines(true));
        assert_eq!(buf.line(2), "abcxyz");
        assert!(!buf.move_selected_lines(true));
        buf.duplicate_line();
        buf.select_range((1, 0), (3, 3));
        assert_eq!(buf.remove_duplicate_lines(), Some(1));
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.selection_range(), Some(((1, 0), (2, 6))));
        buf.set_cursor(0, 0);
        buf.clear_selection();
        buf.insert_text("\t");
        buf.tabs_to_spaces();
        assert_eq!(buf.line(0), "      def");
        assert_eq!(buf.cursor_pos(), (0, 4));
        for _ in 0..6 {
            assert!(buf.undo());
        }
        assert_eq!(buf.line(0), "abcxyz");
        assert_eq!(buf.line(1), "  def");
        // Shift_JIS ではない文字コードなので、絵文字も入る
        buf.insert_text("😀");
        assert_eq!(buf.take_error(), None);
        drop(buf);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_overwrite_text() {
        let mut buf = TextBuffer::new();
        buf.insert_text("あいう\nxyz");
        buf.set_cursor(0, 1);
        buf.overwrite_text("AB");
        assert_eq!(buf.lines, vec!["あAB", "xyz"]);
        // 行末を越えた分は追加し、改行は消さない
        buf.overwrite_text("CD");
        assert_eq!(buf.lines, vec!["あABCD", "xyz"]);
        // アンドゥは1回で戻る
        assert!(buf.undo());
        assert_eq!(buf.lines, vec!["あAB", "xyz"]);
        // 選択中は選択範囲だけを置き換える
        buf.select_range((1, 0), (1, 1));
        buf.overwrite_text("Q");
        assert_eq!(buf.lines, vec!["あAB", "Qyz"]);
    }

    #[test]
    fn test_diamond_movement_and_editing() {
        let mut buf = TextBuffer::new();
        buf.insert_text("こんにちは世界\nabc def");
        assert_eq!(buf.lines, vec!["こんにちは世界", "abc def"]);
        assert_eq!((buf.cursor_line, buf.cursor_col), (1, 7));

        buf.move_line_start();
        assert_eq!(buf.cursor_col, 0);

        buf.move_word_right();
        assert_eq!(buf.cursor_col, 4); // lands on 'd'

        buf.move_word_left();
        assert_eq!(buf.cursor_col, 0);

        buf.move_up();
        assert_eq!(buf.cursor_line, 0);
        assert_eq!(buf.cursor_col, 0);

        buf.move_line_end();
        assert_eq!(buf.cursor_col, 7);

        buf.backspace();
        assert_eq!(buf.lines[0], "こんにちは世");

        buf.move_line_start();
        buf.delete_char_at_cursor();
        assert_eq!(buf.lines[0], "んにちは世");

        buf.delete_current_line();
        assert_eq!(buf.lines, vec!["abc def"]);
        assert_eq!(buf.cursor_line, 0);
    }

    #[test]
    fn test_japanese_word_movement() {
        let mut buf = TextBuffer::new();
        buf.insert_text("日本語テストです hello");
        buf.move_line_start();
        buf.move_word_right();
        assert_eq!(buf.cursor_col, 3); // after 日本語
        buf.move_word_right();
        assert_eq!(buf.cursor_col, 6); // after テスト
        buf.move_word_right();
        assert_eq!(buf.cursor_col, 9); // after です + space -> hello
        buf.move_word_left();
        assert_eq!(buf.cursor_col, 6); // back to です
    }

    #[test]
    fn test_is_markdown_and_revision() {
        let mut buf = TextBuffer::new();
        assert!(!buf.is_markdown());
        assert_eq!(buf.revision, 0);

        buf.file_path = Some(PathBuf::from("README.md"));
        assert!(buf.is_markdown());

        buf.file_path = Some(PathBuf::from("/tmp/notes.MARKDOWN"));
        assert!(buf.is_markdown());

        buf.file_path = Some(PathBuf::from("main.rs"));
        assert!(!buf.is_markdown());

        buf.insert_text("# Title");
        let rev1 = buf.revision;
        assert!(rev1 > 0);
        buf.insert_newline();
        assert!(buf.revision > rev1);
    }

    #[test]
    fn test_insert_newline_with_indent() {
        let mut buf = TextBuffer::new();
        buf.insert_text("\t\tこれはテスト");
        buf.insert_newline_with_indent();
        assert_eq!(buf.lines, vec!["\t\tこれはテスト", "\t\t"]);
        assert_eq!(buf.cursor_pos(), (1, 2));

        // アンドゥ1回で改行とインデントがまとめて戻る
        assert!(buf.undo());
        assert_eq!(buf.lines, vec!["\t\tこれはテスト"]);
        assert_eq!(buf.cursor_pos(), (0, 8));

        // スペース混じりはそのまま写す。行の途中なら後ろの文字は新しい行のインデントの後へ
        let mut buf = TextBuffer::new();
        buf.insert_text(" \t abc");
        buf.set_cursor(0, 4);
        buf.insert_newline_with_indent();
        assert_eq!(buf.lines, vec![" \t a", " \t bc"]);
        assert_eq!(buf.cursor_pos(), (1, 3));

        // 行頭の空白の途中ではカーソルより前の分だけ（行頭なら何も入れない）
        let mut buf = TextBuffer::new();
        buf.insert_text("\t\tx");
        buf.set_cursor(0, 1);
        buf.insert_newline_with_indent();
        assert_eq!(buf.lines, vec!["\t", "\t\tx"]);
        buf.set_cursor(1, 0);
        buf.insert_newline_with_indent();
        assert_eq!(buf.lines, vec!["\t", "", "\t\tx"]);

        // 範囲選択中は選択を消してから、残った行の行頭の空白を写す
        let mut buf = TextBuffer::new();
        buf.insert_text("\tabc\ndef");
        buf.select_range((0, 2), (1, 1));
        buf.insert_newline_with_indent();
        assert_eq!(buf.lines, vec!["\ta", "\tef"]);
        assert!(buf.undo());
        assert_eq!(buf.lines, vec!["\tabc", "def"]);
    }

    #[test]
    fn test_undo_redo() {
        let mut buf = TextBuffer::new();
        assert!(!buf.can_undo());
        assert!(!buf.can_redo());

        buf.insert_text("hello");
        assert!(buf.dirty);
        assert!(buf.can_undo());
        buf.insert_text(" world");
        assert_eq!(buf.lines, vec!["hello world"]);

        assert!(buf.undo());
        assert_eq!(buf.lines, vec!["hello"]);
        assert!(buf.dirty);
        assert!(buf.can_redo());

        assert!(buf.undo());
        assert_eq!(buf.lines, vec![""]);
        assert!(!buf.dirty);
        assert!(!buf.can_undo());

        assert!(buf.redo());
        assert_eq!(buf.lines, vec!["hello"]);
        assert!(buf.dirty);

        // New edit clears redo history
        buf.insert_text("!");
        assert!(!buf.can_redo());
        assert_eq!(buf.lines, vec!["hello!"]);
    }

    #[test]
    fn changed_lines_since_reports_changed_range() {
        let mut buf = TextBuffer::from_text("a\nb\nc\nd\ne\nf");
        let rev0 = buf.revision;
        assert_eq!(buf.changed_lines_since(rev0), None);
        buf.set_cursor(2, 1);
        buf.insert_text("x");
        assert_eq!(buf.changed_lines_since(rev0), Some((2, 3)));
        let rev1 = buf.revision;
        buf.set_cursor(4, 0);
        buf.insert_text("1\n2");
        assert_eq!(buf.changed_lines_since(rev1), Some((4, 1)));
        // 2 回分をまとめると、両方を含む範囲
        assert_eq!(buf.changed_lines_since(rev0), Some((2, 1)));
        assert!(buf.undo());
        assert_eq!(buf.changed_lines_since(rev1), Some((4, 1)));
        // 履歴に無い版からは全体
        assert_eq!(buf.changed_lines_since(rev0.wrapping_sub(1)), Some((0, 0)));
    }

    /// 変わった行の間だけを作り直しても、全文を作り直したときと同じ文書・改行になり、
    /// Undo・Redo も 1 回で戻る
    #[test]
    fn replace_search_lines_matches_full_rebuild() {
        let text = "a\r\nb\nc\r\nd\ne\r\nf\ng";
        let cases: Vec<Vec<(usize, &str)>> = vec![
            vec![(0, "A")],
            vec![(6, "G")],
            vec![(2, "C")],
            vec![(1, "B"), (5, "F")],
            vec![(3, "x\ny")],
            vec![(3, "d\nd2")],
            vec![(2, "c0\nc"), (4, "\n")],
            vec![(0, "a\nb"), (6, "f\ng")],
            vec![(1, "")],
        ];
        for case in cases {
            let original = TextBuffer::from_text(text);
            let changed: Vec<(usize, String)> =
                case.iter().map(|&(i, s)| (i, s.to_string())).collect();

            // 従来どおり全文を作り直したもの
            let mut expected = TextBuffer::from_text(text);
            let mut lines = Vec::new();
            let mut breaks = Vec::new();
            let mut next = 0;
            for (i, replaced) in changed.clone() {
                lines.extend_from_slice(&expected.lines[next..i]);
                breaks.extend_from_slice(&expected.breaks[next..i]);
                if replaced.contains('\n') {
                    lines.extend(replaced.split('\n').map(str::to_owned));
                    breaks.resize(lines.len() - 1, LineBreak::Default);
                } else {
                    lines.push(replaced);
                }
                breaks.push(expected.breaks[i]);
                next = i + 1;
            }
            lines.extend_from_slice(&expected.lines[next..]);
            breaks.extend_from_slice(&expected.breaks[next..]);
            expected.apply_search_replacement(lines, breaks);

            let mut buf = TextBuffer::from_text(text);
            buf.replace_search_lines(changed);
            assert_eq!(buf.lines, expected.lines, "{case:?}");
            assert!(buf.breaks == expected.breaks, "{case:?}");
            assert!(buf.dirty);
            assert!(buf.undo());
            assert_eq!(buf.lines, original.lines, "{case:?}");
            assert!(buf.breaks == original.breaks, "{case:?}");
            assert!(!buf.dirty);
            assert!(buf.redo());
            assert_eq!(buf.lines, expected.lines, "{case:?}");
            assert!(buf.breaks == expected.breaks, "{case:?}");
        }
    }

    #[test]
    fn multiline_insert_matches_line_by_line_insert() {
        let source = "一行目\r\nab猫cd\nef\r\n";
        for text in ["x\ny", "\n", "\n\n", "犬\r\n\nz\n", "先頭\n中\r末尾"] {
            for pos in [(0, 0), (1, 3), (1, 5), (3, 0)] {
                let mut expected = TextBuffer::from_text(source);
                expected.set_cursor(pos.0, pos.1);
                for (i, part) in normalize_newlines(text).split('\n').enumerate() {
                    if i > 0 {
                        expected.insert_newline();
                    }
                    expected.insert_text(part);
                }

                let mut buf = TextBuffer::from_text(source);
                let original = buf.lines.clone();
                buf.set_cursor(pos.0, pos.1);
                buf.insert_text(text);
                assert_eq!(buf.lines, expected.lines, "{text:?} {pos:?}");
                assert!(buf.breaks == expected.breaks, "{text:?} {pos:?}");
                assert_eq!(buf.cursor_pos(), expected.cursor_pos(), "{text:?} {pos:?}");
                assert!(buf.undo());
                assert_eq!(buf.lines, original, "{text:?} {pos:?}");
                assert!(buf.redo());
                assert_eq!(buf.lines, expected.lines, "{text:?} {pos:?}");
                assert!(buf.breaks == expected.breaks, "{text:?} {pos:?}");
            }
        }
    }

    #[test]
    fn line_selection_in_matches_line_selection() {
        let mut buf = TextBuffer::new();
        buf.insert_text("abc def\n日本語\n\nxyz\nlast");
        // 起点が行末より後ろ（丸められる）・逆向き・同じ行・複数行
        for (anchor, cursor) in [
            ((0, 2), (3, 1)),
            ((3, 1), (0, 2)),
            ((1, 1), (1, 3)),
            ((1, 99), (4, 2)),
            ((2, 0), (2, 0)),
        ] {
            buf.anchor = Some(anchor);
            buf.cursor_line = cursor.0;
            buf.cursor_col = cursor.1;
            let range = buf.selection_range();
            for line in 0..buf.line_count() {
                let len = buf.line_char_len(line);
                assert_eq!(
                    TextBuffer::line_selection_in(range, line, || len),
                    buf.line_selection(line),
                    "{anchor:?} {cursor:?} line {line}"
                );
            }
        }
    }

    #[test]
    fn test_selection_replace_and_delete() {
        let mut buf = TextBuffer::new();
        buf.insert_text("abc def\n日本語\nxyz");
        // 2行目の「本語」から3行目の「x」まで選択
        buf.select_range((1, 1), (2, 1));
        assert_eq!(buf.selected_text().as_deref(), Some("本語\nx"));
        assert_eq!(buf.line_selection(1), Some((1, 3, true)));
        assert_eq!(buf.line_selection(2), Some((0, 1, false)));
        assert_eq!(buf.line_selection(0), None);

        // 入力で置き換え、アンドゥ1回で元に戻る
        buf.insert_text("ん");
        assert_eq!(buf.lines, vec!["abc def", "日んyz"]);
        assert!(!buf.has_selection());
        buf.undo();
        assert_eq!(buf.lines, vec!["abc def", "日本語", "xyz"]);

        // 逆向き（カーソルが起点より前）でも同じ範囲
        buf.select_range((2, 1), (1, 1));
        assert_eq!(buf.selection_range(), Some(((1, 1), (2, 1))));
        buf.backspace();
        assert_eq!(buf.lines, vec!["abc def", "日yz"]);
        assert_eq!(buf.cursor_pos(), (1, 1));
    }

    #[test]
    fn test_select_word_line_all_and_duplicate() {
        let mut buf = TextBuffer::new();
        buf.insert_text("hello 日本語テスト\nsecond");
        buf.set_cursor(0, 7);
        buf.select_word_at_cursor();
        assert_eq!(buf.selected_text().as_deref(), Some("日本語"));
        buf.select_line(0);
        assert_eq!(buf.selected_text().as_deref(), Some("hello 日本語テスト\n"));
        buf.select_all();
        assert_eq!(
            buf.selected_text().as_deref(),
            Some("hello 日本語テスト\nsecond")
        );

        buf.clear_selection();
        buf.set_cursor(1, 2);
        buf.duplicate_line();
        assert_eq!(buf.lines, vec!["hello 日本語テスト", "second", "second"]);
        assert_eq!(buf.cursor_pos(), (2, 2));

        let cut = buf.delete_range((1, 0), (2, 0));
        assert_eq!(cut.as_deref(), Some("second\n"));
        assert_eq!(buf.lines, vec!["hello 日本語テスト", "second"]);
    }

    #[test]
    fn test_indent_selection() {
        let mut buf = TextBuffer::new();
        buf.insert_text("one\ntwo\nthree");
        // 終点が行頭の行は対象外（トリプルクリックの1行選択）
        buf.select_line(0);
        assert!(buf.indent_selection(false));
        assert_eq!(buf.lines, vec!["\tone", "two", "three"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (1, 0))));
        buf.undo();
        assert_eq!(buf.lines, vec!["one", "two", "three"]);

        buf.select_range((2, 2), (0, 1));
        assert!(buf.indent_selection(false));
        assert_eq!(buf.lines, vec!["\tone", "\ttwo", "\tthree"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (2, 6))));
        assert!(buf.indent_selection(true));
        assert!(buf.indent_selection(true));
        assert_eq!(buf.lines, vec!["one", "two", "three"]);

        buf.clear_selection();
        assert!(!buf.indent_selection(false));
    }

    #[test]
    fn test_space_indent_selection() {
        let mut buf = TextBuffer::new();
        buf.insert_text("one\n two\nthree");
        // 1 行の中の選択では何もしない
        buf.select_range((0, 0), (0, 2));
        assert!(!buf.space_indent_selection(false));
        // 終点が行頭の行は対象外
        buf.select_range((0, 1), (2, 0));
        assert!(buf.space_indent_selection(false));
        assert_eq!(buf.lines, vec![" one", "  two", "three"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (2, 0))));
        assert!(buf.space_indent_selection(true));
        assert!(buf.space_indent_selection(true));
        assert_eq!(buf.lines, vec!["one", "two", "three"]);
        buf.undo();
        assert_eq!(buf.lines, vec!["one", " two", "three"]);
    }

    #[test]
    fn test_sort_selected_lines() {
        let mut buf = TextBuffer::new();
        buf.insert_text("pear\napple\nBanana\nzzz");
        buf.select_range((0, 0), (0, 3));
        assert!(!buf.sort_selected_lines(false));
        buf.clear_selection();
        assert!(!buf.sort_selected_lines(false));

        // 最終行（終点が行頭）は並べ替えない
        buf.select_range((0, 2), (3, 0));
        assert!(buf.sort_selected_lines(false));
        assert_eq!(buf.lines, vec!["Banana", "apple", "pear", "zzz"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (3, 0))));
        assert!(buf.sort_selected_lines(true));
        assert_eq!(buf.lines, vec!["pear", "apple", "Banana", "zzz"]);
        buf.undo();
        assert_eq!(buf.lines, vec!["Banana", "apple", "pear", "zzz"]);
        buf.undo();
        assert_eq!(buf.lines, vec!["pear", "apple", "Banana", "zzz"]);
    }

    #[test]
    fn test_trim_line_whitespace() {
        let mut buf = TextBuffer::new();
        buf.insert_text(" \t\u{3000}a b \t\n  c  \n d\u{3000}");
        // 選択なしは現在行だけ。カーソルは消した分だけ左へ
        buf.set_cursor(0, 4);
        assert!(buf.trim_line_whitespace(true));
        assert_eq!(buf.lines, vec!["a b \t", "  c  ", " d\u{3000}"]);
        assert_eq!(buf.cursor_pos(), (0, 1));
        assert!(!buf.has_selection());
        assert!(buf.trim_line_whitespace(false));
        assert_eq!(buf.lines[0], "a b");

        buf.select_range((1, 1), (2, 2));
        assert!(buf.trim_line_whitespace(false));
        assert_eq!(buf.lines, vec!["a b", "  c", " d"]);
        assert_eq!(buf.selection_range(), Some(((1, 0), (2, 2))));
        assert!(buf.trim_line_whitespace(true));
        assert_eq!(buf.lines, vec!["a b", "c", "d"]);
        buf.undo();
        assert_eq!(buf.lines, vec!["a b", "  c", " d"]);
    }

    #[test]
    fn test_move_selected_lines() {
        let mut buf = TextBuffer::from_text("a\r\nb\nc\nd");
        // 選択なしは現在行。改行は元の位置に残る
        buf.set_cursor(0, 1);
        assert!(!buf.move_selected_lines(false));
        assert!(buf.move_selected_lines(true));
        assert_eq!(buf.lines, vec!["b", "a", "c", "d"]);
        assert_eq!(buf.cursor_pos(), (1, 1));
        assert!(buf.breaks[0] == LineBreak::CrLf);
        assert!(buf.undo());
        assert_eq!(buf.lines, vec!["a", "b", "c", "d"]);
        assert!(!buf.dirty);

        // 終点が行頭の行は動かさない。最後まで動かすと選択は末尾まで
        buf.select_range((1, 0), (3, 0));
        assert!(buf.move_selected_lines(true));
        assert_eq!(buf.lines, vec!["a", "d", "b", "c"]);
        assert_eq!(buf.selection_range(), Some(((2, 0), (3, 1))));
        assert!(!buf.move_selected_lines(true));
        assert!(buf.move_selected_lines(false));
        assert!(buf.move_selected_lines(false));
        assert_eq!(buf.lines, vec!["b", "c", "a", "d"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (1, 1))));
    }

    #[test]
    fn test_remove_duplicate_lines() {
        let mut buf = TextBuffer::from_text("a\na\nb\na\na");
        assert_eq!(buf.remove_duplicate_lines(), None);
        buf.select_range((1, 0), (3, 0));
        assert_eq!(buf.remove_duplicate_lines(), Some(0));
        assert!(!buf.dirty);
        buf.select_range((0, 0), (3, 0));
        assert_eq!(buf.remove_duplicate_lines(), Some(1));
        assert_eq!(buf.lines, vec!["a", "b", "a", "a"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (2, 0))));
        buf.select_all();
        assert_eq!(buf.remove_duplicate_lines(), Some(1));
        assert_eq!(buf.lines, vec!["a", "b", "a"]);
        assert_eq!(buf.selection_range(), Some(((0, 0), (2, 1))));
        assert!(buf.undo() && buf.undo());
        assert_eq!(buf.lines, vec!["a", "a", "b", "a", "a"]);
        assert!(buf.redo());
        assert_eq!(buf.lines, vec!["a", "b", "a", "a"]);
    }

    #[test]
    fn test_tabs_to_spaces() {
        let mut buf = TextBuffer::from_text("\ta\tb\n\tc\n\td");
        buf.set_cursor(0, 2);
        buf.tabs_to_spaces();
        assert_eq!(buf.lines, vec!["    a    b", "\tc", "\td"]);
        assert_eq!(buf.cursor_pos(), (0, 5));
        buf.select_range((1, 1), (2, 1));
        buf.tabs_to_spaces();
        assert_eq!(buf.lines, vec!["    a    b", "    c", "    d"]);
        assert!(buf.undo() && buf.undo());
        assert_eq!(buf.lines, vec!["\ta\tb", "\tc", "\td"]);
    }
}
