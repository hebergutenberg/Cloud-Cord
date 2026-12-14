//! Byte sizes of what the app keeps in memory, shared by the memory report (`mem_report`) and the perf harness.

use gpui::RenderImage;

/// Bytes of a decoded picture as the atlas holds it: 4 per pixel and frame.
pub fn render_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| {
            let size = image.size(frame);
            size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
        })
        .sum()
}

/// The count and byte size of one cache, as one log field.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub items: usize,
    pub bytes: usize,
}

impl Size {
    pub fn add(&mut self, items: usize, bytes: usize) {
        self.items += items;
        self.bytes += bytes;
    }
}

impl std::fmt::Display for Size {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}/{}", self.items, self.bytes)
    }
}
