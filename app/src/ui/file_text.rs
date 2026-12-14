//! The text of a text attachment as module 383055 reads and draws it, as selectable lines.
//!
//! Reading: the preview asks for `Range: bytes=0-50000`, decodes the bytes, drops the last character when more of the
//! file is left (`s.slice(0, -1)`), and strips what `sJ` of module 417964 strips. The card and the whole-file dialog
//! both show that text, never more of the file; past it they say how much is left (`1+gGcK`).
//!
//! Drawing: every line is its own selectable block, `(attachment id, base + line)` in the selection of the app, so a
//! drag, a double click (word), a triple click (line) and Shift+click work as they do on messages. The card's lines
//! are scope [`FILE_PREVIEW_SCOPE`], the dialog's [`FILE_VIEWER_SCOPE`]; a drag stays inside one file. Copying reads
//! the file's own text between the two ends, so lines never drawn (the dialog draws only the lines in view) and empty
//! lines come out as they are. Ctrl+A in the dialog selects all of its text (`selectNodeContents` on the text, unless
//! a text field has focus).

use super::{MONO, Root, hsla, hsla_from, kerning, plain_code_piece, plugin_hooks};
use crate::inline::{
    FILE_PREVIEW_SCOPE, FILE_VIEWER_BLOCK_OFFSET, FILE_VIEWER_SCOPE, Piece, Position,
    SharedSelection, block_scope, inline,
};
use dc_markdown::highlight::{Token, highlight};
use dc_state::Id;
use gpui::{AnyElement, Font, ListAlignment, ListState, div, font, prelude::*, px};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

/// `Range: bytes=0-50000`: the bytes of the file a preview reads.
pub(super) const PREVIEW_BYTES: usize = 50_001;

/// `.codeView_BOOBu-`: `font-size: .875rem; line-height: 1rem`.
pub(super) const LINE_HEIGHT: f32 = 16.;

/// `sJ` of module 417964: format characters, line and paragraph separators, controls other than `\n` and `\t`,
/// spaces other than U+0020, and six invisible fillers.
fn stripped() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"\p{Cf}|\p{Zl}|\p{Zp}|[\p{Cc}--[\n\t]]|[\p{Zs}--[ ]]|\x{034F}|\x{17B4}|\x{17B5}|\x{1160}|\x{3164}|\x{FFA0}",
        )
        .expect("valid pattern")
    })
}

pub(super) fn sanitize(text: &str) -> String {
    stripped().replace_all(text, "").into_owned()
}

/// What the preview keeps of the fetched file: its text, and how many bytes of the file it leaves out.
pub(super) fn preview_text(bytes: &[u8]) -> (String, u64) {
    let left = bytes.len().saturating_sub(PREVIEW_BYTES) as u64;
    let kept = &bytes[..bytes.len().min(PREVIEW_BYTES)];
    let mut text = String::from_utf8_lossy(kept).into_owned();
    if left > 0 {
        text.pop();
    }
    (sanitize(&text), left)
}

/// `fileContents.split("\n")`.
pub(super) fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// `... (N KB left)` after the text, when the preview leaves part of the file out.
pub(super) fn bytes_left_notice(left: u64) -> Option<String> {
    (left > 0).then(|| {
        format!(
            "... {}",
            dc_intl::t!("1+gGcK", formattedBytes = super::files::format_size(left))
        )
    })
}

fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The text between two `(line, byte)` places of `text`, line breaks kept.
pub(super) fn text_between(text: &str, from: (usize, usize), to: (usize, usize)) -> String {
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let lines = lines(text);
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate().take(to.0 + 1).skip(from.0) {
        let start = if index == from.0 {
            floor_boundary(line, from.1)
        } else {
            0
        };
        let end = if index == to.0 {
            floor_boundary(line, to.1)
        } else {
            line.len()
        };
        if index > from.0 {
            out.push('\n');
        }
        if start < end {
            out.push_str(&line[start..end]);
        }
    }
    out
}

