//! LSP サーバーの起動・停止と、UI スレッドとのやり取り。
//!
//! サーバーごとに読み取り専用スレッドと書き込み専用スレッドを立てる。
//! UI スレッドは [`LspManager`] だけを触り、サーバーとの入出力は
//! チャネル経由で行う。サーバーが異常終了しても UI は落ちない。
//! 自動で再起動はしない（再起動は手動）。

use crate::lsp::diagnostics::{parse_publish_diagnostics, DiagnosticsStore};
use crate::lsp::protocol::{
    self, parse_message, read_message, write_notification, write_request, Location, Message, Range,
};
use crate::lsp::MAX_LSP_FILE_BYTES;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// 対象言語（サーバーは言語ごとに 1 プロセス）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    /// Rust（rust-analyzer）。
    Rust,
    /// C#（csharp-ls）。
    Csharp,
}

impl Language {
    /// サーバーの既定のコマンド（PATH から探す）。
    pub fn default_command(self) -> &'static str {
        match self {
            Language::Rust => "rust-analyzer",
            Language::Csharp => "csharp-ls",
        }
    }

    /// `initialize` / `didOpen` で送る言語 ID。
    pub fn language_id(self) -> &'static str {
        match self {
            Language::Rust => "rust",
            Language::Csharp => "csharp",
        }
    }

    /// 表示用の名前。
    pub fn label(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Csharp => "C#",
        }
    }

    /// 対象の拡張子。
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &["rs"],
            Language::Csharp => &["cs"],
        }
    }
}

/// サーバーの設定。パスが空なら PATH から探す。
#[derive(Debug, Clone, Default)]
pub struct LspConfig {
    /// rust-analyzer のパス。空なら PATH 検索。
    pub rust_server: String,
    /// csharp-ls のパス。空なら PATH 検索。
    pub csharp_server: String,
}

impl LspConfig {
    /// 言語のサーバーコマンドを決める（設定が空なら既定値）。
    pub fn command_for(&self, language: Language) -> String {
        let configured = match language {
            Language::Rust => self.rust_server.trim(),
            Language::Csharp => self.csharp_server.trim(),
        };
        if configured.is_empty() {
            language.default_command().to_string()
        } else {
            configured.to_string()
        }
    }
}

/// サーバーから UI へ届く出来事。
#[derive(Debug, Clone)]
pub enum LspEvent {
    /// サーバーが起動して初期化が終わった。
    ServerStarted { language: Language },
    /// サーバーのコマンドが見つからず起動できなかった。
    ServerMissing { language: Language, command: String },
    /// サーバーが異常終了した。自動で再起動はしない。
    ServerExited { language: Language, reason: String },
    /// サーバーとのやり取りで失敗した（初期化の応答がないなど）。
    ServerError { language: Language, message: String },
    /// ファイルの診断が更新された。診断そのものはマネージャーが保持する。
    DiagnosticsUpdated { path: PathBuf },
    /// ファイルの診断の実体。受信スレッドから届き、`poll_events` が
    /// 保持へ反映して [`LspEvent::DiagnosticsUpdated`] に変える。
    /// UI 側が直接見ることはない。
    DiagnosticsReady {
        path: PathBuf,
        diagnostics: Vec<crate::lsp::Diagnostic>,
    },
    /// 定義ジャンプの結果（`textDocument/definition` の応答）。
    Definition { locations: Vec<Location> },
}

/// `open_document` の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenOutcome {
    /// 対象外の拡張子（LSP を使わない）。
    NotApplicable,
    /// ファイルが大きすぎて LSP を起動しない。
    TooLarge,
    /// サーバーを起動して文書を開いた。
    Opened,
    /// すでに開いている。
    AlreadyOpen,
    /// サーバーが見つからず起動できなかった。
    ServerMissing(String),
    /// サーバーが使えない（見つからない・異常終了した）。
    /// 再起動するまで再試行しない。手動の再起動で解除される。
    ServerUnavailable,
}

/// UI スレッドからサーバーの書き込みスレッドへ送る指示。
enum LspCommand {
    Open {
        uri: String,
        language_id: String,
        version: i32,
        text: String,
    },
    Change {
        uri: String,
        version: i32,
        text: String,
    },
    Close {
        uri: String,
    },
    Save {
        uri: String,
    },
    Definition {
        id: u64,
        uri: String,
        line: u32,
        character: u32,
    },
}

