//! Region views: the main window's big areas, each its own view, so an animation inside one of them redraws that
//! area and not the whole window.
//!
//! A region holds nothing but a handle to the main view and the area it draws. Its render calls the main view's own
//! build function for the area, so every listener stays bound to the main view. The main view places the region
//! as a cached view of a given size: gpui reuses the area's previous frame (layout result, hit boxes, paint output)
//! until the region is notified. Every notify of the main view notifies all regions (they observe it), so a change of
//! state redraws everything exactly as before; only the animations that name the view they are drawn in
//! (`note_drawn`, `wake`, the region driver of `motion`) leave the other regions alone.

use super::{Root, motion};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, EntityId, IntoElement,
    ParentElement, Render, StyleRefinement, Styled, Subscription, WeakEntity, Window, div, list,
    px,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::parity::Parity;

/// The regions the main view is cut into: the areas of fixed size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Titlebar,
    Rail,
    Sidebar,
    Header,
    Messages,
    Members,
    Composer,
    DmProfile,
    Friends,
    Shop,
    UserPanel,
    ShopHeader,
}

pub(crate) const KINDS: usize = 12;
const ALL: [Kind; KINDS] = [
    Kind::Titlebar,
    Kind::Rail,
    Kind::Sidebar,
    Kind::Header,
    Kind::Messages,
    Kind::Members,
    Kind::Composer,
    Kind::DmProfile,
    Kind::Friends,
    Kind::Shop,
    Kind::UserPanel,
    Kind::ShopHeader,
];
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) const NAMES: [&str; KINDS] = [
    "titlebar",
    "rail",
    "sidebar",
    "header",
    "messages",
    "members",
    "composer",
    "dm_profile",
    "friends",
    "shop",
    "user_panel_region",
    "shop_header",
];

static COUNT: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
static NANOS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// Renders and nanoseconds spent building each region so far.
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) fn counters() -> [(u64, u64); KINDS] {
    let mut out = [(0, 0); KINDS];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = (
            COUNT[index].load(Ordering::Relaxed),
            NANOS[index].load(Ordering::Relaxed),
        );
    }
    out
}

/// Counts one render of a region and the time until it is dropped.
struct RenderTimer {
    kind: Kind,
    started: std::time::Instant,
}

