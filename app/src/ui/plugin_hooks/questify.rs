//! Questify UI hooks (Equicord `src/equicordplugins/questify`, GPL-3.0-or-later).

use super::super::motion::Transitions as _;
use super::super::tooltip::{Body, Tip};
use super::super::{Root, color, icon};
use super::plugin_notifications::{Action, Notification};
use crate::plugins::State;
use crate::plugins::questify::{
    AutoCompleteKind, AutoCompleteSettings, AutoCompleteTypes, HideSettings, ID, IncludedTypes,
    QuestButtonAction, QuestButtonDisplay, QuestButtonIndicator, QuestCompletionState, QuestStatus,
    QuestSubsort, QuestTileGradient, ResolvedAutoCompleteTask, Rgb, TileTheme, UiSettings,
    auto_complete_button_label, completed_quest_notification_text, count_included_unclaimed_quests,
    find_new_excluded_ids, find_new_included_quests, format_claim_deadline, format_hidden_statuses,
    format_orbs_balance, format_quest_order, format_quest_time, get_quest_status,
    is_mobile_video_desktop_compatible, move_status_in_order, new_excluded_notification_text,
    new_quests_notification_text, normalize_quest_name, parse_hidden_statuses, parse_quest_order,
    resolve_auto_complete_task, running_game_conflicts, sort_claimed_quests, sort_quests,
    stored_task_progress, toggle_hidden_status, valid_resume_ids, video_initial_progress,
};
use dc_state::quests::{ClaimedQuest, Filter, Quest, SortMethod};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, deferred, div,
    prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

const STORAGE_IGNORED_KEY: &str = "plugin-questify-ignored-ids";
const STORAGE_LAST_SORT_KEY: &str = "plugin-questify-last-sort";
const STORAGE_LAST_FILTERS_KEY: &str = "plugin-questify-last-filters";
const STORAGE_RESUME_KEY: &str = "plugin-questify-resume-ids";
pub(in crate::ui) const ACTIVITY_RESULT_PREFIX: &str = "questify:activity:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryStatus {
    Queued,
    Running,
}

#[derive(Clone, Debug)]
struct AutoCompleteEntry {
    quest_id: String,
    quest_name: String,
    task: ResolvedAutoCompleteTask,
    status: EntryStatus,
    progress: f64,
    token: u64,
}

#[derive(Default)]
struct Runtime {
    loaded: bool,
    ignored_ids: Vec<String>,
    last_sort: Option<String>,
    last_filters: Vec<String>,
    button_menu: Option<(f32, f32)>,
    notified_completed: HashSet<String>,
    auto_fetch_started: bool,
    last_auto_fetch: Option<Instant>,
    queue: Vec<AutoCompleteEntry>,
    next_token: u64,
    auto_enroll_paused: bool,
    auto_complete_paused: bool,
    manually_stopped: HashSet<String>,
    resumed_once: bool,
    activity_in_flight: HashSet<String>,
}

thread_local! {
    static RUNTIME: RefCell<Runtime> = RefCell::new(Runtime::default());
}

fn ensure_loaded(rt: &mut Runtime) {
    if rt.loaded {
        return;
    }
    rt.loaded = true;
    if let Some(arr) = crate::storage::get(STORAGE_IGNORED_KEY).and_then(|v| v.as_array().cloned())
    {
        rt.ignored_ids = arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
    }
    rt.last_sort =
        crate::storage::get(STORAGE_LAST_SORT_KEY).and_then(|v| v.as_str().map(str::to_owned));
    if let Some(arr) =
        crate::storage::get(STORAGE_LAST_FILTERS_KEY).and_then(|v| v.as_array().cloned())
    {
        rt.last_filters = arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
    }
}

fn persist_ignored(ids: &[String]) {
    if !crate::storage::is_capture_run() {
        crate::storage::set(STORAGE_IGNORED_KEY, json!(ids));
    }
}

pub(in crate::ui) fn ignored_ids() -> Vec<String> {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.ignored_ids.clone()
    })
}

pub(in crate::ui) fn is_ignored(quest_id: &str) -> bool {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.ignored_ids.iter().any(|id| id == quest_id)
    })
}

pub(in crate::ui) fn add_ignored(quest_id: &str) {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        if !rt.ignored_ids.iter().any(|id| id == quest_id) {
            rt.ignored_ids.push(quest_id.to_owned());
            persist_ignored(&rt.ignored_ids);
        }
    });
}

pub(in crate::ui) fn remove_ignored(quest_id: &str) {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        let before = rt.ignored_ids.len();
        rt.ignored_ids.retain(|id| id != quest_id);
        if rt.ignored_ids.len() != before {
            persist_ignored(&rt.ignored_ids);
        }
    });
}

pub(in crate::ui) fn reset_ignored() {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        if !rt.ignored_ids.is_empty() {
            rt.ignored_ids.clear();
            persist_ignored(&rt.ignored_ids);
        }
    });
}

pub(in crate::ui) fn validate_ignored(quests: &[Quest], excluded: &[String]) {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        let before = rt.ignored_ids.len();
        rt.ignored_ids
            .retain(|id| quests.iter().any(|q| &q.id == id) || excluded.iter().any(|ex| ex == id));
        if rt.ignored_ids.len() != before {
            persist_ignored(&rt.ignored_ids);
        }
    });
}

pub(in crate::ui) fn ignore_all_unclaimed(quests: &[Quest], excluded: &[String], now_ms: i64) {
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        let existing: HashSet<String> = rt.ignored_ids.iter().cloned().collect();
        let mut next = Vec::new();
        let mut seen = HashSet::new();
        for quest in quests {
            if (existing.contains(&quest.id)
                || get_quest_status(quest, &rt.ignored_ids, now_ms, false)
                    == QuestStatus::Unclaimed)
                && seen.insert(quest.id.clone())
            {
                next.push(quest.id.clone());
            }
        }
        for id in excluded {
            if existing.contains(id) && seen.insert(id.clone()) {
                next.push(id.clone());
            }
        }
        rt.ignored_ids = next;
        persist_ignored(&rt.ignored_ids);
    });
}

pub(in crate::ui) fn read_hide_in(state: &State) -> Option<HideSettings> {
    if crate::plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    Some(HideSettings {
        disable_quests_everything: state.value(ID, "disableQuestsEverything") == Value::Bool(true),
        disable_relocation_notices: state.value(ID, "disableRelocationNotices")
            == Value::Bool(true),
        disable_sponsored_banner: state.value(ID, "disableSponsoredBanner") == Value::Bool(true),
        disable_account_panel_promo: state.value(ID, "disableAccountPanelPromo")
            == Value::Bool(true),
        disable_account_panel_quest_progress: state.value(ID, "disableAccountPanelQuestProgress")
            == Value::Bool(true),
        disable_orbs_and_quests_badges: state.value(ID, "disableOrbsAndQuestsBadges")
            == Value::Bool(true),
    })
}

