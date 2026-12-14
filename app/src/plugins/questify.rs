//! Questify (Equicord `src/equicordplugins/questify`, GPL-3.0-or-later):
//! pure decision helpers for hiding Quest surfaces, sorting/filtering, tile restyling,
//! server-rail button indicators, notifications, and auto-completion.

use chrono::{DateTime, Datelike, Timelike};
use dc_state::quests::{ClaimedQuest, Quest};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) const ID: &str = "Questify";

/// Profile badge ids hidden by `disableOrbsAndQuestsBadges`.
pub(crate) const QUEST_PROFILE_BADGE_IDS: &[&str] = &["quest_completed", "orb_profile_badge"];

/// Default status group order for Questify sort (`defaultQuestOrder`).
pub(crate) const DEFAULT_QUEST_ORDER: [QuestOrderStatus; 4] = [
    QuestOrderStatus::Unclaimed,
    QuestOrderStatus::Claimed,
    QuestOrderStatus::Ignored,
    QuestOrderStatus::Expired,
];

/// Minimum and maximum background auto-fetch intervals in seconds (30m..12h).
pub(crate) const MIN_AUTO_FETCH_SECS: u64 = 30 * 60;
pub(crate) const MAX_AUTO_FETCH_SECS: u64 = 12 * 60 * 60;

/// Slice 1 hide and declutter switches from Questify's `settings/store.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HideSettings {
    pub disable_quests_everything: bool,
    pub disable_relocation_notices: bool,
    pub disable_sponsored_banner: bool,
    pub disable_account_panel_promo: bool,
    pub disable_account_panel_quest_progress: bool,
    pub disable_orbs_and_quests_badges: bool,
}

impl Default for HideSettings {
    fn default() -> Self {
        Self {
            disable_quests_everything: false,
            disable_relocation_notices: true,
            disable_sponsored_banner: false,
            disable_account_panel_promo: true,
            disable_account_panel_quest_progress: false,
            disable_orbs_and_quests_badges: false,
        }
    }
}

impl HideSettings {
    /// Hides the Quests row in the Home (DMs) sidebar when everything is disabled.
    pub(crate) fn hides_home_quests_tab(self) -> bool {
        self.disable_quests_everything
    }

    /// Hides the Quests row in the Discover sidebar.
    pub(crate) fn hides_discovery_quests_tab(self) -> bool {
        self.disable_quests_everything || self.disable_relocation_notices
    }

    /// Hides the sponsored hero banner at the top of the Quests page.
    pub(crate) fn hides_sponsored_banner(self) -> bool {
        self.disable_quests_everything || self.disable_sponsored_banner
    }

    /// Blocks fetching Quest data from Discord when all Quest functionality is disabled.
    pub(crate) fn blocks_quest_fetch(self) -> bool {
        self.disable_quests_everything
    }

    /// Hides Quest & Orbs profile badges (`quest_completed`, `orb_profile_badge`).
    pub(crate) fn hides_profile_badge(self, badge_id: &str) -> bool {
        !self.disable_quests_everything
            && self.disable_orbs_and_quests_badges
            && QUEST_PROFILE_BADGE_IDS.contains(&badge_id)
    }

    /// Whether a quest card/bar may be shown above the account panel.
    /// `is_progress` is true for enrolled, active, or completed quests; false for unenrolled promos.
    pub(crate) fn allows_account_panel_quest(self, is_progress: bool) -> bool {
        if self.disable_quests_everything {
            return false;
        }
        if is_progress {
            !self.disable_account_panel_quest_progress
        } else {
            !self.disable_account_panel_promo
        }
    }

    /// Whether the entire account-panel Quest Bar is suppressed regardless of quest state.
    pub(crate) fn hides_entire_quest_bar(self) -> bool {
        self.disable_quests_everything
            || (self.disable_account_panel_promo && self.disable_account_panel_quest_progress)
    }
}

/// Quest status groups used by Questify sorting, filtering, and tile theming.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum QuestStatus {
    Unclaimed,
    Claimed,
    Ignored,
    Expired,
}

/// Configurable group status for `questOrder` and `hiddenQuestStatuses`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum QuestOrderStatus {
    Unclaimed,
    Claimed,
    Ignored,
    Expired,
}

impl QuestOrderStatus {
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::Unclaimed => "UNCLAIMED",
            Self::Claimed => "CLAIMED",
            Self::Ignored => "IGNORED",
            Self::Expired => "EXPIRED",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Unclaimed => "Unclaimed",
            Self::Claimed => "Claimed",
            Self::Ignored => "Ignored",
            Self::Expired => "Expired",
        }
    }

    pub(crate) fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "UNCLAIMED" => Some(Self::Unclaimed),
            "CLAIMED" => Some(Self::Claimed),
            "IGNORED" => Some(Self::Ignored),
            "EXPIRED" => Some(Self::Expired),
            _ => None,
        }
    }

    pub(crate) fn matches_status(self, status: QuestStatus) -> bool {
        matches!(
            (self, status),
            (Self::Unclaimed, QuestStatus::Unclaimed)
                | (Self::Claimed, QuestStatus::Claimed)
                | (Self::Ignored, QuestStatus::Ignored)
                | (Self::Expired, QuestStatus::Expired)
        )
    }
}

/// Subsort mode within a Quest status group (`QuestSubsort`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestSubsort {
    RecentAsc,
    RecentDesc,
    ExpiringAsc,
    ExpiringDesc,
    ClaimedAsc,
    ClaimedDesc,
}

impl QuestSubsort {
    pub(crate) fn parse(raw: &str, fallback: Self) -> Self {
        match raw.trim() {
            "Recent ASC" => Self::RecentAsc,
            "Recent DESC" => Self::RecentDesc,
            "Expiring ASC" => Self::ExpiringAsc,
            "Expiring DESC" => Self::ExpiringDesc,
            "Claimed ASC" => Self::ClaimedAsc,
            "Claimed DESC" => Self::ClaimedDesc,
            _ => fallback,
        }
    }
}

/// Display mode of the server-rail Quest button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestButtonDisplay {
    Always,
    Unclaimed,
    Never,
}

impl QuestButtonDisplay {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "unclaimed" => Self::Unclaimed,
            "never" => Self::Never,
            _ => Self::Always,
        }
    }
}

/// Indicator mode of the server-rail Quest button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestButtonIndicator {
    Pill,
    Badge,
    Both,
    None,
}

impl QuestButtonIndicator {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "pill" => Self::Pill,
            "badge" => Self::Badge,
            "none" => Self::None,
            _ => Self::Both,
        }
    }

    pub(crate) fn shows_pill(self) -> bool {
        matches!(self, Self::Pill | Self::Both)
    }

    pub(crate) fn shows_badge(self) -> bool {
        matches!(self, Self::Badge | Self::Both)
    }
}

/// Click action for left, middle, and right clicks on the server-rail Quest button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestButtonAction {
    OpenQuests,
    ContextMenu,
    PluginSettings,
    Nothing,
}

