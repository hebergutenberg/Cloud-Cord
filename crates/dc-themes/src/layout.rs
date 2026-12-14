//! Panel geometry a theme gives the official client's layout boxes, reduced to the few numbers gravecord's shell
//! can honour: the spacing between floating panels, their corner radius and their border.
//!
//! Themes such as Midnight restyle the boxes of the main window by their class names: the server list
//! (`guilds_pog62O`), the channel list (`sidebarList_pog62O`), the user panel (`panels_pog62O`), the chat
//! (`chatContent_z_gUBg`), the chat's title bar (`subtitleContainer_z_gUBg`) and the member list
//! (`container_86es0b`), plus the two boxes holding them (`sidebar_pog62O`, `page_pog62O`). Only a rule whose
//! selector ends in exactly one of those classes, with nothing but root scopes in front of it, is read; everything
//! else stays selector territory the engine does not match.

use crate::color::{eval_numeric, parse_color, split_top_level};
use std::collections::HashMap;

/// A layout box of the main window, by its class in the pinned build: stylesheet 795186 for the `_pog62O` sidebar
/// group, 264141 for the chat's `_z_gUBg`, 831130 for the member list's `_86es0b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Panel {
    /// `.sidebar_pog62O`: server list, channel list and user panel together.
    Sidebar,
    /// `.guilds_pog62O`: the server list.
    Guilds,
    /// `.sidebarList_pog62O`: the channel list, or the direct message list.
    SidebarList,
    /// `.panels_pog62O`: the user panel.
    Panels,
    /// `.page_pog62O`: everything right of the sidebar.
    Page,
    /// `.subtitleContainer_z_gUBg`: the chat's title bar.
    ChatHeader,
    /// `.chatContent_z_gUBg`: the messages and the composer.
    ChatContent,
    /// `.messagesWrapper_8AE1Qq`: the message list when the input is a separate panel.
    Messages,
    /// `.container_86es0b`: the member list.
    Members,
}

pub(crate) fn panel_of_class(class: &str) -> Option<Panel> {
    Some(match class {
        "sidebar_pog62O" => Panel::Sidebar,
        "guilds_pog62O" => Panel::Guilds,
        "sidebarList_pog62O" => Panel::SidebarList,
        "panels_pog62O" => Panel::Panels,
        "page_pog62O" => Panel::Page,
        "subtitleContainer_z_gUBg" => Panel::ChatHeader,
        "chatContent_z_gUBg" => Panel::ChatContent,
        "messagesWrapper_8AE1Qq" => Panel::Messages,
        "container_86es0b" => Panel::Members,
        _ => return None,
    })
}

/// The box properties read from panel rules, shorthands already split into their sides.
pub(crate) const PANEL_PROPS: &[&str] = &[
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "margin-inline-start",
    "margin-inline-end",
    "padding",
    "padding-right",
    "padding-bottom",
    "border",
    "border-width",
    "border-color",
    "border-radius",
    "background-color",
];

/// Splits a box shorthand (`margin`, `padding`) into its four longhands; longhands pass through, the logical
/// `-inline-start` / `-inline-end` sides as `-left` / `-right` (gravecord lays out left to right here).
pub(crate) fn expand_box_shorthand(name: &str, value: &str) -> Vec<(String, String)> {
    match name {
        "margin" | "padding" => {
            let parts: Vec<&str> = split_top_level(value.trim(), ' ')
                .into_iter()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            let (t, r, b, l) = match parts.as_slice() {
                [a] => (*a, *a, *a, *a),
                [a, b] => (*a, *b, *a, *b),
                [a, b, c] => (*a, *b, *c, *b),
                [a, b, c, d, ..] => (*a, *b, *c, *d),
                [] => return Vec::new(),
            };
            ["top", "right", "bottom", "left"]
                .into_iter()
                .zip([t, r, b, l])
                .map(|(side, v)| (format!("{name}-{side}"), v.to_owned()))
                .collect()
        }
        "margin-inline-start" => vec![("margin-left".to_owned(), value.to_owned())],
        "margin-inline-end" => vec![("margin-right".to_owned(), value.to_owned())],
        _ => vec![(name.to_owned(), value.to_owned())],
    }
}

