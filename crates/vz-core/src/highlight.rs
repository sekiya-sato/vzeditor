//! エディター用の構文解析。色と描画は vz-ui が担当する。

use crate::buffer::TextBuffer;
use std::{
    collections::BTreeMap,
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, OnceLock,
    },
    time::{Duration, Instant},
};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxDefinition, SyntaxSet};

const CHECKPOINT_INTERVAL: usize = 128;
const MAX_CACHED_ROWS: usize = 1024;
const BACKGROUND_BATCH_LINES: usize = 4096;
const BACKGROUND_BATCH_BYTES: usize = 256 * 1024;
const PREFETCH_IDLE: Duration = Duration::from_millis(180);
const PREFETCH_ROWS: usize = 2048;
const PREFETCH_BATCH_LINES: usize = CHECKPOINT_INTERVAL;
const PREFETCH_BATCH_BYTES: usize = 16 * 1024;

/// ワーカーが結果を返したときに呼ぶ関数（UI に再描画を頼む）。
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HighlightKind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HighlightSpan {
    pub bytes: Range<usize>,
    pub kind: HighlightKind,
}

fn syntax_extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?;
    [
        ("rs", "rs"),
        ("cs", "cs"),
        ("md", "md"),
        ("markdown", "md"),
        ("json", "json"),
        ("toml", "toml"),
        ("yaml", "yaml"),
        ("yml", "yaml"),
        ("sql", "sql"),
        ("py", "py"),
        ("pyw", "py"),
        ("xml", "xml"),
        ("xaml", "xml"),
        ("csproj", "xml"),
        ("props", "xml"),
        ("targets", "xml"),
    ]
    .into_iter()
    .find(|(supported, _)| ext.eq_ignore_ascii_case(supported))
    .map(|(_, syntax)| syntax)
}

/// Markdown のコードブロックの言語名（```` ```rust ```` など）に対応する構文。対応しなければ None。
pub fn code_syntax(lang: &str) -> Option<&'static str> {
    let name = lang
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{'))
        .next()?;
    [
        ("rust", "rs"),
        ("rs", "rs"),
        ("csharp", "cs"),
        ("cs", "cs"),
        ("c#", "cs"),
        ("json", "json"),
        ("jsonc", "json"),
        ("toml", "toml"),
        ("markdown", "md"),
        ("md", "md"),
        ("yaml", "yaml"),
        ("yml", "yaml"),
        ("sql", "sql"),
        ("python", "py"),
        ("py", "py"),
        ("xml", "xml"),
        ("xaml", "xml"),
    ]
    .into_iter()
    .find(|(alias, _)| name.eq_ignore_ascii_case(alias))
    .map(|(_, syntax)| syntax)
}

/// 短いコードをその場で解析する。`syntax` は [`code_syntax`] の結果、範囲は `code` の
/// 先頭からのバイト位置。解析エラーが起きた行以降は色を付けない。
pub fn highlight_code(syntax: &str, code: &str) -> Vec<HighlightSpan> {
    let grammar = grammar();
    let Some(mut parser) = Parser::new(syntax, grammar) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut start = 0;
    for line in code.split('\n') {
        let Some(spans) = parser.line(line, grammar, true) else {
            break;
        };
        out.extend(spans.into_iter().map(|span| HighlightSpan {
            bytes: start + span.bytes.start..start + span.bytes.end,
            kind: span.kind,
        }));
        start += line.len() + 1;
    }
    out
}

struct Grammar {
    syntaxes: SyntaxSet,
    scopes: Vec<(Scope, HighlightKind)>,
    xml_scopes: Vec<(Scope, HighlightKind)>,
    operator: Scope,
}