impl QuestButtonAction {
    pub(crate) fn parse(raw: &str, fallback: Self) -> Self {
        match raw {
            "open-quests" => Self::OpenQuests,
            "context-menu" => Self::ContextMenu,
            "plugin-settings" => Self::PluginSettings,
            "nothing" => Self::Nothing,
            _ => fallback,
        }
    }
}

/// Gradient mode for restyled Quest tiles (`QuestTileGradient`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestTileGradient {
    Intense,
    Default,
    Black,
    Hide,
}

impl QuestTileGradient {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "default" => Self::Default,
            "black" => Self::Black,
            "hide" => Self::Hide,
            _ => Self::Intense,
        }
    }
}

/// Simple RGB triple matching Questify's `utils/ui.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub(crate) fn from_decimal(color: u32) -> Self {
        Self {
            r: ((color >> 16) & 0xff) as u8,
            g: ((color >> 8) & 0xff) as u8,
            b: (color & 0xff) as u8,
        }
    }

    /// Parses `#RRGGBB`, `RRGGBB`, or a decimal integer string (`0..=16777215`).
    /// Returns `None` when empty or `"none"` / `"off"` (disables custom tint).
    pub(crate) fn parse_setting(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("off")
        {
            return None;
        }
        if let Some(hex) = trimmed.strip_prefix('#') {
            if hex.len() == 6 {
                let value = u32::from_str_radix(hex, 16).ok()?;
                return Some(Self::from_decimal(value));
            }
            return None;
        }
        if let Ok(decimal) = trimmed.parse::<u32>()
            && decimal <= 0x00ff_ffff
        {
            return Some(Self::from_decimal(decimal));
        }
        if trimmed.len() == 6
            && let Ok(value) = u32::from_str_radix(trimmed, 16)
        {
            return Some(Self::from_decimal(value));
        }
        None
    }

    pub(crate) fn to_rgba(self, alpha: u8) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (alpha as u32)
    }

    pub(crate) fn adjust(self, shift: i32) -> Self {
        let clamp = |c: u8| (c as i32 + shift).clamp(0, 255) as u8;
        Self {
            r: clamp(self.r),
            g: clamp(self.g),
            b: clamp(self.b),
        }
    }

    /// Relative luminance check matching Questify's `isDarkish(rgb, threshold)`.
    pub(crate) fn is_darkish(self, threshold: f32) -> bool {
        let lum = (0.299 * self.r as f32 + 0.587 * self.g as f32 + 0.114 * self.b as f32) / 255.0;
        lum < threshold
    }
}

/// Computed color palette for one restyled Quest tile (`getQuestTileStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TileTheme {
    pub base: Rgb,
    pub quest_name: Rgb,
    pub reward_title: Rgb,
    pub reward_description: Rgb,
    pub button_normal: Rgb,
    pub button_hover: Rgb,
    pub gradient: QuestTileGradient,
}

impl TileTheme {
    pub(crate) fn from_base(base: Rgb, gradient: QuestTileGradient) -> Self {
        let sign = if base.is_darkish(0.5) { 1 } else { -1 };
        Self {
            base,
            quest_name: base.adjust(200 * sign),
            reward_title: base.adjust(150 * sign),
            reward_description: base.adjust(100 * sign),
            button_normal: base.adjust(50 * sign),
            button_hover: base.adjust(75 * sign),
            gradient,
        }
    }
}

/// Filter table for `questButtonIncludedTypes` (reward types & task types).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IncludedTypes {
    pub tasks: HashMap<String, bool>,
    pub rewards: HashMap<u64, bool>,
}

impl Default for IncludedTypes {
    fn default() -> Self {
        let tasks = [
            "WATCH_VIDEO",
            "WATCH_VIDEO_ON_MOBILE",
            "ACHIEVEMENT_IN_ACTIVITY",
            "ACHIEVEMENT_IN_GAME",
            "PLAY_ACTIVITY",
            "PLAY_ON_DESKTOP",
            "PLAY_ON_DESKTOP_V2",
            "STREAM_ON_DESKTOP",
            "PLAY_ON_PLAYSTATION",
            "PLAY_ON_XBOX",
        ]
        .into_iter()
        .map(|k| (k.to_owned(), true))
        .collect();
        let rewards = (1..=5).map(|id| (id, true)).collect();
        Self { tasks, rewards }
    }
}

impl IncludedTypes {
    /// Parses the normalized `Kind::List` value `[{"type": "...", "enabled": bool}, ...]`.
    pub(crate) fn from_value(value: &Value) -> Self {
        let mut out = Self::default();
        let Some(items) = value.as_array() else {
            return out;
        };
        for item in items {
            let Some(kind) = item["type"].as_str() else {
                continue;
            };
            let enabled = item["enabled"].as_bool().unwrap_or(true);
            if let Ok(reward_id) = kind.parse::<u64>() {
                out.rewards.insert(reward_id, enabled);
            } else {
                out.tasks.insert(kind.to_owned(), enabled);
            }
        }
        out
    }

    /// Whether `quest` has at least one included reward type and at least one included task type.
    pub(crate) fn matches_quest(&self, quest: &Quest) -> bool {
        let reward_ok = if quest.config.reward_types.is_empty() {
            quest
                .config
                .rewards
                .iter()
                .any(|reward| self.rewards.get(&reward.kind).copied().unwrap_or(false))
        } else {
            quest
                .config
                .reward_types
                .iter()
                .any(|kind| self.rewards.get(kind).copied().unwrap_or(false))
        };
        let task_ok = if quest.config.tasks.is_empty() {
            quest
                .config
                .task_details
                .keys()
                .any(|kind| self.tasks.get(kind).copied().unwrap_or(false))
        } else {
            quest
                .config
                .tasks
                .iter()
                .any(|task| self.tasks.get(task).copied().unwrap_or(false))
        };
        reward_ok && task_ok
    }
}

