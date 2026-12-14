//! What happens to the pictures of each video tile between the decoder and the screen, for the log: pictures that
//! arrived, were converted, failed to convert, were drawn and were held back by a pause, every five seconds, and a
//! warning when a tile stops changing while its pictures still arrive (the stream looks frozen to the user although
//! the network and the decoder are fine).
use super::video_tiles::Key;
use dc_voice::VideoSource;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How often the tally line is written.
pub(super) const TALLY_EVERY: Duration = Duration::from_secs(5);
/// A tile whose pictures keep arriving but which has not changed for this long is frozen.
pub(super) const FREEZE_AFTER: Duration = Duration::from_secs(2);

/// Why conversions are held back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pause {
    #[default]
    None,
    /// No window of the client is focused and the sharer's own preview pauses then.
    OwnPreviewUnfocused,
    /// The main window is minimised, hidden or covered.
    WindowOccluded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    arrived: u64,
    converted: u64,
    failed: u64,
    drawn: u64,
    paused: u64,
}

impl Counts {
    fn since(&self, earlier: &Self) -> Self {
        Self {
            arrived: self.arrived.saturating_sub(earlier.arrived),
            converted: self.converted.saturating_sub(earlier.converted),
            failed: self.failed.saturating_sub(earlier.failed),
            drawn: self.drawn.saturating_sub(earlier.drawn),
            paused: self.paused.saturating_sub(earlier.paused),
        }
    }
}

#[derive(Default)]
struct Tile {
    total: Counts,
    reported: Counts,
    last_arrival: Option<Instant>,
    last_converted: Option<Instant>,
    last_drawn: Option<Instant>,
    /// When the tile last changed or, before its first picture, when its first picture arrived.
    changed: Option<Instant>,
    frozen_since: Option<Instant>,
    frozen_total: Duration,
    freezes: u64,
}

/// The state that explains a freeze, for its warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Freeze {
    pub key: Key,
    pub for_ms: u64,
    pub pause: Pause,
    pub converting_ms: Option<u64>,
    pub arrived: u64,
    pub converted: u64,
    pub failed: u64,
    pub drawn_ago_ms: Option<u64>,
}

#[derive(Default)]
pub(super) struct Health {
    tiles: HashMap<Key, Tile>,
    next_tally: Option<Instant>,
    pub pause: Pause,
}

fn kind(key: &Key) -> &'static str {
    match key.1 {
        VideoSource::Camera => "camera",
        VideoSource::Stream(owner) if owner == key.0 => "stream",
        VideoSource::Stream(_) => "stream-other",
    }
}

fn ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

impl Health {
    /// `key` has received `total` pictures so far, the last at `at`.
    pub fn arrivals(&mut self, key: Key, total: u64, at: Instant) {
        let tile = self.tiles.entry(key).or_default();
        tile.total.arrived = total;
        tile.last_arrival = Some(at);
        tile.changed.get_or_insert(at);
    }

    pub fn converted(&mut self, key: Key, ok: bool, now: Instant) {
        let tile = self.tiles.entry(key).or_default();
        if ok {
            tile.total.converted += 1;
            tile.last_converted = Some(now);
            tile.changed = Some(now);
        } else {
            tile.total.failed += 1;
        }
    }

    pub fn drawn(&mut self, key: Key, now: Instant) {
        let tile = self.tiles.entry(key).or_default();
        tile.total.drawn += 1;
        tile.last_drawn = Some(now);
    }

    pub fn paused(&mut self, key: Key) {
        self.tiles.entry(key).or_default().total.paused += 1;
    }

    /// The source ended or started again: its counts and freeze start over.
    pub fn forget(&mut self, key: &Key) {
        self.tiles.remove(key);
    }

