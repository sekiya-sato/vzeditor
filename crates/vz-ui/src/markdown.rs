mod code;
mod headings;
mod html;
mod images;
mod parser;
mod print;
mod render;
mod table;
mod text;

pub use headings::{collect_headings, find_heading, MdHeading};
pub use html::markdown_to_html;
pub(crate) use images::local_file_path;
pub use images::MdImageCache;
pub use parser::{parse_markdown, MdBlock};
pub use print::layout_markdown_print;
pub use render::{render_markdown_view, MdLayoutCache};
pub use text::MdText;

use code::MdCodeColors;
use parser::{MdAlert, MdAlign, MdInline};
use vz_core::buffer::TextPos;

/// 表示のために持つもの（バッファごと）
#[derive(Default)]
pub struct MdViewCache {
    /// 見えていないブロックを飛ばすための、前のフレームで測ったブロックの位置
    pub layout: MdLayoutCache,
    /// 画像だけの段落に表示する画像
    pub images: MdImageCache,
    /// コードブロックの色分け
    pub code: MdCodeColors,
    /// 選択範囲と検索の位置。最初に選択・検索したときに作る
    pub text: Option<MdText>,
    /// 見えるところまで送る位置（`text` の行・桁）
    pub reveal: Option<TextPos>,
}

impl MdViewCache {
    /// ブロックを作り直したとき（文書の変更）に、古い内容から作ったものを捨てる。
    pub fn clear(&mut self) {
        self.layout.clear();
        self.code.clear();
        self.text = None;
        self.reveal = None;
    }

    /// 表示した文字の写し。無ければ作る。
    pub fn text_mut(&mut self, blocks: &[MdBlock]) -> &mut MdText {
        self.text.get_or_insert_with(|| MdText::new(blocks))
    }
}
