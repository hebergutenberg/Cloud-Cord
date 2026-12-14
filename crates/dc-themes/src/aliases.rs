//! Bidirectional alias bridge between legacy BetterDiscord / pre-Visual-Refresh Discord CSS variables,
//! popular theme pack root variables (ClearVision, Midnight, etc.), and Gravecord's Visual Refresh tokens.

use crate::color::shift_lightness;
use std::collections::HashMap;

/// Maps legacy Discord CSS token names to the modern Visual Refresh `dc-tokens` names Gravecord queries.
/// Only applied when the target modern token was NOT explicitly set by the theme itself.
const LEGACY_TO_MODERN: &[(&str, &[&str])] = &[
    (
        "--background-primary",
        &[
            "--background-base-low",
            "--chat-background-default",
            "--chat-background",
            "--bg-base-primary",
        ],
    ),
    (
        "--background-secondary",
        &[
            "--background-base-lower",
            "--channel-background-default",
            "--bg-base-secondary",
        ],
    ),
    (
        "--background-secondary-alt",
        &[
            "--background-secondary-alt",
            "--background-base-lowest",
            "--app-frame-background",
        ],
    ),
    (
        "--background-tertiary",
        &[
            "--background-base-lowest",
            "--app-frame-background",
            "--bg-base-tertiary",
        ],
    ),
    (
        "--background-floating",
        &[
            "--background-surface-higher",
            "--background-surface-highest",
            "--background-surface-high",
        ],
    ),
    (
        "--background-surface-high",
        &["--background-surface-high", "--background-surface-higher"],
    ),
    ("--background-accent", &["--background-accent"]),
    (
        "--background-modifier-hover",
        &["--background-mod-subtle", "--background-mod-muted"],
    ),
    (
        "--background-modifier-active",
        &["--background-mod-normal"],
    ),
    (
        "--background-modifier-selected",
        &["--background-mod-strong", "--background-mod-normal"],
    ),
    (
        "--background-modifier-accent",
        &["--border-subtle", "--border-faint", "--app-frame-border"],
    ),
    (
        "--channeltextarea-background",
        &[
            "--chat-input-container-background",
            "--input-background-default",
            "--background-surface-high",
        ],
    ),
    (
        "--header-primary",
        &["--text-strong", "--header-primary"],
    ),
    (
        "--header-secondary",
        &["--text-muted", "--header-secondary"],
    ),
    (
        "--text-normal",
        &["--text-default", "--text-normal"],
    ),
    ("--text-muted", &["--text-muted"]),
    ("--text-link", &["--text-link"]),
    (
        "--channels-default",
        &[
            "--channels-default",
            "--interactive-text-default",
            "--icon-muted",
        ],
    ),
    (
        "--interactive-normal",
        &[
            "--interactive-text-default",
            "--interactive-icon-default",
            "--icon-default",
        ],
    ),
    (
        "--interactive-hover",
        &[
            "--interactive-text-hover",
            "--interactive-icon-hover",
            "--icon-strong",
        ],
    ),
    (
        "--interactive-active",
        &[
            "--interactive-text-active",
            "--interactive-icon-active",
            "--text-strong",
        ],
    ),
    (
        "--interactive-muted",
        &[
            "--interactive-muted",
            "--text-subtle",
            "--icon-subtle",
        ],
    ),
    (
        "--brand-experiment",
        &[
            "--background-brand",
            "--brand-500",
            "--control-primary-background-default",
            "--text-brand",
            "--badge-primary-background",
        ],
    ),
    (
        "--brand-experiment-500",
        &[
            "--background-brand",
            "--brand-500",
            "--control-primary-background-default",
        ],
    ),
    (
        "--brand-experiment-560",
        &["--brand-560", "--control-primary-background-hover"],
    ),
    (
        "--brand-experiment-600",
        &["--brand-600", "--control-primary-background-active"],
    ),
    (
        "--scrollbar-auto-thumb",
        &["--scrollbar-auto-thumb", "--scrollbar-thin-thumb"],
    ),
    ("--scrollbar-thin-thumb", &["--scrollbar-thin-thumb"]),
    ("--scrollbar-auto-track", &["--scrollbar-auto-track"]),
    (
        "--bg-overlay-app-frame",
        &["--app-frame-background", "--background-base-lowest"],
    ),
    (
        "--bg-overlay-chat",
        &["--background-base-low", "--chat-background-default"],
    ),
    (
        "--bg-overlay-1",
        &["--background-surface-high"],
    ),
    (
        "--bg-overlay-2",
        &["--background-base-lower"],
    ),
    (
        "--bg-overlay-3",
        &["--background-base-lowest"],
    ),
    // Popular theme-framework root vars (ClearVision / Midnight / FrostedGlass fallbacks)
    (
        "--main-color",
        &[
            "--background-brand",
            "--brand-500",
            "--control-primary-background-default",
            "--text-brand",
        ],
    ),
    (
        "--hover-color",
        &["--brand-560", "--control-primary-background-hover"],
    ),
    (
        "--bg-4",
        &["--background-base-low", "--chat-background-default"],
    ),
    (
        "--bg-3",
        &["--background-base-lower", "--background-base-lowest"],
    ),
    (
        "--accent-2",
        &[
            "--background-brand",
            "--brand-500",
            "--control-primary-background-default",
        ],
    ),
];

