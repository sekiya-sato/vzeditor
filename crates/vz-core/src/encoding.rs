//! 文字コード（UTF-8・UTF-8 BOM・Shift_JIS）の判定・デコード・エンコード。

use encoding_rs::{Decoder, DecoderResult, Encoder, EUC_JP, ISO_2022_JP, SHIFT_JIS};
use std::borrow::Cow;
use std::fmt;
use std::io;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";
/// 巨大ファイルで文字コードの判定に使う先頭の大きさ
pub const DETECT_SAMPLE: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    ShiftJis,
}

/// エンコードできない文字（`index` は文字列内の文字位置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeError {
    pub ch: char,
    pub index: usize,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "「{}」を保存できません", self.ch)
    }
}

impl std::error::Error for EncodeError {}

impl TextEncoding {
    pub const ALL: [Self; 3] = [Self::Utf8, Self::Utf8Bom, Self::ShiftJis];

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::ShiftJis => "Shift_JIS",
        }
    }

    /// 設定やセッションに保存した名前から戻す。
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.label() == label)
    }

    pub fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => UTF8_BOM,
            _ => b"",
        }
    }

    /// 本文のバイト列の形が同じか（BOM の有無だけの違いは同じとみなす）。
    pub fn same_body(self, other: Self) -> bool {
        (self == Self::ShiftJis) == (other == Self::ShiftJis)
    }

    /// BOM → UTF-8 として正しい → それ以外は Shift_JIS。
    /// `truncated` なら `bytes` はファイルの先頭部分で、末尾で切れた文字は許容する。
    pub fn detect(bytes: &[u8], truncated: bool) -> Self {
        if bytes.starts_with(UTF8_BOM) {
            return Self::Utf8Bom;
        }
        match std::str::from_utf8(bytes) {
            Ok(_) => Self::Utf8,
            // error_len が None なら末尾で文字が切れているだけ
            Err(e) if truncated && e.error_len().is_none() => Self::Utf8,
            Err(_) => Self::ShiftJis,
        }
    }

    /// 読めないバイトや複数の文字コードが混ざった本文を、行の多数決で判定する（BOM は見ない）。
    /// 文字コードを表す行が無ければ None。`bytes` は行の途中で切れていないこと。
    pub(crate) fn detect_by_lines(bytes: &[u8]) -> Option<Self> {
        if Self::Utf8.can_decode(bytes) {
            return (!bytes.is_ascii()).then_some(Self::Utf8);
        }
        let (mut utf8, mut sjis) = (0usize, 0usize);
        for line in bytes.split(|&b| b == b'\n').filter(|l| !l.is_ascii()) {
            if is_surely_utf8(line) {
                utf8 += 1;
            } else if Self::ShiftJis.can_decode(line) {
                sjis += 1;
            } else if Self::Utf8.can_decode(line) {
                utf8 += 1;
            }
        }
        match (utf8, sjis) {
            (0, 0) => None,
            _ if utf8 >= sjis => Some(Self::Utf8),
            _ => Some(Self::ShiftJis),
        }
    }

    /// 本文の一部を、読めないバイトなしで読めるか。
    pub fn can_decode(self, body: &[u8]) -> bool {
        match self {
            Self::Utf8 | Self::Utf8Bom => std::str::from_utf8(body).is_ok(),
            Self::ShiftJis => {
                body.is_ascii()
                    || SHIFT_JIS
                        .decode_without_bom_handling_and_without_replacement(body)
                        .is_some()
            }
        }
    }

    /// 本文の 1 行が、この文字コードのものと考えて不自然でないか。
    /// Shift_JIS としても読める UTF-8 の行（別の文字コードの行が混ざったもの）は不自然とみなす。
    pub(crate) fn fits_line(self, line: &[u8]) -> bool {
        line.is_ascii()
            || (self.can_decode(line) && (self != Self::ShiftJis || !is_surely_utf8(line)))
    }

    /// 通常ファイルの全文を判定し、置換文字を挿入せずにデコードする。
    /// 文字コードが混在しているか、読めないバイトがあれば None。
    pub(crate) fn decode_document(bytes: &[u8]) -> io::Result<Option<(Self, Cow<'_, str>)>> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
            return Err(invalid(
                "UTF-16 のファイルです。UTF-8 などに変換して開いてください",
            ));
        }
        if memchr::memchr(0, bytes).is_some() {
            return Err(invalid(
                "NUL バイトを含みます。UTF-16 またはバイナリの可能性があります",
            ));
        }
        if memchr::memchr(0x1B, bytes).is_some()
            && bytes.windows(3).any(|w| matches!(w, b"\x1B$B" | b"\x1B$@"))
            && ISO_2022_JP
                .decode_without_bom_handling_and_without_replacement(bytes)
                .is_some()
        {
            return Err(invalid(
                "ISO-2022-JP の可能性があります。UTF-8 などに変換して開いてください",
            ));
        }
        if let Some(body) = bytes.strip_prefix(UTF8_BOM) {
            return Ok(std::str::from_utf8(body)
                .ok()
                .map(|text| (Self::Utf8Bom, Cow::Borrowed(text))));
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Ok(Some((Self::Utf8, Cow::Borrowed(text))));
        }
        if let Some(text) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes) {
            // 全体を Shift_JIS として読めても、UTF-8 の行が混ざっていれば文字化けしている
            let mixed = bytes.split(|&b| b == b'\n').any(is_surely_utf8);
            return Ok((!mixed).then_some((Self::ShiftJis, text)));
        }
        if EUC_JP
            .decode_without_bom_handling_and_without_replacement(bytes)
            .is_some()
        {
            return Err(invalid(
                "EUC-JP の可能性があります。UTF-8 などに変換して開いてください",
            ));
        }
        Ok(None)
    }

    /// BOM を除いて UTF-8 の文字列にする（不正なバイトは U+FFFD）。
    pub fn decode(self, bytes: &[u8]) -> Cow<'_, str> {
        self.decode_body(bytes.strip_prefix(self.bom()).unwrap_or(bytes))
    }

    /// 本文の一部（BOM を含まない）を UTF-8 の文字列にする。
    pub fn decode_body(self, bytes: &[u8]) -> Cow<'_, str> {
        match self {
            Self::Utf8 | Self::Utf8Bom => String::from_utf8_lossy(bytes),
            Self::ShiftJis => SHIFT_JIS.decode_without_bom_handling(bytes).0,
        }
    }

    /// 本文をこの文字コードのバイト列にする（BOM は付けない）。
    pub fn encode(self, text: &str) -> Result<Cow<'_, [u8]>, EncodeError> {
        match self {
            Self::Utf8 | Self::Utf8Bom => Ok(Cow::Borrowed(text.as_bytes())),
            Self::ShiftJis => {
                let (bytes, _, had_errors) = SHIFT_JIS.encode(text);
                if had_errors {
                    return Err(first_unencodable(text).unwrap_or(EncodeError {
                        ch: '\u{FFFD}',
                        index: 0,
                    }));
                }
                Ok(bytes)
            }
        }
    }
}

