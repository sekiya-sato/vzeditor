//! JSON-RPC の組み立てとパース（stdio 用の `Content-Length` フレーミング）。
//!
//! LSP は 1 メッセージを次の形で送る。
//! `Content-Length: <バイト数>\r\n\r\n<JSON本文>`

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, Write};

/// JSON-RPC メッセージの読み書きで起きる失敗。
#[derive(Debug)]
pub enum ProtocolError {
    /// 入出力の失敗（サーバーの終了による EOF を含む）。
    Io(std::io::Error),
    /// JSON のパース失敗。
    Json(serde_json::Error),
    /// ヘッダーが読めない・`Content-Length` がない・不正な値。
    BadHeader(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Io(e) => write!(f, "入出力エラー: {e}"),
            ProtocolError::Json(e) => write!(f, "JSONエラー: {e}"),
            ProtocolError::BadHeader(m) => write!(f, "ヘッダーエラー: {m}"),
        }
    }
}

impl std::error::Error for ProtocolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProtocolError::Io(e) => Some(e),
            ProtocolError::Json(e) => Some(e),
            ProtocolError::BadHeader(_) => None,
        }
    }
}

impl From<std::io::Error> for ProtocolError {
    fn from(e: std::io::Error) -> Self {
        ProtocolError::Io(e)
    }
}

impl From<serde_json::Error> for ProtocolError {
    fn from(e: serde_json::Error) -> Self {
        ProtocolError::Json(e)
    }
}

/// LSP の位置（行・列とも 0 始まり。列は UTF-16 コード単位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// LSP の範囲（開始・終了とも [`Position`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// 定義ジャンプの結果の 1 件（ファイルと範囲）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// `file://` URI。
    pub uri: String,
    pub range: Range,
}

/// JSON-RPC のメッセージ 1 件。
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// `id` 付きの要求。`method` と `params` を持つ。
    Request {
        id: u64,
        method: String,
        params: Value,
    },
    /// `id` 付きの要求への応答。`result` か `error` のどちらかを持つ。
    Response {
        id: u64,
        result: Option<Value>,
        error: Option<Value>,
    },
    /// `id` のない通知。`method` と `params` を持つ。
    Notification { method: String, params: Value },
}

/// `json` を `Content-Length` ヘッダー付きの 1 メッセージに組み立てる。
pub fn encode_message(json: &str) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", json.len()).into_bytes();
    out.extend_from_slice(json.as_bytes());
    out
}

/// `value` を JSON にして [`encode_message`] で組み立てる。
pub fn encode_value(value: &Value) -> Vec<u8> {
    encode_message(&serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string()))
}

/// `reader` からヘッダーを読み、`Content-Length` のバイト数を返す。
/// サーバーが終了して EOF になった場合は [`ProtocolError::Io`] を返す。
pub fn read_content_length(reader: &mut impl BufRead) -> Result<usize, ProtocolError> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "サーバーからの応答が終わりました",
            )));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                content_length = Some(value.trim().parse::<usize>().map_err(|_| {
                    ProtocolError::BadHeader(format!(
                        "Content-Length が数値ではありません: {value}"
                    ))
                })?);
            }
        }
    }
    content_length
        .ok_or_else(|| ProtocolError::BadHeader("Content-Length ヘッダーがありません".to_string()))
}

/// `reader` からメッセージ 1 件を読み、JSON 値として返す。
pub fn read_message(reader: &mut impl BufRead) -> Result<Value, ProtocolError> {
    let len = read_content_length(reader)?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

/// JSON 値を [`Message`] に分ける。
pub fn parse_message(value: Value) -> Result<Message, ProtocolError> {
    let obj = value.as_object().ok_or_else(|| {
        ProtocolError::BadHeader("メッセージが JSON オブジェクトではありません".to_string())
    })?;
    let id = obj.get("id").and_then(Value::as_u64);
    let method = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(method)) => Ok(Message::Request { id, method, params }),
        (Some(id), None) => Ok(Message::Response {
            id,
            result: obj.get("result").cloned(),
            error: obj.get("error").cloned(),
        }),
        (None, Some(method)) => Ok(Message::Notification { method, params }),
        (None, None) => Err(ProtocolError::BadHeader(
            "id も method もないメッセージです".to_string(),
        )),
    }
}

