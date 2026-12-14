//! Pure simulation logic and SVG sprite generator for CursorBuddy (`src/equicordplugins/cursorBuddy`, GPL-3.0-or-later):
//! models the Oneko cat and roaming horse kinematics, idle states, cursor proximity fade, and custom colors.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuddyKind {
    Oneko,
    Horse,
}

impl BuddyKind {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "fathorse" => Self::Horse,
            _ => Self::Oneko,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BuddyConfig {
    pub kind: BuddyKind,
    pub speed: f32,
    pub fps: f32,
    pub fur_color: String,
    pub outline_color: String,
    pub horse_size: f32,
    pub fade: bool,
    pub freeroam: bool,
    pub shake: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuddyPose {
    Idle,
    Alert,
    Sleeping,
    Moving { dx: i8, dy: i8, leg: bool },
}

pub(crate) struct BuddyState {
    pub pos_x: f32,
    pub pos_y: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub frame: u32,
    pub idle_ticks: u32,
    pub freeroam_x: Option<f32>,
    pub freeroam_y: Option<f32>,
    pub shake_offset: (f32, f32),
    rng: u64,
}

impl Default for BuddyState {
    fn default() -> Self {
        Self {
            pos_x: 64.0,
            pos_y: 64.0,
            target_x: 64.0,
            target_y: 64.0,
            frame: 0,
            idle_ticks: 0,
            freeroam_x: None,
            freeroam_y: None,
            shake_offset: (0.0, 0.0),
            rng: 0x517c_c1b7_2722_0a95,
        }
    }
}

impl BuddyState {
    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 32) as u32
    }

    pub(crate) fn advance(&mut self, cfg: &BuddyConfig, viewport: (f32, f32)) -> BuddyPose {
        self.frame = self.frame.wrapping_add(1);
        let (w, h) = (viewport.0.max(64.0), viewport.1.max(64.0));

        let (goal_x, goal_y) =
            if cfg.kind == BuddyKind::Horse && cfg.freeroam && self.idle_ticks > 120 {
                if self.frame.is_multiple_of(72) || self.freeroam_x.is_none() {
                    let rx = (self.next_rand() % (w as u32).max(1)) as f32;
                    let ry = (self.next_rand() % (h as u32).max(1)) as f32;
                    self.freeroam_x = Some(rx.clamp(32.0, w - 32.0));
                    self.freeroam_y = Some(ry.clamp(32.0, h - 32.0));
                }
                (
                    self.freeroam_x.unwrap_or(self.target_x),
                    self.freeroam_y.unwrap_or(self.target_y),
                )
            } else {
                self.freeroam_x = None;
                self.freeroam_y = None;
                (self.target_x, self.target_y)
            };

        let diff_x = self.pos_x - goal_x;
        let diff_y = self.pos_y - goal_y;
        let distance = (diff_x * diff_x + diff_y * diff_y).sqrt();
        let stop_radius = if cfg.kind == BuddyKind::Oneko {
            48.0f32.max(cfg.speed)
        } else {
            (cfg.horse_size * 0.45).max(cfg.speed)
        };

        if distance < stop_radius {
            self.idle_ticks = self.idle_ticks.saturating_add(1);
            self.shake_offset = (0.0, 0.0);
            if self.idle_ticks > 40 {
                return BuddyPose::Sleeping;
            }
            return BuddyPose::Idle;
        }

        if self.idle_ticks > 2 && cfg.kind == BuddyKind::Oneko {
            self.idle_ticks = self.idle_ticks.min(6) - 1;
            self.shake_offset = (0.0, 0.0);
            return BuddyPose::Alert;
        }
        self.idle_ticks = 0;

        let step_dist = cfg.speed.max(1.0);
        self.pos_x = (self.pos_x - (diff_x / distance) * step_dist).clamp(16.0, w - 16.0);
        self.pos_y = (self.pos_y - (diff_y / distance) * step_dist).clamp(16.0, h - 16.0);

        if cfg.kind == BuddyKind::Horse && cfg.shake {
            let sx = ((self.frame % 3) as f32 - 1.0) * 1.5;
            let sy = (((self.frame / 2) % 3) as f32 - 1.0) * 1.5;
            self.shake_offset = (sx, sy);
        } else {
            self.shake_offset = (0.0, 0.0);
        }

        let dir_x = if diff_x / distance > 0.4 {
            -1
        } else if diff_x / distance < -0.4 {
            1
        } else {
            0
        };
        let dir_y = if diff_y / distance > 0.4 {
            -1
        } else if diff_y / distance < -0.4 {
            1
        } else {
            0
        };
        BuddyPose::Moving {
            dx: dir_x,
            dy: dir_y,
            leg: (self.frame / 2).is_multiple_of(2),
        }
    }

