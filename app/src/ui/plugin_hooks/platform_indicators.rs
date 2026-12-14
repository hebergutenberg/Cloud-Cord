//! PlatformIndicators (Equicord `src/plugins/platformIndicators`, GPL-3.0-or-later): an icon per client a person is
//! signed in on (desktop, mobile, web, console, VR), coloured by that client's status, by their name in the member
//! list, in message headers and in profiles; with `colorMobileIndicator`, the phone in place of the status dot for
//! anyone on mobile, whatever their status. Not part of the pinned client.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color};
use crate::plugins::State;
use dc_state::Id;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px, svg};
use serde_json::Value;

const ID: &str = "PlatformIndicators";

/// Where the icons go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Place {
    MemberList,
    Message(Id),
    Profile,
}

fn on_at(state: &State, place: Place) -> bool {
    let key = match place {
        Place::MemberList => "list",
        Place::Message(_) => "messages",
        Place::Profile => "profiles",
    };
    state.is_on(ID) && state.value(ID, key) == Value::Bool(true)
}

/// `platformMap`, else the name capitalised.
pub(super) fn tooltip(platform: &str) -> String {
    match platform {
        "embedded" => "Embedded (Console or Game)".to_owned(),
        "vr" => "VR".to_owned(),
        _ => {
            let mut chars = platform.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

/// The icon file and its base box (`width`, `height` before `small` shrinks by 3px).
fn icon_of(platform: &str, console: &str) -> (&'static str, f32, f32) {
    match platform {
        "mobile" => ("plugin_platform_mobile", 17., 17.),
        "web" => ("plugin_platform_web", 20., 20.),
        "vr" => ("plugin_platform_vr", 20., 20.),
        "embedded" => match console {
            "suncord" => ("plugin_platform_suncord", 24., 24.),
            "vencord" => ("plugin_platform_vencord", 20., 20.),
            _ => ("plugin_platform_embedded", 20., 20.),
        },
        _ => ("plugin_platform_desktop", 20., 20.),
    }
}

/// The icon file and rendered box in pixels, matching Equicord's `(size - (small ? 3 : 0))`.
pub(super) fn icon_spec(platform: &str, console: &str, small: bool) -> (&'static str, f32, f32) {
    let (file, width, height) = icon_of(platform, console);
    let shrink = if small { 3. } else { 0. };
    (file, width - shrink, height - shrink)
}

/// `useStatusFillColor`.
fn status_tint(status: &str) -> &'static str {
    match status {
        "idle" => "--icon-status-idle",
        "dnd" => "--icon-status-dnd",
        "online" => "--icon-status-online",
        _ => "--icon-status-offline",
    }
}

/// `isMobileOnline` with `colorMobileIndicator`: a mobile client at all, and no online desktop or VR one.
pub(super) fn mobile_any_in(clients: &dc_state::presence::Clients) -> bool {
    clients.has("mobile")
        && clients.get("desktop") != Some("online")
        && clients.get("vr") != Some("online")
}

/// Whether the avatar status shows the phone for this person: as the pinned client (mobile and online), or with
/// PlatformIndicators' `colorMobileIndicator` for any status.
pub(in crate::ui) fn mobile_status(stores: &dc_state::Stores, user: Id, official: bool) -> bool {
    if official || crate::plugins::bypassed() {
        return official;
    }
    crate::plugins::with(|state| {
        state.is_on(ID)
            && state.value(ID, "colorMobileIndicator") == Value::Bool(true)
            && stores
                .presence
                .get(user, None)
                .is_some_and(|presence| mobile_any_in(&presence.clients))
    })
}

impl Root {
    /// The clients of a person and their statuses (`PresenceStore.getClientStatus`); for yourself the presence the
    /// account set, as this desktop client when the server sent no list (`useEnsureOwnStatus` reads the sessions).
    fn client_statuses(&self, user: Id) -> Vec<(String, String)> {
        let presence = self.stores.presence.get(user, None);
        let mut out: Vec<(String, String)> = presence
            .map(|presence| {
                presence
                    .clients
                    .statuses()
                    .into_iter()
                    .map(|(platform, status)| (platform.to_owned(), status.to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        if out.is_empty() && me == Some(user) {
            let status = presence.map_or(self.stores.status.clone(), |presence| {
                presence.status.clone()
            });
            out.push(("desktop".to_owned(), status));
        }
        out
    }

    /// The icons of a person at `place`, or nothing (off there, a bot without `showBots`, no client known).
    pub(in crate::ui) fn platform_icons(
        &self,
        user: Id,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() {
            return None;
        }
        let (show_bots, console) = crate::plugins::with(|state| {
            on_at(state, place).then(|| {
                (
                    state.value(ID, "showBots") == Value::Bool(true),
                    state
                        .value(ID, "ConsoleIcon")
                        .as_str()
                        .unwrap_or("equicord")
                        .to_owned(),
                )
            })
        })?;
        let bot = self.stores.users.get(&user).is_some_and(|known| known.bot);
        if bot && !show_bots {
            return None;
        }
        let clients = self.client_statuses(user);
        if clients.is_empty() {
            return None;
        }
        let small = matches!(place, Place::MemberList | Place::Profile);
        let icons = clients.into_iter().map(|(platform, status)| {
            let (file, width, height) = icon_spec(&platform, &console, small);
            let picture = svg()
                .path(format!("icons/{file}.svg"))
                .w(px(width))
                .h(px(height))
                .flex_none()
                .text_color(color(status_tint(&status)));
            self.with_tip(
                format!("platform-{place:?}-{user}-{platform}"),
                Tip::body(Body::Text(tooltip(&platform).into()), Side::Top),
                div()
                    .w(px(width))
                    .h(px(height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .child(picture),
                cx,
            )
            .into_any_element()
        });
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(2.));
        let row = match place {
            Place::MemberList => row.ml(px(4.)),
            Place::Profile => row.mx(px(1.)).px(px(1.)),
            Place::Message(_) => row.ml(px(4.)).mt(px(-1.)),
        };
        Some(row.children(icons).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tooltips_and_icons_follow_the_original() {
        assert_eq!(tooltip("desktop"), "Desktop");
        assert_eq!(tooltip("mobile"), "Mobile");
        assert_eq!(tooltip("web"), "Web");
        assert_eq!(tooltip("embedded"), "Embedded (Console or Game)");
        assert_eq!(tooltip("vr"), "VR");
        assert_eq!(
            icon_spec("desktop", "equicord", false),
            ("plugin_platform_desktop", 20., 20.)
        );
        assert_eq!(
            icon_spec("desktop", "equicord", true),
            ("plugin_platform_desktop", 17., 17.)
        );
        assert_eq!(
            icon_spec("mobile", "equicord", false),
            ("plugin_platform_mobile", 17., 17.)
        );
        assert_eq!(
            icon_spec("mobile", "equicord", true),
            ("plugin_platform_mobile", 14., 14.)
        );
        assert_eq!(
            icon_spec("web", "equicord", false),
            ("plugin_platform_web", 20., 20.)
        );
        assert_eq!(
            icon_spec("web", "equicord", true),
            ("plugin_platform_web", 17., 17.)
        );
        assert_eq!(
            icon_spec("vr", "equicord", false),
            ("plugin_platform_vr", 20., 20.)
        );
        assert_eq!(
            icon_spec("vr", "equicord", true),
            ("plugin_platform_vr", 17., 17.)
        );
        assert_eq!(
            icon_spec("embedded", "equicord", false),
            ("plugin_platform_embedded", 20., 20.)
        );
        assert_eq!(
            icon_spec("embedded", "suncord", false),
            ("plugin_platform_suncord", 24., 24.)
        );
        assert_eq!(
            icon_spec("embedded", "suncord", true),
            ("plugin_platform_suncord", 21., 21.)
        );
        assert_eq!(
            icon_spec("embedded", "vencord", false),
            ("plugin_platform_vencord", 20., 20.)
        );
        assert_eq!(
            icon_spec("something", "equicord", false),
            ("plugin_platform_desktop", 20., 20.)
        );
        assert_eq!(status_tint("dnd"), "--icon-status-dnd");
    }

    #[test]
    fn platform_svg_viewboxes_do_not_overflow_height_under_gpui_width_scaling() {
        // GPUI's `rasterize_tree` scales SVGs solely by `bounds.width / svg_size.width`, so an SVG taller than it is
        // wide overflows its `h(px(...))` box vertically unless its viewBox is at least as wide as it is tall.
        let assets = [
            (
                "desktop",
                include_str!("../../../assets/icons/plugin_platform_desktop.svg"),
            ),
            (
                "mobile",
                include_str!("../../../assets/icons/plugin_platform_mobile.svg"),
            ),
            (
                "web",
                include_str!("../../../assets/icons/plugin_platform_web.svg"),
            ),
            (
                "vr",
                include_str!("../../../assets/icons/plugin_platform_vr.svg"),
            ),
            (
                "embedded",
                include_str!("../../../assets/icons/plugin_platform_embedded.svg"),
            ),
            (
                "suncord",
                include_str!("../../../assets/icons/plugin_platform_suncord.svg"),
            ),
            (
                "vencord",
                include_str!("../../../assets/icons/plugin_platform_vencord.svg"),
            ),
        ];
        for (name, svg) in assets {
            let start = svg.find("viewBox=\"").expect(name) + 9;
            let end = start + svg[start..].find('"').expect(name);
            let nums: Vec<f32> = svg[start..end]
                .split_whitespace()
                .map(|part| part.parse::<f32>().expect(name))
                .collect();
            assert_eq!(nums.len(), 4, "{name}");
            let (vb_w, vb_h) = (nums[2], nums[3]);
            assert!(
                vb_w >= vb_h,
                "{name}: viewBox {vb_w}x{vb_h} is taller than wide and would overflow bounds.height"
            );
        }
    }

    #[test]
    fn each_place_and_the_mobile_phone_have_their_setting() {
        let mut state = State::default();
        assert!(!on_at(&state, Place::Message(1)));
        state.set_enabled(ID, true);
        assert!(
            on_at(&state, Place::Message(1))
                && on_at(&state, Place::MemberList)
                && on_at(&state, Place::Profile)
        );
        state.set_value(ID, "messages", &json!(false));
        assert!(!on_at(&state, Place::Message(1)));
        let clients = |sent: Value| dc_state::presence::Clients::from_value(&sent);
        assert!(mobile_any_in(&clients(json!({"mobile": "idle"}))));
        assert!(!mobile_any_in(&clients(
            json!({"mobile": "idle", "desktop": "online"})
        )));
        assert!(!mobile_any_in(&clients(json!({"web": "online"}))));
    }
}
