//! PartyMode (`src/equicordplugins/partyMode/index.ts`, GPL-3.0-or-later):
//! combo tracking, intensity configuration, and confetti/shake kinematics.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intensity {
    Normal,
    Better,
    ProjectX,
}

impl Intensity {
    pub(crate) fn from_wire(v: i64) -> Self {
        match v {
            1 => Self::Better,
            2 => Self::ProjectX,
            _ => Self::Normal,
        }
    }

    pub(crate) fn combos_required(self) -> u32 {
        match self {
            Self::Normal => 5,
            Self::Better | Self::ProjectX => 1,
        }
    }

    pub(crate) fn shake_px(self) -> f32 {
        match self {
            Self::Normal => 2.0,
            Self::Better => 3.5,
            Self::ProjectX => 8.0,
        }
    }

    pub(crate) fn confetti_burst(self) -> usize {
        match self {
            Self::Normal => 5,
            Self::Better => 8,
            Self::ProjectX => 15,
        }
    }

    pub(crate) fn confetti_size(self) -> f32 {
        match self {
            Self::Normal => 10.0,
            Self::Better => 8.0,
            Self::ProjectX => 14.0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ConfettiPiece {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub color: u32,
    pub age_ms: u64,
    pub size: f32,
}

pub(crate) const CONFETTI_PALETTE: &[u32] = &[
    0xff47_7eff,
    0x5865_f2ff,
    0x57f2_87ff,
    0xfee7_5cff,
    0xeb45_9eff,
    0x00d2_ffff,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intensity_presets_scale_shake_and_confetti() {
        assert_eq!(Intensity::from_wire(0), Intensity::Normal);
        assert_eq!(Intensity::Normal.combos_required(), 5);
        assert_eq!(Intensity::ProjectX.confetti_burst(), 15);
        assert!(Intensity::ProjectX.shake_px() > Intensity::Better.shake_px());
    }
}