    pub(crate) fn opacity(&self, cfg: &BuddyConfig) -> f32 {
        if cfg.kind == BuddyKind::Horse && cfg.fade {
            let dx = self.pos_x - self.target_x;
            let dy = self.pos_y - self.target_y;
            let d = (dx * dx + dy * dy).sqrt();
            if d < cfg.horse_size * 0.7 {
                return 0.42;
            }
        }
        1.0
    }
}

pub(crate) fn sanitize_hex(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{}", trimmed.to_ascii_uppercase())
    } else {
        fallback.to_owned()
    }
}

/// Build an inline SVG bitmap representing the Oneko cat or horse frame cleanly without external fetches.
pub(crate) fn sprite_svg(cfg: &BuddyConfig, pose: BuddyPose) -> String {
    let fur = sanitize_hex(&cfg.fur_color, "#FFFFFF");
    let outline = sanitize_hex(&cfg.outline_color, "#000000");
    match cfg.kind {
        BuddyKind::Oneko => {
            let sleeping = matches!(pose, BuddyPose::Sleeping);
            let eyes = if sleeping {
                format!(
                    r##"<path d="M11 15h3M18 15h3" stroke="{outline}" stroke-width="1.6" stroke-linecap="round"/><text x="23" y="9" font-size="6" fill="{outline}">z</text>"##
                )
            } else {
                format!(
                    r##"<circle cx="12.5" cy="14.5" r="1.4" fill="{outline}"/><circle cx="19.5" cy="14.5" r="1.4" fill="{outline}"/>"##
                )
            };
            let stride = match pose {
                BuddyPose::Moving { leg: true, .. } => 1.5,
                BuddyPose::Moving { leg: false, .. } => -1.5,
                _ => 0.0,
            };
            let p1 = 10.0 + stride;
            let p2 = 20.0 - stride;
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <polygon points="7,12 10,4 14,10" fill="{fur}" stroke="{outline}" stroke-width="1.6" stroke-linejoin="round"/>
  <polygon points="25,12 22,4 18,10" fill="{fur}" stroke="{outline}" stroke-width="1.6" stroke-linejoin="round"/>
  <ellipse cx="16" cy="22" rx="7" ry="5" fill="{fur}" stroke="{outline}" stroke-width="1.6"/>
  <circle cx="16" cy="14" r="6.5" fill="{fur}" stroke="{outline}" stroke-width="1.6"/>
  {eyes}
  <polygon points="15,16.5 17,16.5 16,17.8" fill="#F48FB1"/>
  <circle cx="{p1}" cy="26.5" r="2.1" fill="{fur}" stroke="{outline}" stroke-width="1.4"/>
  <circle cx="{p2}" cy="26.5" r="2.1" fill="{fur}" stroke="{outline}" stroke-width="1.4"/>
</svg>"##
            )
        }
        BuddyKind::Horse => {
            let stride = match pose {
                BuddyPose::Moving { leg: true, .. } => 4.0,
                BuddyPose::Moving { leg: false, .. } => -4.0,
                _ => 0.0,
            };
            let l1 = 22.0 + stride;
            let l2 = 42.0 - stride;
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <ellipse cx="32" cy="34" rx="18" ry="13" fill="#8D5524" stroke="#3E2723" stroke-width="2.5"/>
  <rect x="{l1}" y="42" width="6" height="14" rx="3" fill="#6D4C41" stroke="#3E2723" stroke-width="2"/>
  <rect x="{l2}" y="42" width="6" height="14" rx="3" fill="#6D4C41" stroke="#3E2723" stroke-width="2"/>
  <circle cx="46" cy="22" r="9" fill="#8D5524" stroke="#3E2723" stroke-width="2.5"/>
  <polygon points="42,14 44,7 48,14" fill="#8D5524" stroke="#3E2723" stroke-width="2"/>
  <path d="M12 28 Q6 32 10 40" stroke="#3E2723" stroke-width="4" fill="none" stroke-linecap="round"/>
  <circle cx="49" cy="20" r="1.8" fill="#1A1A1A"/>
</svg>"##
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buddy_chases_cursor_and_renders_valid_svg() {
        let cfg = BuddyConfig {
            kind: BuddyKind::Oneko,
            speed: 12.0,
            fps: 24.0,
            fur_color: "#abcdef".into(),
            outline_color: "invalid".into(),
            horse_size: 120.0,
            fade: true,
            freeroam: true,
            shake: false,
        };
        let mut st = BuddyState {
            target_x: 400.0,
            target_y: 300.0,
            ..Default::default()
        };
        let pose = st.advance(&cfg, (1280.0, 720.0));
        assert!(matches!(pose, BuddyPose::Moving { .. }));
        assert!(st.pos_x > 64.0);
        let svg = sprite_svg(&cfg, pose);
        assert!(svg.contains("#ABCDEF"));
        assert!(svg.contains("#000000"));
    }
}
