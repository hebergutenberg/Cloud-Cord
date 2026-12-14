//! A thread opened beside its channel (`SIDEBAR_VIEW_CHANNEL` with `sidebarType: VIEW_CHANNEL`, module 138298
//! `openThreadAsSidebar`): the channel keeps the chat column and the thread gets the side panel
//! (`chatLayerWrapper_FrbQJp` / `container_FrbQJp`, 480px at 1280x720 in `design/dom/channel/thread-view`).
//!
//! The panel is a [`SideView`], an independent view of a channel: it draws the thread's own message rows with the
//! chat's row renderer, and while a row is drawn the view's channel and rows stand in for the chat's
//! (`with_side_rows`), so the messages look and behave as they do in the chat. Its composer is its own field with its own reply and files; Enter sends to the thread. A reply or an edit
//! started on one of its messages goes to the thread (`Root::begin_reply`, `Root::begin_edit`, `menu_channel`).

use super::{ListAlignment, ListState, Root, Row, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use dc_state::Id;
use gpui::{AnyElement, Context, Entity, FontWeight, IntoElement, list, prelude::*, px};

/// The "Replying to {userHook}" line (`8E4GxS`) as the one run of text the official bar cuts at its end (`text_rE8-46`:
/// `white-space: nowrap; text-overflow: ellipsis`), and where its hook run (the name) sits in it, wherever the
/// language puts the name.
pub(super) fn reply_line(name: &str) -> (String, Vec<std::ops::Range<usize>>) {
    reply_line_from(dc_intl::format_runs("8E4GxS", &[("userHook", name.into())]))
}

fn reply_line_from(runs: Vec<(String, Option<Box<str>>)>) -> (String, Vec<std::ops::Range<usize>>) {
    let mut text = String::new();
    let mut hooks = Vec::new();
    for (run, tag) in runs {
        let start = text.len();
        text.push_str(&run);
        if tag.is_some() {
            hooks.push(start..text.len());
        }
    }
    (text, hooks)
}

/// The reply bar's label: one text element, so the ellipsis lands at the end of the whole line.
pub(super) fn reply_label(name: &str, name_color: Option<gpui::Hsla>) -> gpui::StyledText {
    let (text, hooks) = reply_line(name);
    gpui::StyledText::new(text).with_highlights(hooks.into_iter().map(|range| {
        (
            range,
            gpui::HighlightStyle {
                font_weight: Some(FontWeight(600.)),
                color: name_color,
                ..Default::default()
            },
        )
    }))
}

/// The panel's width at its default size (`design/dom/channel/thread-view`: 480 of the 905px page).
pub(super) const WIDTH: f32 = 480.;
/// The narrowest the resize handle takes the panel.
const MIN_WIDTH: f32 = 400.;
/// The chat column keeps at least this much before the panel floats over it instead (the same capture leaves 417).
const CHAT_MIN: f32 = 400.;
/// `--chat-resize-handle-width`: the gap between the chat column and the panel.
const HANDLE: f32 = 8.;

/// Which independent view of a channel a [`SideView`] is. Each kind has its own place on `Root` (`side_view`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SideKind {
    /// A thread opened beside its channel (`Root::thread_side`).
    Thread,
}

/// A part of a view that carries an element id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    ReplyPing,
    ReplyClose,
    FileRemove,
    Composer,
    Attach,
    Emoji,
}

impl SideKind {
    /// The element id of `part` in a view of this kind.
    fn id(self, part: Part) -> &'static str {
        match (self, part) {
            (Self::Thread, Part::ReplyPing) => "thread-side-reply-ping",
            (Self::Thread, Part::ReplyClose) => "thread-side-reply-close",
            (Self::Thread, Part::FileRemove) => "thread-side-file-remove",
            (Self::Thread, Part::Composer) => "thread-side-composer",
            (Self::Thread, Part::Attach) => "thread-side-attach",
            (Self::Thread, Part::Emoji) => "thread-side-emoji",
        }
    }
}

/// An independent view of a channel next to the chat: its own message rows and list, drawn with the chat's row
/// renderer (`with_side_rows`), and its own composer with its own reply and files. The thread side panel is one.
pub(super) struct SideView {
    pub(super) kind: SideKind,
    /// The channel the view shows and sends to.
    pub(super) channel: Id,
    pub(super) list: ListState,
    pub(super) rows: Vec<Row>,
    /// What the rows were last built from: the number of the channel's messages and the newest one's id.
    built_from: Option<(usize, Id)>,
    pub(super) composer: Entity<Editor>,
    pub(super) width: f32,
    /// A drag of the resize handle: where it started and the width then.
    pub(super) resizing: Option<(f32, f32)>,
    /// What the view's composer holds besides its text: the reply and the files.
    pub(super) draft: SideDraft,
}

