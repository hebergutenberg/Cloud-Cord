//! Where the built-in plugins (`crate::plugins`) act on the chat. Not part of the pinned client.

mod account_panel;
pub(in crate::ui) mod add_attachments;
mod alt_krisp_switch;
pub(in crate::ui) use alt_krisp_switch::noise_popout_off;
pub(in crate::ui) mod always_animate;
pub(in crate::ui) mod animalese;
pub(in crate::ui) mod at_someone;
mod auto_dnd_while_playing;
pub(in crate::ui) mod auto_jump_to_message;
pub(in crate::ui) mod auto_zipper;
mod better_activities;
mod better_audio_player;
pub(in crate::ui) mod better_backreading;
pub(in crate::ui) mod better_ban_reasons;
mod better_folders;
mod better_forwards;
mod better_gif_alt_text;
pub(in crate::ui) mod better_image_editor;
pub(in crate::ui) mod better_invites;
pub(in crate::ui) mod better_mutual_servers;
pub(in crate::ui) mod better_sessions;
mod blur_nsfw;
pub(in crate::ui) mod clean_channel_name;
pub(in crate::ui) mod clickable_roles;
pub(in crate::ui) mod client_side_block;
pub(in crate::ui) mod command_palette;
mod content_warning;
pub(in crate::ui) mod copy_file_contents;
pub(in crate::ui) mod copy_profile_colors;
pub(in crate::ui) mod copy_status_urls;
pub(in crate::ui) mod cursor_buddy;
pub(in crate::ui) mod custom_folder_icons;
pub(crate) mod custom_sounds;
pub(in crate::ui) mod custom_status_timeouts;
mod custom_timestamps;
pub(in crate::ui) use custom_timestamps::{custom_header_time, custom_tooltip_time};
pub(in crate::ui) mod banners_everywhere;
pub(in crate::ui) mod client_theme;
pub(in crate::ui) mod custom_user_colors;
mod dataset_cache;
pub(in crate::ui) mod dearrow;
pub(in crate::ui) mod declutter;
pub(in crate::ui) mod decode_base64;
pub(in crate::ui) mod discord_dev_banner;
pub(in crate::ui) mod drag_favorite_emotes;
pub(in crate::ui) mod draft_navigator;
pub(in crate::ui) mod dragify;
pub(in crate::ui) mod duplicate_category;
pub(in crate::ui) mod equi_tweaks;
pub(in crate::ui) mod equicord_toolbox;
pub(in crate::ui) mod equissant;
pub(in crate::ui) mod exit_sounds;
pub(in crate::ui) mod export_messages;
pub(in crate::ui) mod fake_profile_themes;
pub(in crate::ui) mod fast_delete_channels;
pub(in crate::ui) mod favorite_anything;
pub(in crate::ui) mod file_upload;
pub(in crate::ui) mod find_reply;
pub(in crate::ui) mod fix_spotify_embeds;
pub(in crate::ui) mod follow_voice_user;
pub(in crate::ui) mod font_loader;
pub(in crate::ui) mod friend_codes;
pub(in crate::ui) mod ghosted;
pub(in crate::ui) mod gif_collections;
pub(in crate::ui) mod github_repos;
pub(in crate::ui) mod guild_picker_dumper;
pub(in crate::ui) mod hide_chat_buttons;
pub(in crate::ui) mod hide_media;
pub(in crate::ui) mod hide_messages;
pub(in crate::ui) mod hide_servers;
pub(in crate::ui) mod hop_on;
pub(in crate::ui) mod husk;
pub(in crate::ui) mod i_remember_you;
pub(in crate::ui) mod idle_auto_restart;
mod ignore_calls;
pub(in crate::ui) mod implicit_relationships;
pub(in crate::ui) mod in_role;
pub(in crate::ui) mod ingtoninator;
pub(crate) use ingtoninator::ingtoninator_send;
pub(in crate::ui) mod invisible_chat;
mod irc_colors;
pub(in crate::ui) mod keyboard_navigation;
pub(in crate::ui) mod keyboard_sounds;
pub(in crate::ui) mod last_active;
pub(in crate::ui) mod loading_quotes;
pub(in crate::ui) mod login_with_qr;
pub(in crate::ui) mod markdown_tables;
pub(in crate::ui) mod media_playback_speed;
pub(in crate::ui) mod mention_avatars;
pub(in crate::ui) mod message_burst;
pub(in crate::ui) mod message_fetch_timer;
pub(in crate::ui) mod message_latency;
pub(in crate::ui) mod message_link_embeds;
pub(in crate::ui) mod message_link_tooltip;
pub(in crate::ui) mod message_notifier;
pub(in crate::ui) mod message_translate;
pub(in crate::ui) mod mic_loopback_tester;
pub(in crate::ui) mod more_stickers;
pub(in crate::ui) mod moyai;
pub(in crate::ui) mod music_controls;
pub(crate) use music_controls::tidal_active as music_controls_tidal_active;
pub(in crate::ui) mod music_rich_presence;
pub(in crate::ui) mod mutual_group_dms;
pub(in crate::ui) mod new_plugins_manager;
pub(in crate::ui) mod no_mosaic;
pub(in crate::ui) mod no_profile_themes;
pub(in crate::ui) mod no_role_headers;
pub(in crate::ui) mod no_rpc;
pub(crate) use no_rpc::disabled as no_rpc_disabled;
pub(in crate::ui) mod override_forum_defaults;
pub(in crate::ui) mod party_mode;
pub(in crate::ui) mod petpet;
pub(in crate::ui) mod picture_in_picture;
mod ping_notifications;
pub(in crate::ui) mod plain_folder_icon;
mod polish_wording;
pub(crate) use polish_wording::polish_wording_send;
pub(in crate::ui) mod profile_sets;
pub(in crate::ui) mod questify;
pub(in crate::ui) mod quick_theme_switcher;
pub(in crate::ui) mod random_voice;
pub(in crate::ui) mod reaction_timestamps;
mod recent_dm_switcher;
pub(in crate::ui) mod remix_revived;
pub(in crate::ui) mod repeat_messages;
pub(in crate::ui) mod replace_google_search;
pub(in crate::ui) mod review_db;
pub(in crate::ui) mod rich_magnet_links;
pub(in crate::ui) mod rich_presence;
pub(in crate::ui) mod rpc_editor;
pub(in crate::ui) mod save_favorite_gifs;
pub(in crate::ui) mod scheduled_messages;
pub(in crate::ui) mod sekai_stickers;
pub(in crate::ui) mod shiki_codeblocks;
pub(in crate::ui) mod show_badges_in_chat;
pub(in crate::ui) mod show_me_your_name;
pub(in crate::ui) mod show_message_embeds;
pub(in crate::ui) mod show_timeout_duration;
pub(in crate::ui) mod sidebar_chat;
pub(in crate::ui) mod signature;
pub(crate) use signature::signature_send;
pub(in crate::ui) mod silence_users;
pub(in crate::ui) mod snowfall;
pub(in crate::ui) mod song_link;
pub(in crate::ui) mod song_spotlight;
pub(in crate::ui) mod startup_timings;
mod status_presets;
pub(in crate::ui) use status_presets::status_presets_on;
pub(in crate::ui) mod sticker_blocker;
pub(in crate::ui) mod sticker_paste;
pub(in crate::ui) mod streamer_mode_on;
pub(in crate::ui) mod talk_in_reverse;
pub(crate) use talk_in_reverse::talk_in_reverse_send;
pub(in crate::ui) mod tidal_embeds;
pub(in crate::ui) mod timezones;
pub(in crate::ui) mod toast_notifications;
pub(in crate::ui) mod toggle_video_bind;
pub(in crate::ui) mod translate;
pub(in crate::ui) mod unit_converter;
pub(in crate::ui) mod universal_mention;
pub(in crate::ui) mod unsuppress_embeds;
pub(in crate::ui) mod url_highlighter;
pub(in crate::ui) mod vc_narrator;
mod vc_panel_settings;
pub(in crate::ui) mod view_raw;
pub(crate) use equi_tweaks::{
    disable_holiday_notifications as equi_tweaks_disable_holiday,
    json_gateway as equi_tweaks_json_gateway,
    maybe_auto_correct_after_insert,
};
pub(crate) use font_loader::active_code_font;
pub(in crate::ui) mod voice_channel_log;
pub(in crate::ui) mod voice_chat_utilities;
pub(in crate::ui) mod voice_messages_in_background;
pub(in crate::ui) mod wait_for_slot;
pub(in crate::ui) mod whitelisted_emojis;
pub(in crate::ui) mod whos_watching;
pub(in crate::ui) mod wiggly_text;
pub(in crate::ui) mod xs_overlay;
pub(in crate::ui) use better_gif_alt_text::better_gif_alt_text;
mod better_plus_reacts;
pub(in crate::ui) use better_forwards::{
    better_forwards_follow, better_forwards_on, better_forwards_self_forward,
    better_forwards_send_pressed,
};
pub(in crate::ui) use better_plus_reacts::{better_plus_reacts_rule, better_plus_reacts_trigger};
mod better_role_context;
mod better_search;
pub(in crate::ui) use better_role_context::role_icon_format_setting;
pub(in crate::ui) use better_search::{
    better_search_filter, better_search_key, better_search_keys,
};
mod better_role_dot;
mod bigger_stream_preview;
mod block_keywords;
mod bypass_status;
pub(in crate::ui) use block_keywords::block_keywords_blocks;
mod call_timer;
pub(in crate::ui) mod channel_badges;
pub(in crate::ui) mod channel_tabs;
mod character_counter;
mod clip_upload;
pub(in crate::ui) mod clips_enhancements;
pub(in crate::ui) mod collapsible_ui;
mod custom_idle;
pub(in crate::ui) use custom_idle::custom_idle_limit;
mod custom_rpc;
mod decor;
pub(in crate::ui) use decor::{decor_decoration, decor_tag};
mod download_all;
mod equibop_stream_fixes;
pub(in crate::ui) mod friend_tags;
pub(in crate::ui) mod friendship_ranks;
pub(in crate::ui) use equibop_stream_fixes::{equibop_can_stream, equibop_screen_settings};
mod experiments;
pub(in crate::ui) use experiments::experiments_on;
mod expression_manager;
pub(in crate::ui) mod fake_nitro;
pub(crate) use expression_manager::sticker_url as expression_sticker_url;
pub(in crate::ui) use fake_nitro::fake_nitro_stream_quality;
mod fix_youtube_embeds;
pub(in crate::ui) use fix_youtube_embeds::{
    VideoDescription, toggle_video_description, video_description, youtube_embed_policy,
};
mod full_search_context;
pub(in crate::ui) use full_search_context::{full_search_context, full_search_context_items};
mod full_vc_pfp;
mod game_activity_toggle;
mod gif_maker;
pub(in crate::ui) use gif_maker::gif_maker_picker;
mod gif_provider_switcher;
pub(in crate::ui) use gif_provider_switcher::{
    PROVIDER_OPTIONS as GIF_PROVIDER_OPTIONS, gif_provider, gif_provider_badge, gif_provider_key,
    gif_provider_label, gif_provider_placeholder, gif_provider_switcher_on, set_gif_provider,
};
mod global_badges;
mod greet_sticker_picker;
pub(in crate::ui) mod home_typing;
mod ignore_activities;
mod image_filename;
pub(in crate::ui) mod jump_to;
pub(in crate::ui) use image_filename::image_filename_tip;
mod image_link;
pub(in crate::ui) use image_link::image_link_keeps_url;
mod image_zoom;
mod instant_screenshare;
pub(in crate::ui) use instant_screenshare::instant_screenshare_keybind_on;
mod jump_to_top;
mod keep_current_channel;
mod keyword_notify;
pub(in crate::ui) use keyword_notify::TAB_LABEL as KEYWORD_TAB_LABEL;
mod limitless_screenshare;
pub(in crate::ui) use limitless_screenshare::{
    limitless_fpss, limitless_resolutions, limitless_settings, limitless_stored_fps,
    limitless_stored_resolution, limitless_tile_slider, limitless_unlocked,
};
mod member_count;
mod message_clicks;
pub(in crate::ui) mod message_colors;
mod message_logger;
pub(in crate::ui) use message_logger::{
    message_logger_attachment_gray, message_logger_deleted, message_logger_highlight,
    message_logger_history, message_logger_logged, message_logger_menu, message_logger_on,
    message_logger_scope, scoped_token,
};
mod message_logger_enhanced;
pub(in crate::ui) use message_logger_enhanced::{
    IMAGE_PREFIX as MLE_IMAGE_PREFIX, message_logger_enhanced_on, message_logger_enhanced_view_open,
};
mod message_peek;
pub(in crate::ui) mod message_pronouns;
mod message_tags;
mod more_quick_reactions;
pub(in crate::ui) use more_quick_reactions::{
    grid as more_quick_grid, menu_width as more_quick_menu_width,
};
mod more_commands;
pub(crate) use more_commands::outgoing as more_commands_outgoing;
mod more_user_tags;
pub(in crate::ui) use more_user_tags::{
    hides_bot_tag as more_user_tags_hides_bot_tag,
    replaces_app_with_bot as more_user_tags_replaces_app,
};
mod mute_channel_mentions;
mod new_guild_settings;
mod no_blocked_messages;
pub(in crate::ui) use no_blocked_messages::on as no_blocked_messages_on;
mod no_reply_mention;
mod notification_title;
mod notification_volume;
pub(crate) use notification_volume::notification_volume_factor;
mod open_in_app;
pub(in crate::ui) mod pause_invites_forever;
mod permissions_viewer;
pub(in crate::ui) use permissions_viewer::{permissions_viewer, permissions_viewer_popout_open};
mod pin_dms;
mod platform_indicators;
mod plugin_commands;
mod plugin_notifications;
mod preview_message;
mod quick_reply;
mod quoter;
mod read_all;
mod relationship_notifier;
mod reply_ping_control;
mod reply_timestamp;
pub(in crate::ui) use relationship_notifier::relationship_removed_by_you;
pub(in crate::ui) use reply_timestamp::reply_timestamp;
mod role_color_everywhere;
mod screen_recorder;
mod search_fix;
pub(in crate::ui) mod secret_ringtone;
mod sed_enhanced;
mod send_timestamps;
mod server_info;
pub(in crate::ui) use search_fix::search_fix;
pub(in crate::ui) use server_info::server_info_on;
mod server_list_indicators;
mod server_search;
mod service_auth;
mod show_all_message_buttons;
mod show_connections;
pub(in crate::ui) mod show_roles_in_chat;
pub(in crate::ui) mod show_song_name;
pub(in crate::ui) use show_all_message_buttons::{
    expanded as show_all_expanded, show_all_message_buttons, unconfirmed as show_all_unconfirmed,
};
mod show_hidden_things;
pub(in crate::ui) use show_hidden_things::{
    show_hidden_invites_paused, show_hidden_mod_view, show_hidden_timeouts,
};
mod silent_message_toggle;
mod silent_typing;
pub(in crate::ui) mod sort_friends;
pub(in crate::ui) mod status_while_active;
pub(in crate::ui) use silent_typing::{silent_typing_hides_chat_bar, silent_typing_hides_dm_list};
mod split_large_messages;
mod spotify_crack;
pub(in crate::ui) use spotify_crack::spotify_keep_activity_on_idle;
pub(in crate::ui) use spotify_crack::spotify_no_auto_pause;
pub(crate) use spotify_crack::spotify_premium_forced;
mod steam_status_sync;
mod streaks;
mod streaming_codec_disabler;
pub(in crate::ui) use streaming_codec_disabler::sync_streaming_codecs;
mod super_reaction_tweaks;
mod text_replace;
pub(crate) mod title;
pub(in crate::ui) mod tone_indicators;
pub(in crate::ui) mod unread_count_badge;
pub(crate) use text_replace::text_replace_send;
mod translate_plus;
pub(in crate::ui) use translate_plus::translate_plus;
mod typing_indicator;
mod typing_tweaks;
mod user_voice_show;
pub(in crate::ui) use user_voice_show::Place as VoicePlace;
mod userpfp;
pub(in crate::ui) use userpfp::{userpfp_avatar, userpfp_live_avatar, userpfp_server_avatar};
mod usrbg;