/// Complete Slice 2 UI, sorting, notification, and tile-theming settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UiSettings {
    pub hide: HideSettings,
    pub prevent_video_quests_pausing: bool,
    pub button_display: QuestButtonDisplay,
    pub button_included_types: IncludedTypes,
    pub button_indicator: QuestButtonIndicator,
    pub button_badge_color: Rgb,
    pub button_left_action: QuestButtonAction,
    pub button_middle_action: QuestButtonAction,
    pub button_right_action: QuestButtonAction,
    pub notify_on_quest_complete: bool,
    pub quest_completed_alert_sound: Option<String>,
    pub quest_completed_alert_volume: u8,
    pub notify_on_new_quests: bool,
    pub new_quest_alert_sound: Option<String>,
    pub new_quest_alert_volume: u8,
    pub notify_on_new_excluded_quests: bool,
    pub new_excluded_quest_alert_sound: Option<String>,
    pub new_excluded_quest_alert_volume: u8,
    pub quest_fetch_interval_secs: u64,
    pub tile_unclaimed_color: Option<Rgb>,
    pub tile_claimed_color: Option<Rgb>,
    pub tile_ignored_color: Option<Rgb>,
    pub tile_expired_color: Option<Rgb>,
    pub tile_gradient: QuestTileGradient,
    pub tile_preload: bool,
    pub quest_order: Vec<QuestOrderStatus>,
    pub hidden_statuses: Vec<QuestOrderStatus>,
    pub unclaimed_subsort: QuestSubsort,
    pub claimed_subsort: QuestSubsort,
    pub ignored_subsort: QuestSubsort,
    pub expired_subsort: QuestSubsort,
    pub remember_sort: bool,
    pub remember_filters: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            hide: HideSettings::default(),
            prevent_video_quests_pausing: false,
            button_display: QuestButtonDisplay::Always,
            button_included_types: IncludedTypes::default(),
            button_indicator: QuestButtonIndicator::Both,
            button_badge_color: Rgb::from_decimal(2_842_239),
            button_left_action: QuestButtonAction::OpenQuests,
            button_middle_action: QuestButtonAction::PluginSettings,
            button_right_action: QuestButtonAction::ContextMenu,
            notify_on_quest_complete: true,
            quest_completed_alert_sound: Some("bop_message1".to_owned()),
            quest_completed_alert_volume: 100,
            notify_on_new_quests: true,
            new_quest_alert_sound: Some("discodo".to_owned()),
            new_quest_alert_volume: 100,
            notify_on_new_excluded_quests: false,
            new_excluded_quest_alert_sound: None,
            new_excluded_quest_alert_volume: 100,
            quest_fetch_interval_secs: 2700,
            tile_unclaimed_color: Some(Rgb::from_decimal(2_842_239)),
            tile_claimed_color: Some(Rgb::from_decimal(6_105_983)),
            tile_ignored_color: Some(Rgb::from_decimal(8_334_124)),
            tile_expired_color: Some(Rgb::from_decimal(2_368_553)),
            tile_gradient: QuestTileGradient::Intense,
            tile_preload: true,
            quest_order: DEFAULT_QUEST_ORDER.to_vec(),
            hidden_statuses: Vec::new(),
            unclaimed_subsort: QuestSubsort::ExpiringAsc,
            claimed_subsort: QuestSubsort::ClaimedDesc,
            ignored_subsort: QuestSubsort::RecentDesc,
            expired_subsort: QuestSubsort::ExpiringDesc,
            remember_sort: true,
            remember_filters: true,
        }
    }
}

impl UiSettings {
    /// Whether the server-rail Quest button should be rendered (`showQuestButton`).
    pub(crate) fn show_quest_button(&self, badge_count: usize, is_on_quests_page: bool) -> bool {
        if self.hide.disable_quests_everything {
            return false;
        }
        match self.button_display {
            QuestButtonDisplay::Never => false,
            QuestButtonDisplay::Always => true,
            QuestButtonDisplay::Unclaimed => badge_count > 0 || is_on_quests_page,
        }
    }

    /// Whether the Home button should stop highlighting while the Quests page is open (`disguiseHomeButton`).
    pub(crate) fn disguises_home_button(
        &self,
        badge_count: usize,
        is_on_quests_page: bool,
    ) -> bool {
        is_on_quests_page && self.show_quest_button(badge_count, is_on_quests_page)
    }

    /// Whether periodic background quest fetching is needed (`autoFetchCompatible`).
    pub(crate) fn should_auto_fetch(&self) -> bool {
        if self.hide.disable_quests_everything || self.quest_fetch_interval_secs == 0 {
            return false;
        }
        let notifications = self.notify_on_new_quests
            || self.notify_on_new_excluded_quests
            || self.new_quest_alert_sound.is_some()
            || self.new_excluded_quest_alert_sound.is_some();
        let button = match self.button_display {
            QuestButtonDisplay::Always => self.button_indicator != QuestButtonIndicator::None,
            QuestButtonDisplay::Unclaimed => true,
            QuestButtonDisplay::Never => false,
        };
        notifications || button
    }

    /// Background fetch interval clamped to 30 minutes .. 12 hours (`startAutoFetchingQuests`).
    pub(crate) fn clamped_fetch_interval_secs(&self) -> Option<u64> {
        if !self.should_auto_fetch() {
            return None;
        }
        Some(
            self.quest_fetch_interval_secs
                .clamp(MIN_AUTO_FETCH_SECS, MAX_AUTO_FETCH_SECS),
        )
    }

    /// Whether `status` is hidden by `hiddenQuestStatuses`.
    pub(crate) fn is_status_hidden(&self, status: QuestStatus) -> bool {
        !self.hide.disable_quests_everything
            && self
                .hidden_statuses
                .iter()
                .any(|hidden| hidden.matches_status(status))
    }

    /// Returns the custom tile theme for `quest` if tinting is enabled for its status.
    pub(crate) fn tile_theme(
        &self,
        quest: &Quest,
        ignored_ids: &[String],
        now_ms: i64,
    ) -> Option<TileTheme> {
        if self.hide.disable_quests_everything {
            return None;
        }
        let status = get_quest_status(quest, ignored_ids, now_ms, true);
        let base = match status {
            QuestStatus::Unclaimed => self.tile_unclaimed_color,
            QuestStatus::Claimed => self.tile_claimed_color,
            QuestStatus::Ignored => self.tile_ignored_color,
            QuestStatus::Expired => self.tile_expired_color,
        }?;
        Some(TileTheme::from_base(base, self.tile_gradient))
    }
}

/// Parses a comma-separated status list into a deduplicated valid order with all 4 statuses present.
pub(crate) fn parse_quest_order(raw: &str) -> Vec<QuestOrderStatus> {
    let mut out = Vec::with_capacity(4);
    for token in raw.split(',') {
        if let Some(status) = QuestOrderStatus::from_wire(token)
            && !out.contains(&status)
        {
            out.push(status);
        }
    }
    for status in DEFAULT_QUEST_ORDER {
        if !out.contains(&status) {
            out.push(status);
        }
    }
    out
}

pub(crate) fn format_quest_order(order: &[QuestOrderStatus]) -> String {
    order.iter().map(|s| s.wire()).collect::<Vec<_>>().join(",")
}

/// Parses a comma-separated list of hidden Quest statuses.
pub(crate) fn parse_hidden_statuses(raw: &str) -> Vec<QuestOrderStatus> {
    let mut out = Vec::new();
    for token in raw.split(',') {
        if let Some(status) = QuestOrderStatus::from_wire(token)
            && !out.contains(&status)
        {
            out.push(status);
        }
    }
    out
}

pub(crate) fn format_hidden_statuses(hidden: &[QuestOrderStatus]) -> String {
    hidden
        .iter()
        .map(|s| s.wire())
        .collect::<Vec<_>>()
        .join(",")
}

/// Swaps `status` one position earlier (`delta = -1`) or later (`delta = 1`) in `order`.
pub(crate) fn move_status_in_order(
    order: &[QuestOrderStatus],
    status: QuestOrderStatus,
    delta: isize,
) -> Vec<QuestOrderStatus> {
    let mut next = order.to_vec();
    let Some(pos) = next.iter().position(|s| *s == status) else {
        return next;
    };
    let target = (pos as isize + delta).clamp(0, (next.len().saturating_sub(1)) as isize) as usize;
    next.swap(pos, target);
    next
}

