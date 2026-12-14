//! Bidirectional text (Unicode UAX #9) for inline layout: embedding levels per byte, the paragraph direction
//! `dir="auto"` picks, and the visual order of items that sit on one line.

use std::ops::Range;
use unicode_bidi::{BidiClass, BidiInfo, Level, bidi_class};

/// Whether `text` holds anything that can run right to left. Text without any is laid out left to right with no
/// further work, so Latin-only text never pays for the algorithm.
pub fn has_rtl(text: &str) -> bool {
    text.chars().any(|character| {
        (character as u32) >= 0x590
            && matches!(
                bidi_class(character),
                BidiClass::R
                    | BidiClass::AL
                    | BidiClass::AN
                    | BidiClass::RLE
                    | BidiClass::RLO
                    | BidiClass::RLI
            )
    })
}

/// Whether the first strong character of `text` is right to left, the direction `dir="auto"` gives it.
pub fn starts_rtl(text: &str) -> bool {
    for character in text.chars() {
        match bidi_class(character) {
            BidiClass::R | BidiClass::AL => return true,
            BidiClass::L => return false,
            _ => {}
        }
    }
    false
}

/// The resolved levels of a text: an odd level runs right to left.
pub struct Bidi {
    /// One level per byte; the bytes of a character share one.
    levels: Vec<u8>,
    /// Each paragraph's byte range and level. A line break ends a paragraph.
    paragraphs: Vec<(Range<usize>, u8)>,
}

impl Bidi {
    /// The levels of `text`, or `None` when nothing in `text` is right to left. With `auto`, each paragraph runs in the
    /// direction of its first strong character (`unicode-bidi: plaintext`); without, every paragraph starts left to
    /// right.
    pub fn new(text: &str, auto: bool) -> Option<Bidi> {
        if !has_rtl(text) {
            return None;
        }
        let info = BidiInfo::new(text, (!auto).then(Level::ltr));
        let levels = info.levels.iter().map(|level| level.number()).collect();
        let paragraphs = info
            .paragraphs
            .iter()
            .map(|paragraph| (paragraph.range.clone(), paragraph.level.number()))
            .collect();
        Some(Bidi { levels, paragraphs })
    }

    /// The level of the character at byte `at`; past the end, the last paragraph's.
    pub fn level_at(&self, at: usize) -> u8 {
        self.levels
            .get(at)
            .copied()
            .unwrap_or_else(|| self.paragraph_level_at(at))
    }

    /// The level of the paragraph holding byte `at`, which is the line direction of its lines: odd means right to
    /// left.
    pub fn paragraph_level_at(&self, at: usize) -> u8 {
        self.paragraphs
            .iter()
            .find(|(range, _)| at < range.end)
            .or(self.paragraphs.last())
            .map_or(0, |(_, level)| *level)
    }

    /// `text` cut wherever the level changes, each part's byte range in `text` with its level. `offset` is where
    /// `text` starts in the text the levels were resolved for.
    pub fn runs(&self, text: &str, offset: usize) -> Vec<(Range<usize>, u8)> {
        let mut runs: Vec<(Range<usize>, u8)> = Vec::new();
        for (at, character) in text.char_indices() {
            let level = self.level_at(offset + at);
            match runs.last_mut() {
                Some((run, run_level)) if *run_level == level => {
                    run.end = at + character.len_utf8();
                }
                _ => runs.push((at..at + character.len_utf8(), level)),
            }
        }
        runs
    }
}