/// 開いている文書 1 件。
struct OpenDoc {
    language: Language,
    uri: String,
    version: i32,
}

/// 起動中のサーバー 1 台。
struct ServerHandle {
    cmd_tx: Sender<LspCommand>,
}

/// サーバーが使えない理由。
#[derive(Debug, Clone)]
enum Unavailable {
    /// 起動時に見つからなかった。
    Missing,
    /// 起動後に異常終了した。
    Exited,
}

/// LSP マネージャー。UI スレッドが持つ。サーバーは遅延起動する
/// （対象ファイルを開いたときに初めて起動する）。
pub struct LspManager {
    config: LspConfig,
    servers: HashMap<Language, ServerHandle>,
    event_tx: Sender<LspEvent>,
    event_rx: Receiver<LspEvent>,
    open_docs: HashMap<PathBuf, OpenDoc>,
    last_revision: HashMap<PathBuf, u64>,
    diagnostics: DiagnosticsStore,
    next_request_id: AtomicU64,
    /// 使えないサーバー（見つからない・異常終了した）。手動の再起動で解除する。
    unavailable: HashMap<Language, Unavailable>,
}

impl LspManager {
    pub fn new(config: LspConfig) -> Self {
        let (event_tx, event_rx) = channel();
        Self {
            config,
            servers: HashMap::new(),
            event_tx,
            event_rx,
            open_docs: HashMap::new(),
            last_revision: HashMap::new(),
            diagnostics: DiagnosticsStore::new(),
            // 1 は initialize 用に予約する
            next_request_id: AtomicU64::new(2),
            unavailable: HashMap::new(),
        }
    }

    /// 最後にサーバーへ送ったときの文書リビジョン。同期が必要か UI 側が
    /// 全文を組む前に判定するためのもの。
    pub fn synced_revision(&self, path: &Path) -> Option<u64> {
        self.last_revision.get(path).copied()
    }

    /// パスの拡張子から対象言語を決める。対象外なら None。
    pub fn language_for_path(path: &Path) -> Option<Language> {
        let ext = path.extension()?.to_str()?;
        [Language::Rust, Language::Csharp]
            .into_iter()
            .find(|lang| lang.extensions().contains(&ext))
    }

    /// サーバーが起動中か。
    pub fn is_server_running(&self, language: Language) -> bool {
        self.servers.contains_key(&language)
    }

    /// 開いている文書の数。
    pub fn open_doc_count(&self) -> usize {
        self.open_docs.len()
    }

    /// ファイルの診断。
    pub fn diagnostics_for(&self, path: &Path) -> &[crate::lsp::Diagnostic] {
        self.diagnostics.get(&path.to_path_buf())
    }

    /// ファイルの (エラー件数, 警告件数, その他件数)。
    pub fn diagnostic_counts(&self, path: &Path) -> (usize, usize, usize) {
        self.diagnostics.counts(&path.to_path_buf())
    }

    /// ファイルの指定行（0 始まり）でいちばん重い診断の重大度。
    pub fn worst_severity_on_line(&self, path: &Path, line: usize) -> Option<crate::lsp::Severity> {
        self.diagnostics
            .worst_severity_on_line(&path.to_path_buf(), line)
    }

    /// 文書を開く（サーバーがまだなら起動する）。全文を送る。
    pub fn open_document(&mut self, path: &Path, text: &str, revision: u64) -> OpenOutcome {
        let Some(language) = Self::language_for_path(path) else {
            return OpenOutcome::NotApplicable;
        };
        if text.len() as u64 > MAX_LSP_FILE_BYTES {
            // 大きすぎて開けないことも覚えておく。覚えないと毎フレーム
            // 開き直そうとしてステータスを書き換え続けてしまう。
            self.last_revision.insert(path.to_path_buf(), revision);
            return OpenOutcome::TooLarge;
        }
        if self.open_docs.contains_key(path) {
            return OpenOutcome::AlreadyOpen;
        }
        if self.unavailable.contains_key(&language) {
            return OpenOutcome::ServerUnavailable;
        }
        if !self.servers.contains_key(&language) {
            let root = find_workspace_root(path, language);
            if let Err(command) = self.spawn_server(language, &root) {
                self.unavailable.insert(language, Unavailable::Missing);
                return OpenOutcome::ServerMissing(command);
            }
        }
        let uri = protocol::path_to_uri(path);
        let doc = OpenDoc {
            language,
            uri: uri.clone(),
            version: 0,
        };
        if let Some(handle) = self.servers.get(&language) {
            let _ = handle.cmd_tx.send(LspCommand::Open {
                uri,
                language_id: language.language_id().to_string(),
                version: 0,
                text: text.to_string(),
            });
        }
        self.open_docs.insert(path.to_path_buf(), doc);
        self.last_revision.insert(path.to_path_buf(), revision);
        OpenOutcome::Opened
    }