/// Applies legacy-to-modern token aliases and derives missing brand hover/active shades
/// without ever clobbering tokens the theme explicitly defined.
pub fn expand_aliases(tokens: &mut HashMap<String, u32>) {
    let explicit: HashMap<String, u32> = tokens.clone();

    for &(src, targets) in LEGACY_TO_MODERN {
        if let Some(&val) = explicit.get(src) {
            for &dst in targets {
                tokens.entry(dst.to_owned()).or_insert(val);
            }
        }
    }

    // Modern -> closely-coupled Visual Refresh siblings when only one of the pair is overridden
    const MODERN_SIBLINGS: &[(&str, &[&str])] = &[
        (
            "--background-base-low",
            &["--chat-background-default", "--chat-background"],
        ),
        (
            "--background-base-lower",
            &["--channel-background-default"],
        ),
        ("--background-base-lowest", &["--app-frame-background"]),
        ("--background-brand", &["--brand-500", "--control-primary-background-default"]),
        ("--brand-500", &["--background-brand", "--control-primary-background-default"]),
        ("--text-default", &["--text-normal"]),
        ("--interactive-text-default", &["--channels-default", "--icon-default"]),
        ("--interactive-text-hover", &["--interactive-icon-hover"]),
        ("--interactive-text-active", &["--interactive-icon-active"]),
    ];

    let after_legacy = tokens.clone();
    for &(src, targets) in MODERN_SIBLINGS {
        if let Some(&val) = after_legacy.get(src) {
            for &dst in targets {
                tokens.entry(dst.to_owned()).or_insert(val);
            }
        }
    }

    // If a theme overrides `--brand-500` / `--background-brand` but not hover/active states, derive them cleanly.
    if let Some(&brand) = tokens
        .get("--brand-500")
        .or_else(|| tokens.get("--background-brand"))
    {
        tokens
            .entry("--brand-560".to_owned())
            .or_insert_with(|| shift_lightness(brand, -0.05));
        tokens
            .entry("--brand-600".to_owned())
            .or_insert_with(|| shift_lightness(brand, -0.10));
        tokens
            .entry("--control-primary-background-hover".to_owned())
            .or_insert_with(|| shift_lightness(brand, -0.05));
        tokens
            .entry("--control-primary-background-active".to_owned())
            .or_insert_with(|| shift_lightness(brand, -0.10));
    }
}

#[cfg(test)]
mod tests {
    use super::expand_aliases;
    use std::collections::HashMap;

    #[test]
    fn maps_legacy_betterdiscord_vars_without_clobbering_explicit_modern_tokens() {
        let mut map = HashMap::new();
        map.insert("--background-primary".to_owned(), 0x1e1e_2eff);
        map.insert("--background-secondary".to_owned(), 0x1818_25ff);
        map.insert("--brand-experiment".to_owned(), 0xcba6_f7ff);
        // Explicit override on --chat-background-default must win over --background-primary alias
        map.insert("--chat-background-default".to_owned(), 0x1111_1bff);

        expand_aliases(&mut map);

        assert_eq!(map.get("--background-base-low"), Some(&0x1e1e_2eff));
        assert_eq!(map.get("--background-base-lower"), Some(&0x1818_25ff));
        assert_eq!(map.get("--chat-background-default"), Some(&0x1111_1bff));
        assert_eq!(map.get("--brand-500"), Some(&0xcba6_f7ff));
        assert!(map.contains_key("--control-primary-background-hover"));
    }
}