/// Toggles `status` in `hidden`.
pub(crate) fn toggle_hidden_status(
    hidden: &[QuestOrderStatus],
    status: QuestOrderStatus,
) -> Vec<QuestOrderStatus> {
    let mut next = hidden.to_vec();
    if let Some(pos) = next.iter().position(|s| *s == status) {
        next.remove(pos);
    } else {
        next.push(status);
    }
    next
}

/// Classifies a Quest into Claimed / Ignored / Unclaimed / Expired (`getQuestStatus`).
pub(crate) fn get_quest_status(
    quest: &Quest,
    ignored_ids: &[String],
    now_ms: i64,
    check_ignored: bool,
) -> QuestStatus {
    let completed = quest.is_completed();
    let claimed = quest.is_claimed();
    let expired = quest.is_expired(now_ms);
    let ignored = ignored_ids.iter().any(|id| id == &quest.id);

    if claimed {
        return QuestStatus::Claimed;
    }
    if check_ignored && ignored && (!expired || completed) {
        return QuestStatus::Ignored;
    }
    if completed || !expired {
        return QuestStatus::Unclaimed;
    }
    QuestStatus::Expired
}

fn timestamp_ms(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

fn compare_subsort(a: &Quest, b: &Quest, subsort: QuestSubsort) -> std::cmp::Ordering {
    match subsort {
        QuestSubsort::RecentAsc => {
            timestamp_ms(Some(&a.config.starts_at)).cmp(&timestamp_ms(Some(&b.config.starts_at)))
        }
        QuestSubsort::RecentDesc => {
            timestamp_ms(Some(&b.config.starts_at)).cmp(&timestamp_ms(Some(&a.config.starts_at)))
        }
        QuestSubsort::ExpiringAsc => {
            timestamp_ms(Some(&a.config.expires_at)).cmp(&timestamp_ms(Some(&b.config.expires_at)))
        }
        QuestSubsort::ExpiringDesc => {
            timestamp_ms(Some(&b.config.expires_at)).cmp(&timestamp_ms(Some(&a.config.expires_at)))
        }
        QuestSubsort::ClaimedAsc => {
            timestamp_ms(a.user_status.as_ref().and_then(|s| s.claimed_at.as_deref())).cmp(
                &timestamp_ms(b.user_status.as_ref().and_then(|s| s.claimed_at.as_deref())),
            )
        }
        QuestSubsort::ClaimedDesc => {
            timestamp_ms(b.user_status.as_ref().and_then(|s| s.claimed_at.as_deref())).cmp(
                &timestamp_ms(a.user_status.as_ref().and_then(|s| s.claimed_at.as_deref())),
            )
        }
    }
}

/// Applies Questify's status hiding, `hideNonAutoCompletableQuests`, and (when `apply_questify_sort` is true)
/// group + subsort ordering (`sortQuests`).
pub(crate) fn sort_quests<'a>(
    quests: &[&'a Quest],
    settings: &UiSettings,
    auto: &AutoCompleteSettings,
    ignored_ids: &[String],
    now_ms: i64,
    apply_questify_sort: bool,
) -> Vec<&'a Quest> {
    if settings.hide.disable_quests_everything {
        return quests.to_vec();
    }
    let filtered: Vec<&'a Quest> = quests
        .iter()
        .copied()
        .filter(|q| !settings.is_status_hidden(get_quest_status(q, ignored_ids, now_ms, true)))
        .filter(|q| !should_hide_non_auto_completable(q, auto, now_ms))
        .collect();
    if !apply_questify_sort {
        return filtered;
    }

    let mut unclaimed = Vec::new();
    let mut claimed = Vec::new();
    let mut ignored = Vec::new();
    let mut expired = Vec::new();
    for quest in filtered {
        match get_quest_status(quest, ignored_ids, now_ms, true) {
            QuestStatus::Unclaimed => unclaimed.push(quest),
            QuestStatus::Claimed => claimed.push(quest),
            QuestStatus::Ignored => ignored.push(quest),
            QuestStatus::Expired => expired.push(quest),
        }
    }

    // Completed but unclaimed Quests stay below incomplete unclaimed Quests (`sortQuests`).
    unclaimed.sort_by(|a, b| {
        a.is_completed()
            .cmp(&b.is_completed())
            .then_with(|| compare_subsort(a, b, settings.unclaimed_subsort))
    });
    claimed.sort_by(|a, b| compare_subsort(a, b, settings.claimed_subsort));
    ignored.sort_by(|a, b| compare_subsort(a, b, settings.ignored_subsort));
    expired.sort_by(|a, b| compare_subsort(a, b, settings.expired_subsort));

    let mut out =
        Vec::with_capacity(unclaimed.len() + claimed.len() + ignored.len() + expired.len());
    for status in &settings.quest_order {
        match status {
            QuestOrderStatus::Unclaimed => out.extend(unclaimed.iter().copied()),
            QuestOrderStatus::Claimed => out.extend(claimed.iter().copied()),
            QuestOrderStatus::Ignored => out.extend(ignored.iter().copied()),
            QuestOrderStatus::Expired => out.extend(expired.iter().copied()),
        }
    }
    out
}

/// Sorts the Claimed Quests tab list using `claimedSubsort`.
pub(crate) fn sort_claimed_quests<'a>(
    claimed: &[&'a ClaimedQuest],
    subsort: QuestSubsort,
) -> Vec<&'a ClaimedQuest> {
    let claimed_ts = |q: &ClaimedQuest| {
        timestamp_ms(q.user_status.as_ref().and_then(|s| s.claimed_at.as_deref()))
    };
    let mut out = claimed.to_vec();
    match subsort {
        QuestSubsort::ClaimedAsc => {
            out.sort_by_key(|q| claimed_ts(q));
        }
        QuestSubsort::ClaimedDesc => {
            out.sort_by_key(|q| std::cmp::Reverse(claimed_ts(q)));
        }
        QuestSubsort::RecentAsc => {
            out.sort_by(|a, b| a.id.cmp(&b.id));
        }
        QuestSubsort::RecentDesc => {
            out.sort_by(|a, b| b.id.cmp(&a.id));
        }
        QuestSubsort::ExpiringAsc => {
            out.sort_by_key(|q| claimed_ts(q));
        }
        QuestSubsort::ExpiringDesc => {
            out.sort_by_key(|q| std::cmp::Reverse(claimed_ts(q)));
        }
    }
    out
}

/// Counts unclaimed, unignored, unhidden Quests matching `questButtonIncludedTypes`.
pub(crate) fn count_included_unclaimed_quests(
    quests: &[Quest],
    ignored_ids: &[String],
    settings: &UiSettings,
    now_ms: i64,
) -> usize {
    if settings.hide.disable_quests_everything {
        return 0;
    }
    quests
        .iter()
        .filter(|quest| {
            let status = get_quest_status(quest, ignored_ids, now_ms, true);
            status == QuestStatus::Unclaimed
                && !settings.is_status_hidden(status)
                && settings.button_included_types.matches_quest(quest)
        })
        .count()
}

