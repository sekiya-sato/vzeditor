//! 検索・置換・Grep・指定行ジャンプの操作とダイアログ。

use super::*;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};
use vz_core::grep::{self, GrepOptions, GrepOutput, GrepResults};
use vz_core::search::{
    LineCounter, MatchIndex, MultilineHighlights, SearchOptions, SearchPattern, TextRange,
};

pub(super) const HISTORY_HINT: &str = "入力欄を空にして ↑ で履歴を表示し、↓ で空欄まで戻ります";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchDialog {
    Find,
    Replace,
    Grep,
    Jump,
}

impl SearchDialog {
    fn title(self) -> &'static str {
        match self {
            Self::Find => "検索",
            Self::Replace => "置換",
            Self::Grep => "Grep",
            Self::Jump => "指定行へジャンプ",
        }
    }
}

enum DialogAction {
    Find(bool),
    Mark,
    Replace,
    ReplaceAll,
    Grep,
    OpenHit(usize),
    Jump,
    Close,
}

struct GrepJob {
    receiver: Receiver<std::io::Result<GrepResults>>,
    cancelled: Arc<AtomicBool>,
}

struct HighlightJob {
    tab_id: usize,
    revision: u64,
    cancelled: Arc<AtomicBool>,
    state: HighlightState,
}

enum HighlightState {
    Waiting(std::time::Instant),
    Running(Receiver<Option<MultilineHighlights>>),
    Done(Option<MultilineHighlights>),
}

impl Drop for HighlightJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Drop for GrepJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// 行単位の検索の件数。描画のたびに少しずつ数える。
struct CountJob {
    tab_id: usize,
    revision: u64,
    counter: LineCounter,
    done: bool,
    /// 編集の直後に数え終わらなければ、編集が落ち着くこの時刻まで続きを待つ
    resume_at: Option<Instant>,
}

/// 選択中の一致が何件目か。選択か本文が変わったときだけ求め直す。
#[derive(PartialEq)]
struct HitPosition {
    tab_id: usize,
    revision: u64,
    selection: Option<TextRange>,
    number: Option<usize>,
}

/// 置換ダイアログを開いたときの選択範囲。検索や 1 件ずつの置換で選択が動いても、
/// 「すべて置換」の対象として残す。
struct ReplaceScope {
    tab_id: usize,
    revision: u64,
    range: TextRange,
}

impl ReplaceScope {
    fn is_current(&self, slot: &BufferSlot) -> bool {
        self.tab_id == slot.tab_id && self.revision == slot.buffer.revision
    }

    /// `hit` を置き換えて終端が `new_end` になった分だけ、範囲の端を動かす。
    fn shift(&mut self, hit: TextRange, new_end: TextPos) {
        let (start, end) = hit;
        let moved = |pos: TextPos| {
            if pos < end {
                new_end
            } else if pos.0 == end.0 {
                (new_end.0, new_end.1 + pos.1 - end.1)
            } else {
                (pos.0 - end.0 + new_end.0, pos.1)
            }
        };
        if self.range.0 > start {
            self.range.0 = moved(self.range.0);
        }
        if self.range.1 > start || self.range.1 == end {
            self.range.1 = moved(self.range.1);
        }
    }

    /// 「3〜10行」のような表示（行頭で終わる選択は、その行を含めない）。
    fn label(&self) -> String {
        let (start, end) = self.range;
        let last = if end.1 == 0 && end.0 > start.0 {
            end.0 - 1
        } else {
            end.0
        };
        if last == start.0 {
            format!("{}行", start.0 + 1)
        } else {
            format!("{}〜{}行", start.0 + 1, last + 1)
        }
    }
}

/// `range` が検索条件にちょうど一致する範囲か。
fn is_hit(pattern: &SearchPattern, buf: &TextBuffer, (start, end): TextRange) -> bool {
    if pattern.is_multiline() {
        pattern
            .replacement_for_range(buf, (start, end), "")
            .is_some()
    } else {
        start.0 == end.0
            && pattern
                .replacement_for(&buf.line(start.0), start.1, end.1, "")
                .is_some()
    }
}

#[derive(Default)]
struct InputHistory {
    entries: Vec<String>,
    position: Option<usize>,
}

impl InputHistory {
    fn step(&mut self, value: &mut String, key: Key) -> bool {
        self.position = match (key, self.position) {
            (Key::ArrowUp, None) if value.is_empty() && !self.entries.is_empty() => Some(0),
            (Key::ArrowUp, Some(index)) => Some((index + 1).min(self.entries.len() - 1)),
            (Key::ArrowDown, Some(index)) => index.checked_sub(1),
            _ => return false,
        };
        value.clear();
        if let Some(index) = self.position {
            value.push_str(&self.entries[index]);
        }
        true
    }
}

pub(super) struct SearchState {
    dialog: Option<SearchDialog>,
    focus: bool,
    message: String,
    pub(super) query: String,
    query_history: InputHistory,
    pub(super) options: SearchOptions,
    wrap: bool,
    show_miss: bool,
    auto_close: bool,
    replace: String,
    replace_history: InputHistory,
    clipboard: bool,
    selection_only: bool,
    replace_scope: Option<ReplaceScope>,
    root: String,
    root_history: InputHistory,
    recursive: bool,
    include: String,
    exclude_files: String,
    exclude_dirs: String,
    output: GrepOutput,
    first_only: bool,
    grep_job: Option<GrepJob>,
    results: Option<GrepResults>,
    line: String,
    display_row: bool,
    /// 最後に実行した検索の条件。一致箇所を画面でハイライトする。
    highlight: Option<SearchPattern>,
    /// `highlight` を作った入力（ダイアログで条件を変えた後は件数を出さない）
    highlight_input: (String, SearchOptions),
    multiline_job: Option<HighlightJob>,
    count_job: Option<CountJob>,
    hit_position: Option<HitPosition>,
    highlight_enabled: bool,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            dialog: None,
            focus: false,
            message: String::new(),
            query: String::new(),
            query_history: InputHistory::default(),
            options: SearchOptions::default(),
            // 先頭／末尾から再検索は既定でオフ
            wrap: false,
            show_miss: true,
            auto_close: true,
            replace: String::new(),
            replace_history: InputHistory::default(),
            clipboard: false,
            selection_only: false,
            replace_scope: None,
            root: String::new(),
            root_history: InputHistory::default(),
            recursive: true,
            include: "*".into(),
            exclude_files: "*.exe;*.dll;*.obj;*.pdb;*.lib;*.ico;*.png;*.jpg;*.zip".into(),
            exclude_dirs: ".git;.svn;.vs;target".into(),
            output: GrepOutput::default(),
            first_only: false,
            grep_job: None,
            results: None,
            line: String::new(),
            display_row: false,
            highlight: None,
            highlight_input: Default::default(),
            multiline_job: None,
            count_job: None,
            hit_position: None,
            highlight_enabled: true,
        }
    }
}

impl SearchState {
    pub(super) fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub(super) fn close(&mut self) {
        self.dialog = None;
        self.grep_job = None;
    }

    fn pattern(&self) -> Result<SearchPattern, String> {
        SearchPattern::new(&self.query, &self.options)
    }

    pub(super) fn highlight_enabled(&self) -> bool {
        self.highlight_enabled
    }

    /// 表示がオンで、検索を実行済みの場合だけ描画に使う条件を返す。
    pub(super) fn highlight(&self) -> Option<&SearchPattern> {
        self.highlight.as_ref().filter(|_| self.highlight_enabled)
    }

    fn set_highlight(&mut self, pattern: &SearchPattern) {
        let same = self.highlight.as_ref().is_some_and(|last| {
            last.regex_source() == pattern.regex_source()
                && last.case_insensitive() == pattern.case_insensitive()
                && last.is_multiline() == pattern.is_multiline()
        });
        if !same {
            self.multiline_job = None;
            self.count_job = None;
            self.hit_position = None;
        }
        self.highlight_input = (self.query.clone(), self.options);
        self.highlight = Some(pattern.clone());
    }

