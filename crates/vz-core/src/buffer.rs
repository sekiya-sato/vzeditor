mod editing;
mod history;
mod movement;

use crate::encoding::{DetectConfidence, TextEncoding};
use crate::huge::{HugeDoc, HUGE_FILE_THRESHOLD};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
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

/// Visual column width of a single character in a monospace terminal/editor grid.
pub fn char_display_width(c: char) -> usize {
    if c == '\t' {
        4
    } else {
        c.width().unwrap_or(1).max(1)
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

/// 1 行の末尾の改行種別。`line_endings[i]` は `lines[i]` の直後の改行。
/// 最終行の分は「その行の後に改行がない」ため書き出しでは使わないが、
/// 長さを `lines` とそろえるための場所取りとして多数派・既定を入れる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// `"\n"` / `"\r\n"` / `"\r"` から戻す。それ以外は LF。
    pub fn from_ending(s: &str) -> Self {
        match s {
            "\r\n" => Self::CrLf,
            "\r" => Self::Cr,
            _ => Self::Lf,
        }
    }
}

/// ファイルを読み、改行を `\n` にそろえて行に分ける（元の改行コードも返す）。
/// 文字コードは自動で判定する（UTF-8・UTF-8 BOM・Shift_JIS）。
pub fn read_lines(path: &Path) -> io::Result<(Vec<String>, &'static str)> {
    read_document(path).map(|doc| (doc.lines, doc.line_ending))
}

/// 読み込んだ文書。改行は行ごとに保持する（巨大ファイルは対象外で、単一の
/// `line_ending` のまま扱う）。
pub struct LoadedDocument {
    pub lines: Vec<String>,
    /// `lines` と同じ長さ。`line_endings[i]` は `lines[i]` の直後の改行種別。
    pub line_endings: Vec<LineEnding>,
    /// ファイル全体の改行コード（多数派。単一の改行コードしかない場合はそれ）。
    pub line_ending: &'static str,
    pub encoding: TextEncoding,
    pub confidence: DetectConfidence,
    /// 不正なバイトを U+FFFD に置き換えて表示しているか。
    pub had_replacements: bool,
}

/// `read_document` に加え、判定した文字コードも返す。
pub fn read_document(path: &Path) -> io::Result<LoadedDocument> {
    let bytes = fs::read(path)?;
    Ok(read_document_bytes(&bytes))
}

/// バイト列から文書を作る（文字コードの判定・行ごとの改行記録を含む）。
/// 指定の文字コードで開くときは `read_document_bytes_as` を使う。
pub fn read_document_bytes(bytes: &[u8]) -> LoadedDocument {
    let (encoding, confidence) = TextEncoding::detect_with_confidence(bytes, false);
    read_document_bytes_as(bytes, encoding, confidence)
}

/// 指定の文字コードでバイト列から文書を作る（警告ダイアログで選んだ文字コードで開くとき用）。
pub fn read_document_bytes_as(
    bytes: &[u8],
    encoding: TextEncoding,
    confidence: DetectConfidence,
) -> LoadedDocument {
    let (raw, had_replacements) = encoding.decode_checked(bytes);
    let (lines, line_endings) = split_lines_with_endings(&raw);
    let line_ending = majority_line_ending(&line_endings);
    LoadedDocument {
        lines,
        line_endings,
        line_ending,
        encoding,
        confidence,
        had_replacements,
    }
}

/// 改行（`\r\n`・`\n`・`\r`）で行に分け、行ごとの改行種別も返す。
/// `split` は常に 1 つ以上を返すので、空のファイルでも 1 行になる。
/// 最終行の改行種別は場所取りで、直前の区切りと同じもの（なければ LF）を入れる。
pub fn split_lines_with_endings(raw: &str) -> (Vec<String>, Vec<LineEnding>) {
    let mut lines = Vec::new();
    let mut endings = Vec::new();
    let mut start = 0usize;
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let (ending, len) = if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            (LineEnding::CrLf, 2)
        } else if bytes[i] == b'\r' {
            (LineEnding::Cr, 1)
        } else if bytes[i] == b'\n' {
            (LineEnding::Lf, 1)
        } else {
            i += 1;
            continue;
        };
        lines.push(raw[start..i].to_string());
        endings.push(ending);
        i += len;
        start = i;
    }
    lines.push(raw[start..].to_string());
    // 最終行の場所取り（書き出しでは使わない）
    endings.push(endings.last().copied().unwrap_or(LineEnding::Lf));
    (lines, endings)
}