/// Overrides for native controls in floating-panel themes. A missing variable
/// leaves the corresponding control in its standard layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeShell {
    /// Move the trailing window buttons into a chat header where it fits.
    pub chat_header_bar: bool,
    pub top_gap: Option<f32>,
    pub control_size: Option<f32>,
    pub control_colors: [Option<u32>; 3],
    pub home_icon: HomeIcon,
    pub home_size: Option<f32>,
    pub home_color: Option<u32>,
    pub home_selected: Option<u32>,
    pub input_height: Option<f32>,
    pub separate_input: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HomeIcon {
    #[default]
    Standard,
    Hidden,
    Moon,
}

impl ThemeShell {
    pub(crate) fn from_vars(vars: &HashMap<String, String>) -> Self {
        let get = |key: &str| vars.get(key).map_or("", |s| s.trim());
        let length =
            |key: &str, min: f32, max: f32| eval_length(get(key)).map(|n| n.clamp(min, max));
        let moon = get("--dms-icon-svg-url")
            .strip_prefix("url(")
            .and_then(|url| url.strip_suffix(')'))
            .map(|url| url.trim().trim_matches(['\'', '"']))
            .is_some_and(|url| url.rsplit('/').next() == Some("Font_Awesome_5_solid_moon.svg"));
        // No CSS file can make the rail fetch an arbitrary external SVG. The
        // default crescent has a bundled icon. Unknown masks retain Home.
        let home_icon = match get("--custom-dms-icon") {
            "custom" if moon => HomeIcon::Moon,
            "hide" => HomeIcon::Hidden,
            _ => HomeIcon::Standard,
        };
        let home_size = get("--dms-icon-svg-size")
            .strip_suffix('%')
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|size| size.is_finite())
            .map(|size| (26. * size / 100.).clamp(8., 36.))
            .or_else(|| length("--dms-icon-svg-size", 8., 36.));
        let controls = get("--custom-window-controls") == "on";
        Self {
            chat_header_bar: get("--top-bar-button-position") == "titlebar",
            top_gap: length("--top-bar-height", 8., 48.),
            control_size: controls
                .then(|| length("--window-control-size", 10., 20.).unwrap_or(14.)),
            control_colors: ["--idle", "--online", "--dnd"].map(|key| parse_color(get(key))),
            home_icon,
            home_size,
            home_color: parse_color(get("--dms-icon-color-before")),
            home_selected: parse_color(get("--dms-icon-color-after")),
            input_height: length("--chatbar-height", 36., 80.),
            separate_input: get("--custom-chatbar") == "separated",
        }
    }
}

/// Floating-panel geometry for the main window, present when a theme puts space between the panels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeLayout {
    /// Space between the panels and around them (Midnight's `--gap`), in logical pixels.
    pub gap: f32,
    /// Corner radius of each panel.
    pub radius: f32,
    /// Border width of each panel (Midnight's `--border-thickness`).
    pub border_width: f32,
    /// Border colour (`0xRRGGBBAA`); `None` keeps the default panel border token.
    pub border_color: Option<u32>,
    /// Fill of each panel (`0xRRGGBBAA`); `None` keeps the default panel surface token.
    pub background: Option<u32>,
    /// The server list runs the full height and the user panel sits under the channel list only (Midnight's
    /// `--small-user-panel: on`, which drops the server list's bottom margin to 0).
    pub rail_full_height: bool,
    pub shell: ThemeShell,
}

/// One length (`12px`, `0`, `calc(0 + 12px)`), already free of `var()`. Percentages and unknown units are `None`.
pub(crate) fn eval_length(value: &str) -> Option<f32> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    match eval_numeric(v) {
        Some((n, false)) if n.is_finite() => Some(n),
        _ => None,
    }
}