/// The selection's ends as `(line, byte)` when both are in the lines of `id` under `base`.
fn line_range(
    selection: &crate::inline::Selection,
    id: Id,
    base: u32,
) -> Option<((usize, usize), (usize, usize))> {
    let (start, end) = selection.range()?;
    let place = |position: Position| {
        (position.key.0 == id && position.key.1 >= base)
            .then(|| ((position.key.1 - base) as usize, position.offset))
    };
    Some((place(start)?, place(end)?))
}

/// Ctrl+A in the dialog: from the start of the first line to the end of the last.
pub(super) fn whole_text(id: Id, text: &str) -> (Position, Position) {
    let lines = lines(text);
    let last = lines.len().saturating_sub(1);
    (
        Position {
            key: (id, FILE_VIEWER_BLOCK_OFFSET),
            offset: 0,
        },
        Position {
            key: (id, FILE_VIEWER_BLOCK_OFFSET + last as u32),
            offset: lines.last().map_or(0, |line| line.len()),
        },
    )
}

/// The code font and colors of one file's lines, shared by every line drawn.
#[derive(Clone)]
pub(super) struct LineStyle {
    font: Font,
    theme: Option<plugin_hooks::shiki_codeblocks::CodeBlockTheme>,
    wrap: bool,
}

impl LineStyle {
    pub(super) fn new(language: Option<&str>, wrap: bool) -> Self {
        let family =
            plugin_hooks::font_loader::active_code_font().unwrap_or_else(|| MONO.to_owned());
        let mut code_font: Font = font(family);
        code_font.features = kerning();
        Self {
            font: code_font,
            theme: plugin_hooks::shiki_codeblocks::shiki_code_theme(language),
            wrap,
        }
    }

    fn plain(&self) -> gpui::Hsla {
        self.theme
            .as_ref()
            .map(|theme| theme.foreground)
            .unwrap_or_else(|| hsla("--text-code"))
    }

    fn token(&self, token: Token) -> gpui::Hsla {
        self.theme
            .as_ref()
            .filter(|theme| theme.use_shiki_tokens)
            .map(|theme| plugin_hooks::shiki_codeblocks::token_hsla(theme, token))
            .unwrap_or_else(|| hsla(token.css_name()))
    }

    fn pieces(&self, line: &str, spans: &[(usize, Token)], tail: Option<&str>) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut at = 0;
        for &(length, token) in spans {
            let end = (at + length).min(line.len());
            if end <= at || !line.is_char_boundary(at) || !line.is_char_boundary(end) {
                continue;
            }
            pieces.push(plain_code_piece(
                &self.font,
                self.token(token),
                line[at..end].to_owned(),
            ));
            at = end;
        }
        if at < line.len() {
            pieces.push(plain_code_piece(
                &self.font,
                self.plain(),
                line[at..].to_owned(),
            ));
        }
        if let Some(tail) = tail {
            pieces.push(plain_code_piece(&self.font, self.plain(), tail.to_owned()));
        }
        // An empty line still takes a line: a space nobody copies (copying reads the file's text).
        if pieces.is_empty() {
            pieces.push(plain_code_piece(&self.font, self.plain(), " ".to_owned()));
        }
        pieces
    }

    /// One line of the file as a selectable block, with `tail` drawn after it (the notice of what is left).
    pub(super) fn line(
        &self,
        line: &str,
        spans: &[(usize, Token)],
        tail: Option<&str>,
        key: (u64, u32),
        selection: SharedSelection,
    ) -> AnyElement {
        let text = inline(self.pieces(line, spans, tail), px(LINE_HEIGHT)).selectable(
            key,
            selection,
            hsla_from(super::SELECTION),
        );
        div()
            .min_h(px(LINE_HEIGHT))
            .child(if self.wrap { text } else { text.nowrap() })
            .into_any_element()
    }
}

