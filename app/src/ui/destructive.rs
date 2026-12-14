//! A plain confirmation in front of a request, for the actions whose official confirmation is a modal of this shape
//! (a title, one sentence, Cancel and a confirm button): Delete Thread (module 307623 opens module 894533, "Delete
//! Thread" with `a6Gz9J`) and the inbox's Mark All as Read (module 713024 `tI`, `h4bVZ2` and `0MQ0Bf`). What it will
//! do is built when the dialog opens, from what was clicked, so a later navigation cannot change where it goes.

use super::Root;
use super::color;
use crate::net::Request;
use dc_state::Id;
use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};

/// What the confirm button does.
enum Then {
    /// One request.
    Send(Box<Request>),
    /// A bulk mark as read of `(channel, message)` pairs (`mark_read.rs`).
    MarkRead(Vec<(Id, Id)>),
    /// The channel's pin is taken off (`jA(guild, channel, false)` of module 816662): FAVORITED leaves its flags.
    Unpin { guild: Id, channel: Id },
    /// Not in the pinned client: FakeNitro's "Hold on!" answer, sending the text it held to the channel it was typed
    /// in (`plugin_hooks/fake_nitro.rs`).
    SendText { channel: Id, content: String },
    /// FakeNitro's "Hold on!" answer for a sticker click: the link goes to the channel and the reply the click held.
    SendFakeNitroLink {
        channel: Id,
        link: String,
        reply: Option<(Option<Id>, Id, bool)>,
    },
    /// FakeNitro's "Hold on!" answer for an edit: the same text, saved to the message.
    SendEdit {
        channel: Id,
        message: Id,
        content: String,
    },
}

/// The question that is open: nothing happens until its confirm button is pressed.
pub(super) struct Pending {
    id: &'static str,
    title: String,
    before: String,
    name: String,
    after: String,
    confirm: String,
    critical: bool,
    /// A box above the buttons that turns off FakeNitro's permission check (the original's `checkboxProps`).
    check: bool,
    then: Option<Then>,
}

/// `DELETE /channels/{thread}` (`deleteChannel`, module 435183) for a thread.
pub(super) fn delete_thread_request(thread: Id) -> Request {
    Request::Rest {
        key: None,
        method: reqwest::Method::DELETE,
        route: format!("/channels/{thread}"),
        body: None,
    }
}

/// The text of a message before and after its bold name (`**{name}**`), for a body drawn as before, name, after.
fn around(key: &str, name_value: &str, name: &str) -> (String, String) {
    let runs = dc_intl::format_runs(key, &[(name_value, name.into())]);
    let at = runs
        .iter()
        .position(|(_, tag)| tag.as_deref() == Some("$b"));
    let join = |runs: &[(String, Option<Box<str>>)]| -> String {
        runs.iter().map(|(text, _)| text.as_str()).collect()
    };
    match at {
        Some(at) => (join(&runs[..at]), join(&runs[at + 1..])),
        None => (join(&runs), String::new()),
    }
}

/// `FAVORITED` of a channel override's flags (module 355097 `vv`): the channel is pinned to the top.
const FAVORITED: u64 = 2048;

/// The subtitle of `CannotEmbedNoticeModal` of the original, word for word.
const FAKE_NITRO_EMBED_NOTICE: &str = "You are trying to send/edit a message that contains a FakeNitro emoji or sticker, however you do not have permissions to embed links in the current channel. Are you sure you want to send this message? Your FakeNitro items will appear as a link only.";

/// The notice of the original's animated sticker check, word for word.
const FAKE_NITRO_ATTACH_NOTICE: &str = "You cannot send this message because it contains an animated FakeNitro sticker, and you do not have permissions to attach files in the current channel. Please remove the sticker to proceed.";