impl Drop for RenderTimer {
    fn drop(&mut self) {
        let index = self.kind as usize;
        COUNT[index].fetch_add(1, Ordering::Relaxed);
        NANOS[index].fetch_add(self.started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

thread_local! {
    /// The regions' view ids, and the main view's, for the wakes that name no view.
    static IDS: RefCell<(Option<EntityId>, Vec<EntityId>)> = const { RefCell::new((None, Vec::new())) };
    /// The window hosting the main view's cached regions.
    static MAIN_WINDOW: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// The views animated things were drawn in since the last wake (`None`: drawn where no view was known).
    static DRAWN: RefCell<HashSet<Option<EntityId>>> = RefCell::new(HashSet::new());
    /// The region views built during the current frame.
    static RENDERED: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
    /// Cached region views mounted during the current frame.
    static MOUNTED: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
    /// Cached region views that were mounted in the previous frame and reused their frame without rendering.
    static REUSED: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
    /// Region views built since the last `image_cache::sweep` consumed painted images for the main window.
    static SWEPT_RENDERED: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
    /// The main view's pulse, once placed in its tree (`Regions::place_pulse`).
    static PULSE: std::cell::Cell<Option<EntityId>> = const { std::cell::Cell::new(None) };
}

/// Starts a render of the main view: computes which cached regions mounted in the previous frame reused their
/// cached output (did not render), and resets the current frame's mounted/rendered tracking.
pub(crate) fn begin_frame(window_id: u64) {
    MAIN_WINDOW.set(Some(window_id));
    let rendered = RENDERED.with(|rendered| std::mem::take(&mut *rendered.borrow_mut()));
    let last_mounted = MOUNTED.with(|mounted| std::mem::take(&mut *mounted.borrow_mut()));
    let reused = compute_reused(&last_mounted, &rendered);
    REUSED.with(|cell| *cell.borrow_mut() = reused);
}

fn compute_reused(mounted: &HashSet<EntityId>, rendered: &HashSet<EntityId>) -> HashSet<EntityId> {
    mounted.difference(rendered).copied().collect()
}

/// The cached region views that were mounted in the previous frame and reused their cached frame.
pub(crate) fn reused() -> HashSet<EntityId> {
    REUSED.with(|reused| reused.borrow().clone())
}

/// Whether `kind` was mounted in the previous frame and reused its cached frame without rendering.
pub(crate) fn is_reused(kind: Kind) -> bool {
    if !enabled(kind) {
        return false;
    }
    let Some(id) = id_of(kind) else {
        return false;
    };
    REUSED.with(|reused| reused.borrow().contains(&id))
}

/// Whether `kind` is configured as a cached region view.
pub(crate) fn is_cached(kind: Kind) -> bool {
    enabled(kind)
}

/// Cached region views mounted in the current frame that reused their cached output during prepaint.
/// Valid during paint (after all views' prepaint has run).
pub(crate) fn reused_views_this_frame() -> HashSet<EntityId> {
    MOUNTED.with(|mounted| {
        RENDERED.with(|rendered| compute_reused(&mounted.borrow(), &rendered.borrow()))
    })
}

/// Whether `view` is one of the region views (as opposed to the main view or an overlay).
pub(crate) fn is_region_view(view: EntityId) -> bool {
    IDS.with(|ids| ids.borrow().1.contains(&view))
}

/// Called by `image_cache::sweep` when `window_id` produced newly painted images. Returns `true` if every
/// currently mounted cached region rendered since the last call (so `gpui::take_painted_images` saw every
/// on-screen image), or `false` if any mounted cached region reused its cached paint output.
pub(crate) fn take_full_paint(window_id: u64) -> bool {
    if MAIN_WINDOW.get() != Some(window_id) {
        return true;
    }
    let rendered = SWEPT_RENDERED.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    MOUNTED.with(|mounted| {
        let mounted = mounted.borrow();
        mounted.is_empty() || mounted.iter().all(|id| rendered.contains(id))
    })
}

/// The bit a region reads presences under (`dc_state::presence::reading`).
pub(crate) fn reader_bit(kind: Kind) -> u32 {
    1 << kind as u32
}

/// The regions whose bits are set in `readers`.
pub(crate) fn kinds_of(readers: u32) -> Vec<Kind> {
    ALL.iter()
        .copied()
        .filter(|kind| readers & reader_bit(*kind) != 0)
        .collect()
}

fn id_of(kind: Kind) -> Option<EntityId> {
    IDS.with(|ids| ids.borrow().1.get(kind as usize).copied())
}

/// Redraws only the listed region kinds when all of them are cached and created; returns `false` if the caller
/// should fall back to notifying the main view.
#[track_caller]
pub(crate) fn wake_kinds(cx: &mut App, kinds: &[Kind]) -> bool {
    if kinds.is_empty() {
        return false;
    }
    let mut views = Vec::with_capacity(kinds.len());
    for &kind in kinds {
        if !enabled(kind) {
            return false;
        }
        let Some(id) = id_of(kind) else {
            return false;
        };
        views.push(id);
    }
    wake_views(cx, &views);
    true
}

/// The view of the region named in `NAMES`, or the main view for `root`.
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) fn view_named(name: &str) -> Option<EntityId> {
    IDS.with(|ids| {
        let ids = ids.borrow();
        if name == "root" {
            return ids.0;
        }
        let index = NAMES.iter().position(|known| *known == name)?;
        ids.1.get(index).copied()
    })
}

/// Redraws these views on the next frame and nothing else (the main view renders every frame anyway, as their
/// parent). The main view itself is woken through its pulse, so what it alone draws does not redraw every region.
#[track_caller]
pub(crate) fn wake_views(cx: &mut App, views: &[EntityId]) {
    #[cfg(feature = "capture")]
    crate::perf::tally_at("wake", std::panic::Location::caller());
    let root = IDS.with(|ids| ids.borrow().0);
    let pulse = PULSE.get();
    for view in views {
        cx.notify(wake_target(*view, root, pulse));
    }
}

/// The view to notify to redraw `view`: the pulse in place of the main view once the pulse was placed in it.
fn wake_target(view: EntityId, root: Option<EntityId>, pulse: Option<EntityId>) -> EntityId {
    match pulse {
        Some(pulse) if root == Some(view) => pulse,
        _ => view,
    }
}

/// Redraws the main view on the next frame, and none of the regions: for something only the main view draws (the
/// composer, the typing line, the layers above the regions). A notify of the main view itself redraws every region
/// (they observe it); the pulse is a child view of it, and gpui renders a notified view's ancestors again without
/// telling their observers.
#[track_caller]
pub(crate) fn wake_main(cx: &mut App) {
    #[cfg(feature = "capture")]
    crate::perf::tally_at("wake_main", std::panic::Location::caller());
    match PULSE.get() {
        Some(pulse) => cx.notify(pulse),
        None => notify_root(cx),
    }
}

/// Redraws the Shop's scroller and the main view's own drawing (the Shop's header, its dialogs and menus), and none
/// of the other regions: for a Shop picture that arrived.
#[track_caller]
pub(crate) fn wake_shop(cx: &mut App) {
    if wake_kinds(cx, &[Kind::Shop]) {
        wake_main(cx);
    } else {
        notify_root(cx);
    }
}

/// Notifies every region (the main view's observers do the same on its own notify).
#[track_caller]
pub(crate) fn notify_all(cx: &mut App) {
    #[cfg(feature = "capture")]
    crate::perf::tally_at("wake_all", std::panic::Location::caller());
    let ids = IDS.with(|ids| ids.borrow().1.clone());
    for id in ids {
        cx.notify(id);
    }
}

/// Notifies the main view (`Root`) so all observed regions render on the next frame (producing a full paint).
#[track_caller]
pub(crate) fn notify_root(cx: &mut App) {
    #[cfg(feature = "capture")]
    crate::perf::tally_at("wake_root", std::panic::Location::caller());
    if let Some(root) = IDS.with(|ids| ids.borrow().0) {
        cx.notify(root);
    }
}

/// Redraws the main view, and with it every region, on the next frame: for a measure taken while painting that
/// changes what the regions build.
#[track_caller]
pub(crate) fn notify_root_next_frame(window: &mut Window) {
    if let Some(root) = IDS.with(|ids| ids.borrow().0) {
        window.on_next_frame(move |_, cx| cx.notify(root));
    }
}

/// Called where something animated is built (a playing sticker, a GIF tile): the view being built now is where it
/// is drawn, and the next wake of its timer redraws that view.
pub(crate) fn note_drawn() {
    let view = motion::current_view();
    DRAWN.with(|drawn| drawn.borrow_mut().insert(view));
}

/// A frame timer of an animated thing fired: redraws the views it was drawn in and nothing else. When it was drawn
/// where no view was known, or nowhere, the whole window is redrawn.
#[track_caller]
pub(crate) fn wake(cx: &mut App) {
    let drawn: Vec<Option<EntityId>> = DRAWN.with(|drawn| drawn.borrow_mut().drain().collect());
    let root = IDS.with(|ids| ids.borrow().0);
    if drawn.is_empty() || drawn.contains(&None) {
        if let Some(root) = root {
            cx.notify(root);
        }
        return;
    }
    let views: Vec<EntityId> = drawn.into_iter().flatten().collect();
    wake_views(cx, &views);
}

/// An empty child view of the main view. Notifying it redraws the main view (its parent) and leaves the regions'
/// cached frames alone.
pub(crate) struct Pulse;

impl Render for Pulse {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().absolute().size_0()
    }
}

/// One area of the main view.
pub(crate) struct Region {
    root: WeakEntity<Root>,
    kind: Kind,
    _observing: Subscription,
}

impl Region {
    fn new(root: &Entity<Root>, kind: Kind, cx: &mut Context<Self>) -> Self {
        Self {
            root: root.downgrade(),
            kind,
            // Whatever the main view notifies, every region redraws.
            _observing: cx.observe(root, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for Region {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timer = RenderTimer {
            kind: self.kind,
            started: std::time::Instant::now(),
        };
        let cached = enabled(self.kind);
        let entity_id = cx.entity_id();
        crate::latency::region_rendered();
        RENDERED.with(|rendered| rendered.borrow_mut().insert(entity_id));
        SWEPT_RENDERED.with(|rendered| rendered.borrow_mut().insert(entity_id));
        if cached {
            motion::begin_view(entity_id);
        } else {
            motion::leave_view();
        }
        let kind = self.kind;
        // A presence this area asks for is one it shows: an update of it redraws the area (`presence_readers`).
        let _reading = dc_state::presence::reading(reader_bit(kind));
        let content = match self.root.upgrade() {
            Some(root) => root.update(cx, |root, cx| {
                let content = root.render_region(kind, window, cx);
                root.flush_image_demands(cx);
                content
            }),
            None => div().into_any_element(),
        };
        motion::leave_view();
        if !cached {
            return content;
        }
        // The wrapper gives the area's own element the cached size to fill.
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .child(motion::region_driver())
            .into_any_element()
    }
}

/// The region views of one main view.
#[derive(Default)]
pub(crate) struct Regions {
    views: Vec<Entity<Region>>,
    pulse: Option<Entity<Pulse>>,
    composer: std::rc::Rc<ComposerSize>,
}

/// The composer form's height: what it measured last paint and what the main view laid its region out at.
#[derive(Default)]
pub(crate) struct ComposerSize {
    measured: std::cell::Cell<f32>,
    used: std::cell::Cell<f32>,
}

/// The form's height before it has been measured: its 58px box and the 8px under it.
const COMPOSER_GUESS: f32 = 58. + 8.;

impl Regions {
    /// Creates the views at the first render.
    pub(crate) fn ensure(&mut self, root: &Entity<Root>, cx: &mut Context<Root>) {
        if !self.views.is_empty() {
            return;
        }
        self.views = ALL
            .iter()
            .map(|kind| cx.new(|cx| Region::new(root, *kind, cx)))
            .collect();
        let ids = self.views.iter().map(Entity::entity_id).collect();
        IDS.with(|cell| *cell.borrow_mut() = (Some(root.entity_id()), ids));
        self.pulse = Some(cx.new(|_| Pulse));
    }

    /// The pulse as a child of the main view's tree; an empty element before `ensure`. From the first time it is
    /// placed, `wake_main` and the wakes naming the main view go through it.
    pub(crate) fn place_pulse(&self) -> AnyElement {
        match &self.pulse {
            Some(pulse) => {
                PULSE.set(Some(pulse.entity_id()));
                AnyView::from(pulse.clone()).into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    /// The area as a cached view laid out at `style`; an empty element before `ensure`.
    pub(crate) fn place(&self, kind: Kind, style: StyleRefinement) -> AnyElement {
        match self.views.get(kind as usize) {
            Some(view) if !enabled(kind) => AnyView::from(view.clone()).into_any_element(),
            Some(view) => {
                let id = view.entity_id();
                MOUNTED.with(|mounted| mounted.borrow_mut().insert(id));
                AnyView::from(view.clone()).cached(style).into_any_element()
            }
            None => div().into_any_element(),
        }
    }
}

/// The sizes the main view lays the regions out at (each is the size of the area's own root element).
pub(crate) fn style_of(kind: Kind) -> StyleRefinement {
    let style = StyleRefinement::default();
    match kind {
        // `title_LnjVAX`: the bar across the window.
        Kind::Titlebar => style.flex_none().w_full().h(px(32.)),
        // `wrapper_5dqHTG` of the server rail.
        Kind::Rail => style.flex_none().w(px(72.)).h_full(),
        // The channel list and the direct message list, default 303 wide.
        Kind::Sidebar => style_of_sidebar(303.),
        // `.title_f75fb0`: 48 plus its 1px bottom border.
        Kind::Header => style.flex_none().w_full().h(px(49.)),
        Kind::Messages => style.flex_1().min_h(px(0.)).w_full(),
        // The member list, density-dependent width (256 / 264 / 268).
        Kind::Members => style_of_members(264.),
        // The height is measured, see `Regions::place_composer`.
        Kind::Composer => style.flex_none().w_full(),
        // The DM profile sidebar, width depends on redesign / frame margins.
        Kind::DmProfile => style_of_dm_profile(320.),
        // The Home / Friends panel filling the main column.
        Kind::Friends => style.flex_1().min_w(px(0.)).h_full(),
        // The Shop's scroller under its header (`.view` of module 367234).
        Kind::Shop => style.size_full(),
        // Over the whole column: the panel places itself 8px from its left and bottom (`panels_pog62O`).
        Kind::UserPanel => style.absolute().inset_0(),
        // The Shop's bar: 48 and its 1px bottom border.
        Kind::ShopHeader => style.flex_none().w_full().h(px(49.)),
    }
}

/// Width-aware layout style for the resizable channel / DM sidebar region.
pub(crate) fn style_of_sidebar(sidebar_width: f32) -> StyleRefinement {
    StyleRefinement::default()
        .flex_none()
        .w(px(sidebar_width))
        .h_full()
}

/// Width-aware layout style for the member list region (varies with UI density).
pub(crate) fn style_of_members(member_width: f32) -> StyleRefinement {
    StyleRefinement::default()
        .flex_none()
        .w(px(member_width))
        .h_full()
}

/// Width-aware layout style for the DM profile sidebar region.
pub(crate) fn style_of_dm_profile(profile_width: f32) -> StyleRefinement {
    StyleRefinement::default()
        .flex_none()
        .w(px(profile_width))
        .h_full()
}

/// The bottom fade of the chat as (height, where it turns solid), by module 891522's choice of class: `chatGradient`
/// (16px, solid at its bottom) without the typing row, `chatTypingGradientAtBottom` (32px, solid from 8px) with it
/// at the bottom of the channel, `chatTypingGradientNotAtBottom` (96px, solid from 72px) with it while scrolled up.
/// The masks of a colour theme (`gradientDefault`, `typingGradientAtBottom`, `typingGradientNotAtBottom`) have the
/// same extents.
pub(crate) fn chat_fade_extent(typing_gradient: bool, at_bottom: bool) -> (f32, f32) {
    match (typing_gradient, at_bottom) {
        (false, _) => (16., 16.),
        (true, true) => (32., 8.),
        (true, false) => (96., 72.),
    }
}

impl Root {
    /// `messagesTypingGradient` of module 699344: someone else is typing in the open channel (blocked and ignored
    /// people left out, module 620014 `rj`) or it has slowmode. The activity invite education and the legacy game
    /// invite banner, the other two terms, are not drawn by this client.
    pub(super) fn messages_typing_gradient(&self) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let slowmode = self
            .current_channel()
            .is_some_and(|channel| channel.rate_limit_per_user > 0);
        slowmode
            || self
                .stores
                .typing_users(channel, std::time::Instant::now())
                .into_iter()
                .any(|user| !self.is_blocked(user) && !self.stores.is_ignored(user))
    }
}

impl Root {
    /// Builds the area `kind` with the main view's own function for it.
    pub(super) fn render_region(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if enabled(kind) {
            // What this area laid out for the keyboard last time is laid out again below.
            self.keys.stops.begin_region(motion::current_view());
        }
        if matches!(kind, Kind::Members | Kind::Messages) {
            // The member list (beside a channel, or inside a forum) asks for the rows in view.
            self.member_list_frame(cx);
        }
        if kind == Kind::Sidebar && self.home_dm_sidebar_visible() {
            self.message_peek_frame(cx);
        }
        match kind {
            Kind::Titlebar => self.titlebar(cx).into_any_element(),
            Kind::Rail => self.rail(cx).into_any_element(),
            Kind::Sidebar if self.in_favorites() => self.favorites_sidebar(cx).into_any_element(),
            Kind::Sidebar if self.guild.is_some() => self.sidebar(cx).into_any_element(),
            Kind::Sidebar => self.home_sidebar(cx).into_any_element(),
            Kind::Header => self.header(cx).into_any_element(),
            Kind::Members => self.member_panel(cx).into_any_element(),
            Kind::Composer => self.composer_bar(cx).into_any_element(),
            Kind::DmProfile => self
                .dm_profile(window, cx)
                .unwrap_or_else(|| div().into_any_element()),
            Kind::Friends => self.friends_panel(window, cx),
            Kind::Shop => self.shop_body(window, cx),
            Kind::UserPanel => self.user_panel(cx).into_any_element(),
            Kind::ShopHeader => self.shop_header_region(window, cx),
            Kind::Messages if hidden("messages") => div().into_any_element(),
            Kind::Messages => {
                if enabled(Kind::Messages) {
                    super::hover_bar::begin_frame();
                }
                let rows = list(
                    self.list.clone(),
                    cx.processor(|this, index, window, cx| {
                        #[cfg(feature = "capture")]
                        let _row = crate::perf::Timer::row();
                        // The rows are built while the list is prepared, after the region's own render ended.
                        let _reading = enabled(Kind::Messages)
                            .then(|| dc_state::presence::reading(reader_bit(Kind::Messages)));
                        if enabled(Kind::Messages) {
                            motion::enter_view(window.current_view());
                        }
                        let _rows = crate::latency::MessageRows::enter();
                        let row = this.row(index, cx);
                        let row = this.arrival_row(index, row);
                        let row = this.departure_row(index, row, cx);
                        this.flush_image_demands(cx);
                        motion::leave_view();
                        row
                    }),
                )
                .size_full();
                // Module 891522 `lQ` while the first page loads (`chat_skeleton.rs`).
                let skeleton = self.chat_skeleton(f32::from(window.viewport_size().height));
                let (height, solid_at) =
                    chat_fade_extent(self.messages_typing_gradient(), self.is_at_bottom());
                let bottom_fade = match super::settings::client_theme::fade_cover(
                    "--background-base-lower",
                    solid_at,
                ) {
                    // Under a colour theme the scroller itself is masked (`gradientDefault_8AE1Qq`,
                    // `typingGradient*`): the rows fade into the surface behind them, scrollbar included.
                    Some(cover) => div()
                        .parity("chat-bottom-gradient")
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(height))
                        .child(cover),
                    // `chatGradientBase_8AE1Qq` (module 33176): 16px in from the right, clear to
                    // `--background-base-lower` at `solid_at` and solid below it.
                    None => {
                        let fade_to = super::color("--background-base-lower");
                        let fade_from = gpui::Rgba { a: 0., ..fade_to };
                        div()
                            .parity("chat-bottom-gradient")
                            .absolute()
                            .left_0()
                            .right(px(16.))
                            .bottom_0()
                            .h(px(height))
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(fade_from, 0.),
                                gpui::linear_color_stop(fade_to, solid_at / height),
                            ))
                    }
                };
                div()
                    .parity("messages")
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.messages_entry(cx))
                    .child(rows)
                    .child(bottom_fade)
                    .child(self.chat_thumb())
                    .children(skeleton)
                    .children(self.messages_load_error(cx))
                    .children(self.new_messages_bar(cx))
                    .children(self.jump_to_present_bar(cx))
                    .into_any_element()
            }
        }
    }
}

/// Which regions are cached views. All regions are cached by default so animations inside one area (such as
/// sidebar nameplates or composer cursor blinks) reuse the other areas' previous frames. The capture build can
/// override them (`CLOUDCORD_REGIONS=0` turns all off, `all` or a comma-separated list enables specific regions).
// Keep `Kind::Composer` (index 6) uncached so focus/caret and platform input handler registration never
// serve stale paints after rapid DM/channel switches.
const CACHED: [bool; KINDS] = [
    true, true, true, true, true, true, false, true, true, true, true, true,
];

fn enabled(kind: Kind) -> bool {
    #[cfg(feature = "capture")]
    {
        static ON: std::sync::OnceLock<[bool; KINDS]> = std::sync::OnceLock::new();
        ON.get_or_init(|| match std::env::var("CLOUDCORD_REGIONS").as_deref() {
            Ok("1" | "all") => [true; KINDS],
            Ok("0") => [false; KINDS],
            Ok(list) => {
                let mut on = [false; KINDS];
                for name in list.split(',') {
                    if let Some(index) = NAMES.iter().position(|known| *known == name) {
                        on[index] = true;
                    }
                }
                on
            }
            Err(_) => CACHED,
        })[kind as usize]
    }
    #[cfg(not(feature = "capture"))]
    CACHED[kind as usize]
}

/// Whether the capture build was told to leave `part` out (`CLOUDCORD_HIDE=composer,user_panel,messages`), to measure
/// what the rest of the window costs a frame without it.
pub(crate) fn hidden(part: &str) -> bool {
    #[cfg(feature = "capture")]
    {
        static LIST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        LIST.get_or_init(|| std::env::var("CLOUDCORD_HIDE").unwrap_or_default())
            .split(',')
            .any(|item| item == part)
    }
    #[cfg(not(feature = "capture"))]
    {
        let _ = part;
        false
    }
}

impl Regions {
    /// The composer as a region laid out at its measured height (the form overlaps the list by 16px, which the
    /// region's box does not include), or `None` when the composer is drawn inline.
    pub(crate) fn place_composer(&self) -> Option<AnyElement> {
        let view = self.views.get(Kind::Composer as usize)?;
        if !enabled(Kind::Composer) {
            return None;
        }
        let measured = self.composer.measured.get();
        let height = if measured > 0. {
            measured
        } else {
            COMPOSER_GUESS
        };
        self.composer.used.set(height);
        let style = style_of(Kind::Composer).h(px(height - 16.));
        let id = view.entity_id();
        MOUNTED.with(|mounted| mounted.borrow_mut().insert(id));
        Some(AnyView::from(view.clone()).cached(style).into_any_element())
    }

