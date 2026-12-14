//! Checkpoint 2026 full-screen interactive year-in-review overlay, guild-rail entrypoint,
//! coachmark popouts, account popout item, and shared chat card renderer.
//!
//! Server-driven visibility and auto-expiry match official Discord build 688956 (`142617`, `193408`,
//! `338803`, `407905`, `719718`, `796104`, `817379`, `878358`, `103254`):
//! - Guild rail button + coachmark: `2026-11-checkpoint-intro` variant 1 AND `BUILD_A_BEAR_INTRO` (875) undismissed.
//! - Account popout item + launcher: `2026-09-build-a-bear` variant 1.
//! - Avatar relaunch coachmark: `BUILD_A_BEAR_RELAUNCH_COACHMARK` (913) after closing Checkpoint post-intro dismiss.
//! - Chat share cards: `2026-09-build-a-bear-cards` variant 1 (or any V2026 component type 20).

use super::checkpoint_data::{
    self as data, AURAS, BASES, COACHMARK_GRAPHIC_KEY, COACHMARK_GRAPHIC_URL, DISMISS_INTRO,
    DISMISS_RELAUNCH, EXP_CARDS, EXP_INTRO, EXP_MAIN, FACES, HATS, OUTFITS, Rarity, SHOES,
    TraitOption, WEARABLES, cp_fmt, cp_str, palette_for_id, palette_id_for_base,
    wearable_behind_body,
};
use super::motion;
use super::tooltip::{Body, Tip};
use super::{Root, color, icon};
use crate::net::Request;
use gpui::{
    AnyElement, BoxShadow, Context, DispatchPhase, FontWeight, HitboxBehavior, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, SharedString, canvas,
    deferred, div, fill, hsla, img, linear_color_stop, linear_gradient, point, prelude::*, px,
    rgba, size,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const CYAN_PRIMARY: u32 = 0x34e2f1ff;
const CYAN_DARK: u32 = 0x1482a7ff;
const CHECKPOINT_WHITE: u32 = 0xdfdfdfff;
const LAB_PANEL_BG: u32 = 0x071519e6;
const LAB_TILE_BG: u32 = 0x0c1e24ee;

/// Official Checkpoint 2026 audio CDN URLs (`103254`).
const BGM_URL: &str =
    "https://cdn.discordapp.com/assets/content/d271231f4934992caed169c11586a1da060d37b5fd8804b56666b547f03836bd.mp3";
const SFX_NEXT_URL: &str =
    "https://cdn.discordapp.com/assets/content/aada5b40828140b41a56df82e81783cd43fd60e30ac1eb3c9f93a087b95dcf03.mp3";
const SFX_TO_LAB_URL: &str =
    "https://cdn.discordapp.com/assets/content/04536b9e5b26d0b6e85116ce546b7d5ba97da31e7de7a1e02da262bcd5249bb0.mp3";
const SFX_CLICK_URL: &str =
    "https://cdn.discordapp.com/assets/content/82d771ff521a99ea8e26239d2f2e48ae847e39575bc5bce396739b430b8a6fda.mp3";
const SFX_SAVE_URL: &str =
    "https://cdn.discordapp.com/assets/content/7ff087600e0a6a745646ef51b33c7e4b77ae940e4d6335769c630c356cb8c378.mp3";
const GAMETIME_ART_KEY: &str = "checkpoint:gametime-art";
const GAMETIME_ART_URL: &str =
    "https://cdn.discordapp.com/assets/content/312abde9b19fcf85150d507de3f33096992506459b895ab3ea8d92c8f1e04a28.png";

pub(crate) const KEY_GET: &str = "checkpoint:get";
pub(crate) const KEY_COMPLETE: &str = "checkpoint:complete";
pub(crate) const KEY_RESET: &str = "checkpoint:reset";
pub(crate) const KEY_SHARE: &str = "checkpoint:share";
pub(crate) const KEY_SIDEKICK_DM_CHANNEL: &str = "checkpoint:sidekick-dm-channel";
pub(crate) const KEY_SIDEKICK_DM_SEND: &str = "checkpoint:sidekick-dm-send";

/// Ordered Checkpoint 2026 slides matching official 2-step rhythm (`201779.gr`):
/// Full-screen animated stat reveal -> sleek 2-column Customization Lab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CheckpointSlide {
    #[default]
    Home,
    VoiceStats,
    VoiceFace,
    MessagesStats,
    MessagesOutfit,
    ServersStats,
    TopServerStats,
    ServersHeadwear,
    EmojiStats,
    EmojiShoes,
    GamesStats,
    GamesWearable,
    GameTimeStats,
    GameTimeAura,
    Squad,
    Character,
    Summary,
    Share,
}

impl CheckpointSlide {
    pub(crate) const ALL: [Self; 18] = [
        Self::Home,
        Self::VoiceStats,
        Self::VoiceFace,
        Self::MessagesStats,
        Self::MessagesOutfit,
        Self::ServersStats,
        Self::TopServerStats,
        Self::ServersHeadwear,
        Self::EmojiStats,
        Self::EmojiShoes,
        Self::GamesStats,
        Self::GamesWearable,
        Self::GameTimeStats,
        Self::GameTimeAura,
        Self::Squad,
        Self::Character,
        Self::Summary,
        Self::Share,
    ];

    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    pub(crate) fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    pub(crate) fn prev(self) -> Option<Self> {
        self.index()
            .checked_sub(1)
            .and_then(|i| Self::ALL.get(i).copied())
    }

    pub(crate) fn is_lab(self) -> bool {
        matches!(
            self,
            Self::VoiceFace
                | Self::MessagesOutfit
                | Self::ServersHeadwear
                | Self::EmojiShoes
                | Self::GamesWearable
                | Self::GameTimeAura
                | Self::Character
        )
    }
}

/// Shareable card format (`675970.Q`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CheckpointCardType {
    #[default]
    Default = 0,
    CharacterOnly = 1,
    StatsOnly = 2,
}

impl CheckpointCardType {
    pub(crate) fn wire(self) -> u64 {
        self as u64
    }
}

/// Customization category tabs (`503235.v7`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TraitTab {
    #[default]
    Base,
    OutfitColor,
    Face,
    Outfit,
    Hat,
    Shoes,
    Wearable,
    Aura,
}

impl TraitTab {
    fn label_key(self) -> &'static str {
        match self {
            Self::Base => "bbQzr1",
            Self::OutfitColor => "Yzaoit",
            Self::Face => "QQsnUi",
            Self::Outfit => "R4kQz6",
            Self::Hat => "ZUGgI7",
            Self::Shoes => "Yt3O/L",
            Self::Wearable => "KrhX/b",
            Self::Aura => "35nXwl",
        }
    }

    fn earned_suffix(self) -> &'static str {
        let tr = data::is_turkish();
        match self {
            Self::Base => if tr { "Kazanılan Orijinal:" } else { "Bases Earned:" },
            Self::OutfitColor => if tr { "Kazanılan Renkler:" } else { "Colorways Earned:" },
            Self::Face => if tr { "Kazanılan İfadeler:" } else { "Expressions Earned:" },
            Self::Outfit => if tr { "Kazanılan Kıyafetler:" } else { "Outfits Earned:" },
            Self::Hat => if tr { "Kazanılan Başlıklar:" } else { "Headwear Earned:" },
            Self::Shoes => if tr { "Kazanılan Ayakkabılar:" } else { "Shoes Earned:" },
            Self::Wearable => if tr { "Kazanılan Giyilebilir Öğeler:" } else { "Wearables Earned:" },
            Self::Aura => if tr { "Kazanılan Auralar:" } else { "Auras Earned:" },
        }
    }
}

/// Numeric character traits sent to `POST /checkpoint/complete` (`817379.XI`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CheckpointTraits {
    pub base: u32,
    pub face: u32,
    pub outfit: u32,
    pub hat: u32,
    pub shoes: u32,
    pub wearable: u32,
    pub aura: u32,
}

impl Default for CheckpointTraits {
    fn default() -> Self {
        Self {
            base: 1,
            face: 1,
            outfit: 0,
            hat: 0,
            shoes: 0,
            wearable: 0,
            aura: 0,
        }
    }
}