/// Reads the layout out of each panel's cascaded, `var()`-expanded properties.
pub(crate) fn derive_layout(
    props: &HashMap<(Panel, String), String>,
    shell: ThemeShell,
) -> Option<ThemeLayout> {
    let get = |panel: Panel, prop: &str| props.get(&(panel, prop.to_owned())).map(String::as_str);
    let len = |panel: Panel, prop: &str| get(panel, prop).and_then(eval_length);

    let gap = [
        len(Panel::Guilds, "margin-right"),
        len(Panel::Sidebar, "margin-left"),
        len(Panel::Members, "margin-left"),
        len(Panel::Page, "padding-right"),
    ]
    .into_iter()
    .flatten()
    .find(|g| *g > 0.)?;

    // In separated mode the outer chat box deliberately resets its border
    // and radius to zero. The message list now carries the panel style.
    let bordered = [
        if shell.separate_input {
            Panel::Messages
        } else {
            Panel::ChatContent
        },
        Panel::SidebarList,
        Panel::Guilds,
        Panel::Members,
    ];
    let radius = bordered
        .iter()
        .find_map(|p| {
            get(*p, "border-radius")
                .and_then(|v| split_top_level(v.trim(), ' ').first().copied())
                .and_then(eval_length)
        })
        .unwrap_or(0.)
        .max(0.);

    let mut border_width = None;
    let mut border_color = None;
    for panel in bordered {
        if let Some(border) = get(panel, "border") {
            let (w, c) = parse_border_shorthand(border);
            border_width = border_width.or(w);
            border_color = border_color.or(c);
        }
        border_width = border_width.or_else(|| len(panel, "border-width"));
        border_color = border_color.or_else(|| get(panel, "border-color").and_then(parse_color));
        if border_width.is_some() {
            break;
        }
    }

    let background = bordered
        .iter()
        .find_map(|p| get(*p, "background-color").and_then(parse_color));

    Some(ThemeLayout {
        gap,
        radius,
        border_width: border_width.unwrap_or(0.).max(0.),
        border_color,
        background,
        rail_full_height: len(Panel::Guilds, "margin-bottom") == Some(0.),
        shell,
    })
}

/// `border: <width> <style> <color>` in any order: `none` as a style means no border.
fn parse_border_shorthand(value: &str) -> (Option<f32>, Option<u32>) {
    let mut width = None;
    let mut color = None;
    for part in split_top_level(value.trim(), ' ') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if part.eq_ignore_ascii_case("none") || part.eq_ignore_ascii_case("hidden") {
            return (Some(0.), None);
        }
        if let Some(w) = eval_length(part) {
            width = Some(w);
        } else if let Some(c) = parse_color(part) {
            color = Some(c);
        }
    }
    (width, color)
}