    pub(super) fn poll_multiline_highlight(&mut self, ctx: &egui::Context, slot: &BufferSlot) {
        let Some(pattern) = self.highlight.as_ref().filter(|pattern| {
            self.highlight_enabled && pattern.is_multiline() && !slot.buffer.is_huge()
        }) else {
            self.multiline_job = None;
            return;
        };
        let job = self.multiline_job.get_or_insert_with(|| HighlightJob {
            tab_id: slot.tab_id,
            revision: slot.buffer.revision,
            cancelled: Arc::new(AtomicBool::new(false)),
            state: HighlightState::Waiting(Instant::now() + Duration::from_millis(100)),
        });
        if job.tab_id != slot.tab_id || job.revision != slot.buffer.revision {
            self.multiline_job = None;
            ctx.request_repaint();
            return;
        }
        match &job.state {
            HighlightState::Waiting(at) if Instant::now() < *at => {
                ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
            HighlightState::Waiting(_) => {
                // 編集が落ち着いてから、版ごとにバッファが持つつないだ本文を渡し、正規表現の照合は
                // 描画の外で行う（検索と共用し、写しは作らない）。
                let text = slot.buffer.joined_text();
                let pattern = pattern.clone();
                let cancelled = Arc::clone(&job.cancelled);
                let ctx = ctx.clone();
                let (send, receive) = mpsc::channel();
                let worker = std::thread::Builder::new()
                    .name("vz-search-highlight".into())
                    .spawn(move || {
                        let result = MultilineHighlights::build(&pattern, text.text(), &cancelled);
                        let _ = send.send(result);
                        ctx.request_repaint();
                    });
                job.state = if worker.is_ok() {
                    HighlightState::Running(receive)
                } else {
                    HighlightState::Done(None)
                };
            }
            HighlightState::Running(receive) => match receive.try_recv() {
                Ok(result) => job.state = HighlightState::Done(result),
                Err(TryRecvError::Disconnected) => job.state = HighlightState::Done(None),
                Err(TryRecvError::Empty) => {}
            },
            HighlightState::Done(_) => {}
        }
    }

    pub(super) fn multiline_highlights(&self, slot: &BufferSlot) -> Option<&MultilineHighlights> {
        let job = self.multiline_job.as_ref()?;
        if job.tab_id != slot.tab_id
            || job.revision != slot.buffer.revision
            || slot.buffer.is_huge()
        {
            return None;
        }
        match &job.state {
            HighlightState::Done(result) => result.as_ref(),
            _ => None,
        }
    }

    /// 一致件数を数え、選択中の一致が何件目かを求める。大きな文書は数フレームに分ける。
    /// 複数行の検索は `poll_multiline_highlight` の結果を使う。巨大ファイルは数えない。
    pub(super) fn poll_match_count(&mut self, ctx: &egui::Context, slot: &BufferSlot) {
        const SLICE: Duration = Duration::from_millis(3);
        // 編集した直後の 1 回分。小さな文書はこの中で終わり、大きな文書の入力を遅くしない
        const EDIT_SLICE: Duration = Duration::from_micros(300);
        const EDIT_DELAY: Duration = Duration::from_millis(150);

        let buf = &slot.buffer;
        let Some(pattern) = self
            .highlight
            .as_ref()
            .filter(|_| self.highlight_enabled && !buf.is_huge())
        else {
            self.count_job = None;
            self.hit_position = None;
            return;
        };
        if pattern.is_multiline() {
            self.count_job = None;
        } else {
            let stale = self
                .count_job
                .take_if(|job| job.tab_id != slot.tab_id || job.revision != buf.revision);
            let edited = stale.is_some_and(|job| job.tab_id == slot.tab_id);
            let job = self.count_job.get_or_insert_with(|| CountJob {
                tab_id: slot.tab_id,
                revision: buf.revision,
                counter: LineCounter::default(),
                done: false,
                resume_at: None,
            });
            let now = Instant::now();
            if let Some(at) = job.resume_at.filter(|&at| now < at) {
                ctx.request_repaint_after(at - now);
            } else if !job.done {
                job.resume_at = None;
                let slice = if edited { EDIT_SLICE } else { SLICE };
                job.done = job.counter.advance(pattern, buf.text_lines(), now + slice);
                if !job.done && edited {
                    job.resume_at = Some(now + EDIT_DELAY);
                    ctx.request_repaint_after(EDIT_DELAY);
                } else if !job.done {
                    ctx.request_repaint();
                }
            }
        }
        if self.match_index(slot).is_none() {
            self.hit_position = None;
            return;
        }
        // 空一致は、選択の起点がカーソルと同じ位置にある
        let cursor = buf.cursor_pos();
        let selection = buf
            .selection_range()
            .or_else(|| (buf.anchor == Some(cursor)).then_some((cursor, cursor)));
        if self.hit_position.as_ref().is_some_and(|last| {
            last.tab_id == slot.tab_id
                && last.revision == buf.revision
                && last.selection == selection
        }) {
            return;
        }
        let number = selection.and_then(|(start, end)| {
            let pattern = self.highlight.as_ref()?;
            if pattern.is_multiline() {
                return self
                    .multiline_highlights(slot)?
                    .hit_number(pattern, buf, (start, end));
            }
            if start.0 != end.0 {
                return None;
            }
            let line = buf.line(start.0);
            let range = char_to_byte_idx(&line, start.1)..char_to_byte_idx(&line, end.1);
            self.count_job
                .as_ref()?
                .counter
                .hit_number(pattern, start.0, &line, range)
        });
        self.hit_position = Some(HitPosition {
            tab_id: slot.tab_id,
            revision: buf.revision,
            selection,
            number,
        });
    }

    /// 数え終えた一致の索引。表示がオフ・数えている途中・巨大ファイルでは None。
    fn match_index(&self, slot: &BufferSlot) -> Option<&MatchIndex> {
        if self.highlight()?.is_multiline() {
            return self.multiline_highlights(slot).map(|h| h.index());
        }
        self.count_job
            .as_ref()
            .filter(|job| {
                job.done && job.tab_id == slot.tab_id && job.revision == slot.buffer.revision
            })
            .map(|job| job.counter.index())
    }

    /// 一致がある行（スクロールバーの目印）。
    pub(super) fn match_rows(&self, slot: &BufferSlot) -> Option<&[usize]> {
        self.match_index(slot).map(MatchIndex::rows)
    }

    /// 「一致 3/12件」のような表示。検索していない・表示がオフなら None。
    pub(super) fn match_count_text(&self, slot: &BufferSlot) -> Option<String> {
        self.highlight()?;
        if slot.buffer.is_huge() || slot.markdown.visible {
            return None;
        }
        let Some(index) = self.match_index(slot) else {
            return Some("一致 集計中".into());
        };
        let number = self
            .hit_position
            .as_ref()
            .filter(|p| p.tab_id == slot.tab_id && p.revision == slot.buffer.revision)
            .and_then(|p| p.number);
        Some(match number {
            Some(n) => format!("一致 {n}/{}件", index.total()),
            None => format!("一致 {}件", index.total()),
        })
    }

    fn render(
        &mut self,
        ctx: &egui::Context,
        match_count: Option<String>,
        has_selection: bool,
        can_mark: bool,
        current_dir: &Path,
        history: &History,
    ) -> Option<DialogAction> {
        let dialog = self.dialog?;
        let focus = std::mem::take(&mut self.focus);
        // Alt+英字（Alt+N など）の文字が入力欄に入らないようにする（AltGr = Ctrl+Alt は除く）。
        ctx.input_mut(|i| {
            let alt_key = i.events.iter().any(|ev| {
                matches!(ev, Event::Key { pressed: true, modifiers, .. }
                    if modifiers.alt && !modifiers.ctrl)
            });
            if alt_key {
                i.events.retain(|ev| !matches!(ev, Event::Text(_)));
            }
        });
        // TextEdit に渡す前に Enter と検索用の F3 を処理する。
        let mut action = if focus {
            None
        } else {
            let can_find = matches!(dialog, SearchDialog::Find | SearchDialog::Replace);
            // consume_key は余分な Shift を無視するので、Shift 付きのキーを先に判定する。
            let (forward, backward) = ctx.input_mut(|i| {
                let backward = i.consume_key(egui::Modifiers::SHIFT, Key::Enter)
                    || (can_find && i.consume_key(egui::Modifiers::SHIFT, Key::F3));
                let forward = !backward
                    && (i.consume_key(egui::Modifiers::NONE, Key::Enter)
                        || (can_find && i.consume_key(egui::Modifiers::NONE, Key::F3)));
                (forward, backward)
            });
            match (dialog, forward, backward) {
                (SearchDialog::Jump, true, _) => Some(DialogAction::Jump),
                (SearchDialog::Grep, true, _) if self.grep_job.is_none() => {
                    Some(DialogAction::Grep)
                }
                (SearchDialog::Find | SearchDialog::Replace, true, _) => {
                    Some(DialogAction::Find(false))
                }
                (SearchDialog::Find | SearchDialog::Replace, _, true) => {
                    Some(DialogAction::Find(true))
                }
                _ => None,
            }
        };
        let modal = egui::Modal::new(egui::Id::new(("search_dialog", dialog.title())))
            .frame(dialog_frame(&ctx.style(), TEXT_CYAN))
            .show(ctx, |ui| {
                dialog_style(ui.style_mut());
                let max_width = match dialog {
                    SearchDialog::Jump => 240.0,
                    SearchDialog::Find | SearchDialog::Replace => 540.0,
                    SearchDialog::Grep => 650.0,
                };
                ui.set_width((ctx.screen_rect().width() - 48.0).clamp(160.0, max_width));
                ui.heading(dialog.title());
                ui.separator();
                let max_h = (ctx.screen_rect().height() - 130.0).max(80.0);
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .show(ui, |ui| {
                        if dialog == SearchDialog::Jump {
                            ui.horizontal(|ui| {
                                ui.label("行番号");
                                let field = ui.add(
                                    egui::TextEdit::singleline(&mut self.line).desired_width(100.0),
                                );
                                focus_and_select(ui, focus, field, self.line.chars().count());
                            });
                            ui.radio_value(&mut self.display_row, false, "改行単位");
                            ui.radio_value(&mut self.display_row, true, "折り返し単位");
                            ui.horizontal(|ui| {
                                if ui.add(primary_button("ジャンプ")).clicked() {
                                    action = Some(DialogAction::Jump);
                                }
                                if close_button(ui, "閉じる") {
                                    action = Some(DialogAction::Close);
                                }
                            });
                        } else {
                            let running = self.grep_job.is_some();
                            ui.add_enabled_ui(!running, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(if dialog == SearchDialog::Replace {
                                        "置換前"
                                    } else {
                                        "検索条件"
                                    });
                                    let field = history_field(
                                        ui,
                                        (dialog.title(), "query"),
                                        &mut self.query,
                                        &mut self.query_history,
                                        &history.queries,
                                        self.options.multiline && dialog != SearchDialog::Grep,
                                    );
                                    focus_and_select(ui, focus, field, self.query.chars().count());
                                });
                                if dialog == SearchDialog::Replace {
                                    ui.horizontal(|ui| {
                                        ui.label("置換後");
                                        ui.add_enabled_ui(!self.clipboard, |ui| {
                                            history_field(
                                                ui,
                                                "replace",
                                                &mut self.replace,
                                                &mut self.replace_history,
                                                &history.replacements,
                                                self.options.multiline,
                                            );
                                        });
                                    });
                                    ui.add(themed_checkbox(
                                        &mut self.clipboard,
                                        "クリップボードの内容で置換",
                                    ));
                                    let label = match &self.replace_scope {
                                        Some(scope) => format!(
                                            "すべて置換の対象を選択範囲（{}）に限定",
                                            scope.label()
                                        ),
                                        None => "すべて置換の対象を現在の選択範囲に限定".into(),
                                    };
                                    ui.add_enabled(
                                        has_selection
                                            || self.selection_only
                                            || self.replace_scope.is_some(),
                                        themed_checkbox(&mut self.selection_only, label),
                                    );
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(themed_checkbox(
                                        &mut self.options.whole_word,
                                        "単語単位",
                                    ));
                                    ui.add(themed_checkbox(
                                        &mut self.options.case_sensitive,
                                        "大文字・小文字を区別",
                                    ));
                                    ui.add(themed_checkbox(&mut self.options.regex, "正規表現"));
                                    if dialog != SearchDialog::Grep {
                                        ui.add(themed_checkbox(
                                            &mut self.options.multiline,
                                            "複数行",
                                        ));
                                    }
                                });
                                if dialog == SearchDialog::Grep {
                                    self.render_grep_options(ui, current_dir, &history.grep_roots);
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add(themed_checkbox(
                                            &mut self.wrap,
                                            "先頭／末尾から再検索",
                                        ));
                                        ui.add(themed_checkbox(
                                            &mut self.show_miss,
                                            "見つからないときに表示",
                                        ));
                                        ui.add(themed_checkbox(
                                            &mut self.auto_close,
                                            "検索で見つかったら閉じる",
                                        ));
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button("上検索").clicked() {
                                            action = Some(DialogAction::Find(true));
                                        }
                                        if ui.add(primary_button("下検索")).clicked() {
                                            action = Some(DialogAction::Find(false));
                                        }
                                        if ui
                                            .button(if can_mark {
                                                "行マーク解除"
                                            } else {
                                                "該当行をマーク"
                                            })
                                            .clicked()
                                        {
                                            action = Some(DialogAction::Mark);
                                        }
                                        if dialog == SearchDialog::Replace {
                                            if ui.button("置換").clicked() {
                                                action = Some(DialogAction::Replace);
                                            }
                                            if ui.button("すべて置換").clicked() {
                                                action = Some(DialogAction::ReplaceAll);
                                            }
                                        }
                                        if close_button(ui, "閉じる") {
                                            action = Some(DialogAction::Close);
                                        }
                                    });
                                }
                            });
                            if dialog == SearchDialog::Grep {
                                ui.horizontal(|ui| {
                                    if running {
                                        ui.spinner();
                                        ui.label("検索中");
                                    } else if ui.add(primary_button("検索")).clicked() {
                                        action = Some(DialogAction::Grep);
                                    }
                                    let label = if running {
                                        "検索を中止して閉じる"
                                    } else {
                                        "閉じる"
                                    };
                                    if close_button(ui, label) {
                                        action = Some(DialogAction::Close);
                                    }
                                });
                                if !running {
                                    self.render_grep_results(ui, &mut action);
                                }
                            }
                        }
                    });
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
                // 条件を変えたら、次に検索するまで前の条件の件数は出さない
                if let Some(text) = match_count.filter(|_| {
                    matches!(dialog, SearchDialog::Find | SearchDialog::Replace)
                        && self.highlight_input.0 == self.query
                        && self.highlight_input.1 == self.options
                }) {
                    ui.label(egui::RichText::new(text).color(TEXT_AMBER));
                }
                // 最下段のボタンとダイアログ下端の間に少し余裕を持たせる
                ui.add_space(10.0);
            });
        if !focus && modal.should_close() {
            Some(DialogAction::Close)
        } else {
            action
        }
    }

    fn render_grep_options(&mut self, ui: &mut egui::Ui, current_dir: &Path, roots: &[String]) {
        ui.horizontal(|ui| {
            ui.label("検索場所");
            history_field(
                ui,
                "grep_root",
                &mut self.root,
                &mut self.root_history,
                roots,
                false,
            );
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("現フォルダー").clicked() {
                self.root = current_dir.to_string_lossy().into_owned();
                self.root_history.position = None;
            }
            if ui.button("上階層").clicked() {
                if let Some(parent) = Path::new(&self.root)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    self.root = parent.to_string_lossy().into_owned();
                    self.root_history.position = None;
                }
            }
            ui.add(themed_checkbox(&mut self.recursive, "サブフォルダーも検索"));
        });
        egui::Grid::new("grep_filters")
            .num_columns(2)
            .show(ui, |ui| {
                for (label, field) in [
                    ("対象ファイル", &mut self.include),
                    ("除外ファイル", &mut self.exclude_files),
                    ("除外フォルダー", &mut self.exclude_dirs),
                ] {
                    ui.label(label);
                    ui.add(
                        egui::TextEdit::singleline(field)
                            .desired_width((ui.available_width() - 110.0).clamp(80.0, 460.0)),
                    );
                    ui.end_row();
                }
            });
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.output, GrepOutput::Line, "該当行");
            ui.radio_value(&mut self.output, GrepOutput::Match, "該当部分");
            ui.radio_value(&mut self.output, GrepOutput::NonMatch, "非該当行");
            ui.add(themed_checkbox(
                &mut self.first_only,
                "各ファイルの最初の結果だけ",
            ));
        });
    }

    fn render_grep_results(&self, ui: &mut egui::Ui, action: &mut Option<DialogAction>) {
        let Some(results) = &self.results else { return };
        ui.separator();
        let mut summary = format!("{}件", results.hits.len());
        if results.limited {
            summary.push_str(&format!(
                "（{}件で打ち切り。条件を絞ってください）",
                grep::RESULT_LIMIT
            ));
        }
        if results.skipped > 0 {
            summary.push_str(&format!("　読み飛ばし {}ファイル", results.skipped));
        }
        if results.skipped_binary_lines > 0 {
            summary.push_str(&format!(
                "　NUL混じり {}行を読み飛ばし",
                results.skipped_binary_lines
            ));
        }
        ui.label(summary);
        let height = (ui.ctx().screen_rect().height() * 0.35).min(260.0);
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        egui::ScrollArea::vertical()
            .id_salt("grep_results")
            .max_height(height)
            .show_rows(ui, row_h, results.hits.len(), |ui, rows| {
                for i in rows {
                    let hit = &results.hits[i];
                    // 正規化したパス（Windows は \\?\C:\...）ではなく、検索場所からの相対パスを示す
                    let path = hit.path.strip_prefix(&results.root).unwrap_or(&hit.path);
                    let label = format!(
                        "{}:{}:{}  {}",
                        path.display(),
                        hit.line + 1,
                        hit.col + 1,
                        hit.text
                    );
                    if ui
                        .add(egui::Button::new(&label).truncate().frame(false))
                        .on_hover_text(&label)
                        .clicked()
                    {
                        *action = Some(DialogAction::OpenHit(i));
                    }
                }
            });
    }
}