pub(crate) fn is_streaming_public_dataset(key: &str) -> bool {
    key == usrbg::KEY || key == userpfp::KEY || key == global_badges::KEY
}

pub(crate) fn ingest_public_dataset(key: &str, url: &str, bytes: &[u8]) -> bool {
    if key == usrbg::KEY {
        return usrbg::ingest_bytes(bytes);
    }
    if key == userpfp::KEY {
        return userpfp::ingest_bytes(url, bytes);
    }
    if key == global_badges::KEY {
        return global_badges::ingest_bytes(url, bytes);
    }
    false
}
pub(in crate::ui) use usrbg::{usrbg_banner, usrbg_voice_background};
mod unlocked_avatar_zoom;
pub(in crate::ui) use unlocked_avatar_zoom::crop_max_zoom;
mod valid_reply;
mod valid_user;
mod view_icons;
mod voice_message_transcriber;
pub(in crate::ui) use voice_message_transcriber::{transcriber_button, transcriber_embed};
mod voice_chat_double_click;
pub(in crate::ui) use voice_chat_double_click::{
    voice_chat_double_click, voice_chat_double_click_active_now, voice_chat_double_click_mention,
};
pub(in crate::ui) mod voice_buttons;
pub(in crate::ui) mod voice_join_messages;
mod voice_messages;
pub(in crate::ui) mod voice_rejoin;
mod voice_stats;
mod who_reacted;
mod zip_preview;

pub(in crate::ui) use account_panel::ANCHOR as ACCOUNT_PANEL_ANCHOR;
pub(in crate::ui) use always_animate::{
    Part as AnimatePart, always_animate, always_animate_enabled,
};
pub(in crate::ui) use download_all::{DOWNLOAD_ALL, download_all};

pub(super) use message_clicks::follow as follow_message_clicks;
pub(super) use message_peek::Peek;
pub(in crate::ui) use pin_dms::{
    Category as PinCategory, DEFAULT_COLOR as PIN_DEFAULT_COLOR, PinCategoryDraft,
};
pub(super) use platform_indicators::{Place as PlatformPlace, mobile_status};
pub(in crate::ui) use preview_message::File as PreviewFile;
pub(in crate::ui) use role_color_everywhere::{
    Place as RolePlace, label as role_colored_label, paint as role_colored,
};
pub(in crate::ui) use voice_stats::import_totals as import_voice_totals;

use crate::plugins::State;
use dc_state::Id;
use gpui::Modifiers;
use serde_json::Value;

/// VolumeBooster (Vencord `src/plugins/volumeBooster`): the top of the User Volume slider in percent, 200 (the
/// official `maxValue` on desktop) times the multiplier.
fn user_volume_max_in(state: &State) -> u32 {
    match state.value("VolumeBooster", "multiplier").as_f64() {
        Some(multiplier) if state.is_on("VolumeBooster") => (200. * multiplier).round() as u32,
        _ => 200,
    }
}

pub(super) fn user_volume_max() -> u32 {
    if crate::plugins::bypassed() {
        return 200;
    }
    crate::plugins::with(user_volume_max_in)
}

/// The loudest factor one person may have while VolumeBooster is on: the slider's top on the slider's curve. `None`
/// while it is off, where the volume is the pinned client's (the voice engine's own limit, 2).
pub(super) fn user_volume_cap() -> Option<f32> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(user_volume_cap_in)
}

fn user_volume_cap_in(state: &State) -> Option<f32> {
    state
        .is_on("VolumeBooster")
        .then(|| super::menu_slider::perceptual_to_amplitude_raw(user_volume_max_in(state) as f32))
}

/// NoPendingCount (Vencord `src/plugins/noPendingCount`): whether a request count badge is hidden, by its setting.
fn hide_count_in(state: &State, setting: &str) -> bool {
    state.is_on("NoPendingCount") && state.value("NoPendingCount", setting) == Value::Bool(true)
}

/// NoPendingCount's `hideFriendRequestsCount`: `getPendingCount` answers 0.
pub(super) fn hide_friend_request_count() -> bool {
    hide_count("hideFriendRequestsCount")
}

/// NoPendingCount's `hideMessageRequestsCount`: the Message Requests badge is hidden, the row stays.
pub(super) fn hide_message_request_count() -> bool {
    hide_count("hideMessageRequestsCount")
}

/// NoPendingCount's `hidePremiumOffersCount`: hides unseen Nitro trial/discount offer badges.
pub(super) fn hide_premium_offers_count() -> bool {
    hide_count("hidePremiumOffersCount")
}

fn hide_count(setting: &str) -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| hide_count_in(state, setting))
}

/// UnlimitedAccounts (Equicord `src/equicordplugins/unlimitedAccounts`): how many accounts the switcher keeps,
/// `getMaxAccounts` (0 is no limit), or the official five.
fn max_accounts_in(state: &State) -> usize {
    if !state.is_on("UnlimitedAccounts") {
        return super::account_switcher::MAX_ACCOUNTS;
    }
    match state
        .value("UnlimitedAccounts", "maxAccounts")
        .as_f64()
        .unwrap_or(0.) as usize
    {
        0 => usize::MAX,
        most => most,
    }
}

pub(super) fn max_accounts() -> usize {
    if crate::plugins::bypassed() {
        return super::account_switcher::MAX_ACCOUNTS;
    }
    crate::plugins::with(max_accounts_in)
}

/// AlwaysTrust (Vencord `src/plugins/alwaysTrust`, its `domain` setting): `isTrustedDomain` answers yes for every web
/// address. Other protocols still ask.
fn trust_every_link_in(state: &State) -> bool {
    state.is_on("AlwaysTrust") && state.value("AlwaysTrust", "domain") == Value::Bool(true)
}

pub(super) fn trust_every_link() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(trust_every_link_in)
}

