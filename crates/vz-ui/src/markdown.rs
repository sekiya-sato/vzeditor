mod code;
mod headings;
mod images;
mod parser;
mod print;
mod render;

pub use headings::{collect_headings, find_heading, MdHeading};
pub(crate) use images::local_file_path;
pub use images::MdImageCache;
pub use parser::{parse_markdown, MdBlock};
pub use print::layout_markdown_print;
pub use render::{render_markdown_view, MdLayoutCache};

use code::MdCodeColors;
use parser::{MdAlert, MdAlign, MdInline};

/// 表示のために持つもの（バッファごと）
#[derive(Default)]
pub struct MdViewCache {
    /// 見えていないブロックを飛ばすための、前のフレームで測ったブロックの位置
    pub layout: MdLayoutCache,
    /// 画像だけの段落に表示する画像
    pub images: MdImageCache,
    /// コードブロックの色分け
    pub code: MdCodeColors,
}