/// Filters `next_quests` to those absent from `prev_ids`, matching included types, not ignored, and not hidden.
pub(crate) fn find_new_included_quests<'a>(
    prev_ids: &HashSet<String>,
    next_quests: &'a [Quest],
    ignored_ids: &[String],
    settings: &UiSettings,
    now_ms: i64,
) -> Vec<&'a Quest> {
    if prev_ids.is_empty() || settings.hide.disable_quests_everything {
        return Vec::new();
    }
    next_quests
        .iter()
        .filter(|quest| {
            !prev_ids.contains(&quest.id)
                && !ignored_ids.iter().any(|id| id == &quest.id)
                && !settings.is_status_hidden(get_quest_status(quest, ignored_ids, now_ms, true))
                && settings.button_included_types.matches_quest(quest)
        })
        .collect()
}

/// Returns excluded quest IDs present in `next_excluded` that were absent from `prev_excluded`.
pub(crate) fn find_new_excluded_ids(
    prev_excluded: &HashSet<String>,
    next_excluded: &[String],
) -> Vec<String> {
    if prev_excluded.is_empty() {
        return Vec::new();
    }
    next_excluded
        .iter()
        .filter(|id| !prev_excluded.contains(*id))
        .cloned()
        .collect()
}

/// Normalizes a Quest's title for compact headers/notifications (`normalizeQuestName`).
pub(crate) fn normalize_quest_name(quest_name: &str) -> String {
    let upper = quest_name.trim().to_uppercase();
    upper
        .strip_suffix("QUEST")
        .map_or(upper.clone(), |prefix| prefix.trim().to_owned())
}

/// Formats an Orbs balance with thousands separators (`toLocaleString`).
pub(crate) fn format_orbs_balance(balance: u64) -> String {
    let digits = balance.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats `"Claim by M/D, H:MM AM/PM"` for completed, unclaimed Quest cards (`getQuestClaimDeadlineText`).
pub(crate) fn format_claim_deadline(quest: &Quest) -> Option<String> {
    if !quest.is_completed() || quest.is_claimed() {
        return None;
    }
    let raw = quest.config.rewards_expire_at.as_deref()?;
    let dt = DateTime::parse_from_rfc3339(raw).ok()?;
    let (pm, hour12) = dt.hour12();
    let suffix = if pm { "PM" } else { "AM" };
    Some(format!(
        "Claim by {}/{}, {}:{:02} {}",
        dt.month(),
        dt.day(),
        hour12,
        dt.minute(),
        suffix
    ))
}

/// Notification title and body for newly detected quests (`getQuestNotificationText`).
pub(crate) fn new_quests_notification_text(quests: &[&Quest]) -> Option<(String, String)> {
    let first = quests.first()?;
    if quests.len() == 1 {
        let name = normalize_quest_name(&first.config.quest_name);
        Some((
            "New Quest Detected!".to_owned(),
            format!("The {name} Quest is now available."),
        ))
    } else {
        Some((
            "New Quests Detected!".to_owned(),
            format!("{} new Quests are now available.", quests.len()),
        ))
    }
}

/// Notification title and body for newly detected excluded quest IDs.
pub(crate) fn new_excluded_notification_text(ids: &[String]) -> Option<(String, String)> {
    let first = ids.first()?;
    if ids.len() == 1 {
        Some((
            "New Excluded Quest Detected!".to_owned(),
            format!("An excluded Quest was detected. ID: {first}"),
        ))
    } else {
        Some((
            "New Excluded Quests Detected!".to_owned(),
            format!("{} new excluded Quests were detected.", ids.len()),
        ))
    }
}

/// Notification title and body when a Quest completes (`notifyQuestCompletion`).
pub(crate) fn completed_quest_notification_text(quest_name: &str) -> (String, String) {
    let name = normalize_quest_name(quest_name);
    (
        "Quest Completed!".to_owned(),
        format!("The {name} Quest has completed."),
    )
}

/// Progress leeway Discord grants for Video Quests (`videoQuestLeeway` in `utils/completion.ts`).
pub(crate) const VIDEO_QUEST_LEEWAY_SECS: f64 = 24.0;
/// Persisted interrupted auto-complete queue expiry (1 hour, `resumeExpiryMs`).
pub(crate) const RESUME_EXPIRY_MS: i64 = 60 * 60 * 1000;

pub(crate) const AUTO_COMPLETE_TASK_TYPES: &[&str] = &[
    "WATCH_VIDEO",
    "WATCH_VIDEO_ON_MOBILE",
    "ACHIEVEMENT_IN_ACTIVITY",
    "PLAY_ACTIVITY",
    "PLAY_ON_DESKTOP",
    "STREAM_ON_DESKTOP",
    "PLAY_ON_PLAYSTATION",
    "PLAY_ON_XBOX",
];

/// Enabled auto-complete task types (`autoCompleteQuestTypes`), all `false` by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AutoCompleteTypes {
    pub tasks: BTreeMap<String, bool>,
}

impl Default for AutoCompleteTypes {
    fn default() -> Self {
        let mut tasks = BTreeMap::new();
        for key in AUTO_COMPLETE_TASK_TYPES {
            tasks.insert((*key).to_owned(), false);
        }
        Self { tasks }
    }
}

impl AutoCompleteTypes {
    pub(crate) fn from_value(value: &Value) -> Self {
        let mut out = Self::default();
        if let Some(arr) = value.as_array() {
            for item in arr {
                let Some(key) = item["type"].as_str() else {
                    continue;
                };
                if out.tasks.contains_key(key) {
                    out.tasks
                        .insert(key.to_owned(), item["enabled"].as_bool().unwrap_or(false));
                }
            }
        } else if let Some(map) = value.as_object() {
            for (key, val) in map {
                if out.tasks.contains_key(key.as_str()) {
                    out.tasks
                        .insert(key.clone(), val.as_bool().unwrap_or(false));
                }
            }
        }
        out
    }

    pub(crate) fn is_enabled(&self, task_type: &str) -> bool {
        self.tasks.get(task_type).copied().unwrap_or(false)
    }
}