type Spans = Rc<Vec<Vec<(usize, Token)>>>;
/// A highlighted file: attachment, language, text hash.
type HighlightKey = (Id, String, u64);

thread_local! {
    /// The last files highlighted, by attachment, language and text: highlighting 50 KB again on every frame of a
    /// scroll would cost more than drawing the lines in view.
    static HIGHLIGHTED: RefCell<Vec<(HighlightKey, Spans)>> = const { RefCell::new(Vec::new()) };
}

fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The highlighted runs of each line of `text`, kept for the next frames.
pub(super) fn spans(id: Id, language: Option<&str>, text: &str) -> Spans {
    let key = (id, language.unwrap_or_default().to_owned(), text_hash(text));
    if let Some(found) = HIGHLIGHTED.with_borrow(|cache| {
        cache
            .iter()
            .find(|(known, _)| *known == key)
            .map(|(_, spans)| spans.clone())
    }) {
        return found;
    }
    let made: Spans = Rc::new(highlight(language, text));
    HIGHLIGHTED.with_borrow_mut(|cache| {
        cache.push((key, made.clone()));
        if cache.len() > 4 {
            cache.remove(0);
        }
    });
    made
}

/// The dialog's list of lines: drawn as they scroll into view, measured as drawn.
pub(super) struct ViewerList {
    id: Id,
    lines: usize,
    wrap: bool,
    language: String,
    pub(super) state: ListState,
}

impl Root {
    /// The list of the dialog's lines, made again when the file, its wrapping or its language changes.
    pub(super) fn file_viewer_list(
        &self,
        id: Id,
        lines: usize,
        wrap: bool,
        language: &str,
    ) -> ListState {
        let mut held = self.file_viewer.borrow_mut();
        if let Some(list) = held.as_ref()
            && list.id == id
            && list.lines == lines
            && list.wrap == wrap
            && list.language == language
        {
            return list.state.clone();
        }
        let state = ListState::new(lines, ListAlignment::Top, px(400.))
            .with_uniform_item_height(px(LINE_HEIGHT));
        *held = Some(ViewerList {
            id,
            lines,
            wrap,
            language: language.to_owned(),
            state: state.clone(),
        });
        state
    }

    /// Where a drag that started in the dialog scrolls: its list of lines.
    pub(super) fn file_viewer_scroll(&self) -> Option<ListState> {
        let anchor = self.selection.borrow().anchor()?;
        (block_scope(anchor.key.1) == FILE_VIEWER_SCOPE)
            .then(|| {
                self.file_viewer
                    .borrow()
                    .as_ref()
                    .map(|list| list.state.clone())
            })
            .flatten()
    }

    /// The text selected in a text file (its card or the dialog), or `None` when the selection is elsewhere.
    pub(super) fn file_selected_text(&self) -> Option<String> {
        let selection = self.selection.borrow();
        let (start, _) = selection.range()?;
        let scope = block_scope(start.key.1);
        let base = match scope {
            FILE_PREVIEW_SCOPE => crate::inline::FILE_PREVIEW_BLOCK_OFFSET,
            FILE_VIEWER_SCOPE => FILE_VIEWER_BLOCK_OFFSET,
            _ => return None,
        };
        let id = start.key.0;
        if scope == FILE_VIEWER_SCOPE
            && self.file_expanded.as_ref().is_none_or(|open| open.id != id)
        {
            return Some(String::new());
        }
        let text = self.texts.get(&format!("text:{id}"))?;
        let (from, to) = line_range(&selection, id, base)?;
        Some(text_between(text, from, to))
    }