/// 行の区切り（`line_endings` の末尾の場所取りを除く）の多数派を返す。
/// 同数なら LF。区切りがなければ LF。
pub fn majority_line_ending(line_endings: &[LineEnding]) -> &'static str {
    majority_line_ending_enum(line_endings).as_str()
}

fn majority_line_ending_enum(line_endings: &[LineEnding]) -> LineEnding {
    let separators = line_endings
        .len()
        .checked_sub(1)
        .map_or(&[][..], |n| &line_endings[..n]);
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    for e in separators {
        match e {
            LineEnding::Lf => lf += 1,
            LineEnding::CrLf => crlf += 1,
            LineEnding::Cr => cr += 1,
        }
    }
    // 同数なら既定の LF（CRLF と LF が同数でも LF を返す。呼び出し側で
    // ファイル全体の判定結果を優先したい場合は別途 `line_ending` を使う）
    if crlf > lf && crlf >= cr {
        LineEnding::CrLf
    } else if cr > lf && cr > crlf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

/// 行を `encoding` のバイト列にする（BOM と改行コードを含む）。
/// 表せない文字があれば、その位置（1 始まりの行・桁）を書いたエラーにする。
pub fn encode_lines(
    lines: &[String],
    line_ending: &str,
    encoding: TextEncoding,
) -> io::Result<Vec<u8>> {
    encode_lines_with_endings(lines, &[], line_ending, encoding)
}

/// `encode_lines` の行ごと改行版。行 `i` の直前の区切りは `line_endings[i - 1]`
///（`line_endings` が短い・空の場合は `line_ending` を使う）。
/// 新規行の改行は、呼び出し側が多数派を入れておくこと。
pub fn encode_lines_with_endings(
    lines: &[String],
    line_endings: &[LineEnding],
    line_ending: &str,
    encoding: TextEncoding,
) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(lines.iter().map(|l| l.len() + 2).sum());
    out.extend_from_slice(encoding.bom());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            let ending = line_endings
                .get(i - 1)
                .map(|e| e.as_str())
                .unwrap_or(line_ending);
            out.extend_from_slice(ending.as_bytes());
        }
        let bytes = encoding
            .encode(line)
            .map_err(|e| unencodable_error(encoding, i, e))?;
        out.extend_from_slice(&bytes);
    }
    Ok(out)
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

#[derive(Debug, Clone)]
struct UndoSnapshot {
    lines: Vec<String>,
    /// `lines` と同じ長さ（`line_endings[i]` は `lines[i]` の直後の改行種別）
    line_endings: Vec<LineEnding>,
    cursor_line: usize,
    cursor_col: usize,
    dirty: bool,
}

/// コピー・切り取りでクリップボードへ渡す上限（巨大ファイル）
pub const CLIPBOARD_LIMIT: u64 = 16 << 20;