/// CopyUserURLs (Vencord `src/plugins/copyUserURLs`): "Copy User URL" at the end of a user's context menu.
pub(super) fn with_user_url_row(
    mut items: Vec<super::context_menu::Entry>,
    user: Option<Id>,
) -> Vec<super::context_menu::Entry> {
    if user.is_some() && !crate::plugins::bypassed() && crate::plugin_on!("CopyUserURLs") {
        items.push(super::context_menu::Entry::Separator);
        items.push(super::context_menu::Entry::Row(
            super::context_menu::Row::new(
                super::context_menu::Act::CopyLink,
                "Copy User URL".to_owned(),
            )
            .icon("menu_copy_message_link"),
        ));
    }
    items
}

/// SendTimestamps (Vencord `src/plugins/sendTimestamps`): `replaceMessageContents` while it is on
/// (`plugins::outgoing_send`).
pub(crate) fn send_timestamps_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(send_timestamps_on_in)
}

fn send_timestamps_on_in(state: &State) -> bool {
    state.is_on("SendTimestamps")
        && state.value("SendTimestamps", "replaceMessageContents") == Value::Bool(true)
}

/// WriteUpperCase (Equicord `src/equicordplugins/writeUpperCase`): its `blockedWords`, while it is on
/// (`plugins::outgoing_send`).
pub(crate) fn write_upper_case_words() -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| {
        state.is_on("WriteUpperCase").then(|| {
            state
                .value("WriteUpperCase", "blockedWords")
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
    })
}

/// BetterPollDetails (Equicord `src/equicordplugins/betterPollDetails`): an open poll shows its counts before you vote
/// (`ui/poll.rs`).
pub(super) fn better_poll_details() -> bool {
    crate::plugin_on!("BetterPollDetails")
}

/// InviteDefaults (Equicord `src/equicordplugins/inviteDefaults`): the Create Invite modal starts with these
/// `maxAge`, `maxUses` and `temporary` (seconds, uses, temporary membership) in place of 30 days, no limit and off.
fn invite_defaults_in(state: &State) -> Option<(u64, u64, bool)> {
    if !state.is_on("InviteDefaults") {
        return None;
    }
    Some((
        state
            .value("InviteDefaults", "inviteDuration")
            .as_u64()
            .unwrap_or(0),
        state
            .value("InviteDefaults", "maxUses")
            .as_u64()
            .unwrap_or(0),
        state.value("InviteDefaults", "temporaryMembership") == Value::Bool(true),
    ))
}

pub(super) fn invite_defaults() -> Option<(u64, u64, bool)> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(invite_defaults_in)
}

/// NoServerEmojis (Vencord `src/plugins/noServerEmojis`): `shouldSkip` for a server emoji (`type === 1`) of `guild`
/// in the emoji autocomplete: `shownEmojis` "onlyUnicode" skips every one, "currentServer" the other servers' ones,
/// "all" none.
fn no_server_emojis_skip_in(state: &State, guild: Id, current: Option<Id>) -> bool {
    if !state.is_on("NoServerEmojis") {
        return false;
    }
    match state.value("NoServerEmojis", "shownEmojis").as_str() {
        Some("all") => false,
        Some("currentServer") => Some(guild) != current,
        _ => true,
    }
}

pub(super) fn no_server_emojis_skip(guild: Id, current: Option<Id>) -> bool {
    !crate::plugins::bypassed()
        && crate::plugins::with(|state| no_server_emojis_skip_in(state, guild, current))
}

/// CopyEmojiMarkdown (Vencord `src/plugins/copyEmojiMarkdown`): "Copy Emoji Markdown" (the copy glyph before it) at
/// the end of the expression picker's menu for a server emoji. The original's menu returns for an emoji without an id,
/// so `copyUnicode` (the character or `:name:` for a default emoji) never comes into play there.
pub(super) fn with_copy_emoji_markdown_row(
    mut items: Vec<super::context_menu::Entry>,
    item: &super::picker::Item,
) -> Vec<super::context_menu::Entry> {
    if emoji_markdown(item).is_some() {
        items.push(super::context_menu::Entry::Row(
            super::context_menu::Row::new(
                super::context_menu::Act::PluginCopyEmojiMarkdown,
                "Copy Emoji Markdown".to_owned(),
            )
            .icon("menu_copy_text"),
        ));
    }
    items
}

/// `getEmojiMarkdown` while the plugin is on, for a server emoji (see [`with_copy_emoji_markdown_row`]).
pub(super) fn emoji_markdown(item: &super::picker::Item) -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    let copy_unicode = crate::plugins::with(|state| {
        state
            .is_on("CopyEmojiMarkdown")
            .then(|| state.value("CopyEmojiMarkdown", "copyUnicode") == Value::Bool(true))
    })?;
    emoji_markdown_of(item, copy_unicode)
}

/// `<a:name:id>` or `<:name:id>`, the name without a `~N` suffix; nothing for a default emoji, which the menu does not
/// offer (`copy_unicode` would choose between its character and `:name:`).
fn emoji_markdown_of(item: &super::picker::Item, copy_unicode: bool) -> Option<String> {
    let _ = copy_unicode;
    match item {
        super::picker::Item::Custom { id, name, animated } => {
            let name = match name.rsplit_once('~') {
                Some((base, number))
                    if !number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit()) =>
                {
                    base
                }
                _ => name.as_str(),
            };
            Some(format!(
                "<{}:{name}:{id}>",
                if *animated { "a" } else { "" }
            ))
        }
        super::picker::Item::Unicode(_) => None,
    }
}

/// CopyUserMention (Equicord `src/equicordplugins/copyUserMention`): "Copy User Mention" pushed onto a user's context
/// menu, with the at-sign glyph before the label and as the row's icon.
pub(super) fn with_user_mention_row(
    mut items: Vec<super::context_menu::Entry>,
    user: Option<Id>,
) -> Vec<super::context_menu::Entry> {
    if user.is_some() && !crate::plugins::bypassed() && crate::plugin_on!("CopyUserMention") {
        let mut row = super::context_menu::Row::new(
            super::context_menu::Act::PluginCopyUserMention,
            "Copy User Mention".to_owned(),
        )
        .icon("plugin_mention");
        row.trailing = Some("plugin_mention");
        items.push(super::context_menu::Entry::Row(row));
    }
    items
}

/// `copyToClipboard(`<@${user.id}>`)`.
pub(super) fn user_mention(user: Id) -> String {
    format!("<@{user}>")
}

pub(super) fn copy_user_mention(user: Id, cx: &mut gpui::App) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(user_mention(user)));
}

/// The URL as the original copies it: in angle brackets, so a pasted link shows no embed.
pub(super) fn user_url(user: Id) -> String {
    format!("<https://discord.com/users/{user}>")
}

pub(super) fn copy_user_url(user: Id, cx: &mut gpui::App) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(user_url(user)));
}

/// QuickMention (Vencord `src/plugins/quickMention`): its hover bar button shows where you may write (any DM, a server
/// channel with Send Messages).
pub(super) fn quick_mention(can_send: bool) -> bool {
    can_send && !crate::plugins::bypassed() && crate::plugin_on!("QuickMention")
}

/// `insertTextIntoChatInputBox(`<@${msg.author.id}> `)`.
pub(super) fn mention_text(user: Id) -> String {
    format!("<@{user}> ")
}

/// BetterUploadButton (Vencord `src/plugins/betterUploadButton`): the composer's plus uploads on a click and opens its
/// menu on a right click.
pub(super) fn better_upload_button() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("BetterUploadButton")
}

/// ColorSighted (Vencord `src/plugins/colorSighted`): status dots keep their colour but lose the shapes cut into them
/// for colour blindness (`Masks.STATUS_ONLINE` for idle, Do Not Disturb, streaming and offline).
pub(super) fn color_sighted() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("ColorSighted")
}

/// ReverseImageSearch (Vencord `src/plugins/reverseImageSearch`): its engines, in its order, and the address each
/// opens for a picture (`engine + encodeURIComponent(src)`).
pub(super) const IMAGE_SEARCH_ENGINES: &[(&str, &str)] = &[
    ("Google", "https://lens.google.com/uploadbyurl?url="),
    (
        "Yandex",
        "https://yandex.com/images/search?rpt=imageview&url=",
    ),
    ("SauceNAO", "https://saucenao.com/search.php?url="),
    ("IQDB", "https://iqdb.org/?url="),
    (
        "Bing",
        "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:",
    ),
    ("TinEye", "https://www.tineye.com/search?url="),
    ("ImgOps", "https://imgops.com/start?url="),
];

/// The last row of the submenu, which opens every engine.
pub(super) const IMAGE_SEARCH_ALL: &str = "All";

pub(super) fn reverse_image_search() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("ReverseImageSearch")
}

pub(super) fn image_search_url(engine: usize, src: &str) -> String {
    format!(
        "{}{}",
        IMAGE_SEARCH_ENGINES[engine].1,
        encode_uri_component(src)
    )
}

/// JavaScript's `encodeURIComponent`: everything but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as UTF-8 percent escapes.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// AnonymiseFileNames (Vencord `src/plugins/anonymiseFileNames`): the name an upload is sent with. `choice` is the
/// card's own switch (`None` until it is pressed: `anonymiseByDefault`), `now_ms` the local time for the Timestamp
/// and Date methods, `random` a source of indices for Random. `None` keeps the name.
pub(super) fn anonymised_name_in(
    state: &State,
    name: &str,
    choice: Option<bool>,
    now: chrono::DateTime<chrono::Local>,
    mut random: impl FnMut(usize) -> usize,
) -> Option<String> {
    const ID: &str = "AnonymiseFileNames";
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    if !choice.unwrap_or_else(|| flag("anonymiseByDefault")) {
        return None;
    }
    // The app marks a spoiler in the name; the original keeps it apart from the name, so it survives here too.
    let (spoiler, plain) = match name.strip_prefix(super::uploads::SPOILER_PREFIX) {
        Some(plain) => (true, plain),
        None => (false, name),
    };
    // `tarExtMatcher`, else the last dot.
    let tar = regex_tar(plain);
    let ext = match tar.or_else(|| plain.rfind('.')) {
        Some(at) => &plain[at..],
        None => "",
    };
    let text = |key| state.value(ID, key).as_str().unwrap_or("").to_owned();
    let stem = match state.value(ID, "method").as_i64().unwrap_or(0) {
        1 => text("consistent"),
        2 => now.timestamp_millis().to_string(),
        3 => {
            let format = text("dateFormat")
                .replace("YYYY", &now.format("%Y").to_string())
                .replace("MM", &now.format("%m").to_string())
                .replace("DD", &now.format("%d").to_string())
                .replace("HH", &now.format("%H").to_string())
                .replace("mm", &now.format("%M").to_string())
                .replace("ss", &now.format("%S").to_string())
                .replace("SSS", &format!("{:03}", now.timestamp_subsec_millis()));
            if format.is_empty() {
                now.timestamp_millis().to_string()
            } else {
                format
            }
        }
        _ => {
            const CHARS: &[u8] = b"0123456789bdfhjkmnpqrstvwxz";
            let length = state
                .value(ID, "randomisedLength")
                .as_f64()
                .unwrap_or(7.)
                .max(0.) as usize;
            (0..length)
                .map(|_| CHARS[random(CHARS.len()) % CHARS.len()] as char)
                .collect()
        }
    };
    let prefix = if spoiler || flag("spoilerMessages") {
        super::uploads::SPOILER_PREFIX
    } else {
        ""
    };
    Some(format!("{prefix}{stem}{ext}"))
}