/// 操作ボタンの行の右端に、少し離して置く「閉じる」ボタン。
fn close_button(ui: &mut egui::Ui, label: &str) -> bool {
    ui.add_space(24.0);
    ui.button(label).clicked()
}

/// `line` で `pattern` に一致する部分のうち、文字位置 `seg_start..seg_end`（表示行）にかかる範囲を、
/// 表示行の先頭からの文字位置で返す。空一致は塗る幅が無いので除く。
pub(super) fn highlight_ranges(
    pattern: &SearchPattern,
    line: &str,
    seg_start: usize,
    seg_end: usize,
) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    // 文字数は直前の位置からの差分で数え、長い行で先頭から数え直さない
    let (mut byte, mut chars) = (0, 0);
    let mut char_at = |to: usize| {
        chars += line[byte..to].chars().count();
        byte = to;
        chars
    };
    for hit in pattern.matches(line) {
        if hit.is_empty() {
            continue;
        }
        let start = char_at(hit.start());
        if start >= seg_end {
            break;
        }
        let end = char_at(hit.end());
        if end > seg_start {
            ranges.push((
                start.max(seg_start) - seg_start,
                end.min(seg_end) - seg_start,
            ));
        }
    }
    ranges
}

fn history_field(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    value: &mut String,
    history: &mut InputHistory,
    latest_entries: &[String],
    multiline: bool,
) -> egui::Response {
    let id = ui.make_persistent_id(id);
    let mut recalled = false;
    if ui.is_enabled() && ui.memory(|memory| memory.has_focus(id)) {
        ui.input_mut(|input| {
            input.events.retain(|event| {
                if let Event::Key {
                    key,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                    ..
                } = *event
                {
                    if key == Key::ArrowUp && history.position.is_none() && value.is_empty() {
                        history.entries = latest_entries.to_vec();
                    }
                    if history.step(value, key) {
                        recalled = true;
                        return false;
                    }
                }
                true
            });
        });
    }
    if recalled {
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let end = egui::text::CCursor::new(value.chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), id);
    }
    let edit = if multiline {
        egui::TextEdit::multiline(value)
            .desired_rows(2)
            .return_key(None)
    } else {
        egui::TextEdit::singleline(value)
    };
    let field = ui.add(edit.id(id).desired_width(f32::INFINITY));
    if field.changed() {
        history.position = None;
    }
    if field.gained_focus() {
        // egui は一度フォーカスを得てから次のフレームで矢印キーを入力欄に固定する。
        ui.ctx().request_repaint();
    }
    field.on_hover_text(HISTORY_HINT)
}