impl SideView {
    fn new(kind: SideKind, channel: Id, composer: Entity<Editor>, width: f32) -> Self {
        Self {
            kind,
            channel,
            list: ListState::new(0, ListAlignment::Bottom, px(1000.)),
            rows: Vec::new(),
            built_from: None,
            composer,
            width,
            resizing: None,
            draft: SideDraft::default(),
        }
    }
}

/// A view composer's reply (`Replying to`), whether it mentions the author, and the files waiting to go.
pub(super) struct SideDraft {
    pub(super) replying: Option<dc_state::Message>,
    pub(super) reply_ping: bool,
    pub(super) pending_files: Vec<super::uploads::Pending>,
}

impl Default for SideDraft {
    fn default() -> Self {
        Self {
            replying: None,
            reply_ping: true,
            pending_files: Vec::new(),
        }
    }
}

impl SideDraft {
    /// Starts a reply to `message` in this view, pinging its author as a new reply does.
    pub(super) fn reply_to(&mut self, message: dc_state::Message) {
        self.replying = Some(message);
        self.reply_ping = true;
    }

    /// Takes what the composer's Submit sends with `content`: the files waiting and the reply (in `guild`), leaving
    /// the view clear for the next message. Nothing goes when there is neither text nor a file.
    pub(super) fn take_send(&mut self, content: &str, guild: Option<Id>) -> Option<SideSend> {
        if content.trim().is_empty() && self.pending_files.is_empty() {
            return None;
        }
        let files = self
            .pending_files
            .drain(..)
            .map(|pending| pending.upload())
            .collect();
        let ping = self.reply_ping;
        let reply = self
            .replying
            .take()
            .map(|message| (guild, message.id, ping));
        Some(SideSend { files, reply })
    }
}

/// What a view's composer sends: its files and the reply it was writing (`start_local_send`'s parts).
pub(super) struct SideSend {
    pub(super) files: Vec<crate::net::Upload>,
    pub(super) reply: Option<(Option<Id>, Id, bool)>,
}

/// Whether a panel `width` wide sits beside the chat (`false`) or floats over it (`floating_FrbQJp`) in a page
/// `page_width` wide.
pub(super) fn floating(page_width: f32, width: f32) -> bool {
    page_width - width - HANDLE < CHAT_MIN
}

/// The channel an action on `message` (an edit, a menu command) goes to: the channel of the first open view whose
/// messages (`views`: each view's channel and the ids it lists) hold it, else the open chat.
pub(super) fn action_channel<I: IntoIterator<Item = Id>>(
    chat: Option<Id>,
    views: impl IntoIterator<Item = (Id, I)>,
    message: Id,
) -> Option<Id> {
    views
        .into_iter()
        .find_map(|(channel, ids)| ids.into_iter().any(|id| id == message).then_some(channel))
        .or(chat)
}

/// The open view (`views`: each one's kind and channel) a reply to a message of `message_channel` is written in, if
/// any; otherwise the chat's composer takes it.
pub(super) fn reply_view(
    views: impl IntoIterator<Item = (SideKind, Id)>,
    message_channel: Id,
) -> Option<SideKind> {
    views
        .into_iter()
        .find_map(|(kind, channel)| (channel == message_channel).then_some(kind))
}

/// The width a drag of the resize handle gives: the handle sits at the panel's start, so moving left widens it; never
/// under 400 or past what leaves the chat its 400.
pub(super) fn dragged_width(start_width: f32, start_x: f32, x: f32, page_width: f32) -> f32 {
    let max = (page_width - HANDLE - CHAT_MIN).max(MIN_WIDTH);
    (start_width + (start_x - x)).clamp(MIN_WIDTH, max)
}

impl Root {
    /// The open view of `kind`, if any.
    pub(super) fn side_view(&self, kind: SideKind) -> Option<&SideView> {
        match kind {
            SideKind::Thread => self.thread_side.as_ref(),
        }
    }

    pub(super) fn side_view_mut(&mut self, kind: SideKind) -> Option<&mut SideView> {
        match kind {
            SideKind::Thread => self.thread_side.as_mut(),
        }
    }

    /// Every open view.
    pub(super) fn side_views(&self) -> impl Iterator<Item = &SideView> {
        self.thread_side.iter()
    }

    pub(super) fn side_views_mut(&mut self) -> impl Iterator<Item = &mut SideView> {
        self.thread_side.iter_mut()
    }