    /// 文書の内容を同期する。リビジョンが変わっていなければ何もしない。
    /// まだ開いていなければ開く。全文同期（差分は送らない）。
    pub fn sync_document(&mut self, path: &Path, text: &str, revision: u64) -> OpenOutcome {
        if !self.open_docs.contains_key(path) {
            return self.open_document(path, text, revision);
        }
        if self.last_revision.get(path).copied() == Some(revision) {
            return OpenOutcome::AlreadyOpen;
        }
        if text.len() as u64 > MAX_LSP_FILE_BYTES {
            self.last_revision.insert(path.to_path_buf(), revision);
            return OpenOutcome::TooLarge;
        }
        let Some(doc) = self.open_docs.get_mut(path) else {
            return OpenOutcome::NotApplicable;
        };
        doc.version += 1;
        let version = doc.version;
        let uri = doc.uri.clone();
        let language = doc.language;
        if let Some(handle) = self.servers.get(&language) {
            let _ = handle.cmd_tx.send(LspCommand::Change {
                uri,
                version,
                text: text.to_string(),
            });
        }
        self.last_revision.insert(path.to_path_buf(), revision);
        OpenOutcome::AlreadyOpen
    }

    /// 文書を閉じる。同じ言語の文書がなくなったらサーバーを止める。
    pub fn close_document(&mut self, path: &Path) {
        let Some(doc) = self.open_docs.remove(path) else {
            return;
        };
        self.last_revision.remove(path);
        self.diagnostics.clear(&path.to_path_buf());
        if let Some(handle) = self.servers.get(&doc.language) {
            let _ = handle.cmd_tx.send(LspCommand::Close { uri: doc.uri });
        }
        if !self.open_docs.values().any(|d| d.language == doc.language) {
            self.stop_server(doc.language);
        }
    }

    /// 保存したことをサーバーへ知らせる。
    pub fn did_save(&mut self, path: &Path) {
        let Some(doc) = self.open_docs.get(path) else {
            return;
        };
        if let Some(handle) = self.servers.get(&doc.language) {
            let _ = handle.cmd_tx.send(LspCommand::Save {
                uri: doc.uri.clone(),
            });
        }
    }

    /// カーソル位置の定義ジャンプをサーバーへ要求する。開いていない文書なら false。
    pub fn request_definition(&mut self, path: &Path, line: usize, character: usize) -> bool {
        let Some(doc) = self.open_docs.get(path) else {
            return false;
        };
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if let Some(handle) = self.servers.get(&doc.language) {
            let _ = handle.cmd_tx.send(LspCommand::Definition {
                id,
                uri: doc.uri.clone(),
                line: line as u32,
                character: character as u32,
            });
            true
        } else {
            false
        }
    }

    /// サーバーを止める。次に文書を開くときにまた起動する。
    /// 手動の再起動はこれと `sync_document` の組み合わせで行う。
    pub fn restart_server(&mut self, language: Language) {
        self.stop_server(language);
        self.unavailable.remove(&language);
        // 開いている文書の記録を消す。UI 側の毎フレームの同期が
        // 文書を開き直してサーバーを起動し直す。
        self.open_docs.retain(|_, d| d.language != language);
        self.last_revision
            .retain(|p, _| Self::language_for_path(p) != Some(language));
    }

    /// すべてのサーバーを止める（終了時に呼ぶ）。
    pub fn shutdown_all(&mut self) {
        self.servers.clear();
        self.open_docs.clear();
        self.last_revision.clear();
    }

