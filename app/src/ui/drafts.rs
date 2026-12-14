//! The composer's per-channel draft (`DraftStore`, `dc_state::draft`). Module 699344's `handleTextareaChange`
//! dispatches `DRAFT_CHANGE` on every change of the open channel's text; module 84046 saves it with `DRAFT_SAVE`
//! through `throttle(saveCurrentText, 500)` while the text changes, and at once (cancelling the throttle) when the box
//! goes away or the window unloads. Opening a channel reads its draft back (`getDraft` in the form's initial state).
//! Sending clears the box, and the save of the empty text deletes the draft (`clearValue` of module 84046).

use super::Root;
use dc_state::Id;
use dc_state::draft::{DraftType, PERSIST_KEY};
use gpui::{Context, Task};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `throttle(this.saveCurrentText, 500)`.
pub(super) const SAVE_THROTTLE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct ComposerDraft {
    /// The channel and user the composer's text belongs to, once synced.
    synced: Option<(Option<Id>, Option<Id>)>,
    /// The text the store last heard of, so caret moves do not count as changes.
    last_text: String,
    /// When the throttled save last ran.
    last_save: Option<Instant>,
    /// The throttle's trailing call.
    pending: Option<Task<()>>,
    /// The channel and user the composer's staged files and sticker belong to, once synced.
    attachments_synced: Option<(Option<Id>, Option<Id>)>,
    /// Staged upload cards saved for channels that are not currently open.
    pending_files_by_channel: HashMap<Id, Vec<super::uploads::Pending>>,
    /// Staged stickers saved for channels that are not currently open.
    staged_stickers_by_channel: HashMap<Id, Id>,
}

impl ComposerDraft {
    /// Synchronizes active composer attachments and staged sticker when the open channel or account changes.
    /// Returns `true` when the active channel's attachment state was swapped or reset.
    pub(super) fn sync_attachments(
        &mut self,
        active_files: &mut Vec<super::uploads::Pending>,
        active_sticker: &mut Option<Id>,
        next_channel: Option<Id>,
        next_user: Option<Id>,
    ) -> bool {
        let key = (next_channel, next_user);
        let previous = self.attachments_synced;
        if previous == Some(key) {
            return false;
        }
        self.attachments_synced = Some(key);
        if previous.is_some_and(|(_, was_user)| was_user.is_some() && was_user != next_user) {
            active_files.clear();
            *active_sticker = None;
            self.pending_files_by_channel.clear();
            self.staged_stickers_by_channel.clear();
            return true;
        }
        let changed = if let Some((prev_channel, _)) = previous {
            if prev_channel == next_channel {
                // Account became known on READY after a cached start: keep the composer's staged items.
                return false;
            }
            let outgoing_files = std::mem::take(active_files);
            let outgoing_sticker = active_sticker.take();
            if let Some(prev) = prev_channel {
                if outgoing_files.is_empty() {
                    self.pending_files_by_channel.remove(&prev);
                } else {
                    self.pending_files_by_channel.insert(prev, outgoing_files);
                }
                if let Some(sticker) = outgoing_sticker {
                    self.staged_stickers_by_channel.insert(prev, sticker);
                } else {
                    self.staged_stickers_by_channel.remove(&prev);
                }
            }
            true
        } else {
            false
        };
        if let Some(ch) = next_channel {
            if active_files.is_empty()
                && let Some(saved) = self.pending_files_by_channel.remove(&ch)
            {
                *active_files = saved;
            }
            if active_sticker.is_none()
                && let Some(saved) = self.staged_stickers_by_channel.remove(&ch)
            {
                *active_sticker = Some(saved);
            }
        }
        changed
    }