    /// Measures the composer form while it paints. A height that differs from the one the region was laid out at
    /// redraws the main view, which lays the region out again at the new height.
    pub(crate) fn composer_probe(&self) -> impl IntoElement {
        let size = self.composer.clone();
        gpui::canvas(
            move |bounds, window, _| {
                let height = f32::from(bounds.size.height);
                size.measured.set(height);
                if (height - size.used.get()).abs() > 0.01
                    && size.used.get() > 0.
                    && let Some(root) = IDS.with(|ids| ids.borrow().0)
                {
                    window.on_next_frame(move |_, cx| cx.notify(root));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// Redraws the main view and every region: for a change of how things look that no state of the main view carries
/// (a global such as the theme, the saturation, the zoom or a reduced-motion switch). The regions reuse their last
/// frame until they are notified, so whatever changes a global the regions read calls this.
pub(crate) fn invalidate_all(cx: &mut App) {
    if let Some(root) = IDS.with(|ids| ids.borrow().0) {
        cx.notify(root);
    }
    notify_all(cx);
}

thread_local! {
    /// What the globals the regions read looked like at the last render of the main view.
    static LOOK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Called each render of the main view with a key of the globals the regions read (theme, saturation, zoom, motion
/// preference, window activity, high contrast, the client theme). A key that differs from the last redraws every
/// region on the next frame, so a global that changed without a notify of the main view is never left stale.
pub(crate) fn sync_look(key: u64, window: &mut Window) {
    let before = LOOK.with(|look| look.replace(Some(key)));
    if before.is_some_and(|before| before != key) {
        window.on_next_frame(|_, cx| invalidate_all(cx));
    }
}

/// Whether a harness draw leaves the regions' cached frames alone (`CLOUDCORD_NATURAL_DRAW=1`), as the window's own
/// frames do, instead of forcing every view to render again.
#[cfg(feature = "capture")]
pub(crate) fn natural_draw() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CLOUDCORD_NATURAL_DRAW").as_deref() == Ok("1"))
}

/// What the harness does before it draws a frame by hand. By default every view renders again. A natural draw
/// redraws only the views the window itself would: the dirty ones, and the ones that asked for another frame (the
/// next-frame callbacks a window runs between two draws are not run by a hand draw, so they are notified here).
#[cfg(feature = "capture")]
pub(crate) fn prepare_hand_draw(window: &mut Window, cx: &mut App) {
    if !natural_draw() {
        window.refresh();
        return;
    }
    let (views, everywhere) = motion::animating_views();
    for view in views {
        cx.notify(view);
    }
    if everywhere {
        invalidate_all(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_reused_includes_only_mounted_regions_that_did_not_render() {
        let a: EntityId = 1u64.into();
        let b: EntityId = 2u64.into();
        let c: EntityId = 3u64.into();
        let mounted: HashSet<EntityId> = [a, b].into_iter().collect();
        let rendered: HashSet<EntityId> = [a, c].into_iter().collect();
        let reused = compute_reused(&mounted, &rendered);
        assert!(reused.contains(&b));
        assert!(!reused.contains(&a));
        assert!(!reused.contains(&c));
    }

    #[test]
    fn a_wake_of_the_main_view_goes_through_its_pulse_once_placed() {
        let root: EntityId = 1u64.into();
        let region: EntityId = 2u64.into();
        let pulse: EntityId = 3u64.into();
        // Before the pulse is placed the main view itself is notified.
        assert_eq!(wake_target(root, Some(root), None), root);
        // Then the pulse stands in for it, so its observers (every region) are not told.
        assert_eq!(wake_target(root, Some(root), Some(pulse)), pulse);
        // A region is always woken itself.
        assert_eq!(wake_target(region, Some(root), Some(pulse)), region);
        assert_eq!(wake_target(region, None, Some(pulse)), region);
    }

    #[test]
    fn take_full_paint_tracks_partial_vs_full_region_renders() {
        let a: EntityId = 10u64.into();
        let b: EntityId = 20u64.into();
        MAIN_WINDOW.set(Some(7));
        MOUNTED.with(|m| *m.borrow_mut() = [a, b].into_iter().collect());
        // Only region `a` rendered: partial paint.
        SWEPT_RENDERED.with(|r| *r.borrow_mut() = [a].into_iter().collect());
        assert!(!take_full_paint(7));
        // Unrelated popout window always counts as full paint.
        assert!(take_full_paint(99));
        // Both mounted regions rendered: full paint.
        SWEPT_RENDERED.with(|r| *r.borrow_mut() = [a, b].into_iter().collect());
        assert!(take_full_paint(7));
        // Clean up thread-local state.
        MAIN_WINDOW.set(None);
        MOUNTED.with(|m| m.borrow_mut().clear());
        SWEPT_RENDERED.with(|r| r.borrow_mut().clear());
    }
}

#[cfg(test)]
mod fade_tests {
    /// The three classes of module 33176: 16px clear to solid, and the typing row's 32px (solid from 8) and 96px
    /// (solid from 72).
    #[test]
    fn chat_fade_follows_the_typing_row_and_the_scroll() {
        assert_eq!(super::chat_fade_extent(false, true), (16., 16.));
        assert_eq!(super::chat_fade_extent(false, false), (16., 16.));
        assert_eq!(super::chat_fade_extent(true, true), (32., 8.));
        assert_eq!(super::chat_fade_extent(true, false), (96., 72.));
    }
}