    /// 届いた出来事をすべて取り出す。診断は内部の保持へ反映し、
    /// [`LspEvent::DiagnosticsReady`] は [`LspEvent::DiagnosticsUpdated`]
    /// に変えて返す。サーバーの異常終了では、そのサーバーを
    /// 使えない状態にして自動で再起動しないようにする。
    pub fn poll_events(&mut self) -> Vec<LspEvent> {
        let mut out = Vec::new();
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                LspEvent::DiagnosticsReady { path, diagnostics } => {
                    self.diagnostics.set(path.clone(), diagnostics);
                    out.push(LspEvent::DiagnosticsUpdated { path });
                }
                LspEvent::ServerExited { language, .. } => {
                    self.servers.remove(&language);
                    self.open_docs.retain(|_, d| d.language != language);
                    self.last_revision
                        .retain(|p, _| Self::language_for_path(p) != Some(language));
                    self.unavailable.insert(language, Unavailable::Exited);
                    out.push(event);
                }
                other => out.push(other),
            }
        }
        out
    }

    fn stop_server(&mut self, language: Language) {
        // 送信側を落とすと書き込みスレッドが shutdown / exit を送って終わる
        self.servers.remove(&language);
    }

    fn spawn_server(&mut self, language: Language, root: &Path) -> Result<(), String> {
        let command = self.config.command_for(language);
        let mut child = Command::new(&command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // サーバーのログは捨てる（パイプが詰まって止まるのを防ぐ）
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| command.clone())?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let Some(stdin) = stdin else {
            return Err(command);
        };
        let Some(stdout) = stdout else {
            return Err(command);
        };
        let (cmd_tx, cmd_rx) = channel::<LspCommand>();
        let (init_tx, init_rx) = channel::<()>();
        // こちらから止めたとき（最後の文書を閉じた・再起動・終了）は、
        // 読み取りスレッドが EOF を見ても異常終了として報告しない。
        let shutdown_expected = Arc::new(AtomicBool::new(false));
        let shutdown_expected_writer = shutdown_expected.clone();
        let shutdown_expected_reader = shutdown_expected.clone();
        let event_tx = self.event_tx.clone();
        let event_tx_reader = event_tx.clone();
        let init_tx_reader = init_tx.clone();
        let root_uri = protocol::path_to_uri(root);
        std::thread::Builder::new()
            .name(format!("vz-lsp-write-{}", language.language_id()))
            .spawn(move || {
                writer_thread(
                    stdin,
                    cmd_rx,
                    init_rx,
                    event_tx,
                    language,
                    shutdown_expected_writer,
                    root_uri,
                )
            })
            .map_err(|_| command.clone())?;
        std::thread::Builder::new()
            .name(format!("vz-lsp-read-{}", language.language_id()))
            .spawn(move || {
                reader_thread(
                    stdout,
                    child,
                    event_tx_reader,
                    init_tx_reader,
                    language,
                    shutdown_expected_reader,
                )
            })
            .map_err(|_| command.clone())?;
        self.servers.insert(language, ServerHandle { cmd_tx });
        Ok(())
    }
}

