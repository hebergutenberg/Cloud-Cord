//! MarkdownTables (`src/equicordplugins/markdownTables/{index.tsx,parser.ts}`, GPL-3.0-or-later):
//! parses GitHub-Flavored Markdown tables and loose pipe tables while preserving fenced and indented code.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedTable {
    pub headers: Vec<String>,
    pub alignments: Vec<Align>,
    pub rows: Vec<Vec<String>>,
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Segment {
    Markdown(String),
    Table(ParsedTable),
}

fn is_escaped(text: &str, pos: usize) -> bool {
    let bytes = text.as_bytes();
    let mut backslashes = 0usize;
    let mut i = pos;
    while i > 0 {
        i -= 1;
        if bytes[i] == b'\\' {
            backslashes += 1;
        } else {
            break;
        }
    }
    backslashes % 2 == 1
}

fn has_unescaped_pipe(line: &str) -> bool {
    for (idx, b) in line.bytes().enumerate() {
        if b == b'|' && !is_escaped(line, idx) {
            return true;
        }
    }
    false
}

/// Splits a Markdown table line on unescaped `|`, stripping optional outer leading/trailing pipes.
pub(crate) fn split_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || !has_unescaped_pipe(trimmed) {
        return Vec::new();
    }
    let mut cells = Vec::new();
    let mut current = String::new();
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        if ch == '\\' && idx + 1 < chars.len() && chars[idx + 1].1 == '|' {
            current.push('|');
            idx += 2;
            continue;
        }
        if ch == '|' && !is_escaped(trimmed, byte_pos) {
            cells.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(ch);
        }
        idx += 1;
    }
    cells.push(current.trim().to_owned());

    if trimmed.starts_with('|') && !cells.is_empty() {
        cells.remove(0);
    }
    if trimmed.ends_with('|') && !is_escaped(trimmed, trimmed.len() - 1) && !cells.is_empty() {
        cells.pop();
    }
    cells
}

fn parse_align_cell(cell: &str) -> Option<Align> {
    let s = cell.trim();
    if s.is_empty() {
        return None;
    }
    let left = s.starts_with(':');
    let right = s.ends_with(':');
    let core = s.trim_start_matches(':').trim_end_matches(':');
    if core.is_empty() || !core.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (left, right) {
        (true, true) => Align::Center,
        (true, false) => Align::Left,
        (false, true) => Align::Right,
        (false, false) => Align::None,
    })
}

