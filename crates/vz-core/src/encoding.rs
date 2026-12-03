//! 文字コード（UTF-8・UTF-8 BOM・Shift_JIS）の判定・デコード・エンコード。

use encoding_rs::{CoderResult, Decoder, Encoder, SHIFT_JIS};
use std::borrow::Cow;
use std::fmt;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";
const UTF16LE_BOM: &[u8] = b"\xFF\xFE";
const UTF16BE_BOM: &[u8] = b"\xFE\xFF";
/// 巨大ファイルで文字コードの判定に使う先頭の大きさ
pub const DETECT_SAMPLE: usize = 1 << 20;

/// 文字コード判定の確信度。`Uncertain` は UTF-16 / EUC-JP / ISO-2022-JP /
// バイナリ混じりの疑いがあり、自動判定のまま開くと内容を壊しかねない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetectConfidence {
    #[default]
    Confident,
    Uncertain,
}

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

    /// BOM → UTF-8 として正しい → それ以外は Shift_JIS。
    /// `truncated` なら `bytes` はファイルの先頭部分で、末尾で切れた文字は許容する。
    pub fn detect(bytes: &[u8], truncated: bool) -> Self {
        Self::detect_with_confidence(bytes, truncated).0
    }

    /// 判定結果と確信度を返す。`Uncertain` の条件（保守的にする。従来 Shift_JIS として
    /// 正しく開けていたファイルを警告対象にしないため、しきい値は高めに置く）:
    /// - UTF-16 の BOM、または NUL が交互に並ぶ UTF-16 らしいバイト列
    /// - ISO-2022-JP のエスケープシーケンス（`ESC $ B` など）
    /// - Shift_JIS として読んだときに EUC-JP らしい 2 バイト列が 3 組以上ある
    /// - 制御文字（タブ・改行・復帰以外）が 10 バイト以上かつ全体の 2% を超える
    ///
    /// EUC-JP / UTF-16 への正式対応はしない。`Uncertain` は「判定に自信がない」だけを表し、
    /// 返す文字コードは従来どおりの推測（UTF-16 の BOM 付きは UTF-8）で、画面側が警告する。
    pub fn detect_with_confidence(bytes: &[u8], truncated: bool) -> (Self, DetectConfidence) {
        if bytes.starts_with(UTF8_BOM) {
            return (Self::Utf8Bom, DetectConfidence::Confident);
        }
        if bytes.starts_with(UTF16LE_BOM) || bytes.starts_with(UTF16BE_BOM) {
            return (Self::Utf8, DetectConfidence::Uncertain);
        }
        if looks_like_iso2022jp(bytes) || looks_like_utf16(bytes) || has_many_control_chars(bytes) {
            // UTF-8 として正しくても、制御文字だらけならバイナリ混じりの疑いがある
            let encoding = match std::str::from_utf8(bytes) {
                Ok(_) => Self::Utf8,
                Err(e) if truncated && e.error_len().is_none() => Self::Utf8,
                Err(_) => Self::ShiftJis,
            };
            return (encoding, DetectConfidence::Uncertain);
        }
        match std::str::from_utf8(bytes) {
            Ok(_) => (Self::Utf8, DetectConfidence::Confident),
            // error_len が None なら末尾で文字が切れているだけ
            Err(e) if truncated && e.error_len().is_none() => {
                (Self::Utf8, DetectConfidence::Confident)
            }
            Err(_) => {
                let confidence = if looks_like_euc_jp(bytes) {
                    DetectConfidence::Uncertain
                } else {
                    DetectConfidence::Confident
                };
                (Self::ShiftJis, confidence)
            }
        }
    }

    /// BOM を除いて UTF-8 の文字列にする（不正なバイトは U+FFFD）。
    pub fn decode(self, bytes: &[u8]) -> Cow<'_, str> {
        self.decode_checked(bytes).0
    }

    /// `decode` と同じ文字列に加え、不正なバイトを U+FFFD に置き換えたかを返す。
    /// 置き換えがあったファイルは、保存すると元のバイトが失われる。
    pub fn decode_checked(self, bytes: &[u8]) -> (Cow<'_, str>, bool) {
        let body = bytes.strip_prefix(self.bom()).unwrap_or(bytes);
        match self {
            Self::Utf8 | Self::Utf8Bom => {
                // from_utf8 が失敗すれば lossy 変換で置き換えが起きる。
                // 文字としての U+FFFD（EF BF BD）は from_utf8 が通るので誤検出しない。
                let had_errors = std::str::from_utf8(body).is_err();
                (String::from_utf8_lossy(body), had_errors)
            }
            Self::ShiftJis => {
                let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(body);
                (text, had_errors)
            }
        }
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

/// ISO-2022-JP のエスケープシーケンス（`ESC $ B` / `ESC $ @` / `ESC $ ( D` / `ESC ( J`）。
fn looks_like_iso2022jp(bytes: &[u8]) -> bool {
    bytes.windows(3).any(|w| {
        w[0] == 0x1B
            && ((w[1] == b'$' && matches!(w[2], b'B' | b'@' | b'('))
                || (w[1] == b'(' && w[2] == b'J'))
    })
}

/// NUL が交互に並ぶ UTF-16 らしいバイト列（BOM なし）。
/// ASCII 文字と NUL が交互に並ぶときだけ疑う。NUL が 8 個未満、または
/// 偶数・奇数どちらかに NUL が 8 割以上集まっていなければ対象外。
fn looks_like_utf16(bytes: &[u8]) -> bool {
    if bytes.len() < 16 {
        return false;
    }
    let nul_count = bytes.iter().filter(|&&b| b == 0).count();
    if nul_count < 8 {
        return false;
    }
    let (mut even_nul, mut odd_nul) = (0usize, 0usize);
    for (i, &b) in bytes.iter().enumerate() {
        if b == 0 {
            if i % 2 == 0 {
                even_nul += 1;
            } else {
                odd_nul += 1;
            }
        }
    }
    let dominant = even_nul.max(odd_nul);
    dominant * 5 >= nul_count * 4
}

/// 制御文字（タブ・改行・復帰・NUL 以外の 0x00〜0x1F と 0x7F）が多い。
/// NUL だらけのバイナリもここで拾う（UTF-16 らしい並びでなければ）。
fn has_many_control_chars(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let count = bytes
        .iter()
        .filter(|&&b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7F)
        .count();
    count >= 10 && count * 50 > bytes.len()
}

/// EUC-JP らしい 2 バイト列（0xA1〜0xFE が 2 つ、または 0x8E + 半角カナ、
/// 0x8F + 2 バイト）が 3 組以上あり、非 ASCII バイトの 3 割以上を占める。
/// Shift_JIS の半角カナがたまたま続いただけでは届かないよう、組数と割合の両方を見る。
fn looks_like_euc_jp(bytes: &[u8]) -> bool {
    let mut pairs = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if ((0xA1..=0xFE).contains(&b)
            && i + 1 < bytes.len()
            && (0xA1..=0xFE).contains(&bytes[i + 1]))
            || (b == 0x8E && i + 1 < bytes.len() && (0xA1..=0xDF).contains(&bytes[i + 1]))
        {
            pairs += 1;
            i += 2;
        } else if b == 0x8F
            && i + 2 < bytes.len()
            && (0xA1..=0xFE).contains(&bytes[i + 1])
            && (0xA1..=0xFE).contains(&bytes[i + 2])
        {
            pairs += 1;
            i += 3;
        } else {
            i += 1;
        }
    }
    if pairs < 3 {
        return false;
    }
    let non_ascii = bytes.iter().filter(|&&b| b >= 0x80).count();
    non_ascii > 0 && pairs * 2 * 10 >= non_ascii * 3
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
        (self.from == TextEncoding::ShiftJis) == (self.to == TextEncoding::ShiftJis)
    }

    /// 本文の一部を変換して返す。`last` は最後の呼び出し。
    pub fn push(&mut self, input: &[u8], last: bool) -> Result<&[u8], EncodeError> {
        self.out.clear();
        if self.is_passthrough() {
            self.out.extend_from_slice(input);
            return Ok(&self.out);
        }
        self.text.clear();
        match &mut self.decoder {
            Some(decoder) => {
                let need = decoder
                    .max_utf8_buffer_length(input.len())
                    .unwrap_or(input.len() * 3 + 16);
                self.text.reserve(need);
                let (result, _, _) = decoder.decode_to_string(input, &mut self.text, last);
                debug_assert_eq!(result, CoderResult::InputEmpty);
            }
            None => {
                self.pending.extend_from_slice(input);
                let valid = match std::str::from_utf8(&self.pending) {
                    Ok(_) => self.pending.len(),
                    Err(e) if e.error_len().is_none() && !last => e.valid_up_to(),
                    Err(_) => self.pending.len(),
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
                    return Err(EncodeError { ch, index });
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
    fn test_detect_with_confidence_uncertain_cases() {
        // UTF-16LE / UTF-16BE（BOM 付き）は Uncertain
        let utf16le: Vec<u8> = std::iter::once(0xFF)
            .chain(std::iter::once(0xFE))
            .chain("あいう".encode_utf16().flat_map(|u| u.to_le_bytes()))
            .collect();
        assert_eq!(
            TextEncoding::detect_with_confidence(&utf16le, false).1,
            DetectConfidence::Uncertain
        );
        let utf16be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("あいう".encode_utf16().flat_map(|u| u.to_be_bytes()))
            .collect();
        assert_eq!(
            TextEncoding::detect_with_confidence(&utf16be, false).1,
            DetectConfidence::Uncertain
        );
        // BOM なしの UTF-16LE（ASCII と NUL が交互）も Uncertain
        let utf16le_no_bom: Vec<u8> = "hello world, this is a test"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(
            TextEncoding::detect_with_confidence(&utf16le_no_bom, false).1,
            DetectConfidence::Uncertain
        );
        // EUC-JP らしいバイト列（日本語テスト）は Uncertain（正式対応はしない）
        let euc_jp: Vec<u8> = vec![
            0xC6, 0xFC, 0xCB, 0xDC, 0xB8, 0xEC, 0xA5, 0xC6, 0xA5, 0xB9, 0xA5, 0xC8,
        ];
        assert_eq!(
            TextEncoding::detect_with_confidence(&euc_jp, false),
            (TextEncoding::ShiftJis, DetectConfidence::Uncertain)
        );
        // ISO-2022-JP のエスケープシーケンスは Uncertain
        let iso2022 = b"\x1B$B$3$s\x1B(B abc".to_vec();
        assert_eq!(
            TextEncoding::detect_with_confidence(&iso2022, false).1,
            DetectConfidence::Uncertain
        );
        // 制御文字が多いバイナリ混じりは Uncertain
        let mut binary = b"hello world, this is text ".to_vec();
        binary.extend([
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x0B, 0x0C, 0x0E, 0x0F,
        ]);
        assert_eq!(
            TextEncoding::detect_with_confidence(&binary, false).1,
            DetectConfidence::Uncertain
        );
    }

    #[test]
    fn test_detect_with_confidence_confident_cases() {
        // 従来ケースは Confident のまま（回帰防止）
        let sjis = SHIFT_JIS.encode("一般書籍 ホビー").0.into_owned();
        assert_eq!(
            TextEncoding::detect_with_confidence(&sjis, false),
            (TextEncoding::ShiftJis, DetectConfidence::Confident)
        );
        assert_eq!(
            TextEncoding::detect_with_confidence("あいうえお".as_bytes(), false),
            (TextEncoding::Utf8, DetectConfidence::Confident)
        );
        assert_eq!(
            TextEncoding::detect_with_confidence(b"\xEF\xBB\xBFabc", false),
            (TextEncoding::Utf8Bom, DetectConfidence::Confident)
        );
        // ASCII だけの短いファイルは Confident
        assert_eq!(
            TextEncoding::detect_with_confidence(b"hello", false).1,
            DetectConfidence::Confident
        );
    }

    #[test]
    fn test_decode_checked_reports_replacement() {
        assert!(TextEncoding::Utf8.decode_checked(b"abc\xffdef").1);
        assert!(!TextEncoding::Utf8.decode_checked(b"abc").1);
        // 文字としての U+FFFD は置き換えではない
        assert!(!TextEncoding::Utf8.decode_checked("a\u{FFFD}b".as_bytes()).1);
        // Shift_JIS で表せないバイト（末尾で切れたリードバイト）は置き換えになる
        assert!(TextEncoding::ShiftJis.decode_checked(b"abc\x82").1);
        assert!(
            !TextEncoding::ShiftJis
                .decode_checked(&SHIFT_JIS.encode("あいう").0)
                .1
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
        let err = t.push("abc😀".as_bytes(), true).unwrap_err();
        assert_eq!((err.ch, err.index), ('😀', 3));
    }
}