/// `/\.tar\.\w+$/`: where a `.tar.gz`-like extension starts.
fn regex_tar(name: &str) -> Option<usize> {
    let at = name.rfind(".tar.")?;
    let rest = &name[at + 5..];
    (!rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(at)
}

/// The name an upload is sent with now (see [`anonymised_name_in`]).
pub(in crate::ui) fn anonymised_name(name: &str, choice: Option<bool>) -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    let now = chrono::Local::now();
    crate::plugins::with(|state| {
        anonymised_name_in(state, name, choice, now, |count| {
            rand::random_range(0..count.max(1))
        })
    })
}

pub(in crate::ui) fn fix_file_extension_in(state: &State, name: &str) -> String {
    if crate::plugins::bypassed()
        || !state.is_on("FixFileExtensions")
        || state.is_on("AnonymiseFileNames")
    {
        return name.to_owned();
    }
    crate::plugins::fix_file_extensions::fix_filename(name)
}

pub(in crate::ui) fn fix_file_extension(name: &str) -> String {
    crate::plugins::with(|state| fix_file_extension_in(state, name))
}

pub(in crate::ui) fn disable_cameras_blocks_video_in(state: &State) -> bool {
    !crate::plugins::bypassed() && state.is_on("DisableCameras")
}

pub(in crate::ui) fn disable_cameras_on() -> bool {
    crate::plugins::with(disable_cameras_blocks_video_in)
}

pub(in crate::ui) fn cleaner_channel_groups_on_in(state: &State) -> bool {
    !crate::plugins::bypassed() && state.is_on("CleanerChannelGroups")
}

pub(in crate::ui) fn cleaner_channel_groups_on() -> bool {
    crate::plugins::with(cleaner_channel_groups_on_in)
}

pub(in crate::ui) fn fix_codeblock_gap_on_in(state: &State) -> bool {
    !crate::plugins::bypassed() && state.is_on("FixCodeblockGap")
}

pub(in crate::ui) fn fix_codeblock_gap_on() -> bool {
    crate::plugins::with(fix_codeblock_gap_on_in)
}

pub(in crate::ui) fn frequent_quick_switcher_on_in(state: &State) -> bool {
    !crate::plugins::bypassed() && state.is_on("FrequentQuickSwitcher")
}

pub(in crate::ui) fn frequent_quick_switcher_on() -> bool {
    crate::plugins::with(frequent_quick_switcher_on_in)
}

/// Whether an upload card shows the anonymise switch, and what it says while untouched (`anonymiseByDefault`).
pub(super) fn anonymise_default() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| {
        state
            .is_on("AnonymiseFileNames")
            .then(|| state.value("AnonymiseFileNames", "anonymiseByDefault") == Value::Bool(true))
    })
}

impl super::Root {
    /// FavoriteEmojiFirst (Vencord `src/plugins/favEmojiFirst`): the favourite emoji
    /// (`isFavoriteEmojiWithoutFetchingLatest`) the emoji autocomplete puts first, while the plugin is on.
    pub(super) fn favorite_emoji_first(&self) -> Option<Vec<super::picker::Item>> {
        if crate::plugins::bypassed() || !crate::plugin_on!("FavoriteEmojiFirst") {
            return None;
        }
        Some(self.favorite_emoji_items())
    }
}

/// NoNitroUpsell (Equicord `src/equicordplugins/noNitroUpsell`): `premiumTypeOverride = 2` while it is on, so the
/// upsells, labels and hints read the account as Nitro and are left out (`Root::premium`). What may really be sent,
/// used or saved keeps the account's own tier (`Root::account_premium`, the original's `premiumTypeActual`), as
/// FakeNitro's `canUseEmotes` and `canUseStickers` read it.
pub(super) fn premium_type_override() -> Option<u64> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(premium_type_override_in)
}

pub(in crate::ui) fn premium_type_override_in(state: &State) -> Option<u64> {
    state.is_on("NoNitroUpsell").then_some(2)
}

/// VoiceDownload (Vencord `src/plugins/voiceDownload`): after a voice message's volume, a 24px download arrow
/// (`--interactive-icon-default`, `-active` under the pointer) that opens the file in the browser, as the original does
/// on the desktop app (`target: "_blank"`); the press does not reach the message.
pub(super) fn voice_download_button(url: &str, salt: usize) -> Option<gpui::AnyElement> {
    use gpui::{
        InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    };
    if crate::plugins::bypassed() || !crate::plugin_on!("VoiceDownload") {
        return None;
    }
    let url = url.to_owned();
    let over = super::motion::hovered(super::motion::key(&("voice-download", salt)));
    Some(
        gpui::div()
            .id(("voice-download", salt))
            .size(gpui::px(24.))
            .flex_none()
            .cursor_pointer()
            .child(super::motion::hover_probe(super::motion::key(&(
                "voice-download",
                salt,
            ))))
            .child(super::icon(
                "plugin_download",
                24.,
                if over {
                    "--interactive-icon-active"
                } else {
                    "--interactive-icon-default"
                },
            ))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            })
            .into_any_element(),
    )
}

/// OnePingPerDM (Vencord `src/plugins/onePingPerDM`): `isPrivateChannelRead`, whether a message may ping. Outside
/// the DMs it affects, from an ignored user, or a mention it allows, yes; else only the channel's oldest unread
/// message pings (`ReadStateStore.getOldestUnreadMessageId`, here `oldest`, the first message that came after the
/// channel's ack).
fn ping_allowed_in(
    state: &State,
    message: &Value,
    me: Id,
    channel_kind: Option<u64>,
    oldest: Option<Id>,
) -> bool {
    const ID: &str = "OnePingPerDM";
    let text = |key| state.value(ID, key).as_str().unwrap_or("").to_owned();
    let flag = |key| state.value(ID, key) == Value::Bool(true);
    let author = message["author"]["id"].as_str().unwrap_or("");
    if text("ignoreUsers")
        .split(", ")
        .filter(|id| !id.is_empty())
        .any(|id| id == author)
    {
        return true;
    }
    let affect = text("channelToAffect");
    let mentioned = message["mentions"].as_array().is_some_and(|mentions| {
        mentions
            .iter()
            .any(|user| user["id"].as_str() == Some(&me.to_string()))
    });
    if !matches!(channel_kind, Some(1 | 3))
        || (channel_kind == Some(1) && affect == "group_dm")
        || (channel_kind == Some(3) && affect == "user_dm")
        || (flag("allowMentions") && mentioned)
        || (flag("allowEveryone") && message["mention_everyone"].as_bool() == Some(true))
    {
        return true;
    }
    let id = message["id"].as_str().and_then(|id| id.parse::<Id>().ok());
    oldest.is_some() && oldest == id
}

thread_local! {
    /// Per DM, the first message that arrived after its ack (`_oldestUnreadMessageId`).
    static OLDEST_UNREAD: std::cell::RefCell<std::collections::HashMap<Id, Id>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The notification of a message with OnePingPerDM: no sound unless it may ping; with `alwaysPlaySound` the message
/// sound even where the sound setting is off. The desktop notification itself is left as it was.
pub(super) fn one_ping_per_dm(
    stores: &dc_state::Stores,
    message: &Value,
    mut decision: dc_state::notifications::Decision,
) -> dc_state::notifications::Decision {
    if crate::plugins::bypassed() {
        return decision;
    }
    crate::plugins::with(|state| {
        if !state.is_on("OnePingPerDM") || !(decision.desktop || decision.sound.is_some()) {
            return;
        }
        let Some(me) = stores.current_user.as_ref().map(|user| user.id) else {
            return;
        };
        let channel = message["channel_id"]
            .as_str()
            .and_then(|id| id.parse::<Id>().ok());
        let id = message["id"].as_str().and_then(|id| id.parse::<Id>().ok());
        let (Some(channel), Some(id)) = (channel, id) else {
            return;
        };
        let kind = stores
            .private_channels
            .iter()
            .find(|known| known.id == channel)
            .map(|known| known.kind);
        let acked = stores.read_states.acked(channel, 0);
        let oldest = OLDEST_UNREAD.with(|oldest| {
            let mut oldest = oldest.borrow_mut();
            let first = oldest.entry(channel).or_insert(id);
            if *first <= acked {
                *first = id;
            }
            *first
        });
        if !ping_allowed_in(state, message, me, kind, Some(oldest)) {
            decision.sound = None;
        } else if state.value("OnePingPerDM", "alwaysPlaySound") == Value::Bool(true) {
            decision.sound = Some("message1");
        }
    });
    decision
}

/// FixImagesQuality (Vencord `src/plugins/fixImagesQuality`, `getSrc`): an attachment picture at its own resolution.
/// In the chat the media proxy's picture without a size, scaled down only past 2000 x 1200 pixels; in the viewer, or
/// in the chat too with `originalImagesInChat`, the original file on cdn.discordapp.com. `animated` is the
/// original's `!freeze`; a frozen GIF asks for WebP. `None` leaves the app's own address.
fn fixed_image_url_in(
    state: &State,
    src: &str,
    (width, height): (u32, u32),
    animated: bool,
    modal: bool,
) -> Option<String> {
    const ID: &str = "FixImagesQuality";
    if !state.is_on(ID) || src.starts_with("data:") {
        return None;
    }
    let mut url = url::Url::parse(src).ok()?;
    if !url.path().starts_with("/attachments/") {
        return None;
    }
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "animated" && key != "width" && key != "height")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    pairs.push(("animated".to_owned(), animated.to_string()));
    if !animated && url.path().ends_with(".gif") {
        pairs.retain(|(key, _)| key != "format");
        pairs.push(("format".to_owned(), "webp".to_owned()));
    }
    let original = state.value(ID, "originalImagesInChat") == Value::Bool(true);
    if !original && !modal {
        let pixels = f64::from(width) * f64::from(height);
        let limit = 2000. * 1200.;
        if pixels > limit {
            let scale = (pixels / limit).sqrt();
            pairs.push((
                "width".to_owned(),
                (f64::from(width) / scale).round().to_string(),
            ));
            pairs.push((
                "height".to_owned(),
                (f64::from(height) / scale).round().to_string(),
            ));
        }
    } else {
        url.set_host(Some("cdn.discordapp.com")).ok()?;
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
    Some(url.to_string())
}

pub(super) fn fixed_image_url(
    src: &str,
    size: (u32, u32),
    animated: bool,
    modal: bool,
) -> Option<String> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(|state| fixed_image_url_in(state, src, size, animated, modal))
}

/// CancelFriendRequest (Equicord `src/equicordplugins/pendingFriendRequest`): an outgoing friend request can be taken
/// back from profiles: the friend button turns red and cancels it, the profile's text button says "Cancel Outgoing
/// Friend Request", and the profile's More menu ends with that row.
pub(super) fn cancel_friend_request() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("CancelFriendRequest")
}

/// MutedServersActivityBadge (Equicord `src/plugins/mutedServersActivityBadge/index.ts`):
/// keeps the server rail activity badge visible on muted servers instead of hiding it.
pub(super) fn show_muted_server_activity_badges_in(state: &State) -> bool {
    state.is_on("MutedServersActivityBadge")
}