impl Drop for LspManager {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

/// サーバーへの書き込み専用スレッド。`initialize` の応答を待ってから
/// `initialized` を送り、その後にためていた指示を流す。
fn writer_thread(
    stdin: ChildStdin,
    cmd_rx: Receiver<LspCommand>,
    init_rx: Receiver<()>,
    event_tx: Sender<LspEvent>,
    language: Language,
    shutdown_expected: Arc<AtomicBool>,
    root_uri: String,
) {
    let mut writer = BufWriter::new(stdin);
    // initialize（id は 1 で固定。応答は読み取りスレッドが init_tx へ知らせる）
    // rootUri はワークスペースのルート。null だと rust-analyzer が
    // プロジェクトを認識せず、診断が出ない。
    let init_params = serde_json::json!({
        "processId": std::process::id(),
        "rootUri": root_uri,
        "capabilities": {
            "textDocument": {
                "publishDiagnostics": { "relatedInformation": true },
                "definition": { "linkSupport": true }
            }
        }
    });
    if write_request(&mut writer, 1, "initialize", init_params).is_err() {
        let _ = event_tx.send(LspEvent::ServerError {
            language,
            message: "サーバーへ initialize を送れませんでした".to_string(),
        });
        return;
    }
    // 応答を待つあいだに届いた指示はためておく（最大 15 秒）
    let mut buffered: Vec<LspCommand> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let initialized = loop {
        if init_rx.try_recv().is_ok() {
            break true;
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(cmd) => buffered.push(cmd),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
        }
    };
    if !initialized {
        let _ = event_tx.send(LspEvent::ServerError {
            language,
            message: "サーバーから initialize の応答がありませんでした".to_string(),
        });
    }
    if write_notification(&mut writer, "initialized", serde_json::json!({})).is_err() {
        return;
    }
    let _ = event_tx.send(LspEvent::ServerStarted { language });
    for cmd in buffered {
        if !send_command(&mut writer, cmd) {
            return;
        }
    }
    while let Ok(cmd) = cmd_rx.recv() {
        if !send_command(&mut writer, cmd) {
            return;
        }
    }
    // 指示の送り手がなくなった = サーバーを止めるとき
    shutdown_expected.store(true, Ordering::SeqCst);
    let _ = write_request(&mut writer, 1000, "shutdown", serde_json::Value::Null);
    let _ = write_notification(&mut writer, "exit", serde_json::Value::Null);
    let _ = writer.flush();
}

fn send_command(writer: &mut BufWriter<ChildStdin>, cmd: LspCommand) -> bool {
    let result = match cmd {
        LspCommand::Open {
            uri,
            language_id,
            version,
            text,
        } => write_notification(
            writer,
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": version,
                    "text": text
                }
            }),
        ),
        LspCommand::Change { uri, version, text } => write_notification(
            writer,
            "textDocument/didChange",
            serde_json::json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }]
            }),
        ),
        LspCommand::Close { uri } => write_notification(
            writer,
            "textDocument/didClose",
            serde_json::json!({ "textDocument": { "uri": uri } }),
        ),
        LspCommand::Save { uri } => write_notification(
            writer,
            "textDocument/didSave",
            serde_json::json!({ "textDocument": { "uri": uri } }),
        ),
        LspCommand::Definition {
            id,
            uri,
            line,
            character,
        } => write_request(
            writer,
            id,
            "textDocument/definition",
            serde_json::json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": character }
            }),
        ),
    };
    result.is_ok()
}

/// サーバーからの読み取り専用スレッド。診断と定義ジャンプの応答を
/// イベントとして送る。サーバーが終わったら終了理由を送る。
fn reader_thread(
    stdout: std::process::ChildStdout,
    mut child: Child,
    event_tx: Sender<LspEvent>,
    init_tx: Sender<()>,
    language: Language,
    shutdown_expected: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let value = match read_message(&mut reader) {
            Ok(v) => v,
            Err(e) => {
                // こちらから止めたときは異常終了ではないので報告しない
                if !shutdown_expected.load(Ordering::SeqCst) {
                    let reason = format!("サーバーが終了しました（{e}）");
                    let _ = event_tx.send(LspEvent::ServerExited { language, reason });
                }
                break;
            }
        };
        let message = match parse_message(value) {
            Ok(m) => m,
            Err(_) => continue,
        };
        match message {
            Message::Response { id, result, .. } => {
                if id == 1 {
                    let _ = init_tx.send(());
                    continue;
                }
                if let Some(result) = result {
                    let locations = parse_definition_result(&result);
                    if !locations.is_empty() {
                        let _ = event_tx.send(LspEvent::Definition { locations });
                    }
                }
            }
            Message::Notification { method, params } => {
                if method == "textDocument/publishDiagnostics" {
                    if let Some(uri) = params.get("uri").and_then(Value::as_str) {
                        if let Some(path) = protocol::uri_to_path(uri) {
                            let diagnostics = parse_publish_diagnostics(&params);
                            let _ = event_tx.send(LspEvent::DiagnosticsReady { path, diagnostics });
                        }
                    }
                }
            }
            Message::Request { .. } => {
                // サーバーからの要求（例: workspace/configuration）は
                // 最小構成では応答しない（無視する）
            }
        }
    }
    let _ = child.wait();
}