/// All Slice 3 auto-complete & automation settings (every switch defaults to `false`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AutoCompleteSettings {
    pub allow_changing_dangerous_settings: bool,
    pub types: AutoCompleteTypes,
    pub auto_enroll_quests: bool,
    pub auto_complete_quests: bool,
    pub simultaneously: bool,
    pub resume_interrupted: bool,
    pub make_mobile_video_desktop_compatible: bool,
    pub complete_video_quicker: bool,
    pub hide_non_auto_completable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoCompleteKind {
    Watch,
    Play,
    Stream,
    Achievement,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedAutoCompleteTask {
    pub kind: AutoCompleteKind,
    pub task_type: String,
    pub target_raw: f64,
    pub target_adjusted: f64,
    pub app_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum QuestCompletionState {
    Completing { remaining_secs: f64 },
    Queued { position: usize },
    Accepted { remaining_secs: f64 },
    Unenrolled { remaining_secs: f64 },
}

/// Resolves the best enabled auto-complete task for `quest`, or `None` if auto-complete is disabled/ineligible.
pub(crate) fn resolve_auto_complete_task(
    quest: &Quest,
    settings: &AutoCompleteSettings,
    now_ms: i64,
) -> Option<ResolvedAutoCompleteTask> {
    if !settings.allow_changing_dangerous_settings {
        return None;
    }
    if quest.is_completed() || quest.is_claimed() || quest.is_expired(now_ms) {
        return None;
    }
    // Multi-task AND quests require completing every task; Questify does not auto-complete them.
    if quest.config.task_details.len() > 1
        && quest
            .config
            .task_join_operator
            .as_deref()
            .is_some_and(|op| op.eq_ignore_ascii_case("and"))
    {
        return None;
    }

    for task_type in AUTO_COMPLETE_TASK_TYPES {
        if !settings.types.is_enabled(task_type) {
            continue;
        }
        let Some(task) = quest.config.task_details.get(*task_type) else {
            continue;
        };
        if task.target <= 0.0 {
            continue;
        }
        let kind = match *task_type {
            "WATCH_VIDEO" | "WATCH_VIDEO_ON_MOBILE" => AutoCompleteKind::Watch,
            "ACHIEVEMENT_IN_ACTIVITY" => AutoCompleteKind::Achievement,
            "STREAM_ON_DESKTOP" => AutoCompleteKind::Stream,
            _ => AutoCompleteKind::Play,
        };
        let app_id = task
            .applications
            .first()
            .cloned()
            .or_else(|| quest.config.application_id.clone());
        if matches!(kind, AutoCompleteKind::Achievement)
            && app_id.as_deref().is_none_or(|id| {
                !(17..=22).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit())
            })
        {
            continue;
        }
        let target_raw = task.target;
        let target_adjusted = if kind == AutoCompleteKind::Watch && settings.complete_video_quicker
        {
            (target_raw - VIDEO_QUEST_LEEWAY_SECS).max(1.0)
        } else {
            target_raw
        };
        return Some(ResolvedAutoCompleteTask {
            kind,
            task_type: (*task_type).to_owned(),
            target_raw,
            target_adjusted,
            app_id,
        });
    }
    None
}

/// True when `hideNonAutoCompletableQuests` should hide `quest` from Quest Home.
pub(crate) fn should_hide_non_auto_completable(
    quest: &Quest,
    settings: &AutoCompleteSettings,
    now_ms: i64,
) -> bool {
    if !settings.allow_changing_dangerous_settings || !settings.hide_non_auto_completable {
        return false;
    }
    if quest.is_completed() || quest.is_claimed() || quest.is_expired(now_ms) {
        return false;
    }
    resolve_auto_complete_task(quest, settings, now_ms).is_none()
}

/// True when a mobile-only Video Quest should be treated as desktop-compatible.
pub(crate) fn is_mobile_video_desktop_compatible(
    quest: &Quest,
    settings: &AutoCompleteSettings,
) -> bool {
    settings.allow_changing_dangerous_settings
        && settings.make_mobile_video_desktop_compatible
        && quest.config.tasks.contains("WATCH_VIDEO_ON_MOBILE")
        && !quest.config.tasks.contains("WATCH_VIDEO")
}

/// Stored progress for a specific task type on `quest`.
pub(crate) fn stored_task_progress(quest: &Quest, task_type: &str) -> f64 {
    quest
        .user_status
        .as_ref()
        .and_then(|s| s.progress.get(task_type))
        .map(|p| p.value.max(0.0))
        .unwrap_or(0.0)
}

/// Initial playback progress for a Video Quest auto-complete run.
pub(crate) fn video_initial_progress(
    quest: &Quest,
    task_type: &str,
    quicker: bool,
    now_ms: i64,
) -> f64 {
    let stored = stored_task_progress(quest, task_type);
    if !quicker {
        return stored;
    }
    let elapsed_secs = quest
        .user_status
        .as_ref()
        .and_then(|s| s.enrolled_at.as_deref())
        .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| ((now_ms - dt.timestamp_millis()) as f64 / 1000.0).max(1.0))
        .unwrap_or(0.0);
    stored.max(elapsed_secs)
}