fn non_empty_string(value: Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn vol_of(state: &State, key: &str) -> u8 {
    state
        .value(ID, key)
        .as_f64()
        .unwrap_or(100.)
        .round()
        .clamp(0., 100.) as u8
}

pub(in crate::ui) fn read_ui_in(state: &State) -> Option<UiSettings> {
    let hide = read_hide_in(state)?;
    let badge_decimal = state
        .value(ID, "questButtonBadgeColor")
        .as_f64()
        .unwrap_or(2_842_239.)
        .round()
        .clamp(0., 16_777_215.) as u32;
    let interval = state
        .value(ID, "questFetchInterval")
        .as_f64()
        .unwrap_or(2700.)
        .round()
        .max(0.) as u64;

    Some(UiSettings {
        hide,
        prevent_video_quests_pausing: state.value(ID, "preventVideoQuestsPausing")
            == Value::Bool(true),
        button_display: QuestButtonDisplay::parse(
            state
                .value(ID, "questButtonDisplay")
                .as_str()
                .unwrap_or("always"),
        ),
        button_included_types: IncludedTypes::from_value(
            &state.value(ID, "questButtonIncludedTypes"),
        ),
        button_indicator: QuestButtonIndicator::parse(
            state
                .value(ID, "questButtonIndicator")
                .as_str()
                .unwrap_or("both"),
        ),
        button_badge_color: Rgb::from_decimal(badge_decimal),
        button_left_action: QuestButtonAction::parse(
            state
                .value(ID, "questButtonLeftClickAction")
                .as_str()
                .unwrap_or("open-quests"),
            QuestButtonAction::OpenQuests,
        ),
        button_middle_action: QuestButtonAction::parse(
            state
                .value(ID, "questButtonMiddleClickAction")
                .as_str()
                .unwrap_or("plugin-settings"),
            QuestButtonAction::PluginSettings,
        ),
        button_right_action: QuestButtonAction::parse(
            state
                .value(ID, "questButtonRightClickAction")
                .as_str()
                .unwrap_or("context-menu"),
            QuestButtonAction::ContextMenu,
        ),
        notify_on_quest_complete: state.value(ID, "notifyOnQuestComplete") == Value::Bool(true),
        quest_completed_alert_sound: non_empty_string(state.value(ID, "questCompletedAlertSound")),
        quest_completed_alert_volume: vol_of(state, "questCompletedAlertVolume"),
        notify_on_new_quests: state.value(ID, "notifyOnNewQuests") == Value::Bool(true),
        new_quest_alert_sound: non_empty_string(state.value(ID, "newQuestAlertSound")),
        new_quest_alert_volume: vol_of(state, "newQuestAlertVolume"),
        notify_on_new_excluded_quests: state.value(ID, "notifyOnNewExcludedQuests")
            == Value::Bool(true),
        new_excluded_quest_alert_sound: non_empty_string(
            state.value(ID, "newExcludedQuestAlertSound"),
        ),
        new_excluded_quest_alert_volume: vol_of(state, "newExcludedQuestAlertVolume"),
        quest_fetch_interval_secs: interval,
        tile_unclaimed_color: state
            .value(ID, "questTileUnclaimedColor")
            .as_str()
            .and_then(Rgb::parse_setting),
        tile_claimed_color: state
            .value(ID, "questTileClaimedColor")
            .as_str()
            .and_then(Rgb::parse_setting),
        tile_ignored_color: state
            .value(ID, "questTileIgnoredColor")
            .as_str()
            .and_then(Rgb::parse_setting),
        tile_expired_color: state
            .value(ID, "questTileExpiredColor")
            .as_str()
            .and_then(Rgb::parse_setting),
        tile_gradient: QuestTileGradient::parse(
            state
                .value(ID, "questTileGradient")
                .as_str()
                .unwrap_or("intense"),
        ),
        tile_preload: state.value(ID, "questTilePreload") == Value::Bool(true),
        quest_order: parse_quest_order(
            state
                .value(ID, "questOrder")
                .as_str()
                .unwrap_or("UNCLAIMED,CLAIMED,IGNORED,EXPIRED"),
        ),
        hidden_statuses: parse_hidden_statuses(
            state
                .value(ID, "hiddenQuestStatuses")
                .as_str()
                .unwrap_or(""),
        ),
        unclaimed_subsort: QuestSubsort::parse(
            state
                .value(ID, "unclaimedSubsort")
                .as_str()
                .unwrap_or("Expiring ASC"),
            QuestSubsort::ExpiringAsc,
        ),
        claimed_subsort: QuestSubsort::parse(
            state
                .value(ID, "claimedSubsort")
                .as_str()
                .unwrap_or("Claimed DESC"),
            QuestSubsort::ClaimedDesc,
        ),
        ignored_subsort: QuestSubsort::parse(
            state
                .value(ID, "ignoredSubsort")
                .as_str()
                .unwrap_or("Recent DESC"),
            QuestSubsort::RecentDesc,
        ),
        expired_subsort: QuestSubsort::parse(
            state
                .value(ID, "expiredSubsort")
                .as_str()
                .unwrap_or("Expiring DESC"),
            QuestSubsort::ExpiringDesc,
        ),
        remember_sort: state.value(ID, "rememberQuestPageSort") == Value::Bool(true),
        remember_filters: state.value(ID, "rememberQuestPageFilters") == Value::Bool(true),
    })
}

fn current_ui() -> Option<UiSettings> {
    crate::plugins::with(read_ui_in)
}

pub(in crate::ui) fn read_auto_in(state: &State) -> Option<AutoCompleteSettings> {
    let hide = read_hide_in(state)?;
    if hide.disable_quests_everything {
        return Some(AutoCompleteSettings::default());
    }
    Some(AutoCompleteSettings {
        allow_changing_dangerous_settings: state.value(ID, "allowChangingDangerousSettings")
            == Value::Bool(true),
        types: AutoCompleteTypes::from_value(&state.value(ID, "autoCompleteQuestTypes")),
        auto_enroll_quests: state.value(ID, "autoEnrollQuests") == Value::Bool(true),
        auto_complete_quests: state.value(ID, "autoCompleteQuests") == Value::Bool(true),
        simultaneously: state.value(ID, "autoCompleteQuestsSimultaneously") == Value::Bool(true),
        resume_interrupted: state.value(ID, "resumeInterruptedQuests") == Value::Bool(true),
        make_mobile_video_desktop_compatible: state
            .value(ID, "makeMobileVideoQuestsDesktopCompatible")
            == Value::Bool(true),
        complete_video_quicker: state.value(ID, "completeVideoQuestsQuicker") == Value::Bool(true),
        hide_non_auto_completable: state.value(ID, "hideNonAutoCompletableQuests")
            == Value::Bool(true),
    })
}

fn current_auto() -> AutoCompleteSettings {
    crate::plugins::with(read_auto_in).unwrap_or_default()
}

fn auto_complete_blocked_in_run() -> bool {
    crate::inert::on() || crate::storage::is_capture_run() || dc_proto::replay::endpoint().is_some()
}

fn persist_resume_queue(ids: &[String]) {
    if crate::storage::is_capture_run() {
        return;
    }
    let auto = current_auto();
    if !auto.allow_changing_dangerous_settings || !auto.resume_interrupted || ids.is_empty() {
        crate::storage::set(STORAGE_RESUME_KEY, Value::Null);
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    crate::storage::set(
        STORAGE_RESUME_KEY,
        json!({
            "timestamp": now_ms,
            "ids": ids,
        }),
    );
}

fn load_resume_ids(now_ms: i64) -> Vec<String> {
    let Some(val) = crate::storage::get(STORAGE_RESUME_KEY) else {
        return Vec::new();
    };
    let Some(ts) = val["timestamp"].as_i64() else {
        return Vec::new();
    };
    let ids: Vec<String> = val["ids"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    valid_resume_ids(ts, &ids, now_ms)
}

pub(in crate::ui) fn clear_saved_resume_queue() {
    if !crate::storage::is_capture_run() {
        crate::storage::set(STORAGE_RESUME_KEY, Value::Null);
    }
}

pub(in crate::ui) fn mobile_video_desktop_compatible(quest: &Quest) -> bool {
    let auto = current_auto();
    let ok = is_mobile_video_desktop_compatible(quest, &auto);
    if ok {
        crate::plugins::note(ID);
    }
    ok
}

fn check_hide(pred: impl FnOnce(HideSettings) -> bool) -> bool {
    let active = crate::plugins::with(read_hide_in).is_some_and(pred);
    if active {
        crate::plugins::note(ID);
    }
    active
}

pub(in crate::ui) fn active() -> bool {
    let on = current_ui().is_some_and(|s| !s.hide.disable_quests_everything);
    if on {
        crate::plugins::note(ID);
    }
    on
}

pub(in crate::ui) fn disables_everything() -> bool {
    check_hide(|s| s.disable_quests_everything)
}

pub(in crate::ui) fn hides_home_quests_tab() -> bool {
    check_hide(HideSettings::hides_home_quests_tab)
}

pub(in crate::ui) fn hides_discovery_quests_tab() -> bool {
    check_hide(HideSettings::hides_discovery_quests_tab)
}

pub(in crate::ui) fn hides_sponsored_banner() -> bool {
    check_hide(HideSettings::hides_sponsored_banner)
}

pub(in crate::ui) fn blocks_quest_fetch() -> bool {
    check_hide(HideSettings::blocks_quest_fetch)
}

pub(in crate::ui) fn hides_profile_badge(badge_id: &str) -> bool {
    check_hide(|s| s.hides_profile_badge(badge_id))
}

pub(in crate::ui) fn hides_entire_quest_bar() -> bool {
    check_hide(HideSettings::hides_entire_quest_bar)
}

pub(in crate::ui) fn allows_account_panel_quest(is_progress: bool) -> bool {
    let Some(settings) = crate::plugins::with(read_hide_in) else {
        return true;
    };
    let allowed = settings.allows_account_panel_quest(is_progress);
    if !allowed {
        crate::plugins::note(ID);
    }
    allowed
}

pub(in crate::ui) fn prevents_video_pausing() -> bool {
    let on = current_ui()
        .is_some_and(|s| !s.hide.disable_quests_everything && s.prevent_video_quests_pausing);
    if on {
        crate::plugins::note(ID);
    }
    on
}

pub(in crate::ui) fn formats_orbs_balance(balance: u64) -> String {
    if active() {
        format_orbs_balance(balance)
    } else {
        balance.to_string()
    }
}

pub(in crate::ui) fn normalized_bar_title(quest: &Quest) -> Option<String> {
    if active() {
        Some(normalize_quest_name(&quest.config.quest_name))
    } else {
        None
    }
}

pub(in crate::ui) fn claim_deadline_text(quest: &Quest) -> Option<String> {
    if active() {
        format_claim_deadline(quest)
    } else {
        None
    }
}

pub(in crate::ui) fn tile_theme_for(quest: &Quest, now_ms: i64) -> Option<TileTheme> {
    let settings = current_ui()?;
    if settings.hide.disable_quests_everything {
        return None;
    }
    let ignored = ignored_ids();
    let theme = settings.tile_theme(quest, &ignored, now_ms)?;
    crate::plugins::note(ID);
    Some(theme)
}

pub(in crate::ui) fn sort_visible_quests<'a>(
    quests: &[&'a Quest],
    apply_questify_sort: bool,
    now_ms: i64,
) -> Option<Vec<&'a Quest>> {
    let settings = current_ui()?;
    if settings.hide.disable_quests_everything {
        return None;
    }
    crate::plugins::note(ID);
    let ignored = ignored_ids();
    let auto = current_auto();
    Some(sort_quests(
        quests,
        &settings,
        &auto,
        &ignored,
        now_ms,
        apply_questify_sort,
    ))
}

pub(in crate::ui) fn sort_claimed<'a>(
    claimed: &[&'a ClaimedQuest],
) -> Option<Vec<&'a ClaimedQuest>> {
    let settings = current_ui()?;
    if settings.hide.disable_quests_everything {
        return None;
    }
    crate::plugins::note(ID);
    Some(sort_claimed_quests(claimed, settings.claimed_subsort))
}

pub(in crate::ui) fn should_preload_assets() -> bool {
    let on = current_ui().is_some_and(|s| !s.hide.disable_quests_everything && s.tile_preload);
    if on {
        crate::plugins::note(ID);
    }
    on
}

/// Restores saved sort choice when opening the Quests page.
/// Returns `(questify_sort, stock_sort)`.
pub(in crate::ui) fn initial_sort_choice() -> Option<(bool, SortMethod)> {
    let settings = current_ui()?;
    if settings.hide.disable_quests_everything {
        return None;
    }
    crate::plugins::note(ID);
    if !settings.remember_sort {
        return Some((true, SortMethod::Suggested));
    }
    let saved = RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.last_sort.clone()
    });
    match saved.as_deref() {
        None | Some("questify") => Some((true, SortMethod::Suggested)),
        Some("suggested") => Some((false, SortMethod::Suggested)),
        Some("most_recent") => Some((false, SortMethod::MostRecent)),
        Some("expiring_soon") => Some((false, SortMethod::ExpiringSoon)),
        Some("recently_enrolled") => Some((false, SortMethod::RecentlyEnrolled)),
        Some(_) => Some((true, SortMethod::Suggested)),
    }
}