/// The official client's length variables a theme's `calc()` may lean on, at their `:root` values: spacing, sizes and
/// radii from stylesheet 952007 (the default density), the server list's from 419070.
pub(crate) fn discord_length_default(name: &str) -> Option<&'static str> {
    Some(match name {
        "--space-0" | "--size-0" | "--radius-none" => "0px",
        "--space-4" | "--size-4" | "--space-xxs" | "--size-xxs" | "--radius-xs" => "4px",
        "--space-6" => "6px",
        "--space-8" | "--size-8" | "--space-xs" | "--size-xs" | "--radius-sm" => "8px",
        "--space-10" => "10px",
        "--space-12" | "--size-12" | "--space-sm" | "--size-sm" | "--radius-md" => "12px",
        "--space-16"
        | "--size-16"
        | "--space-md"
        | "--size-md"
        | "--radius-lg"
        | "--custom-guild-list-padding" => "16px",
        "--space-20" | "--size-20" | "--space-lg" | "--size-lg" => "20px",
        "--space-24" | "--size-24" | "--space-xl" | "--size-xl" | "--radius-xl" => "24px",
        "--space-26" => "26px",
        "--space-30" => "30px",
        "--space-32" | "--size-32" | "--space-xxl" | "--size-xxl" | "--radius-xxl" => "32px",
        "--space-40" | "--guildbar-avatar-size" => "40px",
        "--space-48" | "--size-48" => "48px",
        "--space-64" | "--size-64" => "64px",
        "--custom-guild-list-width" => "72px",
        "--space-80" | "--size-80" => "80px",
        "--space-96" | "--size-96" => "96px",
        "--space-128" | "--size-128" => "128px",
        "--space-160" | "--size-160" => "160px",
        "--space-192" | "--size-192" => "192px",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(entries: &[(Panel, &str, &str)]) -> HashMap<(Panel, String), String> {
        entries
            .iter()
            .map(|(p, k, v)| ((*p, (*k).to_owned()), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn box_shorthand_expands_like_css() {
        let sides = |name: &str, value: &str| -> Vec<String> {
            expand_box_shorthand(name, value)
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect()
        };
        assert_eq!(
            sides("margin", "4px"),
            [
                "margin-top=4px",
                "margin-right=4px",
                "margin-bottom=4px",
                "margin-left=4px"
            ]
        );
        assert_eq!(
            sides("padding", "1px 2px"),
            [
                "padding-top=1px",
                "padding-right=2px",
                "padding-bottom=1px",
                "padding-left=2px"
            ]
        );
        assert_eq!(
            sides("margin", "1px 2px 3px"),
            [
                "margin-top=1px",
                "margin-right=2px",
                "margin-bottom=3px",
                "margin-left=2px"
            ]
        );
        assert_eq!(
            sides("margin", "0 calc(8px + 4px) 3px 4px"),
            [
                "margin-top=0",
                "margin-right=calc(8px + 4px)",
                "margin-bottom=3px",
                "margin-left=4px"
            ]
        );
        assert_eq!(sides("margin-inline-start", "8px"), ["margin-left=8px"]);
        assert_eq!(sides("margin-inline-end", "8px"), ["margin-right=8px"]);
        assert_eq!(sides("border-radius", "10px"), ["border-radius=10px"]);
        assert!(sides("margin", "  ").is_empty());
    }

    #[test]
    fn lengths_reject_percentages() {
        assert_eq!(eval_length("12px"), Some(12.));
        assert_eq!(eval_length("0"), Some(0.));
        assert_eq!(eval_length("calc(4px + 8px)"), Some(12.));
        assert_eq!(eval_length("50%"), None);
        assert_eq!(eval_length("calc(50% - 4px)"), None);
        assert_eq!(eval_length(""), None);
        assert_eq!(eval_length("auto"), None);
    }

    #[test]
    fn border_none_means_no_border() {
        assert_eq!(parse_border_shorthand("none"), (Some(0.), None));
        assert_eq!(parse_border_shorthand("1px hidden #fff"), (Some(0.), None));
        assert_eq!(
            parse_border_shorthand("2px solid #ff0000"),
            (Some(2.), Some(0xff0000ff))
        );
        assert_eq!(
            parse_border_shorthand("#00ff00 solid 1px"),
            (Some(1.), Some(0x00ff00ff))
        );
    }

    #[test]
    fn no_gap_means_no_layout() {
        assert_eq!(derive_layout(&HashMap::new(), ThemeShell::default()), None);
        assert_eq!(
            derive_layout(
                &props(&[
                    (Panel::Guilds, "margin-right", "0"),
                    (Panel::ChatContent, "border-radius", "8px"),
                ]),
                ThemeShell::default()
            ),
            None
        );
        assert_eq!(
            derive_layout(
                &props(&[(Panel::Guilds, "margin-right", "10%")]),
                ThemeShell::default()
            ),
            None
        );
    }

    #[test]
    fn floating_panels_are_read_from_panel_rules() {
        let layout = derive_layout(
            &props(&[
                (Panel::Guilds, "margin-right", "8px"),
                (Panel::Guilds, "margin-bottom", "0"),
                (Panel::ChatContent, "border-radius", "10px 10px 0 0"),
                (Panel::SidebarList, "border", "1px solid #ffffff"),
                (Panel::Members, "background-color", "#000000"),
            ]),
            ThemeShell::default(),
        )
        .expect("a gap makes a layout");
        assert_eq!(
            layout,
            ThemeLayout {
                gap: 8.,
                radius: 10.,
                border_width: 1.,
                border_color: Some(0xffffffff),
                background: Some(0x000000ff),
                rail_full_height: true,
                shell: ThemeShell::default(),
            }
        );

        let none = derive_layout(
            &props(&[
                (Panel::Page, "padding-right", "6px"),
                (Panel::ChatContent, "border", "none"),
            ]),
            ThemeShell::default(),
        )
        .expect("a gap makes a layout");
        assert_eq!(none.gap, 6.);
        assert_eq!(none.border_width, 0.);
        assert_eq!(none.border_color, None);
        assert!(!none.rail_full_height);
    }
}