    pub(super) fn pending_files_for(&self, channel: Id) -> &[super::uploads::Pending] {
        self.pending_files_by_channel
            .get(&channel)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(super) fn pending_files_for_mut(
        &mut self,
        channel: Id,
    ) -> Option<&mut Vec<super::uploads::Pending>> {
        self.pending_files_by_channel.get_mut(&channel)
    }

    pub(super) fn pending_files_entry(
        &mut self,
        channel: Id,
    ) -> &mut Vec<super::uploads::Pending> {
        self.pending_files_by_channel.entry(channel).or_default()
    }

    #[cfg(feature = "capture")]
    pub(super) fn clear_attachments(&mut self) {
        self.pending_files_by_channel.clear();
        self.staged_stickers_by_channel.clear();
        self.attachments_synced = None;
    }
}

/// lodash `throttle` with its default leading and trailing edges: `None` saves now, `Some(wait)` waits that long for
/// the trailing save.
pub(super) fn throttle_wait(last_save: Option<Instant>, now: Instant) -> Option<Duration> {
    let elapsed = now.duration_since(last_save?);
    (elapsed < SAVE_THROTTLE).then(|| SAVE_THROTTLE - elapsed)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Root {
    /// Writes the store when it emitted a change.
    pub(super) fn persist_drafts(&mut self) {
        if self.stores.drafts.take_dirty() {
            crate::storage::set(PERSIST_KEY, self.stores.drafts.persisted());
        }
    }

    fn draft_owner(&self) -> Option<Id> {
        match self.composer_draft.synced {
            Some((Some(channel), Some(_))) => Some(channel),
            _ => None,
        }
    }

    /// `saveCurrentText`: `DRAFT_SAVE` of the box's text for the channel it belongs to.
    fn save_current_draft(&mut self, cx: &gpui::App) {
        self.composer_draft.pending = None;
        self.composer_draft.last_save = Some(Instant::now());
        let Some(channel) = self.draft_owner() else {
            return;
        };
        let text = self.composer.read(cx).text().to_owned();
        self.stores
            .drafts
            .save(channel, &text, DraftType::ChannelMessage, None, now_ms());
        self.persist_drafts();
    }

    /// Synchronizes staged files and staged sticker with `self.channel` and the signed-in account.
    pub(super) fn sync_channel_attachments(&mut self) {
        let user = self.stores.current_user.as_ref().map(|user| user.id);
        let mut staged = self.sticker_ui.take_staged();
        let changed = self.composer_draft.sync_attachments(
            &mut self.pending_files,
            &mut staged,
            self.channel,
            user,
        );
        self.sticker_ui.set_staged(staged);
        if changed {
            self.modify_attachment = None;
            self.upload_scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
        }
    }

    /// Each frame: when the open channel (or the account) changed, the text so far is saved for the channel it was
    /// typed in, and the box shows the new channel's draft.
    pub(super) fn drafts_frame(&mut self, cx: &mut Context<Self>) {
        self.sync_channel_attachments();
        // The text area follows the open channel's permissions as channel, role and member updates change them.
        let disabled = self.composer_disabled();
        if self.composer.read(cx).is_disabled() != disabled {
            self.composer
                .update(cx, |composer, _| composer.set_disabled(disabled));
        }
        let user = self.stores.current_user.as_ref().map(|user| user.id);
        let key = (self.channel, user);
        let previous = self.composer_draft.synced;
        if previous == Some(key) {
            // A change the editor did not report: the send button submits without notifying the editor.
            self.draft_edited(cx);
            return;
        }
        if previous.is_some_and(|(_, was)| was == user) {
            // The box went away for this channel: save at once, cancelling the throttle.
            self.save_current_draft(cx);
        }
        self.composer_draft.synced = Some(key);
        let current = self.composer.read(cx).text().to_owned();
        let same_channel = previous.is_some_and(|(channel, _)| channel == self.channel);
        let text = if same_channel && !current.is_empty() {
            // Only the account became known (READY after a cached start): what was typed stays.
            current
        } else {
            match key {
                (Some(channel), Some(_)) => self
                    .stores
                    .drafts
                    .get_draft(channel, DraftType::ChannelMessage)
                    .to_owned(),
                _ => String::new(),
            }
        };
        self.composer_draft.last_text = text.clone();
        if self.composer.read(cx).text() != text {
            self.composer.update(cx, |editor, cx| {
                editor.set_text(&text);
                cx.notify();
            });
        }
    }

    /// The composer changed: `DRAFT_CHANGE`, then the throttled save.
    pub(super) fn draft_edited(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.draft_owner() else {
            return;
        };
        // Module 699344: a normal box only reports for the selected channel.
        if self.channel != Some(channel) {
            return;
        }
        let text = self.composer.read(cx).text();
        if text == self.composer_draft.last_text {
            return;
        }
        let text = text.to_owned();
        self.stores
            .drafts
            .change(channel, &text, DraftType::ChannelMessage, None, now_ms());
        self.composer_draft.last_text = text;
        match throttle_wait(self.composer_draft.last_save, Instant::now()) {
            None => self.save_current_draft(cx),
            Some(_) if self.composer_draft.pending.is_some() => {}
            Some(wait) => {
                self.composer_draft.pending = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| this.save_current_draft(cx));
                }));
            }
        }
    }

    /// `beforeunload` and unmount: the text is saved at once.
    pub(super) fn flush_draft(&mut self, cx: &gpui::App) {
        if self.draft_owner().is_some() {
            self.save_current_draft(cx);
        }
    }

    /// Channels with a draft, newest first (`getRecentlyEditedDrafts`).
    pub(super) fn draft_channels(&self) -> Vec<Id> {
        self.stores
            .drafts
            .get_recently_edited_drafts(DraftType::ChannelMessage)
            .into_iter()
            .filter(|draft| !draft.draft.trim().is_empty())
            .map(|draft| draft.channel)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_pending(name: &str) -> super::super::uploads::Pending {
        super::super::uploads::Pending::new(PathBuf::from(name)).expect("pending sample")
    }

    #[test]
    fn the_save_throttle_has_a_leading_and_a_trailing_edge() {
        let start = Instant::now();
        assert_eq!(throttle_wait(None, start), None);
        assert_eq!(
            throttle_wait(Some(start), start + Duration::from_millis(200)),
            Some(Duration::from_millis(300))
        );
        assert_eq!(
            throttle_wait(Some(start), start + Duration::from_millis(500)),
            None
        );
    }

    #[test]
    fn attachments_and_stickers_stay_isolated_per_channel() {
        let mut draft = ComposerDraft::default();
        let mut files = Vec::new();
        let mut sticker = None;
        let me = Some(1);
        let dm_a: Id = 10;
        let dm_b: Id = 20;

        assert!(!draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me));
        files.push(sample_pending("clip_a.mp4"));
        sticker = Some(101);

        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), me));
        assert!(files.is_empty());
        assert_eq!(sticker, None);
        assert_eq!(draft.pending_files_for(dm_a).len(), 1);
        assert_eq!(draft.pending_files_for(dm_a)[0].name, "clip_a.mp4");

        files.push(sample_pending("doc_b.pdf"));
        sticker = Some(202);

        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "clip_a.mp4");
        assert_eq!(sticker, Some(101));

        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), me));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "doc_b.pdf");
        assert_eq!(sticker, Some(202));
    }

    #[test]
    fn switching_to_home_hides_and_returning_restores_attachments() {
        let mut draft = ComposerDraft::default();
        let mut files = Vec::new();
        let mut sticker = None;
        let me = Some(1);
        let dm_a: Id = 10;

        draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me);
        files.push(sample_pending("clip_a.mp4"));
        sticker = Some(101);

        assert!(draft.sync_attachments(&mut files, &mut sticker, None, me));
        assert!(files.is_empty());
        assert_eq!(sticker, None);

        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "clip_a.mp4");
        assert_eq!(sticker, Some(101));
    }

    #[test]
    fn account_becoming_known_on_same_channel_keeps_attachments() {
        let mut draft = ComposerDraft::default();
        let mut files = vec![sample_pending("clip_a.mp4")];
        let mut sticker = Some(101);
        let dm_a: Id = 10;

        assert!(!draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), None));
        assert!(!draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), Some(1)));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "clip_a.mp4");
        assert_eq!(sticker, Some(101));
    }

    #[test]
    fn account_switch_and_logout_clear_active_and_stored_attachments() {
        let mut draft = ComposerDraft::default();
        let mut files = Vec::new();
        let mut sticker = None;
        let u1 = Some(1);
        let u2 = Some(2);
        let dm_a: Id = 10;
        let dm_b: Id = 20;

        draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), u1);
        files.push(sample_pending("clip_a.mp4"));
        sticker = Some(101);
        draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), u1);
        files.push(sample_pending("doc_b.pdf"));
        sticker = Some(202);

        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), u2));
        assert!(files.is_empty());
        assert_eq!(sticker, None);
        assert!(draft.pending_files_for(dm_a).is_empty());
        assert!(draft.pending_files_for(dm_b).is_empty());

        files.push(sample_pending("u2_file.mp4"));
        sticker = Some(303);
        assert!(draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), None));
        assert!(files.is_empty());
        assert_eq!(sticker, None);
    }

    #[test]
    fn emptying_channel_attachments_removes_stored_entry() {
        let mut draft = ComposerDraft::default();
        let mut files = Vec::new();
        let mut sticker = None;
        let me = Some(1);
        let dm_a: Id = 10;
        let dm_b: Id = 20;

        draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me);
        files.push(sample_pending("clip_a.mp4"));
        draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), me);
        assert!(draft.pending_files_for_mut(dm_a).is_some());

        draft.sync_attachments(&mut files, &mut sticker, Some(dm_a), me);
        files.clear();
        draft.sync_attachments(&mut files, &mut sticker, Some(dm_b), me);
        assert!(draft.pending_files_for(dm_a).is_empty());
        assert!(draft.pending_files_for_mut(dm_a).is_none());
    }
}