impl Grammar {
    fn load() -> Self {
        let toml = SyntaxDefinition::load_from_str(
            include_str!("highlight/toml.sublime-syntax"),
            false,
            None,
        )
        .expect("bundled TOML syntax");
        let mut builder = SyntaxSet::load_defaults_nonewlines().into_builder();
        builder.add(toml);
        use HighlightKind::*;
        let scopes: Vec<_> = [
            ("comment", Comment),
            ("string", String),
            ("markup.raw", String),
            ("keyword", Keyword),
            ("storage", Keyword),
            ("constant.language", Keyword),
            ("markup.heading", Keyword),
            ("constant.numeric", Number),
            ("entity.name.type", Type),
            ("support.type", Type),
        ]
        .into_iter()
        .map(|(scope, kind)| (Scope::new(scope).expect("built-in scope"), kind))
        .collect();
        let mut xml_scopes = scopes.clone();
        xml_scopes.extend([
            (
                Scope::new("entity.name.tag").expect("built-in scope"),
                Keyword,
            ),
            (
                Scope::new("entity.other.attribute-name").expect("built-in scope"),
                Type,
            ),
        ]);
        Self {
            syntaxes: builder.build(),
            scopes,
            xml_scopes,
            operator: Scope::new("keyword.operator").expect("built-in scope"),
        }
    }

    fn kind(&self, stack: &ScopeStack, colors: &[(Scope, HighlightKind)]) -> Option<HighlightKind> {
        let stack = stack.as_slice();
        colors
            .iter()
            .find(|(prefix, kind)| {
                stack.iter().any(|scope| {
                    prefix.is_prefix_of(*scope)
                        && (*kind != HighlightKind::Keyword || !self.operator.is_prefix_of(*scope))
                })
            })
            .map(|(_, kind)| *kind)
    }
}

#[derive(Clone)]
struct Parser {
    state: ParseState,
    scopes: ScopeStack,
    colors: &'static [(Scope, HighlightKind)],
}

impl Parser {
    fn new(extension: &str, grammar: &'static Grammar) -> Option<Self> {
        let syntax = grammar.syntaxes.find_syntax_by_extension(extension)?;
        let colors = if extension == "xml" {
            &grammar.xml_scopes
        } else {
            &grammar.scopes
        };
        Some(Self {
            state: ParseState::new(syntax),
            scopes: ScopeStack::new(),
            colors,
        })
    }

    fn line(
        &mut self,
        line: &str,
        grammar: &Grammar,
        colorize: bool,
    ) -> Option<Vec<HighlightSpan>> {
        let ops = self.state.parse_line(line, &grammar.syntaxes).ok()?;
        let mut spans: Vec<HighlightSpan> = Vec::new();
        let mut start = 0;
        for (end, op) in ops {
            let end = end.min(line.len());
            if colorize && start < end {
                self.push_span(&mut spans, start..end, grammar);
            }
            start = end;
            self.scopes.apply(&op).ok()?;
        }
        if colorize && start < line.len() {
            self.push_span(&mut spans, start..line.len(), grammar);
        }
        Some(spans)
    }

    fn push_span(&self, spans: &mut Vec<HighlightSpan>, bytes: Range<usize>, grammar: &Grammar) {
        let Some(kind) = grammar.kind(&self.scopes, self.colors) else {
            return;
        };
        if let Some(last) = spans.last_mut() {
            if last.kind == kind && last.bytes.end == bytes.start {
                last.bytes.end = bytes.end;
                return;
            }
        }
        spans.push(HighlightSpan { bytes, kind });
    }
}

enum Work {
    Locate {
        first: usize,
        changed: Option<usize>,
    },
    Parse {
        lines: Vec<String>,
        first_visible: usize,
    },
}

enum Progress {
    Located {
        row: usize,
        checkpoint: usize,
    },
    Parsed {
        next: Option<usize>,
        checkpoint: usize,
        rows: Vec<(usize, Vec<HighlightSpan>)>,
        failed_at: Option<usize>,
    },
}

struct Worker {
    requests: mpsc::Sender<Work>,
    progress: mpsc::Receiver<Progress>,
    waiting: bool,
    changed: Option<usize>,
    next: Option<usize>,
    checkpoint: usize,
    interrupted: Arc<AtomicBool>,
}

