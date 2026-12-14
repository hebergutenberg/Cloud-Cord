//! CollapsibleUI (`src/equicordplugins/collapsibleUi/{index.tsx,settings.ts}`, GPL-3.0-or-later):
//! clamps detached floating user-area coordinates to viewport bounds.

pub(crate) const DETACHED_WIDTH: f32 = 280.0;
pub(crate) const DETACHED_HEIGHT: f32 = 56.0;
const EDGE_MARGIN: f32 = 12.0;

/// Resolves `(x, y)` for the detached user panel, falling back to bottom-left above margin when `< 0`.
pub(crate) fn clamp_detached_position(
    stored_x: f32,
    stored_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    panel_w: f32,
    panel_h: f32,
) -> (f32, f32) {
    let max_x = (viewport_w - panel_w - EDGE_MARGIN).max(EDGE_MARGIN);
    let max_y = (viewport_h - panel_h - EDGE_MARGIN).max(EDGE_MARGIN);
    let x = if stored_x < 0.0 {
        EDGE_MARGIN
    } else {
        stored_x.clamp(EDGE_MARGIN, max_x)
    };
    let y = if stored_y < 0.0 {
        (viewport_h - panel_h - EDGE_MARGIN).max(EDGE_MARGIN)
    } else {
        stored_y.clamp(EDGE_MARGIN, max_y)
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_bottom_left_and_clamps_within_viewport() {
        let (dx, dy) = clamp_detached_position(-1.0, -1.0, 1280.0, 720.0, 280.0, 56.0);
        assert_eq!(dx, 12.0);
        assert_eq!(dy, 652.0);

        let (cx, cy) = clamp_detached_position(9000.0, 9000.0, 800.0, 600.0, 280.0, 56.0);
        assert_eq!(cx, 508.0);
        assert_eq!(cy, 532.0);
    }
}