pub(in crate::ui) fn remember_sort_choice(questify_sort: bool, sort: SortMethod) {
    let wire = if questify_sort {
        "questify"
    } else {
        sort.wire()
    };
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.last_sort = Some(wire.to_owned());
    });
    if !crate::storage::is_capture_run() {
        crate::storage::set(STORAGE_LAST_SORT_KEY, Value::from(wire));
    }
}

pub(in crate::ui) fn initial_filter_choices() -> Option<Vec<Filter>> {
    let settings = current_ui()?;
    if settings.hide.disable_quests_everything || !settings.remember_filters {
        return None;
    }
    crate::plugins::note(ID);
    let saved = RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.last_filters.clone()
    });
    Some(
        saved
            .iter()
            .filter_map(|wire| Filter::from_wire(wire))
            .collect(),
    )
}

pub(in crate::ui) fn remember_filter_choices(filters: &[Filter]) {
    let wires: Vec<String> = filters.iter().map(|f| f.wire().to_owned()).collect();
    RUNTIME.with(|cell| {
        let mut rt = cell.borrow_mut();
        ensure_loaded(&mut rt);
        rt.last_filters = wires.clone();
    });
    if !crate::storage::is_capture_run() {
        crate::storage::set(STORAGE_LAST_FILTERS_KEY, json!(wires));
    }
}

fn play_alert_sound(sound: Option<&str>, volume: u8) {
    let Some(name) = sound.filter(|s| !s.is_empty()) else {
        return;
    };
    let vol = (f32::from(volume) / 100.0).clamp(0.0, 1.0);
    let _ = crate::sounds::play_with(name, vol, dc_voice::sound::Output::Default);
}

impl Root {
    fn questify_badge_count(&self, settings: &UiSettings) -> usize {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let ignored = ignored_ids();
        count_included_unclaimed_quests(&self.quests.store.quests, &ignored, settings, now_ms)
    }

    /// True when the Home button should not appear selected while on Quests because the Quest button is shown.
    pub(in crate::ui) fn questify_disguises_home_button(&self) -> bool {
        let Some(settings) = current_ui() else {
            return false;
        };
        let count = self.questify_badge_count(&settings);
        let disguises = settings.disguises_home_button(count, self.quests_active());
        if disguises {
            crate::plugins::note(ID);
        }
        disguises
    }

    fn questify_run_button_action(
        &mut self,
        action: QuestButtonAction,
        anchor: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        match action {
            QuestButtonAction::OpenQuests => self.open_quests(cx),
            QuestButtonAction::PluginSettings => self.open_plugin_settings(ID, cx),
            QuestButtonAction::ContextMenu => {
                RUNTIME.with(|cell| {
                    let mut rt = cell.borrow_mut();
                    rt.button_menu = if rt.button_menu.is_some() {
                        None
                    } else {
                        Some(anchor)
                    };
                });
                cx.notify();
            }
            QuestButtonAction::Nothing => {}
        }
    }

    /// Server-rail Quest button inserted right above Read All Notifications (`QuestButton`).
    pub(in crate::ui) fn questify_rail_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let settings = current_ui()?;
        let badge_count = self.questify_badge_count(&settings);
        let selected = self.quests_active();
        if !settings.show_quest_button(badge_count, selected) {
            return None;
        }
        crate::plugins::note(ID);

        let show_pill = badge_count > 0 && settings.button_indicator.shows_pill();
        let show_badge = badge_count > 0 && settings.button_indicator.shows_badge();
        let badge_rgb = settings.button_badge_color;
        let badge_bg = rgba(badge_rgb.to_rgba(0xff));
        let badge_fg = if badge_rgb.is_darkish(0.5) {
            color("--white")
        } else {
            rgba(0x0000_00ff)
        };
        let left_action = settings.button_left_action;
        let middle_action = settings.button_middle_action;
        let right_action = settings.button_right_action;