fn parse_delimiter_row(line: &str) -> Option<Vec<Align>> {
    if !has_unescaped_pipe(line) {
        return None;
    }
    let cells = split_cells(line);
    if cells.len() < 2 {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for c in cells {
        aligns.push(parse_align_cell(&c)?);
    }
    Some(aligns)
}

fn has_outer_pipes(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.ends_with('|') && !is_escaped(t, t.len().saturating_sub(1))
}

fn normalize_row(mut row: Vec<String>, cols: usize) -> Vec<String> {
    row.truncate(cols);
    while row.len() < cols {
        row.push(String::new());
    }
    row
}

fn mask_code(input: &str) -> (String, Vec<String>) {
    let mut masked = Vec::new();
    let mut out_lines = Vec::new();
    let lines: Vec<&str> = input.split('\n').collect();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        let leading_spaces = line.len() - trimmed.len();
        let fence_char = if leading_spaces <= 3 {
            if trimmed.starts_with("```") {
                Some('`')
            } else if trimmed.starts_with("~~~") {
                Some('~')
            } else {
                None
            }
        } else {
            None
        };
        if let Some(fc) = fence_char {
            let fence_len = trimmed.chars().take_while(|&c| c == fc).count();
            let mut block = String::from(line);
            i += 1;
            while i < lines.len() {
                block.push('\n');
                block.push_str(lines[i]);
                let t = lines[i].trim_start();
                let ls = lines[i].len() - t.len();
                let closing_len = t.chars().take_while(|&c| c == fc).count();
                if ls <= 3 && closing_len >= fence_len && t[closing_len..].trim().is_empty() {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let id = masked.len();
            masked.push(block);
            out_lines.push(format!("\x00MDTABLE_CODE_{id}\x00"));
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            let mut block = String::from(line);
            i += 1;
            while i < lines.len() && (lines[i].starts_with("    ") || lines[i].starts_with('\t')) {
                block.push('\n');
                block.push_str(lines[i]);
                i += 1;
            }
            let id = masked.len();
            masked.push(block);
            out_lines.push(format!("\x00MDTABLE_CODE_{id}\x00"));
            continue;
        }
        out_lines.push(line.to_owned());
        i += 1;
    }
    (out_lines.join("\n"), masked)
}

fn unmask_code(mut text: String, masked: &[String]) -> String {
    for (idx, block) in masked.iter().enumerate() {
        let token = format!("\x00MDTABLE_CODE_{idx}\x00");
        if text.contains(&token) {
            text = text.replace(&token, block);
        }
    }
    text
}

/// Parses `content` into ordered Markdown slices and parsed tables.
pub(crate) fn parse_tables(content: &str) -> Vec<Segment> {
    if !content.contains('|') {
        return vec![Segment::Markdown(content.to_owned())];
    }
    let normalized = content.replace("\r\n", "\n");
    let (masked_text, code_blocks) = mask_code(&normalized);
    let lines: Vec<&str> = masked_text.split('\n').collect();
    let mut segments = Vec::new();
    let mut md_buf: Vec<&str> = Vec::new();
    let mut i = 0usize;

    let flush_md = |buf: &mut Vec<&str>, segs: &mut Vec<Segment>| {
        if !buf.is_empty() {
            let text = unmask_code(buf.join("\n"), &code_blocks);
            segs.push(Segment::Markdown(text));
            buf.clear();
        }
    };

    while i < lines.len() {
        // 1. Standard GFM table: header row followed by delimiter row (`| --- | :---: |`).
        if i + 1 < lines.len()
            && has_unescaped_pipe(lines[i])
            && !lines[i].contains("\x00MDTABLE_CODE_")
            && let Some(alignments) = parse_delimiter_row(lines[i + 1])
        {
            let headers = split_cells(lines[i]);
            if headers.len() == alignments.len() && headers.len() >= 2 {
                let cols = headers.len();
                let start = i;
                i += 2;
                let mut rows: Vec<Vec<String>> = Vec::new();
                while i < lines.len() {
                    let row_line = lines[i];
                    if row_line.trim().is_empty()
                        || row_line.contains("\x00MDTABLE_CODE_")
                        || !has_unescaped_pipe(row_line)
                    {
                        break;
                    }
                    let cells = split_cells(row_line);
                    if cells.is_empty() {
                        break;
                    }
                    rows.push(normalize_row(cells, cols));
                    i += 1;
                }
                flush_md(&mut md_buf, &mut segments);
                let raw = lines[start..i].join("\n");
                segments.push(Segment::Table(ParsedTable {
                    headers,
                    alignments,
                    rows,
                    raw,
                }));
                continue;
            }
        }

        // 2. Loose pipe table: >=2 consecutive full-bordered pipe rows with >=3 columns.
        if has_outer_pipes(lines[i]) && !lines[i].contains("\x00MDTABLE_CODE_") {
            let first = split_cells(lines[i]);
            if first.len() >= 3 {
                let cols = first.len();
                let mut j = i + 1;
                let mut rows = Vec::new();
                while j < lines.len()
                    && has_outer_pipes(lines[j])
                    && !lines[j].contains("\x00MDTABLE_CODE_")
                {
                    let cells = split_cells(lines[j]);
                    if cells.len() != cols {
                        break;
                    }
                    rows.push(cells);
                    j += 1;
                }
                if !rows.is_empty() {
                    flush_md(&mut md_buf, &mut segments);
                    let raw = lines[i..j].join("\n");
                    segments.push(Segment::Table(ParsedTable {
                        headers: first,
                        alignments: vec![Align::None; cols],
                        rows,
                        raw,
                    }));
                    i = j;
                    continue;
                }
            }
        }

        md_buf.push(lines[i]);
        i += 1;
    }

    flush_md(&mut md_buf, &mut segments);
    segments
}

pub(crate) fn has_table(content: &str) -> bool {
    parse_tables(content)
        .iter()
        .any(|seg| matches!(seg, Segment::Table(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gfm_table_with_alignments_and_surrounding_text() {
        let msg = "Before\n| Name | Score | Rank |\n| :--- | :---: | ---: |\n| Alice | 100 | 1 |\n| Bob\\|2 | 95 | 2 |\nAfter";
        let segs = parse_tables(msg);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0], Segment::Markdown("Before".to_owned()));
        let Segment::Table(t) = &segs[1] else {
            panic!("expected table");
        };
        assert_eq!(t.headers, vec!["Name", "Score", "Rank"]);
        assert_eq!(t.alignments, vec![Align::Left, Align::Center, Align::Right]);
        assert_eq!(
            t.rows,
            vec![vec!["Alice", "100", "1"], vec!["Bob|2", "95", "2"],]
        );
        assert_eq!(segs[2], Segment::Markdown("After".to_owned()));
    }

    #[test]
    fn preserves_fenced_and_indented_code_blocks() {
        let msg =
            "```md\n| a | b |\n| --- | --- |\n| 1 | 2 |\n```\n\n    | x | y |\n    | --- | --- |";
        assert!(!has_table(msg));
        let segs = parse_tables(msg);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0], Segment::Markdown(msg.to_owned()));
    }

    #[test]
    fn parses_loose_pipe_tables_with_three_or_more_columns() {
        let msg = "| A | B | C |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |";
        let segs = parse_tables(msg);
        assert_eq!(segs.len(), 1);
        let Segment::Table(t) = &segs[0] else {
            panic!("expected loose pipe table");
        };
        assert_eq!(t.headers, vec!["A", "B", "C"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.alignments, vec![Align::None; 3]);
    }
}