impl fmt::Display for TextEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// UTF-8 の 3 バイト以上の文字を含み、行全体が UTF-8 として正しいか。
/// 2 バイトの文字だけの行は、Shift_JIS の半角カナ（「ﾃｽ」など）と区別できないので含めない。
fn is_surely_utf8(line: &[u8]) -> bool {
    line.iter().any(|&b| b >= 0xE0) && std::str::from_utf8(line).is_ok()
}

/// UTF-8 と Shift_JIS が混ざった本文の 1 行を文字列にする。`encoding`（文書の文字コード）として
/// 自然に読める行はそのまま読み、読めなければもう一方で読む。
/// 1 行の中で混ざっていれば文字ごとに判別する。どちらでも読めないバイトは U+FFFD にし、その数も返す。
pub(crate) fn decode_mixed_line(line: &[u8], encoding: TextEncoding) -> (Cow<'_, str>, u64) {
    if encoding.fits_line(line) {
        return (encoding.decode_body(line), 0);
    }
    if let Ok(text) = std::str::from_utf8(line) {
        return (Cow::Borrowed(text), 0);
    }
    if let Some(text) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(line) {
        return (text, 0);
    }
    let mut out = String::with_capacity(line.len() * 2);
    let mut unreadable = 0;
    let mut rest = line;
    while !rest.is_empty() {
        let valid = match std::str::from_utf8(rest) {
            Ok(text) => text.len(),
            Err(e) => e.valid_up_to(),
        };
        if valid > 0 {
            out.push_str(&String::from_utf8_lossy(&rest[..valid]));
            rest = &rest[valid..];
            continue;
        }
        let sjis = [1, 2].into_iter().find_map(|len| {
            let bytes = rest.get(..len)?;
            let text = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)?;
            Some((len, text))
        });
        match sjis {
            Some((len, text)) => {
                out.push_str(&text);
                rest = &rest[len..];
            }
            None => {
                out.push('\u{FFFD}');
                unreadable += 1;
                rest = &rest[1..];
            }
        }
    }
    (Cow::Owned(out), unreadable)
}