pub(super) fn show_muted_server_activity_badges() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(show_muted_server_activity_badges_in)
}

/// The label of all three.
pub(super) const CANCEL_FRIEND_REQUEST: &str = "Cancel Outgoing Friend Request";

/// The friend button while it cancels: the profile's round button with the icon in `--status-danger`.
pub(super) fn cancel_request_round(glyph: &'static str, themed: bool, light: bool) -> gpui::Div {
    use gpui::{ParentElement, Styled, prelude::FluentBuilder as _};
    gpui::div()
        .size(gpui::px(32.))
        .rounded_full()
        .border_1()
        .border_color(gpui::hsla(0., 0., 1., 0.08))
        .bg(gpui::hsla(0., 0., 0., 0.56))
        .when(themed, |this| {
            this.backdrop_blur(gpui::px(if light { 24. } else { 36. }))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(super::icon(glyph, 16., "--status-danger"))
}

/// AlwaysTrust's `noDeleteSafety` and `confirmModal`: how a server is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeleteSafety {
    /// The pinned client's dialog: the server's name typed back.
    Official,
    /// The plugin's "Delete server?" question, no name to type.
    Confirm,
    /// Deleted at once.
    Skip,
}

fn server_delete_safety_in(state: &State) -> DeleteSafety {
    const ID: &str = "AlwaysTrust";
    if !state.is_on(ID) || state.value(ID, "noDeleteSafety") != Value::Bool(true) {
        DeleteSafety::Official
    } else if state.value(ID, "confirmModal") == Value::Bool(true) {
        DeleteSafety::Confirm
    } else {
        DeleteSafety::Skip
    }
}

pub(super) fn server_delete_safety() -> DeleteSafety {
    if crate::plugins::bypassed() {
        return DeleteSafety::Official;
    }
    crate::plugins::with(server_delete_safety_in)
}

/// RevealAllSpoilers (Vencord `src/plugins/revealAllSpoilers`): a key in `Root::revealed` that opens every spoiler of a
/// message (`(message, u32::MAX, 0)`), next to the per-spoiler keys `(message, block, start)`.
const ALL_OF_MESSAGE: (u32, usize) = (u32::MAX, 0);

/// The messages whose spoilers a press on a hidden spoiler of `message` opens too: with Ctrl its own message's (the
/// spoiler's parent), with Ctrl+Shift every message the chat holds now (`messagesWrapper`; later messages stay
/// hidden). Ctrl is `metaKey` on a Mac (`IS_MAC`).
fn reveal_all_in(state: &State, message: Id, loaded: &[Id], modifiers: Modifiers) -> Vec<Id> {
    let held = if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    };
    if !held || !state.is_on("RevealAllSpoilers") {
        return Vec::new();
    }
    if modifiers.shift {
        loaded.to_vec()
    } else {
        vec![message]
    }
}

pub(super) fn reveal_all_spoilers(
    revealed: &mut std::collections::HashSet<(Id, u32, usize)>,
    message: Id,
    loaded: &[Id],
    modifiers: Modifiers,
) {
    if crate::plugins::bypassed() {
        return;
    }
    for message in crate::plugins::with(|state| reveal_all_in(state, message, loaded, modifiers)) {
        revealed.insert((message, ALL_OF_MESSAGE.0, ALL_OF_MESSAGE.1));
    }
}

pub(super) fn all_spoilers_revealed(
    revealed: &std::collections::HashSet<(Id, u32, usize)>,
    message: Id,
) -> bool {
    !crate::plugins::bypassed() && revealed.contains(&(message, ALL_OF_MESSAGE.0, ALL_OF_MESSAGE.1))
}

/// BetterBlockedUsers (Equicord `src/equicordplugins/betterBlockedUsers`): every blocked (and every ignored) message of a
/// hidden stretch (no message shown between them, the same day) folds into the kind's first row of that stretch
/// (`mergeHiddenMessages`), so "N blocked messages" is not split by an ignored run; and a blocked person's profile
/// opens without "Show Profile?" (`isBlocked: false`; an ignored person's question stays). GAP: the search field and
/// the Show User Profile buttons of the settings' blocked users list, which the app does not have yet.
pub(in crate::ui) fn merge_hidden_messages() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("BetterBlockedUsers")
}

/// BetterBlockedUsers: no "Show Profile?" before a blocked person's profile (see `merge_hidden_messages`).
pub(in crate::ui) fn skip_blocked_prompt() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("BetterBlockedUsers")
}

/// Plugins whose settings page has a section of their own (the original's `OptionType.COMPONENT`).
pub(in crate::ui) fn has_own_section(id: &str) -> bool {
    matches!(
        id,
        "MessageTags"
            | "ClipsEnhancements"
            | "ClientTheme"
            | "ExitSounds"
            | "FakeProfileThemes"
            | "IRememberYou"
            | "SaveFavoriteGIFs"
            | "WhitelistedEmojis"
            | "USRBG"
            | "UserPFP"
            | "GlobalBadges"
            | "SearchFix"
            | "CustomRPC"
            | "LimitlessScreenshare"
            | "Decor"
            | "Streaks"
            | "VoiceMessageTranscriber"
            | "KeywordNotify"
            | "MessageLoggerEnhanced"
            | "TextReplace"
            | "InstantScreenshare"
            | "CustomSounds"
            | "NewPluginsManager"
            | "ProfileSets"
            | "BetterBackreading"
            | "Questify"
            | "QuickThemeSwitcher"
            | "StartupTimings"
            | "CursorBuddy"
            | "SongLink"
            | "Timezones"
            | "ToastNotifications"
            | "Translate"
            | "ChannelTabs"
            | "FontLoader"
            | "GifCollections"
            | "KeyboardNavigation"
            | "MessageLinkEmbeds"
            | "ReviewDB"
            | "RichPresence"
            | "VcNarrator"
            | "MoreStickers"
            | "MusicControls"
            | "LoginWithQR"
            | "SongSpotlight"
            | "BetterImageEditor"
            | "FileUpload"
    )
}

/// Optional validation error shown inside a `Kind::List` row card.
pub(in crate::ui) fn list_row_error(
    id: &str,
    key: &str,
    row: &serde_json::Value,
) -> Option<String> {
    match (id, key) {
        ("TextReplace", "regexRules") => text_replace::regex_rule_error(row),
        _ => None,
    }
}

impl super::Root {
    /// A loaded page of a channel's messages before the stores see it (`LOAD_MESSAGES_SUCCESS`): KeywordNotify marks
    /// its matches, MessageLoggerEnhanced puts its logged deleted messages back. `start`: the page reaches the
    /// channel's newest message; `end`: its first.
    /// `None` while none of them acts on it; the server's page itself stays as it came (the start cache keeps it).
    pub(in crate::ui) fn plugins_loaded_page(
        &self,
        channel: Id,
        start: bool,
        end: bool,
        page: &Value,
    ) -> Option<Value> {
        if crate::plugins::bypassed()
            || !(self.keyword_notify_tab() || message_logger_enhanced_on())
        {
            return None;
        }
        let page = self.keyword_notify_page(channel, page.clone());
        Some(self.message_logger_enhanced_page(channel, start, end, page))
    }

    /// A plugin's own section on its card: MessageTags' Registered Tags (`SettingsTagList`), ClipsEnhancements'
    /// `clipsLink` button to Clips settings.
    pub(in crate::ui) fn plugin_own_section(
        &self,
        id: &str,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use gpui::{
            InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
        };
        match id {
            "MessageTags" => Some(self.message_tags_settings(cx)),
            "USRBG" => Some(self.usrbg_settings(cx)),
            "ClientTheme" => Some(self.client_theme_settings(cx)),
            "ExitSounds" => Some(self.exit_sounds_settings(cx)),
            "FakeProfileThemes" => Some(self.fake_profile_themes_settings(cx)),
            "IRememberYou" => Some(self.i_remember_you_settings(cx)),
            "SaveFavoriteGIFs" => Some(self.save_favorite_gifs_settings(cx)),
            "WhitelistedEmojis" => Some(self.whitelisted_emojis_settings(cx)),
            "UserPFP" => Some(self.userpfp_settings(cx)),
            "GlobalBadges" => Some(self.global_badges_settings(cx)),
            "CustomRPC" => Some(self.custom_rpc_settings(cx)),
            "LimitlessScreenshare" => Some(self.limitless_screenshare_settings(cx)),
            "Decor" => Some(self.decor_settings(cx)),
            "Streaks" => Some(self.streaks_settings(cx)),
            "VoiceMessageTranscriber" => Some(self.transcriber_settings(cx)),
            "KeywordNotify" => Some(self.keyword_notify_settings(cx)),
            "MessageLoggerEnhanced" => Some(self.message_logger_enhanced_settings(cx)),
            "TextReplace" => Some(self.text_replace_settings(cx)),
            "InstantScreenshare" => Some(self.instant_screenshare_settings(cx)),
            "CustomTimestamps" => Some(self.custom_timestamps_settings(cx)),
            "CommandPalette" => Some(self.command_palette_settings(cx)),
            "DraftNavigator" => Some(self.draft_navigator_settings(cx)),
            "HideServers" => Some(self.hide_servers_settings(cx)),
            "RecentDMSwitcher" => Some(self.recent_dm_switcher_settings(cx)),
            "ScheduledMessages" => Some(self.scheduled_messages_settings(cx)),
            "ShowBadgesInChat" => Some(self.show_badges_in_chat_settings(cx)),
            "ShowMeYourName" => Some(self.show_me_your_name_settings(cx)),
            "StatusPresets" => Some(self.status_presets_settings(cx)),
            "CustomSounds" => Some(self.custom_sounds_settings(cx)),
            "NewPluginsManager" => Some(self.new_plugins_settings(cx)),
            "ProfileSets" => Some(self.profile_sets_settings(cx)),
            "BetterBackreading" => Some(self.better_backreading_settings(cx)),
            "Questify" => Some(self.questify_settings(cx)),
            "QuickThemeSwitcher" => Some(self.quick_theme_switcher_settings(cx)),
            "StartupTimings" => Some(self.startup_timings_settings(cx)),
            "CursorBuddy" => Some(self.cursor_buddy_settings(cx)),
            "SongLink" => Some(self.song_link_settings(cx)),
            "Timezones" => Some(self.timezones_settings(cx)),
            "ToastNotifications" => Some(self.toast_notifications_settings(cx)),
            "Translate" => Some(self.translate_settings(cx)),
            "ChannelTabs" => Some(self.channel_tabs_settings(cx)),
            "FontLoader" => Some(self.font_loader_settings(cx)),
            "GifCollections" => Some(self.gif_collections_settings(cx)),
            "KeyboardNavigation" => Some(self.keyboard_navigation_settings(cx)),
            "MessageLinkEmbeds" => Some(self.message_link_embeds_settings(cx)),
            "ReviewDB" => Some(self.review_db_settings(cx)),
            "RichPresence" => Some(self.rich_presence_settings(cx)),
            "VcNarrator" => Some(self.vc_narrator_settings(cx)),
            "MoreStickers" => Some(self.more_stickers_settings(cx)),
            "MusicControls" => Some(self.music_controls_settings(cx)),
            "LoginWithQR" => Some(self.login_with_qr_settings(cx)),
            "SongSpotlight" => Some(self.song_spotlight_settings(cx)),
            "BetterImageEditor" => Some(self.better_image_editor_settings(cx)),
            "FileUpload" => Some(self.file_upload_settings(cx)),
            "SearchFix" => Some(
                gpui::div()
                    .text_size(gpui::px(14.))
                    .text_color(gpui::white())
                    .child(search_fix::NOTE)
                    .into_any_element(),
            ),
            "ClipsEnhancements" => Some(
                gpui::div()
                    .id("clips-enhancements-link")
                    .h(gpui::px(38.))
                    .px(gpui::px(16.))
                    .rounded(gpui::px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(super::color("--control-primary-background-default"))
                    .hover(|style| style.bg(super::color("--control-primary-background-hover")))
                    .text_size(gpui::px(14.))
                    .text_color(super::color("--white"))
                    .child("Change FPS and duration options in Clips settings!")
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings_section("Clips", cx)))
                    .into_any_element(),
            ),
            _ => None,
        }
    }
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn batch_d_editors() -> Vec<gpui::Entity<crate::editor::Editor>> {
    let mut out = command_palette::editors();
    out.extend(draft_navigator::editors());
    out.extend(font_loader::editors());
    out.extend(gif_collections::editors());
    out.extend(keyboard_navigation::editors());
    out.extend(scheduled_messages::editors());
    out.extend(show_me_your_name::card_editors());
    out.extend(review_db::editors());
    out.extend(favorite_anything::editors());
    out.extend(more_stickers::editors());
    out.extend(sidebar_chat::editors());
    out.extend(login_with_qr::editors());
    out.extend(sekai_stickers::editors());
    out.extend(song_spotlight::editors());
    out.extend(better_image_editor::editors());
    out.extend(file_upload::editors());
    out.extend(remix_revived::editors());
    out
}

