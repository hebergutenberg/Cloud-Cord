//! PartyMode (`src/equicordplugins/partyMode/index.ts`, GPL-3.0-or-later):
//! combo bursts and intensity shake/confetti overlay while typing in chat.

use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::party_mode::{CONFETTI_PALETTE, ConfettiPiece, Intensity};
use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px, rgba};
use std::cell::RefCell;

const ID: &str = "PartyMode";

#[derive(Default)]
struct PartyUi {
    combo: u32,
    seed: u32,
    last_key_ms: i64,
    pieces: Vec<ConfettiPiece>,
}

thread_local! {
    static PARTY: RefCell<PartyUi> = RefCell::new(PartyUi::default());
}

fn read_intensity(state: &State) -> Option<Intensity> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Intensity::from_wire(
        state
            .value(ID, "superIntensePartyMode")
            .as_i64()
            .unwrap_or(0),
    ))
}

impl Root {
    pub(in crate::ui) fn party_mode_on_type(&self) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(intensity) = crate::plugins::with(read_intensity) else {
            return;
        };
        let now = chrono::Utc::now().timestamp_millis();
        PARTY.with(|cell| {
            let mut st = cell.borrow_mut();
            if now - st.last_key_ms > 2_000 {
                st.combo = 0;
            }
            st.last_key_ms = now;
            st.combo = st.combo.saturating_add(1);
            if st.combo >= intensity.combos_required() {
                for _ in 0..intensity.confetti_burst() {
                    st.seed = st.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let r1 = ((st.seed >> 16) & 0xff) as f32 / 255.0;
                    st.seed = st.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let r2 = ((st.seed >> 16) & 0xff) as f32 / 255.0;
                    let col = CONFETTI_PALETTE[(st.seed as usize) % CONFETTI_PALETTE.len()];
                    st.pieces.push(ConfettiPiece {
                        x: (r1 - 0.5) * 420.0,
                        y: -20.0 - r2 * 40.0,
                        vx: (r1 - 0.5) * 140.0,
                        vy: -80.0 - r2 * 110.0,
                        color: col,
                        age_ms: 0,
                        size: intensity.confetti_size(),
                    });
                }
                if st.pieces.len() > 80 {
                    let drop = st.pieces.len() - 80;
                    st.pieces.drain(..drop);
                }
            }
        });
    }

    pub(in crate::ui) fn party_mode_overlay(&self) -> Option<AnyElement> {
        if crate::plugins::bypassed() {
            return None;
        }
        let intensity = crate::plugins::with(read_intensity)?;
        let (combo, pieces) = PARTY.with(|cell| {
            let mut st = cell.borrow_mut();
            let now = chrono::Utc::now().timestamp_millis();
            if now - st.last_key_ms > 2_500 {
                st.combo = 0;
            }
            for p in &mut st.pieces {
                p.age_ms = p.age_ms.saturating_add(16);
                let dt = 0.016f32;
                p.x += p.vx * dt;
                p.y += p.vy * dt;
                p.vy += 260.0 * dt;
            }
            st.pieces.retain(|p| p.age_ms < 900);
            (st.combo, st.pieces.clone())
        });
        if combo < intensity.combos_required() && pieces.is_empty() {
            return None;
        }
        let mut layer = div()
            .absolute()
            .bottom(px(72.))
            .right(px(280.))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(4.));
        if combo >= intensity.combos_required() {
            let shake = if (combo % 2) == 0 {
                intensity.shake_px()
            } else {
                -intensity.shake_px()
            };
            layer = layer.child(
                div()
                    .ml(px(shake))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(999.))
                    .bg(rgba(0x5865_f2dd))
                    .text_size(px(12.))
                    .font_weight(FontWeight(800.))
                    .text_color(color("--white"))
                    .child(format!("{combo}x PARTY")),
            );
        }
        for p in pieces {
            let alpha = ((1.0 - (p.age_ms as f32 / 900.0)) * 255.0).clamp(0.0, 255.0) as u32;
            let col = (p.color & 0xffff_ff00) | alpha;
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(p.x))
                    .top(px(p.y))
                    .size(px(p.size))
                    .rounded(px(2.))
                    .bg(rgba(col)),
            );
        }
        Some(layer.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_intensity() {
        let mut state = State::default();
        assert!(read_intensity(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_intensity(&state), Some(Intensity::Normal));
    }
}
