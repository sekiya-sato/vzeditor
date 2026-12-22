//! 見出しの一覧（目次）と、ページ内リンク（`#見出し`）の ID。ID は GitHub と同じ規則で作る。

use super::images::percent_decode;
use super::{MdBlock, MdInline};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdHeading {
    /// ブロックの番号
    pub block: usize,
    pub level: u8,
    /// 装飾を除いた文字
    pub text: String,
    /// リンク先の ID（同じ見出しの 2 つ目からは `-1`・`-2`… を付ける）
    id: String,
}

impl MdHeading {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// 文書の見出しを上から順に集める。
pub fn collect_headings(blocks: &[MdBlock]) -> Vec<MdHeading> {
    // ID → 次に付ける番号
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut headings = Vec::new();
    for (block, item) in blocks.iter().enumerate() {
        let MdBlock::Heading { level, inlines } = item else {
            continue;
        };
        let mut text = String::new();
        push_plain_text(inlines, &mut text);
        let text = text.trim().to_string();
        let base = heading_id(&text);
        let mut id = base.clone();
        while used.contains_key(&id) {
            let n = used.entry(base.clone()).or_default();
            *n += 1;
            id = format!("{base}-{n}");
        }
        used.insert(id.clone(), 0);
        headings.push(MdHeading {
            block,
            level: *level,
            text,
            id,
        });
    }
    headings
}

/// `#` の後ろの文字（`%XX` 可）が指す見出し。大文字・小文字は区別しない。
pub fn find_heading<'a>(headings: &'a [MdHeading], fragment: &str) -> Option<&'a MdHeading> {
    let id = percent_decode(fragment.trim()).to_lowercase();
    headings.iter().find(|h| h.id == id)
}

/// 小文字にして、空白を `-` に変え、文字・数字・`-`・`_` 以外を除く。
fn heading_id(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            _ => c.is_alphanumeric().then_some(c),
        })
        .collect()
}

fn push_plain_text(inlines: &[MdInline], out: &mut String) {
    for node in inlines {
        match node {
            MdInline::Text(text) | MdInline::Code(text) => out.push_str(text),
            MdInline::LineBreak => out.push(' '),
            MdInline::Bold(children)
            | MdInline::Italic(children)
            | MdInline::BoldItalic(children)
            | MdInline::Strikethrough(children)
            | MdInline::Link {
                label: children, ..
            } => push_plain_text(children, out),
            MdInline::Image { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse_markdown;
    use super::*;

    fn headings(text: &str) -> Vec<MdHeading> {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        collect_headings(&parse_markdown(&lines))
    }

    #[test]
    fn heading_ids_follow_github_rules() {
        let list = headings(
            "# Hello, World!\n\n本文\n\n## 2. キー操作（`Ctrl+P`）\n\n### **snake_case** & [link](https://x)\n\n```\n# コード\n```\n",
        );
        let ids: Vec<_> = list.iter().map(|h| (h.level, h.id.as_str())).collect();
        assert_eq!(
            ids,
            [
                (1, "hello-world"),
                (2, "2-キー操作ctrlp"),
                (3, "snake_case--link")
            ]
        );
        assert_eq!(list[1].text, "2. キー操作（Ctrl+P）");
        assert_eq!(list[1].block, 2);
    }

    #[test]
    fn duplicate_headings_get_numbered_ids() {
        let list = headings("# 例\n# 例\n# 例-1\n# 例\n");
        let ids: Vec<_> = list.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["例", "例-1", "例-1-1", "例-2"]);
        assert_eq!(find_heading(&list, "%E4%BE%8B-2").unwrap().block, 3);
        assert!(find_heading(&list, "無い").is_none());
        let list = headings("# Setup\n");
        assert!(find_heading(&list, "SETUP").is_some());
    }
}