impl Worker {
    fn new(extension: &'static str, wake: Option<Waker>) -> Self {
        let (requests, receive) = mpsc::channel();
        let (send, progress) = mpsc::channel();
        let interrupted = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&interrupted);
        std::thread::spawn(move || parse_document(extension, receive, send, wake, stop));
        Self {
            requests,
            progress,
            waiting: false,
            changed: None,
            next: None,
            checkpoint: 0,
            interrupted,
        }
    }

    fn request(&mut self, work: Work) -> bool {
        self.interrupted.store(false, Ordering::Relaxed);
        self.waiting = self.requests.send(work).is_ok();
        self.waiting
    }

    fn frontier(&self) -> usize {
        let known = self.next.unwrap_or(0).max(self.checkpoint);
        self.changed.map_or(known, |changed| known.min(changed))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.interrupted.store(true, Ordering::Relaxed);
    }
}

/// 構文定義（最初に使うときに読み込む）
fn grammar() -> &'static Grammar {
    static GRAMMAR: OnceLock<Grammar> = OnceLock::new();
    GRAMMAR.get_or_init(Grammar::load)
}

// Oniguruma のパース状態はスレッド間を移動できない。文書ごとに同じワーカーで使い続ける。
fn parse_document(
    extension: &str,
    requests: mpsc::Receiver<Work>,
    progress: mpsc::Sender<Progress>,
    wake: Option<Waker>,
    interrupted: Arc<AtomicBool>,
) {
    // 結果を返したとき・終了したときに UI を起こす（終了は切断として検知させる）
    let wake = || {
        if let Some(wake) = &wake {
            wake();
        }
    };
    let grammar = grammar();
    let Some(parser) = Parser::new(extension, grammar) else {
        drop(progress);
        wake();
        return;
    };
    let mut checkpoints = vec![parser];
    let mut cursor: Option<(usize, Parser)> = None;
    while let Ok(work) = requests.recv() {
        let out = match work {
            Work::Locate { first, changed } => {
                if let Some(changed) = changed {
                    checkpoints.truncate(changed / CHECKPOINT_INTERVAL + 1);
                    if cursor.as_ref().is_some_and(|(row, _)| *row > changed) {
                        cursor = None;
                    }
                }
                let checkpoint = (first / CHECKPOINT_INTERVAL).min(checkpoints.len() - 1);
                let row = checkpoint * CHECKPOINT_INTERVAL;
                let located = cursor
                    .take()
                    .filter(|(next, _)| (row..=first).contains(next))
                    .unwrap_or_else(|| (row, checkpoints[checkpoint].clone()));
                let out = Progress::Located {
                    row: located.0,
                    checkpoint: (checkpoints.len() - 1) * CHECKPOINT_INTERVAL,
                };
                cursor = Some(located);
                out
            }
            Work::Parse {
                lines,
                first_visible,
            } => {
                let Some((mut row, mut parser)) = cursor.take() else {
                    break;
                };
                let mut rows = Vec::new();
                let mut failed_at = None;
                for line in &lines {
                    if interrupted.load(Ordering::Relaxed) {
                        break;
                    }
                    let colorize = row >= first_visible;
                    let Some(spans) = parser.line(line, grammar, colorize) else {
                        failed_at = Some(row);
                        break;
                    };
                    if colorize {
                        rows.push((row, spans));
                    }
                    row += 1;
                    if row == checkpoints.len() * CHECKPOINT_INTERVAL {
                        checkpoints.push(parser.clone());
                    }
                }
                if failed_at.is_none() {
                    cursor = Some((row, parser));
                }
                Progress::Parsed {
                    next: cursor.as_ref().map(|(row, _)| *row),
                    checkpoint: (checkpoints.len() - 1) * CHECKPOINT_INTERVAL,
                    rows,
                    failed_at,
                }
            }
        };
        if progress.send(out).is_err() {
            break;
        }
        wake();
    }
    drop(progress);
    wake();
}

pub enum HighlightUpdate {
    Idle,
    Working,
    PrefetchAfter(Duration),
}

struct Viewport {
    rows: Range<usize>,
    revision: u64,
    idle_at: Instant,
}

