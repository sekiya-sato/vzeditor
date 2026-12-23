#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdInline {
    Text(String),
    LineBreak,
    Bold(Vec<MdInline>),
    Italic(Vec<MdInline>),
    BoldItalic(Vec<MdInline>),
    Strikethrough(Vec<MdInline>),
    Code(String),
    Link { label: Vec<MdInline>, url: String },
    Image { alt: String, url: String },
}

/// 表の列の文字揃え（区切り行の `:---:`・`---:`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MdAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// GitHub の注意書きの種類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdAlert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        inlines: Vec<MdInline>,
    },
    Paragraph(Vec<MdInline>),
    CodeBlock {
        lang: String,
        code: String,
    },
    BulletItem {
        indent: usize,
        task: Option<bool>,
        inlines: Vec<MdInline>,
    },
    OrderedItem {
        indent: usize,
        number: String,
        inlines: Vec<MdInline>,
    },
    BlockQuote {
        depth: usize,
        /// GitHub の注意書き（`> [!NOTE]` など）
        alert: Option<MdAlert>,
        inlines: Vec<MdInline>,
    },
    HorizontalRule,
    Table {
        headers: Vec<Vec<MdInline>>,
        /// 列ごとの文字揃え（headers と同じ数）
        aligns: Vec<MdAlign>,
        rows: Vec<Vec<Vec<MdInline>>>,
    },
}

/// Parse lines of a Markdown buffer into structured blocks.
pub fn parse_markdown(lines: &[String]) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    let total = lines.len();

    if let Some((table, end)) = parse_front_matter(lines) {
        blocks.push(table);
        i = end;
    }

    while i < total {
        let raw = &lines[i];
        let trimmed = raw.trim();

        // Skip empty lines
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Skip HTML comments <!-- ... -->
        if trimmed.starts_with("<!--") {
            // 開始の `<!--` と重なる `<!-->` も閉じたコメントとする
            let mut close = comment_len(trimmed).map(|n| &trimmed[n..]);
            i += 1;
            while close.is_none() && i < total {
                close = lines[i].split_once("-->").map(|(_, rest)| rest.trim());
                i += 1;
            }
            // 閉じた後ろに書かれた本文は表示する
            let inlines = parse_inlines(close.unwrap_or("").trim());
            if !inlines.is_empty() {
                blocks.push(MdBlock::Paragraph(inlines));
            }
            continue;
        }

        // 1. Fenced code block (``` or ~~~)
        if let Some((fence_char, fence_len, lang)) = parse_fence_open(trimmed) {
            let mut code_lines = Vec::new();
            i += 1;
            while i < total {
                let candidate = lines[i].trim();
                if is_fence_close(candidate, fence_char, fence_len) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i].as_str());
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang: lang.to_string(),
                code: code_lines.join("\n"),
            });
            continue;
        }

        // 2. ATX Heading (# .. ######)
        if let Some((level, content)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                inlines: parse_inlines(content),
            });
            i += 1;
            continue;
        }

        // 3. Horizontal rule (---, ***, ___)
        if is_horizontal_rule(trimmed) {
            blocks.push(MdBlock::HorizontalRule);
            i += 1;
            continue;
        }

        // 4. Pipe table (header row + delimiter row)
        if i + 1 < total && looks_like_table_row(trimmed) && is_table_delimiter(lines[i + 1].trim())
        {
            let header_cells = split_table_cells(trimmed);
            let col_count = header_cells.len();
            let headers = header_cells.iter().map(|c| parse_inlines(c)).collect();
            let mut aligns: Vec<MdAlign> = split_table_cells(lines[i + 1].trim())
                .iter()
                .map(|c| cell_align(c))
                .collect();
            aligns.resize(col_count, MdAlign::Left);
            i += 2;
            let mut rows = Vec::new();
            while i < total {
                let row_trimmed = lines[i].trim();
                if row_trimmed.is_empty() || !looks_like_table_row(row_trimmed) {
                    break;
                }
                let mut cells = split_table_cells(row_trimmed);
                cells.resize(col_count, String::new());
                rows.push(cells.iter().map(|c| parse_inlines(c)).collect());
                i += 1;
            }
            blocks.push(MdBlock::Table {
                headers,
                aligns,
                rows,
            });
            continue;
        }

        // 5. Blockquote (> ...)
        if let Some((depth, first_text)) = parse_blockquote_line(trimmed) {
            // 1 行目が `[!NOTE]` などなら注意書き。中身が無ければ普通の引用
            let mut alert = parse_alert(first_text).filter(|_| depth == 1);
            let mut quote_inlines = if alert.is_some() {
                Vec::new()
            } else {
                parse_inlines(first_text)
            };
            i += 1;
            while i < total {
                let next_trimmed = lines[i].trim();
                if let Some((next_depth, next_text)) = parse_blockquote_line(next_trimmed) {
                    if next_depth == depth {
                        if !next_text.is_empty() {
                            if !quote_inlines.is_empty() {
                                quote_inlines.push(MdInline::LineBreak);
                            }
                            quote_inlines.extend(parse_inlines(next_text));
                        }
                        i += 1;
                        continue;
                    }
                }
                break;
            }
            if quote_inlines.is_empty() && alert.take().is_some() {
                quote_inlines = parse_inlines(first_text);
            }
            blocks.push(MdBlock::BlockQuote {
                depth,
                alert,
                inlines: quote_inlines,
            });
            continue;
        }

        // 6. Unordered list item (- / * / +) with optional task checkbox
        if let Some((indent, task, content)) = parse_bullet_item(raw) {
            let inlines = parse_list_item(lines, &mut i, content);
            blocks.push(MdBlock::BulletItem {
                indent,
                task,
                inlines,
            });
            continue;
        }

        // 7. Ordered list item (1. / 2) ...)
        if let Some((indent, number, content)) = parse_ordered_item(raw) {
            let inlines = parse_list_item(lines, &mut i, content);
            blocks.push(MdBlock::OrderedItem {
                indent,
                number: format!("{number}."),
                inlines,
            });
            continue;
        }

        // 8. Paragraph: collect consecutive plain lines
        let mut para_inlines = Vec::new();
        let mut first = true;
        let mut prev_hard_break = false;
        // 空行を挟まずにリストの項目へ続く行なら、次の番号の行は同じリストの項目
        let follows_item = i > 0
            && !lines[i - 1].trim().is_empty()
            && matches!(
                blocks.last(),
                Some(MdBlock::BulletItem { .. } | MdBlock::OrderedItem { .. })
            );
        while i < total {
            let line_raw = &lines[i];
            let line_trimmed = line_raw.trim();
            if line_trimmed.is_empty() {
                break;
            }
            // 段落の途中から始まる番号付きリストは 1 番だけ（「…は\n14. 番目」を項目にしない）
            let number_in_text = !follows_item
                && parse_ordered_item(line_raw).is_some_and(|(_, number, _)| number != "1");
            if !first && !number_in_text && is_block_starter(line_raw, line_trimmed) {
                break;
            }
            // Also break if a table starts on this line
            if !first
                && i + 1 < total
                && looks_like_table_row(line_trimmed)
                && is_table_delimiter(lines[i + 1].trim())
            {
                break;
            }

            if !first {
                if prev_hard_break {
                    para_inlines.push(MdInline::LineBreak);
                } else {
                    push_soft_space(&mut para_inlines, line_trimmed);
                }
            }
            para_inlines.extend(parse_inlines(line_trimmed));
            prev_hard_break = line_raw.ends_with("  ");
            first = false;
            i += 1;
        }
        if !para_inlines.is_empty() {
            blocks.push(MdBlock::Paragraph(para_inlines));
        }
    }

    blocks
}

