//! Pure physics & RNG logic for Snowfall (`src/equicordplugins/snowfall/index.tsx`, GPL-3.0-or-later):
//! manages falling snowflake particles across the viewport with variant styles and configurable spawn rate.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnowType {
    Solid,
    Text,
    Image,
}

impl SnowType {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "solid" => Self::Solid,
            "image" => Self::Image,
            _ => Self::Text,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Flake {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub size: f32,
    pub opacity: f32,
    pub glyph: &'static str,
    pub angle: f32,
    pub spin: f32,
}

#[derive(Default)]
pub(crate) struct SnowField {
    pub flakes: Vec<Flake>,
    spawn_accum: f32,
    rng: u64,
}

const GLYPHS: &[&str] = &["❄", "❅", "❆", "✻", "✼"];

impl SnowField {
    fn next_u32(&mut self) -> u32 {
        if self.rng == 0 {
            self.rng = 0x9e37_79b9_7f4a_7c15;
        }
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 32) as u32
    }

    fn rand_range(&mut self, min: f32, max: f32) -> f32 {
        let unit = (self.next_u32() as f32) / (u32::MAX as f32);
        min + unit * (max - min)
    }

    /// Advance particle positions by `dt_secs` and spawn/prune within `viewport`.
    pub(crate) fn tick(
        &mut self,
        dt_secs: f32,
        viewport: (f32, f32),
        max_size: f32,
        speed: f32,
        flakes_per_second: f32,
    ) {
        let (width, height) = viewport;
        if width < 32.0 || height < 32.0 || dt_secs <= 0.0 {
            return;
        }
        let dt = dt_secs.min(0.1);
        for flake in &mut self.flakes {
            flake.x += flake.vx * dt;
            flake.y += flake.vy * dt;
            flake.angle += flake.spin * dt;
        }
        self.flakes.retain(|f| {
            f.y <= height + f.size * 2.0 && f.x >= -f.size * 2.0 && f.x <= width + f.size * 2.0
        });

        let min_size = (max_size * 0.35).max(6.0);
        let target_cap =
            (flakes_per_second * (height / speed.max(20.0))).clamp(8.0, 260.0) as usize;
        self.spawn_accum += flakes_per_second * dt;
        while self.spawn_accum >= 1.0 && self.flakes.len() < target_cap {
            self.spawn_accum -= 1.0;
            let size = self.rand_range(min_size, max_size.max(min_size));
            let x = self.rand_range(0.0, (width - size).max(1.0));
            let vy = speed * self.rand_range(0.75, 1.25);
            let vx = self.rand_range(-18.0, 18.0);
            let opacity = self.rand_range(0.45, 0.95);
            let glyph = GLYPHS[(self.next_u32() as usize) % GLYPHS.len()];
            let spin = self.rand_range(-0.9, 0.9);
            self.flakes.push(Flake {
                x,
                y: -size * 1.5,
                vx,
                vy,
                size,
                opacity,
                glyph,
                angle: 0.0,
                spin,
            });
        }
    }

    pub(crate) fn clear(&mut self) {
        self.flakes.clear();
        self.spawn_accum = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns_moves_and_prunes_flakes() {
        let mut field = SnowField::default();
        for _ in 0..20 {
            field.tick(0.05, (1280.0, 720.0), 30.0, 100.0, 10.0);
        }
        assert!(!field.flakes.is_empty());
        let y0 = field.flakes[0].y;
        field.tick(0.05, (1280.0, 720.0), 30.0, 100.0, 10.0);
        assert!(field.flakes[0].y > y0);
        field.clear();
        assert!(field.flakes.is_empty());
    }
}
