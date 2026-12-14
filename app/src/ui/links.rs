//! Following a link, ported from `Y` in module 889558: a link whose text is its own address opens at once (unless it
//! sits in a DM with someone who is not a friend), as does any link to a trusted domain; anything else asks first with
//! the "Leaving Discord" modal (module 885293, measured in `design/dom/modals/leaving-discord-darker-cozy.json`), which
//! can trust the domain (or the protocol) from then on (`MASKED_LINK_ADD_TRUSTED_DOMAIN`, kept by `MaskedLinkStore`).

use super::{Root, color, icon};
use crate::parity::Parity;
use crate::ui::motion::Posed as _;
use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, IntoElement, MouseButton, StyledText,
    deferred, div, prelude::*, px, rgba,
};
use serde_json::{Value, json};

/// Renders `dc_intl::format_runs` segments into a single wrapping [`StyledText`], bolding `$b` runs.
fn styled_intl_runs(runs: Vec<(String, Option<Box<str>>)>) -> StyledText {
    let mut full = String::new();
    let mut highlights = Vec::new();
    for (text, tag) in runs {
        let start = full.len();
        full.push_str(&text);
        if tag.as_deref() == Some("$b") && start < full.len() {
            highlights.push((
                start..full.len(),
                HighlightStyle {
                    font_weight: Some(FontWeight(600.)),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(full).with_highlights(highlights)
}

/// `MaskedLinkStore`'s storage key.
const STORE_KEY: &str = "MaskedLinkStore";

/// The open "Leaving Discord" modal.
pub(crate) struct Leaving {
    pub url: String,
    /// Not http(s): the modal trusts the protocol instead of the domain.
    pub protocol: bool,
    /// The "Trust … from now on" checkbox.
    pub trust: bool,
    /// A known abusive domain: "Dangerous Website Ahead" (module 443198) in place of the modal.
    pub dangerous: bool,
}

/// The parts the modal draws: `protocol` + `//`, the host in semibold, the rest muted (`m.u` in module 60888).
pub(crate) struct Parts {
    pub protocol: String,
    pub authority: String,
    pub host: String,
    pub rest: String,
}

pub(crate) fn split(url: &str) -> Parts {
    let (protocol, after) = match url.find(':') {
        Some(index) => (url[..=index].to_owned(), &url[index + 1..]),
        None => (String::new(), url),
    };
    let (authority, after) = match after.strip_prefix("//") {
        Some(rest) => ("//".to_owned(), rest),
        None => (String::new(), after),
    };
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    Parts {
        protocol,
        authority,
        host: after[..end].to_owned(),
        rest: after[end..].to_owned(),
    }
}

/// `(guild, channel, message)` of a link to a message: `https://discord.com/channels/<guild or @me>/<channel>/<message>`
/// on discord.com, ptb.discord.com or canary.discord.com.
pub(crate) fn message_link(url: &str) -> Option<(Option<u64>, u64, u64)> {
    let parts = split(url);
    if !matches!(protocol_of(url).as_str(), "http:" | "https:")
        || !matches!(
            hostname(url).as_str(),
            "discord.com" | "ptb.discord.com" | "canary.discord.com" | "discordapp.com"
        )
    {
        return None;
    }
    let path = parts.rest.split(['?', '#']).next().unwrap_or_default();
    let mut segments = path.trim_matches('/').split('/');
    if segments.next()? != "channels" {
        return None;
    }
    let guild = segments.next()?;
    let channel = segments.next()?.parse().ok()?;
    let message = segments.next()?.parse().ok()?;
    if segments.next().is_some() {
        return None;
    }
    let guild = if guild == "@me" {
        None
    } else {
        Some(guild.parse().ok()?)
    };
    Some((guild, channel, message))
}

/// `b.E`: the hostname, lowercased, without credentials or port.
pub(crate) fn hostname(url: &str) -> String {
    let host = split(url).host;
    let host = host.rsplit('@').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    host.to_ascii_lowercase()
}

/// `b.J`: the protocol with its colon, lowercased.
fn protocol_of(url: &str) -> String {
    split(url).protocol.to_ascii_lowercase()
}

fn stored(field: &str) -> Vec<String> {
    let Some(value) = crate::storage::get(STORE_KEY) else {
        return Vec::new();
    };
    // Older clients stored a bare array of trusted domains.
    let list = if field == "trustedDomains" && value.is_array() {
        &value
    } else {
        &value[field]
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn remember(field: &str, entry: String) {
    let mut domains = stored("trustedDomains");
    let mut protocols = stored("trustedProtocols");
    let list = if field == "trustedDomains" {
        &mut domains
    } else {
        &mut protocols
    };
    if !list.contains(&entry) {
        list.push(entry);
    }
    crate::storage::set(
        STORE_KEY,
        json!({ "trustedDomains": domains, "trustedProtocols": protocols }),
    );
}

/// `G` in module 889558: Discord's own hosts and those the user trusted.
pub(crate) fn is_trusted_domain(url: &str) -> bool {
    let host = hostname(url);
    // GLOBAL_ENV hosts from the pinned index.html, the Spotify hosts (`v.UN`), and `isDiscordHostname`.
    const HOSTS: [&str; 7] = [
        "discord.gg",
        "discord.gift",
        "discord.new",
        "media.discordapp.net",
        "discord.com",
        "open.spotify.com",
        "www.spotify.com",
    ];
    let discord = ["discordapp.com", "discord.com", "discordmerch.com"]
        .iter()
        .any(|root| host == *root || host.ends_with(&format!(".{root}")));
    HOSTS.contains(&host.as_str()) || discord || stored("trustedDomains").contains(&host)
}

fn is_trusted_protocol(url: &str) -> bool {
    stored("trustedProtocols").contains(&protocol_of(url))
}

impl Root {
    /// Whether `url` with visible `label` opens without a confirmation modal (`W` and `G`/`x` in module 889558).
    /// When `allow_bare_trust` is `false` (profile bios, connections, activity cards, game profiles), a bare URL
    /// whose visible text equals the address still opens the "Leaving Discord" prompt unless its host is already
    /// trusted, matching official Discord.
    /// Returns `(open_without_modal, is_non_http_protocol)`.
    fn link_is_trusted(&self, url: &str, label: &str, allow_bare_trust: bool) -> (bool, bool) {
        // `W`: in chat, the text being the address trusts it except in a DM with someone who is not a friend.
        let friendly = allow_bare_trust
            && self
                .current_dm()
                .and_then(|channel| self.stores.dm_recipient(channel))
                .is_none_or(|user| self.stores.relationships.get(&user.id) == Some(&1));
        let trusted = friendly && label == url;
        let protocol = !matches!(protocol_of(url).as_str(), "http:" | "https:");
        let open = if protocol {
            is_trusted_protocol(url)
        } else {
            trusted || is_trusted_domain(url) || super::plugin_hooks::trust_every_link()
        };
        (open, protocol)
    }

    /// Left-click on a link rendered inside MessagePeek's DM preview (which sits inside the DM row's React Router
    /// `<Link>`, module 561028, at module 181254 `eY`). Returns `true` when Discord's link handler (modules 889558
    /// and 697794) calls `event.preventDefault()` — in-app routes, blocked domains, dangerous extensions, and
    /// untrusted links that open the "Leaving Discord" modal — so the caller stops propagation and the DM row does not
    /// navigate. For a trusted bare `http(s)` link, module 889558 leaves `defaultPrevented` false so the outer `<Link>`
    /// prevents default and opens the DM without launching the browser; this returns `false` to let the row click run.
    pub(super) fn follow_link_from_dm_preview(
        &mut self,
        url: &str,
        label: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.open_coded_link_click(url, cx)
            || self.open_oauth_link(url, cx)
            || self.open_deep_link(url, cx)
        {
            return true;
        }
        if let Some((guild, channel, message)) = message_link(url) {
            let known = self.stores.guilds.iter().any(|guild| {
                guild.channels.iter().any(|known| known.id == channel)
                    || guild.threads.iter().any(|known| known.id == channel)
            }) || (guild.is_none()
                && self
                    .stores
                    .private_channels
                    .iter()
                    .any(|dm| dm.id == channel));
            if known {
                self.jump_to_message_id(channel, message, true, None);
                cx.notify();
                return true;
            }
        }
        if super::dangerous_link::blocked_domain(url).is_some() {
            self.leaving = Some(Leaving {
                url: url.to_owned(),
                protocol: false,
                trust: false,
                dangerous: true,
            });
            cx.notify();
            return true;
        }
        if super::graphic_dialogs::dangerous_extension(url).is_some() {
            self.chat_extra.graphic =
                Some(super::graphic_dialogs::GraphicDialog::DangerousDownload {
                    url: url.to_owned(),
                });
            cx.notify();
            return true;
        }
        let (open, protocol) = self.link_is_trusted(url, label, true);
        if open {
            return false;
        }
        self.leaving = Some(Leaving {
            url: url.to_owned(),
            protocol,
            trust: false,
            dangerous: false,
        });
        cx.notify();
        true
    }

    /// A click on a link in rendered chat markdown. `label` is the link's visible text.
    pub(super) fn follow_link(&mut self, url: &str, label: &str, cx: &mut Context<Self>) {
        self.follow_link_inner(url, label, true, cx);
    }

    /// A click on an external link outside chat (profile bios, connections, activity cards, game profiles):
    /// always shows the "Leaving Discord" prompt unless the host/protocol is already trusted (`trusted: false`).
    pub(super) fn follow_untrusted_link(&mut self, url: &str, cx: &mut Context<Self>) {
        self.follow_link_inner(url, "", false, cx);
    }

    fn follow_link_inner(
        &mut self,
        url: &str,
        label: &str,
        allow_bare_trust: bool,
        cx: &mut Context<Self>,
    ) {
        // Not in the pinned client: OpenInApp takes a link of an app first (`plugin_hooks/open_in_app.rs`).
        if self.open_in_app(url, cx) {
            return;
        }
        // A game or App Directory link opens its modal or page (module 697794, `coded_link_cards.rs`).
        if self.open_coded_link_click(url, cx) {
            return;
        }
        // An app or bot install link (`oauth2/authorize`) opens the consent modal in the app.
        if self.open_oauth_link(url, cx) {
            return;
        }
        // A `discord://` link, or a discord.com link to a place of the app, opens there and never in a browser.
        if self.open_deep_link(url, cx) {
            return;
        }
        // A link to a message of Discord (`/channels/<guild>/<channel>/<message>`) is a route of this client: it
        // opens the channel and jumps to the message.
        if let Some((guild, channel, message)) = message_link(url) {
            let known = self.stores.guilds.iter().any(|guild| {
                guild.channels.iter().any(|known| known.id == channel)
                    || guild.threads.iter().any(|known| known.id == channel)
            }) || (guild.is_none()
                && self
                    .stores
                    .private_channels
                    .iter()
                    .any(|dm| dm.id == channel));
            if known {
                self.jump_to_message_id(channel, message, true, None);
                cx.notify();
                return;
            }
        }
        // `isBlockedDomain`: a known abusive domain never opens, whatever is trusted (module 443198).
        if super::dangerous_link::blocked_domain(url).is_some() {
            self.leaving = Some(Leaving {
                url: url.to_owned(),
                protocol: false,
                trust: false,
                dangerous: true,
            });
            cx.notify();
            return;
        }
        // A file kind that can harm the device asks first (module 432518, "Potential Dangerous Download" of 574563).
        if super::graphic_dialogs::dangerous_extension(url).is_some() {
            self.chat_extra.graphic =
                Some(super::graphic_dialogs::GraphicDialog::DangerousDownload {
                    url: url.to_owned(),
                });
            cx.notify();
            return;
        }
        let (open, protocol) = self.link_is_trusted(url, label, allow_bare_trust);
        if open {
            cx.open_url(url);
        } else {
            self.leaving = Some(Leaving {
                url: url.to_owned(),
                protocol,
                trust: false,
                dangerous: false,
            });
        }
        cx.notify();
    }

    fn confirm_leaving(&mut self, cx: &mut Context<Self>) {
        let Some(leaving) = self.leaving.take() else {
            return;
        };
        if leaving.dangerous {
            cx.notify();
            return;
        }
        if leaving.trust {
            if leaving.protocol {
                remember("trustedProtocols", protocol_of(&leaving.url));
            } else {
                remember("trustedDomains", hostname(&leaving.url));
            }
        }
        cx.open_url(&leaving.url);
        cx.notify();
    }

    pub(super) fn leaving_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let leaving = self.leaving.as_ref()?;
        if leaving.dangerous {
            return Some(self.dangerous_link_modal(&leaving.url, cx));
        }
        let parts = split(&leaving.url);
        let (lead, lead_weight, host_color, host_weight) = if leaving.protocol {
            ("--text-default", 600., "--text-muted", 400.)
        } else {
            ("--text-muted", 400., "--text-default", 600.)
        };
        let checked = leaving.trust;
        let trust_target = if leaving.protocol {
            parts.protocol.trim_end_matches(':').to_owned()
        } else {
            parts.host.clone()
        };
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(40.))
                .rounded(px(8.))
                .border_1()
                .border_color(if primary {
                    color("--control-primary-border-default")
                } else {
                    color("--border-muted")
                })
                .bg(if primary {
                    color("--control-primary-background-default")
                } else {
                    color("--control-secondary-background-default")
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(if primary {
                    color("--white")
                } else {
                    color("--control-secondary-text-default")
                })
                .child(label)
        };
        let modal = div()
            .parity_with_border("leaving-modal", 1.)
            .id("leaving-modal")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(480.))
            .pt(px(8.))
            .pb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .child(
                div()
                    .pt(px(16.))
                    .px(px(24.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .h(px(24.))
                            .flex()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(dc_intl::t("3w1QGl")),
                            )
                            .child(
                                div()
                                    .id("leaving-close")
                                    .mt(px(-16.))
                                    .mr(px(-16.))
                                    .size(px(40.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(
                                        "modal_close",
                                        20.,
                                        "--control-icon-only-icon-default",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.leaving = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-muted"))
                            .when(leaving.protocol, |this| {
                                this.child(styled_intl_runs(dc_intl::format_runs("aCYv1z", &[])))
                            })
                            .when(!leaving.protocol, |this| this.child(dc_intl::t("soRxRe"))),
                    ),
            )
            .child(
                div()
                    .pt(px(16.))
                    .pl(px(24.))
                    .pr(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .p(px(16.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .flex_wrap()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .child(
                                div()
                                    .font_weight(FontWeight(lead_weight))
                                    .text_color(color(lead))
                                    .child(format!("{}{}", parts.protocol, parts.authority)),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight(host_weight))
                                    .text_color(color(host_color))
                                    .child(parts.host.clone()),
                            )
                            .child(div().text_color(color("--text-muted")).child(parts.rest)),
                    )
                    .child(
                        div()
                            .id("leaving-trust")
                            .min_h(px(20.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(leaving) = this.leaving.as_mut() {
                                    leaving.trust = !leaving.trust;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(if checked {
                                        color("--control-primary-background-default")
                                    } else {
                                        color("--checkbox-border-default")
                                    })
                                    .bg(if checked {
                                        color("--control-primary-background-default")
                                    } else {
                                        color("--checkbox-background-default")
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(checked, |this| {
                                        this.child(icon("theme_check", 18., "--white"))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-muted"))
                                    .child(styled_intl_runs(if leaving.protocol {
                                        dc_intl::format_runs(
                                            "haA+Xw",
                                            &[("protocol", trust_target.as_str().into())],
                                        )
                                    } else {
                                        dc_intl::format_runs(
                                            "ZgXDsI",
                                            &[("domain", trust_target.as_str().into())],
                                        )
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .pt(px(16.))
                    .px(px(24.))
                    .pb(px(8.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("leaving-back", dc_intl::t("/g10LC"), false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.leaving = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button(
                            "leaving-visit",
                            if leaving.protocol {
                                dc_intl::t("COq6kk")
                            } else {
                                dc_intl::t("NcJfJG")
                            },
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_leaving(cx))),
                    ),
            );
        let pose = crate::ui::motion::modal_pose("leaving");
        Some(
            deferred(
                div()
                    .id("leaving-layer")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(pose.dim(rgba(0x000000b8)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leaving = None;
                        cx.notify();
                    }))
                    .child(modal.posed(pose)),
            )
            // Above every profile, popout, settings, shop, and context-menu layer (1..=110),
            // under the system titlebar (125) and tooltips (200+).
            .with_priority(120)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::message_link;

    #[test]
    fn a_message_link_names_the_guild_channel_and_message() {
        assert_eq!(
            message_link("https://discord.com/channels/1/2/3"),
            Some((Some(1), 2, 3))
        );
        assert_eq!(
            message_link("https://canary.discord.com/channels/@me/20/30?x=1"),
            Some((None, 20, 30))
        );
        // A channel link has no message; other hosts and paths are not routes of this client.
        assert_eq!(message_link("https://discord.com/channels/1/2"), None);
        assert_eq!(message_link("https://example.com/channels/1/2/3"), None);
        assert_eq!(message_link("https://discord.com/channels/1/2/3/4"), None);
        assert_eq!(message_link("https://discord.com/channels/x/2/3"), None);
    }

    use super::{hostname, is_trusted_domain, split};

    #[test]
    fn splits_like_the_modal() {
        let parts = split("https://example.com/cloudcord/test");
        assert_eq!(parts.protocol, "https:");
        assert_eq!(parts.authority, "//");
        assert_eq!(parts.host, "example.com");
        assert_eq!(parts.rest, "/cloudcord/test");
        assert_eq!(hostname("https://user@Example.COM:8080/x"), "example.com");
    }

    #[test]
    fn profile_and_untrusted_external_domains_are_not_pretrusted() {
        assert!(!is_trusted_domain("https://patreon.com/loreanxavier"));
        assert!(!is_trusted_domain("https://www.twitch.tv/mikkylautner"));
        assert!(!is_trusted_domain("https://kick.com/mikkylautner"));
        assert!(is_trusted_domain("https://discord.com/developers"));
        assert!(is_trusted_domain("https://open.spotify.com/track/123"));
    }

    #[test]
    fn leaving_discord_intl_keys_format_domain_and_protocol_prompts() {
        assert!(!dc_intl::t("3w1QGl").is_empty());
        assert!(!dc_intl::t("soRxRe").is_empty());
        assert!(!dc_intl::t("/g10LC").is_empty());
        assert!(!dc_intl::t("NcJfJG").is_empty());
        assert!(!dc_intl::t("COq6kk").is_empty());
        let domain_runs = dc_intl::format_runs("ZgXDsI", &[("domain", "patreon.com".into())]);
        assert!(
            domain_runs
                .iter()
                .any(|(text, tag)| text == "patreon.com" && tag.as_deref() == Some("$b"))
        );
        let proto_runs = dc_intl::format_runs("haA+Xw", &[("protocol", "steam".into())]);
        assert!(
            proto_runs
                .iter()
                .any(|(text, tag)| text == "steam" && tag.as_deref() == Some("$b"))
        );
    }

    #[test]
    fn discord_hosts_are_trusted() {
        assert!(is_trusted_domain("https://discord.com/channels/@me"));
        assert!(is_trusted_domain("https://cdn.discordapp.com/a.png"));
        assert!(is_trusted_domain("https://discord.gg/abc"));
        assert!(!is_trusted_domain("https://discord.com.evil.example/"));
    }
}