/// 文字コードを変えられなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscodeError {
    Unencodable(EncodeError),
    /// 元の文字コードとして読めないバイトがある
    Malformed,
}

/// Shift_JIS で表せない最初の文字。
fn first_unencodable(text: &str) -> Option<EncodeError> {
    let mut buf = [0u8; 4];
    text.chars().enumerate().find_map(|(index, ch)| {
        let s = ch.encode_utf8(&mut buf);
        SHIFT_JIS.encode(s).2.then_some(EncodeError { ch, index })
    })
}

/// 文字コードを変えながら順に書き出す（巨大ファイルの保存で使う）。
/// 入力を細切れに渡しても、文字の途中で切れた分は次に回す。
pub struct Transcoder {
    from: TextEncoding,
    to: TextEncoding,
    decoder: Option<Decoder>,
    encoder: Option<Encoder>,
    text: String,
    out: Vec<u8>,
    /// UTF-8 → UTF-8 で、文字の途中で切れた分
    pending: Vec<u8>,
    decoded_chars: usize,
}

impl Transcoder {
    pub fn new(from: TextEncoding, to: TextEncoding) -> Self {
        let decoder =
            (from == TextEncoding::ShiftJis).then(|| SHIFT_JIS.new_decoder_without_bom_handling());
        let encoder = (to == TextEncoding::ShiftJis).then(|| SHIFT_JIS.new_encoder());
        Self {
            from,
            to,
            decoder,
            encoder,
            text: String::new(),
            out: Vec::new(),
            pending: Vec::new(),
            decoded_chars: 0,
        }
    }

    /// 同じ系統（UTF-8 同士、Shift_JIS 同士）ならバイト列をそのまま写せる。
    pub fn is_passthrough(&self) -> bool {
        self.from.same_body(self.to)
    }