/// テキストのバッファ。中身は行の配列（通常ファイルモード）か、
/// 巨大ファイルモードの `HugeDoc`（Piece Tree）のどちらか。画面側はどちらも同じ API で扱う。
pub struct TextBuffer {
    /// 通常ファイルモードの行（巨大ファイルモードでは使わない）
    pub(crate) lines: Vec<String>,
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
    pub encoding: TextEncoding,
    pub line_ending: &'static str,
    /// 行ごとの改行種別（`lines` と同じ長さ。巨大ファイルモードでは使わない）。
    /// 新規行はファイルの多数派（`line_ending`）に従う。
    pub line_endings: Vec<LineEnding>,
    /// 文字コード判定の確信度（開き直すたびに更新）。
    pub encoding_confidence: DetectConfidence,
    /// 不正なバイトを U+FFFD に置き換えて表示しているか。保存すると元のバイトが失われる。
    pub had_replacements: bool,
    /// 置き換え表示のまま上書き保存してよいことを利用者が確認したか（1 回の保存で消える）。
    pub replacement_confirmed: bool,
    /// 読み取り専用で開いているか（警告ダイアログで「読み取り専用で開く」を選んだ場合）。
    /// 編集操作は受け付けず、同じパスへの上書き保存もできない。
    pub read_only: bool,
    undo_stack: VecDeque<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    /// 範囲選択の起点（行, 文字位置）。カーソルとの間が選択範囲。None なら選択なし。
    /// サクラ互換の編集操作と、両方式の検索結果の選択に使う。
    pub anchor: Option<(usize, usize)>,
    /// 読み込み・保存した時点のファイルの状態（外部での変更の検知用）。未作成なら None。
    pub disk_stamp: Option<FileStamp>,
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
            huge: None,
            error: None,
            typing_at: None,
            cursor_line: 0,
            cursor_col: 0,
            preferred_visual_col: None,
            file_path: None,
            dirty: false,
            revision: 0,
            encoding: TextEncoding::Utf8,
            line_ending: "\n",
            line_endings: vec![LineEnding::Lf],
            encoding_confidence: DetectConfidence::Confident,
            had_replacements: false,
            replacement_confirmed: false,
            read_only: false,
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            anchor: None,
            disk_stamp: None,
        }
    }

    /// テキストの内容から作る（無題・テスト用）。改行はすべて既定（LF）にする。
    pub fn from_lines(lines: Vec<String>) -> Self {
        let mut buf = Self::new();
        if !lines.is_empty() {
            buf.line_endings = vec![LineEnding::Lf; lines.len()];
            buf.lines = lines;
        }
        buf
    }

    /// 行ごとの改行も含めて既定の改行コードにする（状態の復元・タブの引き継ぎ用）。
    /// `line_ending` と `line_endings` をそろえる。
    pub fn set_default_line_ending(&mut self, line_ending: &'static str) {
        self.line_ending = line_ending;
        let ending = LineEnding::from_ending(line_ending);
        self.line_endings = vec![ending; self.lines.len()];
    }

    /// 行 `i` の直後の改行種別（範囲外は既定）。
    pub fn line_ending_at(&self, i: usize) -> LineEnding {
        self.line_endings
            .get(i)
            .copied()
            .unwrap_or_else(|| LineEnding::from_ending(self.line_ending))
    }

    /// 行の区切りの多数派（新規行の改行種別）。区切りがなければ `line_ending`。
    pub fn majority_line_ending(&self) -> LineEnding {
        if self.lines.len() <= 1 {
            return LineEnding::from_ending(self.line_ending);
        }
        majority_line_ending_enum(&self.line_endings)
    }

    /// 行の区切りに 2 種類以上あるか（混合改行）。
    pub fn has_mixed_line_endings(&self) -> bool {
        let separators = self
            .line_endings
            .len()
            .checked_sub(1)
            .map_or(&[][..], |n| &self.line_endings[..n]);
        let mut kinds = [false; 3];
        for e in separators {
            kinds[*e as usize] = true;
        }
        kinds.iter().filter(|k| **k).count() > 1
    }

    /// `line_endings` の長さを `lines` にそろえる（足りなければ多数派で埋める）。
    /// 編集操作は各所で `line_endings` も更新するが、見落としがあっても保存時に
    /// 長さだけは壊れないようにする最後の砦。
    fn fix_line_endings_len(&mut self) {
        let majority = self.majority_line_ending();
        self.line_endings.resize(self.lines.len(), majority);
    }

    /// ファイルを開く。`HUGE_FILE_THRESHOLD` 以上なら巨大ファイルモードにする。
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let stamp = file_stamp(path);
        if stamp.is_some_and(|(_, len)| len >= HUGE_FILE_THRESHOLD) {
            return Self::open_huge(path);
        }
        let doc = read_document(path)?;
        Ok(Self::from_loaded_document(doc, path, stamp, false))
    }

    /// 指定の文字コード・読み取り専用でファイルを開く（警告ダイアログで選んだ場合）。
    pub fn from_file_with_encoding(
        path: &Path,
        encoding: TextEncoding,
        read_only: bool,
    ) -> io::Result<Self> {
        let stamp = file_stamp(path);
        if stamp.is_some_and(|(_, len)| len >= HUGE_FILE_THRESHOLD) {
            return Self::open_huge(path);
        }
        let bytes = fs::read(path)?;
        let (detected, confidence) = TextEncoding::detect_with_confidence(&bytes, false);
        let confidence = if encoding == detected {
            confidence
        } else {
            DetectConfidence::Confident
        };
        let doc = read_document_bytes_as(&bytes, encoding, confidence);
        Ok(Self::from_loaded_document(doc, path, stamp, read_only))
    }

    fn from_loaded_document(
        doc: LoadedDocument,
        path: &Path,
        stamp: Option<FileStamp>,
        read_only: bool,
    ) -> Self {
        Self {
            lines: doc.lines,
            line_endings: doc.line_endings,
            encoding: doc.encoding,
            encoding_confidence: doc.confidence,
            had_replacements: doc.had_replacements,
            read_only,
            file_path: Some(path.to_path_buf()),
            revision: 1,
            line_ending: doc.line_ending,
            disk_stamp: stamp,
            ..Self::new()
        }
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

    fn from_huge_doc(doc: HugeDoc, path: &Path) -> Self {
        let mut buf = Self::new();
        buf.encoding = doc.encoding;
        buf.line_ending = doc.line_ending;
        // 巨大ファイルは行単位の改行保持の対象外。単一の改行コードのままにする。
        buf.line_endings = vec![LineEnding::from_ending(doc.line_ending)];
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

    pub fn huge(&self) -> Option<&HugeDoc> {
        self.huge.as_ref()
    }

    pub fn huge_mut(&mut self) -> Option<&mut HugeDoc> {
        self.huge.as_mut()
    }

    /// 巨大ファイルの索引を取り込む（毎フレーム呼ぶ）。行が増えたら true。
    pub fn poll(&mut self) -> bool {
        let grew = self.huge.as_mut().is_some_and(HugeDoc::poll_index);
        if grew {
            self.revision = self.revision.wrapping_add(1);
        }
        grew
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

    /// ディスク上の内容がバッファの内容と同じか（改行コードの違いは無視）。読めなければ false。
    pub fn same_as_disk(&self) -> bool {
        let Some(path) = self.file_path.as_deref() else {
            return false;
        };
        // 巨大ファイルは読み比べない（変わったものとして扱う）
        self.huge.is_none() && read_lines(path).is_ok_and(|(lines, _)| lines == self.lines)
    }

    /// ファイルを読み直す（外部での変更の取り込み）。読む前の内容は Ctrl+Z で戻せる。
    pub fn reload_from_disk(&mut self) -> io::Result<()> {
        let path = self
            .file_path
            .clone()
            .ok_or_else(|| io::Error::other("ファイル名がありません"))?;
        if self.huge.is_some() {
            // 巨大ファイルは開き直す（編集内容と Undo の履歴は捨てる）
            let (line, col) = self.cursor_pos();
            *self = Self::open_huge(&path)?;
            self.set_cursor(line, col);
            return Ok(());
        }
        let stamp = file_stamp(&path);
        let doc = read_document(&path)?;
        let mut snap = self.current_snapshot();
        snap.dirty = true;
        self.push_undo(snap);
        self.lines = doc.lines;
        self.line_endings = doc.line_endings;
        self.line_ending = doc.line_ending;
        self.encoding = doc.encoding;
        self.encoding_confidence = doc.confidence;
        self.had_replacements = doc.had_replacements;
        self.replacement_confirmed = false;
        self.read_only = false;
        self.disk_stamp = stamp;
        self.dirty = false;
        self.after_replace_all();
        Ok(())
    }

    /// 内容を `lines` に置き換えて未保存にする（Ctrl+Z で戻せる）。
    pub fn replace_all(&mut self, lines: Vec<String>) {
        if self.read_only {
            self.error = Some("読み取り専用で開いています".into());
            return;
        }
        if self.huge.is_some() {
            self.error = Some("巨大ファイルでは内容を丸ごと置き換えられません".into());
            return;
        }
        // 元の行は複製せず、そのまま Undo の履歴へ移す
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        let majority = self.majority_line_ending();
        let old = std::mem::replace(&mut self.lines, lines);
        // 行の対応が分からないため、同じ行番号の改行種別を残し、足りなければ多数派で埋める
        let mut new_endings = vec![majority; self.lines.len()];
        for (i, e) in self.line_endings.iter().enumerate().take(new_endings.len()) {
            new_endings[i] = *e;
        }
        let old_endings = std::mem::replace(&mut self.line_endings, new_endings);
        self.push_undo(UndoSnapshot {
            lines: old,
            line_endings: old_endings,
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            dirty: self.dirty,
        });
        self.dirty = true;
        self.after_replace_all();
    }

    /// 内容を丸ごと入れ替えた後の共通処理（選択解除、カーソルを範囲内へ）。
    fn after_replace_all(&mut self) {
        self.anchor = None;
        self.revision = self.revision.wrapping_add(1);
        let (line, col) = (self.cursor_line, self.cursor_col);
        self.set_cursor(line, col);
    }

    pub fn save_to_path(&mut self, path: &Path) -> io::Result<()> {
        self.save_to_path_as(path, self.encoding)
    }

    /// 文字コードを `encoding` にして保存する。保存できたら、以後の保存もその文字コードにする。
    pub fn save_to_path_as(&mut self, path: &Path, encoding: TextEncoding) -> io::Result<()> {
        if self.read_only && Some(path) == self.file_path.as_deref() {
            return Err(io::Error::other(
                "読み取り専用で開いています。別名で保存してください",
            ));
        }
        if let Some(h) = self.huge.as_mut() {
            // 巨大ファイル: 一時ファイルへ順に書き出して置き換える（この関数はその場で待つ。
            // 画面からは裏のスレッドで保存し、終わったら `finish_huge_save` を呼ぶ）
            let rev = h.current_rev();
            let snap = h.doc_snapshot();
            let (progress, cancel) = (
                std::sync::atomic::AtomicU64::new(0),
                std::sync::atomic::AtomicBool::new(false),
            );
            snap.save(path, encoding, &progress, &cancel)?;
            self.finish_huge_save(path, encoding, rev);
            return Ok(());
        }
        self.fix_line_endings_len();
        let content =
            encode_lines_with_endings(&self.lines, &self.line_endings, self.line_ending, encoding)?;
        fs::write(path, content)?;
        self.encoding = encoding;
        self.disk_stamp = file_stamp(path);
        self.file_path = Some(path.to_path_buf());
        self.dirty = false;
        // 保存したので、置き換え表示の警告と読み取り専用は解ける
        self.had_replacements = false;
        self.replacement_confirmed = false;
        self.read_only = false;
        // Mark previous undo snapshots as dirty since they differ from the newly saved file
        for snap in &mut self.undo_stack {
            snap.dirty = true;
        }
        for snap in &mut self.redo_stack {
            snap.dirty = true;
        }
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
    pub fn finish_huge_save(&mut self, path: &Path, encoding: TextEncoding, rev: u64) {
        if let Some(h) = self.huge.as_mut() {
            h.saved_as(encoding, rev);
            self.dirty = h.is_modified();
        }
        self.encoding = encoding;
        self.disk_stamp = file_stamp(path);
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
    fn test_mixed_line_endings_preserved_on_save() {
        let dir = std::env::temp_dir().join(format!("vz_mixed_eol_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mixed.txt");
        fs::write(&path, b"aaa\r\nbbb\nccc\r\nddd").unwrap();

        let mut buf = TextBuffer::from_file(&path).unwrap();
        assert_eq!(buf.lines, vec!["aaa", "bbb", "ccc", "ddd"]);
        assert_eq!(
            buf.line_endings,
            vec![
                LineEnding::CrLf,
                LineEnding::Lf,
                LineEnding::CrLf,
                LineEnding::CrLf,
            ]
        );
        assert!(buf.has_mixed_line_endings());
        assert_eq!(buf.line_ending, "\r\n"); // 多数派は CRLF（2 対 1）
                                             // 編集せずに保存してもバイト列は変わらない
        buf.save_to_path(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"aaa\r\nbbb\nccc\r\nddd");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_new_line_follows_majority_ending() {
        let dir = std::env::temp_dir().join(format!("vz_majority_eol_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("majority.txt");
        fs::write(&path, b"aaa\r\nbbb\r\nccc\n").unwrap();

        let mut buf = TextBuffer::from_file(&path).unwrap();
        assert_eq!(buf.line_ending, "\r\n");
        // 行 1 の末尾で改行すると、新しい行の直後の改行は多数派の CRLF になる
        buf.set_cursor(1, 3);
        buf.insert_newline();
        assert_eq!(buf.lines, vec!["aaa", "bbb", "", "ccc", ""]);
        assert_eq!(buf.line_endings[1], LineEnding::CrLf);
        buf.save_to_path(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"aaa\r\nbbb\r\n\r\nccc\n");
        // Undo で改行種別も戻る
        assert!(buf.undo());
        assert_eq!(
            buf.line_endings,
            vec![
                LineEnding::CrLf,
                LineEnding::CrLf,
                LineEnding::Lf,
                LineEnding::Lf,
            ]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_split_lines_with_endings_cr_only_and_empty() {
        assert_eq!(
            split_lines_with_endings("a\rb\rc"),
            (
                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                vec![LineEnding::Cr, LineEnding::Cr, LineEnding::Cr]
            )
        );
        assert_eq!(
            split_lines_with_endings(""),
            (vec![String::new()], vec![LineEnding::Lf])
        );
        assert_eq!(
            split_lines_with_endings("a\n"),
            (
                vec!["a".to_string(), String::new()],
                vec![LineEnding::Lf, LineEnding::Lf]
            )
        );
        assert!(!TextBuffer::from_lines(vec!["a".into(), "b".into()]).has_mixed_line_endings());
    }

    #[test]
    fn test_replacement_flag_and_read_only_open() {
        let dir = std::env::temp_dir().join(format!("vz_repl_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("repl.txt");
        // UTF-8 BOM 付きで不正なバイトを含むファイル（UTF-8 として開き、置き換えて表示する）
        fs::write(&path, b"\xEF\xBB\xBFabc\xffdef\n").unwrap();

        let mut buf = TextBuffer::from_file(&path).unwrap();
        assert!(buf.had_replacements);
        assert_eq!(buf.lines, vec!["abc\u{FFFD}def", ""]);
        // 読み取り専用で開くと編集できない
        let mut ro =
            TextBuffer::from_file_with_encoding(&path, TextEncoding::Utf8Bom, true).unwrap();
        assert!(ro.read_only);
        ro.insert_text("x");
        assert_eq!(ro.lines, vec!["abc\u{FFFD}def", ""]);
        assert!(ro.take_error().is_some());
        // 同じパスへの上書き保存はできないが、別名なら保存できて読み取り専用が解ける
        assert!(ro.save_to_path(&path).is_err());
        let other = dir.join("other.txt");
        ro.save_to_path(&other).unwrap();
        assert!(!ro.read_only);
        assert!(!ro.had_replacements);
        assert_eq!(
            fs::read(&other).unwrap(),
            "\u{FEFF}abc\u{FFFD}def\n".as_bytes()
        );
        // 保存後は置き換えフラグが消える
        buf.save_to_path(&path).unwrap();
        assert!(!buf.had_replacements);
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
}