fn focus_and_select(ui: &egui::Ui, focus: bool, field: egui::Response, len: usize) {
    if focus {
        field.request_focus();
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
            use egui::text::{CCursor, CCursorRange};
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(len))));
            state.store(ui.ctx(), field.id);
        }
    }
}

impl VzEditorApp {
    fn grep_current_dir(&self) -> &Path {
        self.cur_buf()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(&self.filer.active_pane().current_dir)
    }

    pub(super) fn open_search_dialog(&mut self, dialog: SearchDialog) {
        if self.mode != AppMode::Editor || self.search.is_open() {
            return;
        }
        self.show_help = false;
        self.open_menu = None;
        self.ime_preedit.clear();
        self.ime_active = false;
        self.search.dialog = Some(dialog);
        self.search.query_history.position = None;
        self.search.replace_history.position = None;
        self.search.root_history.position = None;
        self.search.focus = true;
        self.search.message.clear();
        match dialog {
            SearchDialog::Find => {
                // Markdown ビューでは、ビューで選択した文字を使う
                let buf = if self.is_markdown_view() {
                    self.cur_slot().markdown.text()
                } else {
                    Some(self.cur_buf())
                };
                let selected = buf.and_then(|buf| {
                    let (start, end) = buf.selection_range().filter(|(s, e)| s.0 == e.0)?;
                    // 直前の検索結果が選択されたままなら、正規表現などの検索条件を残す。
                    let is_last_hit = self
                        .search
                        .pattern()
                        .is_ok_and(|pattern| is_hit(&pattern, buf, (start, end)));
                    (!is_last_hit).then(|| buf.text_in_range(start, end))
                });
                if let Some(selected) = selected {
                    self.search.query = selected;
                }
            }
            SearchDialog::Replace => {
                // 範囲を選んで開いたら、その範囲に限定する。直前の検索結果が選択されたままの
                // ときと、選択が見えない Markdown ビューでは限定しない
                let slot = self.cur_slot();
                let range = slot.buffer.selection_range().filter(|&range| {
                    !slot.markdown.visible
                        && !self
                            .search
                            .pattern()
                            .is_ok_and(|pattern| is_hit(&pattern, &slot.buffer, range))
                });
                let scope = range.map(|range| ReplaceScope {
                    tab_id: slot.tab_id,
                    revision: slot.buffer.revision,
                    range,
                });
                self.search.selection_only = scope.is_some();
                self.search.replace_scope = scope;
            }
            SearchDialog::Grep if self.search.root.is_empty() => {
                self.search.root = self.grep_current_dir().to_string_lossy().into_owned();
            }
            SearchDialog::Jump => {
                if self.wrap_active() && self.search.display_row {
                    self.ensure_wrap_layout(self.wrap_cols);
                }
                let (line, col) = self.cur_buf().cursor_pos();
                let row = self
                    .cur_slot()
                    .wrap
                    .as_ref()
                    .filter(|_| self.wrap_active() && self.search.display_row)
                    .map_or(line, |wrap| wrap.row_of(line, col));
                self.search.line = (row + 1).to_string();
            }
            _ => {}
        }
    }

    fn find_match(&mut self, pattern: &SearchPattern, up: bool) -> bool {
        if pattern.is_multiline() && self.cur_buf().is_huge() {
            self.search.message = "巨大ファイルでは複数行検索は使えません".into();
            self.status_message = self.search.message.clone();
            return false;
        }
        self.search.set_highlight(pattern);
        if self.cur_buf().is_huge() {
            // 巨大ファイルは裏のスレッドで探し、見つかったら選択する
            self.start_huge_find(pattern, up, self.search.wrap, false);
            return true;
        }
        // ビューのまま探す。置換とマクロは続けて本文を変えるので、編集画面で探す
        let found = if self.is_markdown_view()
            && self.search.dialog != Some(SearchDialog::Replace)
            && !self.is_playing_macro()
        {
            if self.find_in_markdown(pattern, up, self.search.wrap) {
                return true;
            }
            None
        } else {
            pattern.find(self.cur_buf(), up, self.search.wrap)
        };
        if let Some((start, end)) = found {
            self.cur_slot_mut().markdown.visible = false;
            self.apply_search_hit(start, end, false);
            true
        } else {
            if self.search.show_miss {
                self.search.message = "一致する文字列が見つかりません".into();
                self.status_message = self.search.message.clone();
            }
            false
        }
    }

    pub(super) fn apply_search_hit(&mut self, start: TextPos, end: TextPos, cursor_at_start: bool) {
        let (anchor, cursor) = if cursor_at_start {
            (end, start)
        } else {
            (start, end)
        };
        self.cur_buf_mut().select_range(anchor, cursor);
        self.select_mode = false;
        self.need_scroll_to_cursor = true;
        self.status_message = format!("検索結果　{}行 {}桁", start.0 + 1, start.1 + 1);
    }

    pub(super) fn repeat_search(&mut self, up: bool) {
        self.search.message.clear();
        match self.search.pattern() {
            Ok(pattern) => {
                self.remember_query();
                self.find_match(&pattern, up);
            }
            Err(message) => self.status_message = message,
        }
    }

    /// クリップボードの文字列（1 行目）を既定の検索条件で下→上に検索する（Alt+F3）。
    pub(super) fn find_clipboard_text(&mut self) {
        if self.mode != AppMode::Editor {
            return;
        }
        let text = self.clipboard_text();
        self.find_text_with_default_options(&text);
    }

    /// `text` の 1 行目を既定の検索条件（正規表現・先頭／末尾から再検索などはオフ）で
    /// 下へ探し、無ければ上へ探す。見つかれば一致箇所を選択してカーソルを移し、検索ダイアログは閉じる。
    /// 見つからなければ「見つかりません」を表示した検索ダイアログを開く。
    pub(super) fn find_text_with_default_options(&mut self, text: &str) {
        let query = text.lines().next().unwrap_or_default();
        if query.is_empty() {
            self.status_message = "クリップボードが空です".into();
            return;
        }
        match self.search_with_default_options(query, None) {
            Ok(Some(false)) => {}
            Ok(_) => {
                self.search.close();
                return;
            }
            Err(error) => {
                self.status_message = error;
                return;
            }
        }
        if self.search.dialog != Some(SearchDialog::Find) {
            self.search.close();
            self.open_search_dialog(SearchDialog::Find);
            // 選択中の文字列で上書きされないよう、開いた後に入れ直す。
            self.search.query = query.to_string();
        }
        self.search.message = "一致する文字列が見つかりません".into();
        self.status_message = self.search.message.clone();
    }

    /// 通常ファイルはその場で結果を返し、巨大ファイルは検索結果が届くまで待つ。
    pub(super) fn search_with_default_options(
        &mut self,
        query: &str,
        macro_reply: Option<vz_macro::api::DeferredReply>,
    ) -> Result<Option<bool>, String> {
        self.search.query = query.to_string();
        self.search.options = SearchOptions::default();
        self.search.wrap = false;
        self.search.message.clear();
        let pattern = self.search.pattern()?;
        self.remember_query();
        if self.cur_buf().is_huge() {
            self.search.set_highlight(&pattern);
            self.try_start_huge_find(&pattern, false, false, true, macro_reply)?;
            return Ok(None);
        }
        let show_miss = std::mem::replace(&mut self.search.show_miss, false);
        let found = self.find_match(&pattern, false) || self.find_match(&pattern, true);
        self.search.show_miss = show_miss;
        Ok(Some(found))
    }