/// The order, left to right, in which items of the given levels are drawn on one line (rule L2): from the highest
/// level down to the lowest odd one, each sequence of items at that level or above is reversed.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let Some(&highest) = levels.iter().max() else {
        return order;
    };
    let Some(lowest_odd) = levels.iter().copied().filter(|level| level % 2 == 1).min() else {
        return order;
    };
    for level in (lowest_odd..=highest).rev() {
        let mut start = 0;
        while start < order.len() {
            if levels[order[start]] < level {
                start += 1;
                continue;
            }
            let mut end = start;
            while end < order.len() && levels[order[end]] >= level {
                end += 1;
            }
            order[start..end].reverse();
            start = end;
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::{Bidi, has_rtl, visual_order};

    /// The text of each run in the order it is drawn, for a text that fits on one line.
    fn drawn(text: &str) -> Vec<String> {
        let bidi = Bidi::new(text, true).expect("the text has right-to-left characters");
        let mut runs = bidi.runs(text, 0);
        let levels: Vec<u8> = runs.iter().map(|(_, level)| *level).collect();
        let order = visual_order(&levels);
        let taken = std::mem::take(&mut runs);
        order
            .into_iter()
            .map(|at| text[taken[at].0.clone()].to_owned())
            .collect()
    }

    #[test]
    fn latin_text_has_nothing_to_reorder() {
        assert!(!has_rtl("Plain text, 123 \u{2068}name\u{2069} \u{1f600}"));
        assert!(Bidi::new("hello world", true).is_none());
    }

    #[test]
    fn pure_arabic_is_one_right_to_left_paragraph() {
        let text = "مرحبا بكم";
        let bidi = Bidi::new(text, true).unwrap();
        assert_eq!(bidi.paragraph_level_at(0), 1);
        let runs = bidi.runs(text, 0);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].1, 1);
        assert_eq!(drawn(text), [text]);
    }

    #[test]
    fn arabic_words_are_drawn_from_the_right() {
        // The sentence "hello world" word by word: each word is one item, the first one logically goes rightmost.
        let levels = [1, 1, 1];
        assert_eq!(visual_order(&levels), [2, 1, 0]);
    }

    #[test]
    fn latin_inside_arabic_keeps_its_own_direction_and_numbers_stay_in_reading_order() {
        let text = "أنا أحب Discord و Rust في 2026";
        let bidi = Bidi::new(text, true).unwrap();
        assert_eq!(bidi.paragraph_level_at(0), 1);
        let runs = bidi.runs(text, 0);
        let pieces: Vec<(&str, u8)> = runs
            .iter()
            .map(|(range, level)| (&text[range.clone()], *level))
            .collect();
        assert_eq!(
            pieces,
            [
                ("أنا أحب ", 1),
                ("Discord", 2),
                (" و ", 1),
                ("Rust", 2),
                (" في ", 1),
                ("2026", 2)
            ]
        );
        assert_eq!(
            drawn(text),
            ["2026", " في ", "Rust", " و ", "Discord", "أنا أحب "]
        );
    }

    #[test]
    fn arabic_inside_latin_is_a_left_to_right_paragraph_with_one_reversed_phrase() {
        let text = "Say مرحبا بكم now";
        let bidi = Bidi::new(text, true).unwrap();
        assert_eq!(bidi.paragraph_level_at(0), 0);
        assert_eq!(drawn(text), ["Say ", "مرحبا بكم", " now"]);
        // Two phrases in a row are reversed each, not together.
        assert_eq!(drawn("a אבג b דהו c"), ["a ", "אבג", " b ", "דהו", " c"]);
    }

    #[test]
    fn hebrew_is_right_to_left() {
        let text = "שלום עולם";
        let bidi = Bidi::new(text, true).unwrap();
        assert_eq!(bidi.paragraph_level_at(0), 1);
        assert_eq!(bidi.level_at(0), 1);
        assert_eq!(drawn(text), [text]);
    }

    #[test]
    fn each_line_break_starts_a_paragraph_with_its_own_direction() {
        let text = "hello\nمرحبا";
        let bidi = Bidi::new(text, true).unwrap();
        assert_eq!(bidi.paragraph_level_at(0), 0);
        assert_eq!(bidi.paragraph_level_at(text.find('م').unwrap()), 1);
    }

    #[test]
    fn nested_levels_reverse_from_the_highest_down() {
        // Levels 1 2 2 1: the two inner items read left to right, the whole sequence is reversed.
        assert_eq!(visual_order(&[1, 2, 2, 1]), [3, 1, 2, 0]);
        // Left-to-right items alone are untouched.
        assert_eq!(visual_order(&[0, 0, 0]), [0, 1, 2]);
        assert_eq!(visual_order(&[]), Vec::<usize>::new());
        // A right-to-left phrase between left-to-right words reverses only itself.
        assert_eq!(visual_order(&[0, 1, 1, 0]), [0, 2, 1, 3]);
    }
}