/// 構文状態は一定間隔、着色結果は表示対象になった行だけを保存する。
#[derive(Default)]
pub struct HighlightCache {
    extension: Option<&'static str>,
    revision: u64,
    rows: BTreeMap<usize, Vec<HighlightSpan>>,
    blocked_at: Option<usize>,
    worker: Option<Worker>,
    wake: Option<Waker>,
    viewport: Option<Viewport>,
}

impl HighlightCache {
    /// ワーカーが結果を返したときに呼ぶ関数を設定する（未設定なら呼び出し側が定期的に
    /// `advance` する）。設定済みなら何もしない。
    pub fn set_waker_once(&mut self, wake: impl FnOnce() -> Waker) {
        if self.wake.is_none() {
            self.wake = Some(wake());
        }
    }

    pub fn spans(&self, row: usize) -> &[HighlightSpan] {
        self.rows.get(&row).map_or(&[], Vec::as_slice)
    }

    /// バッファの小さな範囲をワーカーに渡す。未完了なら次の描画で進捗を取り込む。
    pub fn advance(&mut self, buffer: &TextBuffer, visible: Range<usize>) -> bool {
        self.advance_inner(buffer, visible, None)
    }

    /// 表示範囲を優先し、操作が落ち着いてから少し先の構文状態を準備する。
    pub fn advance_frame(
        &mut self,
        buffer: &TextBuffer,
        visible: Range<usize>,
        activity: bool,
    ) -> HighlightUpdate {
        self.advance_frame_at(buffer, visible, activity, Instant::now())
    }

    fn advance_frame_at(
        &mut self,
        buffer: &TextBuffer,
        visible: Range<usize>,
        activity: bool,
        now: Instant,
    ) -> HighlightUpdate {
        let previous = self.viewport.take();
        let unchanged = previous
            .as_ref()
            .filter(|view| view.rows == visible && view.revision == buffer.revision);
        if let Some(worker) = self.worker.as_ref().filter(|_| unchanged.is_none()) {
            worker.interrupted.store(true, Ordering::Relaxed);
        }
        let idle_at = unchanged
            .filter(|_| !activity)
            .map_or(now + PREFETCH_IDLE, |view| view.idle_at);
        let target = visible
            .end
            .saturating_add(PREFETCH_ROWS)
            .min(buffer.text_lines().len());
        let prefetch = (now >= idle_at).then_some(target);
        let working = self.advance_inner(buffer, visible.clone(), prefetch);
        self.viewport = Some(Viewport {
            rows: visible,
            revision: buffer.revision,
            idle_at,
        });

        if working {
            HighlightUpdate::Working
        } else if now < idle_at
            && self.worker.as_ref().is_some_and(|worker| {
                worker.frontier()
                    < self
                        .blocked_at
                        .map_or(target, |blocked| target.min(blocked))
            })
        {
            HighlightUpdate::PrefetchAfter(idle_at - now)
        } else {
            HighlightUpdate::Idle
        }
    }