        let tile = div()
            .id("questify-rail-button")
            .relative()
            .flex_none()
            .size(px(40.))
            .rounded(px(12.))
            .bg(if selected {
                color("--background-brand")
            } else {
                color("--background-mod-subtle")
            })
            .hover(|style| style.bg(color("--background-brand")))
            .rule(super::super::motion::Rule::CircleIconButton)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(
                "home_quests",
                22.,
                if selected {
                    "--white"
                } else {
                    "--text-default"
                },
            ))
            .when(show_badge, |el| {
                let text_count = if badge_count > 99 {
                    "99+".to_owned()
                } else {
                    badge_count.to_string()
                };
                el.child(
                    div()
                        .absolute()
                        .bottom(px(-2.))
                        .right(px(-2.))
                        .min_w(px(16.))
                        .h(px(16.))
                        .px(px(4.))
                        .rounded_full()
                        .bg(badge_bg)
                        .border_2()
                        .border_color(color("--background-base-lowest"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.))
                        .line_height(px(12.))
                        .font_weight(FontWeight(700.))
                        .text_color(badge_fg)
                        .child(text_count),
                )
            });

        let interactive = self
            .with_tip(
                "questify-rail-tip",
                Tip::rail(Body::Heading("Quests".into())),
                tile,
                cx,
            )
            .cursor_pointer()
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                let p = ev.position();
                this.questify_run_button_action(
                    left_action,
                    (f32::from(p.x) + 12., f32::from(p.y)),
                    cx,
                );
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let p = ev.position;
                    this.questify_run_button_action(
                        middle_action,
                        (f32::from(p.x) + 12., f32::from(p.y)),
                        cx,
                    );
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let p = ev.position;
                    this.questify_run_button_action(
                        right_action,
                        (f32::from(p.x) + 12., f32::from(p.y)),
                        cx,
                    );
                }),
            );

        Some(
            div()
                .relative()
                .w(px(72.))
                .h(px(40.))
                .flex_none()
                .flex()
                .justify_center()
                .child(super::super::motion::rail::pill(
                    "questify", selected, show_pill,
                ))
                .child(interactive)
                .into_any_element(),
        )
    }

    /// Context menu popout for the Questify rail button (`QuestButtonContextMenu`).
    pub(in crate::ui) fn questify_button_menu_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (ax, ay) = RUNTIME.with(|cell| cell.borrow().button_menu)?;
        let settings = current_ui()?;
        if settings.hide.disable_quests_everything {
            return None;
        }
        let badge_count = self.questify_badge_count(&settings);
        let ignored_count = ignored_ids().len();
        let mark_all_disabled = badge_count == 0;
        let reset_disabled = ignored_count == 0;
        let auto = current_auto();
        let danger = auto.allow_changing_dangerous_settings;
        let (queue_len, enroll_paused, auto_paused) = RUNTIME.with(|cell| {
            let rt = cell.borrow();
            (
                rt.queue.len(),
                rt.auto_enroll_paused,
                rt.auto_complete_paused,
            )
        });
        let queueable_count = if danger {
            self.questify_queueable_ids(&settings, &auto).len()
        } else {
            0
        };

        let menu_w = 228.0_f32;
        let menu_h = if danger { 310.0 } else { 180.0 };
        let left = ax.min((self.viewport.0 - menu_w - 12.).max(8.)).max(8.);
        let top = ay.min((self.viewport.1 - menu_h).max(8.)).max(8.);

        let row = |id: &'static str, label: &'static str, disabled: bool| {
            div()
                .id(id)
                .w_full()
                .px(px(8.))
                .py(px(7.))
                .rounded(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .when(disabled, |d| {
                    d.opacity(0.45).text_color(color("--text-muted"))
                })
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .text_color(color("--interactive-text-default"))
                        .hover(|s| s.bg(color("--brand-500")).text_color(color("--white")))
                })
                .child(label)
        };

        Some(
            deferred(
                div()
                    .id("questify-button-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            RUNTIME.with(|cell| cell.borrow_mut().button_menu = None);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, _, _, cx| {
                            RUNTIME.with(|cell| cell.borrow_mut().button_menu = None);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("questify-button-menu")
                            .occlude()
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(menu_w))
                            .p(px(6.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                row(
                                    "questify-menu-mark-all-ignored",
                                    "Mark All Ignored",
                                    mark_all_disabled,
                                )
                                .when(!mark_all_disabled, |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| {
                                        let now = chrono::Utc::now().timestamp_millis();
                                        ignore_all_unclaimed(
                                            &this.quests.store.quests,
                                            &this.quests.store.excluded_quests,
                                            now,
                                        );
                                        RUNTIME.with(|cell| cell.borrow_mut().button_menu = None);
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                row(
                                    "questify-menu-reset-ignored",
                                    "Reset Ignored List",
                                    reset_disabled,
                                )
                                .when(!reset_disabled, |el| {
                                    el.on_click(cx.listener(|_, _, _, cx| {
                                        reset_ignored();
                                        RUNTIME.with(|cell| cell.borrow_mut().button_menu = None);
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                row("questify-menu-fetch-quests", "Fetch Quests", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        RUNTIME.with(|cell| cell.borrow_mut().button_menu = None);
                                        this.questify_fetch_quests_now(cx);
                                    }),
                                ),
                            )
                            .when(danger, |menu| {
                                let queue_disabled = queueable_count == 0;
                                let clear_disabled = queue_len == 0;
                                menu.child(div().my(px(4.)).h(px(1.)).bg(color("--border-subtle")))
                                    .child(
                                        row(
                                            "questify-menu-queue-all",
                                            "Queue All Quests",
                                            queue_disabled,
                                        )
                                        .when(
                                            !queue_disabled,
                                            |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    RUNTIME.with(|cell| {
                                                        cell.borrow_mut().button_menu = None;
                                                    });
                                                    this.questify_queue_all_quests(cx);
                                                }))
                                            },
                                        ),
                                    )
                                    .child(
                                        row(
                                            "questify-menu-clear-queue",
                                            "Clear Quest Queue",
                                            clear_disabled,
                                        )
                                        .when(
                                            !clear_disabled,
                                            |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    RUNTIME.with(|cell| {
                                                        cell.borrow_mut().button_menu = None;
                                                    });
                                                    this.questify_clear_queue(cx);
                                                }))
                                            },
                                        ),
                                    )
                                    .when(auto.auto_enroll_quests, |m| {
                                        m.child(
                                            row(
                                                "questify-menu-toggle-auto-enroll",
                                                if enroll_paused {
                                                    "Unpause Auto-Enrollment"
                                                } else {
                                                    "Pause Auto-Enrollment"
                                                },
                                                false,
                                            )
                                            .on_click(
                                                cx.listener(|_, _, _, cx| {
                                                    RUNTIME.with(|cell| {
                                                        let mut rt = cell.borrow_mut();
                                                        rt.auto_enroll_paused =
                                                            !rt.auto_enroll_paused;
                                                        rt.button_menu = None;
                                                    });
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    })
                                    .when(auto.auto_complete_quests, |m| {
                                        m.child(
                                            row(
                                                "questify-menu-toggle-auto-complete",
                                                if auto_paused {
                                                    "Unpause Auto-Processing"
                                                } else {
                                                    "Pause Auto-Processing"
                                                },
                                                false,
                                            )
                                            .on_click(
                                                cx.listener(|_, _, _, cx| {
                                                    RUNTIME.with(|cell| {
                                                        let mut rt = cell.borrow_mut();
                                                        rt.auto_complete_paused =
                                                            !rt.auto_complete_paused;
                                                        rt.button_menu = None;
                                                    });
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    })
                            }),
                    ),
            )
            .with_priority(96)
            .into_any_element(),
        )
    }

    /// Triggers an immediate `/quests/@me` refresh for Questify.
    pub(in crate::ui) fn questify_fetch_quests_now(&mut self, cx: &mut Context<Self>) {
        if blocks_quest_fetch() {
            return;
        }
        self.requested.remove("quests:current");
        self.fetched.remove("quests:current");
        self.requested.insert("quests:current".to_owned());
        let _ = self.requests.send(crate::net::Request::Fetch {
            key: "quests:current".to_owned(),
            route: dc_state::quests::CURRENT_ROUTE.to_owned(),
        });
        self.quests.store.begin_current();
        cx.notify();
    }

    /// Starts the periodic Quest auto-fetch loop once when Questify is enabled (skipped in capture/inert runs).
    pub(in crate::ui) fn questify_ensure_auto_fetch(&mut self, cx: &mut Context<Self>) {
        if crate::storage::is_capture_run() || crate::inert::on() {
            return;
        }
        let Some(settings) = current_ui() else {
            return;
        };
        if settings.clamped_fetch_interval_secs().is_none() {
            return;
        }
        let should_spawn = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            if rt.auto_fetch_started {
                false
            } else {
                rt.auto_fetch_started = true;
                rt.last_auto_fetch = Some(Instant::now());
                true
            }
        });
        if !should_spawn {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        let Some(settings) = current_ui() else {
                            RUNTIME.with(|cell| cell.borrow_mut().auto_fetch_started = false);
                            return false;
                        };
                        let Some(interval) = settings.clamped_fetch_interval_secs() else {
                            RUNTIME.with(|cell| cell.borrow_mut().auto_fetch_started = false);
                            return false;
                        };
                        let due = RUNTIME.with(|cell| {
                            cell.borrow()
                                .last_auto_fetch
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(interval))
                        });
                        if due {
                            RUNTIME.with(|cell| {
                                cell.borrow_mut().last_auto_fetch = Some(Instant::now());
                            });
                            this.questify_fetch_quests_now(cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    /// Runs after `GET /quests/@me` applies into `QuestStore`: validates ignored IDs and alerts on new Quests.
    pub(in crate::ui) fn questify_on_quests_fetched(
        &mut self,
        prev_ids: &HashSet<String>,
        prev_excluded: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = current_ui() else {
            return;
        };
        if settings.hide.disable_quests_everything {
            return;
        }
        crate::plugins::note(ID);
        validate_ignored(
            &self.quests.store.quests,
            &self.quests.store.excluded_quests,
        );
        self.questify_ensure_auto_fetch(cx);

        let now_ms = chrono::Utc::now().timestamp_millis();
        let ignored = ignored_ids();
        let new_quests = find_new_included_quests(
            prev_ids,
            &self.quests.store.quests,
            &ignored,
            &settings,
            now_ms,
        );
        if !new_quests.is_empty() {
            if settings.notify_on_new_quests
                && let Some((title, body)) = new_quests_notification_text(&new_quests)
            {
                self.plugin_notify(
                    Notification {
                        title,
                        body,
                        icon: None,
                        action: Action::OpenQuests,
                    },
                    true,
                    cx,
                );
            }
            play_alert_sound(
                settings.new_quest_alert_sound.as_deref(),
                settings.new_quest_alert_volume,
            );
        }

        if settings.notify_on_new_excluded_quests
            || settings.new_excluded_quest_alert_sound.is_some()
        {
            let new_excluded =
                find_new_excluded_ids(prev_excluded, &self.quests.store.excluded_quests);
            if !new_excluded.is_empty() {
                if settings.notify_on_new_excluded_quests
                    && let Some((title, body)) = new_excluded_notification_text(&new_excluded)
                {
                    self.plugin_notify(
                        Notification {
                            title,
                            body,
                            icon: None,
                            action: Action::OpenQuests,
                        },
                        true,
                        cx,
                    );
                }
                play_alert_sound(
                    settings.new_excluded_quest_alert_sound.as_deref(),
                    settings.new_excluded_quest_alert_volume,
                );
            }
        }

        self.questify_maybe_resume_and_auto_process(&settings, cx);
    }

    /// Runs after `QUESTS_USER_STATUS_UPDATE`: alerts when a Quest newly reaches completion (unclaimed).
    pub(in crate::ui) fn questify_on_user_status_update(
        &mut self,
        data: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = current_ui() else {
            return;
        };
        if settings.hide.disable_quests_everything {
            return;
        }
        validate_ignored(
            &self.quests.store.quests,
            &self.quests.store.excluded_quests,
        );
        let status = &data["user_status"];
        let Some(quest_id) = status["quest_id"].as_str() else {
            return;
        };
        let claimed = status["claimed_at"].as_str().is_some();
        let Some(completed_raw) = status["completed_at"].as_str() else {
            return;
        };
        // Stop any running auto-complete entry now that Discord confirmed completion.
        self.questify_finish_entry_if_present(quest_id, cx);
        if claimed {
            return;
        }
        let recently_completed = chrono::DateTime::parse_from_rfc3339(completed_raw)
            .ok()
            .is_some_and(|dt| {
                let age_ms = chrono::Utc::now().timestamp_millis() - dt.timestamp_millis();
                age_ms <= 5_000
            });
        if !recently_completed {
            return;
        }
        let first_time = RUNTIME.with(|cell| {
            cell.borrow_mut()
                .notified_completed
                .insert(quest_id.to_owned())
        });
        if !first_time {
            return;
        }
        crate::plugins::note(ID);
        if settings.notify_on_quest_complete {
            let quest_name = self
                .quests
                .store
                .quests
                .iter()
                .find(|q| q.id == quest_id)
                .map_or("Quest", |q| q.config.quest_name.as_str());
            let (title, body) = completed_quest_notification_text(quest_name);
            self.plugin_notify(
                Notification {
                    title,
                    body,
                    icon: None,
                    action: Action::OpenQuests,
                },
                true,
                cx,
            );
        }
        play_alert_sound(
            settings.quest_completed_alert_sound.as_deref(),
            settings.quest_completed_alert_volume,
        );
    }

    /// Prepends Questify's own items (Mark/Unmark as Ignored, Enroll, Start/Stop Auto-Complete, Copy Quest ID)
    /// to a Quest tile's context menu.
    pub(in crate::ui) fn questify_tile_menu_items(
        &self,
        quest_id: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !active() {
            return Vec::new();
        }
        let ignored = is_ignored(quest_id);
        let qid_ignore = quest_id.to_owned();
        let qid_copy = quest_id.to_owned();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let quest = self.quests.store.quests.iter().find(|q| q.id == quest_id);
        let auto = current_auto();
        let in_queue =
            RUNTIME.with(|cell| cell.borrow().queue.iter().any(|e| e.quest_id == quest_id));
        let can_auto =
            quest.is_some_and(|q| resolve_auto_complete_task(q, &auto, now_ms).is_some());
        let can_enroll = quest.is_some_and(|q| {
            !q.is_enrolled() && !q.is_completed() && !q.is_claimed() && !q.is_expired(now_ms)
        });

        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .w_full()
                .px(px(8.))
                .py(px(7.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(color("--brand-500")).text_color(color("--white")))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--interactive-text-default"))
                .child(label)
        };

        let mut items = vec![
            item(
                "questify-tile-toggle-ignore",
                if ignored {
                    "Unmark as Ignored"
                } else {
                    "Mark as Ignored"
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.quests.menus.menu = None;
                if ignored {
                    remove_ignored(&qid_ignore);
                } else {
                    add_ignored(&qid_ignore);
                }
                cx.notify();
            }))
            .into_any_element(),
        ];

        if can_enroll {
            let qid_enroll = quest_id.to_owned();
            items.push(
                item("questify-tile-enroll", "Enroll in Quest")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.quests.menus.menu = None;
                        this.send_quest_enroll(
                            &qid_enroll,
                            super::super::quest_menu::QuestSurface::QuestHome,
                            cx,
                        );
                    }))
                    .into_any_element(),
            );
        }

        if in_queue {
            let qid_stop = quest_id.to_owned();
            items.push(
                item("questify-tile-stop-auto", "Stop Auto-Complete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.quests.menus.menu = None;
                        this.questify_stop_auto_complete(&qid_stop, true, cx);
                    }))
                    .into_any_element(),
            );
        } else if can_auto {
            let qid_start = quest_id.to_owned();
            items.push(
                item("questify-tile-start-auto", "Start Auto-Complete")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.quests.menus.menu = None;
                        this.questify_start_auto_complete(&qid_start, true, cx);
                    }))
                    .into_any_element(),
            );
        }

        items.push(
            item("questify-tile-copy-id", "Copy Quest ID")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.quests.menus.menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(qid_copy.clone()));
                    this.put_app_toast("Copied Quest ID.".to_owned(), true, cx);
                }))
                .into_any_element(),
        );
        items.push(
            div()
                .my(px(4.))
                .h(px(1.))
                .bg(color("--border-subtle"))
                .into_any_element(),
        );
        items
    }

    /// Custom section on the Questify plugin card: live Quest Button preview, Status Order editor,
    /// Ignored Quests controls, and Fetch Quests action.
    pub(in crate::ui) fn questify_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = crate::plugins::with(read_ui_in).unwrap_or_default();
        let disabled = settings.hide.disable_quests_everything;
        let ignored_count = ignored_ids().len();
        let badge_rgb = settings.button_badge_color;
        let badge_bg = rgba(badge_rgb.to_rgba(0xff));
        let badge_fg = if badge_rgb.is_darkish(0.5) {
            color("--white")
        } else {
            rgba(0x0000_00ff)
        };
        let order = settings.quest_order.clone();
        let hidden = settings.hidden_statuses.clone();

        let status_rows: Vec<AnyElement> = order
            .iter()
            .enumerate()
            .map(|(idx, status)| {
                let status = *status;
                let is_hidden = hidden.contains(&status);
                let order_up = order.clone();
                let order_down = order.clone();
                let hidden_toggle = hidden.clone();
                let btn = |id: String, label: &'static str, active_btn: bool| {
                    div()
                        .id(SharedString::from(id))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(color(if active_btn {
                            "--control-primary-background-default"
                        } else {
                            "--control-secondary-background-default"
                        }))
                        .hover(|s| {
                            s.bg(color(if active_btn {
                                "--control-primary-background-hover"
                            } else {
                                "--control-secondary-background-hover"
                            }))
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color(if active_btn {
                            "--control-primary-text-default"
                        } else {
                            "--control-secondary-text-default"
                        }))
                        .child(label)
                };
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("{}.", idx + 1)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color(if is_hidden {
                                        "--text-muted"
                                    } else {
                                        "--text-strong"
                                    }))
                                    .child(status.label()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                btn(format!("questify-order-up-{}", status.wire()), "Up", false)
                                    .when(!disabled && idx > 0, |el| {
                                        el.on_click(cx.listener(move |_, _, _, cx| {
                                            let next = move_status_in_order(&order_up, status, -1);
                                            let wire = format_quest_order(&next);
                                            crate::plugins::update(|st| {
                                                st.set_value(ID, "questOrder", &Value::from(wire));
                                            });
                                            cx.notify();
                                        }))
                                    }),
                            )
                            .child(
                                btn(
                                    format!("questify-order-down-{}", status.wire()),
                                    "Down",
                                    false,
                                )
                                .when(
                                    !disabled && idx + 1 < order.len(),
                                    |el| {
                                        el.on_click(cx.listener(move |_, _, _, cx| {
                                            let next = move_status_in_order(&order_down, status, 1);
                                            let wire = format_quest_order(&next);
                                            crate::plugins::update(|st| {
                                                st.set_value(ID, "questOrder", &Value::from(wire));
                                            });
                                            cx.notify();
                                        }))
                                    },
                                ),
                            )
                            .child(
                                btn(
                                    format!("questify-order-hide-{}", status.wire()),
                                    if is_hidden { "Hidden" } else { "Visible" },
                                    is_hidden,
                                )
                                .when(!disabled, |el| {
                                    el.on_click(cx.listener(move |_, _, _, cx| {
                                        let next = toggle_hidden_status(&hidden_toggle, status);
                                        let wire = format_hidden_statuses(&next);
                                        crate::plugins::update(|st| {
                                            st.set_value(
                                                ID,
                                                "hiddenQuestStatuses",
                                                &Value::from(wire),
                                            );
                                        });
                                        cx.notify();
                                    }))
                                }),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(disabled, |d| d.opacity(0.55))
            // Quest Button live preview
            .child(
                div()
                    .w_full()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child("Quest Button Preview"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("Ignored Quests: {ignored_count}")),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .size(px(40.))
                            .rounded(px(12.))
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("home_quests", 22., "--text-default"))
                            .when(settings.button_indicator.shows_badge(), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom(px(-2.))
                                        .right(px(-2.))
                                        .min_w(px(16.))
                                        .h(px(16.))
                                        .px(px(4.))
                                        .rounded_full()
                                        .bg(badge_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(badge_fg)
                                        .child("3"),
                                )
                            }),
                    ),
            )
            // Status Order editor
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("Quest Status Order & Visibility"),
                    )
                    .children(status_rows),
            )
            // Quick actions row
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("questify-settings-fetch-now")
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(6.))
                            .bg(color("--control-secondary-background-default"))
                            .hover(|s| s.bg(color("--control-secondary-background-hover")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--control-secondary-text-default"))
                            .child("Fetch Quests Now")
                            .when(!disabled, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| {
                                    this.questify_fetch_quests_now(cx);
                                }))
                            }),
                    )
                    .child(
                        div()
                            .id("questify-settings-reset-ignored")
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(6.))
                            .bg(color("--control-secondary-background-default"))
                            .when(ignored_count == 0, |d| d.opacity(0.5))
                            .when(ignored_count > 0, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        reset_ignored();
                                        cx.notify();
                                    }))
                            })
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--control-secondary-text-default"))
                            .child("Reset Ignored List"),
                    )
                    .child(
                        div()
                            .id("questify-settings-clear-resume")
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(6.))
                            .bg(color("--control-secondary-background-default"))
                            .hover(|s| s.bg(color("--control-secondary-background-hover")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--control-secondary-text-default"))
                            .child("Clear Saved Resume Queue")
                            .on_click(cx.listener(|this, _, _, cx| {
                                clear_saved_resume_queue();
                                this.questify_clear_queue(cx);
                            })),
                    ),
            )
            // Dangerous settings notice when unlocked
            .when(current_auto().allow_changing_dangerous_settings, |box_el| {
                let queued = RUNTIME.with(|cell| cell.borrow().queue.len());
                box_el.child(
                    div()
                        .w_full()
                        .p(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--status-warning"))
                        .bg(color("--background-base-lower"))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(format!(
                                    "Auto-Complete Enabled (Active / Queued: {queued})"
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child("Auto-complete sends quest enrollment, video-progress, heartbeat, and (for Activity achievement quests) temporary OAuth2 + discordsays.com progress requests. All automation switches are off by default."),
                        ),
                )
            })
            .into_any_element()
    }

    fn questify_queueable_ids(
        &self,
        settings: &UiSettings,
        auto: &AutoCompleteSettings,
    ) -> Vec<String> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let active_ids: HashSet<String> = RUNTIME.with(|cell| {
            cell.borrow()
                .queue
                .iter()
                .map(|e| e.quest_id.clone())
                .collect()
        });
        let ignored = ignored_ids();
        self.quests
            .store
            .quests
            .iter()
            .filter(|q| !active_ids.contains(&q.id))
            .filter(|q| !ignored.iter().any(|id| id == &q.id))
            .filter(|q| settings.button_included_types.matches_quest(q))
            .filter(|q| resolve_auto_complete_task(q, auto, now_ms).is_some())
            .map(|q| q.id.clone())
            .collect()
    }

    /// Starts or queues auto-complete for `quest_id` (enrolling first if needed).
    pub(in crate::ui) fn questify_start_auto_complete(
        &mut self,
        quest_id: &str,
        manual: bool,
        cx: &mut Context<Self>,
    ) {
        if auto_complete_blocked_in_run() {
            return;
        }
        let auto = current_auto();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let Some(quest) = self
            .quests
            .store
            .quests
            .iter()
            .find(|q| q.id == quest_id)
            .cloned()
        else {
            return;
        };
        let Some(task) = resolve_auto_complete_task(&quest, &auto, now_ms) else {
            return;
        };

        let already = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            if manual {
                rt.manually_stopped.remove(quest_id);
            } else if rt.manually_stopped.contains(quest_id) {
                return true;
            }
            rt.queue.iter().any(|e| e.quest_id == quest_id)
        });
        if already {
            return;
        }

        if !quest.is_enrolled() {
            self.send_quest_enroll(
                quest_id,
                super::super::quest_menu::QuestSurface::QuestHome,
                cx,
            );
        }

        let initial_progress = stored_task_progress(&quest, &task.task_type);
        let entry = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            rt.next_token = rt.next_token.wrapping_add(1).max(1);
            let token = rt.next_token;
            let entry = AutoCompleteEntry {
                quest_id: quest.id.clone(),
                quest_name: normalize_quest_name(&quest.config.quest_name),
                task,
                status: EntryStatus::Queued,
                progress: initial_progress,
                token,
            };
            rt.queue.push(entry.clone());
            let ids: Vec<String> = rt.queue.iter().map(|e| e.quest_id.clone()).collect();
            persist_resume_queue(&ids);
            entry
        });

        crate::plugins::note(ID);
        self.questify_drain_queue(cx);
        let _ = entry;
        cx.notify();
    }

    /// Stops auto-complete for `quest_id` (sending a terminal heartbeat for active play/stream quests).
    pub(in crate::ui) fn questify_stop_auto_complete(
        &mut self,
        quest_id: &str,
        manual: bool,
        cx: &mut Context<Self>,
    ) {
        let removed = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            if manual {
                rt.manually_stopped.insert(quest_id.to_owned());
            }
            let pos = rt.queue.iter().position(|e| e.quest_id == quest_id);
            let entry = pos.map(|idx| rt.queue.remove(idx));
            if let Some(ref e) = entry
                && let Some(ref app_id) = e.task.app_id
            {
                rt.activity_in_flight.remove(app_id);
            }
            let ids: Vec<String> = rt.queue.iter().map(|e| e.quest_id.clone()).collect();
            persist_resume_queue(&ids);
            entry
        });
        if let Some(entry) = removed
            && entry.status == EntryStatus::Running
            && matches!(
                entry.task.kind,
                AutoCompleteKind::Play | AutoCompleteKind::Stream
            )
            && !auto_complete_blocked_in_run()
        {
            let stream_key =
                (entry.task.kind == AutoCompleteKind::Stream).then(|| self.questify_stream_key());
            let req = dc_state::quests::heartbeat_request_with_terminal(
                &entry.quest_id,
                stream_key.as_deref(),
                entry.task.app_id.as_deref(),
                true,
            );
            let _ = self.requests.send(super::super::quest_menu::to_net_request(
                format!("questify:heartbeat-stop:{}", entry.quest_id),
                req,
            ));
        }
        self.questify_drain_queue(cx);
        cx.notify();
    }

    fn questify_finish_entry_if_present(&mut self, quest_id: &str, cx: &mut Context<Self>) {
        let present =
            RUNTIME.with(|cell| cell.borrow().queue.iter().any(|e| e.quest_id == quest_id));
        if present {
            self.questify_stop_auto_complete(quest_id, false, cx);
        }
    }

    /// Clears all running and queued auto-complete entries.
    pub(in crate::ui) fn questify_clear_queue(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = RUNTIME.with(|cell| {
            cell.borrow()
                .queue
                .iter()
                .map(|e| e.quest_id.clone())
                .collect()
        });
        for id in ids {
            self.questify_stop_auto_complete(&id, true, cx);
        }
        cx.notify();
    }

    /// Queues all eligible quests for auto-complete (`Queue All Quests`).
    pub(in crate::ui) fn questify_queue_all_quests(&mut self, cx: &mut Context<Self>) {
        if auto_complete_blocked_in_run() {
            return;
        }
        let Some(settings) = current_ui() else {
            return;
        };
        let auto = current_auto();
        let ids = self.questify_queueable_ids(&settings, &auto);
        for id in ids {
            self.questify_start_auto_complete(&id, true, cx);
        }
    }

    fn questify_stream_key(&self) -> String {
        let uid = self
            .stores
            .current_user
            .as_ref()
            .map(|u| u.id.to_string())
            .unwrap_or_else(|| "0".to_owned());
        format!("call:{uid}:1")
    }

    fn questify_running_app_ids(&self) -> Vec<String> {
        self.detect
            .store
            .running_games()
            .iter()
            .filter_map(|g| g.id.clone())
            .collect()
    }

    /// Starts queued auto-complete entries according to sequential vs simultaneous mode.
    fn questify_drain_queue(&mut self, cx: &mut Context<Self>) {
        if auto_complete_blocked_in_run() {
            return;
        }
        let auto = current_auto();
        let to_start: Vec<AutoCompleteEntry> = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            let has_running = rt.queue.iter().any(|e| e.status == EntryStatus::Running);
            let mut started = Vec::new();
            for entry in &mut rt.queue {
                if entry.status != EntryStatus::Queued {
                    continue;
                }
                if !auto.simultaneously && (has_running || !started.is_empty()) {
                    break;
                }
                entry.status = EntryStatus::Running;
                started.push(entry.clone());
            }
            started
        });

        for entry in to_start {
            match entry.task.kind {
                AutoCompleteKind::Watch => {
                    self.questify_spawn_video_runner(entry, auto.clone(), cx)
                }
                AutoCompleteKind::Play | AutoCompleteKind::Stream => {
                    self.questify_spawn_heartbeat_runner(entry, cx)
                }
                AutoCompleteKind::Achievement => self.questify_run_activity_complete(entry, cx),
            }
        }
    }

    fn questify_spawn_video_runner(
        &mut self,
        entry: AutoCompleteEntry,
        auto: AutoCompleteSettings,
        cx: &mut Context<Self>,
    ) {
        let quest_id = entry.quest_id.clone();
        let token = entry.token;
        let task_type = entry.task.task_type.clone();
        let target_raw = entry.task.target_raw;
        let target_adjusted = entry.task.target_adjusted;
        let quicker = auto.complete_video_quicker;

        cx.spawn(async move |this, cx| {
            let mut progress = this
                .update(cx, |this, _| {
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    this.quests
                        .store
                        .quests
                        .iter()
                        .find(|q| q.id == quest_id)
                        .map(|q| video_initial_progress(q, &task_type, quicker, now_ms))
                        .unwrap_or(0.0)
                })
                .unwrap_or(0.0);

            let mut since_report = 7.0_f64;
            loop {
                let active_still = this
                    .update(cx, |this, cx| {
                        let still = RUNTIME.with(|cell| {
                            let mut rt = cell.borrow_mut();
                            if let Some(e) = rt
                                .queue
                                .iter_mut()
                                .find(|e| e.quest_id == quest_id && e.token == token)
                            {
                                e.progress = progress.min(target_adjusted);
                                true
                            } else {
                                false
                            }
                        });
                        if !still || auto_complete_blocked_in_run() {
                            return false;
                        }
                        let completed = this
                            .quests
                            .store
                            .quests
                            .iter()
                            .find(|q| q.id == quest_id)
                            .is_some_and(Quest::is_completed);
                        if completed {
                            this.questify_stop_auto_complete(&quest_id, false, cx);
                            return false;
                        }
                        if since_report >= 7.0 || progress >= target_adjusted {
                            since_report = 0.0;
                            let report_ts = progress.min(target_raw);
                            let req =
                                dc_state::quests::video_progress_request(&quest_id, report_ts);
                            let _ = this.requests.send(super::super::quest_menu::to_net_request(
                                format!("questify:video:{quest_id}"),
                                req,
                            ));
                        }
                        if progress >= target_adjusted {
                            this.questify_stop_auto_complete(&quest_id, false, cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !active_still {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                progress += 1.0;
                since_report += 1.0;
            }
        })
        .detach();
    }

    fn questify_spawn_heartbeat_runner(
        &mut self,
        entry: AutoCompleteEntry,
        cx: &mut Context<Self>,
    ) {
        let quest_id = entry.quest_id.clone();
        let token = entry.token;
        let kind = entry.task.kind;
        let task_type = entry.task.task_type.clone();
        let target = entry.task.target_adjusted;
        let app_id = entry.task.app_id.clone();

        cx.spawn(async move |this, cx| {
            let mut progress = this
                .update(cx, |this, _| {
                    this.quests
                        .store
                        .quests
                        .iter()
                        .find(|q| q.id == quest_id)
                        .map(|q| stored_task_progress(q, &task_type))
                        .unwrap_or(0.0)
                })
                .unwrap_or(0.0);

            let mut since_beat = 60.0_f64;
            loop {
                let keep_going = this
                    .update(cx, |this, cx| {
                        let still = RUNTIME.with(|cell| {
                            let mut rt = cell.borrow_mut();
                            if let Some(e) = rt
                                .queue
                                .iter_mut()
                                .find(|e| e.quest_id == quest_id && e.token == token)
                            {
                                e.progress = progress.min(target);
                                true
                            } else {
                                false
                            }
                        });
                        if !still || auto_complete_blocked_in_run() {
                            return false;
                        }
                        // Yield automatically if the user is actually playing the target game.
                        let running = this.questify_running_app_ids();
                        let running_refs: Vec<&str> = running.iter().map(String::as_str).collect();
                        if running_game_conflicts(&running_refs, app_id.as_deref()) {
                            this.questify_stop_auto_complete(&quest_id, false, cx);
                            return false;
                        }
                        let quest = this.quests.store.quests.iter().find(|q| q.id == quest_id);
                        if let Some(q) = quest {
                            let stored = stored_task_progress(q, &task_type);
                            if stored > progress {
                                progress = stored;
                            }
                            if q.is_completed() {
                                this.questify_stop_auto_complete(&quest_id, false, cx);
                                return false;
                            }
                        }
                        let finished = progress >= target;
                        if since_beat >= 60.0 || finished {
                            since_beat = 0.0;
                            let stream_key = (kind == AutoCompleteKind::Stream)
                                .then(|| this.questify_stream_key());
                            let req = dc_state::quests::heartbeat_request_with_terminal(
                                &quest_id,
                                stream_key.as_deref(),
                                app_id.as_deref(),
                                finished,
                            );
                            let _ = this.requests.send(super::super::quest_menu::to_net_request(
                                format!("questify:heartbeat:{quest_id}"),
                                req,
                            ));
                        }
                        if finished {
                            this.questify_stop_auto_complete(&quest_id, false, cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                progress += 1.0;
                since_beat += 1.0;
            }
        })
        .detach();
    }

    fn questify_run_activity_complete(&mut self, entry: AutoCompleteEntry, cx: &mut Context<Self>) {
        if auto_complete_blocked_in_run() {
            return;
        }
        let Some(app_id) = entry.task.app_id.clone() else {
            self.questify_stop_auto_complete(&entry.quest_id, false, cx);
            return;
        };
        let busy =
            RUNTIME.with(|cell| !cell.borrow_mut().activity_in_flight.insert(app_id.clone()));
        if busy {
            // Re-queue behind the in-flight request for the same application ID.
            RUNTIME.with(|cell| {
                if let Some(e) = cell
                    .borrow_mut()
                    .queue
                    .iter_mut()
                    .find(|e| e.quest_id == entry.quest_id && e.token == entry.token)
                {
                    e.status = EntryStatus::Queued;
                }
            });
            return;
        }
        let target = entry.task.target_adjusted.ceil().max(1.0) as u64;
        let _ = self
            .requests
            .send(crate::net::Request::QuestActivityComplete {
                key: format!("{ACTIVITY_RESULT_PREFIX}{}:{}", entry.quest_id, entry.token),
                quest_id: entry.quest_id,
                app_id,
                target,
            });
    }

    /// Handles the `Update::Fetched` answer for `Request::QuestActivityComplete`.
    pub(in crate::ui) fn questify_on_activity_result(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(rest) = key.strip_prefix(ACTIVITY_RESULT_PREFIX) else {
            return;
        };
        let quest_id = rest.split(':').next().unwrap_or_default().to_owned();
        let ok = body["ok"].as_bool().unwrap_or(false);
        let removed = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            let pos = rt.queue.iter().position(|e| e.quest_id == quest_id);
            let entry = pos.map(|idx| rt.queue.remove(idx));
            if let Some(ref e) = entry
                && let Some(ref app_id) = e.task.app_id
            {
                rt.activity_in_flight.remove(app_id);
            }
            let ids: Vec<String> = rt.queue.iter().map(|e| e.quest_id.clone()).collect();
            persist_resume_queue(&ids);
            entry
        });
        if !ok && !body["refused"].as_bool().unwrap_or(false) {
            let name = removed.as_ref().map_or("Quest", |e| e.quest_name.as_str());
            self.put_app_toast(
                format!("Activity auto-complete failed for {name}."),
                false,
                cx,
            );
        }
        self.questify_drain_queue(cx);
        cx.notify();
    }

    fn questify_maybe_resume_and_auto_process(
        &mut self,
        settings: &UiSettings,
        cx: &mut Context<Self>,
    ) {
        if auto_complete_blocked_in_run() {
            return;
        }
        let auto = current_auto();
        if !auto.allow_changing_dangerous_settings {
            return;
        }

        // 1. Resume interrupted queue once after startup (if enabled and < 1h old).
        let should_resume = RUNTIME.with(|cell| {
            let mut rt = cell.borrow_mut();
            if rt.resumed_once {
                false
            } else {
                rt.resumed_once = true;
                true
            }
        });
        if should_resume && auto.resume_interrupted {
            let now_ms = chrono::Utc::now().timestamp_millis();
            for id in load_resume_ids(now_ms) {
                self.questify_start_auto_complete(&id, false, cx);
            }
        }

        // 2. Auto-enroll / auto-complete newly fetched eligible quests.
        let (enroll_paused, auto_paused) = RUNTIME.with(|cell| {
            let rt = cell.borrow();
            (rt.auto_enroll_paused, rt.auto_complete_paused)
        });
        let run_complete = auto.auto_complete_quests && !auto_paused;
        let run_enroll = auto.auto_enroll_quests && !enroll_paused;
        if !run_complete && !run_enroll {
            return;
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let ignored = ignored_ids();
        let candidates: Vec<(String, bool, bool)> = self
            .quests
            .store
            .quests
            .iter()
            .filter(|q| !q.is_completed() && !q.is_claimed() && !q.is_expired(now_ms))
            .filter(|q| !ignored.iter().any(|id| id == &q.id))
            .filter(|q| settings.button_included_types.matches_quest(q))
            .map(|q| {
                (
                    q.id.clone(),
                    q.is_enrolled(),
                    resolve_auto_complete_task(q, &auto, now_ms).is_some(),
                )
            })
            .collect();

        for (quest_id, enrolled, completable) in candidates {
            if run_complete && completable {
                self.questify_start_auto_complete(&quest_id, false, cx);
            } else if run_enroll && !enrolled {
                self.send_quest_enroll(
                    &quest_id,
                    super::super::quest_menu::QuestSurface::QuestHome,
                    cx,
                );
            }
        }
    }

    /// Live progress override `(0..=100)` for a Quest currently running under Questify auto-complete.
    pub(in crate::ui) fn questify_tile_progress_override(&self, quest: &Quest) -> Option<u64> {
        if !active() {
            return None;
        }
        RUNTIME.with(|cell| {
            let rt = cell.borrow();
            let entry = rt.queue.iter().find(|e| e.quest_id == quest.id)?;
            if entry.task.target_adjusted <= 0.0 {
                return Some(0);
            }
            let pct = ((entry.progress / entry.task.target_adjusted) * 100.0)
                .floor()
                .clamp(0.0, 100.0) as u64;
            Some(pct)
        })
    }

    /// Live `(pct_int, subtitle)` override for the bottom-left Quest Bar while Questify is auto-completing.
    pub(in crate::ui) fn questify_bar_override(&self, quest: &Quest) -> Option<(u64, String)> {
        if !active() {
            return None;
        }
        RUNTIME.with(|cell| {
            let rt = cell.borrow();
            let idx = rt.queue.iter().position(|e| e.quest_id == quest.id)?;
            let entry = &rt.queue[idx];
            let pct = if entry.task.target_adjusted > 0.0 {
                ((entry.progress / entry.task.target_adjusted) * 100.0)
                    .floor()
                    .clamp(0.0, 100.0) as u64
            } else {
                0
            };
            let subtitle = match entry.status {
                EntryStatus::Running => {
                    if entry.task.kind == AutoCompleteKind::Achievement {
                        "Auto-completing Activity Quest...".to_owned()
                    } else {
                        let rem = (entry.task.target_adjusted - entry.progress).max(0.0);
                        format!("Auto-completing ({} remaining)", format_quest_time(rem))
                    }
                }
                EntryStatus::Queued => format!("Queued for auto-complete (#{})", idx + 1),
            };
            Some((pct, subtitle))
        })
    }

    /// Optional Questify auto-complete CTA button appended to a Quest Home tile's footer.
    pub(in crate::ui) fn questify_tile_auto_complete_cta(
        &self,
        quest: &Quest,
        now_ms: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let auto = current_auto();
        let resolved = resolve_auto_complete_task(quest, &auto, now_ms)?;
        let (state, progress, is_active) = RUNTIME.with(|cell| {
            let rt = cell.borrow();
            if let Some(pos) = rt.queue.iter().position(|e| e.quest_id == quest.id) {
                let entry = &rt.queue[pos];
                let state = match entry.status {
                    EntryStatus::Running => QuestCompletionState::Completing {
                        remaining_secs: (entry.task.target_adjusted - entry.progress).max(0.0),
                    },
                    EntryStatus::Queued => QuestCompletionState::Queued { position: pos + 1 },
                };
                (state, entry.progress, true)
            } else {
                let stored = stored_task_progress(quest, &resolved.task_type);
                let rem = (resolved.target_adjusted - stored).max(0.0);
                let state = if quest.is_enrolled() {
                    QuestCompletionState::Accepted {
                        remaining_secs: rem,
                    }
                } else {
                    QuestCompletionState::Unenrolled {
                        remaining_secs: rem,
                    }
                };
                (state, stored, false)
            }
        });
        let label = auto_complete_button_label(resolved.kind, state, progress);
        let qid = quest.id.clone();

        Some(
            div()
                .id(SharedString::from(format!(
                    "questify-auto-cta-{}",
                    quest.id
                )))
                .flex_1()
                .min_w(px(0.))
                .h(px(36.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(color(if is_active {
                    "--control-critical-primary-background-default"
                } else {
                    "--control-primary-background-default"
                }))
                .hover(|s| {
                    s.bg(color(if is_active {
                        "--control-critical-primary-background-hover"
                    } else {
                        "--control-primary-background-hover"
                    }))
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if is_active {
                        this.questify_stop_auto_complete(&qid, true, cx);
                    } else {
                        this.questify_start_auto_complete(&qid, true, cx);
                    }
                }))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-primary-text-default"))
                        .child(label),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_on_state_reads_defaults() {
        assert!(read_hide_in(&State::default()).is_none());
        assert!(read_ui_in(&State::default()).is_none());
        let mut st = State::default();
        st.set_enabled(ID, true);
        let ui = read_ui_in(&st).expect("enabled");
        assert_eq!(ui, UiSettings::default());
        st.set_value(ID, "disableOrbsAndQuestsBadges", &Value::Bool(true));
        let updated = read_hide_in(&st).expect("enabled");
        assert!(updated.hides_profile_badge("quest_completed"));
        assert!(updated.hides_profile_badge("orb_profile_badge"));
    }

    #[test]
    fn keyed_boolean_map_imports_quest_button_included_types() {
        let mut st = State::default();
        st.set_enabled(ID, true);
        st.set_value(
            ID,
            "questButtonIncludedTypes",
            &json!({ "WATCH_VIDEO": false, "4": true }),
        );
        let ui = read_ui_in(&st).expect("enabled");
        assert_eq!(
            ui.button_included_types.tasks.get("WATCH_VIDEO"),
            Some(&false)
        );
        assert_eq!(
            ui.button_included_types.tasks.get("PLAY_ON_DESKTOP"),
            Some(&true)
        );
        assert_eq!(ui.button_included_types.rewards.get(&4), Some(&true));
    }

    #[test]
    fn auto_complete_settings_default_all_off_and_import_keyed_map() {
        let mut st = State::default();
        st.set_enabled(ID, true);
        let auto = read_auto_in(&st).expect("enabled");
        assert_eq!(auto, AutoCompleteSettings::default());
        assert!(!auto.allow_changing_dangerous_settings);
        assert!(!auto.auto_enroll_quests);
        assert!(!auto.auto_complete_quests);
        assert!(auto.types.tasks.values().all(|enabled| !enabled));

        st.set_value(ID, "allowChangingDangerousSettings", &Value::Bool(true));
        st.set_value(
            ID,
            "autoCompleteQuestTypes",
            &json!({ "WATCH_VIDEO": true, "ACHIEVEMENT_IN_ACTIVITY": true }),
        );
        let updated = read_auto_in(&st).expect("enabled");
        assert!(updated.allow_changing_dangerous_settings);
        assert!(updated.types.is_enabled("WATCH_VIDEO"));
        assert!(updated.types.is_enabled("ACHIEVEMENT_IN_ACTIVITY"));
        assert!(!updated.types.is_enabled("PLAY_ON_DESKTOP"));
    }
}