pub(super) fn action_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    primary: bool,
    disabled: bool,
) -> gpui::Stateful<gpui::Div> {
    use gpui::{
        FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::FluentBuilder as _, px,
    };
    let (bg, hover_bg, fg, border) = if primary {
        (
            "--control-primary-background-default",
            "--control-primary-background-hover",
            "--white",
            "--control-primary-background-default",
        )
    } else {
        (
            "--control-secondary-background-default",
            "--control-secondary-background-hover",
            "--control-secondary-text-default",
            "--control-secondary-border-default",
        )
    };
    div()
        .id(id.into())
        .h(px(30.))
        .px(px(12.))
        .rounded(px(6.))
        .border_1()
        .border_color(super::color(border))
        .bg(super::color(bg))
        .when(disabled, |s| s.opacity(0.5))
        .when(!disabled, |s| {
            s.cursor_pointer()
                .hover(move |st| st.bg(super::color(hover_bg)))
        })
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .font_weight(FontWeight(600.))
        .text_color(super::color(fg))
        .child(label.into())
}

pub(super) mod plugin_modal {
    use gpui::{
        AnyElement, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
        SharedString, Stateful, StatefulInteractiveElement, Styled, deferred, div,
        prelude::FluentBuilder as _, px, rgba,
    };

    pub(in crate::ui) fn shell(id: &'static str, width: f32) -> Stateful<gpui::Div> {
        div()
            .id(id)
            .occlude()
            .w(px(width))
            .max_w_full()
            .rounded(px(12.))
            .bg(super::super::color("--background-surface-high"))
            .border_1()
            .border_color(super::super::color("--border-subtle"))
            .shadow(vec![super::super::shadow_high()])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
    }

