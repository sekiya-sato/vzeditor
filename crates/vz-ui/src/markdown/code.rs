//! コードブロックの色分け。構文解析は別スレッドで行い、終わるまでは単色で表示する。

use super::render::MD_TEXT_BODY;
use crate::app::theme::syntax_color;
use eframe::egui::{self, text::LayoutJob, Color32, FontId, TextFormat};
use std::collections::{hash_map::Entry, HashMap};
use std::sync::mpsc::{channel, Receiver, Sender};
use vz_core::highlight::{code_syntax, highlight_code, HighlightSpan};

/// これより大きいコードブロックは色分けしない（バイト）
const MAX_COLOR_BYTES: usize = 256 * 1024;

/// 解析の終わったブロックの番号と色分け
type Colored = (usize, Vec<HighlightSpan>);

struct Request {
    block: usize,
    syntax: &'static str,
    code: String,
}

/// 色分けの結果（バッファごと）。ブロックの番号で引く。
#[derive(Default)]
pub struct MdCodeColors {
    disabled: bool,
    /// 依頼したブロック。結果が届くまでは空
    blocks: HashMap<usize, Vec<HighlightSpan>>,
    worker: Option<(Sender<Request>, Receiver<Colored>)>,
}

impl MdCodeColors {
    /// シンタックスハイライトの設定を反映する。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.disabled = !enabled;
    }

    /// ブロックを作り直したとき（文書の変更）に結果を捨てる。処理中の結果も受け取らない。
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.worker = None;
    }

    /// 解析の終わった結果を受け取る。
    pub(super) fn poll(&mut self) {
        if let Some((_, results)) = &self.worker {
            while let Ok((block, spans)) = results.try_recv() {
                self.blocks.insert(block, spans);
            }
        }
    }

    /// ブロックの色分け。まだ解析していなければ始め、終わるまでは空を返す。
    pub(super) fn spans(
        &mut self,
        ctx: &egui::Context,
        block: usize,
        lang: &str,
        code: &str,
    ) -> &[HighlightSpan] {
        if self.disabled {
            return &[];
        }
        if let Entry::Vacant(entry) = self.blocks.entry(block) {
            let Some(syntax) = color_syntax(lang, code) else {
                return &[];
            };
            entry.insert(Vec::new());
            let (requests, _) = self.worker.get_or_insert_with(|| start_worker(ctx.clone()));
            // ワーカーが止まっていれば単色のまま表示する
            let _ = requests.send(Request {
                block,
                syntax,
                code: code.to_string(),
            });
        }
        self.blocks.get(&block).map_or(&[], Vec::as_slice)
    }
}

fn start_worker(ctx: egui::Context) -> (Sender<Request>, Receiver<Colored>) {
    let (requests, receive) = channel::<Request>();
    let (send, results) = channel();
    std::thread::spawn(move || {
        for request in receive {
            let spans = highlight_code(request.syntax, &request.code);
            // 受け取る側が文書を作り直した・閉じたら終わる
            if send.send((request.block, spans)).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (requests, results)
}

fn color_syntax(lang: &str, code: &str) -> Option<&'static str> {
    (code.len() <= MAX_COLOR_BYTES)
        .then(|| code_syntax(lang))
        .flatten()
}

/// 印刷用にその場で解析する。
pub(super) fn print_spans(lang: &str, code: &str) -> Vec<HighlightSpan> {
    color_syntax(lang, code).map_or_else(Vec::new, |syntax| highlight_code(syntax, code))
}

/// コードを色分けして job に足す。spans に無い範囲は本文の色。
pub(super) fn append_code(job: &mut LayoutJob, code: &str, spans: &[HighlightSpan], size: f32) {
    let mut append = |text: &str, color: Color32| {
        job.append(
            text,
            0.0,
            TextFormat {
                font_id: FontId::monospace(size),
                color,
                ..Default::default()
            },
        );
    };
    let mut pos = 0;
    for span in spans {
        if pos < span.bytes.start {
            append(&code[pos..span.bytes.start], MD_TEXT_BODY);
        }
        append(&code[span.bytes.clone()], syntax_color(span.kind));
        pos = span.bytes.end;
    }
    // 空のコードも 1 行分の高さを取る
    if pos < code.len() || pos == 0 {
        append(&code[pos..], MD_TEXT_BODY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colored_code_keeps_the_text() {
        let code = "// 注釈\nfn main() { let s = \"あ\"; }\n\n";
        let mut job = LayoutJob::default();
        append_code(&mut job, code, &print_spans("rust", code), 14.0);
        assert_eq!(job.text, code);
        assert!(job.sections.len() > 3);
        assert_ne!(job.sections[0].format.color, MD_TEXT_BODY);

        // 対応しない言語・空のコードは単色の 1 区間
        for (lang, code) in [("text", "fn main"), ("rust", "")] {
            let mut job = LayoutJob::default();
            append_code(&mut job, code, &print_spans(lang, code), 14.0);
            assert_eq!(job.sections.len(), 1, "{lang}");
        }
    }

    #[test]
    fn worker_colors_arrive_and_setting_is_respected() {
        let ctx = egui::Context::default();
        let mut colors = MdCodeColors::default();
        assert!(colors.spans(&ctx, 3, "rust", "fn a() {}").is_empty());
        let start = std::time::Instant::now();
        while colors.spans(&ctx, 3, "rust", "fn a() {}").is_empty() {
            assert!(start.elapsed().as_secs() < 30, "色分けが届かない");
            std::thread::sleep(std::time::Duration::from_millis(5));
            colors.poll();
        }
        colors.set_enabled(false);
        assert!(colors.spans(&ctx, 3, "rust", "fn a() {}").is_empty());
        colors.set_enabled(true);
        colors.clear();
        assert!(colors.blocks.is_empty());
    }
}