    /// Looks for tiles that stopped changing while their pictures arrive, and writes the tally when it is due.
    /// `converting` tells how long a tile's conversion has been running. Returns the freezes that began now.
    pub fn check(
        &mut self,
        now: Instant,
        paused: impl Fn(&Key) -> bool,
        converting: impl Fn(&Key) -> Option<Duration>,
    ) -> Vec<Freeze> {
        let mut began = Vec::new();
        for (key, tile) in &mut self.tiles {
            let arriving = tile
                .last_arrival
                .is_some_and(|at| now.saturating_duration_since(at) < FREEZE_AFTER);
            let still = tile
                .changed
                .is_some_and(|at| now.saturating_duration_since(at) >= FREEZE_AFTER);
            // A paused tile holds its picture on purpose; that is reported as paused, not as a freeze.
            let frozen = arriving && still && !paused(key);
            match (frozen, tile.frozen_since) {
                (true, None) => {
                    let since = tile.changed.unwrap_or(now);
                    tile.frozen_since = Some(since);
                    tile.freezes += 1;
                    let freeze = Freeze {
                        key: *key,
                        for_ms: ms(now.saturating_duration_since(since)),
                        pause: self.pause,
                        converting_ms: converting(key).map(ms),
                        arrived: tile.total.arrived,
                        converted: tile.total.converted,
                        failed: tile.total.failed,
                        drawn_ago_ms: tile
                            .last_drawn
                            .map(|at| ms(now.saturating_duration_since(at))),
                    };
                    tracing::warn!(
                        tile = kind(key),
                        frozen_ms = freeze.for_ms,
                        pause = ?freeze.pause,
                        converting_ms = ?freeze.converting_ms,
                        arrived = freeze.arrived,
                        converted = freeze.converted,
                        failed = freeze.failed,
                        drawn_ago_ms = ?freeze.drawn_ago_ms,
                        "video tile frozen: pictures arrive but the tile has not changed"
                    );
                    began.push(freeze);
                }
                (false, Some(since)) => {
                    let lasted = tile.changed.unwrap_or(now).saturating_duration_since(since);
                    tile.frozen_total += lasted;
                    tile.frozen_since = None;
                    tracing::info!(
                        tile = kind(key),
                        frozen_ms = ms(lasted),
                        recovered = !arriving || !still,
                        "video tile freeze ended"
                    );
                }
                _ => {}
            }
        }
        if self.next_tally.is_none_or(|at| now >= at) {
            if self.next_tally.is_some() {
                self.tally(now);
            }
            self.next_tally = Some(now + TALLY_EVERY);
        }
        began
    }

    fn tally(&mut self, now: Instant) {
        for (key, tile) in &mut self.tiles {
            let delta = tile.total.since(&tile.reported);
            tile.reported = tile.total;
            let frozen_now = tile
                .frozen_since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
            tracing::debug!(
                tile = kind(key),
                arrived = delta.arrived,
                converted = delta.converted,
                failed = delta.failed,
                drawn = delta.drawn,
                paused = delta.paused,
                pause = ?self.pause,
                last_picture_ms = ?tile.last_arrival.map(|at| ms(now.saturating_duration_since(at))),
                last_change_ms = ?tile.changed.map(|at| ms(now.saturating_duration_since(at))),
                freezes = tile.freezes,
                frozen_ms = ms(tile.frozen_total + frozen_now),
                "video tile tally"
            );
        }
    }

    #[cfg(test)]
    fn frozen(&self, key: &Key) -> bool {
        self.tiles
            .get(key)
            .is_some_and(|tile| tile.frozen_since.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_that_stops_changing_while_pictures_arrive_is_frozen_until_it_changes() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let key = (1, VideoSource::Stream(1));
        let mut health = Health::default();
        let mut arrived = 0;
        for step in 0..40u64 {
            arrived += 1;
            health.arrivals(key, arrived, at(step * 100));
            if step < 10 {
                health.converted(key, true, at(step * 100));
            }
            let began = health.check(
                at(step * 100),
                |_| false,
                |_| Some(Duration::from_millis(5)),
            );
            if step == 30 {
                assert!(health.frozen(&key));
            }
            if step == 29 {
                assert_eq!(
                    began.len(),
                    1,
                    "one warning when the freeze passes two seconds"
                );
                assert_eq!(began[0].converted, 10);
            } else {
                assert!(began.is_empty());
            }
        }
        health.converted(key, true, at(4_000));
        health.check(at(4_000), |_| false, |_| None);
        assert!(!health.frozen(&key));
        assert_eq!(
            health.tiles[&key].frozen_total,
            Duration::from_millis(3_100)
        );
    }

    #[test]
    fn a_paused_or_silent_tile_is_not_frozen() {
        let start = Instant::now();
        let key = (1, VideoSource::Camera);
        let mut health = Health::default();
        health.arrivals(key, 1, start);
        health.converted(key, true, start);
        // Pictures arrive but the window is covered: held on purpose.
        health.arrivals(key, 50, start + Duration::from_secs(3));
        assert!(
            health
                .check(start + Duration::from_secs(3), |_| true, |_| None)
                .is_empty()
        );
        // Nothing arrives any more: a still source, not a frozen tile.
        assert!(
            health
                .check(start + Duration::from_secs(9), |_| false, |_| None)
                .is_empty()
        );
    }
}