    /// A fresh view of `kind` on `channel`: its composer, with `placeholder`, sends what is written there to the
    /// channel with the view's own reply and files.
    fn new_side_view(
        &mut self,
        kind: SideKind,
        channel: Id,
        placeholder: String,
        width: f32,
        cx: &mut Context<Self>,
    ) -> SideView {
        let composer = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_spellcheck(true);
            editor.set_markdown_preview(true);
            editor.set_ellipsis_placeholder(true);
            editor.set_placeholder(placeholder);
            editor
        });
        cx.subscribe(&composer, move |this, composer, event, cx| {
            if let EditorEvent::Submit(content) = event {
                let content = crate::plugins::outgoing(content);
                let guild = this.guild;
                let Some(send) = this
                    .side_view_mut(kind)
                    .filter(|side| side.channel == channel)
                    .and_then(|side| side.draft.take_send(&content, guild))
                else {
                    return;
                };
                this.start_local_send(channel, content, send.files, send.reply, Vec::new());
                composer.update(cx, |editor, cx| {
                    editor.set_text("");
                    cx.notify();
                });
                cx.notify();
            }
        })
        .detach();
        if !self.stores.messages.contains_key(&channel) {
            let _ = self
                .requests
                .send(crate::net::Request::LoadMessages { channel });
        }
        SideView::new(kind, channel, composer, width)
    }

    /// Opens `thread` beside the channel in view (`openThreadAsSidebar`), loading its messages.
    pub(super) fn open_thread_side(&mut self, thread: Id, cx: &mut Context<Self>) {
        self.thread_browser = None;
        self.new_thread = None;
        let name = self
            .current_guild()
            .and_then(|guild| guild.threads.iter().find(|t| t.id == thread))
            .map(|t| t.name.clone())
            .unwrap_or_default();
        // `textAreaPlaceholder`: `Message "{name}"` for a thread (`RpfTts` of module 990474's placeholder).
        let placeholder = dc_intl::format(
            "4c+CAx",
            &[("channel", format!("\u{201c}{name}\u{201d}").into())],
        );
        let width = self.thread_side.as_ref().map_or(WIDTH, |side| side.width);
        let view = self.new_side_view(SideKind::Thread, thread, placeholder, width, cx);
        self.thread_side = Some(view);
        cx.notify();
    }

    /// The panel's width, or 0 without one.
    pub(super) fn thread_side_width(&self) -> f32 {
        self.thread_side.as_ref().map_or(0., |side| side.width)
    }

    /// The channel an edit or a menu command on `message` acts on (`action_channel`).
    pub(super) fn message_channel(&self, message: Id) -> Option<Id> {
        let views = self.side_views().map(|side| {
            let ids = self
                .stores
                .messages
                .get(&side.channel)
                .into_iter()
                .flatten()
                .map(|known| known.id);
            (side.channel, ids)
        });
        action_channel(self.channel, views, message)
    }

    /// A message of an open view, when `message` is one.
    pub(super) fn thread_message(&self, message: Id) -> Option<&dc_state::Message> {
        self.side_views().find_map(|side| {
            self.stores
                .messages
                .get(&side.channel)?
                .iter()
                .find(|known| known.id == message)
        })
    }

    /// A reply started on a message of an open view goes into that view's composer.
    pub(super) fn begin_thread_reply(
        &mut self,
        message: &dc_state::Message,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let views = self.side_views().map(|side| (side.kind, side.channel));
        let Some(kind) = reply_view(views, message.channel_id) else {
            return false;
        };
        let Some(side) = self.side_view_mut(kind) else {
            return false;
        };
        side.draft.reply_to(message.clone());
        let focus = gpui::Focusable::focus_handle(side.composer.read(cx), cx);
        window.focus(&focus, cx);
        cx.notify();
        true
    }

    /// Files picked from a view's attach button join that view's composer.
    fn pick_side_files(&mut self, kind: SideKind, cx: &mut Context<Self>) {
        let target = self.side_view(kind).map(|side| side.channel);
        let picked = super::native_dialog::open_paths(
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: None,
            },
            super::native_dialog::ALL_FILTERS,
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    if target.is_some() && this.side_view(kind).map(|side| side.channel) == target {
                        this.attach_side_files(kind, paths, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// `attach_files` with a view's files standing in for the chat composer's.
    pub(super) fn attach_side_files(
        &mut self,
        kind: SideKind,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.sync_channel_attachments();
        let Some(side) = self.side_view_mut(kind) else {
            return;
        };
        let mut files = std::mem::take(&mut side.draft.pending_files);
        std::mem::swap(&mut self.pending_files, &mut files);
        self.attach_files(paths, cx);
        std::mem::swap(&mut self.pending_files, &mut files);
        if let Some(side) = self.side_view_mut(kind) {
            side.draft.pending_files = files;
        }
    }

    pub(super) fn thread_side_resize_move(&mut self, x: f32, cx: &mut Context<Self>) {
        let page = self.viewport.0 - self.combined_sidebar_width();
        let Some(side) = self.thread_side.as_mut() else {
            return;
        };
        let Some((start_x, start_width)) = side.resizing else {
            return;
        };
        let next = dragged_width(start_width, start_x, x, page);
        if (next - side.width).abs() > 0.25 {
            side.width = next;
            cx.notify();
        }
    }

    pub(super) fn thread_side_resize_end(&mut self, cx: &mut Context<Self>) {
        if let Some(side) = self.thread_side.as_mut()
            && side.resizing.take().is_some()
        {
            cx.notify();
        }
    }

    pub(super) fn thread_side_resizing(&self) -> bool {
        self.thread_side
            .as_ref()
            .is_some_and(|side| side.resizing.is_some())
    }

    pub(super) fn close_thread_side(&mut self, cx: &mut Context<Self>) {
        self.thread_side = None;
        cx.notify();
    }

    pub(super) fn open_thread_full_view(&mut self, id: Id, cx: &mut Context<Self>) {
        let is_forum_post = self
            .guild_of_channel(id)
            .or(self.guild)
            .and_then(|g| self.stores.guild(g))
            .and_then(|guild| {
                let thread = guild.threads.iter().find(|t| t.id == id)?;
                guild.channels.iter().find(|c| c.id == thread.parent_id)
            })
            .is_some_and(dc_state::Channel::is_forum);
        if is_forum_post {
            self.open_forum_post_full_view(id, cx);
            return;
        }
        if let Some(guild) = self.guild_of_channel(id).or(self.guild) {
            self.select(guild, Some(id));
        }
        self.thread_side = None;
        cx.notify();
    }

    pub(super) fn open_thread_in_split_view(&mut self, id: Id, cx: &mut Context<Self>) {
        let found = self.guild_of_channel(id).or(self.guild).and_then(|g| {
            let guild = self.stores.guild(g)?;
            let thread = guild.threads.iter().find(|t| t.id == id)?;
            let is_forum = guild
                .channels
                .iter()
                .find(|c| c.id == thread.parent_id)
                .is_some_and(dc_state::Channel::is_forum);
            Some((g, thread.parent_id, is_forum))
        });
        let Some((guild, parent_id, is_forum)) = found else {
            return;
        };
        if is_forum {
            self.open_forum_post_split_view(id, cx);
            return;
        }
        if self.channel != Some(parent_id) {
            self.select(guild, Some(parent_id));
        }
        self.open_thread_side(id, cx);
    }

    /// Runs `f` with the view's channel and rows standing in for the chat's, and the message width of the view.
    fn with_side_rows<R>(&mut self, kind: SideKind, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let side = self.side_view_mut(kind)?;
        let channel = side.channel;
        let view_width = side.width;
        let mut rows = std::mem::take(&mut side.rows);
        std::mem::swap(&mut self.rows, &mut rows);
        let chat = self.channel.replace(channel);
        let width = self.content_width;
        self.content_width = view_width - 2. - 112.;
        let out = f(self);
        self.content_width = width;
        self.channel = chat;
        std::mem::swap(&mut self.rows, &mut rows);
        if let Some(side) = self.side_view_mut(kind) {
            side.rows = rows;
        }
        Some(out)
    }

    /// Rebuilds a view's rows when its channel's messages changed since they were last built.
    pub(super) fn refresh_side_view(&mut self, kind: SideKind) {
        let Some(side) = self.side_view(kind) else {
            return;
        };
        let channel = side.channel;
        let now = self
            .stores
            .messages
            .get(&channel)
            .map(|messages| (messages.len(), messages.last().map_or(0, |m| m.id)));
        if now.is_none() || side.built_from == now {
            return;
        }
        self.with_side_rows(kind, |this| this.rebuild_rows_only());
        if let Some(side) = self.side_view_mut(kind) {
            side.built_from = now;
            side.list.reset(side.rows.len());
        }
    }

    /// One of a view's rows, drawn by the chat's row renderer.
    fn side_view_row(
        &mut self,
        kind: SideKind,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.with_side_rows(kind, |this| this.row(index, cx))
            .unwrap_or_else(|| gpui::div().into_any_element())
    }

    /// A view's messages and its composer (with its reply bar and files), under whatever header its place gives it.
    fn side_view_body(
        &mut self,
        kind: SideKind,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        self.refresh_side_view(kind);
        let side = self.side_view(kind)?;
        let channel = side.channel;
        let replying = side.draft.replying.clone();
        let ping = side.draft.reply_ping;
        let files: Vec<(usize, String)> = side
            .draft
            .pending_files
            .iter()
            .enumerate()
            .map(|(index, pending)| (index, pending.name.clone()))
            .collect();
        let rows = list(
            side.list.clone(),
            cx.processor(move |this, index, _, cx| this.side_view_row(kind, index, cx)),
        )
        .size_full();
        let composer = side.composer.clone();
        // The reply bar over the text area, as the chat composer's (`8E4GxS` "Replying to {userHook}", 36px on
        // `--background-surface-higher`), and the files waiting to go.
        let own_id = self.stores.current_user.as_ref().map(|me| me.id);
        let reply_bar = replying.map(|message| {
            let own = own_id == Some(message.author.id);
            gpui::div()
                .h(px(36.))
                .rounded_t(px(8.))
                .bg(color("--background-surface-higher"))
                .flex()
                .items_center()
                .pl(px(16.))
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-default"))
                // `text_rE8-46` in the `1fr` column of `replyBar_rE8-46`: `overflow: hidden; text-overflow: ellipsis;
                // white-space: nowrap`: the whole line is one run of text, cut at its end before the mention toggle.
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(reply_label(message.author.display_name(), None)),
                )
                .children((!own).then(|| {
                    gpui::div()
                        .flex()
                        .items_center()
                        .child(
                            gpui::div()
                                .id(kind.id(Part::ReplyPing))
                                .px(px(12.))
                                .py(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(600.))
                                .text_color(color(if ping {
                                    "--text-link"
                                } else {
                                    "--text-muted"
                                }))
                                .child(
                                    gpui::div()
                                        .w(px(16.))
                                        .text_size(px(16.))
                                        .line_height(px(16.))
                                        .child("@"),
                                )
                                .child(if ping {
                                    dc_intl::t("p9jC2r")
                                } else {
                                    dc_intl::t("U7f3bK")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(side) = this.side_view_mut(kind) {
                                        side.draft.reply_ping = !side.draft.reply_ping;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            gpui::div()
                                .w(px(1.))
                                .h(px(20.))
                                .bg(color("--border-subtle")),
                        )
                }))
                .child(
                    gpui::div()
                        .id(kind.id(Part::ReplyClose))
                        .w(px(40.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(color("--interactive-text-default"))
                        .hover(|style| style.text_color(color("--interactive-text-hover")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(side) = this.side_view_mut(kind) {
                                side.draft.replying = None;
                            }
                            cx.notify();
                        }))
                        .child(
                            gpui::svg()
                                .path("icons/reply_close.svg")
                                .size(px(16.))
                                .flex_none(),
                        ),
                )
        });
        let tray = (!files.is_empty()).then(|| {
            gpui::div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .p(px(8.))
                .children(files.into_iter().map(|(index, name)| {
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .bg(color("--background-surface-higher"))
                        .text_size(px(14.))
                        .text_color(color("--text-default"))
                        .child(name)
                        .child(
                            gpui::div()
                                .id((kind.id(Part::FileRemove), index))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(side) = this.side_view_mut(kind)
                                        && index < side.draft.pending_files.len()
                                    {
                                        side.draft.pending_files.remove(index);
                                    }
                                    cx.notify();
                                }))
                                .child(icon("modal_close", 12., "--interactive-text-default")),
                        )
                }))
        });
        // `form_z_gUBg` of the panel: 8px in, over the list's last 16px; the 58px text area with the attach button,
        // the text, and Emoji and Apps (the narrow text area keeps only those two, as module 989161 condenses it).
        let composer_bar = gpui::div()
            .flex_none()
            .mt(px(-16.))
            .px(px(8.))
            .pb(px(8.))
            .children(reply_bar)
            .children(tray)
            .child(
                gpui::div()
                    .id((kind.id(Part::Composer), channel as usize))
                    .min_h(px(58.))
                    .rounded(px(8.))
                    .bg(color("--chat-background-default"))
                    .border_1()
                    .border_color(color("--background-mod-subtle"))
                    .flex()
                    .items_start()
                    .pl(px(11.))
                    .pr(px(12.))
                    .cursor(gpui::CursorStyle::IBeam)
                    .child(
                        gpui::div()
                            .id(kind.id(Part::Attach))
                            .mt(px(12.))
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick_side_files(kind, cx)),
                            )
                            .child(icon("attach", 20., "--interactive-text-default")),
                    )
                    .child(
                        gpui::div()
                            .ml(px(20.))
                            .flex_1()
                            .min_w(px(0.))
                            .py(px(17.))
                            .child(composer.clone()),
                    )
                    .child(
                        gpui::div()
                            .mt(px(12.))
                            .flex()
                            .gap(px(8.))
                            .child({
                                // The emoji picker writes into this view's field, as it does for an edit box.
                                let field = composer;
                                gpui::div()
                                    .id(kind.id(Part::Emoji))
                                    .size(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .rounded(px(8.))
                                    .hover(|style| {
                                        style.bg(color("--interactive-background-selected"))
                                    })
                                    .on_click(cx.listener(
                                        move |this, event: &gpui::ClickEvent, window, cx| {
                                            let at = event.position();
                                            this.picker_field = Some(field.clone());
                                            this.open_picker(
                                                super::picker::Target::Field,
                                                gpui::point(at.x, at.y - px(24.)),
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                    .children(
                                        self.images
                                            .get("emoji_button")
                                            .cloned()
                                            .map(|image| gpui::img(image).size(px(20.))),
                                    )
                            })
                            .child(
                                gpui::div()
                                    .size(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("apps", 20., "--interactive-text-default")),
                            ),
                    ),
            );
        Some((rows.into_any_element(), composer_bar.into_any_element()))
    }

    /// The panel: the thread's header (icon, name, Notification Settings, More, Close), its messages and its composer.
    pub(super) fn thread_side_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (rows, composer_bar) = self.side_view_body(SideKind::Thread, cx)?;
        let side = self.thread_side.as_ref()?;
        let thread = side.channel;
        let name = self
            .current_guild()
            .and_then(|guild| guild.threads.iter().find(|t| t.id == thread))
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let page = self.viewport.0 - self.combined_sidebar_width();
        let width = side.width;
        let float = floating(page, width);
        let dragging = side.resizing.is_some();
        let tool = |id: &'static str, name: &'static str| {
            gpui::div()
                .id(id)
                .group(id)
                .relative()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(icon(name, 20., "--text-muted").group_hover(id, |style| {
                    style.text_color(color("--interactive-text-default"))
                }))
        };
        // `container_ybUK7Z` of the panel: 49px with the 16px start padding; the icon, 9px, the name (`H2`, 16px / 24px
        // medium); the toolbar's 8px padding and 8px gaps between its three 32px buttons.
        let header = gpui::div()
            .h(px(49.))
            .flex_none()
            .pl(px(15.))
            .pr(px(8.))
            .border_b_1()
            .border_color(color("--background-mod-subtle"))
            .flex()
            .items_center()
            .child(icon("threads_title", 20., "--channels-default"))
            .child(
                gpui::div()
                    .id("thread-side-title")
                    .ml(px(9.))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(16.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_thread_full_view(thread, cx);
                    }))
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            this.context.thread_surface =
                                super::context_menu::ThreadMenuSurface::Toolbar;
                            this.open_context_menu(
                                super::context_menu::Target::Thread(thread),
                                event.position,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .child(name.clone()),
            )
            .child(
                gpui::div()
                    .pl(px(8.))
                    .flex()
                    .gap(px(8.))
                    .child({
                        let slashed = self.thread_bell_slashed(thread);
                        self.with_tip(
                            "thread-side-notifications",
                            super::tooltip::Tip::text(
                                dc_intl::tr("Notification Settings"),
                                super::tooltip::Side::Bottom,
                            ),
                            tool(
                                "thread-side-notifications",
                                if slashed { "bell_muted" } else { "bell" },
                            )
                            .child(self.anchor_probe("thread-side-notifications")),
                            cx,
                        )
                        .on_click(cx.listener(
                            move |this, event: &gpui::ClickEvent, _, cx| {
                                this.tip = None;
                                this.toggle_thread_notify_menu(
                                    thread,
                                    "thread-side-notifications",
                                    event.modifiers().shift,
                                    cx,
                                );
                            },
                        ))
                    })
                    .child(
                        tool("thread-side-more", "more_horizontal").on_click(cx.listener(
                            move |this, event: &gpui::ClickEvent, _, cx| {
                                this.tip = None;
                                this.context.thread_surface =
                                    super::context_menu::ThreadMenuSurface::Toolbar;
                                this.open_context_menu(
                                    super::context_menu::Target::Thread(thread),
                                    event.position(),
                                    cx,
                                );
                            },
                        )),
                    )
                    .child(
                        tool("thread-side-close", "modal_close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_thread_side(cx))),
                    ),
            );
        // `resizeHandle_FrbQJp`: the 8px between the chat and the panel drags the panel's width.
        let handle = gpui::div()
            .id("thread-side-resize")
            .group("thread-side-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-HANDLE))
            .w(px(HANDLE))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .flex()
            .justify_center()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(side) = this.thread_side.as_mut() {
                        side.resizing = Some((f32::from(event.position.x), side.width));
                    }
                    cx.notify();
                }),
            )
            .child(
                gpui::div()
                    .w(px(2.))
                    .h_full()
                    .when(dragging, |bar| bar.bg(color("--background-mod-strong")))
                    .when(!dragging, |bar| {
                        bar.group_hover("thread-side-resize", |s| {
                            s.bg(color("--background-mod-strong"))
                        })
                    }),
            );
        // The handle sits outside the panel's clip, over the gap before it.
        let panel = gpui::div()
            .id("thread-side")
            .relative()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_tl(px(12.))
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(color(if float {
                "--background-base-lower"
            } else {
                "--background-mod-subtle"
            }))
            .bg(color("--background-base-lower"))
            .when(float, |this| {
                // `floating_FrbQJp`: with `0 8px 40px --opacity-black-52`; the wrapper puts it over the chat at the page's end.
                // Keep clicks and wheel events inside the panel when it covers the chat.
                this.occlude().shadow(vec![gpui::BoxShadow {
                    color: color("--opacity-black-52").into(),
                    offset: gpui::point(px(0.), px(8.)),
                    blur_radius: px(40.),
                    spread_radius: px(0.),
                    inset: false,
                }])
            })
            .child(header)
            .child(gpui::div().flex_1().min_h(px(0.)).child(rows))
            .child(composer_bar);
        Some(
            gpui::div()
                .relative()
                .h_full()
                .flex_none()
                .when(float, |this| this.absolute().top_0().right_0())
                .child(panel)
                .child(handle)
                .into_any_element(),
        )
    }

    /// The start of a thread (`container_w6h4R2` with `iconWrapper_ii8eNV`, design/dom/channel/thread-view): a 64px
    /// circle on `--background-mod-strong` holding the 32px thread icon, the name (32px / 40px bold, 8px under it) and
    /// "Started by" with the owner's name in semibold.
    pub(super) fn thread_welcome(&self, thread: &dc_state::Thread) -> AnyElement {
        let owner = thread
            .owner_id
            .and_then(|owner| self.stores.users.get(&owner))
            .map(|user| user.display_name().to_owned());
        gpui::div()
            .pt(px(16.))
            .px(px(16.))
            .child(
                gpui::div()
                    .mt(px(16.))
                    .size(px(64.))
                    .rounded_full()
                    .bg(color("--background-mod-strong"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("threads_title", 32., "--interactive-text-default")),
            )
            .child(
                gpui::div()
                    .mt(px(8.))
                    .text_size(px(32.))
                    .line_height(px(40.))
                    .font_weight(FontWeight(700.))
                    .text_color(color("--text-strong"))
                    .child(thread.name.clone()),
            )
            .children(owner.map(|owner| {
                gpui::div()
                    .flex()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child("Started by\u{a0}")
                    .child(
                        gpui::div()
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(owner),
                    )
            }))
            .into_any_element()
    }

    /// The New Thread panel or an open thread sits beside the chat.
    pub(super) fn side_panel_open(&self) -> bool {
        self.new_thread.is_some() || self.thread_side_docked()
    }

    /// The panel takes the member list's place and narrows the chat (`threadSidebarOpen_z_gUBg`) unless it floats.
    pub(super) fn thread_side_docked(&self) -> bool {
        self.thread_side.is_some()
            && !floating(
                self.viewport.0 - self.combined_sidebar_width(),
                self.thread_side_width(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SideDraft, SideKind, action_channel, dragged_width, floating, reply_line_from, reply_view,
    };
    use dc_state::Id;

    #[test]
    fn the_reply_line_is_one_run_with_the_name_marked_wherever_it_sits() {
        let runs = |parts: &[(&str, bool)]| {
            parts
                .iter()
                .map(|(text, hook)| ((*text).to_owned(), hook.then(|| "$b".into())))
                .collect::<Vec<_>>()
        };
        let (text, hooks) = reply_line_from(runs(&[("Replying to ", false), ("Ayşe", true)]));
        assert_eq!(text, "Replying to Ayşe");
        assert_eq!(&text[hooks[0].clone()], "Ayşe");
        // A language that opens with the name keeps it first, and the whole line is still one string to cut.
        let (text, hooks) = reply_line_from(runs(&[
            ("Ayşe", true),
            (" kişisine yanıt veriliyor", false),
        ]));
        assert_eq!(text, "Ayşe kişisine yanıt veriliyor");
        assert_eq!(&text[hooks[0].clone()], "Ayşe");
    }

    #[test]
    fn an_edit_or_menu_command_on_a_panel_message_targets_the_thread() {
        let (parent, thread) = (10, 20);
        let panel = || Some((thread, vec![1, 2]));
        assert_eq!(action_channel(Some(parent), panel(), 2), Some(thread));
        // A chat message keeps the open channel, with or without the panel.
        assert_eq!(action_channel(Some(parent), panel(), 3), Some(parent));
        assert_eq!(
            action_channel(Some(parent), None::<(Id, Vec<Id>)>, 2),
            Some(parent)
        );
    }

    #[test]
    fn a_reply_to_a_panel_message_is_written_in_the_panel() {
        let (parent, thread) = (10, 20);
        let panel = || Some((SideKind::Thread, thread));
        assert_eq!(reply_view(panel(), thread), Some(SideKind::Thread));
        assert_eq!(reply_view(panel(), parent), None);
        assert_eq!(reply_view(None, thread), None);
    }

    #[test]
    fn a_view_draft_takes_a_reply_and_sends_it_once() {
        let (guild, thread) = (Some(5), 20);
        let theirs = dc_state::Message::from_value(&serde_json::json!({
            "id": "2",
            "channel_id": thread.to_string(),
            "author": { "id": "3", "username": "someone" },
            "timestamp": "2026-12-11T00:00:00.000Z",
            "content": "hi",
            "embeds": []
        }))
        .unwrap();
        // A fresh draft holds nothing; a reply pings by default.
        let mut draft = SideDraft::default();
        assert!(draft.replying.is_none() && draft.reply_ping && draft.pending_files.is_empty());
        draft.reply_to(theirs.clone());
        assert!(draft.reply_ping);
        draft.reply_ping = false;
        // Nothing goes without text or a file, and the reply stays.
        assert!(draft.take_send("  ", guild).is_none());
        assert!(draft.replying.is_some());
        let send = draft
            .take_send("hello", guild)
            .expect("a reply with text goes");
        assert_eq!(send.reply, Some((guild, theirs.id, false)));
        assert!(send.files.is_empty());
        // Sending clears the reply for the next message.
        assert!(draft.replying.is_none());
        assert!(draft.take_send("again", guild).unwrap().reply.is_none());
    }

    #[test]
    fn the_panel_floats_when_the_chat_would_be_too_narrow() {
        // design/dom/channel/thread-view: a 905px page keeps 417 for the chat beside the 480 panel.
        assert!(!floating(905., 480.));
        assert!(floating(565., 480.));
        assert!(floating(905., 600.));
        use super::{CHAT_MIN, HANDLE, WIDTH};
        let boundary = CHAT_MIN + HANDLE + WIDTH;
        assert!(!floating(boundary, WIDTH));
        assert!(floating(boundary - 1., WIDTH));
    }

    #[test]
    fn the_handle_widens_to_the_left_within_its_limits() {
        assert_eq!(dragged_width(480., 800., 760., 905.), 497.);
        assert_eq!(dragged_width(480., 800., 900., 905.), 400.);
        assert_eq!(dragged_width(480., 800., 100., 1545.), 1137.);
    }
}

#[cfg(all(test, feature = "capture"))]
mod layout_tests {
    use super::reply_label;
    use gpui::{
        Bounds, Context, IntoElement, Pixels, Render, Window, canvas, div, prelude::*, px, size,
    };
    use std::{cell::Cell, rc::Rc};

    struct Bar {
        name: &'static str,
        label: Rc<Cell<Option<Bounds<Pixels>>>>,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let slot = self.label.clone();
            div()
                .flex()
                .w(px(200.))
                .items_start()
                .text_size(px(14.))
                .line_height(px(18.))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(reply_label(self.name, None))
                        .child(
                            canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        ),
                )
        }
    }

    fn laid_out(cx: &mut gpui::TestAppContext, name: &'static str) -> Bounds<Pixels> {
        let label = Rc::new(Cell::new(None));
        let view = Bar {
            name,
            label: label.clone(),
        };
        cx.open_window(size(px(300.), px(60.)), |_, _| view);
        cx.run_until_parked();
        label.get().expect("label laid out")
    }

    #[gpui::test]
    fn a_long_reply_line_stays_one_line_inside_its_column(cx: &mut gpui::TestAppContext) {
        let bounds = laid_out(
            cx,
            "A very long display name that cannot possibly fit in two hundred pixels",
        );
        assert_eq!(bounds.size.width, px(200.));
        assert_eq!(bounds.size.height, px(18.), "one line");
    }
}