impl CheckpointTraits {
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        if !v.is_object() {
            return None;
        }
        Some(Self {
            base: v["base"].as_u64().unwrap_or(1) as u32,
            face: v["face"].as_u64().unwrap_or(1) as u32,
            outfit: v["outfit"].as_u64().unwrap_or(0) as u32,
            hat: v["hat"].as_u64().unwrap_or(0) as u32,
            shoes: v["shoes"].as_u64().unwrap_or(0) as u32,
            wearable: v["wearable"].as_u64().unwrap_or(0) as u32,
            aura: v["aura"].as_u64().unwrap_or(0) as u32,
        })
    }

    pub(crate) fn to_json(self) -> Value {
        json!({
            "base": self.base,
            "shoes": self.shoes,
            "outfit": self.outfit,
            "face": self.face,
            "hat": self.hat,
            "wearable": self.wearable,
            "aura": self.aura,
        })
    }

    pub(crate) fn selected_for(&self, tab: TraitTab) -> u32 {
        match tab {
            TraitTab::Base => self.base,
            TraitTab::Face => self.face,
            TraitTab::Outfit => outfit_group_of(self.outfit),
            TraitTab::OutfitColor => self.outfit,
            TraitTab::Hat => self.hat,
            TraitTab::Shoes => self.shoes,
            TraitTab::Wearable => self.wearable,
            TraitTab::Aura => self.aura,
        }
    }

    pub(crate) fn set_for(&mut self, tab: TraitTab, id: u32) {
        match tab {
            TraitTab::Base => self.base = id,
            TraitTab::Face => self.face = id,
            TraitTab::Outfit | TraitTab::OutfitColor => self.outfit = id,
            TraitTab::Hat => self.hat = id,
            TraitTab::Shoes => self.shoes = id,
            TraitTab::Wearable => self.wearable = id,
            TraitTab::Aura => self.aura = id,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GuildStatEntry {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub messages: u64,
    pub voice_minutes: u64,
    pub days_interacted: u64,
    pub days_percentile: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EmojiStatEntry {
    pub id: Option<String>,
    pub name: String,
    pub animated: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GameStatEntry {
    pub id: String,
    pub name: String,
    pub icon_hash: Option<String>,
    pub cover_hash: Option<String>,
    pub sessions: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PersonEntry {
    pub id: String,
    pub username: String,
    pub global_name: Option<String>,
    pub avatar: Option<String>,
}

impl PersonEntry {
    pub(crate) fn display_name(&self) -> &str {
        self.global_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.username)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SidekickStat {
    pub user: PersonEntry,
    pub messages: u64,
    pub voice_minutes: u64,
}

/// Parsed user + global stats from `GET /checkpoint` (`407905`).
#[derive(Clone, Debug, Default)]
pub(crate) struct CheckpointStats {
    pub username: String,
    pub has_personal: bool,
    pub voice_minutes: u64,
    pub voice_percentile: Option<f64>,
    pub messages_sent: u64,
    pub messages_percentile: Option<f64>,
    pub guilds: Vec<GuildStatEntry>,
    pub emojis_sent: u64,
    pub emojis_percentile: Option<f64>,
    pub emojis: Vec<EmojiStatEntry>,
    pub games_played: u64,
    pub games_percentile: Option<f64>,
    pub games: Vec<GameStatEntry>,
    pub days_played: u64,
    pub days_played_percentile: Option<f64>,
    pub sidekick: Option<SidekickStat>,
    pub squad: Vec<PersonEntry>,
    pub global_peak_hour_utc: Option<u64>,
    pub global_words_sent: u64,
    pub global_emojis_sent: u64,
    pub global_users_played_every_day: u64,
}

impl CheckpointStats {
    pub(crate) fn from_response(body: &Value, username: String) -> Self {
        let mut out = Self {
            username,
            ..Self::default()
        };
        let stats = &body["stats"];
        if stats.is_object() {
            out.has_personal = true;
            out.voice_minutes = stats["voice"]["total_voice_minutes"]
                .as_f64()
                .map(|v| v.round().max(0.0) as u64)
                .unwrap_or(0);
            out.voice_percentile = stats["voice"]["total_voice_minutes_percentile"].as_f64();
            out.messages_sent = stats["messages"]["num_messages_sent"]
                .as_f64()
                .map(|v| v.round().max(0.0) as u64)
                .unwrap_or(0);
            out.messages_percentile = stats["messages"]["num_messages_sent_percentile"].as_f64();
            if let Some(arr) = stats["guilds"]["guilds"].as_array() {
                for g in arr {
                    let guild = &g["guild"];
                    out.guilds.push(GuildStatEntry {
                        id: guild["id"].as_str().unwrap_or_default().to_owned(),
                        name: guild["name"].as_str().unwrap_or_default().to_owned(),
                        icon: guild["icon"].as_str().map(str::to_owned),
                        messages: g["num_messages_sent"].as_f64().unwrap_or(0.0).round() as u64,
                        voice_minutes: g["num_voice_minutes"].as_f64().unwrap_or(0.0).round() as u64,
                        days_interacted: g["num_days_interacted"]
                            .as_f64()
                            .unwrap_or(0.0)
                            .round() as u64,
                        days_percentile: g["num_days_interacted_percentile"].as_f64(),
                    });
                }
            }
            out.emojis_sent = stats["emojis"]["num_emojis_sent"]
                .as_f64()
                .map(|v| v.round().max(0.0) as u64)
                .unwrap_or(0);
            out.emojis_percentile = stats["emojis"]["num_emojis_sent_percentile"].as_f64();
            if let Some(arr) = stats["emojis"]["emojis"].as_array() {
                for e in arr {
                    out.emojis.push(EmojiStatEntry {
                        id: e["id"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
                        name: e["name"].as_str().unwrap_or_default().to_owned(),
                        animated: e["animated"].as_bool().unwrap_or(false),
                    });
                }
            }
            out.games_played = stats["games"]["total_games_played"]
                .as_f64()
                .map(|v| v.round().max(0.0) as u64)
                .unwrap_or(0);
            out.games_percentile = stats["games"]["total_games_played_percentile"].as_f64();
            out.days_played = stats["games"]["total_days_played"]
                .as_f64()
                .map(|v| v.round().max(0.0) as u64)
                .unwrap_or(0);
            out.days_played_percentile = stats["games"]["total_days_played_percentile"].as_f64();
            if let Some(arr) = stats["games"]["games"].as_array() {
                for g in arr {
                    let game = &g["game"];
                    out.games.push(GameStatEntry {
                        id: game["id"].as_str().unwrap_or_default().to_owned(),
                        name: game["name"].as_str().unwrap_or_default().to_owned(),
                        icon_hash: game["icon_hash"].as_str().map(str::to_owned),
                        cover_hash: game["cover_image_hash"].as_str().map(str::to_owned),
                        sessions: g["num_sessions"].as_u64().unwrap_or(0),
                    });
                }
            }
            if stats["sidekick"].is_object() && stats["sidekick"]["user"].is_object() {
                let u = &stats["sidekick"]["user"];
                out.sidekick = Some(SidekickStat {
                    user: parse_person(u),
                    messages: stats["sidekick"]["num_messages_sent"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .round() as u64,
                    voice_minutes: stats["sidekick"]["num_voice_minutes"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .round() as u64,
                });
            }
            if let Some(arr) = stats["users"].as_array() {
                for entry in arr {
                    let u = if entry["user"].is_object() {
                        &entry["user"]
                    } else {
                        entry
                    };
                    if u["id"].is_string() {
                        out.squad.push(parse_person(u));
                    }
                }
            }
        }
        let global = &body["global_stats"];
        if global.is_object() {
            out.global_peak_hour_utc = global["voice"]["peak_hour_utc"].as_u64();
            out.global_words_sent = global["messages"]["num_words_sent"].as_u64().unwrap_or(0);
            out.global_emojis_sent = global["emojis"]["num_emojis_sent"].as_u64().unwrap_or(0);
            out.global_users_played_every_day = global["games"]["num_users_played_every_day"]
                .as_u64()
                .unwrap_or(0);
        }
        out
    }

    pub(crate) fn percentile_for_tab(&self, tab: TraitTab) -> Option<f64> {
        if !self.has_personal {
            return None;
        }
        match tab {
            TraitTab::Face => self.voice_percentile,
            TraitTab::Outfit | TraitTab::OutfitColor => self.messages_percentile,
            TraitTab::Hat => self.guilds.first().and_then(|g| g.days_percentile),
            TraitTab::Shoes => self.emojis_percentile,
            TraitTab::Wearable => self.games_percentile,
            TraitTab::Aura => self.days_played_percentile,
            TraitTab::Base => None,
        }
    }
}

fn parse_person(u: &Value) -> PersonEntry {
    PersonEntry {
        id: u["id"].as_str().unwrap_or_default().to_owned(),
        username: u["username"].as_str().unwrap_or_default().to_owned(),
        global_name: u["global_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        avatar: u["avatar"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    }
}

/// Top percent (`407905.bD`): returns `Some(1..=50)` when `percentile >= 50`.
pub(crate) fn top_percent(percentile: Option<f64>) -> Option<u32> {
    let p = percentile?;
    if p < 50.0 {
        None
    } else {
        Some((100.0 - p).ceil().max(1.0) as u32)
    }
}

/// Active state for Checkpoint 2026 (`Checkpoint2026Store`, module 719718 + `103254`).
pub(crate) struct CheckpointState {
    pub slide: CheckpointSlide,
    pub muted: bool,
    pub volume: f32,
    pub volume_slider_open: bool,
    pub loading: bool,
    pub fetch_failed: bool,
    pub saving: bool,
    pub has_nitro: bool,
    pub card_type: CheckpointCardType,
    pub active_finalize_tab: TraitTab,
    pub hovered_trait_id: Option<u32>,
    pub active_emoji_idx: usize,
    pub stats: CheckpointStats,
    pub traits: CheckpointTraits,
    pub saved_character: Option<CheckpointTraits>,
    pub sidekick_dm_sent: bool,
    pub sidekick_dm_sending: bool,
    pub share_target_channel: Option<dc_state::Id>,
    pub share_forwarded: bool,
    pub share_sending: bool,
    pub opened_at: Instant,
    pub slide_entered_at: Instant,
    pub trait_changed_at: Instant,
    pub bgm_handle: Option<dc_voice::sound::Handle>,
    pub _anim_task: Option<gpui::Task<()>>,
}

impl Default for CheckpointState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            slide: CheckpointSlide::Home,
            muted: false,
            volume: 0.45,
            volume_slider_open: false,
            loading: false,
            fetch_failed: false,
            saving: false,
            has_nitro: false,
            card_type: CheckpointCardType::Default,
            active_finalize_tab: TraitTab::Base,
            hovered_trait_id: None,
            active_emoji_idx: 0,
            stats: CheckpointStats::default(),
            traits: CheckpointTraits::default(),
            saved_character: None,
            sidekick_dm_sent: false,
            sidekick_dm_sending: false,
            share_target_channel: None,
            share_forwarded: false,
            share_sending: false,
            opened_at: now,
            slide_entered_at: now,
            trait_changed_at: now,
            bgm_handle: None,
            _anim_task: None,
        }
    }
}

impl CheckpointState {
    fn effective_gain(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume.clamp(0.0, 1.0) }
    }

    fn sync_bgm_gain(&self) {
        if let Some(h) = &self.bgm_handle {
            h.set_live_gain(self.effective_gain());
        }
    }

    fn play_sfx(&self, name: &str, url: &str) {
        let g = self.effective_gain();
        if g > 0.01 {
            let _ = crate::sounds::play_external_cached(name, url, (g * 0.85).clamp(0.05, 1.0));
        }
    }

    fn set_slide(&mut self, next: CheckpointSlide) {
        if self.slide == next {
            return;
        }
        let to_lab = next.is_lab();
        self.slide = next;
        self.hovered_trait_id = None;
        self.slide_entered_at = Instant::now();
        if to_lab {
            self.play_sfx("cp26-to-lab", SFX_TO_LAB_URL);
        } else {
            self.play_sfx("cp26-next", SFX_NEXT_URL);
        }
    }

    /// Ease-out cubic progress `0.0..=1.0` for animated count-up numbers (650 ms).
    fn count_progress(&self) -> f32 {
        let t = (self.slide_entered_at.elapsed().as_secs_f32() / 0.65).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// Smooth slide entrance fade `0.0..=1.0` (260 ms).
    fn enter_progress(&self) -> f32 {
        let t = (self.slide_entered_at.elapsed().as_secs_f32() / 0.26).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(2)
    }

    /// Beam-in glow pulse `0.0..=1.0` when equipping a trait (240 ms).
    fn trait_pulse(&self) -> f32 {
        let elapsed = self.trait_changed_at.elapsed().as_secs_f32();
        if elapsed >= 0.24 {
            0.0
        } else {
            1.0 - (elapsed / 0.24)
        }
    }

    /// Continuous smooth levitation offset in pixels (`-6..+6`).
    fn float_offset_y(&self) -> f32 {
        (self.opened_at.elapsed().as_secs_f32() * 2.1).sin() * 6.0
    }
}

fn outfit_group_of(id: u32) -> u32 {
    OUTFITS
        .iter()
        .find(|o| o.id == id)
        .map(|o| o.outfit_group)
        .unwrap_or(id)
}

fn options_for_tab(tab: TraitTab, current_outfit: u32) -> Vec<&'static TraitOption> {
    match tab {
        TraitTab::Base => BASES.iter().collect(),
        TraitTab::Face => FACES.iter().collect(),
        TraitTab::Outfit => OUTFITS.iter().filter(|o| o.id == o.outfit_group).collect(),
        TraitTab::OutfitColor => {
            let group = outfit_group_of(current_outfit);
            if group == 0 {
                Vec::new()
            } else {
                OUTFITS.iter().filter(|o| o.outfit_group == group).collect()
            }
        }
        TraitTab::Hat => HATS.iter().collect(),
        TraitTab::Shoes => SHOES.iter().collect(),
        TraitTab::Wearable => WEARABLES.iter().collect(),
        TraitTab::Aura => AURAS.iter().collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionStatus {
    Unlocked,
    Locked,
    NitroLocked,
}

fn option_status(
    tab: TraitTab,
    opt: &TraitOption,
    stats: &CheckpointStats,
    has_nitro: bool,
    saved: Option<&CheckpointTraits>,
) -> OptionStatus {
    if let Some(s) = saved
        && s.selected_for(tab) == opt.id
    {
        return OptionStatus::Unlocked;
    }
    let Some(rarity) = opt.rarity else {
        return OptionStatus::Unlocked;
    };
    match rarity {
        Rarity::Default => OptionStatus::Unlocked,
        Rarity::Nitro => {
            if has_nitro {
                OptionStatus::Unlocked
            } else {
                OptionStatus::NitroLocked
            }
        }
        _ => {
            let min_p = rarity.min_percentile().unwrap_or(0.0);
            match stats.percentile_for_tab(tab) {
                Some(p) if p >= min_p => OptionStatus::Unlocked,
                _ => OptionStatus::Locked,
            }
        }
    }
}

fn unlock_description(tab: TraitTab, opt: &TraitOption, status: OptionStatus) -> String {
    if opt.id == 0 {
        return match tab {
            TraitTab::Outfit => cp_str("kcAWvo").to_owned(),
            TraitTab::Hat => cp_str("RYvRmE").to_owned(),
            TraitTab::Shoes => cp_str("KHsJlD").to_owned(),
            TraitTab::Wearable => cp_str("lbzScK").to_owned(),
            TraitTab::Aura => cp_str("mRPtBV").to_owned(),
            _ => String::new(),
        };
    }
    let Some(rarity) = opt.rarity else {
        return cp_str("4aaADG").to_owned();
    };
    match rarity {
        Rarity::Default => cp_str("4aaADG").to_owned(),
        Rarity::Nitro => {
            if status == OptionStatus::NitroLocked {
                cp_str("vic5bB").to_owned()
            } else {
                cp_str("sQ1bDT").to_owned()
            }
        }
        Rarity::Common => {
            let key = match (tab, status == OptionStatus::Locked) {
                (TraitTab::Face, false) => "mmlFSp",
                (TraitTab::Face, true) => "Yi9yiQ",
                (TraitTab::Outfit | TraitTab::OutfitColor, false) => "7ycqkx",
                (TraitTab::Outfit | TraitTab::OutfitColor, true) => "Wpd6ol",
                (TraitTab::Hat, false) => "TTkbUY",
                (TraitTab::Hat, true) => "5+8d3J",
                (TraitTab::Shoes, false) => "vX6Vdt",
                (TraitTab::Shoes, true) => "cyJktg",
                (TraitTab::Wearable, false) => "ZHs2bR",
                (TraitTab::Wearable, true) => "2tBPVn",
                (TraitTab::Aura, false) => "m9gYwn",
                (TraitTab::Aura, true) => "uT5tyB",
                _ => "4aaADG",
            };
            cp_str(key).to_owned()
        }
        Rarity::Rare | Rarity::Epic | Rarity::Ultra => {
            let pct = match rarity {
                Rarity::Rare => "30",
                Rarity::Epic => "20",
                _ => "5",
            };
            let key = match (tab, status == OptionStatus::Locked) {
                (TraitTab::Face, false) => "PNMVaH",
                (TraitTab::Face, true) => "ZHmprE",
                (TraitTab::Outfit | TraitTab::OutfitColor, false) => "stpl+C",
                (TraitTab::Outfit | TraitTab::OutfitColor, true) => "tU2fxW",
                (TraitTab::Hat, false) => "2UDofx",
                (TraitTab::Hat, true) => "X9NBcv",
                (TraitTab::Shoes, false) => "cbssIC",
                (TraitTab::Shoes, true) => "Yjz+5u",
                (TraitTab::Wearable, false) => "yoZxcn",
                (TraitTab::Wearable, true) => "HPCBcH",
                (TraitTab::Aura, false) => "mCmdPk",
                (TraitTab::Aura, true) => "5Mc39J",
                _ => "4aaADG",
            };
            cp_fmt(key, &[("percent", pct)])
        }
    }
}

fn layer_url_for(list: &[TraitOption], id: u32) -> Option<&'static str> {
    list.iter()
        .find(|o| o.id == id)
        .map(|o| o.layer_url)
        .filter(|u| !u.is_empty())
}

fn layer_key(kind: &str, id: u32) -> String {
    format!("cp-layer:{kind}:{id}")
}

fn thumb_key(kind: &str, id: u32) -> String {
    format!("cp-thumb:{kind}:{id}")
}

fn tab_kind(tab: TraitTab) -> &'static str {
    match tab {
        TraitTab::Base => "base",
        TraitTab::Face => "face",
        TraitTab::Outfit | TraitTab::OutfitColor => "outfit",
        TraitTab::Hat => "hat",
        TraitTab::Shoes => "shoes",
        TraitTab::Wearable => "wearable",
        TraitTab::Aura => "aura",
    }
}

/// Ordered `(image_key, url)` layers for a Checkpoint 2026 character (`377529.Vi` / `377529.u4`).
pub(crate) fn character_layers(traits: &CheckpointTraits) -> Vec<(String, &'static str)> {
    let mut order: Vec<(&str, u32, &[TraitOption])> = if wearable_behind_body(traits.wearable) {
        vec![
            ("wearable", traits.wearable, WEARABLES),
            ("base", traits.base, BASES),
            ("outfit", traits.outfit, OUTFITS),
            ("shoes", traits.shoes, SHOES),
            ("face", traits.face, FACES),
            ("hat", traits.hat, HATS),
            ("aura", traits.aura, AURAS),
        ]
    } else {
        vec![
            ("base", traits.base, BASES),
            ("outfit", traits.outfit, OUTFITS),
            ("shoes", traits.shoes, SHOES),
            ("wearable", traits.wearable, WEARABLES),
            ("face", traits.face, FACES),
            ("hat", traits.hat, HATS),
            ("aura", traits.aura, AURAS),
        ]
    };
    let mut out = Vec::with_capacity(order.len());
    for (kind, id, table) in order.drain(..) {
        if let Some(url) = layer_url_for(table, id) {
            out.push((layer_key(kind, id), url));
        }
    }
    out
}

/// Module 796104 (`GET /checkpoint`).
pub(crate) fn fetch_checkpoint_request() -> Request {
    Request::Rest {
        key: Some(KEY_GET.to_owned()),
        method: reqwest::Method::GET,
        route: "/checkpoint".to_owned(),
        body: None,
    }
}

/// Module 796104 (`POST /checkpoint/complete`).
pub(crate) fn complete_checkpoint_request(traits: &CheckpointTraits) -> Request {
    Request::Rest {
        key: Some(KEY_COMPLETE.to_owned()),
        method: reqwest::Method::POST,
        route: "/checkpoint/complete".to_owned(),
        body: Some(traits.to_json()),
    }
}

/// Module 796104 (`DELETE /checkpoint/reset`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn reset_checkpoint_request() -> Request {
    Request::Rest {
        key: Some(KEY_RESET.to_owned()),
        method: reqwest::Method::DELETE,
        route: "/checkpoint/reset".to_owned(),
        body: None,
    }
}

/// Module 796104 (`jA`) + `138399`: shares a Checkpoint card to a channel via `checkpoint_card_type`.
pub(crate) fn share_checkpoint_request(
    channel_id: dc_state::Id,
    card_type: CheckpointCardType,
) -> Request {
    let nonce = dc_proto::pin::nonce_at(chrono::Utc::now().timestamp_millis().max(0) as u64);
    Request::Rest {
        key: Some(KEY_SHARE.to_owned()),
        method: reqwest::Method::POST,
        route: format!("/channels/{channel_id}/messages"),
        body: Some(json!({
            "content": "",
            "nonce": nonce,
            "tts": false,
            "flags": 0,
            "checkpoint_card_type": card_type.wire(),
        })),
    }
}

/// Locale-aware integer formatting (`118.571` in Turkish, `118,571` in English).
fn format_number(n: u64) -> String {
    let sep = if data::is_turkish() { '.' } else { ',' };
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

fn format_duration_short(minutes: u64) -> String {
    if minutes >= 60 {
        let h = minutes / 60;
        let m = minutes % 60;
        if m == 0 {
            format!("{}h", format_number(h))
        } else {
            format!("{}h {}m", format_number(h), m)
        }
    } else {
        format!("{minutes}m")
    }
}

fn animated_number(target: u64, progress: f32) -> String {
    let shown = (target as f64 * f64::from(progress)).round() as u64;
    format_number(shown)
}

fn checkpoint_emoji_key(e: &EmojiStatEntry) -> String {
    if let Some(eid) = e.id.as_deref() {
        format!("cp-emoji:{eid}")
    } else {
        format!("emoji:{}", e.name)
    }
}

fn checkpoint_emoji_url(e: &EmojiStatEntry) -> Option<String> {
    if let Some(eid) = e.id.as_deref() {
        if e.animated {
            Some(format!(
                "https://cdn.discordapp.com/emojis/{eid}.webp?size=256&animated=true"
            ))
        } else {
            Some(format!(
                "https://cdn.discordapp.com/emojis/{eid}.webp?size=256&quality=lossless"
            ))
        }
    } else {
        let file = dc_tokens::emoji_file(&e.name).or_else(|| {
            dc_tokens::emoji_by_name(&e.name).and_then(|em| dc_tokens::emoji_file(em.surrogates))
        })?;
        Some(format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN))
    }
}

fn checkpoint_game_cover_url(g: &GameStatEntry) -> Option<String> {
    if g.id.is_empty() {
        return None;
    }
    if let Some(cover) = g.cover_hash.as_deref().filter(|s| !s.is_empty()) {
        // Official `103254.js` `r6`: `getApplicationIconURL({id, icon: coverImageHash, size: 300, keepAspectRatio: true})`
        Some(format!(
            "https://cdn.discordapp.com/app-icons/{}/{cover}.webp?size=300&keep_aspect_ratio=true",
            g.id
        ))
    } else {
        g.icon_hash.as_deref().filter(|s| !s.is_empty()).map(|ic| {
            format!(
                "https://cdn.discordapp.com/app-icons/{}/{ic}.webp?size=256&keep_aspect_ratio=true",
                g.id
            )
        })
    }
}

fn checkpoint_user_avatar_url(id: &str, avatar: Option<&str>) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    if let Some(av) = avatar.filter(|s| !s.is_empty()) {
        Some(format!(
            "https://cdn.discordapp.com/avatars/{id}/{av}.webp?size=160"
        ))
    } else {
        let idx = id
            .parse::<u64>()
            .map(|uid| (uid >> 22) % 6)
            .unwrap_or(0);
        Some(format!(
            "https://cdn.discordapp.com/embed/avatars/{idx}.png"
        ))
    }
}

impl Root {
    /// Server-driven Checkpoint 2026 feature gate (`2026-09-build-a-bear` == variant 1).
    pub(crate) fn checkpoint_main_enabled(&self) -> bool {
        self.stores.experiments.variant(EXP_MAIN) == Some(1)
    }

    /// Server-driven Guild Rail entrypoint gate (`2026-11-checkpoint-intro` == variant 1 AND bit 875 undismissed).
    pub(crate) fn checkpoint_rail_visible(&self) -> bool {
        self.stores.experiments.variant(EXP_INTRO) == Some(1)
            && !self.stores.content_dismissed(DISMISS_INTRO)
    }

    /// Server-driven Checkpoint 2026 chat share cards gate (`2026-09-build-a-bear-cards` == variant 1).
    pub(crate) fn checkpoint_cards_enabled(&self) -> bool {
        self.stores.experiments.variant(EXP_CARDS) == Some(1)
    }

    /// Prefetches the official coachmark illustration when the guild rail entrypoint is active.
    pub(crate) fn prefetch_checkpoint_coachmark(&mut self, cx: &mut Context<Self>) {
        if self.checkpoint_rail_visible() && self.images.get(COACHMARK_GRAPHIC_KEY).is_none() {
            self.want_image(
                COACHMARK_GRAPHIC_KEY.to_owned(),
                COACHMARK_GRAPHIC_URL.to_owned(),
                cx,
            );
        }
    }

    /// Requests all character layer PNGs + active tab thumbnails + real server/emoji/game/squad images.
    fn request_checkpoint_assets(&mut self, cx: &mut Context<Self>) {
        let Some(cp) = self.checkpoint_2026.as_ref() else {
            return;
        };
        let mut wanted: Vec<(String, String)> = character_layers(&cp.traits)
            .into_iter()
            .map(|(k, u)| (k, u.to_owned()))
            .collect();
        wanted.push((GAMETIME_ART_KEY.to_owned(), GAMETIME_ART_URL.to_owned()));

        let active_tab = match cp.slide {
            CheckpointSlide::VoiceFace => Some(TraitTab::Face),
            CheckpointSlide::MessagesOutfit => Some(TraitTab::Outfit),
            CheckpointSlide::ServersHeadwear => Some(TraitTab::Hat),
            CheckpointSlide::EmojiShoes => Some(TraitTab::Shoes),
            CheckpointSlide::GamesWearable => Some(TraitTab::Wearable),
            CheckpointSlide::GameTimeAura => Some(TraitTab::Aura),
            CheckpointSlide::Character => Some(cp.active_finalize_tab),
            _ => None,
        };
        if let Some(tab) = active_tab {
            let kind = tab_kind(tab);
            for opt in options_for_tab(tab, cp.traits.outfit) {
                if !opt.thumb_url.is_empty() {
                    wanted.push((
                        thumb_key(kind, opt.id),
                        format!("{}?width=160&height=160", opt.thumb_url),
                    ));
                }
            }
        }
        for g in cp.stats.guilds.iter().take(4) {
            if g.id.is_empty() {
                continue;
            }
            let icon_hash = g.icon.as_deref().filter(|s| !s.is_empty()).or_else(|| {
                let gid = g.id.parse::<dc_state::Id>().ok()?;
                self.stores
                    .guilds
                    .iter()
                    .find(|guild| guild.id == gid)
                    .and_then(|guild| guild.icon.as_deref())
            });
            if let Some(icon_hash) = icon_hash {
                wanted.push((
                    format!("cp-guild:{}", g.id),
                    format!(
                        "https://cdn.discordapp.com/icons/{}/{icon_hash}.webp?size=256",
                        g.id
                    ),
                ));
            }
        }
        for e in cp.stats.emojis.iter().take(5) {
            if let Some(url) = checkpoint_emoji_url(e) {
                wanted.push((checkpoint_emoji_key(e), url));
            }
        }
        for g in cp.stats.games.iter().take(5) {
            if let Some(url) = checkpoint_game_cover_url(g) {
                wanted.push((format!("cp-game:{}", g.id), url));
            }
        }
        let mut people: Vec<(&str, Option<&str>)> = Vec::new();
        if let Some(sk) = cp.stats.sidekick.as_ref() {
            people.push((sk.user.id.as_str(), sk.user.avatar.as_deref()));
        }
        for u in cp.stats.squad.iter().take(4) {
            people.push((u.id.as_str(), u.avatar.as_deref()));
        }
        for (uid_str, av) in people {
            let resolved_av = av.filter(|s| !s.is_empty()).or_else(|| {
                let uid = uid_str.parse::<dc_state::Id>().ok()?;
                self.stores
                    .users
                    .get(&uid)
                    .and_then(|u| u.avatar.as_deref())
            });
            if let Some(url) = checkpoint_user_avatar_url(uid_str, resolved_av) {
                wanted.push((format!("cp-user:{uid_str}"), url));
            }
        }
        let _ = cx;
        for (k, url) in wanted {
            if self.images.get(&k).is_none() {
                self.request_image(k, url);
            }
        }
    }

    /// Launches Checkpoint 2026 (`103254.a3`): starts Exyl BGM, 60fps animation loop, marks `BUILD_A_BEAR_INTRO`
    /// dismissed, fetches `GET /checkpoint`, and opens the full-screen experience.
    pub(crate) fn open_checkpoint_2026(&mut self, cx: &mut Context<Self>) {
        if !self.stores.content_dismissed(DISMISS_INTRO) {
            self.dismiss_profile_content(DISMISS_INTRO);
        }
        self.checkpoint_relaunch_coachmark = false;
        let username = self
            .stores
            .current_user
            .as_ref()
            .map(|u| {
                u.global_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&u.username)
                    .to_owned()
            })
            .unwrap_or_default();
        let has_nitro = self.premium_wire().unwrap_or(0) > 0;
        let default_channel = self
            .channel
            .or_else(|| self.stores.private_channels.first().map(|c| c.id));
        if let Some(prev) = self.checkpoint_2026.take()
            && let Some(h) = prev.bgm_handle
        {
            h.stop();
        }
        let mut state = CheckpointState {
            loading: true,
            has_nitro,
            share_target_channel: default_channel,
            ..CheckpointState::default()
        };
        state.stats.username = username;
        if !cfg!(test) && !crate::storage::is_capture_run() {
            state.bgm_handle = Some(crate::sounds::play_external_loop(
                "cp26-bgm-exyl",
                BGM_URL,
                state.effective_gain(),
            ));
            state._anim_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(33))
                        .await;
                    let keep = this.update(cx, |this, cx| {
                        if this.checkpoint_2026.is_some() {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    });
                    if !matches!(keep, Ok(true)) {
                        return;
                    }
                }
            }));
        }
        self.checkpoint_2026 = Some(state);
        self.request_checkpoint_assets(cx);
        let _ = self.requests.send(fetch_checkpoint_request());
        cx.notify();
    }

    /// Closes Checkpoint 2026, stops Exyl BGM, and triggers relaunch coachmark (bit 913) if eligible.
    pub(crate) fn close_checkpoint_2026(&mut self) -> bool {
        let Some(prev) = self.checkpoint_2026.take() else {
            return false;
        };
        if let Some(h) = prev.bgm_handle {
            h.stop();
        }
        if self.stores.experiments.variant(EXP_INTRO) == Some(1)
            && self.stores.content_dismissed(DISMISS_INTRO)
            && !self.stores.content_dismissed(DISMISS_RELAUNCH)
        {
            self.checkpoint_relaunch_coachmark = true;
        }
        true
    }

    /// Handles REST responses for `checkpoint:*` keys.
    pub(crate) fn handle_checkpoint_response(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let (ok, inner) = super::unwrap_rest_response(body);
        match key {
            KEY_GET => {
                let username = self
                    .stores
                    .current_user
                    .as_ref()
                    .map(|u| {
                        u.global_name
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&u.username)
                            .to_owned()
                    })
                    .unwrap_or_default();
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.loading = false;
                    cp.slide_entered_at = Instant::now();
                    if ok {
                        cp.fetch_failed = false;
                        cp.stats = CheckpointStats::from_response(inner, username);
                        if let Some(saved) = CheckpointTraits::from_json(&inner["character"]) {
                            cp.traits = saved;
                            cp.saved_character = Some(saved);
                            if cp.slide == CheckpointSlide::Home {
                                cp.slide = CheckpointSlide::Summary;
                            }
                        }
                    } else {
                        cp.fetch_failed = true;
                    }
                }
                self.request_checkpoint_assets(cx);
                cx.notify();
                true
            }
            KEY_COMPLETE => {
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.saving = false;
                    if ok {
                        cp.saved_character = Some(cp.traits);
                        cp.play_sfx("cp26-save", SFX_SAVE_URL);
                        if cp.slide == CheckpointSlide::Character {
                            cp.slide = CheckpointSlide::Summary;
                            cp.slide_entered_at = Instant::now();
                        }
                    } else {
                        self.put_app_toast(dc_intl::t("fEptJP").to_owned(), false, cx);
                    }
                }
                cx.notify();
                true
            }
            KEY_RESET => {
                if ok && let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.saved_character = None;
                    cp.traits = CheckpointTraits::default();
                    cp.set_slide(CheckpointSlide::Home);
                }
                cx.notify();
                true
            }
            KEY_SHARE => {
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.share_sending = false;
                    if ok {
                        cp.share_forwarded = true;
                        self.show_success_toast(dc_intl::t("kwmYkt").to_owned(), cx);
                    } else {
                        self.put_app_toast(dc_intl::t("iufib1").to_owned(), false, cx);
                    }
                }
                cx.notify();
                true
            }
            KEY_SIDEKICK_DM_CHANNEL => {
                if ok
                    && let Some(cid) = inner["id"].as_str().and_then(|s| s.parse::<u64>().ok())
                {
                    let msg = if data::is_turkish() {
                        "Checkpoint 2026'da yardımcım sensin!"
                    } else {
                        "You were my Checkpoint 2026 sidekick!"
                    };
                    let nonce = dc_proto::pin::nonce_at(
                        chrono::Utc::now().timestamp_millis().max(0) as u64,
                    );
                    let _ = self.requests.send(Request::Rest {
                        key: Some(KEY_SIDEKICK_DM_SEND.to_owned()),
                        method: reqwest::Method::POST,
                        route: format!("/channels/{cid}/messages"),
                        body: Some(json!({ "content": msg, "nonce": nonce, "tts": false })),
                    });
                } else {
                    if let Some(cp) = self.checkpoint_2026.as_mut() {
                        cp.sidekick_dm_sending = false;
                    }
                    self.put_app_toast(dc_intl::t("fEptJP").to_owned(), false, cx);
                }
                cx.notify();
                true
            }
            KEY_SIDEKICK_DM_SEND => {
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.sidekick_dm_sending = false;
                    if ok {
                        cp.sidekick_dm_sent = true;
                        self.show_success_toast(dc_intl::t("fjcCk5").to_owned(), cx);
                    } else {
                        self.put_app_toast(dc_intl::t("fEptJP").to_owned(), false, cx);
                    }
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Guild rail entrypoint button (`CheckpointGuildsBarEntrypoint`, module `193408` `K` + `269640`).
    pub(crate) fn checkpoint_rail_tile(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.checkpoint_rail_visible() {
            return None;
        }
        let coachmark_shown = self.checkpoint_coachmark_active();
        let row_key = "checkpoint-intro";
        let button = div()
            .id("checkpoint-intro")
            .relative()
            .size(px(40.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgba(CYAN_PRIMARY))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgba(0x000000e6), 0.0),
                        linear_color_stop(rgba(0x00000055), 0.52),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(linear_gradient(
                        315.,
                        linear_color_stop(rgba(0x000000e6), 0.0),
                        linear_color_stop(rgba(0x00000000), 0.52),
                    )),
            )
            .hover(|s| s.bg(rgba(CYAN_PRIMARY)))
            .child(self.anchor_probe("checkpoint-intro-btn"))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("checkpoint", 22., "--white")),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_checkpoint_2026(cx);
            }));

        let wrapped: AnyElement = if coachmark_shown {
            button.into_any_element()
        } else {
            self.with_tip(
                "checkpoint-intro",
                Tip::rail(Body::Heading(cp_str("8hclXY").into())),
                button,
                cx,
            )
            .into_any_element()
        };

        Some(
            div()
                .relative()
                .w(px(72.))
                .h(px(40.))
                .flex_none()
                .flex()
                .justify_center()
                .child(motion::rail::pill(row_key, false, false))
                .child(motion::hover_probe(motion::rail::hover_key(row_key)))
                .child(wrapped)
                .into_any_element(),
        )
    }

    fn checkpoint_coachmark_active(&self) -> bool {
        self.checkpoint_rail_visible()
            && self.settings.is_none()
            && self.checkpoint_2026.is_none()
            && self.status_popout.is_none()
            && self.full_profile.is_none()
            && self.settings_extra.gift.modal.is_none()
            && self.rest_captcha.is_none()
            && self.overlay_modal_count() == 0
    }

    /// Official coachmark popout beside the guild rail button (`193408` `L.A`).
    pub(crate) fn checkpoint_coachmark_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.checkpoint_coachmark_active() {
            return None;
        }
        let anchor = *self.tip_anchors.borrow().get("checkpoint-intro-btn")?;
        let left = f32::from(anchor.origin.x + anchor.size.width) + 12.;
        let top = (f32::from(anchor.origin.y) - 18.).max(36.);
        let graphic = self.images.get(COACHMARK_GRAPHIC_KEY).cloned();

        Some(
            deferred(
                div()
                    .id("checkpoint-coachmark-layer")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .flex()
                    .items_start()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .mt(px(30.))
                            .w(px(8.))
                            .h(px(14.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(
                                div()
                                    .size(px(10.))
                                    .bg(color("--background-surface-higher"))
                                    .border_l_1()
                                    .border_b_1()
                                    .border_color(color("--border-subtle"))
                                    .rounded(px(2.)),
                            ),
                    )
                    .child(
                        div()
                            .id("checkpoint-coachmark-card")
                            .relative()
                            .ml(px(-4.))
                            .w(px(272.))
                            .p(px(20.))
                            .rounded(px(12.))
                            .bg(color("--background-surface-higher"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .shadow(vec![BoxShadow {
                                color: hsla(0., 0., 0., 0.36),
                                offset: point(px(0.), px(8.)),
                                blur_radius: px(24.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .id("checkpoint-coachmark-close")
                                    .absolute()
                                    .top(px(10.))
                                    .right(px(10.))
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 16., "--interactive-icon-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_profile_content(DISMISS_INTRO);
                                        cx.notify();
                                    })),
                            )
                            .child(if let Some(pic) = graphic {
                                img(pic)
                                    .w(px(176.))
                                    .h(px(112.))
                                    .mt(px(4.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .mt(px(8.))
                                    .size(px(88.))
                                    .rounded_full()
                                    .bg(rgba(0x34e2f122))
                                    .border_2()
                                    .border_color(rgba(CYAN_PRIMARY))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("checkpoint", 40., "--white"))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .line_height(px(23.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .text_center()
                                    .child(cp_str("tgYaeZ")),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(19.))
                                    .text_color(color("--text-muted"))
                                    .text_center()
                                    .child(cp_str("BFc4lY")),
                            )
                            .child(
                                div()
                                    .id("checkpoint-coachmark-launch")
                                    .mt(px(4.))
                                    .w_full()
                                    .h(px(38.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .child(cp_str("UjtEWE"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_checkpoint_2026(cx);
                                    })),
                            ),
                    ),
            )
            .with_priority(15)
            .into_any_element(),
        )
    }

    /// Avatar relaunch coachmark (`BUILD_A_BEAR_RELAUNCH_COACHMARK = 913`).
    pub(crate) fn checkpoint_relaunch_coachmark_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.checkpoint_relaunch_coachmark
            || self.stores.experiments.variant(EXP_INTRO) != Some(1)
            || !self.stores.content_dismissed(DISMISS_INTRO)
            || self.stores.content_dismissed(DISMISS_RELAUNCH)
            || self.checkpoint_2026.is_some()
            || self.settings.is_some()
            || self.status_popout.is_some()
            || self.full_profile.is_some()
            || self.settings_extra.gift.modal.is_some()
            || self.rest_captcha.is_some()
            || self.overlay_modal_count() > 0
        {
            return None;
        }
        Some(
            deferred(
                div()
                    .id("checkpoint-relaunch-coachmark")
                    .absolute()
                    .left(px(12.))
                    .bottom(px(74.))
                    .w(px(272.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(color("--background-surface-higher"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .shadow(vec![BoxShadow {
                        color: hsla(0., 0., 0., 0.36),
                        offset: point(px(0.), px(8.)),
                        blur_radius: px(24.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(color("--text-strong"))
                                    .child(cp_str("gY1STb")),
                            )
                            .child(
                                div()
                                    .id("checkpoint-relaunch-close")
                                    .size(px(24.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("modal_close", 14., "--interactive-icon-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.checkpoint_relaunch_coachmark = false;
                                        this.dismiss_profile_content(DISMISS_RELAUNCH);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(color("--text-muted"))
                            .child(cp_str("Vlu+rH")),
                    )
                    .child(
                        div()
                            .id("checkpoint-relaunch-cta")
                            .mt(px(4.))
                            .w_full()
                            .h(px(34.))
                            .rounded(px(8.))
                            .bg(color("--control-primary-background-default"))
                            .hover(|s| s.bg(color("--control-primary-background-hover")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--white"))
                            .child(cp_str("e3fPDg"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.checkpoint_relaunch_coachmark = false;
                                this.dismiss_profile_content(DISMISS_RELAUNCH);
                                this.open_checkpoint_2026(cx);
                            })),
                    ),
            )
            .with_priority(15)
            .into_any_element(),
        )
    }

    /// Account popout Checkpoint 2026 item (`CheckpointUserStatusMenuItem`, module `993382` `tt`).
    pub(crate) fn checkpoint_status_menu_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.checkpoint_main_enabled() {
            return None;
        }
        Some(
            div()
                .id("status-checkpoint-2026")
                .w_full()
                .p(px(10.))
                .rounded(px(8.))
                .bg(color("--background-surface-higher"))
                .hover(|s| s.bg(color("--background-mod-subtle")))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .size(px(32.))
                        .rounded_full()
                        .bg(rgba(CYAN_PRIMARY))
                        .overflow_hidden()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(linear_gradient(
                                    135.,
                                    linear_color_stop(rgba(0x000000cc), 0.0),
                                    linear_color_stop(rgba(0x00000044), 0.6),
                                )),
                        )
                        .child(div().relative().child(icon("checkpoint", 18., "--white"))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(cp_str("8hclXY")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(15.))
                                .text_color(color("--text-muted"))
                                .child(cp_str("BFc4lY")),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.status_popout = None;
                    this.open_checkpoint_2026(cx);
                }))
                .into_any_element(),
        )
    }

    /// Renders a Checkpoint 2026 7-layer character from official Discord CDN PNGs (`461872`, `377529`).
    pub(crate) fn render_checkpoint_character(
        &self,
        traits: &CheckpointTraits,
        size: f32,
    ) -> AnyElement {
        let layers = character_layers(traits);
        let mut stage = div()
            .relative()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        let mut any_loaded = false;
        for (key, _) in &layers {
            if let Some(pic) = self.images.get(key).cloned() {
                any_loaded = true;
                stage = stage.child(
                    img(pic)
                        .absolute()
                        .inset_0()
                        .size(px(size))
                        .object_fit(ObjectFit::Contain),
                );
            }
        }
        if !any_loaded {
            stage = stage.child(
                div()
                    .size(px(size * 0.42))
                    .rounded_full()
                    .bg(rgba(0x34e2f122))
                    .border_2()
                    .border_color(rgba(CYAN_PRIMARY))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("checkpoint", size * 0.2, "--white")),
            );
        }
        stage.into_any_element()
    }

    /// Renders a shared `CHECKPOINT_CARD` (component type 20) in chat (`878358`).
    pub(crate) fn render_checkpoint_card_component(
        &self,
        data_val: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette_id = data_val["card_color_palette"]
            .as_u64()
            .or_else(|| {
                data_val["character"]["base"]
                    .as_u64()
                    .map(|b| palette_id_for_base(b as u32) as u64)
            })
            .unwrap_or(1) as u32;
        let palette = palette_for_id(palette_id);
        let character = CheckpointTraits::from_json(&data_val["character"]);
        let stats_obj = &data_val["stats"];
        let has_stats = stats_obj.is_object();
        let can_launch = self.checkpoint_main_enabled();

        let mut stat_rows: Vec<(&'static str, String)> = Vec::new();
        if has_stats {
            if let Some(v) = stats_obj["voice"]["total_voice_minutes"].as_f64() {
                stat_rows.push(("voice", format_duration_short(v.round().max(0.0) as u64)));
            }
            if let Some(m) = stats_obj["messages"]["num_messages_sent"].as_f64() {
                stat_rows.push(("messages", format_number(m.round().max(0.0) as u64)));
            }
            if let Some(g) = stats_obj["guilds"]["guilds"]
                .as_array()
                .and_then(|a| a.first())
                && let Some(name) = g["guild"]["name"].as_str().filter(|s| !s.is_empty())
            {
                stat_rows.push(("server", name.to_owned()));
            }
            if let Some(d) = stats_obj["games"]["total_days_played"].as_f64() {
                stat_rows.push(("games", format!("{}d", d.round().max(0.0) as u64)));
            }
        }

        let mut card = div()
            .w(px(if character.is_some() && has_stats {
                440.
            } else {
                268.
            }))
            .rounded(px(14.))
            .overflow_hidden()
            .bg(rgba(palette.primary))
            .border_2()
            .border_color(rgba(palette.shadow))
            .flex()
            .flex_col();

        let mut body = div()
            .p(px(14.))
            .flex()
            .items_center()
            .gap(px(14.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(palette.secondary), 0.0),
                linear_color_stop(rgba(palette.primary), 1.0),
            ));

        if let Some(ch) = character {
            body = body.child(self.render_checkpoint_character(&ch, 160.));
        }
        if !stat_rows.is_empty() {
            let mut col = div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(6.));
            for (kind, val) in stat_rows {
                let ic = match kind {
                    "voice" => "mic",
                    "messages" => "chat_bubble",
                    "server" => "fam_servers",
                    _ => "bot_game_controller",
                };
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .font_weight(FontWeight(700.))
                        .text_color(rgba(0x0b0e14ff))
                        .child(icon(ic, 14., "--black"))
                        .child(div().truncate().child(val)),
                );
            }
            body = body.child(col);
        }

        let mut footer = div()
            .px(px(14.))
            .py(px(8.))
            .bg(rgba(0x00000022))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(0x0b0e14ff))
                    .child(icon("checkpoint", 16., "--black"))
                    .child(cp_str("8hclXY")),
            );

        if can_launch {
            footer = footer.child(
                div()
                    .id("cp-card-launch")
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(rgba(0x0b0e1422))
                    .hover(|s| s.bg(rgba(0x0b0e1444)))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight(700.))
                    .text_color(rgba(0x0b0e14ff))
                    .child(cp_str("UjtEWE"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_checkpoint_2026(cx);
                    })),
            );
        }

        card = card.child(body).child(footer);
        card.into_any_element()
    }

    /// Requests PNG layer assets for a `CHECKPOINT_CARD` in chat (`components::wanted`).
    pub(crate) fn checkpoint_card_wanted_images(data_val: &Value) -> Vec<(String, String)> {
        let Some(traits) = CheckpointTraits::from_json(&data_val["character"]) else {
            return Vec::new();
        };
        character_layers(&traits)
            .into_iter()
            .map(|(k, u)| (k, u.to_owned()))
            .collect()
    }

    /// Interactive top-right Volume + Mute control (`nk` in `103254`): proper speaker icons
    /// (`vm_voice_x`, `vm_voice_low`, `sound_speaker`) + hover/drag 0..100% slider.
    fn render_volume_control(
        &self,
        state: &CheckpointState,
        accent: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pct = if state.muted {
            0
        } else {
            (state.volume * 100.0).round() as u32
        };
        let speaker_icon = if pct == 0 {
            "vm_voice_x"
        } else if pct <= 50 {
            "vm_voice_low"
        } else {
            "sound_speaker"
        };
        let show_slider = state.volume_slider_open;
        let entity = cx.entity().downgrade();
        thread_local! {
            static VOL_DRAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }

        div()
            .id("checkpoint-audio-wrap")
            .flex()
            .items_center()
            .gap(px(8.))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside && VOL_DRAG.with(|c| c.get()) {
                    return;
                }
                if let Some(cp) = this.checkpoint_2026.as_mut() {
                    cp.volume_slider_open = *inside;
                }
                cx.notify();
            }))
            .when(show_slider, |row| {
                let entity_drag = entity.clone();
                let frac = (pct as f32 / 100.0).clamp(0.0, 1.0);
                row.child(
                    div()
                        .h(px(40.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgba((accent & 0xffffff00) | 0x88))
                        .bg(rgba(LAB_PANEL_BG))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .w(px(110.))
                                .h(px(24.))
                                .cursor_pointer()
                                .child(
                                    canvas(
                                        |bounds, window, _| {
                                            window.insert_hitbox(bounds, HitboxBehavior::Normal)
                                        },
                                        move |bounds, hitbox, window, _| {
                                            let track_y = bounds.center().y - px(2.5);
                                            let track_w = f32::from(bounds.size.width).max(1.0);
                                            let ent_move = entity_drag.clone();
                                            let apply_x = move |pos_x: gpui::Pixels, cx: &mut gpui::App| {
                                                let v = (f32::from(pos_x - bounds.left()) / track_w)
                                                    .clamp(0.0, 1.0);
                                                let _ = ent_move.update(cx, |this, cx| {
                                                    if let Some(cp) = this.checkpoint_2026.as_mut() {
                                                        cp.volume = v;
                                                        cp.muted = v <= 0.005;
                                                        cp.sync_bgm_gain();
                                                    }
                                                    cx.notify();
                                                });
                                            };

                                            let hb_down = hitbox.clone();
                                            let ent_down = entity_drag.clone();
                                            window.on_mouse_event(
                                                move |ev: &MouseDownEvent, phase, window, cx| {
                                                    if phase != DispatchPhase::Bubble
                                                        || ev.button != MouseButton::Left
                                                        || !hb_down.is_hovered(window)
                                                    {
                                                        return;
                                                    }
                                                    VOL_DRAG.with(|c| c.set(true));
                                                    let v = (f32::from(ev.position.x - bounds.left())
                                                        / track_w)
                                                        .clamp(0.0, 1.0);
                                                    let _ = ent_down.update(cx, |this, cx| {
                                                        if let Some(cp) =
                                                            this.checkpoint_2026.as_mut()
                                                        {
                                                            cp.volume = v;
                                                            cp.muted = v <= 0.005;
                                                            cp.sync_bgm_gain();
                                                        }
                                                        cx.notify();
                                                    });
                                                    cx.stop_propagation();
                                                },
                                            );

                                            window.on_mouse_event(
                                                move |ev: &MouseMoveEvent, phase, _, cx| {
                                                    if phase != DispatchPhase::Bubble {
                                                        return;
                                                    }
                                                    if VOL_DRAG.with(|c| c.get()) {
                                                        if ev.pressed_button
                                                            == Some(MouseButton::Left)
                                                        {
                                                            apply_x(ev.position.x, cx);
                                                        } else {
                                                            VOL_DRAG.with(|c| c.set(false));
                                                        }
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            );

                                            window.on_mouse_event(
                                                move |ev: &MouseUpEvent, phase, _, _| {
                                                    if phase == DispatchPhase::Bubble
                                                        && ev.button == MouseButton::Left
                                                    {
                                                        VOL_DRAG.with(|c| c.set(false));
                                                    }
                                                },
                                            );

                                            let track = gpui::Bounds::new(
                                                point(bounds.left(), track_y),
                                                size(bounds.size.width, px(5.)),
                                            );
                                            window.paint_quad(
                                                fill(track, rgba(0xffffff33)).corner_radii(px(3.)),
                                            );
                                            let filled_w = (track_w * frac).max(0.0);
                                            if filled_w > 0.5 {
                                                let active = gpui::Bounds::new(
                                                    point(bounds.left(), track_y),
                                                    size(px(filled_w), px(5.)),
                                                );
                                                window.paint_quad(
                                                    fill(active, rgba(accent)).corner_radii(px(3.)),
                                                );
                                            }
                                            let knob_x = bounds.left() + px(filled_w) - px(6.);
                                            let knob = gpui::Bounds::new(
                                                point(knob_x, bounds.center().y - px(6.)),
                                                size(px(12.), px(12.)),
                                            );
                                            window.paint_quad(
                                                fill(knob, rgba(0xffffffff)).corner_radii(px(6.)),
                                            );
                                        },
                                    )
                                    .size_full(),
                                ),
                        )
                        .child(
                            div()
                                .w(px(34.))
                                .text_size(px(12.))
                                .font_weight(FontWeight(700.))
                                .text_color(rgba(CHECKPOINT_WHITE))
                                .text_right()
                                .child(format!("{pct}%")),
                        ),
                )
            })
            .child(
                div()
                    .id("checkpoint-mute-btn")
                    .size(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgba((accent & 0xffffff00) | 0xaa))
                    .bg(rgba(LAB_PANEL_BG))
                    .hover(|s| s.bg(rgba(0x1482a755)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .aria_label(SharedString::from(if state.muted {
                        dc_intl::t("YqAjXy")
                    } else {
                        dc_intl::t("w4m945")
                    }))
                    .child(icon(speaker_icon, 18., "--white"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(cp) = this.checkpoint_2026.as_mut() {
                            cp.muted = !cp.muted;
                            if !cp.muted && cp.volume <= 0.01 {
                                cp.volume = 0.45;
                            }
                            cp.sync_bgm_gain();
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// Full-screen Checkpoint 2026 interactive layer (`103254`).
    pub(crate) fn checkpoint_2026_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.checkpoint_2026.as_ref()?;
        let slide = state.slide;
        let idx = slide.index();
        let palette = match slide {
            CheckpointSlide::Summary | CheckpointSlide::Share => {
                palette_for_id(palette_id_for_base(state.traits.base))
            }
            _ => palette_for_id(1),
        };
        let accent = palette.primary;
        let enter = state.enter_progress();
        let aura_breath = 0.28 + 0.10 * (state.opened_at.elapsed().as_secs_f32() * 1.3).sin();
        let aura_alpha = ((aura_breath * 255.0).round() as u32).clamp(0x22, 0x77);

        let blocked = [
            TraitTab::Face,
            TraitTab::Outfit,
            TraitTab::Hat,
            TraitTab::Shoes,
            TraitTab::Wearable,
            TraitTab::Aura,
        ]
        .into_iter()
        .any(|tab| {
            let sel_id = state.traits.selected_for(tab);
            options_for_tab(tab, state.traits.outfit)
                .into_iter()
                .find(|o| o.id == sel_id)
                .is_some_and(|o| {
                    option_status(
                        tab,
                        o,
                        &state.stats,
                        state.has_nitro,
                        state.saved_character.as_ref(),
                    ) != OptionStatus::Unlocked
                })
        });

        let center_stage: AnyElement = if state.loading {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(14.))
                .child(icon("checkpoint", 48., "--white"))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight(700.))
                        .text_color(rgba(CYAN_PRIMARY))
                        .child(cp_str("8hclXY")),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(rgba(0xdfdfdfaa))
                        .child(if data::is_turkish() {
                            "Verilerin derleniyor..."
                        } else {
                            "Compiling data..."
                        }),
                )
                .into_any_element()
        } else {
            let content = match slide {
                CheckpointSlide::Home => self.render_cp_home(state, cx),
                CheckpointSlide::VoiceStats => self.render_cp_big_stat_reveal(
                    state,
                    "mic",
                    cp_str("3/T12E"),
                    if state.stats.has_personal {
                        animated_number(state.stats.voice_minutes, state.count_progress())
                    } else {
                        state
                            .stats
                            .global_peak_hour_utc
                            .map(|h| format!("{h:02}:00 UTC"))
                            .unwrap_or_else(|| "0".to_owned())
                    },
                    top_percent(state.stats.voice_percentile),
                    if state.stats.has_personal {
                        if let Some(p) = top_percent(state.stats.voice_percentile) {
                            cp_fmt("5vpcvA", &[("percent", &p.to_string())])
                        } else {
                            cp_str("Y3poDW").to_owned()
                        }
                    } else {
                        cp_str("huiTne").to_owned()
                    },
                ),
                CheckpointSlide::VoiceFace => self.render_cp_lab_slide(
                    state,
                    "mic",
                    cp_str("3/T12E"),
                    format_number(state.stats.voice_minutes),
                    top_percent(state.stats.voice_percentile),
                    TraitTab::Face,
                    cx,
                ),
                CheckpointSlide::MessagesStats => self.render_cp_big_stat_reveal(
                    state,
                    "chat_bubble",
                    dc_intl::t("OIgYlQ"),
                    animated_number(
                        if state.stats.has_personal {
                            state.stats.messages_sent
                        } else {
                            state.stats.global_words_sent
                        },
                        state.count_progress(),
                    ),
                    top_percent(state.stats.messages_percentile),
                    if state.stats.has_personal {
                        if let Some(p) = top_percent(state.stats.messages_percentile) {
                            cp_fmt("stpl+C", &[("percent", &p.to_string())])
                        } else {
                            cp_str("7ycqkx").to_owned()
                        }
                    } else {
                        cp_str("Fyr+NW").to_owned()
                    },
                ),
                CheckpointSlide::MessagesOutfit => self.render_cp_lab_slide(
                    state,
                    "chat_bubble",
                    dc_intl::t("OIgYlQ"),
                    format_number(state.stats.messages_sent),
                    top_percent(state.stats.messages_percentile),
                    TraitTab::Outfit,
                    cx,
                ),
                CheckpointSlide::ServersStats => self.render_cp_servers_reveal(state),
                CheckpointSlide::TopServerStats => self.render_cp_top_server_reveal(state),
                CheckpointSlide::ServersHeadwear => {
                    let top_guild = state.stats.guilds.first();
                    self.render_cp_lab_slide(
                        state,
                        "fam_servers",
                        cp_str("M+a+t1"),
                        format_number(top_guild.map(|g| g.days_interacted).unwrap_or(0)),
                        top_guild.and_then(|g| top_percent(g.days_percentile)),
                        TraitTab::Hat,
                        cx,
                    )
                }
                CheckpointSlide::EmojiStats => self.render_cp_emoji_reveal(state, cx),
                CheckpointSlide::EmojiShoes => self.render_cp_lab_slide(
                    state,
                    "msg_react",
                    cp_str("ZTDCIv"),
                    format_number(state.stats.emojis_sent),
                    top_percent(state.stats.emojis_percentile),
                    TraitTab::Shoes,
                    cx,
                ),
                CheckpointSlide::GamesStats => self.render_cp_games_reveal(state),
                CheckpointSlide::GamesWearable => self.render_cp_lab_slide(
                    state,
                    "bot_game_controller",
                    cp_str("HM2fjf"),
                    format_number(state.stats.games_played),
                    top_percent(state.stats.games_percentile),
                    TraitTab::Wearable,
                    cx,
                ),
                CheckpointSlide::GameTimeStats => self.render_cp_gametime_reveal(state),
                CheckpointSlide::GameTimeAura => self.render_cp_lab_slide(
                    state,
                    "field_calendar",
                    cp_str("4N5p4D"),
                    format_number(state.stats.days_played),
                    top_percent(state.stats.days_played_percentile),
                    TraitTab::Aura,
                    cx,
                ),
                CheckpointSlide::Squad => self.render_cp_squad(state, cx),
                CheckpointSlide::Character => self.render_cp_finalize(state, cx),
                CheckpointSlide::Summary => self.render_cp_summary(state, palette),
                CheckpointSlide::Share => self.render_cp_share(state, palette, cx),
            };
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.2 + 0.8 * enter)
                .mt(px((1.0 - enter) * 16.0))
                .child(content)
                .into_any_element()
        };

        let primary_label = match slide {
            CheckpointSlide::Home => dc_intl::t("I0v0Qv"),
            CheckpointSlide::Character => dc_intl::t("R3BPH+"),
            CheckpointSlide::Summary => dc_intl::t("RDE0Sc"),
            CheckpointSlide::Share => dc_intl::t("i4jeWR"),
            _ => dc_intl::t("PDTjLN"),
        };

        Some(
            deferred(
                div()
                    .id("checkpoint-2026-overlay")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x030709ff))
                    // Breathing dark cyan lab atmosphere
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(
                            rgba((palette.gradient_start & 0xffffff00) | aura_alpha),
                            0.0,
                        ),
                        linear_color_stop(rgba(0x020608ff), 0.82),
                    )))
                    // Top-left Checkpoint 2026 badge
                    .child(
                        div()
                            .absolute()
                            .top(px(26.))
                            .left(px(32.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("checkpoint", 22., "--white"))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(accent))
                                    .child(cp_str("8hclXY").to_uppercase()),
                            ),
                    )
                    // Top-right Volume Slider + Mute (`nk`) + Close (`cpT0Cq`)
                    .child(
                        div()
                            .absolute()
                            .top(px(24.))
                            .right(px(28.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(self.render_volume_control(state, accent, cx))
                            .child(
                                div()
                                    .id("checkpoint-close-btn")
                                    .size(px(40.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgba((accent & 0xffffff00) | 0xaa))
                                    .bg(rgba(LAB_PANEL_BG))
                                    .hover(|s| s.bg(rgba(0x1482a755)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .aria_label(SharedString::from(dc_intl::t("cpT0Cq")))
                                    .child(icon("modal_close", 18., "--white"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_checkpoint_2026();
                                        cx.notify();
                                    })),
                            ),
                    )
                    // Center slide stage
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(48.))
                            .pt(px(74.))
                            .pb(px(90.))
                            .child(center_stage),
                    )
                    // Bottom navigation bar + progress dots
                    .child(
                        div()
                            .absolute()
                            .bottom(px(24.))
                            .left(px(32.))
                            .right(px(32.))
                            .h(px(48.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(if slide.prev().is_some() {
                                div()
                                    .id("checkpoint-back-btn")
                                    .h(px(42.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgba((accent & 0xffffff00) | 0xaa))
                                    .bg(rgba(LAB_PANEL_BG))
                                    .hover(|s| s.bg(rgba(0x1482a755)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(icon("clips_back", 16., "--white"))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(rgba(CHECKPOINT_WHITE))
                                            .child(if slide == CheckpointSlide::Summary {
                                                cp_str("Iyyy9s")
                                            } else {
                                                dc_intl::t("13/7kX")
                                            }),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(cp) = this.checkpoint_2026.as_mut()
                                            && let Some(prev) = cp.slide.prev()
                                        {
                                            cp.set_slide(prev);
                                        }
                                        this.request_checkpoint_assets(cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                div().w(px(96.)).into_any_element()
                            })
                            .child(div().flex().items_center().gap(px(6.)).children(
                                CheckpointSlide::ALL.iter().enumerate().map(|(i, &s)| {
                                    let active = i == idx;
                                    let passed = i < idx;
                                    div()
                                        .id(SharedString::from(format!("checkpoint-dot-{i}")))
                                        .size(px(14.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .size(if active { px(9.) } else { px(6.) })
                                                .rounded_full()
                                                .bg(if active {
                                                    rgba(accent)
                                                } else if passed {
                                                    rgba(CYAN_DARK)
                                                } else {
                                                    rgba(0xffffff33)
                                                }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(cp) = this.checkpoint_2026.as_mut() {
                                                cp.set_slide(s);
                                            }
                                            this.request_checkpoint_assets(cx);
                                            cx.notify();
                                        }))
                                }),
                            ))
                            .child(
                                div()
                                    .id("checkpoint-next-btn")
                                    .h(px(42.))
                                    .px(px(20.))
                                    .rounded(px(8.))
                                    .bg(rgba(accent))
                                    .shadow(vec![BoxShadow {
                                        color: hsla(0.52, 0.85, 0.55, 0.35),
                                        offset: point(px(0.), px(4.)),
                                        blur_radius: px(16.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    }])
                                    .when(
                                        (slide == CheckpointSlide::Character && blocked)
                                            || state.saving
                                            || state.loading,
                                        |d| d.opacity(0.5),
                                    )
                                    .when(
                                        !((slide == CheckpointSlide::Character && blocked)
                                            || state.saving
                                            || state.loading),
                                        |d| d.cursor_pointer(),
                                    )
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(0x000000ff))
                                    .child(primary_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let mut close = false;
                                        let mut send_complete = None;
                                        if let Some(cp) = this.checkpoint_2026.as_mut() {
                                            if cp.loading || cp.saving {
                                                return;
                                            }
                                            if cp.slide == CheckpointSlide::Character {
                                                cp.saving = true;
                                                send_complete = Some(cp.traits);
                                            } else if let Some(next) = cp.slide.next() {
                                                cp.set_slide(next);
                                            } else {
                                                close = true;
                                            }
                                        }
                                        if let Some(traits) = send_complete {
                                            let _ = this
                                                .requests
                                                .send(complete_checkpoint_request(&traits));
                                        }
                                        if close {
                                            this.close_checkpoint_2026();
                                        } else {
                                            this.request_checkpoint_assets(cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_cp_home(&self, state: &CheckpointState, _cx: &mut Context<Self>) -> AnyElement {
        let greeting = cp_fmt("xhZ23b", &[("username", &state.stats.username)]);
        let intro = if state.stats.has_personal {
            cp_str("7YmUVu")
        } else {
            cp_str("Fyr+NW")
        };
        let float_y = state.float_offset_y();
        div()
            .w(px(660.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .mt(px(float_y))
                    .child(self.render_checkpoint_character(&state.traits, 220.)),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(CYAN_PRIMARY))
                    .child(cp_str("8hclXY").to_uppercase()),
            )
            .child(
                div()
                    .text_size(px(38.))
                    .line_height(px(44.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(CHECKPOINT_WHITE))
                    .text_center()
                    .child(greeting),
            )
            .child(
                div()
                    .max_w(px(520.))
                    .text_size(px(15.))
                    .line_height(px(22.))
                    .text_color(rgba(0xdfdfdfcc))
                    .text_center()
                    .child(intro),
            )
            .when(!state.stats.has_personal && !state.loading, |d| {
                d.child(
                    div()
                        .max_w(px(480.))
                        .text_size(px(13.))
                        .text_color(rgba(0xdfdfdf88))
                        .text_center()
                        .child(cp_str("2GRr6H")),
                )
            })
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(12.))
                    .text_color(rgba(0xdfdfdf77))
                    .text_center()
                    .child(format!("{} • Exyl", cp_str("hcNhyq"))),
            )
            .into_any_element()
    }

    /// Full-screen dramatic stat reveal (matching screenshots #1 & #3: centered huge glowing cyan count-up).
    fn render_cp_big_stat_reveal(
        &self,
        _state: &CheckpointState,
        icon_name: &'static str,
        label: &str,
        big_value: String,
        top_pct: Option<u32>,
        subtitle: String,
    ) -> AnyElement {
        div()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(icon_name, 18., "--white"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CHECKPOINT_WHITE))
                            .child(label.to_uppercase()),
                    ),
            )
            .child(
                div()
                    .text_size(px(88.))
                    .line_height(px(94.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(CYAN_PRIMARY))
                    .child(big_value),
            )
            .when_some(top_pct, |d, pct| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(rgba(CYAN_PRIMARY))
                        .text_size(px(13.))
                        .font_weight(FontWeight(800.))
                        .text_color(rgba(0x000000ff))
                        .child(cp_fmt("fOGKA4", &[("percent", &pct.to_string())])),
                )
            })
            .child(
                div()
                    .max_w(px(560.))
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight(500.))
                    .text_color(rgba(0xdfdfdfdd))
                    .text_center()
                    .child(subtitle),
            )
            .into_any_element()
    }

    /// Servers reveal (matching screenshot #5: bold SUNUCULAR left, stacked top 3 server cards right).
    fn render_cp_servers_reveal(&self, state: &CheckpointState) -> AnyElement {
        let top_guilds: Vec<&GuildStatEntry> = state.stats.guilds.iter().take(3).collect();
        div()
            .w_full()
            .max_w(px(860.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(40.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("fam_servers", 18., "--white"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CYAN_PRIMARY))
                                    .child(cp_str("8hclXY").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(52.))
                            .line_height(px(56.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(dc_intl::t("7hB4kg").to_uppercase()),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(rgba(0xdfdfdfcc))
                            .child(cp_str("TTkbUY")),
                    ),
            )
            .child(
                div()
                    .w(px(380.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(top_guilds.into_iter().enumerate().map(|(rank, g)| {
                        let pic = self.images.get(&format!("cp-guild:{}", g.id)).cloned();
                        let initial = g
                            .name
                            .chars()
                            .next()
                            .unwrap_or('#')
                            .to_uppercase()
                            .to_string();
                        div()
                            .p(px(14.))
                            .rounded(px(12.))
                            .bg(rgba(LAB_PANEL_BG))
                            .border_1()
                            .border_color(if rank == 0 {
                                rgba(CYAN_PRIMARY)
                            } else {
                                rgba(0x34e2f144)
                            })
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .w(px(26.))
                                    .text_size(px(16.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CYAN_PRIMARY))
                                    .child(format!("#{}", rank + 1)),
                            )
                            .child(if let Some(p) = pic {
                                img(p)
                                    .size(px(48.))
                                    .rounded(px(10.))
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(48.))
                                    .rounded(px(10.))
                                    .bg(rgba(0x1482a744))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(initial)
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(rgba(CHECKPOINT_WHITE))
                                            .truncate()
                                            .child(g.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgba(0xdfdfdf99))
                                            .child(format!(
                                                "{} {} • {}",
                                                format_number(g.messages),
                                                dc_intl::t("OIgYlQ"),
                                                format_duration_short(g.voice_minutes)
                                            )),
                                    ),
                            )
                    })),
            )
            .into_any_element()
    }

    /// Top Server reveal (matching screenshot #6: huge days count left + big glowing server photo card right).
    fn render_cp_top_server_reveal(&self, state: &CheckpointState) -> AnyElement {
        let top = state.stats.guilds.first();
        let days = top.map(|g| g.days_interacted).unwrap_or(0);
        let top_pct = top.and_then(|g| top_percent(g.days_percentile));
        let pic = top.and_then(|g| self.images.get(&format!("cp-guild:{}", g.id)).cloned());
        let sub = if let Some(p) = top_pct {
            cp_fmt(
                "BRQODX",
                &[("numDays", &days.to_string()), ("percent", &p.to_string())],
            )
        } else {
            cp_fmt("nLCUQ4", &[("numDays", &days.to_string())])
        };

        div()
            .w_full()
            .max_w(px(880.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(40.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("fam_servers", 18., "--white"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(cp_str("M+a+t1").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(84.))
                            .line_height(px(88.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(animated_number(days, state.count_progress())),
                    )
                    .when_some(top_pct, |d, pct| {
                        d.child(
                            div()
                                .w(px(96.))
                                .px(px(10.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(rgba(CYAN_PRIMARY))
                                .text_size(px(12.))
                                .font_weight(FontWeight(800.))
                                .text_color(rgba(0x000000ff))
                                .text_center()
                                .child(cp_fmt("fOGKA4", &[("percent", &pct.to_string())])),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .text_color(rgba(0xdfdfdfdd))
                            .child(sub),
                    ),
            )
            .when_some(top, |row, g| {
                row.child(
                    div()
                        .w(px(280.))
                        .p(px(18.))
                        .rounded(px(16.))
                        .bg(rgba(LAB_PANEL_BG))
                        .border_2()
                        .border_color(rgba(CYAN_PRIMARY))
                        .shadow(vec![BoxShadow {
                            color: hsla(0.52, 0.85, 0.55, 0.25),
                            offset: point(px(0.), px(8.)),
                            blur_radius: px(28.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(12.))
                        .child(if let Some(p) = pic {
                            img(p)
                                .size(px(188.))
                                .rounded(px(12.))
                                .object_fit(ObjectFit::Cover)
                                .into_any_element()
                        } else {
                            div()
                                .size(px(188.))
                                .rounded(px(12.))
                                .bg(rgba(0x1482a744))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(48.))
                                .font_weight(FontWeight(800.))
                                .text_color(rgba(CHECKPOINT_WHITE))
                                .child(
                                    g.name
                                        .chars()
                                        .next()
                                        .unwrap_or('#')
                                        .to_uppercase()
                                        .to_string(),
                                )
                                .into_any_element()
                        })
                        .child(
                            div()
                                .text_size(px(18.))
                                .font_weight(FontWeight(800.))
                                .text_color(rgba(CHECKPOINT_WHITE))
                                .text_center()
                                .child(g.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(rgba(CYAN_PRIMARY))
                                .child(format!(
                                    "{} • {}",
                                    format_number(g.messages),
                                    format_duration_short(g.voice_minutes)
                                )),
                        ),
                )
            })
            .into_any_element()
    }

    /// Emoji reveal (matching screenshot #8: glowing animated emoji showcase left + big count & top 5 buttons right).
    fn render_cp_emoji_reveal(&self, state: &CheckpointState, cx: &mut Context<Self>) -> AnyElement {
        let emojis: Vec<&EmojiStatEntry> = state.stats.emojis.iter().take(5).collect();
        let active_idx = state
            .active_emoji_idx
            .min(emojis.len().saturating_sub(1));
        let active_emoji = emojis.get(active_idx).copied();
        let active_pic = active_emoji.and_then(|e| self.images.get(&checkpoint_emoji_key(e)).cloned());
        let top_pct = top_percent(state.stats.emojis_percentile);
        let float_y = state.float_offset_y();

        div()
            .w_full()
            .max_w(px(880.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(44.))
            // Left: glowing animated Emoji Showcase Cube
            .child(
                div()
                    .w(px(280.))
                    .h(px(280.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .mt(px(float_y))
                            .size(px(220.))
                            .rounded(px(22.))
                            .bg(rgba(0x051014ff))
                            .border_2()
                            .border_color(rgba(CYAN_PRIMARY))
                            .shadow(vec![BoxShadow {
                                color: hsla(0.52, 0.9, 0.55, 0.35),
                                offset: point(px(0.), px(12.)),
                                blur_radius: px(36.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if let Some(p) = active_pic {
                                img(p)
                                    .size(px(148.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .text_size(px(96.))
                                    .child(
                                        active_emoji
                                            .map(|e| e.name.clone())
                                            .unwrap_or_else(|| "🔥".to_owned()),
                                    )
                                    .into_any_element()
                            }),
                    ),
            )
            // Right: big count + subtitle + Top 5 clickable emoji pills
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("msg_react", 18., "--white"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(cp_str("ZTDCIv").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(84.))
                            .line_height(px(88.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(animated_number(
                                if state.stats.has_personal {
                                    state.stats.emojis_sent
                                } else {
                                    state.stats.global_emojis_sent
                                },
                                state.count_progress(),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .text_color(rgba(0xdfdfdfdd))
                            .child(if let Some(p) = top_pct {
                                cp_fmt("I1qKWG", &[("percent", &p.to_string())])
                            } else {
                                cp_str("NFptic").to_owned()
                            }),
                    )
                    .when(!emojis.is_empty(), |col| {
                        col.child(div().mt(px(6.)).flex().items_center().gap(px(10.)).children(
                            emojis.into_iter().enumerate().map(|(i, e)| {
                                let sel = i == active_idx;
                                let pic = self.images.get(&checkpoint_emoji_key(e)).cloned();
                                div()
                                    .id(SharedString::from(format!("cp-emoji-btn-{i}")))
                                    .relative()
                                    .size(px(58.))
                                    .rounded(px(10.))
                                    .bg(if sel {
                                        rgba(0x34e2f133)
                                    } else {
                                        rgba(LAB_TILE_BG)
                                    })
                                    .border_2()
                                    .border_color(if sel {
                                        rgba(CYAN_PRIMARY)
                                    } else {
                                        rgba(0xffffff22)
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(if let Some(p) = pic {
                                        img(p)
                                            .size(px(36.))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element()
                                    } else {
                                        div()
                                            .text_size(px(26.))
                                            .child(e.name.clone())
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .absolute()
                                            .bottom(px(2.))
                                            .right(px(5.))
                                            .text_size(px(10.))
                                            .font_weight(FontWeight(800.))
                                            .text_color(rgba(CYAN_PRIMARY))
                                            .child(format!("{}", i + 1)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(cp) = this.checkpoint_2026.as_mut() {
                                            cp.active_emoji_idx = i;
                                            cp.play_sfx("cp26-click", SFX_CLICK_URL);
                                        }
                                        cx.notify();
                                    }))
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }

    /// Games reveal: big games count + top games cover cards.
    fn render_cp_games_reveal(&self, state: &CheckpointState) -> AnyElement {
        let games: Vec<&GameStatEntry> = state.stats.games.iter().take(4).collect();
        div()
            .w_full()
            .max_w(px(880.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("bot_game_controller", 18., "--white"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CHECKPOINT_WHITE))
                            .child(cp_str("HM2fjf").to_uppercase()),
                    ),
            )
            .child(
                div()
                    .text_size(px(84.))
                    .line_height(px(88.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(CYAN_PRIMARY))
                    .child(animated_number(state.stats.games_played, state.count_progress())),
            )
            .when(!games.is_empty(), |col| {
                col.child(div().flex().flex_wrap().justify_center().gap(px(14.)).children(
                    games.into_iter().enumerate().map(|(rank, g)| {
                        let pic = self.images.get(&format!("cp-game:{}", g.id)).cloned();
                        div()
                            .w(px(176.))
                            .p(px(12.))
                            .rounded(px(12.))
                            .bg(rgba(LAB_PANEL_BG))
                            .border_1()
                            .border_color(if rank == 0 {
                                rgba(CYAN_PRIMARY)
                            } else {
                                rgba(0x34e2f144)
                            })
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .child(if let Some(p) = pic {
                                img(p)
                                    .size(px(116.))
                                    .rounded(px(10.))
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(116.))
                                    .rounded(px(10.))
                                    .bg(rgba(0x1482a744))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("bot_game_controller", 40., "--white"))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .text_center()
                                    .truncate()
                                    .w_full()
                                    .child(format!("#{} {}", rank + 1, g.name)),
                            )
                            .when(g.sessions > 0, |c| {
                                c.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgba(CYAN_PRIMARY))
                                        .child(format!("{} sessions", g.sessions)),
                                )
                            })
                    }),
                ))
            })
            .into_any_element()
    }

    /// Game time reveal with official trophy/calendar PNG art.
    fn render_cp_gametime_reveal(&self, state: &CheckpointState) -> AnyElement {
        let days = if state.stats.has_personal {
            state.stats.days_played
        } else {
            state.stats.global_users_played_every_day
        };
        let top_pct = top_percent(state.stats.days_played_percentile);
        let art = self.images.get(GAMETIME_ART_KEY).cloned();
        let sub = if let Some(p) = top_pct {
            cp_fmt(
                "4FXB/m",
                &[("numDays", &days.to_string()), ("percent", &p.to_string())],
            )
        } else if state.stats.has_personal {
            cp_fmt("iCKjh6", &[("numDays", &days.to_string())])
        } else {
            cp_fmt("N32w+2", &[("numUsers", &format_number(days))])
        };

        div()
            .w_full()
            .max_w(px(820.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(40.))
            .when_some(art, |row, p| {
                row.child(
                    img(p)
                        .mt(px(state.float_offset_y()))
                        .size(px(220.))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("field_calendar", 18., "--white"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(
                                        if state.stats.has_personal {
                                            cp_str("4N5p4D")
                                        } else {
                                            cp_str("dx4+NI")
                                        }
                                        .to_uppercase(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(84.))
                            .line_height(px(88.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(animated_number(days, state.count_progress())),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .text_color(rgba(0xdfdfdfdd))
                            .child(sub),
                    ),
            )
            .into_any_element()
    }

    /// Sleek 2-column Customization Lab (matching screenshots #2, #4, #7, #9):
    /// Open glowing dark stage with big floating 340px character on left, clean dark 5-column picker panel on right.
    #[allow(clippy::too_many_arguments)]
    fn render_cp_lab_slide(
        &self,
        state: &CheckpointState,
        icon_name: &'static str,
        stat_label: &str,
        stat_value: String,
        top_pct: Option<u32>,
        tab: TraitTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let float_y = state.float_offset_y();
        let pulse = state.trait_pulse();
        let glow_alpha = ((0.18 + pulse * 0.45) * 255.0).round() as u32;

        div()
            .w_full()
            .max_w(px(1040.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(36.))
            // Left: Open 3D-feel Lab Spotlight Stage (no clunky card border!)
            .child(
                div()
                    .flex_1()
                    .h(px(480.))
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    // Glowing cyan platform floor disc
                    .child(
                        div()
                            .absolute()
                            .bottom(px(38.))
                            .w(px(260.))
                            .h(px(28.))
                            .rounded_full()
                            .bg(rgba((CYAN_PRIMARY & 0xffffff00) | glow_alpha)),
                    )
                    .child(
                        div()
                            .mt(px(float_y))
                            .child(self.render_checkpoint_character(&state.traits, 340.)),
                    ),
            )
            // Right: Sleek dark Lab Customization Panel
            .child(
                div()
                    .w(px(440.))
                    .p(px(22.))
                    .rounded(px(16.))
                    .bg(rgba(LAB_PANEL_BG))
                    .border_1()
                    .border_color(rgba(0x34e2f133))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    // Compact stat header (Top % pill + big cyan number + icon label)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .when_some(top_pct, |col, pct| {
                                col.child(
                                    div()
                                        .w(px(74.))
                                        .px(px(8.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .bg(rgba(CYAN_PRIMARY))
                                        .text_size(px(11.))
                                        .font_weight(FontWeight(800.))
                                        .text_color(rgba(0x000000ff))
                                        .text_center()
                                        .child(cp_fmt("fOGKA4", &[("percent", &pct.to_string())])),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(36.))
                                            .line_height(px(40.))
                                            .font_weight(FontWeight(800.))
                                            .text_color(rgba(CYAN_PRIMARY))
                                            .child(stat_value),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(icon(icon_name, 14., "--white"))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(rgba(0xdfdfdfcc))
                                                    .child(stat_label.to_uppercase()),
                                            ),
                                    ),
                            ),
                    )
                    .child(self.render_trait_grid(state, tab, cx)),
            )
            .into_any_element()
    }

    /// 5-column trait thumbnail grid + official bottom detail bar (Name + Rarity pill + Unlock description).
    fn render_trait_grid(
        &self,
        state: &CheckpointState,
        tab: TraitTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opts = options_for_tab(tab, state.traits.outfit);
        let selected_id = state.traits.selected_for(tab);
        let kind = tab_kind(tab);
        let earned_count = opts
            .iter()
            .filter(|o| {
                o.rarity.is_some()
                    && option_status(
                        tab,
                        o,
                        &state.stats,
                        state.has_nitro,
                        state.saved_character.as_ref(),
                    ) == OptionStatus::Unlocked
            })
            .count();
        let total_count = opts.iter().filter(|o| o.rarity.is_some()).count();
        let detail_opt = state
            .hovered_trait_id
            .and_then(|hid| opts.iter().find(|o| o.id == hid).copied())
            .or_else(|| opts.iter().find(|o| o.id == selected_id).copied());

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(format!("{earned_count}/{total_count}")),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(600.))
                            .text_color(rgba(0xdfdfdfcc))
                            .child(tab.earned_suffix()),
                    ),
            )
            // 5-column crisp square grid (matching screenshots #2, #4, #7, #9!)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(opts.into_iter().map(|opt| {
                        let status = option_status(
                            tab,
                            opt,
                            &state.stats,
                            state.has_nitro,
                            state.saved_character.as_ref(),
                        );
                        let is_selected = opt.id == selected_id;
                        let is_locked = status == OptionStatus::Locked;
                        let is_nitro_locked = status == OptionStatus::NitroLocked;
                        let oid = opt.id;
                        let pic = self.images.get(&thumb_key(kind, oid)).cloned();

                        div()
                            .id(SharedString::from(format!("cp-opt-{kind}-{oid}")))
                            .relative()
                            .size(px(72.))
                            .rounded(px(10.))
                            .border_2()
                            .border_color(if is_selected {
                                rgba(CYAN_PRIMARY)
                            } else {
                                rgba(0xffffff1a)
                            })
                            .bg(if is_selected {
                                rgba(0x34e2f128)
                            } else {
                                rgba(LAB_TILE_BG)
                            })
                            .when(is_locked || is_nitro_locked, |d| d.opacity(0.4))
                            .when(!is_locked, |d| {
                                d.hover(|s| s.border_color(rgba(0x34e2f1aa)))
                                    .cursor_pointer()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                                if let Some(cp) = this.checkpoint_2026.as_mut() {
                                    cp.hovered_trait_id = inside.then_some(oid);
                                }
                                cx.notify();
                            }))
                            .child(if let Some(p) = pic {
                                img(p)
                                    .size(px(58.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight(700.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .text_center()
                                    .px(px(4.))
                                    .child(opt.display_name())
                                    .into_any_element()
                            })
                            .when_some(opt.rarity, |tile, r| {
                                if r == Rarity::Nitro {
                                    tile.child(
                                        div()
                                            .absolute()
                                            .bottom(px(4.))
                                            .right(px(4.))
                                            .child(icon("nitro_wheel", 12., "--white")),
                                    )
                                } else {
                                    tile.child(
                                        div()
                                            .absolute()
                                            .bottom(px(5.))
                                            .right(px(5.))
                                            .size(px(8.))
                                            .rounded_full()
                                            .bg(rgba(r.color_rgba())),
                                    )
                                }
                            })
                            .when(!is_locked, |tile| {
                                tile.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(cp) = this.checkpoint_2026.as_mut() {
                                        cp.traits.set_for(tab, oid);
                                        cp.trait_changed_at = Instant::now();
                                        cp.play_sfx("cp26-click", SFX_CLICK_URL);
                                    }
                                    this.request_checkpoint_assets(cx);
                                    cx.notify();
                                }))
                            })
                    })),
            )
            // Official bottom detail footer: Trait name + colored Rarity badge + unlock reason
            .when_some(detail_opt, |col, opt| {
                let st = option_status(
                    tab,
                    opt,
                    &state.stats,
                    state.has_nitro,
                    state.saved_character.as_ref(),
                );
                let desc = unlock_description(tab, opt, st);
                col.child(
                    div()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(rgba(0xffffff18))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(rgba(CHECKPOINT_WHITE))
                                        .child(opt.display_name()),
                                )
                                .when_some(opt.rarity, |rbox, r| {
                                    rbox.child(
                                        div()
                                            .px(px(7.))
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .bg(rgba(r.color_rgba()))
                                            .text_size(px(10.))
                                            .font_weight(FontWeight(800.))
                                            .text_color(rgba(0x000000ff))
                                            .child(cp_str(r.label_key()).to_uppercase()),
                                    )
                                }),
                        )
                        .when(!desc.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgba(0xdfdfdfaa))
                                    .child(desc),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn render_cp_squad(&self, state: &CheckpointState, cx: &mut Context<Self>) -> AnyElement {
        let sk = state.stats.sidekick.as_ref();
        let sk_name = sk
            .map(|s| s.user.display_name().to_owned())
            .unwrap_or_else(|| "-".to_owned());
        let sk_id = sk.map(|s| s.user.id.clone()).unwrap_or_default();
        let sent = state.sidekick_dm_sent;
        let sending = state.sidekick_dm_sending;
        let dm_label = if sent {
            dc_intl::t("fjcCk5").to_owned()
        } else {
            let formatted = dc_intl::format("0ZQw/X", &[("name", sk_name.as_str().into())]);
            if formatted.is_empty() {
                dc_intl::t("oeb1vg").to_owned()
            } else {
                formatted
            }
        };

        div()
            .w(px(620.))
            .p(px(28.))
            .rounded(px(16.))
            .bg(rgba(LAB_PANEL_BG))
            .border_1()
            .border_color(rgba(0x34e2f144))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("friends_header", 18., "--white"))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CYAN_PRIMARY))
                            .child(cp_str("OSo1fB").to_uppercase()),
                    ),
            )
            .child(
                div()
                    .text_size(px(15.))
                    .text_color(rgba(0xdfdfdfcc))
                    .text_center()
                    .child(cp_str("6RSp5q")),
            )
            .when(!state.stats.squad.is_empty(), |col| {
                col.child(div().flex().items_center().gap(px(16.)).children(
                    state.stats.squad.iter().take(4).map(|u| {
                        let pic = self.images.get(&format!("cp-user:{}", u.id)).cloned();
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .child(if let Some(p) = pic {
                                img(p)
                                    .size(px(56.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgba(CYAN_PRIMARY))
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(56.))
                                    .rounded_full()
                                    .bg(rgba(0x1482a744))
                                    .border_2()
                                    .border_color(rgba(CYAN_PRIMARY))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight(800.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(
                                        u.display_name()
                                            .chars()
                                            .next()
                                            .unwrap_or('?')
                                            .to_uppercase()
                                            .to_string(),
                                    )
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(rgba(CHECKPOINT_WHITE))
                                    .child(u.display_name().to_owned()),
                            )
                    }),
                ))
            })
            .when_some(sk, |col, sidekick| {
                let sk_uid = sk_id.clone();
                let sk_pic = self.images.get(&format!("cp-user:{sk_uid}")).cloned();
                col.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(13.))
                        .font_weight(FontWeight(800.))
                        .text_color(rgba(CYAN_PRIMARY))
                        .child(cp_str("X4EiRH").to_uppercase()),
                )
                .when_some(sk_pic, |c, p| {
                    c.child(
                        img(p)
                            .size(px(72.))
                            .rounded_full()
                            .border_2()
                            .border_color(rgba(CYAN_PRIMARY)),
                    )
                })
                .child(
                    div()
                        .text_size(px(32.))
                        .font_weight(FontWeight(800.))
                        .text_color(rgba(CHECKPOINT_WHITE))
                        .child(format!("@{sk_name}")),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(rgba(0xdfdfdfcc))
                        .child(format!(
                            "{} {} • {} {}",
                            format_number(sidekick.messages),
                            dc_intl::t("OIgYlQ"),
                            format_duration_short(sidekick.voice_minutes),
                            cp_str("3/T12E")
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .pt(px(6.))
                        .child(
                            div()
                                .id("checkpoint-sidekick-dm")
                                .h(px(38.))
                                .px(px(14.))
                                .rounded(px(8.))
                                .bg(rgba(CYAN_PRIMARY))
                                .when(sent || sending || sk_uid.is_empty(), |d| d.opacity(0.6))
                                .when(!sent && !sending && !sk_uid.is_empty(), |d| {
                                    d.cursor_pointer()
                                })
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight(700.))
                                .text_color(rgba(0x000000ff))
                                .child(dm_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if sk_uid.is_empty() {
                                        return;
                                    }
                                    if let Some(cp) = this.checkpoint_2026.as_mut() {
                                        if cp.sidekick_dm_sent || cp.sidekick_dm_sending {
                                            return;
                                        }
                                        cp.sidekick_dm_sending = true;
                                    }
                                    let _ = this.requests.send(Request::Rest {
                                        key: Some(KEY_SIDEKICK_DM_CHANNEL.to_owned()),
                                        method: reqwest::Method::POST,
                                        route: "/users/@me/channels".to_owned(),
                                        body: Some(json!({ "recipient_id": sk_uid })),
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("checkpoint-gift-nitro")
                                .h(px(38.))
                                .px(px(14.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgba(CYAN_PRIMARY))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon("nitro_wheel", 15., "--white"))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(rgba(CHECKPOINT_WHITE))
                                        .child(dc_intl::t("Ve9Ge6")),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_checkpoint_2026();
                                    this.open_nitro(cx);
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_cp_finalize(&self, state: &CheckpointState, cx: &mut Context<Self>) -> AnyElement {
        let mut tabs = vec![TraitTab::Base];
        if state.traits.outfit != 0 {
            tabs.push(TraitTab::OutfitColor);
        }
        tabs.extend([
            TraitTab::Face,
            TraitTab::Outfit,
            TraitTab::Hat,
            TraitTab::Shoes,
            TraitTab::Wearable,
            TraitTab::Aura,
        ]);
        let active_tab = if tabs.contains(&state.active_finalize_tab) {
            state.active_finalize_tab
        } else {
            TraitTab::Base
        };
        let float_y = state.float_offset_y();

        div()
            .w_full()
            .max_w(px(1040.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(36.))
            .child(
                div()
                    .flex_1()
                    .h(px(480.))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .absolute()
                            .bottom(px(38.))
                            .w(px(260.))
                            .h(px(28.))
                            .rounded_full()
                            .bg(rgba(0x34e2f133)),
                    )
                    .child(
                        div()
                            .mt(px(float_y))
                            .child(self.render_checkpoint_character(&state.traits, 350.)),
                    ),
            )
            .child(
                div()
                    .w(px(440.))
                    .p(px(22.))
                    .rounded(px(16.))
                    .bg(rgba(LAB_PANEL_BG))
                    .border_1()
                    .border_color(rgba(0x34e2f133))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(CHECKPOINT_WHITE))
                            .child(cp_str("q2nj/Z")),
                    )
                    .child(div().flex().flex_wrap().gap(px(6.)).children(
                        tabs.into_iter().map(|tab| {
                            let sel = tab == active_tab;
                            div()
                                .id(SharedString::from(format!("cp-tab-{:?}", tab)))
                                .h(px(30.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(if sel {
                                    rgba(CYAN_PRIMARY)
                                } else {
                                    rgba(0xffffff22)
                                })
                                .bg(if sel {
                                    rgba(0x34e2f133)
                                } else {
                                    rgba(LAB_TILE_BG)
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .font_weight(FontWeight(700.))
                                .text_color(rgba(CHECKPOINT_WHITE))
                                .child(cp_str(tab.label_key()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(cp) = this.checkpoint_2026.as_mut() {
                                        cp.active_finalize_tab = tab;
                                        cp.hovered_trait_id = None;
                                        cp.play_sfx("cp26-click", SFX_CLICK_URL);
                                    }
                                    this.request_checkpoint_assets(cx);
                                    cx.notify();
                                }))
                        }),
                    ))
                    .child(self.render_trait_grid(state, active_tab, cx)),
            )
            .into_any_element()
    }

    fn render_cp_summary(
        &self,
        state: &CheckpointState,
        palette: data::CardPalette,
    ) -> AnyElement {
        div()
            .w(px(700.))
            .p(px(28.))
            .rounded(px(18.))
            .bg(rgba(palette.primary))
            .border_2()
            .border_color(rgba(palette.shadow))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.45),
                offset: point(px(0.), px(16.)),
                blur_radius: px(40.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .items_center()
            .gap(px(26.))
            .child(
                div()
                    .mt(px(state.float_offset_y() * 0.5))
                    .child(self.render_checkpoint_character(&state.traits, 240.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(0x0b0e14bb))
                            .child(cp_str("s4qVni").to_uppercase()),
                    )
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight(800.))
                            .text_color(rgba(0x0b0e14ff))
                            .child(cp_str("ASrTAc")),
                    )
                    .child(if state.stats.has_personal {
                        let top_emoji_pic = state
                            .stats
                            .emojis
                            .first()
                            .and_then(|e| self.images.get(&checkpoint_emoji_key(e)).cloned());
                        let top_game_pic = state
                            .stats
                            .games
                            .first()
                            .and_then(|g| self.images.get(&format!("cp-game:{}", g.id)).cloned());
                        let top_guild_pic = state
                            .stats
                            .guilds
                            .first()
                            .and_then(|g| self.images.get(&format!("cp-guild:{}", g.id)).cloned());
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.))
                            .child(summary_stat_tile(
                                "chat_bubble",
                                None,
                                dc_intl::t("OIgYlQ"),
                                format_number(state.stats.messages_sent),
                            ))
                            .child(summary_stat_tile(
                                "mic",
                                None,
                                cp_str("3/T12E"),
                                format_duration_short(state.stats.voice_minutes),
                            ))
                            .child(summary_stat_tile(
                                "msg_react",
                                top_emoji_pic,
                                cp_str("ZTDCIv"),
                                format_number(state.stats.emojis_sent),
                            ))
                            .child(summary_stat_tile(
                                "bot_game_controller",
                                top_game_pic,
                                cp_str("HM2fjf"),
                                format_number(state.stats.games_played),
                            ))
                            .when_some(state.stats.guilds.first(), |row, g| {
                                row.child(summary_stat_tile(
                                    "fam_servers",
                                    top_guild_pic,
                                    dc_intl::t("7hB4kg"),
                                    g.name.clone(),
                                ))
                            })
                            .child(summary_stat_tile(
                                "field_calendar",
                                None,
                                cp_str("4N5p4D"),
                                format_number(state.stats.days_played),
                            ))
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(14.))
                            .text_color(rgba(0x0b0e14cc))
                            .child(cp_str("GL+yOs"))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_cp_share(
        &self,
        state: &CheckpointState,
        palette: data::CardPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_card = state.card_type;
        let card_opts = [
            (CheckpointCardType::Default, cp_str("DZQzJn")),
            (CheckpointCardType::CharacterOnly, cp_str("tUU3fe")),
            (CheckpointCardType::StatsOnly, cp_str("e2UHGT")),
        ];
        let mut dests: Vec<(dc_state::Id, String)> = Vec::new();
        if let Some(cid) = self.channel {
            let label = self
                .stores
                .guilds
                .iter()
                .flat_map(|guild| &guild.channels)
                .find(|c| c.id == cid)
                .map(|c| format!("#{}", c.name))
                .or_else(|| {
                    self.stores
                        .private_channels
                        .iter()
                        .find(|dm| dm.id == cid)
                        .and_then(|dm| {
                            self.stores
                                .dm_recipient(dm)
                                .map(|u| format!("@{}", u.display_name()))
                                .or_else(|| dm.name.clone())
                        })
                })
                .unwrap_or_else(|| format!("Channel {cid}"));
            dests.push((cid, label));
        }
        for dm in self.stores.private_channels.iter().take(5) {
            if dests.iter().any(|(id, _)| *id == dm.id) {
                continue;
            }
            let name = self
                .stores
                .dm_recipient(dm)
                .map(|u| format!("@{}", u.display_name()))
                .or_else(|| dm.name.clone())
                .unwrap_or_else(|| format!("DM {}", dm.id));
            dests.push((dm.id, name));
        }
        let target_ch = state
            .share_target_channel
            .or_else(|| dests.first().map(|(id, _)| *id));

        div()
            .w(px(640.))
            .p(px(28.))
            .rounded(px(16.))
            .bg(rgba(LAB_PANEL_BG))
            .border_1()
            .border_color(rgba((palette.primary & 0xffffff00) | 0x88))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .text_size(px(22.))
                    .font_weight(FontWeight(800.))
                    .text_color(rgba(CHECKPOINT_WHITE))
                    .child(dc_intl::t("RDE0Sc")),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(rgba(0xdfdfdfcc))
                    .child(cp_str("KXDPot")),
            )
            .child(div().flex().gap(px(8.)).children(card_opts.into_iter().map(
                |(ct, lbl)| {
                    let sel = active_card == ct;
                    div()
                        .id(SharedString::from(format!("cp-share-card-{}", ct.wire())))
                        .h(px(34.))
                        .px(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if sel {
                            rgba(palette.primary)
                        } else {
                            rgba(0xffffff22)
                        })
                        .bg(if sel {
                            rgba(0x34e2f133)
                        } else {
                            rgba(LAB_TILE_BG)
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight(700.))
                        .text_color(rgba(CHECKPOINT_WHITE))
                        .child(lbl)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(cp) = this.checkpoint_2026.as_mut() {
                                cp.card_type = ct;
                                cp.share_forwarded = false;
                                cp.play_sfx("cp26-click", SFX_CLICK_URL);
                            }
                            cx.notify();
                        }))
                },
            )))
            .when(!dests.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(6.))
                        .children(dests.into_iter().map(|(cid, name)| {
                            let sel = target_ch == Some(cid);
                            div()
                                .id(SharedString::from(format!("cp-share-dest-{cid}")))
                                .h(px(30.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(if sel {
                                    rgba(palette.primary)
                                } else {
                                    rgba(0xffffff22)
                                })
                                .bg(if sel {
                                    rgba(0x34e2f133)
                                } else {
                                    rgba(LAB_TILE_BG)
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(rgba(CHECKPOINT_WHITE))
                                .child(name)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(cp) = this.checkpoint_2026.as_mut() {
                                        cp.share_target_channel = Some(cid);
                                        cp.share_forwarded = false;
                                    }
                                    cx.notify();
                                }))
                        })),
                )
            })
            .child(
                div()
                    .id("checkpoint-forward-card")
                    .h(px(40.))
                    .px(px(20.))
                    .rounded(px(8.))
                    .bg(rgba(palette.primary))
                    .when(target_ch.is_none() || state.share_sending, |d| {
                        d.opacity(0.5)
                    })
                    .when(target_ch.is_some() && !state.share_sending, |d| {
                        d.cursor_pointer()
                    })
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("clips_share", 16., "--black"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight(700.))
                            .text_color(rgba(0x000000ff))
                            .child(if state.share_forwarded {
                                dc_intl::t("kwmYkt")
                            } else {
                                dc_intl::t("I3ltXO")
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(cid) = target_ch else { return };
                        let card_type = if let Some(cp) = this.checkpoint_2026.as_mut() {
                            if cp.share_sending {
                                return;
                            }
                            cp.share_sending = true;
                            cp.card_type
                        } else {
                            return;
                        };
                        let _ = this
                            .requests
                            .send(share_checkpoint_request(cid, card_type));
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_checkpoint_2026(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        match arg.trim() {
            "close" => {
                self.close_checkpoint_2026();
                cx.notify();
                "checkpoint closed".to_owned()
            }
            "summary" => {
                self.open_checkpoint_2026(cx);
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.loading = false;
                    cp.slide = CheckpointSlide::Summary;
                }
                cx.notify();
                "checkpoint opened (summary)".to_owned()
            }
            "squad" => {
                self.open_checkpoint_2026(cx);
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.loading = false;
                    cp.slide = CheckpointSlide::Squad;
                }
                cx.notify();
                "checkpoint opened (squad)".to_owned()
            }
            _ => {
                self.open_checkpoint_2026(cx);
                if let Some(cp) = self.checkpoint_2026.as_mut() {
                    cp.loading = false;
                }
                "checkpoint opened (home)".to_owned()
            }
        }
    }
}

fn summary_stat_tile(
    fallback_svg: &str,
    pic: Option<std::sync::Arc<gpui::Image>>,
    label: &str,
    value: String,
) -> AnyElement {
    div()
        .w(px(164.))
        .p(px(12.))
        .rounded(px(10.))
        .bg(rgba(0x0b0e1422))
        .border_1()
        .border_color(rgba(0x0b0e1433))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(if let Some(p) = pic {
                    img(p)
                        .size(px(22.))
                        .rounded(px(4.))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    icon(fallback_svg, 18., "--black").into_any_element()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(20.))
                        .font_weight(FontWeight(800.))
                        .text_color(rgba(0x0b0e14ff))
                        .truncate()
                        .child(value),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight(700.))
                .text_color(rgba(0x0b0e14bb))
                .child(label.to_uppercase()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_925433_slides_intl_and_requests() {
        for key in [
            "0ZQw/X", "13/7kX", "7hB4kg", "I0v0Qv", "I3ltXO", "K3lovD", "OIgYlQ", "PDTjLN",
            "PoWNfe", "R3BPH+", "RDE0Sc", "URyqtP", "Ve9Ge6", "YqAjXy", "cpT0Cq", "fjcCk5",
            "i4jeWR", "kwmYkt", "oeb1vg", "sMOuuS", "w4m945",
        ] {
            assert!(dc_intl::has_key(key), "missing 925433 key {key}");
        }
        assert_eq!(CheckpointSlide::Home.next(), Some(CheckpointSlide::VoiceStats));
        assert_eq!(CheckpointSlide::Home.prev(), None);
        assert_eq!(CheckpointSlide::Share.next(), None);
        assert!(matches!(
            fetch_checkpoint_request(),
            Request::Rest { route, .. } if route == "/checkpoint"
        ));
        assert!(matches!(
            complete_checkpoint_request(&CheckpointTraits::default()),
            Request::Rest { route, body: Some(b), .. }
                if route == "/checkpoint/complete" && b["base"] == 1 && b["face"] == 1
        ));
        assert!(matches!(
            reset_checkpoint_request(),
            Request::Rest { route, .. } if route == "/checkpoint/reset"
        ));
        assert!(matches!(
            share_checkpoint_request(123, CheckpointCardType::CharacterOnly),
            Request::Rest { route, body: Some(b), .. }
                if route == "/channels/123/messages" && b["checkpoint_card_type"] == 1
        ));
    }

    #[test]
    fn checkpoint_character_layer_order_and_stats_parsing() {
        let normal = CheckpointTraits {
            base: 1,
            face: 1,
            outfit: 1,
            hat: 1,
            shoes: 1,
            wearable: 2,
            aura: 1,
        };
        let layers = character_layers(&normal);
        assert!(layers[0].0.starts_with("cp-layer:base:"));
        let wings = CheckpointTraits {
            wearable: 1,
            ..normal
        };
        let wing_layers = character_layers(&wings);
        assert!(wing_layers[0].0.starts_with("cp-layer:wearable:"));

        let parsed = CheckpointStats::from_response(
            &json!({
                "stats": {
                    "voice": { "total_voice_minutes": 342.4, "total_voice_minutes_percentile": 84.0 },
                    "messages": { "num_messages_sent": 1500, "num_messages_sent_percentile": 96.0 },
                    "guilds": { "guilds": [{ "guild": { "id": "1", "name": "Test" }, "num_days_interacted": 120, "num_days_interacted_percentile": 72.0 }] },
                    "emojis": { "num_emojis_sent": 45, "num_emojis_sent_percentile": 40.0, "emojis": [] },
                    "games": { "total_games_played": 7, "total_games_played_percentile": 55.0, "games": [], "total_days_played": 60, "total_days_played_percentile": 91.0 },
                    "sidekick": null,
                    "users": [],
                    "power": { "power_level": 9001, "power_level_percentile": 99.0 }
                },
                "global_stats": {}
            }),
            "alice".to_owned(),
        );
        assert!(parsed.has_personal);
        assert_eq!(parsed.voice_minutes, 342);
        assert_eq!(top_percent(parsed.voice_percentile), Some(16));
        assert_eq!(top_percent(parsed.emojis_percentile), None);
        assert_eq!(parsed.guilds[0].name, "Test");
    }

    #[test]
    fn checkpoint_svg_icons_exist_and_cdn_urls_match_official() {
        let icons_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        for name in [
            "checkpoint",
            "modal_close",
            "clips_back",
            "clips_share",
            "mic",
            "chat_bubble",
            "fam_servers",
            "msg_react",
            "bot_game_controller",
            "field_calendar",
            "friends_header",
            "nitro_wheel",
            "vm_voice_x",
            "vm_voice_low",
            "sound_speaker",
        ] {
            let path = icons_dir.join(format!("{name}.svg"));
            assert!(path.exists(), "missing checkpoint SVG icon: {}", path.display());
        }

        let game = GameStatEntry {
            id: "1124351960078897173".to_owned(),
            name: "Example".to_owned(),
            icon_hash: Some("iconhash".to_owned()),
            cover_hash: Some("856dae14568a28ff044e1672fd4c81f3".to_owned()),
            sessions: 9,
        };
        assert_eq!(
            checkpoint_game_cover_url(&game).as_deref(),
            Some(
                "https://cdn.discordapp.com/app-icons/1124351960078897173/856dae14568a28ff044e1672fd4c81f3.webp?size=300&keep_aspect_ratio=true"
            )
        );

        let unicode_emoji = EmojiStatEntry {
            id: None,
            name: "🔥".to_owned(),
            animated: false,
        };
        let url = checkpoint_emoji_url(&unicode_emoji).expect("unicode emoji resolves to twemoji");
        assert!(url.contains("/assets/") && url.ends_with(".svg"), "{url}");

        let default_av = checkpoint_user_avatar_url("123456789", None).expect("default avatar");
        assert!(default_av.starts_with("https://cdn.discordapp.com/embed/avatars/"));
    }
}