/// 文書の先頭にある YAML フロントマター（`---` から `---` か `...` まで）を、項目と値の表にする。
/// 戻り値は表と、本文の始まる行。`項目: 値` で始まらなければフロントマターとみなさない。
fn parse_front_matter(lines: &[String]) -> Option<(MdBlock, usize)> {
    if lines.first()?.trim_end() != "---" {
        return None;
    }
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    let mut end = None;
    for (i, line) in lines.iter().enumerate().skip(1) {
        let line = line.trim_end();
        if line == "---" || line == "..." {
            end = Some(i + 1);
            break;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 字下げした行と `- 値` は前の項目の続き
        if line.starts_with([' ', '\t', '-']) {
            let (_, values) = rows.last_mut()?;
            values.push(yaml_text(line.trim_start().trim_start_matches("- ")));
            continue;
        }
        let (key, value) = line.split_once(':')?;
        if !value.is_empty() && !value.starts_with([' ', '\t']) {
            return None;
        }
        let value = value.trim();
        // 複数行の値の記号は表示しない
        let values = if value.is_empty() || matches!(value, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            Vec::new()
        } else {
            vec![yaml_text(value)]
        };
        rows.push((yaml_text(key.trim()), values));
    }
    let end = end.filter(|_| !rows.is_empty())?;
    let cell = |text: String| vec![MdInline::Text(text)];
    let table = MdBlock::Table {
        headers: vec![cell("項目".into()), cell("値".into())],
        aligns: vec![MdAlign::Left; 2],
        rows: rows
            .into_iter()
            .map(|(key, values)| vec![cell(key), cell(values.join(", "))])
            .collect(),
    };
    Some((table, end))
}

/// 全体を囲む引用符を外す。
fn yaml_text(value: &str) -> String {
    ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value)
        .to_string()
}

/// リストの項目 `lines[*i]`（本文 `content`）と、字下げした続きの行を読む。`*i` は次の行へ進む。
fn parse_list_item(lines: &[String], i: &mut usize, content: &str) -> Vec<MdInline> {
    let mut inlines = parse_inlines(content);
    let mut hard_break = lines[*i].ends_with("  ");
    *i += 1;
    // Attach indented continuation lines that are not new list items or block starters
    while let Some(cont_raw) = lines.get(*i) {
        let cont_trimmed = cont_raw.trim();
        if cont_trimmed.is_empty() || is_block_starter(cont_raw, cont_trimmed) {
            break;
        }
        if count_leading_spaces(cont_raw) < 2 {
            break;
        }
        if hard_break {
            inlines.push(MdInline::LineBreak);
        } else {
            push_soft_space(&mut inlines, cont_trimmed);
        }
        inlines.extend(parse_inlines(cont_trimmed));
        hard_break = cont_raw.ends_with("  ");
        *i += 1;
    }
    inlines
}

