//! SplitLargeMessages (Equicord `src/equicordplugins/splitLargeMessages`, GPL-3.0-or-later):
//! splits oversized composer submissions into chunks respecting slowmode and Nitro limits.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::split_large_messages::{
    SplitMode, can_split_in_channel, remaining_unsent, send_delay_ms, split_message, utf16_len,
};
use dc_state::Id;
use gpui::{ClipboardItem, Context};
use serde_json::Value;

const ID: &str = "SplitLargeMessages";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Settings {
    pub send_delay: f64,
    pub split_mode: SplitMode,
    pub split_in_slowmode: bool,
    pub slowmode_max: u64,
}

pub(super) fn read(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let send_delay = state.value(ID, "sendDelay").as_f64().unwrap_or(1.0);
    let split_mode = state
        .value(ID, "splitMode")
        .as_str()
        .map(SplitMode::from_setting)
        .unwrap_or(SplitMode::Newlines);
    let split_in_slowmode = state.value(ID, "splitInSlowmode") == Value::Bool(true);
    let slowmode_max = state
        .value(ID, "slowmodeMax")
        .as_f64()
        .unwrap_or(5.0)
        .max(1.0)
        .round() as u64;
    Some(Settings {
        send_delay,
        split_mode,
        split_in_slowmode,
        slowmode_max,
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read)
}

impl Root {
    fn split_channel_rate_and_bypass(&self, channel: Id) -> (u64, bool) {
        let Some(me) = self.stores.me() else {
            return (0, false);
        };
        self.stores
            .guilds
            .iter()
            .find_map(|guild| {
                let target = guild.channels.iter().find(|known| known.id == channel)?;
                let bypass = dc_state::permissions::can_in_channel(
                    guild,
                    target,
                    me,
                    dc_state::permissions::MANAGE_MESSAGES
                        | dc_state::permissions::MANAGE_CHANNELS
                        | dc_state::permissions::BYPASS_SLOWMODE,
                );
                Some((target.rate_limit_per_user, bypass))
            })
            .unwrap_or((0, false))
    }

    /// Intercepts oversized composer submissions when `SplitLargeMessages` is enabled.
    /// Returns `true` if the submission was handled (either blocked by slowmode or queued as chunks).
    pub(in crate::ui) fn split_large_messages_submit(
        &mut self,
        content: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(settings) = current() else {
            return false;
        };
        let limit = self.max_message_length();
        if utf16_len(content) <= limit {
            return false;
        }
        let Some(channel_id) = self.channel else {
            return false;
        };
        crate::plugins::note(ID);

        let (rate_limit, can_bypass) = self.split_channel_rate_and_bypass(channel_id);
        if !can_split_in_channel(
            rate_limit,
            can_bypass,
            settings.split_in_slowmode,
            settings.slowmode_max,
        ) {
            self.composer
                .update(cx, |composer, _| composer.set_text(content));
            self.put_app_toast(
                "Cannot split this message because of the channel's slowmode.".to_owned(),
                true,
                cx,
            );
            cx.notify();
            return true;
        }

        let chunks = split_message(content, limit, settings.split_mode);
        if chunks.is_empty() {
            return false;
        }
        let delay_ms = send_delay_ms(settings.send_delay, rate_limit, can_bypass);
        let first = chunks[0].clone();
        self.send(first);
        if chunks.len() == 1 {
            return true;
        }

        cx.spawn(async move |this, cx| {
            let mut sent = 1usize;
            for chunk in chunks.iter().skip(1) {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay_ms))
                    .await;
                let outcome = this.update(cx, |root, _| {
                    let exists = root
                        .stores
                        .guilds
                        .iter()
                        .any(|g| g.channels.iter().any(|c| c.id == channel_id))
                        || root
                            .stores
                            .private_channels
                            .iter()
                            .any(|dm| dm.id == channel_id);
                    if !exists || !root.ready {
                        return false;
                    }
                    let rewritten = crate::plugins::outgoing_send(chunk, Some(channel_id));
                    if rewritten.is_empty() {
                        return true;
                    }
                    root.start_local_send(channel_id, rewritten, Vec::new(), None, Vec::new());
                    true
                });
                match outcome {
                    Ok(true) => sent += 1,
                    _ => break,
                }
            }
            if sent != chunks.len() {
                let unsent = remaining_unsent(&chunks, sent);
                let total = chunks.len();
                let _ = this.update(cx, |root, cx| {
                    if !unsent.is_empty() {
                        if root.channel == Some(channel_id) {
                            root.composer
                                .update(cx, |composer, _| composer.set_text(&unsent));
                        } else {
                            cx.write_to_clipboard(ClipboardItem::new_string(unsent));
                            root.put_app_toast(
                                "Unsent message parts copied to clipboard.".to_owned(),
                                false,
                                cx,
                            );
                        }
                    }
                    root.put_app_toast(
                        format!("Only {sent}/{total} message parts were sent."),
                        true,
                        cx,
                    );
                });
            }
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_leaves_submit_path_untouched_and_on_reads_settings() {
        assert!(read(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let parsed = read(&state).unwrap();
        assert_eq!(parsed.split_mode, SplitMode::Newlines);
        assert_eq!(parsed.send_delay, 1.0);
        assert!(!parsed.split_in_slowmode);
        assert_eq!(parsed.slowmode_max, 5);
    }
}