    /// Ctrl+A with the dialog open: all of its text, unless the language search field has the keys.
    pub(super) fn file_viewer_select_all(&mut self, window: &gpui::Window, cx: &gpui::App) -> bool {
        let Some(open) = self.file_expanded.as_ref() else {
            return false;
        };
        let searching = self.file_menu.as_ref().is_some_and(|menu| {
            menu.search.as_ref().is_some_and(|(editor, _)| {
                gpui::Focusable::focus_handle(editor.read(cx), cx).is_focused(window)
            })
        });
        if searching {
            return false;
        }
        let Some(text) = self.texts.get(&super::files::text_key(open)) else {
            return true;
        };
        let (from, to) = whole_text(open.id, text);
        self.selection.borrow_mut().select_range(from, to);
        true
    }

    /// Closing the dialog drops a selection made in it.
    pub(super) fn close_file_viewer(&mut self) {
        self.file_expanded = None;
        let mut selection = self.selection.borrow_mut();
        if selection
            .anchor()
            .is_some_and(|anchor| block_scope(anchor.key.1) == FILE_VIEWER_SCOPE)
        {
            selection.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inline::{FILE_PREVIEW_BLOCK_OFFSET, Selection};

    #[test]
    fn preview_keeps_fifty_thousand_and_one_bytes_and_strips_like_sj() {
        let (text, left) = preview_text(b"one\r\ntwo\tthree\x07\xc2\xa0four");
        assert_eq!(text, "one\ntwo\tthreefour");
        assert_eq!(left, 0);
        let long = vec![b'a'; PREVIEW_BYTES + 1000];
        let (text, left) = preview_text(&long);
        assert_eq!(left, 1000);
        assert_eq!(text.len(), PREVIEW_BYTES - 1);
        assert_eq!(
            sanitize("a\u{200B}b\u{3164}c\u{2028}d\u{FEFF}e"),
            "abcde".to_owned()
        );
    }

    #[test]
    fn text_between_keeps_line_breaks_and_empty_lines() {
        let text = "alpha\n\ngamma delta\nepsilon";
        assert_eq!(text_between(text, (0, 2), (2, 5)), "pha\n\ngamma");
        assert_eq!(text_between(text, (2, 5), (0, 2)), "pha\n\ngamma");
        assert_eq!(text_between(text, (1, 0), (1, 0)), "");
        assert_eq!(text_between(text, (3, 0), (3, 99)), "epsilon");
        assert_eq!(text_between("é", (0, 1), (0, 2)), "é");
    }

    #[test]
    fn select_all_spans_the_whole_dialog_text() {
        let text = "first\nsecond\n\nlast line";
        let (from, to) = whole_text(7, text);
        let mut selection = Selection::default();
        selection.select_range(from, to);
        let (start, end) = line_range(&selection, 7, FILE_VIEWER_BLOCK_OFFSET).expect("range");
        assert_eq!(text_between(text, start, end), text);
        assert_eq!(block_scope(from.key.1), FILE_VIEWER_SCOPE);
        assert_eq!(block_scope(to.key.1), FILE_VIEWER_SCOPE);
    }

    #[test]
    fn ranges_across_lines_map_to_the_file_text() {
        let text = "fn main() {\n    println!(\"hi\");\n}\n";
        let mut selection = Selection::default();
        selection.select_range(
            Position {
                key: (3, FILE_PREVIEW_BLOCK_OFFSET + 1),
                offset: 4,
            },
            Position {
                key: (3, FILE_PREVIEW_BLOCK_OFFSET),
                offset: 3,
            },
        );
        let (from, to) = line_range(&selection, 3, FILE_PREVIEW_BLOCK_OFFSET).expect("range");
        assert_eq!(text_between(text, from, to), "main() {\n    ");
        assert_eq!(block_scope(FILE_PREVIEW_BLOCK_OFFSET), FILE_PREVIEW_SCOPE);
        assert!(line_range(&selection, 4, FILE_PREVIEW_BLOCK_OFFSET).is_none());
    }

    #[test]
    fn notice_reads_what_is_left() {
        assert_eq!(bytes_left_notice(0), None);
        assert!(bytes_left_notice(7_000).is_some_and(|notice| notice.starts_with("... (")));
    }
}