/// ファイルの属するワークスペースのルートを探す。
///
/// Rust は `Cargo.toml` のあるフォルダ、C# は `.sln` / `.csproj` のある
/// フォルダを親方向に探す。見つからなければファイルの親フォルダ。
/// rust-analyzer は `initialize` の `rootUri` がないとプロジェクトを
/// 認識せず診断を出さないため、必ず何かしらのルートを送る。
fn find_workspace_root(path: &Path, language: Language) -> PathBuf {
    let start = path.parent().unwrap_or(Path::new("."));
    let is_marker = |dir: &Path| -> bool {
        match language {
            Language::Rust => dir.join("Cargo.toml").is_file(),
            Language::Csharp => std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|e| {
                    e.path()
                        .extension()
                        .is_some_and(|ext| ext == "sln" || ext == "csproj")
                })
            }),
        }
    };
    let mut dir = Some(start);
    while let Some(d) = dir {
        if is_marker(d) {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    start.to_path_buf()
}

/// `textDocument/definition` の応答（Location / Location[] / LocationLink[]）を
/// [`Location`] の一覧にそろえる。応答がなければ空。
fn parse_definition_result(result: &Value) -> Vec<Location> {
    fn one(value: &Value) -> Option<Location> {
        // LocationLink は targetUri / targetSelectionRange を持つ
        if let Some(target_uri) = value.get("targetUri").and_then(Value::as_str) {
            let range_value = value.get("targetSelectionRange")?;
            let range: Range = serde_json::from_value(range_value.clone()).ok()?;
            return Some(Location {
                uri: target_uri.to_string(),
                range,
            });
        }
        let uri = value.get("uri")?.as_str()?;
        let range: Range = serde_json::from_value(value.get("range")?.clone()).ok()?;
        Some(Location {
            uri: uri.to_string(),
            range,
        })
    }
    match result {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().filter_map(one).collect(),
        Value::Object(_) => one(result).into_iter().collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::diagnostics::Diagnostic;
    use std::time::Duration;

    #[test]
    fn test_language_for_path() {
        assert_eq!(
            LspManager::language_for_path(Path::new("main.rs")),
            Some(Language::Rust)
        );
        assert_eq!(
            LspManager::language_for_path(Path::new("Program.cs")),
            Some(Language::Csharp)
        );
        assert_eq!(LspManager::language_for_path(Path::new("note.md")), None);
        assert_eq!(LspManager::language_for_path(Path::new("noext")), None);
    }

    #[test]
    fn test_too_large_file_is_not_opened() {
        // 1MiB を超える文書は LSP を起動しない
        let mut manager = LspManager::new(LspConfig::default());
        let big = "x".repeat((MAX_LSP_FILE_BYTES + 1) as usize);
        let outcome = manager.open_document(Path::new("/tmp/big.rs"), &big, 1);
        assert_eq!(outcome, OpenOutcome::TooLarge);
        assert_eq!(manager.open_doc_count(), 0);
        assert!(!manager.is_server_running(Language::Rust));
    }

    #[test]
    fn test_missing_server_reports_without_panic() {
        // サーバーが見つからなくてもマネージャーは使える状態のまま
        let config = LspConfig {
            rust_server: "definitely-not-a-real-server-vz-test".to_string(),
            csharp_server: String::new(),
        };
        let mut manager = LspManager::new(config);
        let outcome = manager.open_document(Path::new("/tmp/main.rs"), "fn main() {}", 1);
        assert_eq!(
            outcome,
            OpenOutcome::ServerMissing("definitely-not-a-real-server-vz-test".to_string())
        );
        assert_eq!(manager.open_doc_count(), 0);
        // その後の操作でも panic しないこと
        assert!(!manager.request_definition(Path::new("/tmp/main.rs"), 0, 0));
        manager.did_save(Path::new("/tmp/main.rs"));
        manager.close_document(Path::new("/tmp/main.rs"));
        assert!(manager.poll_events().is_empty());
    }

    #[test]
    fn test_find_workspace_root() {
        // Cargo.toml のあるフォルダがルートになること
        let dir = std::env::temp_dir().join(format!("vz-lsp-root-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("src"));
        std::fs::write(dir.join("Cargo.toml"), "[package]\n").unwrap();
        let file = dir.join("src").join("main.rs");
        assert_eq!(find_workspace_root(&file, Language::Rust), dir);
        // Cargo.toml がなければファイルの親フォルダ
        let bare = std::env::temp_dir().join(format!("vz-lsp-bare-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&bare);
        let file = bare.join("main.rs");
        assert_eq!(find_workspace_root(&file, Language::Rust), bare);
        // C# は .sln のあるフォルダ
        let cs = std::env::temp_dir().join(format!("vz-lsp-cs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(cs.join("src"));
        std::fs::write(cs.join("app.sln"), "").unwrap();
        let file = cs.join("src").join("Program.cs");
        assert_eq!(find_workspace_root(&file, Language::Csharp), cs);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bare);
        let _ = std::fs::remove_dir_all(&cs);
    }

    #[test]
    fn test_parse_definition_result_shapes() {
        // 単一の Location
        let single = serde_json::json!({
            "uri": "file:///tmp/a.rs",
            "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}}
        });
        assert_eq!(parse_definition_result(&single).len(), 1);
        // Location の配列
        let array = serde_json::json!([single.clone(), single.clone()]);
        assert_eq!(parse_definition_result(&array).len(), 2);
        // LocationLink（targetUri 付き）
        let link = serde_json::json!({
            "targetUri": "file:///tmp/b.rs",
            "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
            "targetSelectionRange": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 4}}
        });
        let locs = parse_definition_result(&link);
        assert_eq!(locs.len(), 1);
        assert_eq!(locs[0].uri, "file:///tmp/b.rs");
        assert_eq!(locs[0].range.start.line, 3);
        // null・関係ない応答は空
        assert!(parse_definition_result(&serde_json::Value::Null).is_empty());
        assert!(parse_definition_result(&serde_json::json!({"capabilities": {}})).is_empty());
    }

    /// rust-analyzer との実通信テスト。`VZ_LSP_LIVE_TEST=1` のときだけ実行する。
    /// CI など rust-analyzer がない環境では何もせず通る。
    /// rust-analyzer は Cargo プロジェクト内のファイルにしか診断を出さない
    /// （単独の .rs ファイルには 60 秒待っても診断が来ないことを確認済み）ため、
    /// 最小の Cargo プロジェクトを作ってその中のファイルを開く。
    #[test]
    fn test_live_rust_analyzer_diagnostics() {
        if std::env::var("VZ_LSP_LIVE_TEST").as_deref() != Ok("1") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("vz-lsp-live-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("src"));
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"vz-lsp-live\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let path = dir.join("src").join("main.rs");
        std::fs::write(
            &path,
            "fn greet() {}\nfn main() {\n    let x: i32 = \"a\";\n    greet();\n}\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut manager = LspManager::new(LspConfig::default());
        let outcome = manager.open_document(&path, &text, 1);
        assert_eq!(outcome, OpenOutcome::Opened);
        // 型エラーの診断が来るまで待つ（最大 90 秒。初回は
        // rust-analyzer の起動とプロジェクトの読み込みに時間がかかる）
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        let mut got_error = false;
        while std::time::Instant::now() < deadline {
            for event in manager.poll_events() {
                if let LspEvent::DiagnosticsUpdated { .. } = event {
                    let (errors, _, _) = manager.diagnostic_counts(&path);
                    if errors > 0 {
                        got_error = true;
                    }
                }
            }
            if got_error {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // 診断の中身を確認する（0 始まりの 2 行目 = 表示の 3 行目）
        let diags = manager.diagnostics_for(&path);
        assert!(got_error, "型エラーの診断が届きませんでした: {diags:?}");
        assert!(
            diags.iter().any(|d: &Diagnostic| d.line() == 2),
            "診断が 2 行目（0 始まり）にありません: {diags:?}"
        );
        // 定義ジャンプも確認する。`greet();` の呼び出し（3 行目）から
        // `fn greet()` の定義（0 行目）へ移動できること
        assert!(manager.request_definition(&path, 3, 5));
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut got_definition = false;
        while std::time::Instant::now() < deadline {
            for event in manager.poll_events() {
                if let LspEvent::Definition { locations } = event {
                    got_definition = locations.iter().any(|loc| loc.range.start.line == 0);
                }
            }
            if got_definition {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(got_definition, "定義ジャンプの応答が届きませんでした");
        manager.close_document(&path);
        // こちらから閉じたときは異常終了として報告されないこと
        std::thread::sleep(Duration::from_millis(1500));
        for event in manager.poll_events() {
            assert!(
                !matches!(event, LspEvent::ServerExited { .. }),
                "正常な停止で ServerExited が届きました: {event:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
