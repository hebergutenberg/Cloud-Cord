//! QuickThemeSwitcher (`src/equicordplugins/quickThemeSwitcher.discordDesktop/index.tsx`, GPL-3.0-or-later):
//! sortable list of built-in and local JSON custom themes plus cyclic index stepping.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CustomThemePreset {
    pub name: String,
    pub colors: Vec<u32>,
    #[serde(default)]
    pub angle: f32,
    #[serde(default = "default_mix")]
    pub base_mix: f32,
    #[serde(default)]
    pub light: bool,
}

fn default_mix() -> f32 {
    74.0
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ThemeTarget {
    BuiltIn {
        name: String,
        theme_proto: u8,
    },
    ClientPreset {
        name: String,
        theme_proto: u8,
        preset_id: u64,
    },
    LocalCustom(CustomThemePreset),
}

impl ThemeTarget {
    pub(crate) fn id(&self) -> String {
        match self {
            Self::BuiltIn { theme_proto, .. } => format!("builtin:{theme_proto}"),
            Self::ClientPreset { preset_id, .. } => format!("preset:{preset_id}"),
            Self::LocalCustom(c) => format!("local:{}", c.name),
        }
    }

    pub(crate) fn display_name(&self) -> &str {
        match self {
            Self::BuiltIn { name, .. } | Self::ClientPreset { name, .. } => name,
            Self::LocalCustom(c) => &c.name,
        }
    }

    pub(crate) fn is_local(&self) -> bool {
        matches!(self, Self::LocalCustom(_))
    }
}

pub(crate) fn sort_targets(targets: &mut [ThemeTarget], order: &str) {
    match order {
        "alphabetical" => targets.sort_by(|a, b| {
            a.display_name()
                .to_lowercase()
                .cmp(&b.display_name().to_lowercase())
        }),
        "reverse" => targets.sort_by(|a, b| {
            b.display_name()
                .to_lowercase()
                .cmp(&a.display_name().to_lowercase())
        }),
        _ => {}
    }
}

pub(crate) fn step_index(len: usize, current: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (current + 1) % len
    } else {
        (current + len - 1) % len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_and_steps_theme_targets() {
        let mut items = vec![
            ThemeTarget::BuiltIn {
                name: "Dark".into(),
                theme_proto: 3,
            },
            ThemeTarget::BuiltIn {
                name: "Ash".into(),
                theme_proto: 1,
            },
        ];
        sort_targets(&mut items, "alphabetical");
        assert_eq!(items[0].display_name(), "Ash");
        assert_eq!(step_index(items.len(), 0, false), 1);
        assert_eq!(step_index(items.len(), 1, true), 0);
    }
}