fn push_soft_space(inlines: &mut Vec<MdInline>, next_text: &str) {
    let needs_space = next_text.chars().next().is_some_and(|c| c.is_ascii());
    if needs_space {
        inlines.push(MdInline::Text(" ".to_string()));
    }
}

fn is_block_starter(raw: &str, trimmed: &str) -> bool {
    trimmed.starts_with("<!--")
        || parse_fence_open(trimmed).is_some()
        || parse_heading(trimmed).is_some()
        || is_horizontal_rule(trimmed)
        || parse_blockquote_line(trimmed).is_some()
        || parse_bullet_item(raw).is_some()
        || parse_ordered_item(raw).is_some()
}

fn count_leading_spaces(s: &str) -> usize {
    let mut n = 0usize;
    for c in s.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4,
            _ => break,
        }
    }
    n
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim();
    // Backtick info string cannot contain backticks
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count, rest))
}

fn is_fence_close(trimmed: &str, fence_char: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    // 閉じの # は前に空白があるときだけ外す（「# C#」の # は本文）
    let content = rest.trim();
    let body = content.trim_end_matches('#');
    let content = if body.is_empty() || body.ends_with([' ', '\t']) {
        body.trim_end()
    } else {
        content
    };
    Some((hashes as u8, content))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for c in trimmed.chars() {
        if c == ' ' || c == '\t' {
            continue;
        }
        if c == '-' || c == '*' || c == '_' {
            match marker {
                None => {
                    marker = Some(c);
                    count = 1;
                }
                Some(m) if m == c => count += 1,
                Some(_) => return false,
            }
        } else {
            return false;
        }
    }
    count >= 3
}

fn parse_blockquote_line(trimmed: &str) -> Option<(usize, &str)> {
    if !trimmed.starts_with('>') {
        return None;
    }
    let mut rest = trimmed;
    let mut depth = 0usize;
    while let Some(after) = rest.strip_prefix('>') {
        depth += 1;
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    Some((depth, rest.trim_end()))
}

/// `[!NOTE]` などの注意書きの種類（大文字・小文字は区別しない）。
fn parse_alert(text: &str) -> Option<MdAlert> {
    let name = text.trim().strip_prefix("[!")?.strip_suffix(']')?;
    [
        ("note", MdAlert::Note),
        ("tip", MdAlert::Tip),
        ("important", MdAlert::Important),
        ("warning", MdAlert::Warning),
        ("caution", MdAlert::Caution),
    ]
    .into_iter()
    .find(|(alias, _)| name.eq_ignore_ascii_case(alias))
    .map(|(_, alert)| alert)
}

fn parse_bullet_item(raw: &str) -> Option<(usize, Option<bool>, &str)> {
    let spaces = count_leading_spaces(raw);
    let trimmed = raw.trim_start();
    let mut chars = trimmed.chars();
    let marker = chars.next()?;
    if marker != '-' && marker != '*' && marker != '+' {
        return None;
    }
    let after_marker = chars.as_str();
    let content = after_marker
        .strip_prefix(' ')
        .or_else(|| after_marker.strip_prefix('\t'))?;
    let indent = spaces / 2;

    if let Some(rest) = content.strip_prefix("[ ] ") {
        return Some((indent, Some(false), rest.trim()));
    }
    if let Some(rest) = content
        .strip_prefix("[x] ")
        .or_else(|| content.strip_prefix("[X] "))
    {
        return Some((indent, Some(true), rest.trim()));
    }

    Some((indent, None, content.trim()))
}

/// 番号付きリストの項目なら (字下げ, 番号の数字, 本文)。
fn parse_ordered_item(raw: &str) -> Option<(usize, &str, &str)> {
    let spaces = count_leading_spaces(raw);
    let trimmed = raw.trim_start();
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || digits_len > 9 {
        return None;
    }
    let after_digits = &trimmed[digits_len..];
    let sep = after_digits.as_bytes().first().copied()?;
    if sep != b'.' && sep != b')' {
        return None;
    }
    let after_sep = &after_digits[1..];
    let content = after_sep
        .strip_prefix(' ')
        .or_else(|| after_sep.strip_prefix('\t'))?;
    Some((spaces / 2, &trimmed[..digits_len], content.trim()))
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|') && trimmed.len() >= 3
}

fn is_table_delimiter(trimmed: &str) -> bool {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    let cells = split_table_cells(trimmed);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let c = cell.trim();
            !c.is_empty()
                && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                && c.contains('-')
        })
}

/// 表の行をセルに分ける。`\|` は区切りにせず `|` の文字にする（インラインコードの中も同じ）。
fn split_table_cells(trimmed: &str) -> Vec<String> {
    let s = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut cell = String::new();
    for c in s.chars() {
        if c != '|' {
            cell.push(c);
        } else if cell.ends_with('\\') {
            cell.pop();
            cell.push('|');
        } else {
            cells.push(cell.trim().to_string());
            cell.clear();
        }
    }
    // 行末の区切りの後ろはセルにしない
    if !cell.is_empty() || cells.is_empty() {
        cells.push(cell.trim().to_string());
    }
    cells
}

/// 表の区切り行のセル（`---`・`:---:`・`---:`）が表す文字揃え。
fn cell_align(cell: &str) -> MdAlign {
    match (cell.starts_with(':'), cell.ends_with(':')) {
        (true, true) => MdAlign::Center,
        (false, true) => MdAlign::Right,
        _ => MdAlign::Left,
    }
}