/// Formats seconds as `M:SS` or `H:MM:SS` (`formatQuestTime` in `utils/completion.ts`).
pub(crate) fn format_quest_time(seconds: f64) -> String {
    let total = seconds.max(0.0).ceil() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

/// Label for the Questify auto-complete CTA button (`getQuestCompletionState` / `getQuestButtonText`).
pub(crate) fn auto_complete_button_label(
    kind: AutoCompleteKind,
    state: QuestCompletionState,
    progress_secs: f64,
) -> String {
    match state {
        QuestCompletionState::Completing { remaining_secs } => {
            if kind == AutoCompleteKind::Achievement {
                "Completing...".to_owned()
            } else {
                format!("Completing ({})", format_quest_time(remaining_secs))
            }
        }
        QuestCompletionState::Queued { position } => format!("Queued (#{position})"),
        QuestCompletionState::Accepted { remaining_secs } => {
            if kind == AutoCompleteKind::Achievement {
                "Complete Now".to_owned()
            } else if progress_secs > 0.5 {
                format!("Resume ({})", format_quest_time(remaining_secs))
            } else {
                format!("Complete ({})", format_quest_time(remaining_secs))
            }
        }
        QuestCompletionState::Unenrolled { remaining_secs } => {
            if kind == AutoCompleteKind::Achievement {
                "Accept & Complete".to_owned()
            } else {
                format!("Complete ({})", format_quest_time(remaining_secs))
            }
        }
    }
}

/// Filters persisted resume IDs to those saved within `RESUME_EXPIRY_MS` (1 hour).
pub(crate) fn valid_resume_ids(
    saved_timestamp_ms: i64,
    ids: &[String],
    now_ms: i64,
) -> Vec<String> {
    if now_ms.saturating_sub(saved_timestamp_ms) > RESUME_EXPIRY_MS
        || saved_timestamp_ms > now_ms + 60_000
    {
        return Vec::new();
    }
    ids.to_vec()
}

/// True when any running game matches `app_id` (so play/stream auto-complete yields to the real game).
pub(crate) fn running_game_conflicts(running_app_ids: &[&str], task_app_id: Option<&str>) -> bool {
    let Some(app_id) = task_app_id.filter(|s| !s.is_empty()) else {
        return false;
    };
    running_app_ids.contains(&app_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::quests::{QuestConfig, UserStatus, reward, task};

    fn sample_quest(
        id: &str,
        name: &str,
        starts_at: &str,
        expires_at: &str,
        completed_at: Option<&str>,
        claimed_at: Option<&str>,
    ) -> Quest {
        let mut tasks = std::collections::BTreeSet::new();
        tasks.insert(task::WATCH_VIDEO.to_owned());
        Quest {
            id: id.to_owned(),
            preview: false,
            config: QuestConfig {
                quest_name: name.to_owned(),
                starts_at: starts_at.to_owned(),
                expires_at: expires_at.to_owned(),
                rewards_expire_at: Some("2027-03-15T14:30:00Z".to_owned()),
                tasks,
                reward_types: vec![reward::VIRTUAL_CURRENCY],
                ..QuestConfig::default()
            },
            user_status: Some(UserStatus {
                quest_id: id.to_owned(),
                enrolled_at: Some("2026-11-01T00:00:00Z".to_owned()),
                completed_at: completed_at.map(str::to_owned),
                claimed_at: claimed_at.map(str::to_owned),
                ..UserStatus::default()
            }),
            ..Quest::default()
        }
    }

    #[test]
    fn defaults_match_original_plugin() {
        let hide = HideSettings::default();
        assert!(!hide.hides_home_quests_tab());
        assert!(hide.hides_discovery_quests_tab());
        assert!(!hide.hides_sponsored_banner());
        assert!(!hide.blocks_quest_fetch());
        assert!(!hide.hides_profile_badge("quest_completed"));
        assert!(!hide.hides_profile_badge("orb_profile_badge"));
        assert!(!hide.allows_account_panel_quest(false));
        assert!(hide.allows_account_panel_quest(true));
        assert!(!hide.hides_entire_quest_bar());
    }

    #[test]
    fn disable_quests_everything_hides_all_quest_surfaces() {
        let hide = HideSettings {
            disable_quests_everything: true,
            ..HideSettings::default()
        };
        assert!(hide.hides_home_quests_tab());
        assert!(hide.hides_discovery_quests_tab());
        assert!(hide.hides_sponsored_banner());
        assert!(hide.blocks_quest_fetch());
        assert!(hide.hides_entire_quest_bar());
        assert!(!hide.allows_account_panel_quest(false));
        assert!(!hide.allows_account_panel_quest(true));
        assert!(!hide.hides_profile_badge("quest_completed"));
    }

    #[test]
    fn badges_switch_filters_only_quest_and_orb_badges() {
        let hide = HideSettings {
            disable_orbs_and_quests_badges: true,
            ..HideSettings::default()
        };
        assert!(hide.hides_profile_badge("quest_completed"));
        assert!(hide.hides_profile_badge("orb_profile_badge"));
        assert!(!hide.hides_profile_badge("premium"));
        assert!(!hide.hides_profile_badge("hypesquad_house_1"));
    }

    #[test]
    fn account_panel_switches_control_promo_and_progress_independently() {
        let promo_only = HideSettings {
            disable_account_panel_promo: false,
            disable_account_panel_quest_progress: true,
            ..HideSettings::default()
        };
        assert!(promo_only.allows_account_panel_quest(false));
        assert!(!promo_only.allows_account_panel_quest(true));
        assert!(!promo_only.hides_entire_quest_bar());

        let both = HideSettings {
            disable_account_panel_promo: true,
            disable_account_panel_quest_progress: true,
            ..HideSettings::default()
        };
        assert!(!both.allows_account_panel_quest(false));
        assert!(!both.allows_account_panel_quest(true));
        assert!(both.hides_entire_quest_bar());
    }

    #[test]
    fn sort_quests_groups_statuses_and_places_completed_unclaimed_after_incomplete() {
        let now_ms = DateTime::parse_from_rfc3339("2026-11-15T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let q_incomplete_soon = sample_quest(
            "1",
            "Soon Quest",
            "2026-11-01T00:00:00Z",
            "2026-11-20T00:00:00Z",
            None,
            None,
        );
        let q_incomplete_later = sample_quest(
            "2",
            "Later Quest",
            "2026-11-02T00:00:00Z",
            "2026-11-30T00:00:00Z",
            None,
            None,
        );
        let q_completed_unclaimed = sample_quest(
            "3",
            "Done Quest",
            "2026-11-03T00:00:00Z",
            "2026-11-16T00:00:00Z",
            Some("2026-11-10T00:00:00Z"),
            None,
        );
        let q_claimed = sample_quest(
            "4",
            "Claimed",
            "2026-11-01T00:00:00Z",
            "2026-11-25T00:00:00Z",
            Some("2026-11-05T00:00:00Z"),
            Some("2026-11-06T00:00:00Z"),
        );
        let q_ignored = sample_quest(
            "5",
            "Ignored",
            "2026-11-01T00:00:00Z",
            "2026-11-25T00:00:00Z",
            None,
            None,
        );
        let q_expired = sample_quest(
            "6",
            "Expired",
            "2026-10-01T00:00:00Z",
            "2026-10-15T00:00:00Z",
            None,
            None,
        );
        let all = [
            &q_expired,
            &q_ignored,
            &q_claimed,
            &q_completed_unclaimed,
            &q_incomplete_later,
            &q_incomplete_soon,
        ];
        let ignored_ids = vec!["5".to_owned()];
        let settings = UiSettings::default();
        let ordered: Vec<&str> = sort_quests(
            &all,
            &settings,
            &AutoCompleteSettings::default(),
            &ignored_ids,
            now_ms,
            true,
        )
        .into_iter()
        .map(|q| q.id.as_str())
        .collect();
        assert_eq!(ordered, ["1", "2", "3", "4", "5", "6"]);

        let mut hidden = settings.clone();
        hidden.hidden_statuses = vec![QuestOrderStatus::Expired, QuestOrderStatus::Ignored];
        let filtered: Vec<&str> = sort_quests(
            &all,
            &hidden,
            &AutoCompleteSettings::default(),
            &ignored_ids,
            now_ms,
            true,
        )
        .into_iter()
        .map(|q| q.id.as_str())
        .collect();
        assert_eq!(filtered, ["1", "2", "3", "4"]);
    }

    #[test]
    fn rgb_theme_and_formatting_helpers_match_original() {
        assert_eq!(
            Rgb::parse_setting("#2B5E7F"),
            Some(Rgb::from_decimal(2_842_239))
        );
        assert_eq!(
            Rgb::parse_setting("2842239"),
            Some(Rgb::from_decimal(2_842_239))
        );
        assert_eq!(Rgb::parse_setting(""), None);
        assert!(Rgb::from_decimal(2_842_239).is_darkish(0.5));
        assert!(!Rgb::from_decimal(0xF0F0F0).is_darkish(0.5));
        let theme = TileTheme::from_base(Rgb::from_decimal(2_842_239), QuestTileGradient::Intense);
        assert_eq!(theme.quest_name.r, 243);
        assert_eq!(format_orbs_balance(0), "0");
        assert_eq!(format_orbs_balance(999), "999");
        assert_eq!(format_orbs_balance(1250), "1,250");
        assert_eq!(format_orbs_balance(1_234_567), "1,234,567");
        assert_eq!(normalize_quest_name("Starfall Quest"), "STARFALL");
        assert_eq!(normalize_quest_name("Orbs Intro"), "ORBS INTRO");
    }

    #[test]
    fn claim_deadline_shows_only_for_completed_unclaimed_quests() {
        let incomplete = sample_quest(
            "1",
            "A",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            None,
            None,
        );
        let completed = sample_quest(
            "2",
            "B",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            Some("2026-11-10T00:00:00Z"),
            None,
        );
        let claimed = sample_quest(
            "3",
            "C",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            Some("2026-11-10T00:00:00Z"),
            Some("2026-11-11T00:00:00Z"),
        );
        assert_eq!(format_claim_deadline(&incomplete), None);
        assert_eq!(
            format_claim_deadline(&completed).as_deref(),
            Some("Claim by 3/15, 2:30 PM")
        );
        assert_eq!(format_claim_deadline(&claimed), None);
    }

    #[test]
    fn button_visibility_relevancy_and_order_mutations_work() {
        let now_ms = DateTime::parse_from_rfc3339("2026-11-15T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let q = sample_quest(
            "10",
            "Watch",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            None,
            None,
        );
        let mut settings = UiSettings::default();
        assert_eq!(
            count_included_unclaimed_quests(std::slice::from_ref(&q), &[], &settings, now_ms),
            1
        );
        assert_eq!(
            count_included_unclaimed_quests(
                std::slice::from_ref(&q),
                &["10".to_owned()],
                &settings,
                now_ms
            ),
            0
        );
        settings
            .button_included_types
            .tasks
            .insert("WATCH_VIDEO".to_owned(), false);
        assert_eq!(
            count_included_unclaimed_quests(&[q], &[], &settings, now_ms),
            0
        );

        settings.button_display = QuestButtonDisplay::Unclaimed;
        assert!(!settings.show_quest_button(0, false));
        assert!(settings.show_quest_button(1, false));
        assert!(settings.show_quest_button(0, true));

        let order = parse_quest_order("CLAIMED,UNCLAIMED");
        assert_eq!(
            order,
            vec![
                QuestOrderStatus::Claimed,
                QuestOrderStatus::Unclaimed,
                QuestOrderStatus::Ignored,
                QuestOrderStatus::Expired
            ]
        );
        let moved = move_status_in_order(&order, QuestOrderStatus::Unclaimed, -1);
        assert_eq!(moved[0], QuestOrderStatus::Unclaimed);
        assert_eq!(moved[1], QuestOrderStatus::Claimed);
        assert_eq!(
            toggle_hidden_status(&[], QuestOrderStatus::Expired),
            vec![QuestOrderStatus::Expired]
        );
    }

    #[test]
    fn auto_complete_is_off_by_default_and_resolves_tasks_correctly() {
        let now_ms = DateTime::parse_from_rfc3339("2026-11-15T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let mut quest = sample_quest(
            "100",
            "Video Quest",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            None,
            None,
        );
        quest.config.task_details.insert(
            "WATCH_VIDEO".to_owned(),
            dc_state::quests::QuestTask {
                kind: "WATCH_VIDEO".to_owned(),
                target: 90.0,
                ..Default::default()
            },
        );
        let mut auto = AutoCompleteSettings::default();
        assert!(resolve_auto_complete_task(&quest, &auto, now_ms).is_none());

        auto.allow_changing_dangerous_settings = true;
        // Still none until task type is explicitly enabled
        assert!(resolve_auto_complete_task(&quest, &auto, now_ms).is_none());

        auto.types.tasks.insert("WATCH_VIDEO".to_owned(), true);
        let resolved = resolve_auto_complete_task(&quest, &auto, now_ms).expect("video task");
        assert_eq!(resolved.kind, AutoCompleteKind::Watch);
        assert_eq!(resolved.target_raw, 90.0);
        assert_eq!(resolved.target_adjusted, 90.0);

        auto.complete_video_quicker = true;
        let quicker = resolve_auto_complete_task(&quest, &auto, now_ms).expect("quicker");
        assert_eq!(quicker.target_adjusted, 66.0);

        // Multi-task AND quests must be refused
        quest.config.task_details.insert(
            "PLAY_ON_DESKTOP".to_owned(),
            dc_state::quests::QuestTask {
                kind: "PLAY_ON_DESKTOP".to_owned(),
                target: 900.0,
                ..Default::default()
            },
        );
        quest.config.task_join_operator = Some("and".to_owned());
        assert!(resolve_auto_complete_task(&quest, &auto, now_ms).is_none());
        quest.config.task_join_operator = Some("or".to_owned());
        assert!(resolve_auto_complete_task(&quest, &auto, now_ms).is_some());
    }

    #[test]
    fn activity_achievement_requires_valid_app_snowflake_and_labels_format_cleanly() {
        let now_ms = DateTime::parse_from_rfc3339("2026-11-15T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let mut quest = sample_quest(
            "200",
            "Activity Quest",
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            None,
            None,
        );
        quest.config.tasks.clear();
        quest
            .config
            .tasks
            .insert("ACHIEVEMENT_IN_ACTIVITY".to_owned());
        quest.config.task_details.insert(
            "ACHIEVEMENT_IN_ACTIVITY".to_owned(),
            dc_state::quests::QuestTask {
                kind: "ACHIEVEMENT_IN_ACTIVITY".to_owned(),
                target: 5.0,
                applications: vec!["not-valid".to_owned()],
                ..Default::default()
            },
        );
        let mut auto = AutoCompleteSettings {
            allow_changing_dangerous_settings: true,
            ..Default::default()
        };
        auto.types
            .tasks
            .insert("ACHIEVEMENT_IN_ACTIVITY".to_owned(), true);
        assert!(resolve_auto_complete_task(&quest, &auto, now_ms).is_none());

        quest
            .config
            .task_details
            .get_mut("ACHIEVEMENT_IN_ACTIVITY")
            .unwrap()
            .applications = vec!["123456789012345678".to_owned()];
        let resolved = resolve_auto_complete_task(&quest, &auto, now_ms).expect("activity");
        assert_eq!(resolved.kind, AutoCompleteKind::Achievement);
        assert_eq!(resolved.app_id.as_deref(), Some("123456789012345678"));

        assert_eq!(format_quest_time(90.0), "1:30");
        assert_eq!(format_quest_time(3661.0), "1:01:01");
        assert_eq!(
            auto_complete_button_label(
                AutoCompleteKind::Watch,
                QuestCompletionState::Completing {
                    remaining_secs: 45.0
                },
                15.0,
            ),
            "Completing (0:45)"
        );
        assert_eq!(
            auto_complete_button_label(
                AutoCompleteKind::Achievement,
                QuestCompletionState::Accepted {
                    remaining_secs: 0.0
                },
                0.0,
            ),
            "Complete Now"
        );
        assert_eq!(
            auto_complete_button_label(
                AutoCompleteKind::Play,
                QuestCompletionState::Queued { position: 2 },
                0.0,
            ),
            "Queued (#2)"
        );
        assert_eq!(
            valid_resume_ids(now_ms - 1000, &["1".to_owned()], now_ms),
            vec!["1".to_owned()]
        );
        assert!(
            valid_resume_ids(now_ms - RESUME_EXPIRY_MS - 1, &["1".to_owned()], now_ms).is_empty()
        );
        assert!(running_game_conflicts(
            &["123456789012345678"],
            Some("123456789012345678")
        ));
        assert!(!running_game_conflicts(
            &["999"],
            Some("123456789012345678")
        ));
    }
}
