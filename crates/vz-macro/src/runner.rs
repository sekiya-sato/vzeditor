//! マクロの実行。スクリプトは別スレッドで動かし、コマンドを呼ぶたびに本体のスレッドへ要求を送って
//! 結果を待つ。本体は `MacroRun::poll` で時間を区切って要求を処理するので、実行中も画面を描け、ESC を受け取れる。

use crate::api::{MacroHost, PendingReply, Value};
use crate::engine;
use std::cell::Cell;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 実行の上限。
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// スクリプトの命令数
    pub max_operations: u64,
    /// コマンドを呼ぶ回数
    pub max_calls: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_operations: 100_000_000,
            max_calls: 1_000_000,
        }
    }
}

/// 構文・実行のエラー（行・桁は 1 から）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroError {
    pub message: String,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

impl MacroError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: None,
            col: None,
        }
    }
}

impl fmt::Display for MacroError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.col) {
            (Some(line), Some(col)) => write!(f, "{line} 行 {col} 桁: {}", self.message),
            (Some(line), None) => write!(f, "{line} 行: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

/// 構文を確かめる。
pub fn check(script: &str) -> Result<(), MacroError> {
    engine::check(script)
}

enum Event {
    Call(&'static str, Vec<Value>),
    Print(String),
    Done(Result<(), MacroError>),
}

const STOPPED: &str = "停止しました";

/// 実行スレッドの側: 本体へ要求を送って結果を待つ。
pub(crate) struct Link {
    events: Sender<Event>,
    replies: Receiver<Result<Value, String>>,
    stop: Arc<AtomicBool>,
    calls: Cell<u64>,
    max_calls: u64,
}

impl Link {
    pub(crate) fn call(&self, id: &'static str, args: Vec<Value>) -> Result<Value, String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_owned());
        }
        let calls = self.calls.get() + 1;
        self.calls.set(calls);
        if calls > self.max_calls {
            return Err(format!(
                "コマンドの呼び出しが {} 回を超えたので停止しました（無限ループの可能性）",
                self.max_calls
            ));
        }
        self.events
            .send(Event::Call(id, args))
            .map_err(|_| STOPPED.to_owned())?;
        self.replies.recv().map_err(|_| STOPPED.to_owned())?
    }

    /// 止める指示（ESC）が出ている。
    pub(crate) fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(crate) fn print(&self, text: &str) {
        let _ = self.events.send(Event::Print(text.to_owned()));
    }
}

/// 実行中のマクロ（本体の側）。落とすと止める。
pub struct MacroRun {
    events: Receiver<Event>,
    replies: Sender<Result<Value, String>>,
    stop: Arc<AtomicBool>,
    started: Instant,
    pending: Option<PendingReply>,
}

impl MacroRun {
    /// 別スレッドで実行を始める。
    pub fn start(script: String, limits: Limits) -> Self {
        let (event_tx, events) = mpsc::channel();
        let (replies, reply_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let link = Link {
            events: event_tx.clone(),
            replies: reply_rx,
            stop: Arc::clone(&stop),
            calls: Cell::new(0),
            max_calls: limits.max_calls,
        };
        let thread_stop = Arc::clone(&stop);
        // 起動できなければ送り手が落ちるので、poll が「実行できませんでした」を返す
        let _ = std::thread::Builder::new()
            .name("vz-macro".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let result = engine::run(&script, link, &limits, thread_stop);
                let _ = event_tx.send(Event::Done(result));
            });
        Self {
            events,
            replies,
            stop,
            started: Instant::now(),
            pending: None,
        }
    }

    /// 止める（ESC）。次の命令・コマンド呼び出しで打ち切る。
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// 始めてからの時間。
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// `budget` の間だけ要求を処理する。終わったら結果を返す。
    pub fn poll(
        &mut self,
        host: &mut dyn MacroHost,
        budget: Duration,
    ) -> Option<Result<(), MacroError>> {
        if let Some(pending) = &self.pending {
            let result = if self.is_stopping() {
                Err(STOPPED.to_owned())
            } else {
                match pending.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return None,
                    Err(TryRecvError::Disconnected) => Err("処理が中断されました".to_owned()),
                }
            };
            self.pending = None;
            let _ = self.replies.send(result);
        }
        let deadline = Instant::now() + budget;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(wait) {
                Ok(Event::Call(id, args)) => {
                    let result = if self.is_stopping() {
                        Err(STOPPED.to_owned())
                    } else {
                        match host.defer(id, &args) {
                            Ok(Some(pending)) => {
                                self.pending = Some(pending);
                                return None;
                            }
                            Ok(None) => host.execute(id, &args),
                            Err(error) => Err(error),
                        }
                    };
                    let _ = self.replies.send(result);
                }
                Ok(Event::Print(text)) => host.message(&text),
                Ok(Event::Done(result)) => return Some(result),
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    return Some(Err(MacroError::new("マクロを実行できませんでした")));
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
        }
    }

    /// 終わるまで処理する（テスト・TUI 用）。`stop` が立ったら止める。
    pub fn run_to_end(
        mut self,
        host: &mut dyn MacroHost,
        stop: &AtomicBool,
    ) -> Result<(), MacroError> {
        loop {
            if stop.load(Ordering::Relaxed) {
                self.stop();
            }
            if let Some(result) = self.poll(host, Duration::from_millis(20)) {
                return result;
            }
        }
    }
}

impl Drop for MacroRun {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 呼ばれたコマンドを記録する本体。
    #[derive(Default)]
    struct Recorder {
        calls: Vec<String>,
        messages: Vec<String>,
        lines: i64,
    }