    /// 本文の一部を変換して返す。`last` は最後の呼び出し。
    pub fn push(&mut self, input: &[u8], last: bool) -> Result<&[u8], TranscodeError> {
        self.out.clear();
        if self.is_passthrough() {
            self.out.extend_from_slice(input);
            return Ok(&self.out);
        }
        self.text.clear();
        match &mut self.decoder {
            Some(decoder) => {
                let need = decoder
                    .max_utf8_buffer_length_without_replacement(input.len())
                    .unwrap_or(input.len() * 3 + 16);
                self.text.reserve(need);
                let (result, _) =
                    decoder.decode_to_string_without_replacement(input, &mut self.text, last);
                if result != DecoderResult::InputEmpty {
                    return Err(TranscodeError::Malformed);
                }
            }
            None => {
                self.pending.extend_from_slice(input);
                let valid = match std::str::from_utf8(&self.pending) {
                    Ok(_) => self.pending.len(),
                    Err(e) if e.error_len().is_none() && !last => e.valid_up_to(),
                    Err(_) => return Err(TranscodeError::Malformed),
                };
                self.text
                    .push_str(&String::from_utf8_lossy(&self.pending[..valid]));
                self.pending.drain(..valid);
            }
        }
        match &mut self.encoder {
            Some(encoder) => {
                let need = encoder
                    .max_buffer_length_from_utf8_without_replacement(self.text.len())
                    .unwrap_or(self.text.len() * 2 + 16);
                self.out.reserve(need);
                let (result, read) = encoder.encode_from_utf8_to_vec_without_replacement(
                    &self.text,
                    &mut self.out,
                    last,
                );
                if let encoding_rs::EncoderResult::Unmappable(ch) = result {
                    let index = self.decoded_chars + self.text[..read].chars().count() - 1;
                    return Err(TranscodeError::Unencodable(EncodeError { ch, index }));
                }
            }
            None => self.out.extend_from_slice(self.text.as_bytes()),
        }
        self.decoded_chars += self.text.chars().count();
        Ok(&self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_document_decode_rejects_unsupported_and_damaged_input() {
        for (bytes, reason) in [
            (&b"\xFF\xFEa\0"[..], "UTF-16"),
            (&b"a\0b\0c\0"[..], "NUL"),
            (&b"\x1B$B$3$s\x1B(B"[..], "ISO-2022-JP"),
            (&b"\xB4\xC1\xBB\xFA"[..], "EUC-JP"),
        ] {
            let error = TextEncoding::decode_document(bytes).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(reason), "{error}");
        }
        let bytes = SHIFT_JIS.encode("ｶﾀｶﾅと日本語").0;
        // 読めないバイト、BOM の後の別の文字コード、Shift_JIS としても読める UTF-8 の行の混在
        for mixed in [
            b"\x82 ".to_vec(),
            [UTF8_BOM, &bytes].concat(),
            ["ああ\n".as_bytes(), &bytes].concat(),
        ] {
            assert_eq!(TextEncoding::decode_document(&mixed).unwrap(), None);
        }
        let (encoding, text) = TextEncoding::decode_document(&bytes).unwrap().unwrap();
        assert_eq!(encoding, TextEncoding::ShiftJis);
        assert_eq!(text, "ｶﾀｶﾅと日本語");
        assert_eq!(
            TextEncoding::decode_document("\u{feff}日本語".as_bytes()).unwrap(),
            Some((TextEncoding::Utf8Bom, Cow::Borrowed("日本語")))
        );
    }

    #[test]
    fn test_detect_decode_encode() {
        let sjis = SHIFT_JIS.encode("一般書籍 ホビー").0.into_owned();
        assert_eq!(TextEncoding::detect(&sjis, false), TextEncoding::ShiftJis);
        assert_eq!(
            TextEncoding::detect("あ".as_bytes(), false),
            TextEncoding::Utf8
        );
        assert_eq!(
            TextEncoding::detect(b"\xEF\xBB\xBFabc", false),
            TextEncoding::Utf8Bom
        );
        // 先頭部分だけで判定するとき、末尾で切れた UTF-8 は UTF-8 のまま
        let cut = &"あい".as_bytes()[..4];
        assert_eq!(TextEncoding::detect(cut, true), TextEncoding::Utf8);
        assert_eq!(TextEncoding::detect(cut, false), TextEncoding::ShiftJis);

        assert_eq!(TextEncoding::ShiftJis.decode(&sjis), "一般書籍 ホビー");
        assert_eq!(TextEncoding::Utf8Bom.decode(b"\xEF\xBB\xBFabc"), "abc");
        assert_eq!(
            TextEncoding::ShiftJis
                .encode("一般書籍 ホビー")
                .unwrap()
                .as_ref(),
            &sjis[..]
        );
        let err = TextEncoding::ShiftJis.encode("ab😀c").unwrap_err();
        assert_eq!((err.ch, err.index), ('😀', 2));
        assert_eq!(
            TextEncoding::from_label("Shift_JIS"),
            Some(TextEncoding::ShiftJis)
        );
    }

    #[test]
    fn test_transcoder_matches_whole_conversion() {
        let text = "行1 あいう\r\n行2 漢字テスト ｶﾅ\n".repeat(50);
        let sjis = SHIFT_JIS.encode(&text).0.into_owned();
        for (from, input, to, expected) in [
            (
                TextEncoding::ShiftJis,
                sjis.clone(),
                TextEncoding::Utf8,
                text.as_bytes().to_vec(),
            ),
            (
                TextEncoding::Utf8,
                text.as_bytes().to_vec(),
                TextEncoding::ShiftJis,
                sjis.clone(),
            ),
            (
                TextEncoding::Utf8,
                text.as_bytes().to_vec(),
                TextEncoding::Utf8Bom,
                text.as_bytes().to_vec(),
            ),
        ] {
            let mut t = Transcoder::new(from, to);
            let mut out = Vec::new();
            // 文字の途中で切れるように 7 バイトずつ渡す
            let chunks: Vec<&[u8]> = input.chunks(7).collect();
            for (i, chunk) in chunks.iter().enumerate() {
                out.extend_from_slice(t.push(chunk, i + 1 == chunks.len()).unwrap());
            }
            assert_eq!(out, expected, "{from} → {to}");
        }
        let mut t = Transcoder::new(TextEncoding::Utf8, TextEncoding::ShiftJis);
        assert_eq!(
            t.push("abc😀".as_bytes(), true),
            Err(TranscodeError::Unencodable(EncodeError {
                ch: '😀',
                index: 3
            }))
        );
        for (from, to) in [
            (TextEncoding::Utf8, TextEncoding::ShiftJis),
            (TextEncoding::ShiftJis, TextEncoding::Utf8),
        ] {
            let mut t = Transcoder::new(from, to);
            assert_eq!(t.push(b"ab\xFF", true), Err(TranscodeError::Malformed));
        }
    }

    #[test]
    fn mixed_lines_are_detected_and_decoded_one_by_one() {
        let sjis = SHIFT_JIS.encode("漢字の行").0.into_owned();
        assert_eq!(
            decode_mixed_line("日本語".as_bytes(), TextEncoding::ShiftJis),
            ("日本語".into(), 0)
        );
        // 半角カナは UTF-8 としても読めるが、文書の文字コードに従う
        assert_eq!(
            decode_mixed_line(b"\xC3\xBD", TextEncoding::ShiftJis),
            ("ﾃｽ".into(), 0)
        );
        assert_eq!(
            decode_mixed_line(&sjis, TextEncoding::Utf8),
            ("漢字の行".into(), 0)
        );
        let both = [&sjis[..], "と、日本語".as_bytes(), b"\xFF"].concat();
        assert_eq!(
            decode_mixed_line(&both, TextEncoding::Utf8),
            ("漢字の行と、日本語\u{FFFD}".into(), 1)
        );
        let detect = |lines: &[&[u8]]| TextEncoding::detect_by_lines(&lines.join(&b'\n'));
        let utf8 = "日本語".as_bytes();
        assert_eq!(detect(&[b"abc"]), None);
        assert_eq!(detect(&[b"abc", b"\xFF\xFF"]), None);
        assert_eq!(detect(&[&sjis]), Some(TextEncoding::ShiftJis));
        assert_eq!(
            detect(&[utf8, utf8, b"\xFF", &sjis]),
            Some(TextEncoding::Utf8)
        );
        assert_eq!(
            detect(&[utf8, &sjis, b"\xFF", &sjis]),
            Some(TextEncoding::ShiftJis)
        );
    }
}
