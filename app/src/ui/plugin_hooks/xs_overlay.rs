//! XSOverlay (`src/plugins/xsOverlay/{index.tsx,native.ts}`, GPL-3.0-or-later):
//! forwards message and call notifications to the local XSOverlay VR notification daemon over WebSocket or UDP.

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::xs_overlay::{
    DEFAULT_WS_PORT, Settings, build_notification_json, format_content,
};
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "XSOverlay";

fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let key = |k: &str| state.value(ID, k);
    let ws_port = (key("webSocketPort")
        .as_f64()
        .unwrap_or(f64::from(DEFAULT_WS_PORT))
        .clamp(1024.0, 65535.0)) as u16;
    let prefer_udp = flag("preferUDP");
    let bot_notifications = flag("botNotifications");
    let server_notifications = flag("serverNotifications");
    let dm_notifications = flag("dmNotifications");
    let group_dm_notifications = flag("groupDmNotifications");
    let call_notifications = flag("callNotifications");
    let ping_color = key("pingColor").as_str().unwrap_or("#7289da").to_owned();
    let channel_ping_color = key("channelPingColor")
        .as_str()
        .unwrap_or("#8a2be2")
        .to_owned();
    let sound_path = key("soundPath").as_str().unwrap_or("default").to_owned();
    let timeout_secs = key("timeout").as_f64().unwrap_or(3.0);
    let length_based_timeout = flag("lengthBasedTimeout");
    let opacity = key("opacity").as_f64().unwrap_or(1.0);
    let volume = key("volume").as_f64().unwrap_or(0.2);
    Some(Settings {
        ws_port,
        prefer_udp,
        bot_notifications,
        server_notifications,
        dm_notifications,
        group_dm_notifications,
        call_notifications,
        ping_color,
        channel_ping_color,
        sound_path,
        timeout_secs,
        length_based_timeout,
        opacity,
        volume,
    })
}

pub(in crate::ui) fn config() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

impl Root {
    pub(in crate::ui) fn xs_overlay_on_message(
        &self,
        message: &Value,
        channel_id: Id,
        author: &dc_state::User,
        title: &str,
        raw_content: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = config() else {
            return;
        };
        if self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|u| u.id == author.id)
        {
            return;
        }
        if author.bot && !cfg.bot_notifications {
            return;
        }
        let pm_kind = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.id == channel_id)
            .map(|dm| dm.kind);
        let allowed = match pm_kind {
            Some(3) => cfg.group_dm_notifications,
            Some(_) => cfg.dm_notifications,
            None => cfg.server_notifications,
        };
        if !allowed {
            return;
        }
        crate::plugins::note(ID);

        let guild_id = self.guild_of_channel(channel_id);
        let clean = format_content(
            raw_content,
            &cfg.ping_color,
            &cfg.channel_ping_color,
            &|uid| {
                self.stores
                    .users
                    .get(&uid)
                    .map(|u| u.display_name().to_owned())
                    .unwrap_or_else(|| "user".to_owned())
            },
            &|rid| {
                guild_id
                    .and_then(|gid| self.stores.guild(gid))
                    .and_then(|g| g.roles.get(&rid).cloned())
                    .unwrap_or_else(|| "role".to_owned())
            },
            &|cid| {
                self.stores
                    .guilds
                    .iter()
                    .find_map(|g| {
                        g.channels
                            .iter()
                            .find(|c| c.id == cid)
                            .map(|c| c.name.clone())
                    })
                    .unwrap_or_else(|| "channel".to_owned())
            },
        );
        let fallback_title = message["author"]["username"]
            .as_str()
            .filter(|_| title.trim().is_empty())
            .unwrap_or(title);
        let payload = build_notification_json(&cfg, fallback_title, &clean, None);
        let _ = self.requests.send(Request::PluginXSOverlay {
            prefer_udp: cfg.prefer_udp,
            ws_port: cfg.ws_port,
            payload,
        });
        let _ = cx;
    }

    pub(in crate::ui) fn xs_overlay_on_call(&self, caller_name: &str, subtitle: &str) {
        let Some(cfg) = config().filter(|c| c.call_notifications) else {
            return;
        };
        crate::plugins::note(ID);
        let payload = build_notification_json(&cfg, caller_name, subtitle, None);
        let _ = self.requests.send(Request::PluginXSOverlay {
            prefer_udp: cfg.prefer_udp,
            ws_port: cfg.ws_port,
            payload,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_defaults_match_upstream() {
        assert!(read_in(&State::default()).is_none());
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert_eq!(cfg.ws_port, 42070);
        assert!(!cfg.prefer_udp);
        assert!(!cfg.bot_notifications);
        assert!(cfg.server_notifications);
        assert!(cfg.dm_notifications);
        assert!(cfg.group_dm_notifications);
        assert!(cfg.call_notifications);
    }
}
