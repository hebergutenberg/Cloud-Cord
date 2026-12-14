//! The channel list of a server builds only the rows near the view. The rows far from it take one empty box of
//! the height the list's own bookkeeping gives them (the same figures place the unread bars and scroll a channel
//! into view). That bookkeeping is checked against what was laid out: when the content's height stops following
//! it, every row is built again until another server is opened.

use dc_state::Id;

/// What the last frames of one server's channel list were built from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct State {
    guild: Option<Id>,
    /// The bookkept height and the laid-out content height of the last frame that built every row.
    full: Option<(f32, f32)>,
    /// The bookkept height of the last frame, and whether it left rows out.
    last: Option<(f32, bool)>,
    /// The bookkeeping was found off.
    off: bool,
}

impl State {
    /// Before the rows of `guild` are built: `content` is the height the last frame laid out, when the list
    /// scrolls. Says whether rows far from view may be left out of this frame.
    pub(super) fn begin(&mut self, guild: Id, content: Option<f32>) -> bool {
        if self.guild != Some(guild) {
            *self = Self {
                guild: Some(guild),
                ..Self::default()
            };
            return false;
        }
        if let (Some((model, windowed)), Some(content)) = (self.last, content) {
            if !windowed {
                self.full = Some((model, content));
            } else if let Some((full_model, full_content)) = self.full
                && ((content - model) - (full_content - full_model)).abs() > 0.5
            {
                self.off = true;
            }
        }
        !self.off && self.full.is_some()
    }

    /// The bookkeeping of this server was found off.
    #[cfg(any(test, feature = "capture"))]
    pub(super) fn is_off(&self) -> bool {
        self.off
    }

    /// After the rows are built: the height the bookkeeping gives them, and whether rows were left out.
    pub(super) fn end(&mut self, model: f32, windowed: bool) {
        self.last = Some((model, windowed));
    }
}

/// The rows to build, in the list's content: the view and a view's height on either side.
pub(super) fn near_span(scrolled: f32, view: f32) -> (f32, f32) {
    (scrolled - view, scrolled + 2. * view)
}

/// Whether a row of `height` at `top` lies outside `near` (nothing does when there is none).
pub(super) fn is_far(near: Option<(f32, f32)>, top: f32, height: f32) -> bool {
    near.is_some_and(|(from, to)| top + height < from || top > to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_left_out_only_after_a_frame_that_built_them_all_was_measured() {
        let mut state = State::default();
        // The first frame of a server builds every row, and so does the next: nothing is measured yet.
        assert!(!state.begin(7, Some(900.)));
        state.end(2000., false);
        // That frame laid out 2016px for 2000px of rows (the list's own padding): rows may be left out now.
        assert!(state.begin(7, Some(2016.)));
        state.end(2000., true);
        // A channel is created: 34px more in the books and on screen.
        assert!(state.begin(7, Some(2016.)));
        state.end(2034., true);
        assert!(state.begin(7, Some(2050.)));
        state.end(2034., true);
        // A list that fits the view says nothing either way.
        assert!(state.begin(7, None));
        state.end(2034., true);
        // The content is 6px off the books: every row is built from here on.
        assert!(!state.is_off());
        assert!(!state.begin(7, Some(2056.)));
        assert!(state.is_off());
        state.end(2034., false);
        assert!(!state.begin(7, Some(2056.)));
        // Another server starts over.
        assert!(!state.begin(8, Some(2056.)));
        state.end(500., false);
        assert!(state.begin(8, Some(516.)));
    }

    #[test]
    fn rows_within_a_view_of_the_view_are_near() {
        let near = Some(near_span(1000., 600.));
        assert_eq!(near, Some((400., 2200.)));
        assert!(is_far(near, 300., 34.));
        assert!(!is_far(near, 380., 34.));
        assert!(!is_far(near, 2200., 34.));
        assert!(is_far(near, 2201., 34.));
        assert!(!is_far(None, 9000., 34.));
    }
}