    fn advance_inner(
        &mut self,
        buffer: &TextBuffer,
        visible: Range<usize>,
        prefetch_end: Option<usize>,
    ) -> bool {
        let extension = (!buffer.is_huge())
            .then(|| buffer.file_path.as_deref().and_then(syntax_extension))
            .flatten();
        if self.extension != extension {
            *self = Self {
                extension,
                revision: buffer.revision,
                wake: self.wake.take(),
                ..Self::default()
            };
        }
        let Some(extension) = extension else {
            return false;
        };
        let lines = buffer.text_lines();
        let end = visible.end.min(lines.len());
        if visible.start >= end {
            return false;
        }
        let wake = &self.wake;
        let worker = self
            .worker
            .get_or_insert_with(|| Worker::new(extension, wake.clone()));
        if let Some(first) = buffer.first_changed_line(self.revision) {
            self.revision = buffer.revision;
            self.rows.split_off(&first);
            worker.changed = Some(worker.changed.map_or(first, |pending| first.min(pending)));
            if self.blocked_at.is_some_and(|row| first <= row) {
                self.blocked_at = None;
            }
        }

        if worker.waiting {
            let progress = match worker.progress.try_recv() {
                Ok(progress) => progress,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            };
            worker.waiting = false;
            match progress {
                Progress::Located { row, checkpoint } => {
                    worker.next = Some(row);
                    worker.checkpoint = checkpoint;
                }
                Progress::Parsed {
                    next,
                    checkpoint,
                    rows,
                    failed_at,
                } => {
                    worker.next = next;
                    worker.checkpoint = checkpoint;
                    let valid = |row| worker.changed.is_none_or(|first| row < first);
                    self.rows
                        .extend(rows.into_iter().filter(|(row, _)| valid(*row)));
                    self.blocked_at = failed_at.filter(|row| valid(*row));
                }
            }
        }

        let limit = |end: usize| self.blocked_at.map_or(end, |blocked| end.min(blocked));
        let end = limit(end);
        let missing = (visible.start..end).find(|row| !self.rows.contains_key(row));
        let (first, end, first_visible, max_lines, max_bytes) = if let Some(first) = missing {
            (
                first,
                end,
                first,
                BACKGROUND_BATCH_LINES,
                BACKGROUND_BATCH_BYTES,
            )
        } else {
            let Some(end) = prefetch_end.map(limit) else {
                return false;
            };
            let frontier = worker.frontier();
            if frontier >= end {
                return false;
            }
            (
                frontier,
                end,
                end,
                PREFETCH_BATCH_LINES,
                PREFETCH_BATCH_BYTES,
            )
        };
        if self.rows.len() > MAX_CACHED_ROWS.max(visible.len().saturating_mul(2)) {
            self.rows.retain(|row, _| visible.contains(row));
        }
        let checkpoint = (first / CHECKPOINT_INTERVAL * CHECKPOINT_INTERVAL).min(worker.checkpoint);
        if let Some(start) = worker
            .next
            .filter(|start| worker.changed.is_none() && (checkpoint..=first).contains(start))
        {
            let mut bytes = 0;
            let lines = lines[start..end]
                .iter()
                .take(max_lines)
                .enumerate()
                .take_while(|(i, line)| {
                    bytes += line.len();
                    *i == 0 || bytes <= max_bytes
                })
                .map(|(_, line)| line.clone())
                .collect();
            worker.request(Work::Parse {
                lines,
                first_visible,
            })
        } else {
            let changed = worker.changed.take();
            worker.request(Work::Locate { first, changed })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn finish(cache: &mut HighlightCache, buffer: &TextBuffer, visible: Range<usize>) {
        while cache.advance(buffer, visible.clone()) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn code_block_is_highlighted_across_lines() {
        assert_eq!(code_syntax("Rust,ignore"), Some("rs"));
        assert_eq!(code_syntax("C#"), Some("cs"));
        assert_eq!(code_syntax("json title=a"), Some("json"));
        assert_eq!(code_syntax("mermaid"), None);
        assert_eq!(code_syntax(""), None);

        let code = "/* 一\n二 */ fn a() {}";
        let spans = highlight_code("rs", code);
        let text = |kind| -> Vec<&str> {
            spans
                .iter()
                .filter(|s| s.kind == kind)
                .map(|s| &code[s.bytes.clone()])
                .collect()
        };
        assert_eq!(text(HighlightKind::Comment), ["/* 一", "二 */"]);
        assert!(text(HighlightKind::Keyword).contains(&"fn"));
    }

    #[test]
    fn added_markdown_languages_colorize_code_blocks() {
        for (lang, syntax, text, word, kind) in [
            (
                "YAML",
                "yaml",
                "name: value # 日本語",
                "# 日本語",
                HighlightKind::Comment,
            ),
            ("yml", "yaml", "count: 42", "42", HighlightKind::Number),
            ("sql", "sql", "SELECT 42;", "SELECT", HighlightKind::Keyword),
            (
                "Python",
                "py",
                "def example():",
                "def",
                HighlightKind::Keyword,
            ),
            ("py", "py", "# 日本語", "# 日本語", HighlightKind::Comment),
            ("xml", "xml", "<Item />", "Item", HighlightKind::Keyword),
            (
                "xaml",
                "xml",
                "<TextBlock Label=\"猫\" />",
                "Label",
                HighlightKind::Type,
            ),
        ] {
            assert_eq!(code_syntax(lang), Some(syntax));
            let offset = text.find(word).unwrap();
            assert!(
                highlight_code(syntax, text).iter().any(|span| {
                    span.kind == kind
                        && span.bytes.start <= offset
                        && span.bytes.end >= offset + word.len()
                }),
                "{lang}: {word}"
            );
        }
    }

    /// 待ちの間は、ワーカーが結果を返すたびに waker が呼ばれ、それを待って進めれば完了する
    #[test]
    fn waker_is_called_whenever_the_worker_replies() {
        let text = "fn main() {\n    let s = \"猫\";\n}\n".repeat(300);
        let mut buffer = TextBuffer::from_text(&text);
        buffer.file_path = Some("demo.rs".into());
        let (send, woken) = mpsc::channel();
        let send = std::sync::Mutex::new(send);
        let mut cache = HighlightCache::default();
        cache.set_waker_once(|| {
            Arc::new(move || {
                let _ = send.lock().map(|s| s.send(()));
            })
        });
        let visible = 800..860;
        let mut rounds = 0;
        while cache.advance(&buffer, visible.clone()) {
            woken
                .recv_timeout(Duration::from_secs(30))
                .expect("ワーカーが返したのに起こされない");
            rounds += 1;
        }
        assert!(rounds >= 2);
        assert!(cache
            .spans(802)
            .iter()
            .any(|s| s.kind == HighlightKind::String));
    }

    #[test]
    fn supported_extensions_colorize_unicode_with_byte_ranges() {
        for (file, text, word, kind) in [
            (
                "demo.RS",
                "let x = \"猫\";",
                "\"猫\"",
                HighlightKind::String,
            ),
            (
                "demo.cs",
                "public class Demo {}",
                "public",
                HighlightKind::Keyword,
            ),
            (
                "demo.markdown",
                "# 見出し",
                "見出し",
                HighlightKind::Keyword,
            ),
            ("demo.json", "{\"猫\": 42}", "42", HighlightKind::Number),
            ("demo.toml", "key = true", "key", HighlightKind::Type),
            (
                "demo.YAML",
                "name: value # 猫",
                "# 猫",
                HighlightKind::Comment,
            ),
            ("demo.yml", "count: 42", "42", HighlightKind::Number),
            ("demo.sql", "SELECT 42;", "SELECT", HighlightKind::Keyword),
            ("demo.py", "def example():", "def", HighlightKind::Keyword),
            ("demo.pyw", "# 猫", "# 猫", HighlightKind::Comment),
            ("demo.xml", "<Item />", "Item", HighlightKind::Keyword),
            (
                "demo.xaml",
                "<TextBlock Text=\"猫\" />",
                "\"猫\"",
                HighlightKind::String,
            ),
            (
                "demo.csproj",
                "<Project Sdk=\"demo\">",
                "Sdk",
                HighlightKind::Type,
            ),
            (
                "demo.props",
                "<PropertyGroup />",
                "PropertyGroup",
                HighlightKind::Keyword,
            ),
            (
                "demo.targets",
                "<Target Name=\"Build\" />",
                "Name",
                HighlightKind::Type,
            ),
        ] {
            let mut buffer = TextBuffer::from_text(text);
            buffer.file_path = Some(file.into());
            let mut cache = HighlightCache::default();
            finish(&mut cache, &buffer, 0..1);
            let offset = text.find(word).unwrap();
            assert!(
                cache.spans(0).iter().any(|span| {
                    span.kind == kind
                        && span.bytes.start <= offset
                        && span.bytes.end >= offset + word.len()
                }),
                "{file}: {:?}",
                cache.spans(0)
            );
            buffer.file_path = Some("demo.txt".into());
            assert!(!cache.advance(&buffer, 0..1));
            assert!(cache.spans(0).is_empty());
        }
    }

    #[test]
    fn distant_view_is_incremental_and_edit_and_undo_refresh_multiline_state() {
        let mut lines = vec!["let x = 12;".to_owned(); 900];
        lines[0] = "/*".into();
        let mut buffer = TextBuffer::from_lines(lines);
        buffer.file_path = Some("demo.rs".into());
        let mut cache = HighlightCache::default();
        assert!(cache.advance(&buffer, 899..900));
        assert!(cache.spans(899).is_empty());
        finish(&mut cache, &buffer, 899..900);
        assert_eq!(cache.spans(899)[0].kind, HighlightKind::Comment);
        assert!(!cache.rows.contains_key(&0));

        buffer.set_cursor(0, 2);
        buffer.insert_text(" */");
        assert!(cache.advance(&buffer, 899..900));
        assert!(cache.spans(899).is_empty());
        finish(&mut cache, &buffer, 899..900);
        assert_eq!(cache.spans(899)[0].kind, HighlightKind::Keyword);

        assert!(buffer.undo());
        finish(&mut cache, &buffer, 899..900);
        assert_eq!(cache.spans(899)[0].kind, HighlightKind::Comment);
        finish(&mut cache, &buffer, 128..129);
        assert_eq!(cache.spans(128)[0].kind, HighlightKind::Comment);
    }

    #[test]
    fn prefetch_waits_for_idle_and_an_edit_invalidates_pending_checkpoints() {
        let mut lines = vec!["let value = 42;".to_owned(); PREFETCH_ROWS + 300];
        lines[0] = "/*".into();
        let mut buffer = TextBuffer::from_lines(lines);
        buffer.file_path = Some("demo.rs".into());
        let (send, wake) = mpsc::channel();
        let mut cache = HighlightCache::default();
        cache.set_waker_once(|| {
            Arc::new(move || {
                let _ = send.send(());
            })
        });
        let initial = Instant::now();
        while matches!(
            cache.advance_frame_at(&buffer, 0..2, false, initial),
            HighlightUpdate::Working
        ) {
            wake.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let busy_at = initial + PREFETCH_IDLE;
        assert!(
            matches!(cache.advance_frame_at(&buffer, 0..2, true, busy_at), HighlightUpdate::PrefetchAfter(delay) if delay == PREFETCH_IDLE)
        );
        assert_eq!(cache.worker.as_ref().unwrap().checkpoint, 0);

        let idle_at = busy_at + PREFETCH_IDLE;
        while matches!(
            cache.advance_frame_at(&buffer, 0..2, false, idle_at),
            HighlightUpdate::Working
        ) {
            wake.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert!(cache.worker.as_ref().unwrap().checkpoint >= PREFETCH_ROWS);
        assert!(cache.spans(PREFETCH_ROWS - 1).is_empty());
        let distant = PREFETCH_ROWS - 1..PREFETCH_ROWS;
        assert!(matches!(
            cache.advance_frame_at(&buffer, distant.clone(), false, idle_at),
            HighlightUpdate::Working
        ));
        // 古い版の検索範囲が処理中に、先頭のコメントを閉じる。
        buffer.set_cursor(0, 2);
        buffer.insert_text(" */");
        while matches!(
            cache.advance_frame_at(&buffer, distant.clone(), true, idle_at),
            HighlightUpdate::Working
        ) {
            wake.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(cache.spans(distant.start)[0].kind, HighlightKind::Keyword);
        assert!(buffer.undo());
        finish(&mut cache, &buffer, distant.clone());
        assert_eq!(cache.spans(distant.start)[0].kind, HighlightKind::Comment);
        assert!(buffer.redo());
        finish(&mut cache, &buffer, distant.clone());
        assert_eq!(cache.spans(distant.start)[0].kind, HighlightKind::Keyword);
    }

    #[test]
    fn reference_highlight_spans() {
        // 切り替え前の fancy-regex で確認した色と UTF-8 のバイト範囲。
        let expected = [
            "Comment@0..6 | Comment@0..9 | Keyword@0..3 String@8..16 | Keyword@0..3 Number@8..10",
            "Comment@0..6 | Comment@0..9 | Keyword@0..6 Keyword@7..13 String@18..24 | Keyword@0..3 Number@8..10",
            "Keyword@0..5 | String@0..7 | String@0..14 | String@0..3",
            " | String@2..7 Keyword@9..13 | String@2..7 Number@9..13 | ",
            "Type@0..5 String@8..14 | String@0..3 | String@0..3 | Type@0..1 Number@4..8",
        ];
        for ((file, text), expected) in [
            ("demo.rs", "/* 猫\n続き */\nlet s = r#\"犬\"#;\nlet n = 42;"),
            (
                "demo.cs",
                "/* 猫\n続き */\npublic string s = @\"犬\";\nint n = 42;",
            ),
            ("demo.md", "# 猫\n```rust\nlet s = \"犬\";\n```"),
            ("demo.json", "{\n  \"猫\": true,\n  \"犬\": -2.5\n}"),
            ("demo.toml", "value = \"\"\"猫\n犬\n\"\"\"\nn = -1.5"),
        ]
        .into_iter()
        .zip(expected)
        {
            let mut buffer = TextBuffer::from_text(text);
            buffer.file_path = Some(file.into());
            let mut cache = HighlightCache::default();
            finish(&mut cache, &buffer, 0..buffer.line_count());
            let spans: Vec<_> = (0..buffer.line_count())
                .map(|row| {
                    cache
                        .spans(row)
                        .iter()
                        .map(|span| {
                            format!("{:?}@{}..{}", span.kind, span.bytes.start, span.bytes.end)
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            assert_eq!(spans.join(" | "), expected, "{file}");
        }
    }

    #[test]
    fn huge_mode_bypasses_highlighting_even_for_a_supported_extension() {
        let dir = std::env::temp_dir().join(format!("vz-highlight-huge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("huge.rs");
        std::fs::write(&path, "let x = 42;\n").unwrap();
        let mut buffer = TextBuffer::open_huge(&path).unwrap();
        buffer.huge_mut().unwrap().wait_index();
        let mut cache = HighlightCache::default();
        assert!(!cache.advance(&buffer, 0..1));
        assert!(cache.spans(0).is_empty());
        drop(buffer);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn toml_multiline_string_ends_and_numbers_are_not_keys() {
        let mut buffer = TextBuffer::from_text("value = \"\"\"start\n猫\n\"\"\"\nval = -1.5");
        buffer.file_path = Some("example.toml".into());
        let mut cache = HighlightCache::default();
        finish(&mut cache, &buffer, 1..4);
        assert_eq!(cache.spans(1)[0].kind, HighlightKind::String);
        assert_eq!(cache.spans(2)[0].kind, HighlightKind::String);
        assert_eq!(cache.spans(3)[1].kind, HighlightKind::Number);
        assert_eq!(cache.spans(3)[1].bytes, 6..10);
    }

    #[test]
    fn late_edits_keep_the_prefix_and_invalidate_state_from_long_lines() {
        let mut lines = vec!["let x = 12;".to_owned(); 320];
        lines[300] = format!("/*{}", "x".repeat(16 * 1024));
        let mut buffer = TextBuffer::from_lines(lines);
        buffer.file_path = Some("demo.rs".into());
        let mut cache = HighlightCache::default();
        finish(&mut cache, &buffer, 299..302);
        assert_eq!(cache.spans(299)[0].kind, HighlightKind::Keyword);
        assert_eq!(cache.spans(301)[0].kind, HighlightKind::Comment);

        buffer.select_range((300, 0), (300, 16 * 1024 + 2));
        buffer.insert_text("let value = 0;");
        finish(&mut cache, &buffer, 301..302);
        assert_eq!(cache.spans(299)[0].kind, HighlightKind::Keyword);
        assert_eq!(cache.spans(301)[0].kind, HighlightKind::Keyword);
    }
}