impl Pending {
    /// Module 933752, opened when a pinned channel is dragged (`canDrag` of module 616740, reason `pinned-channel` of
    /// 79843): "Trying to reorder a pinned channel?", `K82phZ`, Cancel and "Unpin Channel" in the brand colour.
    pub(super) fn unpin_to_reorder(guild: Id, channel: Id) -> Self {
        Self {
            id: "pinned-reorder-modal",
            title: dc_intl::t("7r7op8").to_owned(),
            before: dc_intl::t("K82phZ").to_owned(),
            name: String::new(),
            after: String::new(),
            confirm: dc_intl::t("H8ZQbo").to_owned(),
            critical: false,
            check: false,
            then: Some(Then::Unpin { guild, channel }),
        }
    }

    /// Module 894533 for a thread: title and button `H7vTe2` "Delete Thread", body `a6Gz9J`.
    pub(super) fn delete_thread(thread: Id, name: &str) -> Self {
        Self {
            id: "delete-thread-modal",
            title: dc_intl::tr("Delete Thread").to_owned(),
            before: around("a6Gz9J", "channelName", name).0,
            name: name.to_owned(),
            after: around("a6Gz9J", "channelName", name).1,
            confirm: dc_intl::tr("Delete Thread").to_owned(),
            critical: true,
            check: false,
            then: Some(Then::Send(Box::new(delete_thread_request(thread)))),
        }
    }

    /// Module 713024 `tN`: "Mark all as read?" (`h4bVZ2`), `0MQ0Bf`, confirm `e6RscS` "Mark As Read" in the brand
    /// colour.
    pub(super) fn mark_all_read(reads: Vec<(Id, Id)>) -> Self {
        Self {
            id: "mark-all-read-modal",
            title: dc_intl::tr("Mark all as read?").to_owned(),
            before: dc_intl::tr("This will mark all your unmuted channels as read. Are you sure you want to continue?")
                .to_owned(),
            name: String::new(),
            after: String::new(),
            confirm: dc_intl::tr("Mark As Read").to_owned(),
            critical: false,
            check: false,
            then: Some(Then::MarkRead(reads)),
        }
    }

    /// `renderSuppressConfirmModal` of module 679636: "Are you sure?" (`VL1KOk`), `vXZ+Fo` and the shift hint
    /// `5j2by3`, confirm "Remove All Embeds" (`YEHppG`) in red (module 640238's default).
    pub(super) fn suppress_embeds(request: Request) -> Self {
        Self {
            id: "suppress-embeds-modal",
            title: dc_intl::tr("Are you sure?").to_owned(),
            before: format!(
                "{}
{}",
                dc_intl::tr("This will remove all embeds on this message for everyone."),
                dc_intl::tr("Hold shift when clearing embeds to skip this modal.")
            ),
            name: String::new(),
            after: String::new(),
            confirm: dc_intl::tr("Remove All Embeds").to_owned(),
            critical: true,
            check: false,
            then: Some(Then::Send(Box::new(request))),
        }
    }

    /// Not in the pinned client: FakeNitro's "Hold on!" for a send, with the original's subtitle and its box that
    /// turns the check off (`CannotEmbedNoticeModal`, `plugin_hooks/fake_nitro.rs`).
    pub(super) fn fake_nitro_embed(channel: Id, content: String) -> Self {
        Self {
            id: "fake-nitro-embed-modal",
            // Plugin text, not a Discord string: the test that every adopted literal is an en-US message skips it.
            title: "Hold on!".to_owned(),
            before: FAKE_NITRO_EMBED_NOTICE.to_owned(),
            name: String::new(),
            after: String::new(),
            confirm: "Send Anyway".to_owned(),
            critical: false,
            check: true,
            then: Some(Then::SendText { channel, content }),
        }
    }

    /// The same question for a sticker click: the link, and the reply the click held, go out together.
    pub(super) fn fake_nitro_sticker(
        channel: Id,
        link: String,
        reply: Option<(Option<Id>, Id, bool)>,
    ) -> Self {
        Self {
            then: Some(Then::SendFakeNitroLink {
                channel,
                link,
                reply,
            }),
            ..Self::fake_nitro_embed(channel, String::new())
        }
    }