    pub(super) fn toggle_search_highlight(&mut self) {
        self.search.highlight_enabled = !self.search.highlight_enabled;
        self.status_message = if self.search.highlight_enabled {
            "検索ハイライト: オン"
        } else {
            "検索ハイライト: オフ"
        }
        .into();
    }

    pub(super) fn toggle_search_marks(&mut self) -> Result<(), String> {
        if self
            .cur_slot_mut()
            .search_marks
            .take()
            .is_some_and(|(revision, _)| revision == self.cur_buf().revision)
        {
            self.status_message = "検索の行マークを解除しました".into();
        } else {
            let pattern = self.search.pattern()?;
            if self.cur_buf().is_huge() {
                return Err("巨大ファイルでは行マークは使えません".into());
            }
            let rows = pattern.matching_lines(self.cur_buf().text_lines());
            self.status_message = format!("{}行をマークしました", rows.len());
            let revision = self.cur_buf().revision;
            self.cur_slot_mut().search_marks = Some((revision, rows));
            self.cur_slot_mut().markdown.visible = false;
            self.remember_query();
        }
        Ok(())
    }

    fn replace_match(&mut self, pattern: &SearchPattern, all: bool) -> Result<(), String> {
        if pattern.is_multiline() && self.cur_buf().is_huge() {
            return Err("巨大ファイルでは複数行検索・置換は使えません".into());
        }
        let replacement = if self.search.clipboard {
            self.clipboard_text()
        } else {
            self.search.replace.clone()
        };
        let selection = self.cur_buf().selection_range();
        if all {
            let scope = if self.search.selection_only {
                Some(match &self.search.replace_scope {
                    Some(scope) if scope.is_current(self.cur_slot()) => scope.range,
                    Some(_) => return Err("本文が変わりました。範囲を選択し直してください".into()),
                    None => selection.ok_or("置換する範囲を選択してください")?,
                })
            } else {
                None
            };
            if self.cur_buf().is_huge() {
                self.start_huge_replace_all(pattern, &replacement, scope)?;
                self.search.replace_scope = None;
                self.search.message = self.status_message.clone();
                return Ok(());
            }
            let count = pattern.replace_all(self.cur_buf_mut(), scope, &replacement);
            if count > 0 {
                self.search.replace_scope = None;
            }
            self.status_message = format!("{count}件を置換しました");
        } else {
            let cursor = self.cur_buf().cursor_pos();
            let (start, end) = selection.unwrap_or((cursor, cursor));
            let output = if selection.is_some() || self.cur_buf().anchor == Some(cursor) {
                if pattern.is_multiline() {
                    pattern.replacement_for_range(self.cur_buf(), (start, end), &replacement)
                } else if start.0 == end.0 {
                    pattern.replacement_for(
                        &self.cur_buf().line(start.0),
                        start.1,
                        end.1,
                        &replacement,
                    )
                } else {
                    None
                }
            } else {
                None
            };
            let Some(output) = output else {
                self.find_match(pattern, false);
                return Ok(());
            };
            let scope = self
                .search
                .replace_scope
                .take_if(|scope| scope.is_current(&self.buffers[self.active_buf]));
            if output.is_empty() && start != end {
                self.cur_buf_mut().delete_selection();
            } else if start != end || !output.is_empty() {
                self.cur_buf_mut().insert_text(&output);
            }
            if let Some(mut scope) = scope {
                scope.shift((start, end), self.cur_buf().cursor_pos());
                scope.revision = self.cur_buf().revision;
                self.search.replace_scope = Some(scope);
            }
            // サクラと同じく次の一致を選択する。置換後の位置の空一致は飛ばす。
            let wrap = self.search.wrap;
            if self.cur_buf().is_huge() {
                let cursor = self.cur_buf().cursor_pos();
                self.cur_buf_mut().select_range(cursor, cursor);
                self.start_huge_find(pattern, false, wrap, false);
                self.status_message = "1件を置換しました（次を検索中）".into();
                self.search.message = self.status_message.clone();
                return Ok(());
            }
            let buf = self.cur_buf_mut();
            let cursor = buf.cursor_pos();
            buf.select_range(cursor, cursor);
            match pattern.find(buf, false, wrap) {
                Some((next_start, next_end)) => {
                    buf.select_range(next_start, next_end);
                    self.status_message = "1件を置換しました".into();
                }
                None => {
                    buf.clear_selection();
                    self.status_message = "1件を置換しました（次の一致はありません）".into();
                }
            }
        }
        self.search.message = self.status_message.clone();
        self.cur_slot_mut().markdown.visible = false;
        self.select_mode = false;
        self.need_scroll_to_cursor = true;
        Ok(())
    }

    fn jump_line(&mut self) -> Result<(), String> {
        let row = self
            .search
            .line
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .ok_or("1以上の行番号を入力してください")?;
        let (line, col) = if self.search.display_row && self.wrap_active() {
            self.ensure_wrap_layout(self.wrap_cols);
            let layout = self
                .cur_slot()
                .wrap
                .as_ref()
                .ok_or("折り返し行を取得できません")?;
            if row >= layout.total_rows() {
                return Err(format!("行番号は1〜{}です", layout.total_rows()));
            }
            let (line, seg) = layout.line_of_row(row);
            (
                line,
                layout
                    .seg_range(line, seg, self.cur_buf().line_char_len(line))
                    .0,
            )
        } else {
            if self.huge_jump_or_wait(row)? {
                return Ok(());
            }
            if row >= self.cur_buf().line_count() {
                return Err(format!("行番号は1〜{}です", self.cur_buf().line_count()));
            }
            (row, 0)
        };
        self.move_to_search_position(line, col);
        self.status_message = format!("{}行へ移動しました", row + 1);
        Ok(())
    }

    pub(super) fn move_to_search_position(&mut self, line: usize, col: usize) {
        let slot = self.cur_slot_mut();
        slot.markdown.visible = false;
        slot.buffer.clear_selection();
        slot.buffer.set_cursor(line, col);
        self.need_scroll_to_cursor = true;
        self.select_mode = false;
    }

    fn start_grep(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.search.query.contains(['\r', '\n']) {
            return Err("Grep の検索条件は1行で指定してください".into());
        }
        let options = SearchOptions {
            multiline: false,
            ..self.search.options
        };
        let pattern = SearchPattern::new(&self.search.query, &options)?;
        let root = Path::new(self.search.root.trim());
        if root.as_os_str().is_empty() {
            return Err("検索場所を指定してください".into());
        }
        let root = if root.is_absolute() {
            root.to_path_buf()
        } else {
            self.grep_current_dir().join(root)
        };
        let root_for_history = root.to_string_lossy().into_owned();
        let options = GrepOptions {
            root,
            recursive: self.search.recursive,
            include: grep::file_patterns(&self.search.include)?,
            exclude_files: grep::file_patterns(&self.search.exclude_files)?,
            exclude_dirs: grep::file_patterns(&self.search.exclude_dirs)?,
            output: self.search.output,
            first_only: self.search.first_only,
        };
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("vz-grep".into())
            .spawn(move || {
                let outcome = std::fs::canonicalize(&options.root).and_then(|root| {
                    if !root.is_dir() {
                        return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
                    }
                    Ok(grep::grep(
                        &pattern,
                        &GrepOptions { root, ..options },
                        &stop,
                    ))
                });
                let _ = sender.send(outcome);
                ctx.request_repaint();
            })
            .map_err(|err| format!("Grep を開始できません: {err}"))?;
        let query = self.search.query.clone();
        self.record_history(&[Visit::Search(&query), Visit::GrepRoot(&root_for_history)]);
        self.search.query_history.position = None;
        self.search.root_history.position = None;
        self.search.results = None;
        self.search.grep_job = Some(GrepJob {
            receiver,
            cancelled,
        });
        Ok(())
    }

    fn poll_grep(&mut self) {
        let Some(job) = &self.search.grep_job else {
            return;
        };
        match job.receiver.try_recv() {
            Ok(Ok(results)) => self.search.results = Some(results),
            Ok(Err(err)) => self.search.message = format!("検索場所を開けません: {err}"),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.search.message = "Grep が中断されました".into(),
        }
        self.search.grep_job = None;
    }

    fn remember_query(&mut self) {
        let query = self.search.query.clone();
        self.record_history(&[Visit::Search(&query)]);
        self.search.query_history.position = None;
    }