/// `writer` へ JSON-RPC の要求を 1 件送る。
pub fn write_request(
    writer: &mut impl Write,
    id: u64,
    method: &str,
    params: Value,
) -> std::io::Result<()> {
    let value = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    writer.write_all(&encode_value(&value))?;
    writer.flush()
}

/// `writer` へ JSON-RPC の通知を 1 件送る。
pub fn write_notification(
    writer: &mut impl Write,
    method: &str,
    params: Value,
) -> std::io::Result<()> {
    let value = serde_json::json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    });
    writer.write_all(&encode_value(&value))?;
    writer.flush()
}

/// パスを `file://` URI に変換する（空白などは最低限エンコードする）。
pub fn path_to_uri(path: &std::path::Path) -> String {
    let mut uri = String::from("file://");
    let text = path.to_string_lossy();
    for c in text.chars() {
        match c {
            ' ' => uri.push_str("%20"),
            '#' => uri.push_str("%23"),
            '?' => uri.push_str("%3F"),
            '%' => uri.push_str("%25"),
            _ => uri.push(c),
        }
    }
    uri
}

/// `file://` URI をパスに戻す。URI でなければ None。
pub fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = rest
        .replace("%20", " ")
        .replace("%23", "#")
        .replace("%3F", "?")
        .replace("%25", "%");
    Some(std::path::PathBuf::from(decoded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_encode_decode_roundtrip() {
        // 組み立てたメッセージをそのまま読んで、同じ JSON に戻ること
        let value = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "textDocument/definition",
            "params": {"a": 1}
        });
        let bytes = encode_value(&value);
        assert!(bytes.starts_with(b"Content-Length: "));
        let back = read_message(&mut Cursor::new(bytes)).unwrap();
        assert_eq!(back, value);
    }

    #[test]
    fn test_read_two_messages_in_a_row() {
        // 2 件つなげたメッセージを順に読めること
        let first = encode_value(&serde_json::json!({"jsonrpc": "2.0", "method": "a"}));
        let second = encode_value(&serde_json::json!({"jsonrpc": "2.0", "method": "b"}));
        let mut all = first;
        all.extend_from_slice(&second);
        let mut cursor = Cursor::new(all);
        assert_eq!(read_message(&mut cursor).unwrap()["method"], "a");
        assert_eq!(read_message(&mut cursor).unwrap()["method"], "b");
    }

    #[test]
    fn test_read_message_eof_is_error() {
        // サーバーが何も送らずに終わったらエラーになること
        let err = read_message(&mut Cursor::new(Vec::new())).unwrap_err();
        assert!(matches!(err, ProtocolError::Io(_)));
    }

    #[test]
    fn test_read_message_missing_content_length() {
        // Content-Length がなければエラーになること
        let err = read_message(&mut Cursor::new(b"X-Foo: 1\r\n\r\n{}" as &[u8])).unwrap_err();
        assert!(matches!(err, ProtocolError::BadHeader(_)));
    }

    #[test]
    fn test_parse_message_kinds() {
        let req = parse_message(serde_json::json!({
            "jsonrpc": "2.0", "id": 3,
            "method": "initialize", "params": {}
        }))
        .unwrap();
        assert!(matches!(req, Message::Request { id: 3, .. }));

        let resp = parse_message(serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "result": {"capabilities": {}}
        }))
        .unwrap();
        assert!(matches!(resp, Message::Response { id: 3, .. }));

        let notif = parse_message(serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {}
        }))
        .unwrap();
        assert!(matches!(notif, Message::Notification { .. }));

        assert!(parse_message(serde_json::json!({"jsonrpc": "2.0"})).is_err());
    }

    #[test]
    fn test_uri_roundtrip() {
        let path = std::path::Path::new("/tmp/テスト ファイル.rs");
        let uri = path_to_uri(path);
        assert!(uri.starts_with("file:///tmp/"));
        assert_eq!(uri_to_path(&uri).unwrap(), path);
        assert_eq!(uri_to_path("https://example.com/x"), None);
    }
}