/// `<!--` で始まる文字列の、`-->` までのコメントの長さ。閉じていなければ None。
fn comment_len(s: &str) -> Option<usize> {
    s.starts_with("<!--")
        .then(|| s[2..].find("-->").map(|end| 2 + end + 3))?
}

/// Parse inline Markdown spans (bold, italic, inline code, links, images, strikethrough).
pub fn parse_inlines(input: &str) -> Vec<MdInline> {
    parse_inlines_with(input, true)
}

type WrapInlines = fn(Vec<MdInline>) -> MdInline;

/// 前後を同じ記号で囲む装飾（長い記号から調べる）
const STYLED: [(&str, WrapInlines); 4] = [
    ("***", MdInline::BoldItalic),
    ("**", MdInline::Bold),
    ("__", MdInline::Bold),
    ("~~", MdInline::Strikethrough),
];

/// 閉じる記号がこの先に無いと分かった記号。閉じない記号が続く長い行で、行末までの検索を
/// 繰り返さない。リンクなど記号の区切り方が検索と違うものを読んだら `clear` する。
#[derive(Default)]
struct Unclosed(Vec<&'static str>);

impl Unclosed {
    fn find(
        &mut self,
        s: &str,
        delim: &'static str,
        find: fn(&str, &str) -> Option<usize>,
    ) -> Option<usize> {
        if self.0.contains(&delim) {
            return None;
        }
        let end = find(s, delim);
        if end.is_none() {
            self.0.push(delim);
        }
        end
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// `bare_urls` は裸の URL をリンクにするか（リンクの文字の中ではしない）。
fn parse_inlines_with(input: &str, bare_urls: bool) -> Vec<MdInline> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut unclosed = Unclosed::default();

    let flush_buf = |buf: &mut String, out: &mut Vec<MdInline>| {
        if !buf.is_empty() {
            out.push(MdInline::Text(std::mem::take(buf)));
        }
    };

    while i < len {
        // 1. Backslash escape
        if bytes[i] == b'\\' && i + 1 < len {
            let next_ch = input[i + 1..].chars().next().unwrap();
            if next_ch.is_ascii_punctuation() {
                buf.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
        }

        // 2. Inline code (`...` or ``...``)
        if bytes[i] == b'`' {
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let delim = &input[i..i + tick_count];
            if let Some(rel_end) = input[i + tick_count..].find(delim) {
                let code_slice = &input[i + tick_count..i + tick_count + rel_end];
                flush_buf(&mut buf, &mut out);
                out.push(MdInline::Code(code_slice.trim().to_string()));
                i = i + tick_count + rel_end + tick_count;
                continue;
            }
        }

        // 3. Image ![alt](url)
        if bytes[i] == b'!' && i + 1 < len && bytes[i + 1] == b'[' {
            if let Some((alt, url, next_i)) = parse_bracket_link(input, i + 1) {
                flush_buf(&mut buf, &mut out);
                out.push(MdInline::Image {
                    alt: alt.to_string(),
                    url: url.to_string(),
                });
                i = next_i;
                unclosed.clear();
                continue;
            }
        }

        // 4. Link [label](url)
        if bytes[i] == b'[' {
            if let Some((label, url, next_i)) = parse_bracket_link(input, i) {
                flush_buf(&mut buf, &mut out);
                out.push(MdInline::Link {
                    label: parse_inlines_with(label, false),
                    url: url.to_string(),
                });
                i = next_i;
                unclosed.clear();
                continue;
            }
        }

        // HTML コメントは表示しない
        if let Some(n) = comment_len(&input[i..]) {
            i += n;
            unclosed.clear();
            continue;
        }

        // 5. Autolink <https://...> or <http://...>
        if bytes[i] == b'<' {
            let rest = &input[i + 1..];
            if (rest.starts_with("http://") || rest.starts_with("https://")) && rest.contains('>') {
                if let Some(end) = rest.find('>') {
                    let url = &rest[..end];
                    if !url.contains(char::is_whitespace) {
                        flush_buf(&mut buf, &mut out);
                        out.push(MdInline::Link {
                            label: vec![MdInline::Text(url.to_string())],
                            url: url.to_string(),
                        });
                        i = i + 1 + end + 1;
                        unclosed.clear();
                        continue;
                    }
                }
            }
        }

        // 裸の URL
        if bare_urls && bytes[i] == b'h' {
            let after_word = input[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            let len = bare_url_len(&input[i..]).filter(|_| !after_word);
            if let Some(len) = len {
                let url = &input[i..i + len];
                flush_buf(&mut buf, &mut out);
                out.push(MdInline::Link {
                    label: vec![MdInline::Text(url.to_string())],
                    url: url.to_string(),
                });
                i += len;
                unclosed.clear();
                continue;
            }
        }

        // 6. ***太字斜体***・**太字**・__太字__・~~打ち消し~~
        let styled = STYLED.iter().find_map(|&(delim, wrap)| {
            let inner = input[i..].strip_prefix(delim)?;
            let end = if delim == "__" {
                if !is_word_boundary_before(input, i) {
                    return None;
                }
                unclosed.find(inner, delim, find_closing_underscore_delim)
            } else {
                unclosed.find(inner, delim, find_closing_delim)
            };
            let end = end.filter(|&end| end > 0)?;
            Some((wrap, &inner[..end], delim.len() * 2 + end))
        });
        if let Some((wrap, inner, len)) = styled {
            flush_buf(&mut buf, &mut out);
            out.push(wrap(parse_inlines_with(inner, bare_urls)));
            i += len;
            continue;
        }

        // 7. Italic *...* or _..._
        if bytes[i] == b'*' && !input[i..].starts_with("**") {
            if let Some(rel_end) = find_closing_single_star(&input[i + 1..]) {
                if rel_end > 0 {
                    let inner = &input[i + 1..i + 1 + rel_end];
                    if !inner.starts_with(' ') && !inner.ends_with(' ') {
                        flush_buf(&mut buf, &mut out);
                        out.push(MdInline::Italic(parse_inlines_with(inner, bare_urls)));
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
        }
        if bytes[i] == b'_' && !input[i..].starts_with("__") && is_word_boundary_before(input, i) {
            if let Some(rel_end) =
                unclosed.find(&input[i + 1..], "_", find_closing_underscore_delim)
            {
                if rel_end > 0 {
                    let inner = &input[i + 1..i + 1 + rel_end];
                    if !inner.starts_with(' ') && !inner.ends_with(' ') {
                        flush_buf(&mut buf, &mut out);
                        out.push(MdInline::Italic(parse_inlines_with(inner, bare_urls)));
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
        }

        // Fallback: consume one UTF-8 character
        let ch = input[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush_buf(&mut buf, &mut out);
    out
}

/// s の先頭にある `http://`・`https://` の URL の長さ。日本語の文に続けて書かれることが
/// 多いので ASCII 以外の文字で終わりとし、文末の記号と対応の無い `)` は含めない。
fn bare_url_len(s: &str) -> Option<usize> {
    let host = ["https://", "http://"]
        .into_iter()
        .find_map(|scheme| s.starts_with(scheme).then_some(scheme.len()))?;
    let end = s
        .find(|c: char| !c.is_ascii_graphic() || matches!(c, '<' | '>' | '"' | '`'))
        .unwrap_or(s.len());
    let mut url = &s[..end];
    while let Some(last) = url.chars().next_back() {
        let trim = match last {
            '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' => true,
            ')' => url.matches(')').count() > url.matches('(').count(),
            ']' => url.matches(']').count() > url.matches('[').count(),
            _ => false,
        };
        if !trim {
            break;
        }
        url = &url[..url.len() - 1];
    }
    let valid = url
        .as_bytes()
        .get(host)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'[');
    valid.then_some(url.len())
}

fn is_word_boundary_before(input: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 {
        return true;
    }
    input[..byte_idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// 閉じる記号を探すとき飛ばす部分（エスケープした 1 文字・インラインコード）の長さ。
fn skip_escape_or_code(rest: &str) -> Option<usize> {
    if let Some(c) = rest.strip_prefix('\\').and_then(|r| r.chars().next()) {
        return Some(1 + c.len_utf8());
    }
    if rest.starts_with('`') {
        let ticks = rest.bytes().take_while(|&b| b == b'`').count();
        let tick_str = &rest[..ticks];
        if let Some(end) = rest[ticks..].find(tick_str) {
            return Some(ticks + end + ticks);
        }
    }
    None
}

fn find_closing_delim(s: &str, delim: &str) -> Option<usize> {
    let mut pos = 0usize;
    while pos < s.len() {
        let rest = &s[pos..];
        if let Some(n) = skip_escape_or_code(rest) {
            pos += n;
            continue;
        }
        if rest.starts_with(delim) {
            return Some(pos);
        }
        let ch = rest.chars().next().unwrap();
        pos += ch.len_utf8();
    }
    None
}

fn find_closing_single_star(s: &str) -> Option<usize> {
    let mut pos = 0usize;
    while pos < s.len() {
        let rest = &s[pos..];
        if let Some(n) = skip_escape_or_code(rest) {
            pos += n;
            continue;
        }
        if rest.starts_with("**") {
            pos += 2;
            continue;
        }
        if rest.starts_with('*') {
            return Some(pos);
        }
        let ch = rest.chars().next().unwrap();
        pos += ch.len_utf8();
    }
    None
}

fn find_closing_underscore_delim(s: &str, delim: &str) -> Option<usize> {
    let dlen = delim.len();
    let mut pos = 0usize;
    while pos < s.len() {
        let rest = &s[pos..];
        if let Some(n) = skip_escape_or_code(rest) {
            pos += n;
            continue;
        }
        if rest.starts_with(delim) {
            let after = &rest[dlen..];
            let boundary_after = after.chars().next().is_none_or(|c| !c.is_alphanumeric());
            if boundary_after {
                return Some(pos);
            }
        }
        let ch = rest.chars().next().unwrap();
        pos += ch.len_utf8();
    }
    None
}

/// リンク文字の中の `[` の入れ子の上限（入れ子ごとに再帰するため）
const MAX_LINK_NEST: usize = 8;

/// `[文字](URL "題名")` の (文字, URL, 次の位置)。文字の中の `[…]`（バッジの画像など）は対応を取る。
fn parse_bracket_link(input: &str, open_bracket: usize) -> Option<(&str, &str, usize)> {
    let rest = &input[open_bracket + 1..];
    let label = &rest[..label_end(rest)?];
    let target_start = open_bracket + 1 + label.len() + 1;
    let target = input[target_start..].strip_prefix('(')?;
    let (url, len) = parse_link_target(target)?;
    Some((label, url, target_start + 1 + len))
}

/// リンク文字を閉じる `]` の位置（`[` の次から数える）。
fn label_end(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0usize;
    while pos < s.len() {
        let rest = &s[pos..];
        if let Some(n) = skip_escape_or_code(rest) {
            pos += n;
            continue;
        }
        let ch = rest.chars().next()?;
        match ch {
            '[' if depth == MAX_LINK_NEST => return None,
            '[' => depth += 1,
            ']' if depth == 0 => return Some(pos),
            ']' => depth -= 1,
            _ => {}
        }
        pos += ch.len_utf8();
    }
    None
}

/// `(` の次から `)` までの (URL, `)` を含む長さ)。`<…>` で囲んだ URL と、後ろの題名を外す。
/// 仕様では使えない、空白を含む囲みなしの URL も受け付ける。
fn parse_link_target(s: &str) -> Option<(&str, usize)> {
    let body = s.trim_start();
    let start = s.len() - body.len();
    if let Some(inner) = body.strip_prefix('<') {
        if let Some(end) = inner.find('>') {
            let after = start + 1 + end + 1;
            if let Some(len) = title_and_close(&s[after..]) {
                return Some((&inner[..end], after + len));
            }
        }
    }
    // URL の中の対応する括弧（Wikipedia のリンクなど）は URL に含める
    let mut depth = 1usize;
    for (idx, ch) in s.char_indices().skip_while(|&(idx, _)| idx < start) {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((s[..idx].trim(), idx + 1));
                }
            }
            ' ' | '\t' => {
                if let Some(len) = title_and_close(&s[idx..]) {
                    return Some((s[..idx].trim(), idx + len));
                }
            }
            _ => {}
        }
    }
    None
}

/// 省略できる題名（`"…"`・`'…'`・`(…)`）と `)` が続くなら、`)` を含む長さ。
fn title_and_close(s: &str) -> Option<usize> {
    let body = s.trim_start();
    let close = match body.chars().next()? {
        ')' => return Some(s.len() - body.len() + 1),
        '"' => '"',
        '\'' => '\'',
        '(' => ')',
        _ => return None,
    };
    let title_len = body[1..].find(close)? + 2;
    let after = body[title_len..].trim_start();
    after.starts_with(')').then(|| s.len() - after.len() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    /// 閉じない記号が続いても後ろの装飾を読み、リンクの中の記号で読み違えない
    #[test]
    fn unclosed_marks_do_not_hide_later_styles() {
        let text = |s: &str| MdInline::Text(s.to_string());
        assert_eq!(
            parse_inlines("_a __b ~~c **d** `_` _e"),
            [
                text("_a __b ~~c "),
                MdInline::Bold(vec![text("d")]),
                text(" "),
                MdInline::Code("_".into()),
                text(" _e"),
            ]
        );
        // リンク先の ` は後ろの ` と組にならず、間の _c_ は斜体になる
        assert_eq!(
            parse_inlines("_a [x](u`v) _c_ `"),
            [
                text("_a "),
                MdInline::Link {
                    label: vec![text("x")],
                    url: "u`v".into(),
                },
                text(" "),
                MdInline::Italic(vec![text("c")]),
                text(" `"),
            ]
        );
    }

    #[test]
    fn test_headings_and_horizontal_rule() {
        let src = "# 見出し1\n## Heading 2 ##\n### Subheading\n\n---\n";
        let blocks = parse_markdown(&to_lines(src));
        assert_eq!(blocks.len(), 4);
        assert_eq!(
            blocks[0],
            MdBlock::Heading {
                level: 1,
                inlines: vec![MdInline::Text("見出し1".into())],
            }
        );
        assert_eq!(
            blocks[1],
            MdBlock::Heading {
                level: 2,
                inlines: vec![MdInline::Text("Heading 2".into())],
            }
        );
        assert_eq!(
            blocks[2],
            MdBlock::Heading {
                level: 3,
                inlines: vec![MdInline::Text("Subheading".into())],
            }
        );
        assert_eq!(blocks[3], MdBlock::HorizontalRule);
    }

    #[test]
    fn test_inline_formatting_and_snake_case_safety() {
        let inlines = parse_inlines(
            "通常 **太字** *斜体* `inline_code` foo_bar_baz ~~打消~~ [LZ](https://example.com)",
        );
        assert_eq!(
            inlines,
            vec![
                MdInline::Text("通常 ".into()),
                MdInline::Bold(vec![MdInline::Text("太字".into())]),
                MdInline::Text(" ".into()),
                MdInline::Italic(vec![MdInline::Text("斜体".into())]),
                MdInline::Text(" ".into()),
                MdInline::Code("inline_code".into()),
                MdInline::Text(" foo_bar_baz ".into()),
                MdInline::Strikethrough(vec![MdInline::Text("打消".into())]),
                MdInline::Text(" ".into()),
                MdInline::Link {
                    label: vec![MdInline::Text("LZ".into())],
                    url: "https://example.com".into(),
                },
            ]
        );
    }

    #[test]
    fn test_code_block_lists_quotes_and_table() {
        let src = "\
```rust
fn main() {
    println!(\"hello\");
}
```

- 項目A
  - [x] 完了タスク
  - [ ] 未完了タスク
1. 第一項目
2. 第二項目

> 引用テスト
> 2行目

| Key | Action |
| --- | --- |
| `Ctrl+P` | Preview |
";
        let blocks = parse_markdown(&to_lines(src));
        assert_eq!(
            blocks[0],
            MdBlock::CodeBlock {
                lang: "rust".into(),
                code: "fn main() {\n    println!(\"hello\");\n}".into(),
            }
        );
        assert!(matches!(
            blocks[1],
            MdBlock::BulletItem {
                indent: 0,
                task: None,
                ..
            }
        ));
        assert!(matches!(
            blocks[2],
            MdBlock::BulletItem {
                indent: 1,
                task: Some(true),
                ..
            }
        ));
        assert!(matches!(
            blocks[3],
            MdBlock::BulletItem {
                indent: 1,
                task: Some(false),
                ..
            }
        ));
        assert!(matches!(
            blocks[4],
            MdBlock::OrderedItem {
                indent: 0,
                ref number,
                ..
            } if number == "1."
        ));
        assert!(matches!(blocks[6], MdBlock::BlockQuote { depth: 1, .. }));
        assert!(matches!(
            blocks[7],
            MdBlock::Table { ref headers, ref rows, .. } if headers.len() == 2 && rows.len() == 1
        ));
    }

    #[test]
    fn test_hard_line_break_and_autolink() {
        let src = "行1  \n行2 <https://github.com/TouryuTamane/lz-editor>";
        let blocks = parse_markdown(&to_lines(src));
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            MdBlock::Paragraph(inlines) => {
                assert!(inlines.contains(&MdInline::LineBreak));
                assert!(inlines.iter().any(|n| matches!(
                    n,
                    MdInline::Link { url, .. } if url == "https://github.com/TouryuTamane/lz-editor"
                )));
            }
            other => panic!("Expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_readme_document() {
        let readme = include_str!("../../../../tests/fixtures/markdown_sample.md");
        let lines: Vec<String> = readme.lines().map(String::from).collect();
        let blocks = parse_markdown(&lines);
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MdBlock::Heading { level: 1, .. })));
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::Table { .. })));
        assert!(blocks
            .iter()
            .any(|b| matches!(b, MdBlock::CodeBlock { .. })));
        assert!(blocks.iter().any(|b| matches!(
            b,
            MdBlock::BulletItem {
                task: Some(true),
                ..
            }
        )));
        assert!(blocks.iter().any(|b| matches!(b, MdBlock::HorizontalRule)));
    }

    fn text(s: &str) -> MdInline {
        MdInline::Text(s.into())
    }

    fn link(label: Vec<MdInline>, url: &str) -> MdInline {
        MdInline::Link {
            label,
            url: url.into(),
        }
    }

    #[test]
    fn test_heading_keeps_hash_in_text() {
        for (src, expected) in [
            ("# C#", vec![text("C#")]),
            ("## F# と C# ##", vec![text("F# と C#")]),
            ("# #", vec![]),
        ] {
            let blocks = parse_markdown(&to_lines(src));
            assert!(
                matches!(&blocks[..], [MdBlock::Heading { inlines, .. }] if *inlines == expected),
                "{src}: {blocks:?}"
            );
        }
    }

    #[test]
    fn test_table_escaped_pipe_and_alignment() {
        let src = "| a | b | c | d |\n|---|:---|:-:|--:|\n| x \\| y | `p \\| q` | | 1 |\n| 2 \\|";
        let blocks = parse_markdown(&to_lines(src));
        let [MdBlock::Table {
            headers,
            aligns,
            rows,
        }] = &blocks[..]
        else {
            panic!("{blocks:?}");
        };
        assert_eq!(headers.len(), 4);
        assert_eq!(
            aligns[..],
            [
                MdAlign::Left,
                MdAlign::Left,
                MdAlign::Center,
                MdAlign::Right
            ]
        );
        assert_eq!(
            rows[0],
            [
                vec![text("x | y")],
                vec![MdInline::Code("p | q".into())],
                vec![],
                vec![text("1")],
            ]
        );
        assert_eq!(rows[1][0], [text("2 |")]);
        assert_eq!(rows[1].len(), 4);
    }

    #[test]
    fn test_text_around_comment_is_kept() {
        let para = |s: &str| MdBlock::Paragraph(vec![text(s)]);
        for (src, expected) in [
            ("<!-- memo --> 本文", vec![para("本文")]),
            ("<!-- a\nb --> 本文\n次", vec![para("本文"), para("次")]),
            ("<!-- a --><!-- b -->\n次", vec![para("次")]),
            ("<!-->\n次", vec![para("次")]),
            ("前\n\n<!-- a\n\n# 見出し", vec![para("前")]),
        ] {
            assert_eq!(parse_markdown(&to_lines(src)), expected, "{src}");
        }
        assert_eq!(
            parse_inlines("前<!-- x -->後 `<!-- y -->`"),
            [text("前後 "), MdInline::Code("<!-- y -->".into())]
        );
    }

    #[test]
    fn test_link_title_brackets_and_badge() {
        let a = || vec![text("a")];
        for (src, url) in [
            ("[a](https://e.com \"題名 (x)\")", "https://e.com"),
            ("[a](u 'title')", "u"),
            ("[a](u (title))", "u"),
            ("[a](<b c.md>)", "b c.md"),
            ("[a](<b (c.md> \"t\")", "b (c.md"),
            ("[a](https://e.com/x_(y))", "https://e.com/x_(y)"),
            ("[a](my file (1).md)", "my file (1).md"),
            ("[a]()", ""),
        ] {
            assert_eq!(parse_inlines(src), [link(a(), url)], "{src}");
        }
        assert_eq!(
            parse_inlines("[![CI](https://e/b.svg)](https://e/ci) 後"),
            [
                link(
                    vec![MdInline::Image {
                        alt: "CI".into(),
                        url: "https://e/b.svg".into(),
                    }],
                    "https://e/ci"
                ),
                text(" 後"),
            ]
        );
        assert_eq!(
            parse_inlines("[**b** [c]](u)"),
            [link(
                vec![MdInline::Bold(vec![text("b")]), text(" [c]")],
                "u"
            )]
        );
        assert_eq!(parse_inlines("[ ] x [a"), [text("[ ] x [a")]);
        // 深い入れ子でもスタックを使い切らない
        let deep = format!("{}{}", "[".repeat(20_000), "](u)".repeat(20_000));
        assert!(!parse_inlines(&deep).is_empty());
    }

    #[test]
    fn test_number_inside_paragraph_is_not_a_list() {
        let kinds = |src: &str| -> Vec<&str> {
            parse_markdown(&to_lines(src))
                .iter()
                .map(|b| match b {
                    MdBlock::Paragraph(_) => "p",
                    MdBlock::OrderedItem { .. } => "o",
                    _ => "?",
                })
                .collect()
        };
        assert_eq!(kinds("合計は\n14. 番目です"), ["p"]);
        assert_eq!(kinds("手順\n1. a\n2. b"), ["p", "o", "o"]);
        assert_eq!(kinds("本文\n\n3. a\n4. b"), ["p", "o", "o"]);
        assert_eq!(kinds("1. a\n続き\n2. b"), ["o", "p", "o"]);
    }

    #[test]
    fn test_alert_quotes() {
        let blocks = parse_markdown(&to_lines(
            "> [!WARNING]\n> 本文 **太字**\n> 続き\n\n> [!note]\n\n> 引用 [!TIP]\n\n> [!OTHER]\n> x",
        ));
        let quotes: Vec<_> = blocks
            .iter()
            .map(|b| match b {
                MdBlock::BlockQuote { alert, inlines, .. } => (*alert, inlines.clone()),
                _ => panic!("{b:?}"),
            })
            .collect();
        assert_eq!(quotes.len(), 4);
        assert_eq!(quotes[0].0, Some(MdAlert::Warning));
        assert_eq!(quotes[0].1[0], text("本文 "));
        // 中身が無い・1 行目が種類だけではない・知らない種類は普通の引用
        assert_eq!(quotes[1], (None, vec![text("[!note]")]));
        assert_eq!(quotes[2].0, None);
        assert_eq!(quotes[3].0, None);
    }

    #[test]
    fn test_bare_urls_become_links() {
        let url = |u: &str| link(vec![text(u)], u);
        assert_eq!(
            parse_inlines("詳細はhttps://example.com/a_b_c?x=1&y=*2を参照"),
            vec![
                text("詳細は"),
                url("https://example.com/a_b_c?x=1&y=*2"),
                text("を参照")
            ]
        );
        assert_eq!(
            parse_inlines("(see http://e.com/a_(b)). **https://e.com**"),
            vec![
                text("(see "),
                url("http://e.com/a_(b)"),
                text("). "),
                MdInline::Bold(vec![url("https://e.com")])
            ]
        );
        // リンクの文字の中・コード・語の途中・ホストが無いものはそのまま
        assert_eq!(
            parse_inlines("[https://a.com](https://b.com)"),
            vec![link(vec![text("https://a.com")], "https://b.com")]
        );
        for plain in ["xhttps://a.com", "https://", "https://…", "http です"] {
            assert_eq!(parse_inlines(plain), vec![text(plain)], "{plain}");
        }
        assert_eq!(
            parse_inlines("`https://a.com`"),
            vec![MdInline::Code("https://a.com".into())]
        );
    }

    #[test]
    fn test_front_matter_becomes_a_table() {
        let blocks = parse_markdown(&to_lines(
            "---\ntitle: \"題: 名\"\n# 注釈\ntags:\n  - a\n  - b\nurl: https://x.jp\ntext: |\n  一\n  二\n---\n# 本文",
        ));
        assert_eq!(blocks.len(), 2);
        let MdBlock::Table { rows, .. } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        let row = |key: &str, value: &str| vec![vec![text(key)], vec![text(value)]];
        assert_eq!(
            *rows,
            [
                row("title", "題: 名"),
                row("tags", "a, b"),
                row("url", "https://x.jp"),
                row("text", "一, 二")
            ]
        );
        assert!(matches!(blocks[1], MdBlock::Heading { level: 1, .. }));
        // 罫線で始まる文書・閉じていないもの・先頭以外はフロントマターではない
        for body in [
            "---\n本文です\n---\nx",
            "---\na: b\nx",
            "x\n\n---\na: b\n---",
        ] {
            let blocks = parse_markdown(&to_lines(body));
            assert!(
                !blocks.iter().any(|b| matches!(b, MdBlock::Table { .. })),
                "{body}"
            );
        }
    }
}