    fn perform_search_action(
        &mut self,
        ctx: &egui::Context,
        action: DialogAction,
    ) -> Result<(), String> {
        match action {
            DialogAction::Find(up) => {
                let pattern = self.search.pattern()?;
                self.remember_query();
                self.search.highlight_enabled = true;
                if self.find_match(&pattern, up) && self.search.auto_close {
                    self.search.close();
                }
            }
            DialogAction::Mark => {
                self.toggle_search_marks()?;
                self.search.message = self.status_message.clone();
            }
            DialogAction::Replace | DialogAction::ReplaceAll => {
                let pattern = self.search.pattern()?;
                self.replace_match(&pattern, matches!(action, DialogAction::ReplaceAll))?;
                if self.search.clipboard {
                    self.remember_query();
                } else {
                    let query = self.search.query.clone();
                    let replacement = self.search.replace.clone();
                    self.record_history(&[Visit::Search(&query), Visit::Replace(&replacement)]);
                    self.search.query_history.position = None;
                    self.search.replace_history.position = None;
                }
            }
            DialogAction::Grep => self.start_grep(ctx)?,
            DialogAction::OpenHit(i) => {
                if let Some(hit) = self
                    .search
                    .results
                    .as_ref()
                    .and_then(|results| results.hits.get(i))
                {
                    let (path, line, col) = (hit.path.clone(), hit.line, hit.col);
                    if self.open_file_in_buffer(path) {
                        self.move_to_search_position(line, col);
                        self.search.close();
                    } else {
                        self.search.message = self.status_message.clone();
                    }
                }
            }
            DialogAction::Jump => {
                self.jump_line()?;
                self.search.close();
            }
            DialogAction::Close => self.search.close(),
        }
        Ok(())
    }

