//! Markdown を 1 つの HTML ファイルに書き出す。スタイルとローカルの画像は中に埋め込む。

use super::code::print_spans;
use super::images::local_file_path;
use super::{collect_headings, MdAlert, MdAlign, MdBlock, MdInline};
use std::fmt::Write;
use std::path::Path;
use vz_core::highlight::HighlightKind;

/// これより大きい画像は埋め込まず、元の場所を参照する（バイト）
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

const STYLE: &str = "\
body{max-width:960px;margin:2em auto;padding:0 1.5em;color:#222;background:#fff;\
font-family:system-ui,'Yu Gothic UI','Hiragino Sans','Noto Sans CJK JP',sans-serif;line-height:1.7}
h1,h2,h3,h4,h5,h6{line-height:1.35;margin:1.4em 0 .6em}
h1{color:#003c82;border-bottom:2px solid #5a8cc8}h2{color:#005496;border-bottom:1px solid #bec8d7}
h3{color:#965c00}h4,h5,h6{color:#285078}
a{color:#005ac8}img{max-width:100%}hr{border:0;border-top:1px solid #aaa}
code,pre{font-family:Consolas,'BIZ UDGothic',Menlo,monospace}
code{background:#ececec;color:#a03200;padding:.1em .3em;border-radius:3px}
pre{background:#f6f6f6;border:1px solid #bebebe;border-radius:4px;padding:.8em 1em;overflow-x:auto;line-height:1.45}
pre code{background:none;color:inherit;padding:0}
.k{color:#0046aa}.s{color:#a03c00}.c{color:#467850}.n{color:#7d2d96}.t{color:#007373}
.table{overflow-x:auto}table{border-collapse:collapse}th,td{border:1px solid #aab4c3;padding:.35em .7em}
th{background:#e6eef8;color:#005496}tr:nth-child(even) td{background:#f7f9fc}
blockquote{margin:1em 0;padding:.5em 1em;border-left:4px solid #5a8cc8;background:#f0f4fa;color:#3c3c54}
blockquote p{margin:0}.alert-title{font-weight:bold}
.note{border-color:#0969da}.note .alert-title{color:#0969da}
.tip{border-color:#1a7f37}.tip .alert-title{color:#1a7f37}
.important{border-color:#8250df}.important .alert-title{color:#8250df}
.warning{border-color:#9a6700}.warning .alert-title{color:#9a6700}
.caution{border-color:#cf222e}.caution .alert-title{color:#cf222e}
li.task{list-style:none}li.task input{margin:0 .4em 0 -1.4em}
";

/// `base` は Markdown ファイル（相対パスの画像の基準）、`color_code` はコードを色分けするか。
pub fn markdown_to_html(
    blocks: &[MdBlock],
    title: &str,
    base: Option<&Path>,
    color_code: bool,
) -> String {
    let mut out = String::from(
        "<!DOCTYPE html>\n<html lang=\"ja\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>",
    );
    push_escaped(&mut out, title);
    out.push_str("</title>\n<style>\n");
    out.push_str(STYLE);
    out.push_str("</style>\n</head>\n<body>\n");

    let headings = collect_headings(blocks);
    let mut headings = headings.iter();
    let mut lists = Vec::new();
    for block in blocks {
        match block {
            MdBlock::BulletItem {
                indent,
                task,
                inlines,
            } => {
                open_item(&mut out, &mut lists, *indent, "ul");
                match task {
                    Some(done) => {
                        out.push_str("<li class=\"task\"><input type=\"checkbox\" disabled");
                        out.push_str(if *done { " checked>" } else { ">" });
                    }
                    None => out.push_str("<li>"),
                }
                push_inlines(&mut out, inlines, base);
                continue;
            }
            MdBlock::OrderedItem {
                indent,
                number,
                inlines,
            } => {
                open_item(&mut out, &mut lists, *indent, "ol");
                match number.trim_end_matches('.').parse::<u32>() {
                    Ok(n) => {
                        let _ = write!(out, "<li value=\"{n}\">");
                    }
                    Err(_) => out.push_str("<li>"),
                }
                push_inlines(&mut out, inlines, base);
                continue;
            }
            _ => close_lists(&mut out, &mut lists),
        }
        match block {
            MdBlock::Heading { level, inlines } => {
                let _ = write!(out, "<h{level}");
                if let Some(heading) = headings.next() {
                    out.push_str(" id=\"");
                    push_escaped(&mut out, heading.id());
                    out.push('"');
                }
                out.push('>');
                push_inlines(&mut out, inlines, base);
                let _ = writeln!(out, "</h{level}>");
            }
            MdBlock::Paragraph(inlines) => {
                out.push_str("<p>");
                push_inlines(&mut out, inlines, base);
                out.push_str("</p>\n");
            }
            MdBlock::CodeBlock { lang, code } => {
                out.push_str("<pre><code>");
                let spans = if color_code {
                    print_spans(lang, code)
                } else {
                    Vec::new()
                };
                let mut pos = 0;
                for span in spans {
                    push_escaped(&mut out, &code[pos..span.bytes.start]);
                    let class = match span.kind {
                        HighlightKind::Keyword => 'k',
                        HighlightKind::String => 's',
                        HighlightKind::Comment => 'c',
                        HighlightKind::Number => 'n',
                        HighlightKind::Type => 't',
                    };
                    let _ = write!(out, "<span class=\"{class}\">");
                    push_escaped(&mut out, &code[span.bytes.clone()]);
                    out.push_str("</span>");
                    pos = span.bytes.end;
                }
                push_escaped(&mut out, &code[pos..]);
                out.push_str("</code></pre>\n");
            }
            MdBlock::BlockQuote {
                depth,
                alert,
                inlines,
            } => {
                let alert = alert.map(|alert| match alert {
                    MdAlert::Note => ("note", "Note"),
                    MdAlert::Tip => ("tip", "Tip"),
                    MdAlert::Important => ("important", "Important"),
                    MdAlert::Warning => ("warning", "Warning"),
                    MdAlert::Caution => ("caution", "Caution"),
                });
                out.push_str(&"<blockquote>".repeat(depth.saturating_sub(1)));
                match alert {
                    Some((class, title)) => {
                        let _ = write!(
                            out,
                            "<blockquote class=\"{class}\"><p class=\"alert-title\">{title}</p><p>"
                        );
                    }
                    None => out.push_str("<blockquote><p>"),
                }
                push_inlines(&mut out, inlines, base);
                out.push_str("</p>");
                out.push_str(&"</blockquote>".repeat((*depth).max(1)));
                out.push('\n');
            }
            MdBlock::HorizontalRule => out.push_str("<hr>\n"),
            MdBlock::Table {
                headers,
                aligns,
                rows,
            } => {
                out.push_str("<div class=\"table\"><table>\n");
                let mut push_row = |cells: &[Vec<MdInline>], tag: &str| {
                    out.push_str("<tr>");
                    for (c, cell) in cells.iter().enumerate() {
                        let align = match aligns.get(c) {
                            Some(MdAlign::Center) => " style=\"text-align:center\"",
                            Some(MdAlign::Right) => " style=\"text-align:right\"",
                            _ => "",
                        };
                        let _ = write!(out, "<{tag}{align}>");
                        push_inlines(&mut out, cell, base);
                        let _ = write!(out, "</{tag}>");
                    }
                    out.push_str("</tr>\n");
                };
                push_row(headers, "th");
                for row in rows {
                    push_row(row, "td");
                }
                out.push_str("</table></div>\n");
            }
            MdBlock::BulletItem { .. } | MdBlock::OrderedItem { .. } => {}
        }
    }
    close_lists(&mut out, &mut lists);
    out.push_str("</body>\n</html>\n");
    out
}

/// 開いているリスト（字下げと要素名）を、indent の項目を足せる状態にする。
fn open_item(
    out: &mut String,
    lists: &mut Vec<(usize, &'static str)>,
    indent: usize,
    tag: &'static str,
) {
    while let Some(&(top, top_tag)) = lists.last() {
        if top == indent && top_tag == tag {
            out.push_str("</li>\n");
            return;
        }
        if top < indent {
            break;
        }
        let _ = writeln!(out, "</li></{top_tag}>");
        lists.pop();
    }
    let _ = writeln!(out, "<{tag}>");
    lists.push((indent, tag));
}

fn close_lists(out: &mut String, lists: &mut Vec<(usize, &'static str)>) {
    while let Some((_, tag)) = lists.pop() {
        let _ = writeln!(out, "</li></{tag}>");
    }
}

fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn push_inlines(out: &mut String, inlines: &[MdInline], base: Option<&Path>) {
    let wrap = |out: &mut String, tag: &str, children: &[MdInline]| {
        let _ = write!(out, "<{tag}>");
        push_inlines(out, children, base);
        let _ = write!(out, "</{tag}>");
    };
    for node in inlines {
        match node {
            MdInline::Text(text) => push_escaped(out, text),
            MdInline::LineBreak => out.push_str("<br>\n"),
            MdInline::Bold(children) => wrap(out, "strong", children),
            MdInline::Italic(children) => wrap(out, "em", children),
            MdInline::BoldItalic(children) => {
                out.push_str("<strong>");
                wrap(out, "em", children);
                out.push_str("</strong>");
            }
            MdInline::Strikethrough(children) => wrap(out, "del", children),
            MdInline::Code(code) => {
                out.push_str("<code>");
                push_escaped(out, code);
                out.push_str("</code>");
            }
            MdInline::Link { label, url } => {
                let safe = is_safe_url(url);
                if safe {
                    out.push_str("<a href=\"");
                    push_escaped(out, url);
                    out.push_str("\">");
                }
                if label.is_empty() {
                    push_escaped(out, url);
                } else {
                    push_inlines(out, label, base);
                }
                if safe {
                    out.push_str("</a>");
                }
            }
            MdInline::Image { alt, url } => {
                if !is_safe_url(url) {
                    push_escaped(out, alt);
                    continue;
                }
                out.push_str("<img src=\"");
                if !push_image_data(out, base, url) {
                    push_escaped(out, url);
                }
                out.push_str("\" alt=\"");
                push_escaped(out, alt);
                out.push_str("\">");
            }
        }
    }
}

/// 開くとスクリプトが動く `javascript:` などを除く。
fn is_safe_url(url: &str) -> bool {
    let end = url.find(['/', '?', '#']).unwrap_or(url.len());
    match url[..end].split_once(':') {
        Some((scheme, _)) => {
            // 1 文字は Windows のドライブ名
            scheme.len() == 1
                || ["http", "https", "mailto", "tel", "ftp", "file"]
                    .iter()
                    .any(|ok| scheme.eq_ignore_ascii_case(ok))
        }
        None => true,
    }
}

/// ローカルの画像を data URL で埋め込む。Web 上・見つからない・画像でないものは false。
fn push_image_data(out: &mut String, base: Option<&Path>, url: &str) -> bool {
    let Some(path) = local_file_path(base, url) else {
        return false;
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpeg",
        "gif" => "gif",
        "webp" => "webp",
        "bmp" => "bmp",
        "svg" => "svg+xml",
        _ => return false,
    };
    let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_IMAGE_BYTES);
    let Some(bytes) = small.then(|| std::fs::read(&path).ok()).flatten() else {
        return false;
    };
    let _ = write!(out, "data:image/{mime};base64,");
    push_base64(out, &bytes);
    true
}

fn push_base64(out: &mut String, bytes: &[u8]) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse_markdown;
    use super::*;

    fn html(text: &str, base: Option<&Path>) -> String {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let all = markdown_to_html(&parse_markdown(&lines), "題 <名>", base, true);
        assert!(all.contains("<title>題 &lt;名&gt;</title>"));
        let body = all.split_once("<body>\n").unwrap().1;
        body.strip_suffix("</body>\n</html>\n").unwrap().to_string()
    }

    #[test]
    fn blocks_become_html() {
        assert_eq!(
            html("## A & B\n\n[b](#a--b) **c** `<d>`  \ne\n\n---\n", None),
            "<h2 id=\"a--b\">A &amp; B</h2>\n<p><a href=\"#a--b\">b</a> <strong>c</strong> <code>&lt;d&gt;</code><br>\ne</p>\n<hr>\n"
        );
        assert_eq!(
            html("> [!TIP]\n> x\n\n>> y\n", None),
            "<blockquote class=\"tip\"><p class=\"alert-title\">Tip</p><p>x</p></blockquote>\n<blockquote><blockquote><p>y</p></blockquote></blockquote>\n"
        );
        assert_eq!(
            html("|a|b|\n|--|-:|\n|1|2|\n", None),
            "<div class=\"table\"><table>\n<tr><th>a</th><th style=\"text-align:right\">b</th></tr>\n<tr><td>1</td><td style=\"text-align:right\">2</td></tr>\n</table></div>\n"
        );
        let code = html("```rust\nfn a<T>() {}\n```\n", None);
        assert!(code.contains("class=\"k\">fn</span>"), "{code}");
        assert!(code.contains("&lt;"), "{code}");
    }

    #[test]
    fn lists_are_nested_and_closed() {
        assert_eq!(
            html("- a\n  - b\n- [x] c\n\n3. d\n\nx\n", None),
            "<ul>\n<li>a<ul>\n<li>b</li></ul>\n</li>\n<li class=\"task\"><input type=\"checkbox\" disabled checked>c</li></ul>\n<ol>\n<li value=\"3\">d</li></ol>\n<p>x</p>\n"
        );
    }

    #[test]
    fn unsafe_links_are_dropped_and_local_images_embedded() {
        assert_eq!(
            html("[a](javascript:x) ![i](JavaScript:y) [c](C:/a.md)\n", None),
            "<p>a i <a href=\"C:/a.md\">c</a></p>\n"
        );
        let dir = std::env::temp_dir().join(format!("vz_md_html_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"abcd").unwrap();
        let body = html(
            "![図](a.png) ![x](none.png) ![w](https://e.com/w.png)\n",
            Some(&dir.join("x.md")),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            body,
            "<p><img src=\"data:image/png;base64,YWJjZA==\" alt=\"図\"> <img src=\"none.png\" alt=\"x\"> <img src=\"https://e.com/w.png\" alt=\"w\"></p>\n"
        );
    }
}