    impl MacroHost for Recorder {
        fn execute(&mut self, id: &str, args: &[Value]) -> Result<Value, String> {
            self.calls.push(format!("{id} {args:?}"));
            match id {
                "query.line_count" => Ok(Value::Int(self.lines)),
                "query.line" => Ok(Value::Str("abc".into())),
                "query.file_ext" => Ok(Value::Str("rs".into())),
                "query.open_files" => Ok(Value::List(vec!["a.rs".into(), "b.md".into()])),
                "edit.delete_line" => Err("消せません".into()),
                _ => Ok(Value::Unit),
            }
        }

        fn message(&mut self, text: &str) {
            self.messages.push(text.to_owned());
        }
    }

    fn run(script: &str, host: &mut Recorder) -> Result<(), MacroError> {
        MacroRun::start(script.to_owned(), Limits::default())
            .run_to_end(host, &AtomicBool::new(false))
    }

    #[test]
    fn test_runs_commands_in_order_with_defaults() {
        let mut host = Recorder {
            lines: 2,
            ..Recorder::default()
        };
        let script = r#"
            for i in 0..editor.line_count() {
                editor.move_home();
                editor.insert("// " + i);
                editor.move_down();
            }
            editor.goto_line(3);
            vz.execute("cursor.goto", 1, 2);
            print(editor.line().len());
        "#;
        run(script, &mut host).unwrap();
        assert_eq!(
            host.calls,
            [
                "query.line_count []",
                "cursor.home []",
                "edit.insert [Str(\"// 0\")]",
                "cursor.down [Int(1)]",
                "cursor.home []",
                "edit.insert [Str(\"// 1\")]",
                "cursor.down [Int(1)]",
                "cursor.goto [Int(3), Int(1)]",
                "cursor.goto [Int(1), Int(2)]",
                "query.line []",
            ]
        );
        assert_eq!(host.messages, ["3"]);
    }

    #[test]
    fn test_queries_work_in_conditions() {
        let mut host = Recorder::default();
        let script = r#"
            if editor.file_ext() == "rs" { print("rust"); } else { print("other"); }
            let files = editor.open_files();
            print(files.len());
            for f in files { if f.ends_with(".md") { print(f); } }
        "#;
        run(script, &mut host).unwrap();
        assert_eq!(host.messages, ["rust", "2", "b.md"]);
    }

    #[test]
    fn test_errors_have_positions() {
        let mut host = Recorder::default();
        let err = run("editor.move_home();\neditor.delete_line();", &mut host).unwrap_err();
        assert_eq!((err.line, err.message.as_str()), (Some(2), "消せません"));
        let err = run("editor.insert(1);", &mut host).unwrap_err();
        assert_eq!(err.line, Some(1));
        let err = run("vz.execute(\"no.such\");", &mut host).unwrap_err();
        assert!(err.message.contains("no.such"), "{err}");
        let err = check("editor.move_home(\n").unwrap_err();
        assert!(err.line.is_some());
        assert!(check("let a = 1; editor.move_home();").is_ok());
        // コマンドの名前は予約語と重ならない
        for spec in crate::api::COMMANDS {
            let script = format!("editor.{}();", spec.method);
            assert!(check(&script).is_ok(), "{}", spec.method);
        }
        // eval とモジュールの読み込みは使えない
        assert!(check("eval(\"1\")").is_err());
        assert!(check("import \"x\" as y;").is_err());
    }

    #[test]
    fn test_infinite_loop_stops_by_limits_and_stop_flag() {
        let mut host = Recorder::default();
        let limits = Limits {
            max_operations: 100_000,
            max_calls: 50,
        };
        let err = MacroRun::start("loop {}".into(), limits)
            .run_to_end(&mut host, &AtomicBool::new(false))
            .unwrap_err();
        assert!(err.message.contains("無限ループ"), "{err}");
        let err = MacroRun::start("loop { editor.move_down(); }".into(), limits)
            .run_to_end(&mut host, &AtomicBool::new(false))
            .unwrap_err();
        assert!(err.message.contains("50 回"), "{err}");
        // 上限が大きくても、停止フラグ（ESC）で止まる
        let err = MacroRun::start("loop {}".into(), Limits::default())
            .run_to_end(&mut host, &AtomicBool::new(true))
            .unwrap_err();
        assert_eq!(err.message, "ESC で停止しました");
    }
}