    /// Not in the pinned client: FakeNitro's notice for an animated sticker in a channel without `ATTACH_FILES`. The
    /// original's `ConfirmModal` has only "OK", and the message is not sent.
    pub(super) fn fake_nitro_no_attach() -> Self {
        Self {
            id: "fake-nitro-attach-modal",
            // Plugin text, not a Discord string: the test that every adopted literal is an en-US message skips it.
            title: "Hold on!".to_owned(),
            before: FAKE_NITRO_ATTACH_NOTICE.to_owned(),
            name: String::new(),
            after: String::new(),
            confirm: dc_intl::tr("OK").to_owned(),
            critical: false,
            check: false,
            then: None,
        }
    }

    /// The same question for `preEdit`: nothing is saved until "Send Anyway".
    pub(super) fn fake_nitro_edit(channel: Id, message: Id, content: String) -> Self {
        Self {
            then: Some(Then::SendEdit {
                channel,
                message,
                content,
            }),
            ..Self::fake_nitro_embed(channel, String::new())
        }
    }

    #[cfg(test)]
    fn request(&self) -> Option<&Request> {
        match self.then.as_ref()? {
            Then::Send(request) => Some(request),
            Then::MarkRead(_)
            | Then::Unpin { .. }
            | Then::SendText { .. }
            | Then::SendFakeNitroLink { .. }
            | Then::SendEdit { .. } => None,
        }
    }
}

impl Root {
    /// Opens the question; what it will do waits in it.
    pub(super) fn ask_destructive(&mut self, pending: Pending, cx: &mut Context<Self>) {
        self.destructive = Some(pending);
        cx.notify();
    }

    /// Escape and Cancel: nothing happens.
    pub(super) fn close_destructive(&mut self) {
        self.destructive = None;
    }