    pub(super) fn render_search_dialog(&mut self, ctx: &egui::Context) {
        if !self.search.is_open() {
            return;
        }
        self.poll_grep();
        if ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::ArrowUp,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                        ..
                    }
                )
            })
        }) && (self.search.query.is_empty()
            || (self.search.dialog == Some(SearchDialog::Replace)
                && self.search.replace.is_empty())
            || (self.search.dialog == Some(SearchDialog::Grep) && self.search.root.is_empty()))
        {
            self.reload_history();
        }
        let has_selection = self.cur_buf().has_selection();
        let can_mark = self
            .cur_slot()
            .search_marks
            .as_ref()
            .is_some_and(|(rev, _)| *rev == self.cur_buf().revision);
        let current_dir = self.grep_current_dir().to_path_buf();
        let match_count = self.search.match_count_text(self.cur_slot());
        if let Some(action) = self.search.render(
            ctx,
            match_count,
            has_selection,
            can_mark,
            &current_dir,
            &self.history,
        ) {
            self.search.message.clear();
            if let Err(message) = self.perform_search_action(ctx, action) {
                self.search.message = message;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::make_test_app;
    use super::*;

    #[test]
    fn test_find_text_with_default_options() {
        let mut app = make_test_app();
        let mut buf = TextBuffer::new();
        buf.insert_text("abc\nFoo a.c\nfoo\n");
        buf.move_doc_start();
        app.buffers[0] = BufferSlot::new(buf);
        // ダイアログで選んだ条件（正規表現・大文字小文字の区別）は使わず、既定の条件で探す。
        app.search.options.regex = true;
        app.search.options.case_sensitive = true;
        app.search.wrap = true;
        app.find_text_with_default_options("foo\nignored");
        assert_eq!(app.search.dialog, None);
        assert_eq!(app.search.query, "foo");
        assert!(!app.search.options.regex && !app.search.options.case_sensitive);
        assert!(!app.search.wrap);
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 3))));
        assert_eq!(app.cur_buf().cursor_pos(), (1, 3));
        // 「.」は文字どおりに探す（正規表現なら 1 行目の abc に一致する）。
        app.find_text_with_default_options("a.c");
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 4), (1, 7))));
        // 下に無ければ上へ探し、カーソルに近い一致を選ぶ（先頭からの再検索はしない）。
        app.cur_buf_mut().select_range((3, 0), (3, 0));
        app.find_text_with_default_options("foo");
        assert_eq!(app.cur_buf().selection_range(), Some(((2, 0), (2, 3))));
        // 見つからなければ、表示を消す設定でも「見つかりません」の検索ダイアログを開く。
        app.search.show_miss = false;
        app.cur_buf_mut().select_range((2, 0), (2, 3));
        app.find_text_with_default_options("zzz");
        assert_eq!(app.search.dialog, Some(SearchDialog::Find));
        assert_eq!(app.search.query, "zzz");
        assert_eq!(app.search.message, "一致する文字列が見つかりません");
        assert!(!app.search.show_miss);
        // 開いたままのダイアログからでも、見つかれば閉じる。
        app.find_text_with_default_options("abc");
        assert_eq!(app.search.dialog, None);
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 0), (0, 3))));
        // 空なら何もしない。
        app.find_text_with_default_options("");
        assert_eq!(app.search.dialog, None);
        assert_eq!(app.status_message, "クリップボードが空です");
    }

    fn app_with_text(text: &str) -> VzEditorApp {
        let mut app = make_test_app();
        let mut buf = TextBuffer::new();
        buf.insert_text(text);
        buf.move_doc_start();
        app.buffers = vec![BufferSlot::new(buf)];
        app
    }

    fn input_frame(ctx: &egui::Context, app: &mut VzEditorApp, events: Vec<Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.handle_events(ctx);
            app.render_search_dialog(ctx);
        });
    }

    #[test]
    fn multiline_query_accepts_paste_and_enter_starts_search() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("foo\nbar\nbaz");
        app.open_search_dialog(SearchDialog::Find);
        app.search.options.multiline = true;
        input_frame(&ctx, &mut app, vec![]);
        input_frame(&ctx, &mut app, vec![Event::Paste("foo\nbar".into())]);
        assert_eq!(app.search.query, "foo\nbar");
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 0), (1, 3))));
    }

    #[test]
    fn multiline_single_replace_accepts_zero_width_match() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("foo\nbar");
        app.open_search_dialog(SearchDialog::Replace);
        app.search.options.multiline = true;
        app.search.options.regex = true;
        app.search.auto_close = false;
        app.search.query = "^".into();
        app.search.replace = ">".into();
        app.perform_search_action(&ctx, DialogAction::Find(false))
            .unwrap();
        assert_eq!(app.cur_buf().anchor, Some((0, 0)));
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        assert_eq!(app.cur_buf().text_lines(), [">foo", "bar"]);
        assert_eq!(app.cur_buf().cursor_pos(), (1, 0));
    }

    #[test]
    fn multiline_highlight_rejects_other_tabs_and_revisions() {
        let mut app = app_with_text("foo\nbar");
        let pattern = SearchPattern::new(
            "foo\nbar",
            &SearchOptions {
                multiline: true,
                ..Default::default()
            },
        )
        .unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = MultilineHighlights::build(&pattern, "foo\nbar", &cancelled);
        app.search.multiline_job = Some(HighlightJob {
            tab_id: app.cur_slot().tab_id,
            revision: app.cur_buf().revision,
            cancelled,
            state: HighlightState::Done(result),
        });
        assert!(app.search.multiline_highlights(app.cur_slot()).is_some());
        let other = BufferSlot::new(TextBuffer::from_text("other"));
        assert!(app.search.multiline_highlights(&other).is_none());
        app.cur_buf_mut().insert_text("x");
        assert!(app.search.multiline_highlights(app.cur_slot()).is_none());
    }

    fn count_text(app: &mut VzEditorApp) -> Option<String> {
        let ctx = egui::Context::default();
        let slot = &app.buffers[app.active_buf];
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.search.poll_multiline_highlight(&ctx, slot);
            app.search.poll_match_count(&ctx, slot);
            let text = app.search.match_count_text(slot);
            if text.as_deref() != Some("一致 集計中") || Instant::now() > deadline {
                return text;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn match_count_follows_selection_edits_and_highlight_switch() {
        for multiline in [false, true] {
            let mut app = app_with_text("猫 猫\n犬\nx猫");
            assert_eq!(count_text(&mut app), None);
            app.search.query = "猫".into();
            app.search.options.multiline = multiline;
            app.repeat_search(false);
            assert_eq!(count_text(&mut app).as_deref(), Some("一致 1/3件"));
            app.repeat_search(false);
            app.repeat_search(false);
            assert_eq!(count_text(&mut app).as_deref(), Some("一致 3/3件"));
            let slot = app.cur_slot();
            assert_eq!(app.search.match_rows(slot), Some(&[0, 2][..]));
            // 一致でない選択では何件目かを出さない
            app.cur_buf_mut().select_range((0, 0), (0, 2));
            assert_eq!(count_text(&mut app).as_deref(), Some("一致 3件"));
            app.cur_buf_mut().insert_text("猫猫猫");
            assert_eq!(count_text(&mut app).as_deref(), Some("一致 5件"));
            app.toggle_search_highlight();
            assert_eq!(count_text(&mut app), None);
            assert_eq!(app.search.match_rows(app.cur_slot()), None);
            app.toggle_search_highlight();
            app.search.query = "無い語".into();
            app.repeat_search(false);
            assert_eq!(count_text(&mut app).as_deref(), Some("一致 0件"));
        }
        // 改行をまたぐ一致と空一致
        let mut app = app_with_text("a\nb\na\nb");
        app.search.options.multiline = true;
        app.search.query = "a\nb".into();
        app.repeat_search(false);
        app.repeat_search(false);
        assert_eq!(count_text(&mut app).as_deref(), Some("一致 2/2件"));
        app.search.options.regex = true;
        app.search.query = "$".into();
        app.cur_buf_mut().set_cursor(3, 0);
        app.cur_buf_mut().clear_selection();
        app.repeat_search(false);
        assert_eq!(count_text(&mut app).as_deref(), Some("一致 4/4件"));
    }

    /// 大きな文書では、編集の直後に少しだけ数え、続きは編集が落ち着いてから数える
    #[test]
    fn match_count_waits_for_typing_in_large_text() {
        let mut app = app_with_text("x");
        app.buffers = vec![BufferSlot::new(TextBuffer::from_text(
            &"猫 と 犬\n".repeat(400_000),
        ))];
        app.search.query = "猫".into();
        app.repeat_search(false);
        assert_eq!(count_text(&mut app).as_deref(), Some("一致 1/400000件"));
        app.cur_buf_mut().insert_text("猫猫");
        let ctx = egui::Context::default();
        let slot = &app.buffers[app.active_buf];
        app.search.poll_match_count(&ctx, slot);
        let job = app.search.count_job.as_ref().unwrap();
        assert!(!job.done && job.resume_at.is_some());
        assert_eq!(
            app.search.match_count_text(slot).as_deref(),
            Some("一致 集計中")
        );
        assert_eq!(count_text(&mut app).as_deref(), Some("一致 400001件"));
    }

    #[test]
    fn replace_dialog_limits_to_the_selection_it_was_opened_with() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("猫\n猫 猫\n猫 終\n猫");
        app.cur_buf_mut().select_range((1, 0), (2, 1));
        app.open_search_dialog(SearchDialog::Replace);
        assert!(app.search.selection_only);
        app.search.query = "猫".into();
        app.search.replace = "犬\n犬".into();
        app.search.options.multiline = true;
        app.search.auto_close = false;
        // 検索と 1 件の置換で選択が動いても、残りは開いたときの範囲だけを置き換える
        app.perform_search_action(&ctx, DialogAction::Find(true))
            .unwrap();
        app.perform_search_action(&ctx, DialogAction::Find(false))
            .unwrap();
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        app.perform_search_action(&ctx, DialogAction::ReplaceAll)
            .unwrap();
        assert_eq!(
            app.cur_buf().text_lines(),
            ["猫", "犬", "犬 犬", "犬", "犬", "犬 終", "猫"]
        );

        // 選択なし・直前の検索結果が選択されたままなら、全体が対象
        for select_hit in [false, true] {
            let mut app = app_with_text("猫 猫");
            app.search.query = "猫".into();
            if select_hit {
                app.repeat_search(false);
            }
            app.open_search_dialog(SearchDialog::Replace);
            assert!(!app.search.selection_only);
            app.search.replace = "犬".into();
            app.perform_search_action(&ctx, DialogAction::ReplaceAll)
                .unwrap();
            assert_eq!(app.cur_buf().text_lines(), ["犬 犬"]);
        }
    }

    #[test]
    fn replace_scope_does_not_apply_to_changed_text() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("猫\n猫");
        app.cur_buf_mut().select_range((0, 0), (1, 0));
        app.open_search_dialog(SearchDialog::Replace);
        app.search.query = "猫".into();
        app.cur_buf_mut().insert_text("x");
        assert!(app
            .perform_search_action(&ctx, DialogAction::ReplaceAll)
            .is_err());
        assert_eq!(app.cur_buf().text_lines(), ["x猫"]);
    }

    fn key_event(key: Key, modifiers: egui::Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn search_dialog_enter_selects_match_instead_of_editing() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("一 猫\n猫");
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::F, egui::Modifiers::CTRL)],
        );
        assert_eq!(app.search.dialog, Some(SearchDialog::Find));
        input_frame(&ctx, &mut app, vec![Event::Text("猫".into())]);
        assert_eq!(app.search.query, "猫");
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(!app.search.is_open());
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 2), (0, 3))));
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::N, egui::Modifiers::ALT)],
        );
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
        assert_eq!(app.cur_buf().text_lines(), ["一 猫", "猫"]);
    }

    #[test]
    fn search_history_arrows_start_in_empty_field_and_return_to_empty() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("");
        app.open_search_dialog(SearchDialog::Find);
        for word in ["猫", "犬", "猫"] {
            app.search.query = word.into();
            app.perform_search_action(&ctx, DialogAction::Find(false))
                .unwrap();
        }
        input_frame(&ctx, &mut app, vec![]);
        for (key, expected) in [(Key::ArrowUp, "猫"), (Key::ArrowDown, "猫")] {
            input_frame(&ctx, &mut app, vec![key_event(key, egui::Modifiers::NONE)]);
            assert_eq!(app.search.query, expected);
        }
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::Backspace, egui::Modifiers::NONE)],
        );
        assert!(app.search.query.is_empty());
        for (key, expected) in [
            (Key::ArrowUp, "猫"),
            (Key::ArrowUp, "犬"),
            (Key::ArrowUp, "犬"),
            (Key::ArrowDown, "猫"),
            (Key::ArrowDown, ""),
        ] {
            input_frame(&ctx, &mut app, vec![key_event(key, egui::Modifiers::NONE)]);
            assert_eq!(app.search.query, expected);
        }
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::SHIFT)],
        );
        assert!(app.search.query.is_empty());
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        input_frame(&ctx, &mut app, vec![Event::Text("語".into())]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert_eq!(app.search.query, "猫語");
    }

    #[test]
    fn open_dialog_reads_other_windows_history_and_reexecution_promotes_entry() {
        let dir = std::env::temp_dir().join(format!("vz-ui-input-history-{}", std::process::id()));
        let file = dir.join("history.ini");
        let first_ctx = egui::Context::default();
        let second_ctx = egui::Context::default();
        let mut first = app_with_text("");
        let mut second = app_with_text("");
        first.history_file = Some(file.clone());
        second.history_file = Some(file.clone());
        first.open_search_dialog(SearchDialog::Find);
        second.open_search_dialog(SearchDialog::Find);
        input_frame(&second_ctx, &mut second, vec![]);

        for query in ["猫", "犬"] {
            first.search.query = query.into();
            first
                .perform_search_action(&first_ctx, DialogAction::Find(false))
                .unwrap();
        }
        for expected in ["犬", "猫"] {
            input_frame(
                &second_ctx,
                &mut second,
                vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
            );
            assert_eq!(second.search.query, expected);
        }
        assert_eq!(History::load_from(&file).queries, ["犬", "猫"]);
        input_frame(
            &second_ctx,
            &mut second,
            vec![key_event(Key::Enter, egui::Modifiers::NONE)],
        );

        let restarted_ctx = egui::Context::default();
        let mut restarted = app_with_text("");
        restarted.history_file = Some(file.clone());
        restarted.open_search_dialog(SearchDialog::Find);
        input_frame(&restarted_ctx, &mut restarted, vec![]);
        input_frame(
            &restarted_ctx,
            &mut restarted,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        assert_eq!(restarted.search.query, "猫");
        assert_eq!(History::load_from(&file).queries, ["猫", "犬"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replacement_history_belongs_to_the_replacement_field() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("猫");
        app.open_search_dialog(SearchDialog::Replace);
        app.search.query = "猫".into();
        app.search.replace = "犬".into();
        app.perform_search_action(&ctx, DialogAction::ReplaceAll)
            .unwrap();
        assert_eq!(app.cur_buf().text_lines(), ["犬"]);
        app.search.replace.clear();
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::Tab, egui::Modifiers::NONE)],
        );
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        assert_eq!(app.search.query, "猫");
        assert_eq!(app.search.replace, "犬");
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert!(app.search.replace.is_empty());
    }

    #[test]
    fn shift_enter_searches_up() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("猫\n猫\n猫");
        app.cur_buf_mut().set_cursor(1, 1);
        app.search.query = "猫".into();
        app.search.auto_close = false;
        app.open_search_dialog(SearchDialog::Find);
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::Enter, egui::Modifiers::SHIFT)],
        );
        assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
    }

    #[test]
    fn f3_repeats_search_and_f4_leaves_selection() {
        {
            let ctx = egui::Context::default();
            let mut app = app_with_text("最 猫\n猫\n猫");
            app.search.query = "猫".into();
            app.cur_buf_mut().set_cursor(0, 0);

            let next = || key_event(Key::F3, egui::Modifiers::NONE);
            input_frame(&ctx, &mut app, vec![next()]);
            let first = Some(((0, 2), (0, 3)));
            assert_eq!(app.cur_buf().selection_range(), first);
            input_frame(&ctx, &mut app, vec![next()]);
            assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F3, egui::Modifiers::SHIFT)],
            );
            assert_eq!(app.cur_buf().selection_range(), first);
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F4, egui::Modifiers::NONE)],
            );
            assert_eq!(app.cur_buf().selection_range(), first);
            assert!(app.filer_modal.is_none());
            assert_eq!(app.cur_buf().text_lines(), ["最 猫", "猫", "猫"]);
        }
    }

    #[test]
    fn f3_searches_in_both_find_and_replace_dialogs() {
        for dialog in [SearchDialog::Find, SearchDialog::Replace] {
            let ctx = egui::Context::default();
            let mut app = app_with_text("猫\n猫");
            app.cur_buf_mut().set_cursor(0, 1);
            app.search.query = "猫".into();
            app.search.auto_close = false;
            app.open_search_dialog(dialog);
            input_frame(&ctx, &mut app, vec![]);
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F3, egui::Modifiers::NONE)],
            );
            assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F3, egui::Modifiers::SHIFT)],
            );
            assert_eq!(app.cur_buf().selection_range(), Some(((0, 0), (0, 1))));
        }
    }

    #[test]
    fn alt_letter_does_not_type_into_dialog() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("猫");
        app.open_search_dialog(SearchDialog::Find);
        input_frame(&ctx, &mut app, vec![]);
        input_frame(&ctx, &mut app, vec![Event::Text("cat".into())]);
        input_frame(
            &ctx,
            &mut app,
            vec![
                key_event(Key::N, egui::Modifiers::ALT),
                Event::Text("n".into()),
            ],
        );
        assert_eq!(app.search.query, "cat");
    }

    #[test]
    fn reopening_find_keeps_regex_query_for_its_own_hit() {
        let mut app = app_with_text("a12 b3");
        app.search.query = r"\d+".into();
        app.search.options.regex = true;
        app.repeat_search(false);
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 1), (0, 3))));
        app.open_search_dialog(SearchDialog::Find);
        assert_eq!(app.search.query, r"\d+");
        app.search.close();
        app.cur_buf_mut().select_range((0, 4), (0, 5));
        app.open_search_dialog(SearchDialog::Find);
        assert_eq!(app.search.query, "b");
    }

    #[test]
    fn shift_f5_preserves_highlight_setting_until_a_new_search() {
        {
            let ctx = egui::Context::default();
            let mut app = app_with_text("猫 犬\n猫");
            app.open_search_dialog(SearchDialog::Find);
            app.search.query = "猫".into();
            input_frame(&ctx, &mut app, vec![]);
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::Enter, egui::Modifiers::NONE)],
            );
            assert!(app.search.highlight().is_some());
            let selection = app.cur_buf().selection_range();

            let toggle = || {
                let modifiers = egui::Modifiers::SHIFT;
                vec![
                    key_event(Key::F5, modifiers),
                    Event::Key {
                        key: Key::F5,
                        physical_key: Some(Key::F5),
                        pressed: false,
                        repeat: false,
                        modifiers,
                    },
                ]
            };
            input_frame(&ctx, &mut app, toggle());
            assert!(app.search.highlight().is_none());
            assert_eq!(app.cur_buf().selection_range(), selection);
            assert!(app.cur_slot().search_marks.is_none());

            input_frame(&ctx, &mut app, toggle());
            assert!(app.search.highlight().is_some());
            assert_eq!(app.cur_buf().selection_range(), selection);

            input_frame(&ctx, &mut app, toggle());
            assert!(app.search.highlight().is_none());
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F3, egui::Modifiers::NONE)],
            );
            assert_eq!(app.cur_buf().selection_range(), Some(((1, 0), (1, 1))));
            assert!(app.search.highlight().is_none());

            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::F3, egui::Modifiers::SHIFT)],
            );
            assert_eq!(app.cur_buf().selection_range(), selection);
            assert!(app.search.highlight().is_none());

            app.open_search_dialog(SearchDialog::Find);
            app.search.query = "犬".into();
            input_frame(&ctx, &mut app, vec![]);
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::Enter, egui::Modifiers::NONE)],
            );
            assert_eq!(app.cur_buf().selection_range(), Some(((0, 2), (0, 3))));
            let pattern = app.search.highlight().expect("新規検索でハイライトがオン");
            assert_eq!(highlight_ranges(pattern, "猫 犬", 0, 3), [(2, 3)]);
        }
    }

    #[test]
    fn search_highlights_hits_within_display_row() {
        let mut app = app_with_text("猫a猫\n犬");
        assert!(app.search.highlight().is_none());
        app.search.query = "猫".into();
        app.repeat_search(false);
        let pattern = app.search.highlight().expect("検索後はハイライトする");
        assert_eq!(highlight_ranges(pattern, "猫a猫", 0, 3), [(0, 1), (2, 3)]);
        // 折り返した 2 行目（桁 2..3）では、その行の先頭からの位置になる
        assert_eq!(highlight_ranges(pattern, "猫a猫", 2, 3), [(0, 1)]);
        assert!(highlight_ranges(pattern, "犬", 0, 1).is_empty());
        // 表示行をまたぐ一致は切り詰め、空一致は塗らない
        let regex = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let wide = SearchPattern::new("a猫|$", &regex).unwrap();
        assert_eq!(highlight_ranges(&wide, "猫a猫", 0, 2), [(1, 2)]);
        assert_eq!(highlight_ranges(&wide, "猫a猫", 2, 3), [(0, 1)]);
    }

    #[test]
    fn single_replace_selects_next_match() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("a a\na");
        app.open_search_dialog(SearchDialog::Replace);
        app.search.query = "a".into();
        app.search.replace = "bb".into();
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 0), (0, 1))));
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        assert_eq!(app.cur_buf().text_lines(), ["bb a", "a"]);
        assert_eq!(app.cur_buf().selection_range(), Some(((0, 3), (0, 4))));
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        app.perform_search_action(&ctx, DialogAction::Replace)
            .unwrap();
        assert_eq!(app.cur_buf().text_lines(), ["bb bb", "bb"]);
        assert!(!app.cur_buf().has_selection());
        // 空一致は置換後の位置で繰り返さない
        let mut app = app_with_text("x\ny");
        app.open_search_dialog(SearchDialog::Replace);
        app.search.query = "$".into();
        app.search.options.regex = true;
        app.search.replace = ";".into();
        // 再検索がオフ（既定）なので末尾で止まる
        for _ in 0..4 {
            app.perform_search_action(&ctx, DialogAction::Replace)
                .unwrap();
        }
        assert_eq!(app.cur_buf().text_lines(), ["x;", "y;"]);
    }

    #[test]
    fn scoped_replace_undo_and_display_row_jump() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("abcdefgh\nabc");
        app.cur_buf_mut().select_range((1, 0), (1, 3));
        app.open_search_dialog(SearchDialog::Replace);
        app.search.query = "abc".into();
        app.search.replace = "猫".into();
        app.search.selection_only = true;
        app.perform_search_action(&ctx, DialogAction::ReplaceAll)
            .unwrap();
        assert_eq!(app.cur_buf().text_lines(), ["abcdefgh", "猫"]);
        assert!(app.cur_buf_mut().undo());
        app.search.close();
        app.word_wrap = true;
        app.wrap_cols = 4;
        app.open_search_dialog(SearchDialog::Jump);
        app.search.display_row = true;
        app.search.line = "0".into();
        assert!(app.perform_search_action(&ctx, DialogAction::Jump).is_err());
        app.search.line = "2".into();
        app.perform_search_action(&ctx, DialogAction::Jump).unwrap();
        assert_eq!(app.cur_buf().cursor_pos(), (0, 4));
        assert!(!app.search.is_open());
    }

    #[test]
    fn grep_result_opens_exact_file_and_position() {
        let ctx = egui::Context::default();
        let mut app = app_with_text("");
        let root = std::env::temp_dir().join(format!("vz-ui-grep-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("sample.txt");
        fs::write(&path, "first\r\n字 猫").unwrap();
        app.open_search_dialog(SearchDialog::Find);
        app.search.query = "猫".into();
        app.perform_search_action(&ctx, DialogAction::Find(false))
            .unwrap();
        app.search.close();
        app.open_search_dialog(SearchDialog::Grep);
        app.search.query.clear();
        app.search.root = root.to_string_lossy().into_owned();
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        assert_eq!(app.search.query, "猫");
        app.search.query = "字|猫".into();
        app.search.options.regex = true;
        app.start_grep(&ctx).unwrap();
        app.search.root.clear();
        let job = app.search.grep_job.take().unwrap();
        app.search.results = Some(
            job.receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
        );
        app.perform_search_action(&ctx, DialogAction::OpenHit(0))
            .unwrap();
        assert_eq!(
            app.cur_buf().file_path.as_deref(),
            Some(canonical_or_self(&path).as_path())
        );
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&root).unwrap();
        assert_eq!(app.cur_buf().cursor_pos(), (1, 0));
        assert!(!app.search.is_open());

        app.open_search_dialog(SearchDialog::Find);
        app.search.query.clear();
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        assert_eq!(app.search.query, "字|猫");

        app.search.close();
        app.open_search_dialog(SearchDialog::Grep);
        app.search.root.clear();
        input_frame(&ctx, &mut app, vec![]);
        for _ in 0..4 {
            input_frame(
                &ctx,
                &mut app,
                vec![key_event(Key::Tab, egui::Modifiers::NONE)],
            );
        }
        input_frame(&ctx, &mut app, vec![]);
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowUp, egui::Modifiers::NONE)],
        );
        assert_eq!(app.search.root, root.to_string_lossy());
        input_frame(
            &ctx,
            &mut app,
            vec![key_event(Key::ArrowDown, egui::Modifiers::NONE)],
        );
        assert!(app.search.root.is_empty());
    }
}