    pub(in crate::ui) fn header(
        title: impl Into<SharedString>,
        subtitle: Option<String>,
        on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> gpui::Div {
        div()
            .p(px(20.))
            .pb(px(14.))
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight(600.))
                            .text_color(super::super::color("--text-strong"))
                            .child(title.into()),
                    )
                    .when_some(subtitle, |col, sub| {
                        col.child(
                            div()
                                .text_size(px(13.))
                                .text_color(super::super::color("--text-muted"))
                                .child(sub),
                        )
                    }),
            )
            .child(
                div()
                    .id("plugin-modal-close")
                    .size(px(28.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(super::super::color("--background-mod-subtle")))
                    .child(super::super::icon("modal_close", 16., "--icon-subtle"))
                    .on_click(on_close),
            )
    }

    pub(in crate::ui) fn footer(buttons: Vec<AnyElement>) -> gpui::Div {
        div()
            .px(px(20.))
            .py(px(14.))
            .bg(super::super::color("--background-base-lower"))
            .rounded_b(px(12.))
            .border_t_1()
            .border_color(super::super::color("--border-subtle"))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .children(buttons)
    }

    pub(in crate::ui) fn primary_button(
        id: &'static str,
        label: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(34.))
            .px(px(16.))
            .rounded(px(6.))
            .bg(super::super::color("--control-primary-background-default"))
            .hover(|s| s.bg(super::super::color("--control-primary-background-hover")))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight(600.))
            .text_color(super::super::color("--white"))
            .child(label.into())
            .on_click(on_click)
            .into_any_element()
    }

    pub(in crate::ui) fn secondary_button(
        id: &'static str,
        label: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(34.))
            .px(px(14.))
            .rounded(px(6.))
            .bg(super::super::color(
                "--control-secondary-background-default",
            ))
            .border_1()
            .border_color(super::super::color("--control-secondary-border-default"))
            .hover(|s| s.bg(super::super::color("--control-secondary-background-hover")))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(FontWeight(500.))
            .text_color(super::super::color("--control-secondary-text-default"))
            .child(label.into())
            .on_click(on_click)
            .into_any_element()
    }

    pub(in crate::ui) fn backdrop(
        id: &'static str,
        card: impl IntoElement,
        on_close: impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        deferred(
            div()
                .id(id)
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x0000_0099))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, on_close)
                .child(card),
        )
        .with_priority(6)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(in crate::ui) fn with_on(id: &str) -> State {
        let mut state = State::default();
        state.set_enabled(id, true);
        state
    }

    fn keys(control: bool, shift: bool) -> Modifiers {
        Modifiers {
            control,
            shift,
            ..Modifiers::default()
        }
    }

    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Modifiers::default()
        }
    }

    /// The two ways the plugins are off: the master switch off with every plugin on and every setting changed from
    /// its default, and the master on with every plugin turned off.
    fn off_states() -> [State; 2] {
        let mut everything = State::default();
        for def in crate::plugins::DEFS {
            everything.set_enabled(def.id, true);
            for setting in def.settings {
                assert!(
                    everything.set_value(def.id, setting.key, &setting.scrambled()),
                    "{}.{} takes its scrambled value",
                    def.id,
                    setting.key
                );
            }
        }
        everything.master = false;
        let mut each_off = State::default();
        for def in crate::plugins::DEFS {
            each_off.set_enabled(def.id, false);
        }
        [everything, each_off]
    }

    /// While the plugins are off every hook gives the pinned client's answer, and none of them counts an effect.
    #[test]
    fn every_hook_answers_as_the_pinned_client_while_the_plugins_are_off() {
        for state in off_states() {
            crate::plugins::reset_effects();
            let held = [
                keys(false, false),
                keys(true, false),
                keys(false, true),
                keys(true, true),
                alt(),
            ];
            // MessageClickActions reads no setting and so follows no key or press.
            assert!(message_clicks::Settings::read(&state).is_none());
            assert!(no_reply_mention::Settings::read(&state).is_none());
            assert!(no_blocked_messages::Settings::read(&state).is_none());
            assert!(character_counter::effects(&state).is_none());
            assert!(block_keywords::read(&state).is_none());
            assert!(auto_dnd_while_playing::status_to_set(&state).is_none());
            assert!(!send_timestamps_on_in(&state));
            assert!(custom_idle::Settings::read(&state).is_none());
            assert!(silent_typing::Settings::read(&state).is_none());
            assert!(!better_invites::on_in(&state));
            assert!(blur_nsfw::read_in(&state).is_none());
            assert!(client_side_block::read_in(&state).is_none());
            assert!(!command_palette::read_close_after_execute(&state));
            assert!(content_warning::read_in(&state).is_none());
            assert!(!custom_timestamps::on_in(&state));
            assert!(declutter::read_in(&state).is_none());
            assert!(!draft_navigator::on_in(&state));
            assert!(hide_servers::read_show_indicator(&state).is_none());
            assert!(ignore_calls::read_in(&state).is_none());
            assert!(irc_colors::read_in(&state).is_none());
            assert!(ping_notifications::read_in(&state).is_none());
            assert!(recent_dm_switcher::read_in(&state).is_none());
            assert!(scheduled_messages::read_in(&state).is_none());
            assert!(show_badges_in_chat::read_in(&state).is_none());
            assert!(show_me_your_name::read_in(&state).is_none());
            assert!(!status_presets::on_in(&state));
            assert!(vc_panel_settings::read_in(&state).is_none());
            assert!(!hide_servers::guild_hidden_in_folder(
                !crate::plugins::bypassed() && state.is_on("HideServers"),
                1,
                None,
            ));
            assert!(reply_ping_control::Settings::read(&state).is_none());
            assert!(!user_voice_show::shown_in(
                &state,
                user_voice_show::Place::MemberList
            ));
            assert!(show_all_message_buttons::Settings::read(&state).is_none());
            for modifiers in held {
                assert!(reveal_all_in(&state, 7, &[5, 7], modifiers).is_empty());
            }
            assert_eq!(user_volume_max_in(&state), 200);
            assert_eq!(user_volume_cap_in(&state), None);
            assert_eq!(
                max_accounts_in(&state),
                super::super::account_switcher::MAX_ACCOUNTS
            );
            assert!(!trust_every_link_in(&state));
            assert_eq!(server_delete_safety_in(&state), DeleteSafety::Official);
            assert!(!hide_count_in(&state, "hideFriendRequestsCount"));
            assert!(!no_server_emojis_skip_in(&state, 1, Some(2)));
            assert_eq!(invite_defaults_in(&state), None);
            assert!(!state.is_on("WriteUpperCase"));
            assert_eq!(
                text_replace::text_replace_send_in(&state, "brb", Some(1)),
                None
            );
            assert_eq!(
                text_replace::text_replace_incoming_in(&state, "brb", 2, Some(1)),
                None
            );
            assert!(more_user_tags::read(&state).is_none());
            assert!(!more_user_tags::hides_bot_tag_in(&state));
            assert_eq!(more_user_tags::app_tag_text_in(&state), "APP");
            assert_eq!(
                equibop_stream_fixes::equibop_can_stream_in(
                    &state,
                    dc_media::screen::Resolution::P1440,
                    60
                ),
                None
            );
            assert!(instant_screenshare::read(&state).is_none());
            assert!(!instant_screenshare::keybind_on_in(&state));
            assert_eq!(screen_recorder::plus_label_in(&state, false), None);
            assert_eq!(notification_volume::factor_in(&state), None);
            assert!(!keep_current_channel::on_in(&state));
            assert!(!server_search::on_in(&state));
            assert!(!jump_to_top::on_in(&state));
            assert!(!image_link::keeps_in(&state));
            assert_eq!(
                image_filename::tip_in(&state, "https://cdn.discordapp.com/attachments/1/2/a.png"),
                None
            );
            assert!(split_large_messages::read(&state).is_none());
            assert!(!hide_count_in(&state, "hideMessageRequestsCount"));
            assert!(!hide_count_in(&state, "hidePremiumOffersCount"));
            for def in crate::plugins::DEFS {
                assert!(!state.is_on(def.id), "{} is off", def.id);
            }
            assert!(
                crate::plugins::effects().is_empty(),
                "{:?}",
                crate::plugins::effects()
            );
        }
    }

    /// The counter does see a plugin that acts, so the test above can fail.
    #[test]
    fn an_acting_plugin_is_counted() {
        crate::plugins::reset_effects();
        let state = with_on("VolumeBooster");
        assert_eq!(user_volume_max_in(&state), 400);
        assert_eq!(crate::plugins::effects().get("VolumeBooster"), Some(&1));
    }

    /// The source files of the app, for the static checks below.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let name = path.to_string_lossy().replace('\\', "/");
                    out.push((name, std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut out,
        );
        assert!(out.len() > 50);
        out
    }

    /// The plugin code never sends a request or touches the network: a hook only reads the plugin state and changes
    /// what the app does locally. A port that needs the network has to change this test on purpose.
    #[test]
    fn plugin_code_sends_no_requests() {
        for (name, text) in sources() {
            if !(name.contains("/src/plugins") || name.ends_with("/plugin_hooks.rs")) {
                continue;
            }
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for banned in [
                "Request::",
                "requests.send",
                "reqwest",
                "dc_http",
                "http_client",
                "std::net",
            ] {
                assert!(!code.contains(banned), "{name} uses {banned}");
            }
        }
    }

    /// Every plugin is read by the code outside its definition, and so is every setting, unless `IDLE_SETTINGS`
    /// says why it has nothing to act on yet; a listed setting must really be unread, so the list cannot go stale.
    #[test]
    fn every_plugin_and_setting_is_read_outside_the_registry() {
        let code: String = sources()
            .into_iter()
            .filter(|(name, _)| !name.ends_with("/plugins/registry.rs"))
            .map(|(_, text)| text.split("#[cfg(test)]").next().unwrap_or("").to_owned())
            .collect();
        // Settings are read in the hooks only (`plugin_hooks.rs` and its modules), where a key's name cannot be
        // some other string of the app.
        let hooks: String = sources()
            .into_iter()
            .filter(|(name, _)| name.contains("/plugin_hooks"))
            .map(|(_, text)| text.split("#[cfg(test)]").next().unwrap_or("").to_owned())
            .collect();
        for def in crate::plugins::DEFS {
            assert!(
                code.contains(&format!("\"{}\"", def.id)),
                "nothing reads {}",
                def.id
            );
            for setting in def.settings {
                // A read is the key handed to the state: `value(ID, "key")`, `value("Plugin", "key")`, or one of
                // the hooks' small readers (`flag("key")`, `text("key")`, ...), never the word alone.
                let key = setting.key;
                let read = [
                    format!("ID, \"{key}\")"),
                    format!("\"{}\", \"{key}\")", def.id),
                    format!("flag(\"{key}\")"),
                    format!("text(\"{key}\")"),
                    format!("key(\"{key}\")"),
                    format!("ms(\"{key}\")"),
                    format!("action(\"{key}\")"),
                    format!("hide_count(\"{key}\")"),
                    // CustomRPC's typed readers of the state (`text_of(state, "key")`, `number_of(...)`).
                    format!("_of(state, \"{key}\")"),
                ]
                .iter()
                .any(|pattern| hooks.contains(pattern.as_str()))
                    // A key chosen by a match arm over the place, then read (`PlatformIndicators`).
                    || hooks.lines().any(|line| {
                        line.contains("Place::") && line.contains(&format!("=> \"{key}\","))
                    });
                let idle = crate::plugins::IDLE_SETTINGS
                    .iter()
                    .any(|(id, key, _)| *id == def.id && *key == setting.key);
                assert!(
                    read != idle,
                    "{}.{}: read {read}, listed idle {idle}",
                    def.id,
                    setting.key
                );
            }
        }
        for (id, key, why) in crate::plugins::IDLE_SETTINGS {
            assert!(
                crate::plugins::def(id)
                    .and_then(|def| def.setting(key))
                    .is_some(),
                "{id}.{key} is not a setting"
            );
            assert!(why.len() > 20, "{id}.{key} needs its reason");
        }
    }

    #[test]
    fn invite_defaults_start_forever_unlimited_and_not_temporary() {
        let mut state = with_on("InviteDefaults");
        assert_eq!(invite_defaults_in(&state), Some((0, 0, false)));
        state.set_value("InviteDefaults", "inviteDuration", &json!(3600));
        state.set_value("InviteDefaults", "maxUses", &json!(5));
        state.set_value("InviteDefaults", "temporaryMembership", &json!(true));
        assert_eq!(invite_defaults_in(&state), Some((3600, 5, true)));
    }

    #[test]
    fn no_server_emojis_skips_by_its_choice() {
        let mut state = with_on("NoServerEmojis");
        assert!(no_server_emojis_skip_in(&state, 1, Some(1)));
        state.set_value("NoServerEmojis", "shownEmojis", &json!("currentServer"));
        assert!(!no_server_emojis_skip_in(&state, 1, Some(1)));
        assert!(no_server_emojis_skip_in(&state, 1, Some(2)));
        assert!(no_server_emojis_skip_in(&state, 1, None));
        state.set_value("NoServerEmojis", "shownEmojis", &json!("all"));
        assert!(!no_server_emojis_skip_in(&state, 1, Some(2)));
        assert!(!no_server_emojis_skip_in(&State::default(), 1, Some(2)));
    }

    #[test]
    fn volume_booster_raises_the_slider_top_by_its_multiplier() {
        assert_eq!(user_volume_max_in(&State::default()), 200);
        let mut state = with_on("VolumeBooster");
        assert_eq!(user_volume_max_in(&state), 400);
        state.set_value("VolumeBooster", "multiplier", &json!(3.5));
        assert_eq!(user_volume_max_in(&state), 700);
        state.set_enabled("VolumeBooster", false);
        assert_eq!(user_volume_max_in(&state), 200);
        // 200% is the official factor 2 on the slider curve.
        assert!(
            (super::super::menu_slider::perceptual_to_amplitude_raw(200.) - 1.995).abs() < 0.01
        );
    }

    #[test]
    fn no_pending_count_hides_each_badge_by_its_setting() {
        assert!(!hide_count_in(&State::default(), "hideFriendRequestsCount"));
        assert!(!hide_count_in(&State::default(), "hidePremiumOffersCount"));
        let mut state = with_on("NoPendingCount");
        assert!(hide_count_in(&state, "hideFriendRequestsCount"));
        assert!(hide_count_in(&state, "hideMessageRequestsCount"));
        assert!(hide_count_in(&state, "hidePremiumOffersCount"));
        state.set_value("NoPendingCount", "hideMessageRequestsCount", &json!(false));
        assert!(!hide_count_in(&state, "hideMessageRequestsCount"));
        assert!(hide_count_in(&state, "hideFriendRequestsCount"));
        assert!(hide_count_in(&state, "hidePremiumOffersCount"));
        state.set_value("NoPendingCount", "hidePremiumOffersCount", &json!(false));
        assert!(!hide_count_in(&state, "hidePremiumOffersCount"));
        assert!(hide_count_in(&state, "hideFriendRequestsCount"));
    }

    #[test]
    fn unlimited_accounts_lifts_the_five_account_limit() {
        assert_eq!(max_accounts_in(&State::default()), 5);
        let mut state = with_on("UnlimitedAccounts");
        assert_eq!(max_accounts_in(&state), usize::MAX);
        state.set_value("UnlimitedAccounts", "maxAccounts", &json!(8));
        assert_eq!(max_accounts_in(&state), 8);
    }

    #[test]
    fn always_trust_needs_its_domain_setting() {
        assert!(!trust_every_link_in(&State::default()));
        let mut state = with_on("AlwaysTrust");
        assert!(trust_every_link_in(&state));
        state.set_value("AlwaysTrust", "domain", &json!(false));
        assert!(!trust_every_link_in(&state));
    }

    /// GifPaste, DisableCallIdle, NoTypingAnimation and the others listed have no settings: their sites ask
    /// `plugin_on!` alone.
    #[test]
    fn switch_only_plugins_follow_their_switch_and_the_master() {
        for id in [
            "GifPaste",
            "DisableCallIdle",
            "NoTypingAnimation",
            "BetterGifPicker",
            "BypassPinPrompt",
            "DontRoundMyTimestamps",
            "NoF1",
            "ReplyTimestamp",
            "AlwaysExpandProfiles",
            "BetterPollDetails",
            "CopyUserMention",
            "NoSystemBadge",
            "PinIcon",
            "Unindent",
            "VoiceChatDoubleClick",
            "NotificationTitle",
            "BetterSearch",
        ] {
            assert!(!State::default().is_on(id), "{id} is off by default");
            let mut state = with_on(id);
            assert!(state.is_on(id));
            state.master = false;
            assert!(!state.is_on(id));
        }
    }

    #[test]
    fn ctrl_reveals_the_message_and_ctrl_shift_every_loaded_message() {
        let state = with_on("RevealAllSpoilers");
        let loaded = [5, 6, 7];
        assert!(reveal_all_in(&state, 7, &loaded, keys(false, false)).is_empty());
        assert_eq!(reveal_all_in(&state, 7, &loaded, keys(true, false)), [7]);
        assert_eq!(
            reveal_all_in(&state, 7, &loaded, keys(true, true)),
            [5, 6, 7]
        );
        // Shift alone, or the Windows key, is not the original's Ctrl.
        assert!(reveal_all_in(&state, 7, &loaded, keys(false, true)).is_empty());
        let win = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        assert!(reveal_all_in(&state, 7, &loaded, win).is_empty());
        assert!(reveal_all_in(&State::default(), 7, &loaded, keys(true, false)).is_empty());
        let mut revealed = std::collections::HashSet::new();
        assert!(!all_spoilers_revealed(&revealed, 7));
        revealed.insert((7, ALL_OF_MESSAGE.0, ALL_OF_MESSAGE.1));
        assert!(all_spoilers_revealed(&revealed, 7));
        assert!(!all_spoilers_revealed(&revealed, 8));
    }

    #[test]
    fn always_trust_deletes_servers_by_its_two_settings() {
        assert_eq!(
            server_delete_safety_in(&State::default()),
            DeleteSafety::Official
        );
        let mut state = with_on("AlwaysTrust");
        assert_eq!(server_delete_safety_in(&state), DeleteSafety::Confirm);
        state.set_value("AlwaysTrust", "confirmModal", &json!(false));
        assert_eq!(server_delete_safety_in(&state), DeleteSafety::Skip);
        state.set_value("AlwaysTrust", "noDeleteSafety", &json!(false));
        assert_eq!(server_delete_safety_in(&state), DeleteSafety::Official);
    }

    #[test]
    fn no_nitro_upsell_reads_as_nitro_only_while_on() {
        assert_eq!(premium_type_override_in(&State::default()), None);
        assert_eq!(premium_type_override_in(&with_on("NoNitroUpsell")), Some(2));
        // Off (the unit tests' state) the account's own tier stands.
        assert_eq!(premium_type_override(), None);
    }

    #[test]
    fn copy_user_urls_and_quick_mention_write_what_the_originals_write() {
        assert_eq!(user_url(42), "<https://discord.com/users/42>");
        assert_eq!(mention_text(42), "<@42> ");
        // Off (the unit tests' state), the menu is untouched and there is no button.
        let items = vec![super::super::context_menu::Entry::Separator];
        assert_eq!(with_user_url_row(items.clone(), Some(42)), items);
        assert_eq!(with_user_mention_row(items.clone(), Some(42)), items);
        assert_eq!(user_mention(42), "<@42>");
        let custom = |name: &str, animated| super::super::picker::Item::Custom {
            id: 7,
            name: name.to_owned(),
            animated,
        };
        assert_eq!(
            emoji_markdown_of(&custom("blob~1", false), true).as_deref(),
            Some("<:blob:7>")
        );
        assert_eq!(
            emoji_markdown_of(&custom("cat", true), true).as_deref(),
            Some("<a:cat:7>")
        );
        assert_eq!(emoji_markdown(&custom("cat", true)), None, "off");
        assert!(!quick_mention(true));
        assert!(!better_upload_button());
        assert!(!color_sighted());
    }

    /// The QuickMention button sits where Vencord's popover buttons go: after the quick reactions, before Add
    /// Reaction, and it is there without the reaction buttons too.
    #[test]
    fn quick_mention_sits_before_add_reaction() {
        use super::super::hover_bar::{Button, Caps, buttons};
        let caps = Caps {
            can_react: true,
            can_reply: true,
            quick_mention: true,
            download_all: false,
            ..Caps::default()
        };
        assert_eq!(
            &buttons(caps)[..3],
            [Button::Quick, Button::QuickMention, Button::AddReaction]
        );
        let caps = Caps {
            can_reply: true,
            quick_mention: true,
            download_all: false,
            ..Caps::default()
        };
        assert_eq!(buttons(caps)[0], Button::QuickMention);
        let off = Caps {
            can_react: true,
            ..Caps::default()
        };
        assert!(!buttons(off).contains(&Button::QuickMention));
    }

    #[test]
    fn image_search_opens_each_engine_with_the_encoded_address() {
        assert_eq!(IMAGE_SEARCH_ENGINES.len(), 7);
        assert_eq!(
            image_search_url(0, "https://cdn.discordapp.com/a b.png?x=1&y=2"),
            "https://lens.google.com/uploadbyurl?url=https%3A%2F%2Fcdn.discordapp.com%2Fa%20b.png%3Fx%3D1%26y%3D2"
        );
        assert_eq!(encode_uri_component("a-_.!~*'()é"), "a-_.!~*'()%C3%A9");
        assert!(!reverse_image_search());
    }

    #[test]
    fn anonymised_names_follow_each_method() {
        let now = chrono::Local::now();
        let zero = |_| 0;
        let state = State::default();
        assert_eq!(anonymised_name_in(&state, "cat.png", None, now, zero), None);
        let mut state = with_on("AnonymiseFileNames");
        let name = |state: &State, file: &str, choice: Option<bool>, pick: fn(usize) -> usize| {
            anonymised_name_in(state, file, choice, now, pick)
        };
        assert_eq!(
            name(&state, "cat.png", None, zero).as_deref(),
            Some("0000000.png")
        );
        assert_eq!(name(&state, "cat.png", Some(false), zero), None);
        assert_eq!(
            name(&state, "a.tar.gz", None, |_| 26).as_deref(),
            Some("zzzzzzz.tar.gz")
        );
        assert_eq!(
            name(&state, "README", None, zero).as_deref(),
            Some("0000000")
        );
        // A spoiler stays one.
        assert_eq!(
            name(&state, "SPOILER_cat.png", None, zero).as_deref(),
            Some("SPOILER_0000000.png")
        );
        state.set_value("AnonymiseFileNames", "method", &json!(1));
        assert_eq!(
            name(&state, "cat.png", None, zero).as_deref(),
            Some("image.png")
        );
        state.set_value("AnonymiseFileNames", "spoilerMessages", &json!(true));
        assert_eq!(
            name(&state, "cat.png", None, zero).as_deref(),
            Some("SPOILER_image.png")
        );
        state.set_value("AnonymiseFileNames", "spoilerMessages", &json!(false));
        state.set_value("AnonymiseFileNames", "method", &json!(2));
        let millis = format!("{}.png", now.timestamp_millis());
        assert_eq!(name(&state, "cat.png", None, zero), Some(millis.clone()));
        state.set_value("AnonymiseFileNames", "method", &json!(3));
        state.set_value("AnonymiseFileNames", "dateFormat", &json!("YYYY/MM"));
        assert_eq!(
            name(&state, "cat.png", None, zero),
            Some(format!("{}.png", now.format("%Y/%m")))
        );
        state.set_value("AnonymiseFileNames", "dateFormat", &json!(""));
        assert_eq!(name(&state, "cat.png", None, zero), Some(millis));
        state.set_value("AnonymiseFileNames", "anonymiseByDefault", &json!(false));
        assert_eq!(name(&state, "cat.png", None, zero), None);
        assert!(name(&state, "cat.png", Some(true), zero).is_some());
    }

    #[test]
    fn one_ping_per_dm_lets_the_oldest_unread_ping() {
        let state = with_on("OnePingPerDM");
        let message = |id: u64, author: &str| json!({"id": id.to_string(), "author": {"id": author}, "mentions": [], "mention_everyone": false});
        // In a DM only the oldest unread message pings; outside DMs everything may.
        assert!(ping_allowed_in(
            &state,
            &message(5, "9"),
            1,
            Some(1),
            Some(5)
        ));
        assert!(!ping_allowed_in(
            &state,
            &message(6, "9"),
            1,
            Some(1),
            Some(5)
        ));
        assert!(ping_allowed_in(&state, &message(6, "9"), 1, None, Some(5)));
        assert!(ping_allowed_in(
            &state,
            &message(6, "9"),
            1,
            Some(0),
            Some(5)
        ));
        let mut state = state;
        state.set_value("OnePingPerDM", "channelToAffect", &json!("group_dm"));
        assert!(ping_allowed_in(
            &state,
            &message(6, "9"),
            1,
            Some(1),
            Some(5)
        ));
        assert!(!ping_allowed_in(
            &state,
            &message(6, "9"),
            1,
            Some(3),
            Some(5)
        ));
        state.set_value("OnePingPerDM", "ignoreUsers", &json!("8, 9"));
        assert!(ping_allowed_in(
            &state,
            &message(6, "9"),
            1,
            Some(3),
            Some(5)
        ));
        state.set_value("OnePingPerDM", "ignoreUsers", &json!(""));
        state.set_value("OnePingPerDM", "allowMentions", &json!(true));
        let mut mention = message(6, "9");
        mention["mentions"] = json!([{"id": "1"}]);
        assert!(ping_allowed_in(&state, &mention, 1, Some(3), Some(5)));
        state.set_value("OnePingPerDM", "allowEveryone", &json!(true));
        let mut everyone = message(6, "9");
        everyone["mention_everyone"] = json!(true);
        assert!(ping_allowed_in(&state, &everyone, 1, Some(3), Some(5)));
    }

    #[test]
    fn fix_images_quality_loads_full_resolution() {
        let src = "https://media.discordapp.net/attachments/1/2/cat.png?ex=a&is=b&hm=c&width=400&height=300";
        assert_eq!(
            fixed_image_url_in(&State::default(), src, (800, 600), false, false),
            None
        );
        let mut state = with_on("FixImagesQuality");
        assert_eq!(
            fixed_image_url_in(&state, src, (800, 600), false, false).as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/cat.png?ex=a&is=b&hm=c&animated=false"
            )
        );
        // Past 2000 x 1200 the size is scaled down to that many pixels.
        assert_eq!(
            fixed_image_url_in(&state, src, (4000, 2400), true, false).as_deref(),
            Some(
                "https://media.discordapp.net/attachments/1/2/cat.png?ex=a&is=b&hm=c&animated=true&width=2000&height=1200"
            )
        );
        // The viewer, or the chat with originalImagesInChat, loads the original file.
        let original =
            "https://cdn.discordapp.com/attachments/1/2/cat.png?ex=a&is=b&hm=c&animated=true";
        assert_eq!(
            fixed_image_url_in(&state, src, (4000, 2400), true, true).as_deref(),
            Some(original)
        );
        state.set_value("FixImagesQuality", "originalImagesInChat", &json!(true));
        assert_eq!(
            fixed_image_url_in(&state, src, (4000, 2400), true, false).as_deref(),
            Some(original)
        );
        // A frozen GIF asks for WebP; anything not an attachment is left alone.
        let gif = "https://media.discordapp.net/attachments/1/2/a.gif";
        assert_eq!(
            fixed_image_url_in(&state, gif, (10, 10), false, true).as_deref(),
            Some("https://cdn.discordapp.com/attachments/1/2/a.gif?animated=false&format=webp")
        );
        assert_eq!(
            fixed_image_url_in(
                &state,
                "https://media.discordapp.net/external/x.png",
                (1, 1),
                true,
                true
            ),
            None
        );
    }

    #[test]
    fn batch_e_switch_helpers_are_off_by_default_and_act_when_enabled() {
        let off = State::default();
        assert_eq!(fix_file_extension_in(&off, "clip.avi"), "clip.avi");
        assert!(!disable_cameras_blocks_video_in(&off));
        assert!(!cleaner_channel_groups_on_in(&off));
        assert!(!fix_codeblock_gap_on_in(&off));
        assert!(!frequent_quick_switcher_on_in(&off));

        let fix_ext = with_on("FixFileExtensions");
        assert_eq!(fix_file_extension_in(&fix_ext, "clip.avi"), "clip.mp4");
        assert_eq!(fix_file_extension_in(&fix_ext, "photo.bmp"), "photo.jpg");

        let mut both = fix_ext;
        both.set_enabled("AnonymiseFileNames", true);
        assert_eq!(fix_file_extension_in(&both, "clip.avi"), "clip.avi");

        assert!(disable_cameras_blocks_video_in(&with_on("DisableCameras")));
        assert!(cleaner_channel_groups_on_in(&with_on(
            "CleanerChannelGroups"
        )));
        assert!(fix_codeblock_gap_on_in(&with_on("FixCodeblockGap")));
        assert!(frequent_quick_switcher_on_in(&with_on(
            "FrequentQuickSwitcher"
        )));
    }

    #[test]
    fn muted_servers_activity_badge_is_registered_and_follows_switch() {
        assert!(crate::plugins::registry_has("MutedServersActivityBadge"));
        assert!(!show_muted_server_activity_badges_in(&State::default()));
        assert!(show_muted_server_activity_badges_in(&with_on(
            "MutedServersActivityBadge"
        )));
    }
}