    pub(super) fn destructive_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.destructive.as_ref()?;
        // The name in bold inside one sentence, as the official body (`$b` in `a6Gz9J`) draws it.
        let bold = pending.before.len()..pending.before.len() + pending.name.len();
        let subtitle = gpui::StyledText::new(format!(
            "{}{}{}",
            pending.before, pending.name, pending.after
        ))
        .with_highlights([(
            bold,
            gpui::HighlightStyle {
                font_weight: Some(FontWeight(600.)),
                ..Default::default()
            },
        )]);
        let tone = if pending.critical {
            super::modal::Tone::Critical
        } else {
            super::modal::Tone::Primary
        };
        // The original's `checkboxProps` takes no label, so the modal draws its own: "Don't show again" (`m3Vfcs`).
        let body = pending.check.then(|| {
            let off = super::plugin_hooks::fake_nitro::embed_check_off();
            div()
                .id("fake-nitro-embed-check")
                .flex()
                .items_start()
                .gap(px(12.))
                .cursor_pointer()
                .child(super::server_games::checkbox(off))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(dc_intl::t("m3Vfcs")),
                )
                .on_click(cx.listener(|_, _, _, cx| {
                    let off = super::plugin_hooks::fake_nitro::embed_check_off();
                    super::plugin_hooks::fake_nitro::set_embed_check_off(!off);
                    cx.notify();
                }))
                .into_any_element()
        });
        Some(super::modal::render_small_over_popouts(
            super::modal::Spec {
                id: pending.id,
                title: pending.title.clone().into(),
                subtitle: Some(subtitle.into_any_element()),
                body,
                buttons: vec![
                    super::modal::button(
                        "destructive-cancel",
                        dc_intl::tr("Cancel"),
                        super::modal::Tone::Secondary,
                        |this, _, _| this.close_destructive(),
                    ),
                    super::modal::button(
                        "destructive-confirm",
                        pending.confirm.clone(),
                        tone,
                        |this, window, cx| {
                            let Some(then) = this
                                .destructive
                                .take()
                                .and_then(|mut pending| pending.then.take())
                            else {
                                return;
                            };
                            match then {
                                Then::Send(request) => {
                                    let _ = this.requests.send(*request);
                                }
                                Then::MarkRead(reads) => this.mark_read_bulk(&reads, cx),
                                Then::SendText { channel, content } => {
                                    if this.channel == Some(channel) {
                                        // The held text leaves the box, as Content Warning's confirm does: the next
                                        // Enter must not send it a second time.
                                        this.composer.update(cx, |editor, _| editor.set_text(""));
                                        this.send(content);
                                    } else {
                                        // The question outlived the view: the text still goes where it was typed, and
                                        // the box that is open now holds another channel's draft, so it stays.
                                        let content = this.fake_nitro_outgoing(&content).0;
                                        this.start_local_send(
                                            channel,
                                            content,
                                            Vec::new(),
                                            None,
                                            Vec::new(),
                                        );
                                    }
                                }
                                Then::SendFakeNitroLink {
                                    channel,
                                    link,
                                    reply,
                                } => this.start_local_send(
                                    channel,
                                    link,
                                    Vec::new(),
                                    reply,
                                    Vec::new(),
                                ),
                                Then::SendEdit {
                                    channel,
                                    message,
                                    content,
                                } => {
                                    let _ = this.requests.send(Request::Edit {
                                        channel,
                                        message,
                                        content,
                                    });
                                    this.end_edit(window, cx);
                                }
                                Then::Unpin { guild, channel } => {
                                    let flags =
                                        this.stores.guild_settings.channel(guild, channel).flags;
                                    this.patch_channel_override(
                                        guild,
                                        channel,
                                        serde_json::json!({ "flags": flags & !FAVORITED }),
                                    );
                                }
                            }
                        },
                    ),
                ],
                close: Box::new(|this, _, _| this.close_destructive()),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_delete_waits_in_the_question_with_its_own_id() {
        let pending = Pending::delete_thread(77, "plans");
        assert_eq!(pending.title, "Delete Thread");
        assert_eq!(pending.confirm, "Delete Thread");
        let Some(Request::Rest { method, route, .. }) = pending.request() else {
            panic!("no request");
        };
        assert_eq!(*method, reqwest::Method::DELETE);
        assert_eq!(route, "/channels/77");
    }

    /// Module 933752: the question names the pinned channel's way out and sends nothing by itself.
    #[test]
    fn reordering_a_pinned_channel_asks_to_unpin_it() {
        let pending = Pending::unpin_to_reorder(1, 2);
        assert_eq!(pending.title, "Trying to reorder a pinned channel?");
        assert_eq!(pending.confirm, "Unpin Channel");
        assert!(!pending.critical);
        assert!(pending.request().is_none());
        assert!(matches!(
            pending.then,
            Some(Then::Unpin {
                guild: 1,
                channel: 2
            })
        ));
        assert_eq!(2048 & !FAVORITED, 0);
    }

    /// FakeNitro's question: the original's words, its box, and an edit that waits for the answer.
    #[test]
    fn fake_nitro_asks_before_it_sends_and_before_it_edits() {
        let send = Pending::fake_nitro_embed(5, "hello".to_owned());
        assert_eq!(send.title, "Hold on!");
        assert_eq!(send.confirm, "Send Anyway");
        assert_eq!(send.before, FAKE_NITRO_EMBED_NOTICE);
        assert!(send.check);
        assert!(matches!(
            send.then,
            Some(Then::SendText { channel: 5, ref content }) if content == "hello"
        ));
        // A sticker click keeps its channel and its reply until the answer.
        let sticker = Pending::fake_nitro_sticker(5, "link".to_owned(), Some((Some(1), 2, true)));
        assert_eq!(sticker.before, FAKE_NITRO_EMBED_NOTICE);
        assert!(matches!(
            sticker.then,
            Some(Then::SendFakeNitroLink {
                channel: 5,
                ref link,
                reply: Some((Some(1), 2, true)),
            }) if link == "link"
        ));
        let edit = Pending::fake_nitro_edit(1, 2, "hello".to_owned());
        assert_eq!(edit.before, FAKE_NITRO_EMBED_NOTICE);
        assert!(edit.check);
        assert!(matches!(
            edit.then,
            Some(Then::SendEdit {
                channel: 1,
                message: 2,
                content
            }) if content == "hello"
        ));
    }

    #[test]
    fn mark_all_read_sends_nothing_until_confirmed() {
        let pending = Pending::mark_all_read(vec![(1, 2)]);
        assert!(pending.request().is_none());
        assert!(!pending.critical);
        assert_eq!(pending.title, "Mark all as read?");
    }
}
