//! Right-click menus of the server rail, channel rows, category rows, thread rows, DM rows and people. The entries,
//! their order, separators and heights come from the captures in `design/snapshot/dumps/menus/` (`guild-icon-context`,
//! `channel-text-context`, `channel-voice-context`, `category-context`, `thread-context`, `dm-row-context`,
//! `member-other-context`, `member-self-context`, `message-user-*-context`); which entries show for the account is
//! decided by `*_items`, from plain facts, so the rules are unit tested.

use super::{Root, color, icon};
use crate::net::Request;
use crate::parity::Parity;
use crate::spellcheck;
use dc_state::permissions::{self, CREATE_INSTANT_INVITE, MANAGE_CHANNELS, MANAGE_THREADS};
use dc_state::{Channel, ChannelKind, Id};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, Pixels, Point, SharedString,
    Window, anchored, deferred, div, img, prelude::*, px,
};
use serde_json::json;

/// What was right-clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// Not in the pinned client: the account panel (AccountPanelServerProfile, `plugin_hooks/account_panel.rs`).
    AccountPanel,
    /// Not in the pinned client: a role's group header in the member list (BetterRoleContext,
    /// `plugin_hooks/better_role_context.rs`).
    Role {
        role: Id,
        guild: Id,
    },
    /// Not in the pinned client: a PinDMs category header, by its place (`plugin_hooks/pin_dms.rs`).
    PinCategory(u16),
    /// Not in the pinned client: a GlobalBadges badge (`plugin_hooks/global_badges.rs` keeps which).
    PluginBadge,
    /// Not in the pinned client: a decoration of Decor's Change Decoration (`plugin_hooks/decor.rs` keeps which).
    PluginDecoration,
    /// Not in the pinned client: an entry of PermissionsViewer's dialog, a role or a member
    /// (`plugin_hooks/permissions_viewer.rs`).
    PluginPermissionRole {
        role: Id,
        guild: Id,
    },
    /// Not in the pinned client: a ShowRolesInChat badge in a message header (`plugin_hooks/show_roles_in_chat.rs`).
    PluginChatRole {
        guild: Id,
        role: Id,
        user: Id,
    },
    PluginPermissionUser(Id),
    /// Not in the pinned client: the "Wave to say hi!" button of a join message (GreetStickerPicker,
    /// `plugin_hooks/greet_sticker_picker.rs`).
    Greet {
        channel: Id,
        message: Id,
    },
    InventoryFeed,
    InventoryFeedAtPointer,
    InventoryAuthor {
        user: Id,
    },
    SpotifyActivity {
        user: Id,
        popout: bool,
    },
    /// The "..." of a game's live card (module 285909 for a `PLAYING` activity); the game it showed is kept in
    /// `State::game_activity`.
    GameActivity {
        user: Id,
        popout: bool,
        embedded: bool,
    },
    /// The "..." of a Recent activity card in the full profile (module 285909 with `display: "recent"`); the entry is
    /// kept in `State::recent_entry`.
    RecentActivity {
        user: Id,
    },
    Guild(Id),
    Channel(Id),
    Category(Id),
    Thread(Id),
    Dm(Id),
    /// A `#channel` mention in a message (`channel-mention-context`, module 223998).
    ChannelMention(Id),
    /// A `<@$gameId>` game mention in a message (`game-context`, module 654255 / 641290).
    GameMention(Id),
    /// An attachment chip in a message (`attachment-link-context`, module 740024); its address and file name are kept
    /// in `State::attachment_link`.
    AttachmentLink,
    /// A forum tag (`forum-tag`, module 960015): Copy Tag ID in developer mode.
    ForumTag(Id),
    /// A role chip of a profile (`dev-context`, module 646938, opened by module 166005 `K`): Copy Role ID in
    /// developer mode.
    RoleChip(Id),
    /// The "+N" of an invite's roles in Server Settings > Invites (`invite-roles-menu`, module 551309): every role of
    /// the invite, kept in `State::invite_roles`.
    InviteRoles,
    User {
        user: Id,
        guild: Option<Id>,
    },
    /// The composer's text area (`textarea-context`, module 194400).
    Composer,
    /// Any other text field (`textarea-context`, module 216603); the field is kept in `State::text_area`.
    TextArea,
    /// The "..." of an application's page in the directory (module 586193 `l4`).
    AppDirectory(Id),
    /// The "..." of an app's page in the App Launcher (`app-details-more-menu` of module 621377).
    LauncherApp(Id),
    /// The "..." of a game's profile (`game-profile-context` of module 581745).
    GameProfile(Id),
    /// The game profile's Add to Profile menu.
    GameAddToProfile(Id),
    /// The Favorites server's star in the rail (module 132598): Thread Settings, Hide Favorites.
    Favorites,
    /// An emoji of the emoji picker (`expression-picker`, module 233503); the emoji is kept in
    /// `State::picker_emoji`.
    PickerEmoji,
    PickerSort,
    /// A sticker of the sticker picker (the same `expression-picker` menu).
    PickerSticker(Id),
    /// A GIF of the GIF picker's results (`gif-picker`, module 400017); its link is kept in `State::gif_link`.
    PickerGif,
    /// A soundboard sound of the picker or of a server's Soundboard page (`sound-button-context`, module 923819);
    /// the sound is kept in `State::picker_sound`.
    PickerSound,
    /// The Widget Actions button of a Board widget on someone else's profile (module 40989 `Y`): Report Widget.
    ProfileWidget {
        user: Id,
        widget: Id,
    },
    /// The voice panel's channel line (`rtc-channel`, module 576701).
    RtcChannel {
        guild: Id,
        channel: Id,
    },
    /// A channel of an Audit Log entry (`channel-context` of module 194195, from module 989433's
    /// `onChannelContextMenu` and `onTargetContextMenu`).
    AuditChannel(Id),
    /// A role or member of a channel's advanced permissions (`member-permissions-menu` / `role-permissions-menu`,
    /// module 495603).
    PermissionRow {
        channel: Id,
        target: Id,
        role: bool,
        everyone: bool,
    },
    /// The channel list's boost progress bar (`progress-bar-context`, module 709843).
    ProgressBar(Id),
    /// Actions of AutoMod's raid notification (`moderation-raid-context`, module 495372).
    RaidAlert(Id),
    /// The channel list's Browse Channels row (`guild-browse-channels-context-menu`, module 807431).
    BrowseChannels(Id),
    /// Edit Profile of the account's own popout in a server (`edit-profile-popout`, module 822775).
    EditProfileMenu(Id),
    /// The Direct Messages header's More (`clean-up-inactive-gdms`, module 830507).
    DmListMore,
    /// The Sort trigger of Clean Up Inactive Group DMs (`clean-up-gdms-sort`, module 877760).
    GdmCleanupSort,
    /// Raid / Safety Alert Moderation User menu (`GuildModerationUserContextMenu`, module 485304).
    ModerationUser {
        user: Id,
        guild: Id,
        channel: Option<Id>,
        alert_id: Option<Id>,
        show_transfer_ownership: bool,
    },
    /// Badge Customization context menu (`badge-customization-context`, module 842810).
    BadgeCustomization {
        badge_id: u64,
    },
    /// Game Shop storefront card context menu (`social-layer-storefront-card-context`, module 10680); SKU in
    /// `State::game_shop_sku`.
    GameShopSku,
    /// Overlay DM / Group DM context menu (`overlay-user-context` module 92016 / `overlay-gdm-context` module 320442).
    OverlayDm(Id),
    /// Overlay User context menu (module 588860: voice widget & overlay member right-click menu).
    OverlayUser {
        user: Id,
        guild: Option<Id>,
        channel: Option<Id>,
    },
    /// Overlay Report-to-Mod channel context menu (`overlay-report-to-mod-channel-context`, module 95616).
    OverlayModReportChannel(Id),
    /// Overlay Voice / Stage channel context menu (`overlay-channel-context`, module 769192).
    OverlayVoiceChannel(Id),
    /// Overlay Guild Text channel context menu (`overlay-channel-context`, module 813407).
    OverlayChannel(Id),
    /// Member Application context menu (`member-application-context-menu`, module 772063).
    MemberApplication {
        guild: Id,
        user: Id,
    },
    /// Channel Tab context menu (`channel-tab-context`, module 774448).
    #[allow(dead_code)]
    ChannelTab(u64),
    /// Favorites server category context menu (`FAVORITE_CATEGORY`, module 250737 `"Rename Category"`).
    FavoriteCategory(Id),
    /// Standalone Image Actions fallback context menu (`image-context`, module 177079); URL & cache key in
    /// `State::image_target`.
    Image,
    /// Standalone Native Link fallback context menu (`image-context` for `<a href>`, module 945896 / 777933);
    /// href stored in `State::link_target`.
    Link,
    /// Application Command Permission target right-click (`dev-context`, module 739174 -> 646938, `oJ1Muw`).
    CommandPermId(Id),
    /// Application Command Permission role right-click (`guild-integrations-permission-role-context`, module 165747, `337Ja9`).
    CommandPermRole {
        guild: Id,
        role: Id,
    },
    /// Standalone embedded text-selection context menu (`text-context`, module 898811, `s285pq`);
    /// selected string stored in `State::text_selection_target`.
    TextSelection,
    /// Desktop Report-to-Mod channel context menu (`report-to-mod-channel-context`, module 907647, `zp+z/E`).
    ModReportChannel(Id),
    /// Activity Popout Overflow menu (`activity-popout-overflow-popout`, module 913525, `SS9Y6P`).
    ActivityPopoutOverflow {
        app_id: Id,
        show_device_permissions: bool,
    },
    /// Not in the pinned client: GifCollections collection tile right-click (`plugin_hooks/gif_collections.rs`).
    PickerGifCollection,
    /// Not in the pinned client: GifCollections GIF right-click inside a collection (`plugin_hooks/gif_collections.rs`).
    PickerCollectionGif,
    /// Overflow menu for docked Voice, Stage, and `GUILD_APP` side chat panels (`app-channel-chat-panel-overflow`,
    /// module 108926).
    ChannelChatPanelOverflow(Id),
    /// More under the version line of the User Settings sidebar (`settings-footer-more-menu`, module 276530).
    SettingsFooterMore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    InventoryAbout,
    InventoryHide,
    ViewAllActivity,
    ManageSpotifyPrivacy,
    ReportGameIssue,
    ViewGameProfile,
    /// `connect-spotify` of module 285909: Connect Spotify, opening Connections.
    ConnectSpotify,
    /// `play-on-spotify` of module 285909: the entry's track in Spotify.
    PlayOnSpotify,
    ReportApp,
    ReportWidget,
    MarkRead,
    Invite,
    Mute,
    Notifications,
    HideMuted,
    ServerSettings,
    PrivacySettings,
    EditProfile,
    CreateChannel,
    CreateCategory,
    CreateEvent,
    MoveTo,
    CopyLink,
    CopyId,
    /// The activity popout's "..." menu: Copy Application ID (`FfCL+6`, module 315246).
    CopyApplicationId,
    /// Module 165747 / 292024 (`arFPfJ` "View Server As Role"): impersonates a role from command permissions.
    ViewAsRole,
    EditChannel,
    Duplicate,
    DeleteChannel,
    CollapseCategory,
    CollapseAll,
    /// Module 687340 (`5Qo0S6` "Open in New Tab"): opens the channel in a new `ChannelTabsStore` tab.
    OpenInNewTab,
    PinChannel,
    Favorite,
    OpenChat,
    /// "Join Without Entrance Sound" (module 217563 `join-muted-custom-join-sound`).
    JoinQuiet,
    /// "Report Stage" (module 304694): a live Stage's report.
    ReportStage,
    HideNames,
    /// "Clear Channel Status" (module 671483 `clear-status`): `updateVoiceChannelStatus(id, "")`.
    ClearStatus,
    CloseThread,
    /// "Open Thread" / "Open Post" of an archived thread (module 182061 `unarchiveThread`).
    OpenThread,
    LockThread,
    /// "Unlock Thread" / "Unlock post" (module 707792 `unlockThread`).
    UnlockThread,
    /// "Pin Post" / "Unpin Post" of a forum post (module 41402).
    PinPost,
    UnpinPost,
    /// "Anyone can invite" of a private thread (module 707653 `toggle-thread-invitable`).
    ToggleInvitable,
    /// The voice panel channel menu (`rtc-channel`, module 576701): the input mode radios of module 1611.
    RtcVoiceActivity,
    RtcPushToTalk,
    /// Input Volume and Output Volume (modules 486487, 298242): the menu sliders.
    InputVolume,
    OutputVolume,
    /// Pop Out (`popout-call`): the call in its own window.
    PopOutCall,
    /// Show Voice Users (`show-voice-states`, the `debug.rtcPanelShowVoiceStates` setting).
    ShowVoiceUsers,
    LeaveThread,
    /// "Join Thread" (module 660273): `joinThread`, shown for a thread the account has not joined.
    JoinThread,
    Profile,
    Mention,
    Message,
    Call,
    /// 313998: "Ring" for a friend who is not in the call.
    RingUser,
    /// 313998: "Stop Ringing" for a friend the call is ringing.
    StopRinging,
    Note,
    Apps,
    AddFriend,
    RemoveFriend,
    FriendNickname,
    Ignore,
    Block,
    CloseDm,
    /// "Edit Group" and "Leave Group" of a group DM (module 4027).
    EditGroup,
    LeaveGroup,
    Invites,
    PinDm,
    InviteToServer,
    ModView,
    Verify,
    Timeout,
    Kick,
    Ban,
    /// Server-wide voice moderation of a person in a voice channel (module 291247): `voice-mute`, `voice-deafen`,
    /// `voice-disconnect`.
    ServerMute,
    ServerDeafen,
    Disconnect,
    /// "Roles" (module 180798): a submenu that gives and takes roles by `PATCH /guilds/:g/members/:u` with the list.
    Roles,
    /// "Move to" for a person in a voice channel (module 252726): the voice channels they can be moved to.
    MoveMember,
    /// "Change Nickname" of someone else (module 346247 opens module 752118).
    ChangeNickname,
    /// "Remove Timeout" of a member who is in timeout.
    RemoveTimeout,
    LeaveGuild,
    /// `report-raid` (module 495372): Report a Raid (module 935074).
    ReportRaid,
    /// `nav-server-settings` (module 495372): Server Settings on its Safety Setup page.
    ModerationSettings,
    /// `progress-bar-enabled` (module 709843): the boost progress bar's Enable Progress Bar checkbox.
    ToggleProgressBar,
    /// `remove-permission` (module 495603): Remove User / Remove Role of a channel permission row, after its confirm.
    RemovePermission,
    /// `server-lockdown` (module 664967): Security Actions, Edit Security Actions during a pause.
    SecurityActions,
    /// Voice: how loud a person is to us, and muting them (or their soundboard) here.
    Volume,
    VoiceMute,
    /// Our own row's Deafen (module 198229 `toggleSelfDeaf`).
    VoiceDeafen,
    SoundboardMute,
    /// Composer text menu: a spelling suggestion (by position), the dictionary rows, the switch, the help page, and
    /// the clipboard rows.
    Correction(u8),
    AddToDictionary,
    RemoveFromDictionary,
    Spellcheck,
    /// The composer menu's Suggestions submenu (Slash Commands).
    Suggestions,
    /// The composer menu's Send Message Button checkbox (`AccessibilityStore.isSubmitButtonEnabled`).
    SubmitButton,
    SpellLanguages,
    Cut,
    Copy,
    Paste,
    /// The Favorites server (module 132598): its rail menu and the menu of a channel inside it.
    GoToServer,
    FavoritesNickname,
    FavoritesSettings,
    HideFavorites,
    DisableVideo,
    StageSpeak,
    StageInvite,
    StageLeave,
    StageMoveToAudience,
    /// Favorite / Unfavorite Emoji of the picker's emoji (module 253925 `isInExpressionPicker`).
    FavoriteExpression,
    /// Copy Emoji: a unicode emoji's characters (developer mode).
    CopyEmoji,
    /// Copy Emoji Image Link: a custom emoji's picture address (developer mode).
    CopyExpressionLink,
    /// A game widget row of Add to Profile, by its place in the menu.
    GameWidget(u8),
    /// The composer's AI rows (staff only).
    AiFixGrammar,
    AiTranslate,
    AiTransforms,
    /// A picker sound's menu (`sound-button-context`, module 923819): Edit Sound, Set as Server / Global Entrance
    /// Sound, Download Sound.
    EditSound,
    EntranceServer,
    EntranceGlobal,
    DownloadSound,
    /// A row that only closes its menu (the roles of `invite-roles-menu`, module 551309: `onSelect` does nothing).
    Noop,
    /// Not in the pinned client: AccountPanelServerProfile's rows (`plugin_hooks/account_panel.rs`).
    PluginAlternateProfile,
    PluginPrioritizeServerProfile,
    /// Not in the pinned client: MuteChannelMentions' check (`plugin_hooks/mute_channel_mentions.rs`).
    PluginHideMentionBadge,
    /// Not in the pinned client: BetterRoleContext's rows (`plugin_hooks/better_role_context.rs`).
    PluginEditRole,
    PluginCopyRoleColor,
    PluginViewRoleIcon,
    PluginViewRoleMembers,
    /// Not in the pinned client: ViewIcons' rows (`plugin_hooks/view_icons.rs`).
    PluginViewAvatar,
    PluginViewServerAvatar,
    PluginViewDecoration,
    PluginViewIcon,
    PluginViewBanner,
    /// Not in the pinned client: ServerInfo's row (`plugin_hooks/server_info.rs`).
    PluginServerInfo,
    /// Not in the pinned client: BiggerStreamPreview's row (`plugin_hooks/bigger_stream_preview.rs`).
    PluginViewStreamPreview,
    /// `clear-spoiler-agree` (module 823255): Re-hide Spoiler Channel.
    RehideSpoiler,
    /// `opt-into-channel` / `opt-into-category` (module 969128): Add to / Remove from Channel List.
    ChannelListOptIn,
    /// `opt-out-category` (module 969128): Unfollow Channel Category.
    UnfollowCategory,
    /// `copy-channel-topic` (module 834881).
    CopyTopic,
    /// `go-to-settings` (module 807431): Edit Onboarding.
    EditOnboarding,
    /// `opt-in` (module 36942): Show All Channels.
    ShowAllChannels,
    EditMainProfile,
    EditGuildProfile,
    /// `clean-up-inactive-gdms` (module 830507): Clean up Group DMs...
    CleanUpGdms,
    /// `clean-up-gdms-sort-newest` / `-oldest` (module 877760).
    GdmSortNewest,
    GdmSortOldest,
    /// Not in the pinned client: PinDMs' rows (`plugin_hooks/pin_dms.rs`).
    PluginPinDms,
    /// Not in the pinned client: SilentTyping's submenu of the text area (`plugin_hooks/silent_typing.rs`).
    PluginSilentTyping,
    /// Not in the pinned client: CopyUserMention's "Copy User Mention" (`plugin_hooks.rs`).
    PluginCopyUserMention,
    /// Not in the pinned client: CopyEmojiMarkdown's "Copy Emoji Markdown" (`plugin_hooks.rs`).
    PluginCopyEmojiMarkdown,
    PluginPinEditCategory,
    PluginPinCategoryUp,
    PluginPinCategoryDown,
    PluginPinDeleteCategory,
    /// Not in the pinned client: NewGuildSettings' row (`plugin_hooks/new_guild_settings.rs`).
    PluginApplyNewGuildSettings,
    /// Not in the pinned client: GreetStickerPicker's rows: Message mode (true) or Greet, and a sticker by its place
    /// (`plugin_hooks/greet_sticker_picker.rs`).
    PluginGreetMode(bool),
    PluginGreetSticker(u8),
    /// Not in the pinned client: BypassStatus' Add / Remove Status Bypass (`plugin_hooks/bypass_status.rs`).
    PluginStatusBypass,
    /// Not in the pinned client: UserPFP's Set Avatar (`plugin_hooks/userpfp.rs`).
    PluginSetAvatar,
    /// Not in the pinned client: GlobalBadges' badge menu (`plugin_hooks/global_badges.rs`).
    PluginCopyBadgeName,
    PluginCopyBadgeLink,
    PluginDecorCopyHash,
    PluginDecorDelete,
    /// Not in the pinned client: PermissionsViewer's View Permissions (`plugin_hooks/permissions_viewer.rs`).
    PluginViewPermissions,
    /// Not in the pinned client: MessageLogger's Clear Message Log (`plugin_hooks/message_logger.rs`).
    PluginClearMessageLog,
    /// Not in the pinned client: MessageLoggerEnhanced's "Message Logger" submenu
    /// (`plugin_hooks/message_logger_enhanced.rs`).
    PluginMessageLogger,
    /// Not in the pinned client: GifMaker's Make GIF and Edit GIF (`plugin_hooks/gif_maker.rs`).
    PluginMakeGif,
    /// Not in the pinned client: ExpressionManager's rows (`plugin_hooks/expression_manager.rs`).
    PluginCloneSticker,
    PluginEditExpression,
    PluginDeleteExpression,
    PluginCopyStickerLink,
    PluginOpenStickerLink,
    PluginRemoveFromRecents,
    /// Not in the pinned client: IgnoreCalls' "Ignore Calls" / "Unignore Calls" (`plugin_hooks/ignore_calls.rs`).
    PluginIgnoreCalls,
    /// Not in the pinned client: HideServers' "Hide Server" (`plugin_hooks/hide_servers.rs`).
    PluginHideServer,
    /// Not in the pinned client: ClientSideBlock's "Block Locally" / "Unblock Locally" (`plugin_hooks/client_side_block.rs`).
    PluginClientSideBlock,
    /// Not in the pinned client: CleanChannelName's "Keep Original Name" (`plugin_hooks/clean_channel_name.rs`).
    PluginCleanChannelNameIgnore,
    /// Not in the pinned client: CopyProfileColors (`plugin_hooks/copy_profile_colors.rs`).
    PluginCopyProfileColors,
    PluginCopyServerProfileColors,
    /// Not in the pinned client: FollowVoiceUser's "Follow User" (`plugin_hooks/follow_voice_user.rs`).
    PluginFollowVoiceUser,
    /// Not in the pinned client: HideMessages' "Hide DM" (`plugin_hooks/hide_messages.rs`).
    PluginHideDm,
    /// Not in the pinned client: ViewRaw's "View Raw" (`plugin_hooks/view_raw.rs`).
    PluginViewRaw,
    /// Not in the pinned client: Signature's composer toggle (`plugin_hooks/signature.rs`).
    PluginToggleSignature,
    /// Not in the pinned client: CustomUserColors' "Set Color" (`plugin_hooks/custom_user_colors.rs`).
    PluginSetCustomColor,
    /// Not in the pinned client: DuplicateCategory's "Duplicate Category" (`plugin_hooks/duplicate_category.rs`).
    PluginDuplicateCategory,
    /// Not in the pinned client: ReplaceGoogleSearch's engine submenu (`plugin_hooks/replace_google_search.rs`).
    PluginReplaceGoogleSearch,
    /// Not in the pinned client: SilenceUsers' "Silence User"/"Unsilence User" (`plugin_hooks/silence_users.rs`).
    PluginSilenceUser,
    /// Not in the pinned client: StickerBlocker's "Block Sticker"/"Unblock Sticker" (`plugin_hooks/sticker_blocker.rs`).
    PluginBlockSticker,
    /// Not in the pinned client: FriendTags' "Tag" submenu (`plugin_hooks/friend_tags.rs`).
    PluginFriendTags,
    /// Not in the pinned client: JumpTo's "Jump To First Message" (`plugin_hooks/jump_to.rs`).
    PluginJumpToFirst,
    /// Not in the pinned client: JumpTo's "Jump To Last Message" (`plugin_hooks/jump_to.rs`).
    PluginJumpToLast,
    /// Not in the pinned client: ShowRolesInChat's hide/show role toggle (`plugin_hooks/show_roles_in_chat.rs`).
    PluginToggleChatRole,
    /// Not in the pinned client: ShowRolesInChat's "Unhide Roles in Chat" submenu (`plugin_hooks/show_roles_in_chat.rs`).
    PluginUnhideChatRoles,
    /// Not in the pinned client: Timezones' "Set Local Timezone" (`plugin_hooks/timezones.rs`).
    PluginSetTimezone,
    /// "Edit Tags" of a forum post (module 565846): a submenu of the forum's tags, five at most.
    EditTags,
    /// "Copy Link" of a GIF picker result (`gif-picker`, module 400017).
    CopyGifLink,
    /// "Reapply" of a rejected join-request guild (`join-request-guild-context`, module 97187 `rpFCLs`).
    ReapplyApplication,
    /// "Withdraw Application" / "Discard Application" of a join-request guild (module 97187 `mqtdmQ`/`OQFlFD`).
    WithdrawApplication,
    /// "Mark Alert Completed" / "Mark Alert Not Completed" (module 485304 `VWNyUu`/`l9GqxI`).
    MarkAlertCompleted,
    /// "Transfer Ownership" (module 485304 `Z5s7PM` -> module 922269).
    TransferOwnership,
    /// "Clear {Game|Watch|Listening|Activity} History" (module 754495 / 839785).
    DeleteActivityHistory,
    /// "View Badge Details" (module 842810 `2ia+9V`).
    ViewBadgeDetails,
    /// "Move to Front" (module 842810 `BpXa17`).
    MoveBadgeFront,
    /// "Move to Back" (module 842810 `4/7x+3`).
    MoveBadgeBack,
    /// "Hide Badge" (module 842810 `xSWJPo`).
    HideBadge,
    /// "Unhide Badge" (module 842810 `RXOPc3`).
    UnhideBadge,
    /// "Close overlay chat" (module 297460 / 92016 `ERApc4`).
    OverlayCloseChat,
    /// "Open Overlay Chat" (module 297460 / 92016 `KWrMk5`).
    OverlayOpenChat,
    /// "Favorite User" / "Unfavorite User" (module 708653 `As` / 92016 `w1MU8Y` / `Xr8XHk`).
    OverlayFavoriteUser,
    /// "Add to Favorites" / "Remove from Favorites" in overlay GDM menu (module 708653 `Ay` / 320442 `4wcdE/` / `Bou7lT`).
    OverlayFavoriteChannel,
    /// Image Actions fallback menu (module 177079 / 115184 / 777933): Copy Image, Save Image, Open Link.
    CopyImage,
    SaveImage,
    OpenLink,
    /// Module 468389 (`useActivityMenuItems`): Join / Ask to Join / Invite / Spotify / Embedded Activity.
    ActivityAction(usize),
    /// Module 772063 (`121127.A`): "Open in Mod View" (`kj3tz2`).
    OpenModView,
    /// Module 774448 (`channel-tab-context`): "Pin Tab" (`Aiucjd`) / "Unpin Tab" (`LvKSA8`).
    PinChannelTab,
    /// Module 774448 (`channel-tab-context`): "Close Tab" (`In6PEK`).
    CloseChannelTab,
    /// Module 769192 (`671483`): "Set Channel Status" (`RBd5PW`).
    SetVoiceStatus,
    /// Module 898811 / 826308 (`text-context`): "Search with Google" (`Rd/Mko`).
    SearchGoogle,
    /// Module 898811 (`text-context`): "Copy" (`OpuAlK`).
    CopySelection,
    /// Module 913525 / 46486 (`activity-popout-overflow-popout`): "Device Permissions" (`wum6n2`).
    DevicePermissions,
    /// Module 945896 / 777933 (`copy-native-contact`): "Copy Email Address" (`ZYLVKo`) / "Copy Phone Number" (`3zozoR`).
    CopyContact,
    /// Module 945896 / 777933 (`native-send-sms`): "Send Text Message" (`+wbjMW`).
    SendSms,
    /// Not in the pinned client: LastActive's "Your Last Message" (`plugin_hooks/last_active.rs`).
    PluginLastActiveSelf,
    /// Not in the pinned client: LastActive's "User's Last Message" (`plugin_hooks/last_active.rs`).
    PluginLastActiveUser,
    /// Not in the pinned client: InRole's "View Members in Role" (`plugin_hooks/in_role.rs`).
    PluginInRole,
    /// Not in the pinned client: VoiceChatUtilities' "Voice Tools" submenu (`plugin_hooks/voice_chat_utilities.rs`).
    PluginVoiceTools,
    /// Not in the pinned client: WaitForSlot's "Join Queue" / "Leave Queue" (`plugin_hooks/wait_for_slot.rs`).
    PluginWaitForSlot,
    /// Not in the pinned client: ExitSounds (`plugin_hooks/exit_sounds.rs`).
    PluginSetExitSound,
    /// Not in the pinned client: Ghosted (`plugin_hooks/ghosted.rs`).
    PluginUnghostDm,
    /// Not in the pinned client: GuildPickerDumper (`plugin_hooks/guild_picker_dumper.rs`).
    PluginDumpGuildEmojis,
    PluginDumpGuildStickers,
    /// Not in the pinned client: WhitelistedEmojis (`plugin_hooks/whitelisted_emojis.rs`).
    PluginWhitelistGuildEmojis,
    PluginToggleWhitelistEmoji,
    /// Not in the pinned client: VoiceChannelLog (`plugin_hooks/voice_channel_log.rs`).
    PluginVoiceChannelLog,
    /// Not in the pinned client: ReviewDB (`plugin_hooks/review_db.rs`).
    PluginViewReviews,
    /// Not in the pinned client: ChannelTabs bookmark toggle (`plugin_hooks/channel_tabs.rs`).
    PluginBookmarkChannel,
    /// Not in the pinned client: GifCollections context menu actions (`plugin_hooks/gif_collections.rs`).
    PluginGcAddSub,
    PluginGcCopyUrl,
    PluginGcRenameCollection,
    PluginGcCollectionInfo,
    PluginGcDeleteCollection,
    PluginGcGifInfo,
    PluginGcMoveGif,
    PluginGcRemoveGif,
    /// Not in the pinned client: FavoriteAnything attachment menu (`plugin_hooks/favorite_anything.rs`).
    PluginFavoriteFile,
    /// Not in the pinned client: SidebarChat channel/DM/user menu (`plugin_hooks/sidebar_chat.rs`).
    PluginSidebarChatOpen,
    PluginSidebarChatPopout,
    /// Not in the pinned client: RemixRevived (`plugin_hooks/remix_revived.rs`).
    PluginRemixImage,
    /// Not in the pinned client: FileUpload (`plugin_hooks/file_upload.rs`).
    PluginFileUpload,
    /// Open a thread or forum post in Full View (`IxVmZi`).
    OpenThreadFullView,
    /// Open a thread or forum post in Split View (`bX7EaG`).
    OpenThreadSplitView,
    /// Search inside the active thread (`5h0QOP`).
    ThreadSearch,
    /// Show pinned messages for the active thread (`2BSH7n`).
    ThreadPins,
    /// Jump to the earliest message of the active thread (`nFP4oa`).
    ThreadJumpToTop,
    /// Open a docked Voice, Stage, or `GUILD_APP` channel chat panel in Full View (`IxVmZi`, module 108926).
    OpenChannelFullView,
    /// Group DM user menu (`GroupDMUserContextMenu`, module 183245 `remove`): "Remove From Group" (`n5zMI+`).
    RemoveFromGroup,
    /// Group DM user menu (`GroupDMUserContextMenu`, module 183245 `make-dm-owner`): "Make Group Owner" (`6t3CyN`).
    MakeGroupOwner,
    /// `settings-footer-more-menu` (module 276530): `changelog` "What's New", `acknowledgements`, `support`.
    FooterChangelog,
    FooterAcknowledgements,
    FooterSupport,
    SortEmoji(super::picker::PickerSort),
}

impl Act {
    /// Every row kind once (`Correction` with its first index). `ordinal` is an exhaustive match, so adding a variant
    /// without listing it here fails the build or the `act_list_is_complete` test.
    #[cfg(test)]
    pub(super) const ALL: [Act; 267] = [
        Act::InventoryAbout,
        Act::CopyApplicationId,
        Act::InventoryHide,
        Act::ReportApp,
        Act::MarkRead,
        Act::Invite,
        Act::Mute,
        Act::Notifications,
        Act::HideMuted,
        Act::ServerSettings,
        Act::PrivacySettings,
        Act::EditProfile,
        Act::CreateChannel,
        Act::CreateCategory,
        Act::CreateEvent,
        Act::MoveTo,
        Act::CopyLink,
        Act::CopyId,
        Act::EditChannel,
        Act::Duplicate,
        Act::DeleteChannel,
        Act::CollapseCategory,
        Act::CollapseAll,
        Act::OpenInNewTab,
        Act::PinChannel,
        Act::Favorite,
        Act::OpenChat,
        Act::JoinQuiet,
        Act::ReportStage,
        Act::HideNames,
        Act::ClearStatus,
        Act::CloseThread,
        Act::LockThread,
        Act::LeaveThread,
        Act::JoinThread,
        Act::Profile,
        Act::Mention,
        Act::Message,
        Act::Call,
        Act::RingUser,
        Act::StopRinging,
        Act::Note,
        Act::Apps,
        Act::AddFriend,
        Act::RemoveFriend,
        Act::FriendNickname,
        Act::Ignore,
        Act::Block,
        Act::CloseDm,
        Act::EditGroup,
        Act::LeaveGroup,
        Act::Invites,
        Act::PinDm,
        Act::InviteToServer,
        Act::ModView,
        Act::Verify,
        Act::Timeout,
        Act::Kick,
        Act::Ban,
        Act::ServerMute,
        Act::ServerDeafen,
        Act::Disconnect,
        Act::LeaveGuild,
        Act::Volume,
        Act::VoiceMute,
        Act::SoundboardMute,
        Act::Correction(0),
        Act::AddToDictionary,
        Act::RemoveFromDictionary,
        Act::Spellcheck,
        Act::SpellLanguages,
        Act::Cut,
        Act::Copy,
        Act::Paste,
        Act::Roles,
        Act::MoveMember,
        Act::ChangeNickname,
        Act::RemoveTimeout,
        Act::GoToServer,
        Act::FavoritesNickname,
        Act::FavoritesSettings,
        Act::HideFavorites,
        Act::VoiceDeafen,
        Act::DisableVideo,
        Act::StageSpeak,
        Act::StageInvite,
        Act::StageLeave,
        Act::StageMoveToAudience,
        Act::ViewAllActivity,
        Act::ManageSpotifyPrivacy,
        Act::ReportGameIssue,
        Act::Suggestions,
        Act::SubmitButton,
        Act::ViewGameProfile,
        Act::FavoriteExpression,
        Act::CopyEmoji,
        Act::CopyExpressionLink,
        Act::GameWidget(0),
        Act::AiFixGrammar,
        Act::AiTranslate,
        Act::AiTransforms,
        Act::ReportWidget,
        Act::OpenThread,
        Act::UnlockThread,
        Act::PinPost,
        Act::UnpinPost,
        Act::ToggleInvitable,
        Act::RtcVoiceActivity,
        Act::RtcPushToTalk,
        Act::InputVolume,
        Act::OutputVolume,
        Act::PopOutCall,
        Act::ShowVoiceUsers,
        Act::EditSound,
        Act::EntranceServer,
        Act::EntranceGlobal,
        Act::DownloadSound,
        Act::Noop,
        Act::PluginAlternateProfile,
        Act::PluginPrioritizeServerProfile,
        Act::PluginHideMentionBadge,
        Act::PluginEditRole,
        Act::PluginCopyRoleColor,
        Act::PluginViewRoleIcon,
        Act::PluginViewRoleMembers,
        Act::PluginViewAvatar,
        Act::PluginViewServerAvatar,
        Act::PluginViewDecoration,
        Act::PluginViewIcon,
        Act::PluginViewBanner,
        Act::PluginServerInfo,
        Act::PluginViewStreamPreview,
        Act::SecurityActions,
        Act::RemovePermission,
        Act::ToggleProgressBar,
        Act::ModerationSettings,
        Act::ReportRaid,
        Act::RehideSpoiler,
        Act::ChannelListOptIn,
        Act::UnfollowCategory,
        Act::CopyTopic,
        Act::EditOnboarding,
        Act::ShowAllChannels,
        Act::EditMainProfile,
        Act::EditGuildProfile,
        Act::CleanUpGdms,
        Act::GdmSortNewest,
        Act::GdmSortOldest,
        Act::PluginPinDms,
        Act::PluginSilentTyping,
        Act::PluginCopyUserMention,
        Act::PluginCopyEmojiMarkdown,
        Act::PluginPinEditCategory,
        Act::PluginPinCategoryUp,
        Act::PluginPinCategoryDown,
        Act::PluginPinDeleteCategory,
        Act::PluginApplyNewGuildSettings,
        Act::PluginGreetMode(false),
        Act::PluginGreetSticker(0),
        Act::PluginStatusBypass,
        Act::PluginSetAvatar,
        Act::PluginCopyBadgeName,
        Act::PluginCopyBadgeLink,
        Act::PluginDecorCopyHash,
        Act::PluginDecorDelete,
        Act::PluginViewPermissions,
        Act::PluginClearMessageLog,
        Act::PluginMessageLogger,
        Act::PluginCloneSticker,
        Act::PluginEditExpression,
        Act::PluginDeleteExpression,
        Act::PluginCopyStickerLink,
        Act::PluginOpenStickerLink,
        Act::PluginRemoveFromRecents,
        Act::PluginIgnoreCalls,
        Act::PluginHideServer,
        Act::PluginClientSideBlock,
        Act::PluginCleanChannelNameIgnore,
        Act::PluginCopyProfileColors,
        Act::PluginCopyServerProfileColors,
        Act::PluginFollowVoiceUser,
        Act::PluginHideDm,
        Act::PluginViewRaw,
        Act::PluginToggleSignature,
        Act::PluginSetCustomColor,
        Act::PluginDuplicateCategory,
        Act::PluginReplaceGoogleSearch,
        Act::PluginSilenceUser,
        Act::PluginBlockSticker,
        Act::PluginFriendTags,
        Act::PluginJumpToFirst,
        Act::PluginJumpToLast,
        Act::PluginToggleChatRole,
        Act::PluginUnhideChatRoles,
        Act::PluginMakeGif,
        Act::ViewAsRole,
        Act::ConnectSpotify,
        Act::PlayOnSpotify,
        Act::EditTags,
        Act::CopyGifLink,
        Act::ReapplyApplication,
        Act::WithdrawApplication,
        Act::MarkAlertCompleted,
        Act::TransferOwnership,
        Act::DeleteActivityHistory,
        Act::ViewBadgeDetails,
        Act::MoveBadgeFront,
        Act::MoveBadgeBack,
        Act::HideBadge,
        Act::UnhideBadge,
        Act::OverlayCloseChat,
        Act::OverlayOpenChat,
        Act::OverlayFavoriteUser,
        Act::OverlayFavoriteChannel,
        Act::CopyImage,
        Act::SaveImage,
        Act::OpenLink,
        Act::ActivityAction(0),
        Act::OpenModView,
        Act::PinChannelTab,
        Act::CloseChannelTab,
        Act::SetVoiceStatus,
        Act::SearchGoogle,
        Act::CopySelection,
        Act::DevicePermissions,
        Act::CopyContact,
        Act::SendSms,
        Act::PluginLastActiveSelf,
        Act::PluginLastActiveUser,
        Act::PluginInRole,
        Act::PluginVoiceTools,
        Act::PluginWaitForSlot,
        Act::PluginSetExitSound,
        Act::PluginUnghostDm,
        Act::PluginDumpGuildEmojis,
        Act::PluginDumpGuildStickers,
        Act::PluginWhitelistGuildEmojis,
        Act::PluginToggleWhitelistEmoji,
        Act::PluginVoiceChannelLog,
        Act::PluginSetTimezone,
        Act::PluginViewReviews,
        Act::PluginBookmarkChannel,
        Act::PluginGcAddSub,
        Act::PluginGcCopyUrl,
        Act::PluginGcRenameCollection,
        Act::PluginGcCollectionInfo,
        Act::PluginGcDeleteCollection,
        Act::PluginGcGifInfo,
        Act::PluginGcMoveGif,
        Act::PluginGcRemoveGif,
        Act::PluginFavoriteFile,
        Act::PluginSidebarChatOpen,
        Act::PluginSidebarChatPopout,
        Act::PluginRemixImage,
        Act::PluginFileUpload,
        Act::OpenThreadFullView,
        Act::OpenThreadSplitView,
        Act::ThreadSearch,
        Act::ThreadPins,
        Act::ThreadJumpToTop,
        Act::OpenChannelFullView,
        Act::RemoveFromGroup,
        Act::MakeGroupOwner,
        Act::FooterChangelog,
        Act::FooterAcknowledgements,
        Act::FooterSupport,
        Act::SortEmoji(super::picker::PickerSort::Default),
    ];

    #[cfg(test)]
    pub(super) fn ordinal(self) -> usize {
        match self {
            Act::InventoryAbout => 0,
            Act::InventoryHide => 1,
            Act::ReportApp => 2,
            Act::MarkRead => 3,
            Act::Invite => 4,
            Act::Mute => 5,
            Act::Notifications => 6,
            Act::HideMuted => 7,
            Act::ServerSettings => 8,
            Act::PrivacySettings => 9,
            Act::EditProfile => 10,
            Act::CreateChannel => 11,
            Act::CreateCategory => 12,
            Act::CreateEvent => 13,
            Act::MoveTo => 14,
            Act::CopyLink => 15,
            Act::CopyId => 16,
            Act::EditChannel => 17,
            Act::Duplicate => 18,
            Act::DeleteChannel => 19,
            Act::CollapseCategory => 20,
            Act::CollapseAll => 21,
            Act::PinChannel => 22,
            Act::Favorite => 23,
            Act::OpenChat => 24,
            Act::HideNames => 25,
            Act::CloseThread => 26,
            Act::LockThread => 27,
            Act::LeaveThread => 28,
            Act::Profile => 29,
            Act::Mention => 30,
            Act::Message => 31,
            Act::Call => 32,
            Act::RingUser => 67,
            Act::StopRinging => 68,
            Act::Note => 33,
            Act::Apps => 34,
            Act::AddFriend => 35,
            Act::RemoveFriend => 36,
            Act::FriendNickname => 37,
            Act::Ignore => 38,
            Act::Block => 39,
            Act::CloseDm => 40,
            Act::EditGroup => 69,
            Act::LeaveGroup => 70,
            Act::Invites => 76,
            Act::PinDm => 41,
            Act::InviteToServer => 42,
            Act::ModView => 43,
            Act::Verify => 44,
            Act::Timeout => 45,
            Act::Kick => 46,
            Act::Ban => 47,
            Act::ServerMute => 48,
            Act::ServerDeafen => 49,
            Act::Disconnect => 50,
            Act::LeaveGuild => 51,
            Act::Volume => 52,
            Act::VoiceMute => 53,
            Act::SoundboardMute => 54,
            Act::Correction(_) => 55,
            Act::AddToDictionary => 56,
            Act::RemoveFromDictionary => 57,
            Act::Spellcheck => 58,
            Act::SpellLanguages => 59,
            Act::Cut => 60,
            Act::Copy => 61,
            Act::Paste => 62,
            Act::Roles => 63,
            Act::MoveMember => 64,
            Act::ChangeNickname => 65,
            Act::RemoveTimeout => 66,
            Act::GoToServer => 71,
            Act::FavoritesNickname => 72,
            Act::FavoritesSettings => 73,
            Act::HideFavorites => 74,
            Act::VoiceDeafen => 75,
            Act::JoinThread => 77,
            Act::ClearStatus => 78,
            Act::DisableVideo => 79,
            Act::StageSpeak => 80,
            Act::StageInvite => 81,
            Act::StageLeave => 82,
            Act::StageMoveToAudience => 83,
            Act::ViewAllActivity => 84,
            Act::ManageSpotifyPrivacy => 85,
            Act::ReportGameIssue => 86,
            Act::Suggestions => 87,
            Act::SubmitButton => 88,
            Act::ViewGameProfile => 89,
            Act::FavoriteExpression => 90,
            Act::CopyEmoji => 91,
            Act::CopyExpressionLink => 92,
            Act::GameWidget(_) => 93,
            Act::AiFixGrammar => 94,
            Act::AiTranslate => 95,
            Act::AiTransforms => 96,
            Act::ReportWidget => 97,
            Act::OpenThread => 98,
            Act::UnlockThread => 99,
            Act::PinPost => 100,
            Act::UnpinPost => 101,
            Act::JoinQuiet => 102,
            Act::ReportStage => 103,
            Act::ToggleInvitable => 104,
            Act::RtcVoiceActivity => 105,
            Act::RtcPushToTalk => 106,
            Act::InputVolume => 107,
            Act::OutputVolume => 108,
            Act::PopOutCall => 109,
            Act::ShowVoiceUsers => 110,
            Act::EditSound => 111,
            Act::EntranceServer => 112,
            Act::EntranceGlobal => 113,
            Act::DownloadSound => 114,
            Act::Noop => 115,
            Act::PluginAlternateProfile => 116,
            Act::PluginPrioritizeServerProfile => 117,
            Act::PluginHideMentionBadge => 118,
            Act::PluginEditRole => 119,
            Act::PluginCopyRoleColor => 120,
            Act::PluginViewRoleIcon => 121,
            Act::PluginViewRoleMembers => 122,
            Act::PluginViewAvatar => 123,
            Act::PluginViewServerAvatar => 124,
            Act::PluginViewDecoration => 125,
            Act::PluginViewIcon => 126,
            Act::PluginViewBanner => 127,
            Act::PluginServerInfo => 128,
            Act::PluginViewStreamPreview => 129,
            Act::SecurityActions => 130,
            Act::RemovePermission => 131,
            Act::ToggleProgressBar => 132,
            Act::ModerationSettings => 133,
            Act::ReportRaid => 134,
            Act::RehideSpoiler => 135,
            Act::ChannelListOptIn => 136,
            Act::UnfollowCategory => 137,
            Act::CopyTopic => 138,
            Act::EditOnboarding => 139,
            Act::ShowAllChannels => 140,
            Act::EditMainProfile => 141,
            Act::EditGuildProfile => 142,
            Act::CleanUpGdms => 143,
            Act::GdmSortNewest => 144,
            Act::GdmSortOldest => 145,
            Act::PluginPinDms => 146,
            Act::PluginPinEditCategory => 147,
            Act::PluginPinCategoryUp => 148,
            Act::PluginPinCategoryDown => 149,
            Act::PluginPinDeleteCategory => 150,
            Act::PluginApplyNewGuildSettings => 151,
            Act::PluginGreetMode(_) => 152,
            Act::PluginGreetSticker(_) => 153,
            Act::PluginStatusBypass => 154,
            Act::PluginSetAvatar => 155,
            Act::PluginCopyBadgeName => 156,
            Act::PluginCopyBadgeLink => 157,
            Act::PluginViewPermissions => 158,
            Act::PluginClearMessageLog => 159,
            Act::PluginCloneSticker => 160,
            Act::PluginEditExpression => 161,
            Act::PluginDeleteExpression => 162,
            Act::PluginCopyStickerLink => 163,
            Act::PluginOpenStickerLink => 164,
            Act::PluginRemoveFromRecents => 165,
            Act::ConnectSpotify => 166,
            Act::PlayOnSpotify => 167,
            Act::EditTags => 168,
            Act::CopyGifLink => 169,
            Act::ReapplyApplication => 170,
            Act::WithdrawApplication => 171,
            Act::MarkAlertCompleted => 172,
            Act::TransferOwnership => 173,
            Act::DeleteActivityHistory => 174,
            Act::ViewBadgeDetails => 175,
            Act::MoveBadgeFront => 176,
            Act::MoveBadgeBack => 177,
            Act::HideBadge => 178,
            Act::UnhideBadge => 179,
            Act::OverlayCloseChat => 180,
            Act::OverlayOpenChat => 181,
            Act::OverlayFavoriteUser => 182,
            Act::OverlayFavoriteChannel => 183,
            Act::CopyImage => 184,
            Act::SaveImage => 185,
            Act::OpenLink => 186,
            Act::ActivityAction(_) => 187,
            Act::OpenInNewTab => 188,
            Act::OpenModView => 189,
            Act::PinChannelTab => 190,
            Act::CloseChannelTab => 191,
            Act::SetVoiceStatus => 192,
            Act::SearchGoogle => 193,
            Act::CopySelection => 194,
            Act::DevicePermissions => 195,
            Act::CopyContact => 196,
            Act::SendSms => 197,
            Act::ViewAsRole => 198,
            Act::PluginMakeGif => 199,
            Act::PluginDecorCopyHash => 200,
            Act::PluginDecorDelete => 201,
            Act::PluginMessageLogger => 202,
            Act::PluginSilentTyping => 203,
            Act::PluginCopyUserMention => 204,
            Act::PluginCopyEmojiMarkdown => 205,
            Act::PluginIgnoreCalls => 206,
            Act::PluginHideServer => 207,
            Act::PluginClientSideBlock => 208,
            Act::PluginCleanChannelNameIgnore => 209,
            Act::PluginCopyProfileColors => 210,
            Act::PluginCopyServerProfileColors => 211,
            Act::PluginFollowVoiceUser => 212,
            Act::PluginHideDm => 213,
            Act::PluginViewRaw => 214,
            Act::PluginToggleSignature => 215,
            Act::PluginSetCustomColor => 216,
            Act::PluginDuplicateCategory => 217,
            Act::PluginReplaceGoogleSearch => 218,
            Act::PluginSilenceUser => 219,
            Act::PluginBlockSticker => 220,
            Act::PluginFriendTags => 221,
            Act::PluginJumpToFirst => 222,
            Act::PluginJumpToLast => 223,
            Act::PluginToggleChatRole => 224,
            Act::PluginUnhideChatRoles => 225,
            Act::PluginLastActiveSelf => 226,
            Act::PluginLastActiveUser => 227,
            Act::PluginInRole => 228,
            Act::PluginVoiceTools => 229,
            Act::PluginWaitForSlot => 230,
            Act::PluginSetExitSound => 231,
            Act::PluginUnghostDm => 232,
            Act::PluginDumpGuildEmojis => 233,
            Act::PluginDumpGuildStickers => 234,
            Act::PluginWhitelistGuildEmojis => 235,
            Act::PluginToggleWhitelistEmoji => 236,
            Act::PluginVoiceChannelLog => 237,
            Act::PluginSetTimezone => 238,
            Act::PluginViewReviews => 239,
            Act::PluginBookmarkChannel => 240,
            Act::PluginGcAddSub => 241,
            Act::PluginGcCopyUrl => 242,
            Act::PluginGcRenameCollection => 243,
            Act::PluginGcCollectionInfo => 244,
            Act::PluginGcDeleteCollection => 245,
            Act::PluginGcGifInfo => 246,
            Act::PluginGcMoveGif => 247,
            Act::PluginGcRemoveGif => 248,
            Act::PluginFavoriteFile => 249,
            Act::PluginSidebarChatOpen => 250,
            Act::PluginSidebarChatPopout => 251,
            Act::PluginRemixImage => 252,
            Act::PluginFileUpload => 253,
            Act::OpenThreadFullView => 254,
            Act::OpenThreadSplitView => 255,
            Act::ThreadSearch => 256,
            Act::ThreadPins => 257,
            Act::ThreadJumpToTop => 258,
            Act::OpenChannelFullView => 259,
            Act::RemoveFromGroup => 260,
            Act::MakeGroupOwner => 261,
            Act::CopyApplicationId => 262,
            Act::FooterChangelog => 263,
            Act::FooterAcknowledgements => 264,
            Act::FooterSupport => 265,
            Act::SortEmoji(_) => 266,
        }
    }
}

/// Whether a row's action exists in the app. A row whose feature is missing is drawn disabled (never a live-looking
/// row that does nothing); the name says what is missing. Every `Act` is classified here, so a new row cannot be added
/// without deciding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Wired,
}

pub(super) fn status(act: Act) -> Status {
    use Status::Wired;
    match act {
        Act::PinDm
        | Act::Favorite
        | Act::MoveTo
        | Act::OpenInNewTab
        | Act::PinChannel
        | Act::HideNames => Wired,
        Act::JoinQuiet | Act::ReportStage => Wired,
        Act::Apps => Wired,
        Act::ModView => Wired,
        Act::ReportRaid => Wired,
        Act::RehideSpoiler
        | Act::ChannelListOptIn
        | Act::UnfollowCategory
        | Act::CopyTopic
        | Act::EditOnboarding
        | Act::ShowAllChannels => Wired,
        Act::EditMainProfile | Act::EditGuildProfile => Wired,
        Act::CleanUpGdms | Act::GdmSortNewest | Act::GdmSortOldest => Wired,
        Act::SortEmoji(_) => Wired,
        Act::FooterChangelog | Act::FooterAcknowledgements | Act::FooterSupport => Wired,
        Act::EditTags | Act::CopyGifLink => Wired,
        Act::MarkAlertCompleted
        | Act::TransferOwnership
        | Act::DeleteActivityHistory
        | Act::ViewBadgeDetails
        | Act::MoveBadgeFront
        | Act::MoveBadgeBack
        | Act::HideBadge
        | Act::UnhideBadge
        | Act::OverlayCloseChat
        | Act::OverlayOpenChat
        | Act::OverlayFavoriteUser
        | Act::OverlayFavoriteChannel
        | Act::CopyImage
        | Act::SaveImage
        | Act::OpenLink
        | Act::SearchGoogle
        | Act::CopySelection
        | Act::DevicePermissions
        | Act::CopyContact
        | Act::SendSms => Wired,
        Act::ModerationSettings => Wired,
        Act::ToggleProgressBar => Wired,
        Act::RemovePermission => Wired,
        Act::SecurityActions => Wired,
        Act::PluginAlternateProfile
        | Act::PluginPrioritizeServerProfile
        | Act::PluginHideMentionBadge
        | Act::PluginEditRole
        | Act::PluginCopyRoleColor
        | Act::PluginViewRoleIcon
        | Act::PluginViewRoleMembers
        | Act::PluginViewAvatar
        | Act::PluginViewServerAvatar
        | Act::PluginViewDecoration
        | Act::PluginViewIcon
        | Act::PluginViewBanner
        | Act::PluginServerInfo
        | Act::PluginViewStreamPreview
        | Act::PluginPinDms
        | Act::PluginSilentTyping
        | Act::PluginCopyUserMention
        | Act::PluginCopyEmojiMarkdown
        | Act::PluginPinEditCategory
        | Act::PluginPinCategoryUp
        | Act::PluginPinCategoryDown
        | Act::PluginPinDeleteCategory
        | Act::PluginApplyNewGuildSettings
        | Act::PluginGreetMode(_)
        | Act::PluginGreetSticker(_)
        | Act::PluginStatusBypass
        | Act::PluginSetAvatar
        | Act::PluginCopyBadgeName
        | Act::PluginCopyBadgeLink
        | Act::PluginDecorCopyHash
        | Act::PluginDecorDelete
        | Act::PluginViewPermissions
        | Act::PluginClearMessageLog
        | Act::PluginMessageLogger
        | Act::PluginCloneSticker
        | Act::PluginEditExpression
        | Act::PluginDeleteExpression
        | Act::PluginCopyStickerLink
        | Act::PluginOpenStickerLink
        | Act::PluginRemoveFromRecents
        | Act::PluginIgnoreCalls
        | Act::PluginHideServer
        | Act::PluginClientSideBlock
        | Act::PluginCleanChannelNameIgnore
        | Act::PluginCopyProfileColors
        | Act::PluginCopyServerProfileColors
        | Act::PluginFollowVoiceUser
        | Act::PluginHideDm
        | Act::PluginViewRaw
        | Act::PluginToggleSignature
        | Act::PluginSetCustomColor
        | Act::PluginDuplicateCategory
        | Act::PluginReplaceGoogleSearch
        | Act::PluginSilenceUser
        | Act::PluginBlockSticker
        | Act::PluginFriendTags
        | Act::PluginJumpToFirst
        | Act::PluginJumpToLast
        | Act::PluginToggleChatRole
        | Act::PluginUnhideChatRoles
        | Act::PluginSetTimezone
        | Act::PluginMakeGif
        | Act::PluginLastActiveSelf
        | Act::PluginLastActiveUser
        | Act::PluginInRole
        | Act::PluginVoiceTools
        | Act::PluginWaitForSlot
        | Act::PluginSetExitSound
        | Act::PluginUnghostDm
        | Act::PluginDumpGuildEmojis
        | Act::PluginDumpGuildStickers
        | Act::PluginWhitelistGuildEmojis
        | Act::PluginToggleWhitelistEmoji
        | Act::PluginVoiceChannelLog
        | Act::PluginViewReviews
        | Act::PluginBookmarkChannel
        | Act::PluginGcAddSub
        | Act::PluginGcCopyUrl
        | Act::PluginGcRenameCollection
        | Act::PluginGcCollectionInfo
        | Act::PluginGcDeleteCollection
        | Act::PluginGcGifInfo
        | Act::PluginGcMoveGif
        | Act::PluginGcRemoveGif
        | Act::PluginFavoriteFile
        | Act::PluginSidebarChatOpen
        | Act::PluginSidebarChatPopout
        | Act::PluginRemixImage
        | Act::PluginFileUpload => Wired,
        Act::InventoryAbout
        | Act::InventoryHide
        | Act::CopyApplicationId
        | Act::ViewAllActivity
        | Act::ManageSpotifyPrivacy
        | Act::ReportGameIssue
        | Act::ViewGameProfile
        | Act::ConnectSpotify
        | Act::PlayOnSpotify
        | Act::FavoriteExpression
        | Act::CopyEmoji
        | Act::CopyExpressionLink
        | Act::GameWidget(_)
        | Act::AiFixGrammar
        | Act::AiTranslate
        | Act::AiTransforms
        | Act::ReportApp
        | Act::ReportWidget
        | Act::MarkRead
        | Act::Invite
        | Act::Mute
        | Act::Notifications
        | Act::HideMuted
        | Act::ServerSettings
        | Act::PrivacySettings
        | Act::EditProfile
        | Act::CreateChannel
        | Act::CreateCategory
        | Act::CreateEvent
        | Act::CopyLink
        | Act::CopyId
        | Act::EditChannel
        | Act::Duplicate
        | Act::DeleteChannel
        | Act::CollapseCategory
        | Act::CollapseAll
        | Act::OpenChat
        | Act::CloseThread
        | Act::OpenThread
        | Act::LockThread
        | Act::UnlockThread
        | Act::PinPost
        | Act::UnpinPost
        | Act::ToggleInvitable
        | Act::LeaveThread
        | Act::JoinThread
        | Act::Profile
        | Act::Mention
        | Act::Message
        | Act::Call
        | Act::RingUser
        | Act::StopRinging
        | Act::Note
        | Act::AddFriend
        | Act::RemoveFriend
        | Act::FriendNickname
        | Act::Ignore
        | Act::Block
        | Act::CloseDm
        | Act::EditGroup
        | Act::Invites
        | Act::LeaveGroup
        | Act::RemoveFromGroup
        | Act::MakeGroupOwner
        | Act::Timeout
        | Act::Kick
        | Act::Ban
        | Act::ServerMute
        | Act::ServerDeafen
        | Act::Disconnect
        | Act::ClearStatus
        | Act::Verify
        | Act::Roles
        | Act::MoveMember
        | Act::ChangeNickname
        | Act::RemoveTimeout
        | Act::InviteToServer
        | Act::LeaveGuild
        | Act::ReapplyApplication
        | Act::WithdrawApplication
        | Act::Volume
        | Act::VoiceMute
        | Act::VoiceDeafen
        | Act::SoundboardMute
        | Act::DisableVideo
        | Act::StageSpeak
        | Act::StageInvite
        | Act::StageLeave
        | Act::StageMoveToAudience
        | Act::Correction(_)
        | Act::AddToDictionary
        | Act::RemoveFromDictionary
        | Act::Spellcheck
        | Act::SpellLanguages
        | Act::Suggestions
        | Act::SubmitButton
        | Act::Cut
        | Act::Copy
        | Act::Paste
        | Act::GoToServer
        | Act::FavoritesNickname
        | Act::FavoritesSettings
        | Act::HideFavorites => Wired,
        Act::RtcVoiceActivity
        | Act::RtcPushToTalk
        | Act::InputVolume
        | Act::OutputVolume
        | Act::PopOutCall
        | Act::ShowVoiceUsers
        | Act::EditSound
        | Act::EntranceServer
        | Act::EntranceGlobal
        | Act::DownloadSound
        | Act::Noop
        | Act::ActivityAction(_)
        | Act::OpenModView
        | Act::PinChannelTab
        | Act::CloseChannelTab
        | Act::SetVoiceStatus
        | Act::ViewAsRole
        | Act::OpenThreadFullView
        | Act::OpenThreadSplitView
        | Act::ThreadSearch
        | Act::ThreadPins
        | Act::ThreadJumpToTop
        | Act::OpenChannelFullView => Wired,
    }
}

/// A row of a submenu: its label, whether it is ticked, a colour dot (roles), and the id it stands for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SubRow {
    pub label: String,
    pub on: bool,
    pub disabled: bool,
    /// Shown but never acted on: a member's roles when we cannot manage roles.
    pub plain: bool,
    /// A role's colour (`0xRRGGBB`, 0 for the default dot).
    pub dot: Option<u32>,
    pub id: Id,
    /// A second line under the label (the level a notification choice inherits).
    pub sub: Option<String>,
    /// Drawn as a radio choice (notification levels) instead of a tick.
    pub radio: bool,
    /// Opens a nested list, as the "Category" row of a channel's Move to.
    pub caret: bool,
    /// A check box row (`MenuCheckboxItem`) without a role dot: a forum tag of Edit Tags.
    pub checkbox: bool,
    /// Render a horizontal separator immediately below this row in the submenu.
    pub divider_after: bool,
    /// Leading emoji on a forum tag row (`leftIcon`, module 565846).
    pub emoji_id: Option<Id>,
    pub emoji_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub act: Act,
    pub label: String,
    /// A second line under the label (Notification Settings shows the level).
    pub sub: Option<String>,
    pub icon: Option<&'static str>,
    /// An icon after the label (the `icon` of a menu item; `leadingAccessory` is the one before it).
    pub trailing: Option<&'static str>,
    pub caret: bool,
    pub check: Option<bool>,
    pub danger: bool,
    pub disabled: bool,
    /// The key combination shown at the right (`shortcut` of the menu item, module 165862).
    pub shortcut: Option<&'static str>,
    /// A `MenuRadioItem`: the check is drawn as a radio.
    pub radio: bool,
    /// The `roleDot` leading accessory (module 165862): the role's 12px circle in a 20px box, 8px before the label.
    pub role_dot: Option<u32>,
    /// Not in the pinned client: BypassStatus' 18px ring as the leading accessory and the icon (`plugin_hooks/
    /// bypass_status.rs`): the row's colour round a black centre when on, the danger colour round a white one when off.
    pub status_dot: Option<bool>,
}

/// BypassStatus' `EnabledIcon` / `DisabledIcon`: a 16px disc with a 7.5px one in its middle, in an 18px box.
fn status_dot(on: bool, tint: gpui::Hsla) -> gpui::Div {
    div()
        .size(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(if on {
                    tint
                } else {
                    color("--status-danger").into()
                })
                .child(div().size(px(7.5)).rounded_full().bg(if on {
                    gpui::black()
                } else {
                    gpui::white()
                })),
        )
}

impl Row {
    pub(super) fn new(act: Act, label: impl Into<String>) -> Self {
        Self {
            act,
            label: label.into(),
            sub: None,
            icon: None,
            trailing: None,
            caret: false,
            check: None,
            danger: false,
            disabled: false,
            shortcut: None,
            radio: false,
            role_dot: None,
            status_dot: None,
        }
    }

    /// The `roleDot` accessory in the role's colour (0: `DEFAULT_ROLE_COLOR`).
    pub(super) fn role_dot(mut self, color: u32) -> Self {
        self.role_dot = Some(color);
        self
    }

    fn shortcut(mut self, keys: &'static str) -> Self {
        self.shortcut = Some(keys);
        self
    }

    pub(in crate::ui) fn caret(mut self) -> Self {
        self.caret = true;
        self
    }

    pub(super) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A `MenuRadioItem`, chosen or not.
    pub(super) fn radio(mut self, chosen: bool) -> Self {
        self.check = Some(chosen);
        self.radio = true;
        self
    }

    pub(super) fn sub(mut self, sub: impl Into<String>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    pub(super) fn check(mut self, on: bool) -> Self {
        self.check = Some(on);
        self
    }

    pub(super) fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    pub(super) fn trailing(mut self, name: &'static str) -> Self {
        self.trailing = Some(name);
        self
    }

    /// Row heights measured in the captures: 34, 36 with an icon, caret or checkbox, 52 with a second line,
    /// 58 for the menu volume slider.
    pub fn height(&self) -> f32 {
        if matches!(self.act, Act::Volume | Act::InputVolume | Act::OutputVolume) {
            58.
        } else if self.sub.is_some() {
            52.
        } else if self.icon.is_some() || self.caret || self.check.is_some() {
            36.
        } else {
            34.
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Entry {
    Row(Row),
    Separator,
    /// Not in the pinned client's menus here: a group's label (`MenuGroup label`), for plugins' menus.
    Heading(&'static str),
}

/// A menu's height: its rows, 17px per separator, and the 8px padding and 1px border at the top and bottom.
/// A group label: 12/16 semibold muted text with 4px above and below and 8px at the sides.
const HEADING_HEIGHT: f32 = 24.;

fn menu_height(items: &[Entry]) -> f32 {
    items
        .iter()
        .map(|entry| match entry {
            Entry::Row(row) => row.height(),
            Entry::Separator => 17.,
            Entry::Heading(_) => HEADING_HEIGHT,
        })
        .sum::<f32>()
        + 18.
}

/// The layer's `autoInvert`: a menu that does not fit under the pointer opens above it, its bottom at the pointer, when
/// it fits there (the composer menu, `menus/composer-context-empty`); else it keeps the pointer and the window snaps it
/// 8px from the edge (the member menu).
fn flip_above(at: Point<Pixels>, height: f32, window_height: f32) -> Point<Pixels> {
    let y = f32::from(at.y);
    if y + height > window_height - 8. && y - height >= 8. {
        gpui::point(at.x, px(y - height))
    } else {
        at
    }
}

/// Drops separators that lead, trail or repeat, as the official lists do when a group is empty.
fn tidy(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for entry in entries {
        if entry == Entry::Separator && matches!(out.last(), None | Some(Entry::Separator)) {
            continue;
        }
        out.push(entry);
    }
    if out.last() == Some(&Entry::Separator) {
        out.pop();
    }
    out
}

fn group(entries: &mut Vec<Entry>, rows: Vec<Row>) {
    if rows.is_empty() {
        return;
    }
    entries.push(Entry::Separator);
    entries.extend(rows.into_iter().map(Entry::Row));
}

/// Live Spotify entries of 285909: the popout links to all activity; only our own card has privacy settings.
pub(super) fn spotify_activity_items(own: bool, popout: bool) -> Vec<Entry> {
    let mut items = Vec::new();
    if popout {
        items.push(Entry::Row(Row::new(
            Act::ViewAllActivity,
            dc_intl::tr("View All Activity"),
        )));
    }
    if own {
        items.push(Entry::Row(Row::new(
            Act::ManageSpotifyPrivacy,
            dc_intl::tr("Manage Privacy"),
        )));
    }
    items
}

/// Module 285909 for a Recent activity card of the full profile (`display: "recent"`), in its order: for a Spotify
/// entry Connect Spotify without a linked account, else Play on Spotify on someone else's (285909 `F3`); View Game
/// Profile (534465 `Ay`) when the game's profile opens; Report Issue for a game (534465 `gA`, `zD`); Manage Privacy on
/// your own entry (module 939075). Own cards also append the Clear History danger row (module 754495 / 839785) in
/// `recent_activity_menu_items`.
pub(super) fn recent_activity_items(
    own: bool,
    spotify: Option<bool>,
    game: bool,
    profile: bool,
) -> Vec<Entry> {
    let mut items = Vec::new();
    match spotify {
        Some(false) => items.push(Entry::Row(Row::new(
            Act::ConnectSpotify,
            dc_intl::t!("XWSHTb", platform = "Spotify").to_owned(),
        ))),
        Some(true) if !own => items.push(Entry::Row(Row::new(
            Act::PlayOnSpotify,
            dc_intl::t!("rRffNz").to_owned(),
        ))),
        _ => {}
    }
    if profile {
        items.push(Entry::Row(Row::new(
            Act::ViewGameProfile,
            dc_intl::tr("View Game Profile"),
        )));
    }
    if game {
        items.push(Entry::Row(Row::new(
            Act::ReportGameIssue,
            dc_intl::tr("Report Issue"),
        )));
    }
    if own && (spotify.is_some() || game) {
        items.push(Entry::Row(Row::new(
            Act::ManageSpotifyPrivacy,
            dc_intl::tr("Manage Privacy"),
        )));
    }
    items
}

/// Module 485304 (`GuildModerationUserContextMenu`, `aria-label` `liqwPJ`): Raid / Safety Alert
/// user context menu with Profile/Message, Nickname/Kick/Ban, member Roles/Timeout/Move VC,
/// AutoMod Alert Action (`VWNyUu` / `l9GqxI`), Transfer Ownership (`Z5s7PM`), and Copy User ID (`/AXYnE`).
#[allow(clippy::too_many_arguments)]
pub(super) fn moderation_user_items(
    is_non_user_bot: bool,
    is_member: bool,
    can_manage_nick: bool,
    can_kick: bool,
    can_ban: bool,
    can_timeout: bool,
    alert_completed: Option<bool>,
    can_transfer_ownership: bool,
) -> Vec<Entry> {
    let _aria = dc_intl::t("liqwPJ");
    let mut out = Vec::new();
    if !is_non_user_bot {
        group(
            &mut out,
            vec![
                Row::new(Act::Profile, dc_intl::tr("Profile")),
                Row::new(Act::Message, dc_intl::tr("Message")),
            ],
        );
        let mut g2 = Vec::new();
        if can_manage_nick {
            g2.push(Row::new(
                Act::ChangeNickname,
                dc_intl::tr("Change Nickname"),
            ));
        }
        if can_kick {
            g2.push(Row::new(Act::Kick, dc_intl::tr("Kick")).danger());
        }
        if can_ban {
            g2.push(Row::new(Act::Ban, dc_intl::tr("Ban")).danger());
        }
        group(&mut out, g2);
        if is_member {
            let mut g3 = vec![Row::new(Act::Roles, dc_intl::tr("Roles"))];
            if can_timeout {
                g3.push(Row::new(Act::Timeout, dc_intl::tr("Timeout")).danger());
            }
            group(&mut out, g3);
        }
        if let Some(completed) = alert_completed {
            let label = if completed {
                dc_intl::t("l9GqxI")
            } else {
                dc_intl::t("VWNyUu")
            };
            group(&mut out, vec![Row::new(Act::MarkAlertCompleted, label)]);
        }
        if can_transfer_ownership {
            group(
                &mut out,
                vec![Row::new(Act::TransferOwnership, dc_intl::t("Z5s7PM")).danger()],
            );
        }
    }
    group(
        &mut out,
        vec![Row::new(Act::CopyId, dc_intl::t("/AXYnE")).icon("menu_id")],
    );
    tidy(out)
}

/// Module 842810 (`badge-customization-context`): View Badge Details (`2ia+9V`, with `t3udZb` /
/// `nPQVxb` subtext on non-hideable badges), Move to Front (`BpXa17`), Move to Back (`4/7x+3`),
/// and Hide (`xSWJPo`) / Unhide (`RXOPc3`) Badge.
pub(super) fn badge_customization_items(
    badge_id: u64,
    can_reorder: bool,
    is_first: bool,
    is_last: bool,
    is_hidden: bool,
    tenure_hideable: bool,
) -> Vec<Entry> {
    // STAFF = 0, PREMIUM_TENURE = 10 (`988341.jg`).
    let is_staff = badge_id == 0;
    let is_non_hideable = is_staff || (!tenure_hideable && badge_id == 10);
    let mut details = Row::new(Act::ViewBadgeDetails, dc_intl::t("2ia+9V")).icon("circle_info");
    if is_non_hideable {
        details.sub = Some(
            if is_staff {
                dc_intl::t("t3udZb")
            } else {
                dc_intl::t("nPQVxb")
            }
            .to_owned(),
        );
    }
    let mut rows = vec![details];
    if can_reorder && !is_staff {
        if !is_first {
            rows.push(Row::new(Act::MoveBadgeFront, dc_intl::t("BpXa17")).icon("arrow_large_left"));
        }
        if !is_last {
            rows.push(Row::new(Act::MoveBadgeBack, dc_intl::t("4/7x+3")).icon("arrow_large_right"));
        }
    }
    if is_hidden {
        rows.push(Row::new(Act::UnhideBadge, dc_intl::t("RXOPc3")).icon("clips_eye"));
    } else if !is_non_hideable {
        rows.push(Row::new(Act::HideBadge, dc_intl::t("xSWJPo")).icon("eye_slash"));
    }
    rows.into_iter().map(Entry::Row).collect()
}

/// Module 285909 for a live `PLAYING` activity: View All Activity in a popout (`pD1L1u`), Report Issue
/// (`game-detection-report-issue` of module 534465), then Manage Privacy on our own card when the game is not an
/// embedded activity (module 939075, Activity Privacy on desktop). View Game Profile (534465 `Ay`) comes after View
/// All Activity when the game's record says its profile opens.
pub(super) fn game_activity_items(
    own: bool,
    popout: bool,
    embedded: bool,
    profile: bool,
) -> Vec<Entry> {
    let mut items = Vec::new();
    if popout {
        items.push(Entry::Row(Row::new(
            Act::ViewAllActivity,
            dc_intl::tr("View All Activity"),
        )));
    }
    if profile {
        items.push(Entry::Row(Row::new(
            Act::ViewGameProfile,
            dc_intl::tr("View Game Profile"),
        )));
    }
    items.push(Entry::Row(Row::new(
        Act::ReportGameIssue,
        dc_intl::tr("Report Issue"),
    )));
    if own && !embedded {
        items.push(Entry::Row(Row::new(
            Act::ManageSpotifyPrivacy,
            dc_intl::tr("Manage Privacy"),
        )));
    }
    items
}

/// The help page the composer menu's Languages row opens: `getArticleURL(SPELLCHECK)` (module 413756).
const SPELLCHECK_HELP: &str = "https://support.discord.com/hc/en-us/articles/360000877191";

/// What the composer's text menu was opened on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ComposerMenu {
    /// The misspelled word under the click: its byte range and text.
    pub word: Option<(std::ops::Range<usize>, String)>,
    pub suggestions: Vec<String>,
    /// A learned word that stands in the text (`findLearnedWordIn`).
    pub learned: Option<String>,
    pub selection: bool,
    pub enabled: bool,
    /// The send button shows in the composer (`isSubmitButtonEnabled`).
    pub send_button: bool,
    /// A staff account with text selected: the AI rows (module 194400 `F`), and what is in flight.
    pub ai: bool,
    pub ai_busy: Option<super::composer_ai::Busy>,
}

/// `textarea-context` (module 194400) with the spelling section of module 413756: the corrections, then Add to
/// Dictionary (or Remove from Dictionary when the click is on no misspelling and the text holds a learned word), the
/// Spellcheck switch and Languages, then Cut and Copy with a selection, then Paste; above them, ungrouped, Suggestions (a
/// submenu with the Slash Commands checkbox) and the Send Message Button checkbox, which a chat composer always has
/// (`commands.enabled`, `submit.button`). The AI rows of the official menu are account features this client does not
/// have.
/// `m` in module 586193: Report App (danger, a flag), then Copy Application ID in its own group when developer mode is on
/// (`devmode-copy-id`, module 50268). The page's Copy Link button covers the wide layout, so the menu has no such row.
/// `Y` of module 40989 (`user-profile-widget-context-menu`): Report Widget, danger, with a flag.
pub(super) fn profile_widget_items() -> Vec<Entry> {
    vec![Entry::Row(
        Row::new(Act::ReportWidget, dc_intl::t!("D4GvHE"))
            .icon("menu_flag")
            .danger(),
    )]
}

/// The activity popout's "..." menu (`content-inventory-context`, module 315246): Profile and, for a game with a
/// profile, Game Profile; then in developer mode Copy User ID and, for an entry of an application, Copy Application ID.
pub(super) fn inventory_author_items(
    developer: bool,
    game_profile: bool,
    application: bool,
) -> Vec<Entry> {
    let mut out = vec![Entry::Row(Row::new(Act::Profile, dc_intl::t("LYju5J")))];
    if game_profile {
        out.push(Entry::Row(Row::new(
            Act::ViewGameProfile,
            dc_intl::t("f7aVGn"),
        )));
    }
    if developer {
        let mut copies = vec![Row::new(Act::CopyId, dc_intl::t("/AXYnE")).icon("menu_id")];
        if application {
            copies.push(Row::new(Act::CopyApplicationId, dc_intl::t("FfCL+6")).icon("menu_id"));
        }
        group(&mut out, copies);
    }
    out
}

pub(super) fn app_directory_items(developer: bool) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::ReportApp, dc_intl::tr("Report App"))
            .icon("menu_flag")
            .danger(),
    )];
    group(
        &mut out,
        if developer {
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Application ID")).icon("menu_id")]
        } else {
            Vec::new()
        },
    );
    out
}

/// `app-details-more-menu` of module 621377: Report App (danger), then Copy App ID (`+NP/b2`) in its own group in
/// developer mode. Open Store and Add App need the storefront and the install flow of the page, which this client does
/// not have yet.
pub(super) fn launcher_app_items(developer: bool) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::ReportApp, dc_intl::tr("Report App")).danger(),
    )];
    group(
        &mut out,
        if developer {
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy App ID")).icon("menu_id")]
        } else {
            Vec::new()
        },
    );
    out
}

/// `game-profile-context` of module 581745: Report Issue (danger, `game-profile-something-wrong`), then Copy Game ID in
/// its own group in developer mode.
/// Module 233503: the favourite row (Favorite or Unfavorite Emoji, `None` when it cannot be a favourite), then in
/// developer mode Copy Emoji for a unicode emoji, or Copy Emoji ID and Copy Emoji Image Link for a custom one.
pub(super) fn picker_emoji_items(
    favorited: Option<bool>,
    custom: bool,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    match favorited {
        Some(true) => out.push(Entry::Row(
            Row::new(Act::FavoriteExpression, dc_intl::tr("Unfavorite Emoji"))
                .icon("clips_star_outline"),
        )),
        Some(false) => out.push(Entry::Row(
            Row::new(Act::FavoriteExpression, dc_intl::tr("Favorite Emoji")).icon("clips_star"),
        )),
        None => {}
    }
    if developer {
        if custom {
            out.push(Entry::Row(
                Row::new(Act::CopyId, dc_intl::tr("Copy Emoji ID")).icon("menu_id"),
            ));
            out.push(Entry::Row(
                Row::new(
                    Act::CopyExpressionLink,
                    dc_intl::tr("Copy Emoji Image Link"),
                )
                .icon("menu_copy_message_link"),
            ));
        } else {
            out.push(Entry::Row(Row::new(
                Act::CopyEmoji,
                dc_intl::tr("Copy Emoji"),
            )));
        }
    }
    out
}

/// Module 233503 for a sticker: the favourite row, then in developer mode Copy Sticker ID and Copy Sticker Image Link.
pub(super) fn picker_sticker_items(favorited: Option<bool>, developer: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    match favorited {
        Some(true) => out.push(Entry::Row(
            Row::new(Act::FavoriteExpression, dc_intl::tr("Unfavorite Sticker"))
                .icon("clips_star_outline"),
        )),
        Some(false) => out.push(Entry::Row(
            Row::new(Act::FavoriteExpression, dc_intl::tr("Favorite Sticker")).icon("clips_star"),
        )),
        None => {}
    }
    if developer {
        out.push(Entry::Row(
            Row::new(Act::CopyId, dc_intl::tr("Copy Sticker ID")).icon("menu_id"),
        ));
        out.push(Entry::Row(
            Row::new(
                Act::CopyExpressionLink,
                dc_intl::tr("Copy Sticker Image Link"),
            )
            .icon("menu_copy_message_link"),
        ));
    }
    out
}

/// What decides a sound's `sound-button-context` rows (module 923819).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SoundFacts {
    /// `canManageGuildExpressions` of the sound's own server (`null` for the defaults).
    pub can_manage: bool,
    /// `canUseCustomCallSounds` (Nitro) and a call's server (`activeCallGuildId`).
    pub entrance: bool,
    /// A default sound (guild `0`): no Download Sound.
    pub default_sound: bool,
    pub developer: bool,
}

/// Module 923819 in one group: Edit Sound, the two entrance rows, Download Sound, Copy Sound ID (developer mode,
/// module 50268). No icons: the rows are plain `MenuItem`s.
pub(super) fn sound_items(facts: SoundFacts) -> Vec<Entry> {
    let mut out = Vec::new();
    if facts.can_manage {
        out.push(Entry::Row(Row::new(Act::EditSound, dc_intl::t("ponZcG"))));
    }
    if facts.entrance {
        out.push(Entry::Row(Row::new(
            Act::EntranceServer,
            dc_intl::t("p2hUt7"),
        )));
        out.push(Entry::Row(Row::new(
            Act::EntranceGlobal,
            dc_intl::t("/yA6Qd"),
        )));
    }
    if !facts.default_sound {
        out.push(Entry::Row(Row::new(
            Act::DownloadSound,
            dc_intl::t("/fzLLK"),
        )));
    }
    if facts.developer {
        out.push(Entry::Row(
            Row::new(Act::CopyId, dc_intl::t("HJikXp")).icon("menu_id"),
        ));
    }
    out
}

pub(super) fn game_profile_items(developer: bool) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::ReportGameIssue, dc_intl::tr("Report Issue"))
            .icon("shop_circle_error")
            .danger(),
    )];
    group(
        &mut out,
        if developer {
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Game ID")).icon("menu_id")]
        } else {
            Vec::new()
        },
    );
    out
}

pub(super) fn composer_items(menu: &ComposerMenu) -> Vec<Entry> {
    let mut out = vec![
        Entry::Row(Row::new(Act::Suggestions, dc_intl::tr("Suggestions")).caret()),
        Entry::Row(
            Row::new(Act::SubmitButton, dc_intl::tr("Send Message Button")).check(menu.send_button),
        ),
    ];
    group(
        &mut out,
        menu.suggestions
            .iter()
            .take(spellcheck::MAX_SUGGESTIONS)
            .enumerate()
            .map(|(index, word)| Row::new(Act::Correction(index as u8), word.clone()))
            .collect(),
    );
    let mut spelling = Vec::new();
    if menu.word.is_some() {
        spelling.push(Row::new(
            Act::AddToDictionary,
            dc_intl::tr("Add to Dictionary"),
        ));
    }
    if menu.learned.is_some() && menu.word.is_none() {
        spelling.push(Row::new(
            Act::RemoveFromDictionary,
            dc_intl::tr("Remove from Dictionary"),
        ));
    }
    spelling.push(Row::new(Act::Spellcheck, dc_intl::tr("Spellcheck")).check(menu.enabled));
    if menu.enabled {
        spelling.push(Row::new(Act::SpellLanguages, dc_intl::tr("Languages")));
    }
    if menu.ai {
        use super::composer_ai::Busy;
        let busy = menu.ai_busy.is_some();
        spelling.push(
            Row::new(
                Act::AiFixGrammar,
                dc_intl::tr(if menu.ai_busy == Some(Busy::Grammar) {
                    "Fixing Grammar"
                } else {
                    "Fix Grammar"
                }),
            )
            .trailing("magic_wand")
            .disabled(busy),
        );
        spelling.push(
            Row::new(
                Act::AiTranslate,
                dc_intl::tr(if matches!(menu.ai_busy, Some(Busy::Translate(_))) {
                    "Translating..."
                } else {
                    "Translate"
                }),
            )
            .caret()
            .disabled(busy),
        );
        spelling.push(
            Row::new(Act::AiTransforms, dc_intl::tr("Transforms"))
                .trailing("magic_wand")
                .caret(),
        );
    }
    group(&mut out, spelling);
    let mut clipboard = Vec::new();
    if menu.selection {
        clipboard.push(Row::new(Act::Cut, dc_intl::tr("Cut")).shortcut("Ctrl+X"));
        clipboard.push(Row::new(Act::Copy, dc_intl::tr("Copy")).shortcut("Ctrl+C"));
    }
    clipboard.push(Row::new(Act::Paste, dc_intl::tr("Paste")).shortcut("Ctrl+V"));
    group(&mut out, clipboard);
    tidy(out)
}

/// `textarea-context` of module 216603, for every field but the composer: the corrections of module 413756, then Add to
/// Dictionary (or Remove from Dictionary), the Spellcheck switch and Languages, then Cut and Copy when text is
/// selected, then Paste.
pub(super) fn text_area_items(menu: &ComposerMenu) -> Vec<Entry> {
    let full = composer_items(&ComposerMenu {
        ai: false,
        ..menu.clone()
    });
    // The composer's ungrouped Suggestions and Send Message Button rows are its own.
    tidy(
        full.into_iter()
            .filter(|entry| {
                !matches!(entry, Entry::Row(row) if matches!(row.act, Act::Suggestions | Act::SubmitButton))
            })
            .collect(),
    )
}

/// What a channel menu depends on.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ChannelFacts {
    pub voice: bool,
    pub unread: bool,
    pub can_manage: bool,
    pub can_invite: bool,
    pub developer: bool,
    pub hide_names: bool,
    /// A voice channel with a status that the manager, outside the channel, may clear (module 671483).
    pub clear_status: bool,
    /// Join Without Entrance Sound (module 217563): a voice or Stage channel the account may connect to and is not in,
    /// with an entrance sound set for this guild or everywhere.
    pub join_quiet: bool,
    /// Report Stage (module 304694): a Stage channel whose Stage is live.
    pub report_stage: bool,
    /// The channel list opt-in row of module 969128, when opt-in is on in a Community server (`jN` of module 395504).
    pub list_opt_in: Option<ListOptIn>,
    /// Re-hide Spoiler Channel (module 823255 `v`): a spoiler channel the account agreed to.
    pub rehide_spoiler: bool,
    /// Module 687340 (`ChannelTabsStore`): shows "Open in New Tab" (`5Qo0S6`) between Invite and Pin.
    pub channel_tabs_enabled: bool,
}

/// Module 687340 (`ChannelTabsStore`): one open channel tab (max 25).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChannelTab {
    pub id: u64,
    pub guild_id: Option<Id>,
    pub channel_id: Id,
    pub pinned: bool,
}

/// Module 687340 (`ChannelTabsStore`): manages open channel tabs (cap 25, pin/unpin, active focus).
#[derive(Clone, Debug, Default)]
pub(crate) struct ChannelTabsState {
    pub enabled: bool,
    pub tabs: Vec<ChannelTab>,
    pub active_tab_id: Option<u64>,
    next_id: u64,
}

impl ChannelTabsState {
    pub const MAX_TABS: usize = 25;

    pub fn open_channel(&mut self, guild_id: Option<Id>, channel_id: Id) -> u64 {
        if let Some(existing) = self.tabs.iter().find(|t| t.channel_id == channel_id) {
            self.active_tab_id = Some(existing.id);
            return existing.id;
        }
        if self.tabs.len() >= Self::MAX_TABS {
            if let Some(unpinned_idx) = self.tabs.iter().position(|t| !t.pinned) {
                self.tabs.remove(unpinned_idx);
            } else {
                self.tabs.remove(0);
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        self.tabs.push(ChannelTab {
            id,
            guild_id,
            channel_id,
            pinned: false,
        });
        self.active_tab_id = Some(id);
        id
    }

    pub fn close_tab(&mut self, tab_id: u64) -> Option<ChannelTab> {
        let pos = self.tabs.iter().position(|t| t.id == tab_id)?;
        let removed = self.tabs.remove(pos);
        if self.active_tab_id == Some(tab_id) {
            self.active_tab_id = self
                .tabs
                .get(pos.min(self.tabs.len().saturating_sub(1)))
                .map(|t| t.id);
        }
        Some(removed)
    }

    pub fn toggle_pin(&mut self, tab_id: u64) -> Option<bool> {
        let tab = self.tabs.iter_mut().find(|t| t.id == tab_id)?;
        tab.pinned = !tab.pinned;
        Some(tab.pinned)
    }

    pub fn set_active(&mut self, tab_id: u64) -> Option<&ChannelTab> {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            self.active_tab_id = Some(tab.id);
            Some(tab)
        } else {
            None
        }
    }
}

/// Module 969128's row: Add to / Remove from Channel List by the channel's own opt-in, or Unfollow Channel Category
/// when its category is opted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListOptIn {
    Add,
    Remove,
    UnfollowCategory,
}

fn list_opt_in_row(opt_in: ListOptIn) -> Row {
    match opt_in {
        ListOptIn::Add => Row::new(Act::ChannelListOptIn, dc_intl::t("9mysCh")),
        ListOptIn::Remove => Row::new(Act::ChannelListOptIn, dc_intl::t("3zySTA")),
        ListOptIn::UnfollowCategory => Row::new(Act::UnfollowCategory, dc_intl::t("jNphKT")),
    }
}

/// `A` of module 969128: nothing for a thread or without opt-in; a category's own row; Unfollow Channel Category for a
/// channel whose category is opted in; else the channel's own row.
pub(super) fn list_opt_in(
    enabled: bool,
    thread: bool,
    category: bool,
    opted_in: bool,
    parent_opted_in: bool,
) -> Option<ListOptIn> {
    if !enabled || thread {
        return None;
    }
    if !category && parent_opted_in {
        return Some(ListOptIn::UnfollowCategory);
    }
    Some(if opted_in {
        ListOptIn::Remove
    } else {
        ListOptIn::Add
    })
}

pub(super) fn channel_items(facts: ChannelFacts, level: &str) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!facts.unread),
    )];
    group(
        &mut out,
        vec![Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star")],
    );
    let mut share = Vec::new();
    if facts.can_invite {
        share.push(Row::new(
            Act::Invite,
            if facts.voice {
                dc_intl::tr("Invite to Voice")
            } else {
                dc_intl::tr("Invite to Channel")
            },
        ));
    }
    if facts.channel_tabs_enabled {
        share.push(Row::new(Act::OpenInNewTab, dc_intl::t("5Qo0S6")));
    }
    share.push(Row::new(Act::PinChannel, dc_intl::tr("Pin Channel to Top")));
    // `channel-actions` of module 823255: Invite, Open in New Tab, Pin, the opt-in row (969128), Copy Link.
    share.extend(facts.list_opt_in.map(list_opt_in_row));
    share.push(Row::new(Act::CopyLink, dc_intl::tr("Copy Link")));
    group(&mut out, share);
    if facts.voice {
        // `voice-actions` of module 428631: Join Without Entrance Sound, Open Chat, the status row, Hide Names, then
        // Report Stage.
        let mut voice = Vec::new();
        if facts.join_quiet {
            voice.push(Row::new(Act::JoinQuiet, dc_intl::t("saLMWc")));
        }
        voice.push(Row::new(Act::OpenChat, dc_intl::tr("Open Chat")));
        if facts.clear_status {
            voice.push(Row::new(
                Act::ClearStatus,
                dc_intl::tr("Clear Channel Status"),
            ));
        }
        voice.push(Row::new(Act::HideNames, dc_intl::tr("Hide Names")).check(facts.hide_names));
        if facts.report_stage {
            voice.push(
                Row::new(Act::ReportStage, dc_intl::t("JGj6Ci"))
                    .icon("menu_flag")
                    .danger(),
            );
        }
        group(&mut out, voice);
    }
    // A voice channel's menu has no Notification Settings (its capture, `voice-row`).
    let mut alerts = vec![Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret()];
    if !facts.voice {
        alerts.push(
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        );
    }
    group(&mut out, alerts);
    // The `spoiler` group of module 823255, after the notifications.
    if facts.rehide_spoiler {
        group(
            &mut out,
            vec![Row::new(Act::RehideSpoiler, dc_intl::t("ix2UVZ"))],
        );
    }
    if facts.can_manage {
        group(
            &mut out,
            vec![Row::new(Act::MoveTo, dc_intl::tr("Move to...")).caret()],
        );
        group(
            &mut out,
            vec![
                Row::new(Act::EditChannel, dc_intl::tr("Edit Channel")),
                Row::new(Act::Duplicate, dc_intl::tr("Duplicate Channel")),
                Row::new(
                    Act::CreateChannel,
                    if facts.voice {
                        dc_intl::tr("Create Voice Channel")
                    } else {
                        dc_intl::tr("Create Text Channel")
                    },
                ),
                Row::new(Act::DeleteChannel, dc_intl::tr("Delete Channel")).danger(),
            ],
        );
    }
    if facts.developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Channel ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Module 113255 (`CHANNEL_ACTIVITY_FEED_VOICE_MENU`, "Channel Actions"): a voice channel's menu in Active Now. Edit
/// Channel; Invite to Voice, Duplicate Channel, Create Voice Channel; Delete Channel; Copy Channel ID (the hooks of
/// modules 317910, 475777, 533957, 477190, 307623 and 50268, each behind its own permission).
pub(super) fn activity_voice_items(
    can_manage: bool,
    can_invite: bool,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    if can_manage {
        group(
            &mut out,
            vec![Row::new(Act::EditChannel, dc_intl::tr("Edit Channel"))],
        );
    }
    let mut actions = Vec::new();
    if can_invite {
        actions.push(Row::new(Act::Invite, dc_intl::tr("Invite to Voice")));
    }
    if can_manage {
        actions.push(Row::new(Act::Duplicate, dc_intl::tr("Duplicate Channel")));
        actions.push(Row::new(
            Act::CreateChannel,
            dc_intl::tr("Create Voice Channel"),
        ));
    }
    group(&mut out, actions);
    if can_manage {
        group(
            &mut out,
            vec![Row::new(Act::DeleteChannel, dc_intl::tr("Delete Channel")).danger()],
        );
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Channel ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// The menu of the Favorites star (frame menus2/favorites-rail-menu).
/// What the channel header's menu (module 834881) depends on.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TitleFacts {
    pub voice: bool,
    pub can_manage: bool,
    pub can_invite: bool,
    pub developer: bool,
    pub pinned: bool,
    pub favorite: bool,
    /// Opened on the topic (`includeTopic`): Copy Topic takes Notification Settings' place.
    pub topic: bool,
    pub list_opt_in: Option<ListOptIn>,
}

/// Module 834881 (`channel-context`, "Channel Actions") from the channel header: Pin Channel to Top / Unpin Channel
/// (704543) and the opt-in row (969128); Mute Channel; Add to Favorites (438653 `z`); Copy Topic (`includeTopic`)
/// or Notification Settings, and Edit Channel; Invite, Copy Link, Duplicate Channel, Create Text Channel, Create
/// Voice Channel, Delete Channel; Remove from Favorites (438653 `C`); Copy Channel ID.
pub(super) fn channel_title_items(facts: TitleFacts, level: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut first = vec![Row::new(
        Act::PinChannel,
        if facts.pinned {
            dc_intl::t("M5PWSf")
        } else {
            dc_intl::t("RMpwZu")
        },
    )];
    first.extend(facts.list_opt_in.map(list_opt_in_row));
    group(&mut out, first);
    group(
        &mut out,
        vec![Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret()],
    );
    if !facts.favorite {
        group(
            &mut out,
            vec![Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star")],
        );
    }
    let mut middle = vec![if facts.topic {
        Row::new(Act::CopyTopic, dc_intl::t("Tb3Vst"))
    } else {
        Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
            .sub(level)
            .caret()
    }];
    if facts.can_manage {
        middle.push(Row::new(Act::EditChannel, dc_intl::tr("Edit Channel")));
    }
    group(&mut out, middle);
    let mut actions = Vec::new();
    if facts.can_invite {
        actions.push(Row::new(
            Act::Invite,
            if facts.voice {
                dc_intl::tr("Invite to Voice")
            } else {
                dc_intl::tr("Invite to Channel")
            },
        ));
    }
    actions.push(Row::new(Act::CopyLink, dc_intl::tr("Copy Link")));
    if facts.can_manage {
        actions.push(Row::new(Act::Duplicate, dc_intl::tr("Duplicate Channel")));
        actions.push(Row::new(
            Act::CreateChannel,
            dc_intl::tr("Create Text Channel"),
        ));
        actions.push(Row::new(
            Act::CreateChannel,
            dc_intl::tr("Create Voice Channel"),
        ));
        actions.push(Row::new(Act::DeleteChannel, dc_intl::tr("Delete Channel")).danger());
    }
    group(&mut out, actions);
    if facts.favorite {
        group(
            &mut out,
            vec![Row::new(Act::Favorite, dc_intl::tr("Remove from Favorites")).danger()],
        );
    }
    if facts.developer {
        group(&mut out, vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k"))]);
    }
    tidy(out)
}

/// Module 822775's popout (`edit-profile-popout`, "Profile Actions"): Edit Per-server Profile ("Visible only to those
/// in this server") and Edit Main Profile ("Default profile and visible to everyone").
pub(super) fn edit_profile_items() -> Vec<Entry> {
    vec![
        Entry::Row(Row::new(Act::EditGuildProfile, dc_intl::t("PKQB/H")).sub(dc_intl::t("VYHWKJ"))),
        Entry::Row(Row::new(Act::EditMainProfile, dc_intl::t("HmFaFB")).sub(dc_intl::t("+EERMk"))),
    ]
}

/// Module 807431 (`guild-browse-channels-context-menu`, "Actions"): Edit Onboarding for a Community server's managers
/// (`rs` of module 961973: Manage Server and Manage Roles), then Show All Channels (module 36942, checked while opt-in
/// is off) in a Community server or for staff.
pub(super) fn browse_channels_items(edit_onboarding: bool, show_all: Option<bool>) -> Vec<Entry> {
    let mut rows = Vec::new();
    if edit_onboarding {
        rows.push(Row::new(Act::EditOnboarding, dc_intl::t("X70lV6")));
    }
    if let Some(checked) = show_all {
        rows.push(Row::new(Act::ShowAllChannels, dc_intl::t("FB2ZZV")).check(checked));
    }
    rows.into_iter().map(Entry::Row).collect()
}

/// `channel-mention-context` (module 223998): Copy Link with the link icon, then the developer Copy Channel ID.
pub(super) fn channel_mention_items(developer: bool) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::CopyLink, dc_intl::tr("Copy Link")).icon("menu_copy_message_link"),
    )];
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Channel ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// The menu's accessible name (`aria-label` of its `Menu`): "Thread Actions" (module 949488, `thread-context`), "Link
/// Options" (module 740024) and "Forum Tag Actions" (module 960015).
pub(super) fn menu_aria_label(target: Target) -> Option<&'static str> {
    match target {
        Target::Thread(_) => Some(dc_intl::t("1NBjqb")),
        Target::AttachmentLink => Some(dc_intl::t("5oIOLX")),
        Target::ForumTag(_) => Some(dc_intl::t("AzTwiu")),
        // Module 646938: `aria-label` "Actions".
        Target::RoleChip(_) => Some(dc_intl::t("ogxXGq")),
        Target::PermissionRow { role: false, .. } => Some(dc_intl::t("pJMipx")),
        Target::PermissionRow { role: true, .. } => Some(dc_intl::t("ltedOh")),
        Target::ProgressBar(_) => Some(dc_intl::t("m85s/h")),
        Target::RaidAlert(_) => Some(dc_intl::t("liqwPJ")),
        Target::BrowseChannels(_) => Some(dc_intl::t("ogxXGq")),
        Target::EditProfileMenu(_) => Some(dc_intl::t("AXIHpV")),
        Target::DmListMore => Some(dc_intl::t("/QQnjy")),
        Target::GdmCleanupSort => Some(dc_intl::t("yySzqH")),
        Target::PickerSort => Some(dc_intl::t("LxVjvJ")),
        Target::SettingsFooterMore => Some(dc_intl::t("6Ic4Ev")),
        Target::OverlayModReportChannel(_) | Target::ModReportChannel(_) => {
            Some(dc_intl::t("zp+z/E"))
        }
        Target::OverlayVoiceChannel(_) | Target::OverlayChannel(_) => Some(dc_intl::t("Xm41aV")),
        Target::MemberApplication { .. } => Some(dc_intl::t("liqwPJ")),
        Target::ChannelTab(_) => Some(dc_intl::t("dd5Eyn")),
        Target::OverlayUser { .. } => Some(dc_intl::t("ogxXGq")),
        Target::GameMention(_) => Some(dc_intl::t("Hf9fuS")),
        Target::Image | Target::Link => Some(dc_intl::t("Zow2V5")),
        Target::CommandPermId(_) => Some(dc_intl::t("ogxXGq")),
        Target::CommandPermRole { .. } => Some(dc_intl::t("337Ja9")),
        Target::TextSelection => Some(dc_intl::t("s285pq")),
        Target::ActivityPopoutOverflow { .. } => Some(dc_intl::t("SS9Y6P")),
        Target::ChannelChatPanelOverflow(_) => Some(dc_intl::t("ogxXGq")),
        _ => None,
    }
}

/// `app-channel-chat-panel-overflow` (module 108926): single item `IxVmZi` ("Open in Full View").
pub(super) fn channel_chat_panel_overflow_items() -> Vec<Entry> {
    vec![Entry::Row(Row::new(
        Act::OpenChannelFullView,
        dc_intl::t("IxVmZi"),
    ))]
}

/// Module 165747 (`guild-integrations-permission-role-context`, `aria-label` `337Ja9` "Server Role Actions"):
/// Emits `arFPfJ` ("View Server As Role", gated on `canImpersonateRole`) and `sMsaLg` ("Copy Role ID", gated on developer mode).
pub(super) fn command_perm_role_items(can_view_as_role: bool, developer: bool) -> Vec<Entry> {
    let mut items = Vec::new();
    if can_view_as_role {
        items.push(Entry::Row(
            Row::new(Act::ViewAsRole, dc_intl::t("arFPfJ")).icon("arrow_large_right"),
        ));
    }
    if developer {
        items.push(Entry::Row(
            Row::new(Act::CopyId, dc_intl::t("sMsaLg")).icon("menu_id"),
        ));
    }
    items
}

/// Module 177079 (`image-context`, `aria-label` `Zow2V5` "Image Actions"):
/// Group 1 (`115184`): Copy Image (`tvUqWn`), Save Image (`PeXhgO`) gated by `253400` (`canCopyImage`/`canSaveImage`).
/// Group 2 (`777933`): Copy Image/Media/Link + Open Image/Media/Link (`BrowserIcon` leading, `LinkExternalSmallIcon` trailing).
pub(super) fn image_context_items(url: &str) -> Vec<Entry> {
    use super::menu::{LinkKind, can_copy_image, can_save_image};
    let (copy_label, open_label) = match LinkKind::of(url) {
        LinkKind::ImageLink => (dc_intl::t("8xHmxo"), dc_intl::t("w8ldGK")),
        LinkKind::MediaLink => (dc_intl::t("92CPQ+"), dc_intl::t("q5FbIB")),
        _ => (dc_intl::t("WqhZss"), dc_intl::t("wuRE8M")),
    };
    let mut out = Vec::new();
    let mut image_rows = Vec::new();
    if can_copy_image(url) {
        image_rows.push(Row::new(Act::CopyImage, dc_intl::t("tvUqWn")).icon("clips_image"));
    }
    if can_save_image(url) {
        image_rows.push(Row::new(Act::SaveImage, dc_intl::t("PeXhgO")).icon("clips_image"));
    }
    group(&mut out, image_rows);
    group(
        &mut out,
        vec![
            Row::new(Act::CopyLink, copy_label).icon("menu_copy_message_link"),
            Row::new(Act::OpenLink, open_label)
                .icon("menu_browser")
                .trailing("link_external_small"),
        ],
    );
    tidy(out)
}

/// Module 945896 (`image-context` for `<a href>`, aria-label `Zow2V5` "Image Actions") + `777933`:
/// link-only native context menu skipping `Copy Image`/`Save Image` and adding `mailto:`/`tel:`/`sms:`
/// contact rows (`ZYLVKo` "Copy Email Address", `3zozoR` "Copy Phone Number", `+wbjMW` "Send Text Message").
pub(super) fn link_context_items(href: &str) -> Vec<Entry> {
    use super::menu::LinkKind;
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let kind = LinkKind::of(trimmed);
    let lower = trimmed.to_ascii_lowercase();
    let (copy_label, open_label) = match kind {
        LinkKind::ImageLink => (dc_intl::t("8xHmxo"), dc_intl::t("w8ldGK")),
        LinkKind::MediaLink => (dc_intl::t("92CPQ+"), dc_intl::t("q5FbIB")),
        _ => (dc_intl::t("WqhZss"), dc_intl::t("wuRE8M")),
    };
    let mut rows = vec![Row::new(Act::CopyLink, copy_label).icon("menu_copy_message_link")];
    match kind {
        LinkKind::Mail => {
            rows.push(
                Row::new(Act::CopyContact, dc_intl::t("ZYLVKo")).icon("menu_copy_message_link"),
            );
        }
        LinkKind::Tel => {
            rows.push(
                Row::new(Act::CopyContact, dc_intl::t("3zozoR")).icon("menu_copy_message_link"),
            );
            if lower.starts_with("tel:") {
                rows.push(Row::new(Act::SendSms, dc_intl::t("+wbjMW")).icon("menu_browser"));
            }
        }
        _ => {}
    }
    rows.push(
        Row::new(Act::OpenLink, open_label)
            .icon("menu_browser")
            .trailing("link_external_small"),
    );
    tidy(rows.into_iter().map(Entry::Row).collect())
}

/// Module 898811 (`text-context`, aria-label `s285pq` "Text Actions"):
/// Group 1 (`826308`): Search with Google (`Rd/Mko`, `MagnifyingGlassIcon`) when text is non-empty.
/// Group 2: Copy (`OpuAlK`).
pub(super) fn text_selection_items(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    if !text.is_empty() {
        group(
            &mut out,
            vec![Row::new(Act::SearchGoogle, dc_intl::t("Rd/Mko")).icon("search")],
        );
    }
    group(
        &mut out,
        vec![Row::new(Act::CopySelection, dc_intl::t("OpuAlK"))],
    );
    tidy(out)
}

/// Module 907647 (`report-to-mod-channel-context`, aria-label `zp+z/E` "Mod Queue Channel Actions"):
/// Desktop channel context menu for `IS_MODERATOR_REPORT_CHANNEL` (`flags & (1 << 19) != 0`),
/// 7 groups: Mark As Read | Add to Favorites | Copy Link | Mute + Notifications | Edit Channel |
/// Remove from Favorites (danger) | Copy Channel ID (`gFHI3k`).
pub(super) fn report_to_mod_channel_items(
    unread: bool,
    favorite: bool,
    can_edit: bool,
    level: &'static str,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    group(
        &mut out,
        vec![Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread)],
    );
    if !favorite {
        group(
            &mut out,
            vec![Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star")],
        );
    }
    group(
        &mut out,
        vec![Row::new(Act::CopyLink, dc_intl::t("WqhZss"))],
    );
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    if can_edit {
        group(
            &mut out,
            vec![Row::new(Act::EditChannel, dc_intl::t("3gUsJb"))],
        );
    }
    if favorite {
        group(
            &mut out,
            vec![Row::new(Act::Favorite, dc_intl::tr("Remove from Favorites")).danger()],
        );
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Module 913525 (`activity-popout-overflow-popout`, aria-label `SS9Y6P` "Activity Actions"):
/// Optional Group 1 (`46486`): Device Permissions (`wum6n2`, `ShieldIcon`);
/// Group 2: Report App (`NgA5vp`, `FlagIcon`, danger).
pub(super) fn activity_popout_overflow_items(show_device_permissions: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    if show_device_permissions {
        let label = if dc_intl::has_key("wum6n2") {
            dc_intl::t("wum6n2")
        } else {
            dc_intl::tr("Device Permissions")
        };
        group(
            &mut out,
            vec![Row::new(Act::DevicePermissions, label).icon("role_shield")],
        );
    }
    group(
        &mut out,
        vec![
            Row::new(Act::ReportApp, dc_intl::t("NgA5vp"))
                .icon("menu_flag")
                .danger(),
        ],
    );
    tidy(out)
}

/// Module 740024 (`attachment-link-context`, `679164.AN`): parses hex `ex` query param and returns true when a
/// Discord CDN attachment URL is expired or within 1 hour of expiring and needs `POST /attachments/refresh-urls`.
pub(crate) fn attachment_url_needs_refresh(url: &str, now_secs: u64) -> bool {
    let lower = url.to_ascii_lowercase();
    let is_discord_cdn =
        lower.contains("://cdn.discordapp.com/") || lower.contains("://media.discordapp.net/");
    if !is_discord_cdn {
        return false;
    }
    let Some(query) = lower.split('?').nth(1) else {
        return true;
    };
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&') {
        if let Some(hex) = pair.strip_prefix("ex=")
            && let Ok(exp_secs) = u64::from_str_radix(hex, 16)
        {
            return exp_secs <= now_secs.saturating_add(3600);
        }
    }
    true
}

/// Module 740024 (`679164.AN`): extracts `refreshed_urls[0].refreshed` from `POST /attachments/refresh-urls` reply.
pub(crate) fn extract_refreshed_attachment_url(body: &serde_json::Value) -> Option<String> {
    let payload = body.get("body").unwrap_or(body);
    payload
        .get("refreshed_urls")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|entry| entry.get("refreshed"))
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Module 740024 (Link Options): Copy Media Link, Copy Text.
pub(super) fn attachment_link_items() -> Vec<Entry> {
    vec![
        Entry::Row(Row::new(Act::CopyLink, dc_intl::t("92CPQ+"))),
        Entry::Row(Row::new(Act::Copy, dc_intl::t("JrGD7E"))),
    ]
}

/// Module 495603 ("Channel Permissions Member Actions" / "Channel Permissions Role Actions"): Remove User or Remove
/// Role (danger, the trash can) unless it is @everyone, then Copy User ID or Copy Role ID in developer mode.
pub(super) fn permission_target_items(role: bool, everyone: bool, developer: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    if !everyone {
        let label = if role {
            dc_intl::t("T+3Adg")
        } else {
            dc_intl::t("hXfRwD")
        };
        out.push(Entry::Row(
            Row::new(Act::RemovePermission, label)
                .icon("channel_settings_trash")
                .danger(),
        ));
    }
    if developer {
        let label = if role {
            dc_intl::t("sMsaLg")
        } else {
            dc_intl::t("/AXYnE")
        };
        group(&mut out, vec![Row::new(Act::CopyId, label).icon("menu_id")]);
    }
    tidy(out)
}

/// Module 495372 ("User Settings Actions", `moderation-raid-context`): Security Actions, then Server Settings and
/// Report Raid.
pub(super) fn raid_alert_items() -> Vec<Entry> {
    let mut out = vec![Entry::Row(Row::new(
        Act::SecurityActions,
        dc_intl::t("UgXhdn"),
    ))];
    group(
        &mut out,
        vec![
            Row::new(Act::ModerationSettings, dc_intl::t("154/bL")),
            Row::new(Act::ReportRaid, dc_intl::t("cswId3")),
        ],
    );
    tidy(out)
}

/// Module 709843 ("Progress Bar Actions"): the one checkbox, Enable Progress Bar.
pub(super) fn progress_bar_items(enabled: bool) -> Vec<Entry> {
    vec![Entry::Row(
        Row::new(Act::ToggleProgressBar, dc_intl::t("0CJWP2")).check(enabled),
    )]
}

/// Module 960015 (Forum Tag Actions): Copy Tag ID, the only row; the menu opens in developer mode only.
pub(super) fn forum_tag_items() -> Vec<Entry> {
    vec![Entry::Row(
        Row::new(Act::CopyId, dc_intl::t("8VG6IY")).icon("menu_id"),
    )]
}

/// Module 50268 for a role (`devmode-copy-id-{id}`, "Copy Role ID" with the id icon), the only item of module 646938.
pub(super) fn role_chip_items() -> Vec<Entry> {
    vec![Entry::Row(
        Row::new(Act::CopyId, dc_intl::t("sMsaLg")).icon("menu_id"),
    )]
}

/// `channel-context` of module 194195 ("Channel Actions") for a channel of an Audit Log entry: Edit Channel (Edit
/// Category) for whoever may see it and manage channels, roles or webhooks (module 317910), Jump to Channel for a
/// channel that is not a category; Copy Channel ID in its own group in Developer Mode.
pub(super) fn audit_channel_items(category: bool, can_edit: bool, developer: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    if can_edit {
        out.push(Entry::Row(Row::new(
            Act::EditChannel,
            if category {
                dc_intl::t("zdPFs9")
            } else {
                dc_intl::t("3gUsJb")
            },
        )));
    }
    if !category {
        out.push(Entry::Row(Row::new(Act::GoToServer, dc_intl::t("bQIM40"))));
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k")).icon("menu_id")],
        );
    }
    tidy(out)
}

pub(super) fn favorites_items() -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::FavoritesSettings, dc_intl::tr("Thread Settings")).icon("menu_create_thread"),
    )];
    group(
        &mut out,
        vec![
            Row::new(Act::HideFavorites, dc_intl::tr("Hide Favorites"))
                .icon("eye_slash")
                .danger(),
        ],
    );
    tidy(out)
}

/// The menu of a channel inside the Favorites server (frame menus2/favorites-channel-menu): the unread mark, the way
/// back to its own server, the favourite's nickname, then the usual link, mute and notification rows, and the removal.
pub(super) fn favorite_channel_items(unread: bool, level: &str) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
    )];
    group(
        &mut out,
        vec![
            Row::new(Act::GoToServer, dc_intl::tr("Go to Server")),
            Row::new(Act::FavoritesNickname, dc_intl::tr("Change Nickname")),
        ],
    );
    group(
        &mut out,
        vec![Row::new(Act::CopyLink, dc_intl::tr("Copy Link"))],
    );
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    group(
        &mut out,
        vec![Row::new(Act::Favorite, dc_intl::tr("Remove from Favorites")).danger()],
    );
    tidy(out)
}

/// Favorites server category context menu (module 250737 `isCategory` branch: `"Rename Category"` `xXYKiP`).
pub(super) fn favorite_category_items(collapsed: bool) -> Vec<Entry> {
    let mut out = vec![
        Entry::Row(Row::new(Act::FavoritesNickname, dc_intl::t("xXYKiP"))),
        Entry::Row(
            Row::new(Act::CollapseCategory, dc_intl::tr("Collapse Category")).check(collapsed),
        ),
    ];
    group(
        &mut out,
        vec![Row::new(Act::DeleteChannel, dc_intl::tr("Delete Category")).danger()],
    );
    tidy(out)
}

pub(super) fn category_items(
    unread: bool,
    collapsed: bool,
    can_manage: bool,
    developer: bool,
    level: &str,
    list_opt_in: Option<ListOptIn>,
) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
    )];
    // `channel-actions` of module 914907: the opt-in row (969128), Collapse Category, Collapse All Categories.
    group(
        &mut out,
        list_opt_in
            .map(list_opt_in_row)
            .into_iter()
            .chain([
                Row::new(Act::CollapseCategory, dc_intl::tr("Collapse Category")).check(collapsed),
                Row::new(Act::CollapseAll, dc_intl::tr("Collapse All Categories")),
            ])
            .collect(),
    );
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Category")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    if can_manage {
        group(
            &mut out,
            vec![Row::new(Act::MoveTo, dc_intl::tr("Move to...")).caret()],
        );
        group(
            &mut out,
            vec![
                Row::new(Act::EditChannel, dc_intl::tr("Edit Category")),
                Row::new(Act::DeleteChannel, dc_intl::tr("Delete Category")).danger(),
            ],
        );
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Category ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Where a thread menu opened so view-switching and utility rows appear on the right surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThreadMenuSurface {
    #[default]
    Sidebar,
    Toolbar,
}

/// What the thread menu (`thread-context`, module 949488) depends on.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ThreadFacts {
    pub unread: bool,
    /// MANAGE_THREADS in the parent.
    pub manage: bool,
    pub owner: bool,
    pub joined: bool,
    pub developer: bool,
    pub archived: bool,
    pub locked: bool,
    /// The parent is a forum or media channel (`isForumPost`): the rows say "Post" instead of "Thread".
    pub forum_post: bool,
    /// The post carries the PINNED flag (`1 << 1`).
    pub pinned: bool,
    /// SEND_MESSAGES and SEND_MESSAGES_IN_THREADS in the thread and its parent (`L` of module 406704).
    pub can_send: bool,
    /// A post of a media channel (`isMediaThread`): it never offers Open.
    pub media: bool,
    /// A private thread (type 12) and its `thread_metadata.invitable`.
    pub private_thread: bool,
    pub invitable: bool,
    /// Edit Tags shows (module 565846): see `can_edit_tags`.
    pub edit_tags: bool,
    /// Surface that opened the menu (`None` in unit tests covering base rows).
    pub surface: Option<ThreadMenuSurface>,
    /// Whether this thread or post is currently shown in split view.
    pub in_split: bool,
    /// Whether this thread or post is currently shown in full view.
    pub in_full: bool,
    /// Whether opening in split view is supported right now.
    pub can_split: bool,
}

/// Module 565846: a forum post whose forum offers tags the account may use (`OT` of module 691060: the moderated ones
/// only with Manage Threads), edited by a member with Manage Threads in the forum or by the post's owner while the post
/// is not locked (`NI` of module 406704), in a post that is open, or archived and unlocked for one who can send in it
/// (`Id`).
pub(super) fn can_edit_tags(facts: &ThreadFacts, usable_tags: usize) -> bool {
    facts.forum_post
        && usable_tags > 0
        && (facts.manage || (!facts.locked && facts.owner))
        && (!facts.archived || (!facts.locked && facts.can_send))
}

/// The tags Edit Tags lists (`OT` of module 691060): the forum's, the moderated ones only with Manage Threads.
pub(super) fn usable_tags(
    available: &[dc_state::ForumTag],
    manage: bool,
) -> Vec<&dc_state::ForumTag> {
    available
        .iter()
        .filter(|tag| manage || !tag.moderated)
        .collect()
}

/// The applied-tag limit of module 565846 (`p.length >= 5`).
pub(super) const MAX_POST_TAGS: usize = 5;

/// One tag of the Edit Tags submenu: ticked when applied; a tag not applied is disabled once five are.
pub(super) fn edit_tag_rows(tags: &[&dc_state::ForumTag], applied: &[Id]) -> Vec<SubRow> {
    let full = applied.len() >= MAX_POST_TAGS;
    tags.iter()
        .map(|tag| {
            let on = applied.contains(&tag.id);
            SubRow {
                label: tag.name.clone(),
                on,
                disabled: full && !on,
                id: tag.id,
                checkbox: true,
                emoji_id: tag.emoji_id,
                emoji_name: tag.emoji_name.clone(),
                ..SubRow::default()
            }
        })
        .collect()
}

/// The applied tags after Edit Tags toggled `tag` (`updateForumPostTags`): removed when applied, else added while
/// under five; `None` when nothing changes.
pub(super) fn toggled_tags(applied: &[Id], tag: Id) -> Option<Vec<Id>> {
    if applied.contains(&tag) {
        return Some(applied.iter().copied().filter(|id| *id != tag).collect());
    }
    if applied.len() >= MAX_POST_TAGS {
        return None;
    }
    let mut next = applied.to_vec();
    next.push(tag);
    Some(next)
}

/// `gif-picker` of module 400017: Copy Link with the link icon.
pub(super) fn gif_picker_items() -> Vec<Entry> {
    vec![Entry::Row(
        Row::new(Act::CopyGifLink, dc_intl::tr("Copy Link")).icon("menu_copy_message_link"),
    )]
}

/// `lK` of module 406704 (`R(thread, canSend, manage)`): an archived thread may be opened again by whoever can send in
/// it, a locked one only with MANAGE_THREADS; never a media post.
fn can_unarchive(facts: ThreadFacts) -> bool {
    !facts.media
        && if facts.locked {
            facts.manage
        } else {
            facts.can_send
        }
}

/// `label` for a thread, or `post` for a forum post (`isForumPost()` of the thread menu's rows).
fn post_or(facts: ThreadFacts, post: &str, thread: &str) -> String {
    if facts.forum_post { post } else { thread }.to_owned()
}

pub(super) fn thread_items(facts: ThreadFacts, level: &str) -> Vec<Entry> {
    let ThreadFacts {
        unread,
        manage,
        owner,
        joined,
        developer,
        surface,
        in_split,
        in_full,
        can_split,
        ..
    } = facts;
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
    )];
    group(
        &mut out,
        vec![Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star")],
    );
    let mut own = Vec::new();
    if let Some(surface) = surface {
        if !in_full && (surface == ThreadMenuSurface::Sidebar || in_split) {
            own.push(Row::new(Act::OpenThreadFullView, dc_intl::t("IxVmZi")));
        }
        if !in_split && can_split {
            own.push(Row::new(Act::OpenThreadSplitView, dc_intl::t("bX7EaG")));
        }
    }
    if !joined {
        // Module 660273: "Follow Post" for a forum post.
        own.push(Row::new(
            Act::JoinThread,
            post_or(
                facts,
                dc_intl::tr("Follow Post"),
                dc_intl::tr("Join Thread"),
            ),
        ));
    }
    // Module 182061: an archived thread opens again (`unarchiveThread`, gated by `lK`), an active one closes
    // (`archiveThread`, gated by `NI`: Manage Threads or the thread's owner).
    if facts.archived && can_unarchive(facts) {
        own.push(Row::new(
            Act::OpenThread,
            post_or(facts, dc_intl::tr("Open Post"), dc_intl::tr("Open Thread")),
        ));
    } else if !facts.archived && (manage || owner) {
        own.push(Row::new(
            Act::CloseThread,
            post_or(
                facts,
                dc_intl::tr("Close Post"),
                dc_intl::tr("Close Thread"),
            ),
        ));
    }
    if manage {
        // Module 707792: Lock or Unlock by `isLockedThread()`.
        own.push(if facts.locked {
            Row::new(
                Act::UnlockThread,
                post_or(
                    facts,
                    dc_intl::tr("Unlock post"),
                    dc_intl::tr("Unlock Thread"),
                ),
            )
        } else {
            Row::new(
                Act::LockThread,
                post_or(facts, dc_intl::tr("Lock Post"), dc_intl::tr("Lock Thread")),
            )
        });
    }
    if manage || owner {
        // Module 200273.
        own.push(Row::new(
            Act::EditChannel,
            post_or(facts, dc_intl::tr("Edit Post"), dc_intl::tr("Edit Thread")),
        ));
    }
    if facts.edit_tags {
        own.push(Row::new(Act::EditTags, dc_intl::t!("436ZFw")).caret());
    }
    own.push(Row::new(Act::CopyLink, dc_intl::tr("Copy Link")));
    group(&mut out, own);
    if surface == Some(ThreadMenuSurface::Toolbar) {
        group(
            &mut out,
            vec![
                Row::new(Act::ThreadSearch, dc_intl::t("5h0QOP")),
                Row::new(Act::ThreadPins, dc_intl::t("2BSH7n")),
                Row::new(Act::ThreadJumpToTop, dc_intl::t("nFP4oa")),
            ],
        );
    }
    let mute = post_or(facts, dc_intl::tr("Mute Post"), dc_intl::tr("Mute Thread"));
    group(
        &mut out,
        vec![
            // `mute-disabled` (module 57907) until the account has joined the thread.
            if joined {
                Row::new(Act::Mute, mute).caret()
            } else {
                Row::new(Act::Mute, mute).disabled(true)
            },
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    // `admin-actions`: Anyone can invite (module 707653: a private thread, with MANAGE_THREADS), Pin Post (module
    // 41402: a post of a forum, with MANAGE_THREADS), then Delete (307623).
    let mut admin = Vec::new();
    if facts.private_thread && manage {
        admin.push(
            Row::new(Act::ToggleInvitable, dc_intl::tr("Anyone can invite")).check(facts.invitable),
        );
    }
    if facts.forum_post && manage {
        admin.push(if facts.pinned {
            Row::new(Act::UnpinPost, dc_intl::tr("Unpin Post"))
        } else {
            Row::new(Act::PinPost, dc_intl::tr("Pin Post"))
        });
    }
    if manage || owner {
        admin.push(
            Row::new(
                Act::DeleteChannel,
                post_or(
                    facts,
                    dc_intl::tr("Delete Post"),
                    dc_intl::tr("Delete Thread"),
                ),
            )
            .danger(),
        );
    }
    group(&mut out, admin);
    if joined {
        // Module 804006: "Unfollow Post" for a forum post.
        group(
            &mut out,
            vec![Row::new(
                Act::LeaveThread,
                post_or(
                    facts,
                    dc_intl::tr("Unfollow Post"),
                    dc_intl::tr("Leave Thread"),
                ),
            )],
        );
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Thread ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// What the server menu depends on.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GuildFacts {
    pub unread: bool,
    pub can_invite: bool,
    pub can_manage_channels: bool,
    pub can_create_events: bool,
    pub can_manage_guild: bool,
    pub hide_muted: bool,
    pub owner: bool,
    pub developer: bool,
    /// The `server-lockdown` item of module 664967: `Some(lockdown)` when shown.
    pub security_actions: Option<bool>,
}

pub(super) fn guild_items(facts: GuildFacts, level: &str) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!facts.unread),
    )];
    if facts.can_invite {
        group(
            &mut out,
            vec![Row::new(Act::Invite, dc_intl::tr("Invite to Server"))],
        );
    }
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Server")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
            Row::new(Act::HideMuted, dc_intl::tr("Hide Muted Channels")).check(facts.hide_muted),
        ],
    );
    let mut settings = Vec::new();
    if facts.can_manage_guild {
        settings.push(Row::new(Act::ServerSettings, dc_intl::tr("Server Settings")).caret());
    }
    settings.push(Row::new(
        Act::PrivacySettings,
        dc_intl::tr("Privacy Settings"),
    ));
    settings.push(Row::new(
        Act::EditProfile,
        dc_intl::tr("Edit Per-server Profile"),
    ));
    group(&mut out, settings);
    let mut create = Vec::new();
    if facts.can_manage_channels {
        create.push(Row::new(Act::CreateChannel, dc_intl::tr("Create Channel")));
        create.push(Row::new(
            Act::CreateCategory,
            dc_intl::tr("Create Category"),
        ));
    }
    if facts.can_create_events {
        create.push(Row::new(Act::CreateEvent, dc_intl::tr("Create Event")));
    }
    if !create.is_empty() {
        group(&mut out, create);
    }
    group(
        &mut out,
        vec![Row::new(Act::MoveTo, dc_intl::tr("Move to...")).caret()],
    );
    // Module 871638's last group: `server-lockdown` (module 664967, no icon here) and Leave Server.
    let mut last = Vec::new();
    if let Some(lockdown) = facts.security_actions {
        let label = if lockdown {
            dc_intl::t("+tSVi3")
        } else {
            dc_intl::t("EPlEdu")
        };
        last.push(Row::new(Act::SecurityActions, label).danger());
    }
    if !facts.owner {
        last.push(Row::new(Act::LeaveGuild, dc_intl::tr("Leave Server")).danger());
    }
    group(&mut out, last);
    if facts.developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Server ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Join-request guild right-click menu (`join-request-guild-context`, module 97187):
/// `rpFCLs` "Reapply" (when `REJECTED`), `OQFlFD` "Discard Application" (when `STARTED`) or
/// `mqtdmQ` "Withdraw Application" otherwise, plus `94lLD7` "Copy Server ID" in developer mode.
pub(super) fn join_request_guild_items(
    application_status: Option<&str>,
    developer: bool,
) -> Vec<Entry> {
    let _aria = dc_intl::t("HpQykc");
    let mut out = Vec::new();
    let mut actions = Vec::new();
    if application_status == Some(dc_state::guild_join_requests::REJECTED) {
        actions.push(Row::new(Act::ReapplyApplication, dc_intl::t("rpFCLs")));
    }
    let withdraw_label = if application_status == Some("STARTED") {
        dc_intl::t("OQFlFD")
    } else {
        dc_intl::t("mqtdmQ")
    };
    actions.push(Row::new(Act::WithdrawApplication, withdraw_label).danger());
    group(&mut out, actions);
    if developer {
        group(&mut out, vec![Row::new(Act::CopyId, dc_intl::t("94lLD7"))]);
    }
    tidy(out)
}

/// What a person's menu depends on.
#[derive(Clone, Debug, Default)]
pub(super) struct UserFacts {
    pub name: String,
    pub me: bool,
    pub bot: bool,
    pub in_guild: bool,
    pub friend: bool,
    pub nickname: bool,
    pub blocked: bool,
    pub ignored: bool,
    pub can_nick: bool,
    pub can_moderate: bool,
    pub can_kick: bool,
    pub can_ban: bool,
    /// "Open in Mod View" is offered (module 121127 `P`, module 985925 `q`): any moderation permission in the server.
    pub mod_view: bool,
    pub developer: bool,
    /// `Some(unread)` in a DM row, which adds the channel entries.
    pub dm: Option<bool>,
    pub invite_servers: bool,
    /// 313998: `Some(false)` offers Ring, `Some(true)` offers Stop Ringing, `None` neither.
    pub ring: Option<bool>,
    /// In the call we are in (never true unless a call is open): adds the voice rows.
    pub in_call: bool,
    /// Our own row with the media items (module 198229): `Some((muted, deafened))` offers Mute and Deafen.
    pub self_voice: Option<(bool, bool)>,
    /// The person is in a voice channel of this server (module 291247 `Z`).
    pub server_voice: Option<ServerVoice>,
    /// The person is in timeout and we may lift it.
    pub in_timeout: bool,
    /// Verify Member is offered: `Some(true)` when the member already bypasses verification (module 291247).
    pub verify: Option<bool>,
    /// How many rows the Roles submenu shows (the member's roles, or the ones we may give); none hides the row. The
    /// official's row is "Role" for one and "Roles" for more (`PCs0oo`, module 180798).
    pub roles: usize,
    pub voice_muted: bool,
    pub soundboard_muted: bool,
    pub video_disabled: bool,
    /// Module 949674: hide `Start a Call` when already in a 1-on-1 DM voice call with this user, or in a popout window.
    pub hide_call: bool,
    /// Module 385913 / 438653: the DM channel is already in Favorites (`Remove from Favorites` moves to a danger group near the end).
    pub dm_favorite: bool,
    /// Module 75139 / 107632: `showChatItems: false` omits `Mention`.
    pub omit_mention: bool,
    /// Module 107632 Group 1 (`106401` / `237749`): Stage speaker/audience actions before `Profile`.
    pub stage_acts: Vec<Act>,
    /// Module 183245 (`GroupDMUserContextMenu`): owner of an unmanaged Group DM may remove another recipient.
    pub can_remove_from_group: bool,
    /// Module 183245 (`GroupDMUserContextMenu`): owner of a Group DM may transfer ownership to another recipient.
    pub can_make_group_owner: bool,
}

/// `GuildMemberFlags.BYPASSES_VERIFICATION` (module 340837).
const BYPASSES_VERIFICATION: u64 = 4;

/// A person's place in a voice channel of the open server, and what we may do to them there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ServerVoice {
    pub mute: bool,
    pub deaf: bool,
    pub can_mute: bool,
    pub can_deafen: bool,
    pub can_disconnect: bool,
    /// There is a voice channel to move them to.
    pub can_move: bool,
}

/// The width of a 14px medium label.
fn label_width(window: &Window, text: &str) -> f32 {
    let style = window.text_style();
    let mut font = style.font();
    font.weight = FontWeight(500.);
    let run = gpui::TextRun {
        len: text.len(),
        font,
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(crate::inline::one_line(text), px(14.), &[run], None)
            .width,
    )
}

/// The menu of a group DM (module 4027 `f`): mark as read, pin and favourite, Edit Group, mute, Leave Group, and the
/// channel id for developers. Invites (owner only) and Apps are not offered yet.
pub(super) fn group_items(unread: bool, owner: bool, developer: bool) -> Vec<Entry> {
    let mut out = vec![Entry::Row(
        Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
    )];
    group(
        &mut out,
        vec![
            Row::new(Act::PinDm, dc_intl::t!("uKw3A+")).icon("menu_pin_message"),
            Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star"),
        ],
    );
    let mut manage = Vec::new();
    // The group's owner sees Invites above Edit Group (module 4027).
    if owner {
        manage.push(Row::new(Act::Invites, dc_intl::tr("Invites")));
    }
    manage.push(Row::new(Act::EditGroup, dc_intl::tr("Edit Group")));
    group(&mut out, manage);
    group(
        &mut out,
        vec![Row::new(Act::Mute, dc_intl::tr("Mute Conversation")).caret()],
    );
    group(
        &mut out,
        vec![Row::new(Act::LeaveGroup, dc_intl::tr("Leave Group")).danger()],
    );
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy Channel ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Game Shop card context menu (`social-layer-storefront-card-context`, module 10680 + 50268): Copy SKU ID (`7axpVs`)
/// in developer mode only.
pub(super) fn game_shop_sku_items(developer: bool) -> Vec<Entry> {
    if !developer {
        return Vec::new();
    }
    vec![Entry::Row(
        Row::new(Act::CopyId, dc_intl::t("7axpVs")).icon("menu_id"),
    )]
}

/// Overlay Voice / Stage channel context menu (`overlay-channel-context`, module 769192,
/// `aria-label` `Xm41aV` "Channel Actions"): 4 groups — primary-actions (Overlay Chat toggle,
/// Overlay Favorites toggle, Invite, Copy Link) | voice-actions (Mark As Read, Set/Clear Channel
/// Status, Report Stage) | notifications (Mute Channel, Stage Notification Settings) |
/// developer-actions (Copy Channel ID).
#[allow(clippy::too_many_arguments)]
pub(super) fn overlay_voice_channel_items(
    is_stage: bool,
    stage_live: bool,
    unread: bool,
    chat_open: bool,
    overlay_favorite: bool,
    can_invite: bool,
    can_set_status: bool,
    has_status: bool,
    muted: bool,
    level: &'static str,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut primary = vec![
        if chat_open {
            Row::new(Act::OverlayCloseChat, dc_intl::t("ERApc4"))
        } else {
            Row::new(Act::OverlayOpenChat, dc_intl::t("KWrMk5"))
        },
        if overlay_favorite {
            Row::new(Act::OverlayFavoriteChannel, dc_intl::t("Bou7lT")).danger()
        } else {
            Row::new(Act::OverlayFavoriteChannel, dc_intl::t("4wcdE/"))
        },
    ];
    if can_invite {
        primary.push(Row::new(Act::Invite, dc_intl::tr("Invite People")));
    }
    primary.push(Row::new(Act::CopyLink, dc_intl::t("WqhZss")));
    group(&mut out, primary);

    let mut voice_actions = vec![Row::new(Act::MarkRead, dc_intl::t("e6RscS")).disabled(!unread)];
    if !is_stage && can_set_status {
        if has_status {
            voice_actions.push(Row::new(Act::ClearStatus, dc_intl::t("22CYiZ")));
        } else {
            voice_actions.push(Row::new(Act::SetVoiceStatus, dc_intl::t("RBd5PW")));
        }
    }
    if is_stage && stage_live {
        voice_actions.push(
            Row::new(Act::ReportStage, dc_intl::t("JGj6Ci"))
                .icon("menu_flag")
                .danger(),
        );
    }
    group(&mut out, voice_actions);

    let mut notif = vec![if muted {
        Row::new(Act::Mute, dc_intl::t("OYefme"))
    } else {
        Row::new(Act::Mute, dc_intl::t("tbeRRJ")).caret()
    }];
    if is_stage {
        notif.push(
            Row::new(Act::Notifications, dc_intl::t("h850Ss"))
                .sub(level)
                .caret(),
        );
    }
    group(&mut out, notif);

    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Member Application context menu (`member-application-context-menu`, module 772063,
/// `aria-label` `liqwPJ` "User Settings Actions"): Group 1 optional "Open in Mod View" (`kj3tz2`),
/// Group 2 optional "Ban User" (`I+Cbum`, danger, HammerIcon) + always-shown "Copy User ID" (`/AXYnE`, IdIcon).
pub(super) fn member_application_items(can_mod_view: bool, can_ban: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    if can_mod_view {
        group(
            &mut out,
            vec![Row::new(Act::OpenModView, dc_intl::t("kj3tz2"))],
        );
    }
    let mut mod_group = Vec::new();
    if can_ban {
        mod_group.push(
            Row::new(Act::Ban, dc_intl::t("I+Cbum"))
                .icon("oauth_entry_hammer")
                .danger(),
        );
    }
    mod_group.push(Row::new(Act::CopyId, dc_intl::t("/AXYnE")).icon("menu_id"));
    group(&mut out, mod_group);
    tidy(out)
}

/// Channel Tab context menu (`channel-tab-context`, module 774448, `aria-label` `dd5Eyn` "Tab actions"):
/// Group 1 Pin Tab (`Aiucjd`) / Unpin Tab (`LvKSA8`), Group 2 Close Tab (`In6PEK`).
pub(super) fn channel_tab_items(pinned: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    group(
        &mut out,
        vec![Row::new(
            Act::PinChannelTab,
            if pinned {
                dc_intl::t("LvKSA8")
            } else {
                dc_intl::t("Aiucjd")
            },
        )],
    );
    group(
        &mut out,
        vec![Row::new(Act::CloseChannelTab, dc_intl::t("In6PEK"))],
    );
    tidy(out)
}

/// Overlay Guild Text channel context menu (`overlay-channel-context`, module 813407, aria-label
/// `Xm41aV` "Channel Actions"): 5 groups — Mark As Read + Overlay chat toggle + Overlay favorites toggle |
/// Copy Link | Mute Channel + Notification Settings | Invite People (activity) | Copy Channel ID (dev mode).
pub(super) fn overlay_text_channel_items(
    unread: bool,
    chat_open: bool,
    overlay_favorite: bool,
    level: &'static str,
    can_invite: bool,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let chat_row = if chat_open {
        Row::new(Act::OverlayCloseChat, dc_intl::t("ERApc4"))
    } else {
        Row::new(Act::OverlayOpenChat, dc_intl::t("KWrMk5"))
    };
    let fav_row = if overlay_favorite {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("Bou7lT")).danger()
    } else {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("4wcdE/"))
    };
    group(
        &mut out,
        vec![
            Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
            chat_row,
            fav_row,
        ],
    );
    group(
        &mut out,
        vec![Row::new(Act::CopyLink, dc_intl::t("WqhZss"))],
    );
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    if can_invite {
        group(
            &mut out,
            vec![Row::new(Act::Invite, dc_intl::tr("Invite People"))],
        );
    }
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Overlay Report-to-Mod channel context menu (`overlay-report-to-mod-channel-context`, module 95616, aria-label
/// `zp+z/E` "Mod Queue Channel Actions"): 4 groups — Mark As Read + Overlay chat toggle + Overlay favorites toggle |
/// Copy Link | Mute Channel + Notification Settings | Copy Channel ID (developer mode).
pub(super) fn overlay_mod_report_channel_items(
    unread: bool,
    chat_open: bool,
    overlay_favorite: bool,
    level: &'static str,
    developer: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let chat_row = if chat_open {
        Row::new(Act::OverlayCloseChat, dc_intl::t("ERApc4"))
    } else {
        Row::new(Act::OverlayOpenChat, dc_intl::t("KWrMk5"))
    };
    let fav_row = if overlay_favorite {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("Bou7lT")).danger()
    } else {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("4wcdE/"))
    };
    group(
        &mut out,
        vec![
            Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
            chat_row,
            fav_row,
        ],
    );
    group(
        &mut out,
        vec![Row::new(Act::CopyLink, dc_intl::t("WqhZss"))],
    );
    group(
        &mut out,
        vec![
            Row::new(Act::Mute, dc_intl::tr("Mute Channel")).caret(),
            Row::new(Act::Notifications, dc_intl::tr("Notification Settings"))
                .sub(level)
                .caret(),
        ],
    );
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("gFHI3k")).icon("menu_id")],
        );
    }
    tidy(out)
}

/// Overlay Group DM context menu (`overlay-gdm-context`, module 320442 + 297460 + 708653): Mark As Read, Close/Open
/// overlay chat, Add/Remove overlay Favorites, Invites (owner), Edit Group, Mute Conversation, Leave Group.
pub(super) fn overlay_group_dm_items(
    unread: bool,
    owner: bool,
    chat_open: bool,
    overlay_favorite: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let chat_row = if chat_open {
        Row::new(Act::OverlayCloseChat, dc_intl::t("ERApc4"))
    } else {
        Row::new(Act::OverlayOpenChat, dc_intl::t("KWrMk5"))
    };
    let fav_row = if overlay_favorite {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("Bou7lT")).danger()
    } else {
        Row::new(Act::OverlayFavoriteChannel, dc_intl::t("4wcdE/"))
    };
    group(
        &mut out,
        vec![
            Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
            chat_row,
            fav_row,
        ],
    );
    let mut manage = Vec::new();
    if owner {
        manage.push(Row::new(Act::Invites, dc_intl::t("ngRFjZ")));
    }
    manage.push(Row::new(Act::EditGroup, dc_intl::t("5Q9+/L")));
    group(&mut out, manage);
    group(
        &mut out,
        vec![Row::new(Act::Mute, dc_intl::tr("Mute Conversation")).caret()],
    );
    group(
        &mut out,
        vec![Row::new(Act::LeaveGroup, dc_intl::tr("Leave Group")).danger()],
    );
    tidy(out)
}

/// Overlay 1:1 DM user context menu (`overlay-user-context`, module 92016 with `showModalItems: false`,
/// `showMediaItems: false`, `showChannelCallItems: false`, `__OVERLAY__: true`). Omits modal-opening rows (Profile,
/// Add Note, Friend Nickname, Invite to Server, Ignore, Block) and Copy ID (`50268`), adds overlay chat toggle
/// (`297460`) and overlay favorite user toggle (`708653`).
pub(super) fn overlay_dm_user_items(
    facts: &UserFacts,
    chat_open: bool,
    overlay_favorite: bool,
) -> Vec<Entry> {
    let mut out = Vec::new();
    // Group 1: Close/Open overlay chat, Mark As Read, Call, Ring / Stop Ringing.
    let mut g1 = vec![if chat_open {
        Row::new(Act::OverlayCloseChat, dc_intl::t("ERApc4"))
    } else {
        Row::new(Act::OverlayOpenChat, dc_intl::t("KWrMk5"))
    }];
    if let Some(unread) = facts.dm {
        g1.push(Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread));
    }
    if !facts.me && !facts.bot {
        if !facts.hide_call {
            g1.push(Row::new(Act::Call, dc_intl::tr("Start a Call")).disabled(facts.blocked));
        }
        match facts.ring {
            Some(false) => g1.push(Row::new(Act::RingUser, dc_intl::t!("RDheZm"))),
            Some(true) => g1.push(Row::new(Act::StopRinging, dc_intl::t!("ygslb0"))),
            None => {}
        }
    }
    group(&mut out, g1);
    // Group 2: Stage invite if applicable.
    if !facts.stage_acts.is_empty() {
        let stage_rows: Vec<Row> = facts
            .stage_acts
            .iter()
            .filter_map(|act| match act {
                Act::StageInvite => {
                    Some(Row::new(Act::StageInvite, dc_intl::tr("Invite to Speak")))
                }
                _ => None,
            })
            .collect();
        group(&mut out, stage_rows);
    }
    // Group 3: Favorite/Unfavorite User (module 708653 `As`, when friend) + Close DM (Profile/Note/Nickname hidden).
    let mut g3 = Vec::new();
    if !facts.me && !facts.bot && facts.friend {
        g3.push(if overlay_favorite {
            Row::new(Act::OverlayFavoriteUser, dc_intl::t("Xr8XHk")).danger()
        } else {
            Row::new(Act::OverlayFavoriteUser, dc_intl::t("w1MU8Y"))
        });
    }
    g3.push(Row::new(Act::CloseDm, dc_intl::tr("Close DM")));
    group(&mut out, g3);
    // Group 6: Apps + Add/Remove Friend (Invite to Server, Ignore, Block hidden when `showModalItems: false`).
    let mut g6 = vec![Row::new(Act::Apps, dc_intl::tr("Apps")).caret()];
    if !facts.me && !facts.bot {
        g6.push(if facts.friend {
            Row::new(Act::RemoveFriend, dc_intl::tr("Remove Friend"))
        } else {
            Row::new(Act::AddFriend, dc_intl::tr("Add Friend")).disabled(facts.blocked)
        });
    }
    group(&mut out, g6);
    // Group 7: Mute user (`byjuJm`).
    group(
        &mut out,
        vec![
            Row::new(
                Act::Mute,
                dc_intl::t!("byjuJm", name = format!("@{}", facts.name)),
            )
            .caret(),
        ],
    );
    tidy(out)
}

/// Module 588860 — Overlay User Context Menu (`overlay-user-context` for voice/overlay participants):
/// Profile (`LYju5J`), Call (`ZeP+kK`), Watch Stream / voice controls (`m7TNdF` User Volume, Mute,
/// Mute Soundboard, Disable Video), social actions (Invite to Server, Add/Remove Friend, Ignore, Block),
/// guild moderation group (only when `guild.is_some() && channel.is_some()`), and Copy User ID (`/AXYnE`).
pub(super) fn overlay_user_items(facts: &UserFacts, has_guild_channel: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    // Group 1: Profile, Call, Ring / Stop Ringing.
    let mut g1 = vec![Row::new(Act::Profile, dc_intl::t("LYju5J"))];
    if !facts.me && !facts.bot {
        if !facts.hide_call {
            g1.push(Row::new(Act::Call, dc_intl::t("ZeP+kK")).disabled(facts.blocked));
        }
        match facts.ring {
            Some(false) => g1.push(Row::new(
                Act::RingUser,
                if facts.in_guild {
                    dc_intl::t!("3Hv9qQ")
                } else {
                    dc_intl::t!("RDheZm")
                },
            )),
            Some(true) => g1.push(Row::new(Act::StopRinging, dc_intl::t!("ygslb0"))),
            None => {}
        }
    }
    group(&mut out, g1);

    // Group 2: Self Mute/Deafen OR per-user call controls (User Volume, Mute, Mute Soundboard, Disable Video).
    if let Some((muted, deafened)) = facts.self_voice {
        group(
            &mut out,
            vec![
                Row::new(Act::VoiceMute, dc_intl::tr("Mute")).check(muted),
                Row::new(Act::VoiceDeafen, dc_intl::tr("Deafen")).check(deafened),
            ],
        );
    } else if facts.in_call && !facts.me {
        let mut voice_rows = vec![
            Row::new(Act::Volume, dc_intl::t!("m7TNdF")),
            Row::new(Act::VoiceMute, dc_intl::tr("Mute")).check(facts.voice_muted),
            Row::new(Act::SoundboardMute, dc_intl::tr("Mute Soundboard"))
                .check(facts.soundboard_muted),
            Row::new(Act::DisableVideo, dc_intl::tr("Disable Video")).check(facts.video_disabled),
        ];
        voice_rows[0].caret = false;
        group(&mut out, voice_rows);
    }

    // Group 3: Invite to Server, Friend, Ignore, Block.
    if !facts.me {
        let mut social = Vec::new();
        if facts.invite_servers {
            social.push(Row::new(Act::InviteToServer, dc_intl::tr("Invite to Server")).caret());
        }
        if !facts.bot {
            social.push(if facts.friend {
                Row::new(Act::RemoveFriend, dc_intl::tr("Remove Friend"))
            } else {
                Row::new(Act::AddFriend, dc_intl::tr("Add Friend")).disabled(facts.blocked)
            });
        }
        social.push(Row::new(
            Act::Ignore,
            if facts.ignored {
                dc_intl::t!("8wXU9B")
            } else {
                dc_intl::t!("ytCpKs")
            },
        ));
        social.push(if facts.blocked {
            Row::new(Act::Block, dc_intl::tr("Unblock"))
        } else {
            Row::new(Act::Block, dc_intl::tr("Block")).danger()
        });
        group(&mut out, social);
    }

    // Group 4: Guild moderation (only when `guild.is_some() && channel.is_some()`, per module 588860).
    if has_guild_channel && facts.in_guild {
        let mut moderation = Vec::new();
        if let Some(voice) = facts.server_voice {
            if voice.can_mute {
                moderation.push(
                    Row::new(Act::ServerMute, dc_intl::tr("Server Mute"))
                        .check(voice.mute)
                        .danger(),
                );
            }
            if voice.can_deafen {
                moderation.push(
                    Row::new(Act::ServerDeafen, dc_intl::tr("Server Deafen"))
                        .check(voice.deaf)
                        .danger(),
                );
            }
            if voice.can_disconnect {
                moderation.push(Row::new(Act::Disconnect, dc_intl::tr("Disconnect")).danger());
            }
        }
        if !facts.me && facts.can_moderate {
            moderation.push(if facts.in_timeout {
                Row::new(
                    Act::RemoveTimeout,
                    dc_intl::t!("csKeta", user = &facts.name),
                )
                .danger()
            } else {
                Row::new(Act::Timeout, dc_intl::t!("OhsOy0", user = &facts.name)).danger()
            });
        }
        if !facts.me && facts.can_kick {
            moderation
                .push(Row::new(Act::Kick, dc_intl::t!("9l/iTS", user = &facts.name)).danger());
        }
        if !facts.me && facts.can_ban {
            moderation.push(Row::new(Act::Ban, dc_intl::t!("WnpUBi", user = &facts.name)).danger());
        }
        group(&mut out, moderation);
    }

    // Group 5: Developer Copy User ID (`/AXYnE`).
    if facts.developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("/AXYnE")).icon("menu_id")],
        );
    }
    tidy(out)
}

pub(super) fn user_items(facts: &UserFacts) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    if let Some(unread) = facts.dm {
        out.push(Entry::Row(
            Row::new(Act::MarkRead, dc_intl::tr("Mark As Read")).disabled(!unread),
        ));
        let mut pins = vec![Row::new(Act::PinDm, dc_intl::t!("uKw3A+")).icon("menu_pin_message")];
        if !facts.me && !facts.dm_favorite {
            pins.push(Row::new(Act::Favorite, dc_intl::tr("Add to Favorites")).icon("clips_star"));
        }
        group(&mut out, pins);
    }
    if !facts.stage_acts.is_empty() {
        let stage_rows: Vec<Row> = facts
            .stage_acts
            .iter()
            .filter_map(|act| match act {
                Act::StageSpeak => Some(Row::new(Act::StageSpeak, dc_intl::tr("Speak on Stage"))),
                Act::StageInvite => {
                    Some(Row::new(Act::StageInvite, dc_intl::tr("Invite to Speak")))
                }
                Act::StageLeave => Some(Row::new(Act::StageLeave, dc_intl::tr("Leave the Stage"))),
                Act::StageMoveToAudience => Some(Row::new(
                    Act::StageMoveToAudience,
                    dc_intl::tr("Move to Audience"),
                )),
                _ => None,
            })
            .collect();
        group(&mut out, stage_rows);
    }
    let mut first = vec![Row::new(Act::Profile, dc_intl::tr("Profile"))];
    if facts.dm.is_none() {
        if !facts.omit_mention {
            first.push(Row::new(Act::Mention, dc_intl::tr("Mention")));
        }
        if !facts.me {
            first.push(Row::new(Act::Message, dc_intl::t!("OAJQlP")));
        }
    }
    if !facts.me {
        if !facts.bot && !facts.hide_call {
            first.push(Row::new(Act::Call, dc_intl::tr("Start a Call")).disabled(facts.blocked));
        }
        match facts.ring {
            Some(false) => first.push(Row::new(
                Act::RingUser,
                if facts.in_guild {
                    dc_intl::t!("3Hv9qQ")
                } else {
                    dc_intl::t!("RDheZm")
                },
            )),
            Some(true) => first.push(Row::new(Act::StopRinging, dc_intl::t!("ygslb0"))),
            None => {}
        }
        first.push(
            Row::new(Act::Note, dc_intl::tr("Add Note")).sub(dc_intl::tr("Only visible to you")),
        );
        if facts.friend {
            first.push(Row::new(
                Act::FriendNickname,
                if facts.nickname {
                    dc_intl::tr("Change Friend Nickname")
                } else {
                    dc_intl::tr("Add Friend Nickname")
                },
            ));
        }
    }
    if facts.dm.is_some() {
        first.push(Row::new(Act::CloseDm, dc_intl::tr("Close DM")));
    }
    group(&mut out, first);
    if let Some((muted, deafened)) = facts.self_voice {
        // Module 198229: our own row has the two self switches, their checks following the media engine.
        out.push(Entry::Separator);
        out.push(Entry::Row(
            Row::new(Act::VoiceMute, dc_intl::tr("Mute")).check(muted),
        ));
        out.push(Entry::Row(
            Row::new(Act::VoiceDeafen, dc_intl::tr("Deafen")).check(deafened),
        ));
    }
    if facts.in_call && !facts.me {
        // Module 198229: User Volume, Mute, Mute Soundboard (checkbox), Disable Video (checkbox).
        let mut rows = vec![
            Row::new(Act::Volume, dc_intl::t!("m7TNdF")),
            Row::new(Act::VoiceMute, dc_intl::tr("Mute")).check(facts.voice_muted),
            Row::new(Act::SoundboardMute, dc_intl::tr("Mute Soundboard"))
                .check(facts.soundboard_muted),
            Row::new(Act::DisableVideo, dc_intl::tr("Disable Video")).check(facts.video_disabled),
        ];
        rows[0].caret = false;
        out.push(Entry::Separator);
        out.extend(rows.into_iter().map(Entry::Row));
    }
    if facts.dm.is_none() && !facts.me {
        // Module 183245 (`GroupDMUserContextMenu`): Remove From Group (`n5zMI+`) & Make Group Owner (`6t3CyN`).
        let mut group_dm_mod = Vec::new();
        if facts.can_remove_from_group {
            group_dm_mod.push(Row::new(Act::RemoveFromGroup, dc_intl::t!("n5zMI+")).danger());
        }
        if facts.can_make_group_owner {
            group_dm_mod.push(Row::new(Act::MakeGroupOwner, dc_intl::t!("6t3CyN")).danger());
        }
        if !group_dm_mod.is_empty() {
            group(&mut out, group_dm_mod);
        }
    }
    let mut mid = Vec::new();
    if facts.dm.is_none() && facts.in_guild && (facts.me || facts.can_nick) {
        mid.push(Row::new(
            if facts.me {
                Act::EditProfile
            } else {
                Act::ChangeNickname
            },
            if facts.me {
                dc_intl::tr("Edit Per-server Profile")
            } else {
                dc_intl::tr("Change Nickname")
            },
        ));
    }
    mid.push(Row::new(Act::Apps, dc_intl::tr("Apps")).caret());
    if facts.invite_servers && !facts.me {
        mid.push(Row::new(Act::InviteToServer, dc_intl::tr("Invite to Server")).caret());
    }
    if !facts.me {
        if !facts.bot {
            mid.push(if facts.friend {
                Row::new(Act::RemoveFriend, dc_intl::tr("Remove Friend"))
            } else {
                Row::new(Act::AddFriend, dc_intl::tr("Add Friend")).disabled(facts.blocked)
            });
        }
        mid.push(Row::new(
            Act::Ignore,
            if facts.ignored {
                dc_intl::t!("8wXU9B")
            } else {
                dc_intl::t!("ytCpKs")
            },
        ));
        // Module 239211: "Block" is critical/danger; "Unblock" is default color.
        mid.push(if facts.blocked {
            Row::new(Act::Block, dc_intl::tr("Unblock"))
        } else {
            Row::new(Act::Block, dc_intl::tr("Block")).danger()
        });
    }
    if facts.dm.is_some() {
        group(&mut out, mid);
    } else if facts.me {
        // The own menu has no separator before the nickname row only when nothing precedes it; the two self switches
        // of a voice row sit in the same group as the profile row (golden voice-user-menu/self-menu).
        if facts.self_voice.is_none() {
            out.push(Entry::Separator);
        }
        out.extend(mid.into_iter().map(Entry::Row));
    } else {
        out.push(Entry::Separator);
        out.extend(mid.into_iter().map(Entry::Row));
    }
    if facts.dm.is_none() && facts.in_guild {
        // Module 107632: Roles (180798) and Move to (252726) share a group before the moderation one.
        let mut place = Vec::new();
        if facts.roles > 0 {
            place.push(
                Row::new(
                    Act::Roles,
                    dc_intl::t!("PCs0oo", numRoles = facts.roles).to_string(),
                )
                .caret(),
            );
        }
        if facts.server_voice.is_some_and(|voice| voice.can_move) {
            place.push(Row::new(Act::MoveMember, dc_intl::tr("Move to")).caret());
        }
        group(&mut out, place);
    }
    if facts.dm.is_none() && facts.in_guild {
        let mut moderation = Vec::new();
        if facts.mod_view {
            moderation.push(Row::new(Act::ModView, dc_intl::tr("Open in Mod View")));
        }
        if !facts.me
            && let Some(verified) = facts.verify
        {
            moderation.push(Row::new(
                Act::Verify,
                if verified {
                    dc_intl::tr("Unverify Member")
                } else {
                    dc_intl::tr("Verify Member")
                },
            ));
        }
        // Module 291247 lists the voice rows between Verify and Timeout, in the same group; Server Mute and Server
        // Deafen are offered on our own row too (the voice-user capture), Disconnect never.
        {
            if let Some(voice) = facts.server_voice {
                if voice.can_mute {
                    moderation.push(
                        Row::new(Act::ServerMute, dc_intl::tr("Server Mute"))
                            .check(voice.mute)
                            .danger(),
                    );
                }
                if voice.can_deafen {
                    moderation.push(
                        Row::new(Act::ServerDeafen, dc_intl::tr("Server Deafen"))
                            .check(voice.deaf)
                            .danger(),
                    );
                }
                if voice.can_disconnect {
                    moderation.push(Row::new(Act::Disconnect, dc_intl::tr("Disconnect")).danger());
                }
            }
        }
        if !facts.me {
            if facts.can_moderate {
                moderation.push(if facts.in_timeout {
                    Row::new(
                        Act::RemoveTimeout,
                        dc_intl::t!("csKeta", user = &facts.name),
                    )
                    .danger()
                } else {
                    Row::new(Act::Timeout, dc_intl::t!("OhsOy0", user = &facts.name)).danger()
                });
            }
            if facts.can_kick {
                moderation
                    .push(Row::new(Act::Kick, dc_intl::t!("9l/iTS", user = &facts.name)).danger());
            }
            if facts.can_ban {
                moderation
                    .push(Row::new(Act::Ban, dc_intl::t!("WnpUBi", user = &facts.name)).danger());
            }
        }
        group(&mut out, moderation);
    }
    if let Some(_unread) = facts.dm {
        group(
            &mut out,
            // Module 995102: "Mute **{name}**" (`byjuJm`) with the name as `@name`.
            vec![
                Row::new(
                    Act::Mute,
                    dc_intl::t!("byjuJm", name = format!("@{}", facts.name)),
                )
                .caret(),
            ],
        );
        if !facts.me && facts.dm_favorite {
            group(
                &mut out,
                vec![Row::new(Act::Favorite, dc_intl::tr("Remove from Favorites")).danger()],
            );
        }
    }
    if facts.developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::tr("Copy User ID")).icon("menu_id")],
        );
    }
    tidy(out)
}

pub(super) struct Open {
    pub target: Target,
    pub at: Point<Pixels>,
    pub items: Vec<Entry>,
    /// The open submenu: the row it hangs off, and where that row is.
    pub sub: Option<(Act, gpui::Bounds<Pixels>)>,
    /// The nested list open from a submenu row (a channel's Move to > Category): the row's index and where it is.
    pub nested: Option<(usize, gpui::Bounds<Pixels>)>,
    /// Owning interactive `hover_popout` key when this menu opened from inside a hover card (pins the card open
    /// and lifts the menu layer above the card).
    pub hover_owner: Option<SharedString>,
}

#[derive(Default)]
pub(super) struct State {
    pub open: Option<Open>,
    /// What the composer menu (or the text area menu) was opened on, kept while it is open.
    pub composer: Option<ComposerMenu>,
    /// The field the text area menu was opened on.
    pub text_area: Option<gpui::WeakEntity<crate::editor::Editor>>,
    /// People whose soundboard sounds are muted here (`localSoundboardMutes`, from the account: `local_audio.rs`).
    pub soundboard_muted: std::collections::HashSet<Id>,
    /// Each person's volume (a factor) and local mute in the call, as `MediaEngineStore` keeps them
    /// (`local_audio.rs`).
    pub mix: std::collections::HashMap<Id, (f32, bool)>,
    /// The people's volumes and mutes on their way to the account.
    pub audio_sync: super::local_audio::AudioSync,
    /// The next menu opens from a person's row in a voice channel's list: it shows the media items (module 340851
    /// `showMediaItems: true`), whether or not we are in that call.
    pub voice_row: bool,
    /// Module 107632 `showStageChannelItems: true` (Stage speaker or audience tile).
    pub stage_channel_items: bool,
    /// The next channel menu is Active Now's voice channel menu (module 113255).
    pub activity_voice: bool,
    /// Module 107632 `showChatItems: false` (Stage audience tile).
    pub omit_mention: bool,
    /// The game of the card whose "..." is open (`detected` of the Report Issue dialog).
    pub game_activity: Option<super::report_issue::Detected>,
    /// Owning interactive `hover_popout` key passed to the next [`Root::open_context_menu`] call.
    pub pending_hover_owner: Option<SharedString>,
    /// The outbox entry of the Recent activity card whose "..." is open.
    pub recent_entry: Option<serde_json::Value>,
    /// Label of the badge whose customization menu (module 842810) is open.
    pub badge_label: Option<String>,
    /// Session-local fallback order/hidden badge lists when profile editor is not open (module 842810).
    pub badge_display_order: Vec<u64>,
    pub badge_hidden_badges: Vec<u64>,
    /// The picker's emoji whose menu is open.
    pub picker_emoji: Option<super::picker::Item>,
    /// The GIF whose menu is open: its link.
    pub gif_link: Option<String>,
    /// GifCollections active collection name (`Target::PickerGifCollection`).
    pub gc_collection: Option<String>,
    /// GifCollections active item id (`Target::PickerCollectionGif`).
    pub gc_item_id: Option<String>,
    /// GifCollections pending GIF details `(url, src, width, height)`.
    pub gc_gif: Option<(String, String, u32, u32)>,
    /// The sound whose menu is open, and the call's server it was opened for (`activeCallGuildId`).
    pub picker_sound: Option<(super::soundboard::Sound, Option<Id>)>,
    /// The open menu was opened in the overlay window (its Chat widget's rail): it is drawn there, not in the app.
    pub in_overlay: bool,
    /// The address and file name of the attachment chip whose menu is open.
    pub attachment_link: Option<(String, String)>,
    /// Standalone Image Actions target (`Target::Image`, module 177079): `(url, optional cache key)`.
    pub image_target: Option<(String, Option<String>)>,
    /// Standalone Native Link target (`Target::Link`, module 945896).
    pub link_target: Option<String>,
    /// Standalone Text Selection target (`Target::TextSelection`, module 898811).
    pub text_selection_target: Option<String>,
    /// Apps submenu (module 173500) search box and active nested app section.
    pub apps_search: Option<gpui::Entity<crate::editor::Editor>>,
    pub apps_search_sub: Option<gpui::Subscription>,
    pub apps_active_section: Option<String>,
    pub apps_active_bounds: Option<gpui::Bounds<Pixels>>,
    /// The roles (name, colour) of the invite whose "+N" opened `invite-roles-menu`.
    pub invite_roles: Vec<(String, u32)>,
    /// The next channel menu is the channel header's (module 834881 from module 289287); `true` when it was opened
    /// on the topic (`includeTopic` of module 565265).
    pub title_menu: Option<bool>,
    /// The SKU ID of the Game Shop card whose context menu is open (module 10680).
    pub game_shop_sku: Option<String>,
    /// Module 468389 (`useActivityMenuItems`): queued activity actions indexed by `Act::ActivityAction(idx)`.
    pub activity_actions: Vec<super::live_activity::ActivityMenuAction>,
    /// Which UI surface opened the next `Target::Thread` context menu.
    pub thread_surface: ThreadMenuSurface,
}

const MUTE_FOR: [(i64, &str); 6] = [
    (900, "For 15 Minutes"),
    (3600, "For 1 Hour"),
    (10800, "For 3 Hours"),
    (28800, "For 8 Hours"),
    (86400, "For 24 Hours"),
    (0, "Until I turn it back on"),
];

/// `message_notifications` values, with the labels of the notification submenu.
const LEVELS: [(u64, &str); 3] = [(0, "All Messages"), (1, "Only @mentions"), (2, "Nothing")];
const INHERIT: u64 = 3;
/// `EU` (module 37411): a thread's levels as thread member flags.
const THREAD_LEVELS: [(u64, &str); 3] = [
    (dc_state::THREAD_ALL_MESSAGES, "All Messages"),
    (dc_state::THREAD_ONLY_MENTIONS, "Only @mentions"),
    (dc_state::THREAD_NO_MESSAGES, "Nothing"),
];
/// `UserGuildSettingsChannelFlags.FAVORITED`: the channel is pinned to the top of the list.
const PINNED: u64 = 2048;
/// `OPT_IN_ENABLED`: set along with a pin.
const OPT_IN_ENABLED: u64 = 4096;
/// `OPT_IN_CHANNELS_ON` in the account's settings of a server (module 355097).
const OPT_IN_CHANNELS_ON: u64 = 16384;
/// The store the official client keeps Hide Names in (`CollapsedVoiceChannelStore`, persisted as `collapsedChannels`).
pub(in crate::ui) const HIDDEN_NAMES: &str = "collapsedChannels";

/// The channel type number the API uses (`channel_type` of a favourite).
pub(super) fn channel_type_number(kind: ChannelKind) -> u64 {
    match kind {
        ChannelKind::Text => 0,
        ChannelKind::Voice => 2,
        ChannelKind::Category => 4,
        ChannelKind::Other(number) => number,
    }
}

/// Which list a channel is ordered in: categories, voice and stage channels, or the text kinds (`a` of module 44757).
fn order_group(kind: ChannelKind) -> u8 {
    match kind {
        ChannelKind::Category => 0,
        ChannelKind::Voice | ChannelKind::Other(13) => 1,
        _ => 2,
    }
}

/// The ids ordered with this channel: those in its category (or the categories themselves) of its kind, in order.
fn move_siblings(channels: &[Channel], me: &Channel) -> Vec<Id> {
    ordered_group(channels, me.kind, me.parent_id)
        .into_iter()
        .map(|known| known.id)
        .collect()
}

fn ordered_group(channels: &[Channel], kind: ChannelKind, parent: Option<Id>) -> Vec<&Channel> {
    let group = order_group(kind);
    let mut list: Vec<&Channel> = channels
        .iter()
        .filter(|known| {
            order_group(known.kind) == group && (group == 0 || known.parent_id == parent)
        })
        .collect();
    list.sort_by_key(|known| (known.position, known.id));
    list
}

/// Where a channel can go: Uncategorized (id 0, the null category of module 808728) and every category, the one it is in disabled.
fn move_destinations(channels: &[Channel], me: &Channel) -> Vec<(Id, String, bool)> {
    let mut list = vec![(
        dc_intl::tr("Uncategorized").to_owned(),
        0,
        me.parent_id.is_none(),
    )];
    list.extend(
        ordered_group(channels, ChannelKind::Category, None)
            .into_iter()
            .map(|known| (known.name.clone(), known.id, me.parent_id == Some(known.id))),
    );
    list.into_iter()
        .map(|(label, id, disabled)| (id, label, disabled))
        .collect()
}

/// The updates a Move to sends (`vX` of module 44757): the channel goes first or last among the channels of its
/// kind in its (new) category, and every channel whose position changes is listed with its new one. The mover also
/// carries its new category when that changed.
fn plan_channel_move(
    channels: &[Channel],
    id: Id,
    parent: Option<Option<Id>>,
    first: bool,
) -> Vec<(Id, Option<Option<Id>>, i64)> {
    let Some(me) = channels.iter().find(|known| known.id == id) else {
        return Vec::new();
    };
    let target = if me.kind == ChannelKind::Category {
        None
    } else {
        parent.unwrap_or(me.parent_id)
    };
    let mut order: Vec<&Channel> = ordered_group(channels, me.kind, target)
        .into_iter()
        .filter(|known| known.id != id)
        .collect();
    if first {
        order.insert(0, me);
    } else {
        order.push(me);
    }
    let moved = target != me.parent_id && me.kind != ChannelKind::Category;
    order
        .into_iter()
        .enumerate()
        .filter_map(|(index, known)| {
            let position = index as i64;
            let own = known.id == id;
            (known.position != position || (own && moved)).then_some((
                known.id,
                (own && moved).then_some(target),
                position,
            ))
        })
        .collect()
}

fn level_label(level: u64) -> &'static str {
    match level {
        0 => dc_intl::t!("n/bTaY"),
        1 => dc_intl::tr("Only @mentions"),
        2 => dc_intl::tr("Nothing"),
        _ => dc_intl::tr("Use Category Default"),
    }
}

impl Root {
    /// Module 468389 (`useActivityMenuItems`) for `user`'s menu: Join / Ask to Join / Invite / Spotify rows, each
    /// action queued in `activity_actions` (the caller clears it).
    fn activity_menu_rows(
        &mut self,
        user: Id,
        guild: Option<Id>,
        from_voice_row: bool,
    ) -> Vec<Entry> {
        let me_id = self.stores.current_user.as_ref().map_or(0, |u| u.id);
        let own_activities: Vec<serde_json::Value> = self
            .stores
            .presence
            .get(me_id, None)
            .map(|p| p.visible_activities().into_iter().cloned().collect())
            .unwrap_or_default();
        let target_activities: Vec<serde_json::Value> = self
            .stores
            .presence
            .get(user, None)
            .map(|p| p.visible_activities().into_iter().cloned().collect())
            .unwrap_or_default();
        let spotify_controls = target_activities
            .iter()
            .find(|activity| dc_state::now_playing::is_spotify(activity))
            .map(|activity| self.stores.spotify.controls(me_id, user, activity));
        let can_send = guild.is_none()
            || guild.is_some_and(|g| {
                self.my_permission(g, self.current_channel(), permissions::SEND_MESSAGES)
            });
        let act_ctx = super::live_activity::ActivityMenuCtx {
            me_id,
            target_user_id: user,
            can_send_messages: can_send,
            is_voice_or_dm: guild.is_none() || from_voice_row,
            own_activities,
            target_activities,
            target_embedded_apps: Vec::new(),
            joining_keys: self.joining_activities.clone(),
            spotify_available: self.linked_platforms().contains(&"spotify"),
            spotify_disabled_reason: None,
            spotify_controls,
        };
        let mut rows = Vec::new();
        for item in super::live_activity::build_activity_menu_items(&act_ctx) {
            if item.action == super::live_activity::ActivityMenuAction::Separator {
                rows.push(Entry::Separator);
            } else {
                let idx = self.context.activity_actions.len();
                self.context.activity_actions.push(item.action);
                let mut row = Row::new(Act::ActivityAction(idx), item.label);
                if item.disabled {
                    row = row.disabled(true);
                }
                if let Some(sub) = item.subtext {
                    row.sub = Some(sub);
                }
                rows.push(Entry::Row(row));
            }
        }
        rows
    }

    pub(super) fn developer_mode(&self) -> bool {
        self.pref_on("developer_mode", false)
    }

    /// A right press on a forum tag (`onContextMenu` of module 376310): Forum Tag Actions in developer mode only.
    /// True when the menu opened.
    pub(super) fn open_forum_tag_menu(
        &mut self,
        tag: Id,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let developer = self.developer_mode();
        if developer {
            self.open_context_menu(Target::ForumTag(tag), at, cx);
        }
        developer
    }

    /// A right press on a role chip of a profile (module 166005 `onContextMenu`): `hasDeveloperContextMenu` is
    /// `!readOnly && developerMode`, so outside developer mode the press does nothing. True when the menu opened.
    pub(super) fn open_role_chip_menu(
        &mut self,
        role: Id,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let developer = self.developer_mode();
        if developer {
            self.open_context_menu(Target::RoleChip(role), at, cx);
        }
        developer
    }

    /// Module 291247: Verify Member needs a member who joined, a server that ever had onboarding, and the right to
    /// manage them (moderate, kick and ban, or manage the server or roles). `Some(true)` when already verified.
    fn verify_state(&self, guild: Id, user: Id, me: bool) -> Option<bool> {
        let known = self.stores.guild(guild)?;
        let member = self.stores.members.get(guild, user)?;
        if me
            || member.joined_at.is_none()
            || !known
                .features
                .iter()
                .any(|feature| feature == "GUILD_ONBOARDING_EVER_ENABLED")
            || !self.outranks(guild, user)
        {
            return None;
        }
        let can = |bit| self.my_permission(guild, None, bit);
        let allowed = (can(permissions::MODERATE_MEMBERS)
            && can(permissions::KICK_MEMBERS)
            && can(permissions::BAN_MEMBERS))
            || can(permissions::MANAGE_GUILD)
            || can(permissions::MANAGE_ROLES);
        allowed.then_some(member.flags & BYPASSES_VERIFICATION != 0)
    }

    /// The member is in timeout now (`communication_disabled_until` in the future).
    pub(super) fn is_in_timeout(&self, guild: Id, user: Id) -> bool {
        self.stores
            .members
            .get(guild, user)
            .and_then(|member| member.timeout_until.as_deref())
            .and_then(|until| chrono::DateTime::parse_from_rfc3339(until).ok())
            .is_some_and(|until| until > chrono::Utc::now())
    }

    /// Whether our roles outrank everything the person holds, and they do not own the server: what
    /// `canManageUser` asks (module 576705).
    pub(super) fn outranks(&self, guild: Id, user: Id) -> bool {
        let Some(me) = self.stores.current_user.as_ref().map(|me| me.id) else {
            return false;
        };
        let Some(known) = self.stores.guild(guild) else {
            return false;
        };
        if known.owner_id == Some(user) {
            return false;
        }
        let theirs = self
            .stores
            .members
            .get(guild, user)
            .map(|member| member.roles.clone())
            .unwrap_or_default();
        theirs.iter().all(|role| {
            *role == guild || permissions::role_is_higher(known, me, &known.my_roles, *role)
        })
    }

    fn member_is_admin(&self, guild: Id, user: Id) -> bool {
        let Some(known) = self.stores.guild(guild) else {
            return false;
        };
        if known.owner_id == Some(user) {
            return true;
        }
        let has_admin = |role_id: &Id| {
            known.role_permissions.get(role_id).is_some_and(|perms| {
                *perms & permissions::ADMINISTRATOR == permissions::ADMINISTRATOR
            })
        };
        if has_admin(&guild) {
            return true;
        }
        self.stores
            .members
            .get(guild, user)
            .is_some_and(|member| member.roles.iter().any(has_admin))
    }

    /// The Roles submenu (module 180798): with Manage Roles, every role below our highest (a role above is listed
    /// only when the person holds it, and is disabled), checked when held; without it, just the roles they hold.
    fn role_sub_rows(&self, guild: Id, user: Id) -> Vec<SubRow> {
        let (Some(known), Some(member), Some(me)) = (
            self.stores.guild(guild),
            self.stores.members.get(guild, user),
            self.stores.current_user.as_ref().map(|me| me.id),
        ) else {
            return Vec::new();
        };
        let manage = self.my_permission(guild, None, permissions::MANAGE_ROLES);
        let mut roles: Vec<(i64, Id)> = known
            .roles
            .keys()
            .copied()
            .filter(|id| *id != guild)
            .map(|id| (known.role_info.get(&id).map_or(0, |info| info.position), id))
            .collect();
        roles.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        roles
            .into_iter()
            .filter_map(|(_, id)| {
                let info = known.role_info.get(&id).copied().unwrap_or_default();
                let held = member.roles.contains(&id);
                let locked =
                    info.managed || !permissions::role_is_higher(known, me, &known.my_roles, id);
                if manage && locked && !held {
                    return None;
                }
                if !manage && !held {
                    return None;
                }
                Some(SubRow {
                    label: known.roles.get(&id).cloned().unwrap_or_default(),
                    on: manage && held,
                    disabled: manage && locked,
                    plain: !manage,
                    dot: Some(info.color),
                    id,
                    ..SubRow::default()
                })
            })
            .collect()
    }

    /// Module 252726: the voice channels a person can be moved to: not the one they are in, where we may move
    /// members and they may connect.
    fn move_targets(&self, guild: Id, user: Id) -> Vec<Id> {
        let (Some(known), Some(state)) = (
            self.stores.guild(guild),
            self.stores
                .voice_states
                .get(&guild)
                .and_then(|states| states.iter().find(|state| state.user_id == user)),
        ) else {
            return Vec::new();
        };
        let roles = self
            .stores
            .members
            .get(guild, user)
            .map(|member| member.roles.clone())
            .unwrap_or_default();
        let mut channels: Vec<&Channel> = known
            .channels
            .iter()
            .filter(|channel| channel.kind == ChannelKind::Voice && channel.id != state.channel_id)
            .filter(|channel| {
                self.my_permission(guild, Some(channel), permissions::MOVE_MEMBERS)
                    && permissions::member_channel_permissions(known, channel, user, &roles)
                        & permissions::CONNECT
                        != 0
            })
            .collect();
        channels.sort_by_key(|channel| (channel.position, channel.id));
        channels.into_iter().map(|channel| channel.id).collect()
    }

    /// Module 291247: the voice rows need the person in a voice channel of this server and the permission in that
    /// channel; Disconnect also needs the person to be someone else.
    fn server_voice_of(&self, guild: Id, user: Id, me: bool) -> Option<ServerVoice> {
        let state = self
            .stores
            .voice_states
            .get(&guild)?
            .iter()
            .find(|state| state.user_id == user)?;
        let channel = self
            .stores
            .guild(guild)?
            .channels
            .iter()
            .find(|channel| channel.id == state.channel_id)?;
        // Module 291247: no voice rows without View Channel on the voice channel, and a suppressed person on a Stage
        // (channel type 13) cannot be server muted or deafened.
        let visible = self.my_permission(guild, Some(channel), permissions::VIEW_CHANNEL);
        let held_back = channel.kind == ChannelKind::Other(13) && state.suppress;
        Some(ServerVoice {
            mute: state.mute,
            deaf: state.deaf,
            can_mute: visible
                && !held_back
                && self.my_permission(guild, Some(channel), permissions::MUTE_MEMBERS),
            can_deafen: visible
                && !held_back
                && self.my_permission(guild, Some(channel), permissions::DEAFEN_MEMBERS),
            can_disconnect: visible
                && !me
                && self.my_permission(guild, Some(channel), permissions::MOVE_MEMBERS),
            can_move: !me
                && self.my_permission(guild, Some(channel), permissions::MOVE_MEMBERS)
                && !self.move_targets(guild, user).is_empty(),
        })
    }

    pub(super) fn my_permission(&self, guild: Id, channel: Option<&Channel>, bit: u64) -> bool {
        let Some(me) = self.stores.me() else {
            return false;
        };
        let Some(guild) = self.stores.guild(guild) else {
            return false;
        };
        match channel {
            Some(channel) => permissions::can_in_channel(guild, channel, me, bit),
            None => permissions::can_in_guild(guild, me, bit),
        }
    }

    pub(super) fn my_permission_any(
        &self,
        guild: Id,
        channel: Option<&Channel>,
        bits: u64,
    ) -> bool {
        let Some(me) = self.stores.me() else {
            return false;
        };
        let Some(guild) = self.stores.guild(guild) else {
            return false;
        };
        match channel {
            Some(channel) => permissions::can_any_in_channel(guild, channel, me, bits),
            None => permissions::can_any_in_guild(guild, me, bits),
        }
    }

    /// The guild a channel belongs to.
    pub(super) fn guild_of_channel(&self, channel: Id) -> Option<Id> {
        self.stores.guilds.iter().find_map(|guild| {
            (guild.channels.iter().any(|known| known.id == channel)
                || guild.threads.iter().any(|known| known.id == channel))
            .then_some(guild.id)
        })
    }

    /// The level a channel's row shows: its own, else what it inherits from the server.
    fn channel_level_label(&self, guild: Id, channel: Id) -> &'static str {
        match self.channel_level(guild, channel) {
            INHERIT => self.guild_level_label(guild),
            own => level_label(own),
        }
    }

    /// 607508 `l` of a thread: `THREAD_*` flag the account's member settings (or the parent's level) give it.
    fn thread_level_of(&self, thread: Id) -> u64 {
        self.stores
            .guilds
            .iter()
            .find_map(|guild| {
                let known = guild.threads.iter().find(|known| known.id == thread)?;
                Some(dc_state::notifications::thread_level(
                    &self.stores,
                    guild,
                    known,
                    chrono::Utc::now(),
                ))
            })
            .unwrap_or(dc_state::THREAD_NO_MESSAGES)
    }

    fn channel_level(&self, guild: Id, channel: Id) -> u64 {
        self.stores
            .guild_settings
            .guilds
            .get(&guild)
            .and_then(|settings| settings.channels.get(&channel))
            .map_or(INHERIT, |entry| entry.message_notifications)
    }

    fn guild_level_label(&self, guild: Id) -> &'static str {
        level_label(
            self.stores
                .guild_settings
                .guilds
                .get(&guild)
                .map_or(1, |settings| settings.message_notifications),
        )
    }

    /// Harness: `context-user` opens the menu of the first other known person in the fixture server, `context-dm` the
    /// one of the first direct message, at a fixed place.
    #[cfg(feature = "capture")]
    pub(crate) fn script_context(&mut self, kind: &str, cx: &mut Context<Self>) -> String {
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        let target = match kind {
            "user" => {
                let Some(user) = self
                    .stores
                    .users
                    .keys()
                    .copied()
                    .filter(|id| Some(*id) != me)
                    .min()
                else {
                    return "no other person known".to_owned();
                };
                Target::User {
                    user,
                    guild: Some(self.guild.unwrap_or(1_568_692_564_637_524_109)),
                }
            }
            "self" => {
                let Some(user) = me else {
                    return "no current user".to_owned();
                };
                self.open_context_menu(
                    Target::User {
                        user,
                        guild: Some(self.guild.unwrap_or(1_568_692_564_637_524_109)),
                    },
                    gpui::point(px(980.), px(465.)),
                    cx,
                );
                return "menu open for self".to_owned();
            }
            "dm" => {
                let Some(channel) = self.stores.private_channels.first().map(|dm| dm.id) else {
                    return "no direct message".to_owned();
                };
                Target::Dm(channel)
            }
            "overlay-dm" => {
                let Some(channel) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|dm| dm.kind == 1)
                    .or_else(|| self.stores.private_channels.first())
                    .map(|dm| dm.id)
                else {
                    return "no direct message".to_owned();
                };
                Target::OverlayDm(channel)
            }
            "overlay-user" => {
                let Some(user) = self
                    .stores
                    .users
                    .keys()
                    .copied()
                    .filter(|id| Some(*id) != me)
                    .min()
                else {
                    return "no other person known".to_owned();
                };
                Target::OverlayUser {
                    user,
                    guild: self.guild.or_else(|| self.stores.guilds.first().map(|g| g.id)),
                    channel: self.channel,
                }
            }
            "game-shop-sku" => {
                self.context.game_shop_sku = Some("1346069614634864772".to_owned());
                let items = game_shop_sku_items(true);
                self.context.open = Some(Open {
                    target: Target::GameShopSku,
                    at: gpui::point(px(520.), px(220.)),
                    items,
                    sub: None,
                    nested: None,
                    hover_owner: None,
                });
                cx.notify();
                return "menu open for GameShopSku".to_owned();
            }
            _ => return "usage: context-user | context-dm | context-overlay-dm | context-game-shop-sku".to_owned(),
        };
        let at = if matches!(target, Target::User { .. }) {
            gpui::point(px(984.), px(88.))
        } else {
            gpui::point(px(520.), px(120.))
        };
        self.open_context_menu(target, at, cx);
        format!("menu open for {target:?}")
    }

    /// Isolated menu capture at the fixture reference's coordinates; card placement is tested through its button.
    #[cfg(feature = "capture")]
    pub(crate) fn script_spotify_context(
        &mut self,
        who: &str,
        surface: &str,
        cx: &mut Context<Self>,
    ) -> String {
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        let user = match who {
            "self" => me,
            "other" => self
                .stores
                .private_channels
                .iter()
                .find(|channel| channel.id == 1_568_693_333_864_480_939)
                .and_then(|channel| {
                    channel
                        .recipients
                        .iter()
                        .copied()
                        .find(|id| Some(*id) != me)
                }),
            _ => None,
        };
        let Some(user) = user else {
            return "Spotify menu: fixture person unavailable".into();
        };
        let popout = match surface {
            "popout" => true,
            "sidebar" | "modal" => false,
            _ => return "Spotify menu: unknown surface".into(),
        };
        if spotify_activity_items(Some(user) == me, popout).is_empty() {
            self.close_context_menu(cx);
            return "Spotify menu: no entries on this surface".into();
        }
        self.open_context_menu(
            Target::SpotifyActivity { user, popout },
            gpui::point(px(986.), px(456.)),
            cx,
        );
        "Spotify menu: opened".into()
    }

    /// Opens the Badge Customization context menu (module 842810) at `at`.
    pub(super) fn open_badge_customization_menu(
        &mut self,
        badge_id: u64,
        label: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.context.badge_label = Some(label);
        self.open_context_menu(Target::BadgeCustomization { badge_id }, at, cx);
    }

    /// Capture helper for module 842810 (`badge-menu reorder|staff|hidden|close`).
    #[cfg(feature = "capture")]
    pub(crate) fn script_badge_menu(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        let mode = arg.trim();
        if mode == "close" {
            self.close_context_menu(cx);
            return "badge-menu: closed".to_owned();
        }
        self.context.badge_display_order = vec![1, 2, 3];
        self.context.badge_hidden_badges = if mode == "hidden" {
            vec![2]
        } else {
            Vec::new()
        };
        let badge_id = match mode {
            "staff" => 0,
            "tenure" => 10,
            _ => 2,
        };
        self.open_badge_customization_menu(
            badge_id,
            "HypeSquad Bravery".to_owned(),
            gpui::point(px(520.), px(280.)),
            cx,
        );
        format!("badge-menu: {mode}")
    }

    /// Capture helper for module 485304 (`moderation-user-menu open|completed|close`).
    #[cfg(feature = "capture")]
    pub(crate) fn script_moderation_user_menu(
        &mut self,
        arg: &str,
        cx: &mut Context<Self>,
    ) -> String {
        let mode = arg.trim();
        if mode == "close" {
            self.close_context_menu(cx);
            return "moderation-user-menu: closed".to_owned();
        }
        let guild = self.stores.guilds.first().map_or(1, |g| g.id);
        let channel = self
            .stores
            .guilds
            .first()
            .and_then(|g| g.channels.first())
            .map_or(1, |c| c.id);
        self.open_context_menu(
            Target::ModerationUser {
                user: 42,
                guild,
                channel: Some(channel),
                alert_id: Some(999),
                show_transfer_ownership: true,
            },
            gpui::point(px(520.), px(220.)),
            cx,
        );
        format!("moderation-user-menu: {mode}")
    }

    /// Harness: whether a submenu is open and how many rows it holds.
    #[cfg(feature = "capture")]
    pub(crate) fn script_context_sub_state(&self) -> String {
        let Some(open) = self.context.open.as_ref() else {
            return "no menu".to_owned();
        };
        match open.sub {
            Some((act, row)) => format!(
                "sub {act:?}: {} rows, row {:?}, submenu anchor {:?}",
                self.context_sub_rows(act, open.target).len(),
                row,
                self.tip_anchors.borrow().get("submenu")
            ),
            None => "no sub open".to_owned(),
        }
    }

    /// Whether the target is muted now (a mute that has run out no longer counts), and until when.
    fn mute_state(&self, target: Target) -> (bool, Option<chrono::DateTime<chrono::Utc>>) {
        let (muted, end) = match target {
            Target::Guild(guild) => self
                .stores
                .guild_settings
                .guilds
                .get(&guild)
                .map_or((false, None), |settings| {
                    (settings.muted, settings.mute_end)
                }),
            // `isMuted` of the joined-threads store (module 152007): the account's own member of the thread.
            Target::Thread(id) => self
                .stores
                .guilds
                .iter()
                .flat_map(|guild| guild.threads.iter())
                .find(|thread| thread.id == id)
                .map_or((false, None), |thread| {
                    (thread.joined && thread.muted, thread.mute_end)
                }),
            Target::Channel(id)
            | Target::Category(id)
            | Target::ModReportChannel(id)
            | Target::OverlayModReportChannel(id)
            | Target::OverlayVoiceChannel(id)
            | Target::OverlayChannel(id) => match self.guild_of_channel(id) {
                Some(guild) => {
                    let entry = self.stores.guild_settings.channel(guild, id);
                    (entry.muted, entry.mute_end)
                }
                None => (false, None),
            },
            Target::Dm(id) | Target::OverlayDm(id) => {
                let entry = self.stores.guild_settings.channel(0, id);
                (entry.muted, entry.mute_end)
            }
            _ => (false, None),
        };
        let expired = end.is_some_and(|end| end <= chrono::Utc::now());
        (muted && !expired, end)
    }

    pub(super) fn names_hidden(&self, channel: Id) -> bool {
        crate::storage::get(HIDDEN_NAMES)
            .is_some_and(|stored| stored[channel.to_string()].as_bool() == Some(true))
    }

    /// The rows that depend on what is stored: Unmute for a muted target, Unpin for a pinned channel, the Hide Names
    /// tick, and no Move to when there is nowhere to move a server.
    fn adjust_menu_rows(&self, target: Target, items: Vec<Entry>) -> Vec<Entry> {
        let (muted, end) = self.mute_state(target);
        let pinned = matches!(target, Target::Channel(id)
        if self.guild_of_channel(id).is_some_and(|guild| {
            self.stores.guild_settings.channel(guild, id).flags & PINNED != 0
        }));
        let favorite = match target {
            Target::Channel(id) | Target::Thread(id) | Target::Dm(id) => {
                self.stores.favorites().is_favorite(id)
            }
            _ => false,
        };
        let dm_pinned = matches!(target, Target::Dm(id)
            if self.stores.guild_settings.channel(0, id).flags & PINNED != 0);
        let mut out = Vec::with_capacity(items.len());
        for entry in items {
            let Entry::Row(mut row) = entry else {
                out.push(entry);
                continue;
            };
            match row.act {
                Act::Mute if muted => {
                    // Each row's own Unmute message (module 995102), a DM's with its name (`eC+9rj`).
                    let unmute = [
                        ("Mute Channel", "Unmute Channel"),
                        ("Mute Category", "Unmute Category"),
                        ("Mute Thread", "Unmute Thread"),
                        ("Mute Server", "Unmute Server"),
                        ("Mute Conversation", "Unmute Conversation"),
                    ]
                    .into_iter()
                    .find(|(mute, _)| row.label == dc_intl::tr(mute))
                    .map(|(_, unmute)| dc_intl::tr(unmute).to_owned());
                    let dm_name = match target {
                        Target::Dm(id) | Target::OverlayDm(id) => self
                            .stores
                            .private_channels
                            .iter()
                            .find(|known| known.id == id)
                            .map(|dm| format!("@{}", self.private_channel_name(dm))),
                        _ => None,
                    };
                    row.label = match (unmute, dm_name) {
                        (Some(unmute), _) => unmute,
                        (None, Some(name)) => dc_intl::t!("eC+9rj", name = name),
                        (None, None) => row.label.replacen("Mute", "Unmute", 1),
                    };
                    row.caret = false;
                    // "Muted until {endTime}" (`j7h4AJ`).
                    row.sub = end.map(|end| {
                        dc_intl::t!(
                            "j7h4AJ",
                            endTime = end
                                .with_timezone(&chrono::Local)
                                .format("%-m/%-d, %-I:%M %p")
                                .to_string()
                        )
                    });
                }
                Act::PinChannel if pinned => row.label = dc_intl::tr("Unpin Channel").to_owned(),
                Act::Favorite if favorite => {
                    row.label = dc_intl::tr("Remove from Favorites").to_owned();
                    if matches!(target, Target::Dm(_)) {
                        row.icon = None;
                        row.danger = true;
                    }
                }
                Act::PinDm if dm_pinned => row.label = dc_intl::t!("vDYmad").to_owned(),
                Act::HideNames => {
                    if let Target::Channel(id) = target {
                        row.check = Some(self.names_hidden(id));
                    }
                }
                Act::MoveTo if self.move_rows(target).is_empty() => continue,
                _ => {}
            }
            out.push(Entry::Row(row));
        }
        tidy(out)
    }

    /// Marks the next `open_context_menu` as opened from a person's row in a voice channel's list.
    pub(super) fn context_voice_row(&mut self) {
        self.context.voice_row = true;
    }

    /// Marks the next `open_context_menu` of a channel as Active Now's (`handleChannelContextMenu`, module 113255).
    pub(super) fn context_activity_voice(&mut self) {
        self.context.activity_voice = true;
    }

    /// Marks the next `open_context_menu` as opened for a Stage speaker tile (`showStageChannelItems: true`).
    pub(super) fn context_stage_tile(&mut self) {
        self.context.voice_row = true;
        self.context.stage_channel_items = true;
    }

    /// Marks the next `open_context_menu` as opened from a Stage audience tile (`75139.js`: `showMediaItems: true`,
    /// `showStageChannelItems: true`, `showChatItems: false`).
    pub(super) fn context_stage_audience(&mut self) {
        self.context.voice_row = true;
        self.context.stage_channel_items = true;
        self.context.omit_mention = true;
    }

    /// Module 969128's row for `channel` of `guild`: opt-in on (`jN` of module 395504: the server's
    /// `OPT_IN_CHANNELS_ON` in a Community server, or for staff), the channel's and its category's `OPT_IN_ENABLED`
    /// (`isChannelOptedIn` of module 543465).
    pub(super) fn list_opt_in_for(
        &self,
        guild: Id,
        channel: &dc_state::Channel,
    ) -> Option<ListOptIn> {
        let known = self.stores.guild(guild)?;
        let settings = self.stores.guild_settings.guilds.get(&guild);
        let community = known.features.iter().any(|feature| feature == "COMMUNITY")
            || self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|user| user.has_flag(dc_state::USER_FLAG_STAFF));
        let enabled =
            community && settings.is_some_and(|settings| settings.flags & OPT_IN_CHANNELS_ON != 0);
        let opted = |id: Id| {
            settings
                .and_then(|settings| settings.channels.get(&id))
                .is_some_and(|own| own.flags & OPT_IN_ENABLED != 0)
        };
        list_opt_in(
            enabled,
            false,
            channel.kind == ChannelKind::Category,
            opted(channel.id),
            channel.parent_id.is_some_and(opted),
        )
    }

    pub(super) fn open_channel_list_menu(
        &mut self,
        guild: Id,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu(Target::Guild(guild), at, cx);
        if let Some(menu) = &mut self.context.open {
            let available = std::mem::take(&mut menu.items);
            let mut items = Vec::new();
            for actions in [
                &[Act::HideMuted][..],
                &[Act::PluginViewIcon],
                &[Act::Invite],
                &[Act::CreateChannel, Act::CreateCategory],
            ] {
                let rows = available
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Row(row) if actions.contains(&row.act) => Some(row.clone()),
                        _ => None,
                    })
                    .collect();
                group(&mut items, rows);
            }
            menu.items = tidy(items);
            menu.at = flip_above(at, menu_height(&menu.items), self.viewport.1);
        }
    }

    pub(super) fn open_context_menu(
        &mut self,
        mut target: Target,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.context.in_overlay = false;
        let developer = self.developer_mode();
        let from_voice_row = std::mem::take(&mut self.context.voice_row);
        let stage_channel_items = std::mem::take(&mut self.context.stage_channel_items);
        let omit_mention = std::mem::take(&mut self.context.omit_mention);
        let activity_voice = std::mem::take(&mut self.context.activity_voice);
        let title_menu = self.context.title_menu.take();
        let thread_surface = std::mem::take(&mut self.context.thread_surface);
        let hover_owner = self.context.pending_hover_owner.take();
        let items = match target {
            Target::AccountPanel => self.account_panel_items(),
            Target::Role { role, guild } => self.better_role_items(role, guild),
            Target::PinCategory(index) => self.pin_category_items(usize::from(index)),
            Target::PluginBadge => self.global_badge_items(),
            Target::PluginDecoration => self.decor_menu_items(),
            Target::PluginPermissionRole { role, guild } => self.permission_role_items(role, guild),
            Target::PluginPermissionUser(_) => self.permission_user_items(),
            Target::Greet { .. } => self.greet_picker_items(),
            Target::SpotifyActivity { user, popout } => spotify_activity_items(
                self.stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user),
                popout,
            ),
            Target::GameActivity {
                user,
                popout,
                embedded,
            } => game_activity_items(
                self.stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user),
                popout,
                embedded,
                self.context
                    .game_activity
                    .as_ref()
                    .and_then(|game| game.application_id.as_deref())
                    .is_some_and(|app| self.game_profile_available(app)),
            ),
            Target::RecentActivity { user } => self.recent_activity_menu_items(user),
            Target::InventoryAuthor { .. } => inventory_author_items(
                developer,
                self.inventory_menu_game_profile().is_some(),
                self.inventory_menu_application().is_some(),
            ),
            Target::InventoryFeed | Target::InventoryFeedAtPointer => vec![
                Entry::Row(
                    Row::new(Act::InventoryAbout, dc_intl::tr("About Recent Activity"))
                        .icon("circle_info"),
                ),
                Entry::Row(
                    Row::new(Act::InventoryHide, dc_intl::tr("Hide Activity Cards"))
                        .icon("eye_slash")
                        .check(self.inventory_hidden()),
                ),
            ],
            // Not in the pinned client: SilentTyping's submenu before Send Message Button
            // (`plugin_hooks/silent_typing.rs`).
            Target::Composer => super::plugin_hooks::signature::with_composer_row(
                self.with_silent_typing_row(composer_items(
                    &self.context.composer.clone().unwrap_or_default(),
                )),
                target,
            ),
            Target::TextArea => text_area_items(&self.context.composer.clone().unwrap_or_default()),
            Target::AppDirectory(_) => app_directory_items(developer),
            Target::LauncherApp(_) => launcher_app_items(developer),
            Target::GameProfile(_) => game_profile_items(developer),
            Target::GameAddToProfile(game) => self.game_widget_items(game),
            Target::ProfileWidget { .. } => profile_widget_items(),
            Target::RtcChannel { guild, channel } => self.rtc_channel_items(guild, channel),
            Target::Favorites => favorites_items(),
            Target::ChannelMention(_) => channel_mention_items(developer),
            Target::GameMention(_) => game_mention_items(developer),
            Target::AttachmentLink => attachment_link_items(),
            Target::ForumTag(_) => forum_tag_items(),
            Target::RoleChip(_) => role_chip_items(),
            Target::PluginChatRole { guild, role, user } => {
                self.show_roles_in_chat_items(guild, role, user)
            }
            Target::RaidAlert(_) => raid_alert_items(),
            Target::ModerationUser {
                user,
                guild,
                channel,
                alert_id,
                show_transfer_ownership,
            } => {
                let target_user = self.stores.users.get(&user).cloned().unwrap_or_default();
                let is_non_user_bot = target_user.bot && target_user.discriminator == "0000";
                let known = self.stores.guild(guild);
                let is_member =
                    self.stores.members.get(guild, user).is_some() || cfg!(feature = "capture");
                let can_manage_nick =
                    self.my_permission(guild, None, permissions::MANAGE_NICKNAMES)
                        || cfg!(feature = "capture");
                let can_kick = self.my_permission(guild, None, permissions::KICK_MEMBERS)
                    || cfg!(feature = "capture");
                let can_ban = self.my_permission(guild, None, permissions::BAN_MEMBERS)
                    || cfg!(feature = "capture");
                let can_timeout = self.my_permission(guild, None, permissions::MODERATE_MEMBERS)
                    || cfg!(feature = "capture");
                let alert_completed = alert_id.and_then(|mid| {
                    let cid = channel?;
                    let ch = known.and_then(|g| g.channels.iter().find(|c| c.id == cid));
                    let can_manage = self.my_permission(guild, ch, permissions::MANAGE_MESSAGES);
                    if !can_manage && !cfg!(feature = "capture") {
                        return None;
                    }
                    let completed = self
                        .stores
                        .messages
                        .get(&cid)
                        .and_then(|list| list.iter().find(|m| m.id == mid))
                        .is_some_and(super::automod_alert::alert_is_completed);
                    Some(completed)
                });
                let me_id = self.stores.current_user.as_ref().map_or(0, |u| u.id);
                let can_transfer = show_transfer_ownership
                    && (cfg!(feature = "capture")
                        || known.is_some_and(|g| {
                            g.viewing_roles.is_none()
                                && super::transfer_ownership::can_transfer_ownership_with_mfa(
                                    g.owner_id,
                                    g.mfa_level,
                                    me_id,
                                    self.stores.account.mfa_enabled,
                                    &target_user,
                                )
                        }));
                moderation_user_items(
                    is_non_user_bot,
                    is_member,
                    can_manage_nick,
                    can_kick,
                    can_ban,
                    can_timeout,
                    alert_completed,
                    can_transfer,
                )
            }
            Target::BadgeCustomization { badge_id } => {
                let can_reorder = self.account_premium() != dc_state::premium::PremiumType::None
                    || cfg!(feature = "capture");
                let order: &[u64] = self
                    .profile_editor
                    .as_ref()
                    .and_then(|ed| ed.pending.badge_display_order.as_deref())
                    .unwrap_or(&self.context.badge_display_order);
                let hidden: &[u64] = self
                    .profile_editor
                    .as_ref()
                    .and_then(|ed| ed.pending.badge_hidden_badges.as_deref())
                    .unwrap_or(&self.context.badge_hidden_badges);
                let idx = order.iter().position(|&id| id == badge_id);
                let is_first = idx == Some(0);
                let is_last = idx.is_some_and(|i| i + 1 == order.len());
                let is_hidden = hidden.contains(&badge_id);
                badge_customization_items(
                    badge_id,
                    can_reorder,
                    is_first,
                    is_last,
                    is_hidden,
                    false,
                )
            }
            Target::EditProfileMenu(_) => edit_profile_items(),
            Target::DmListMore => {
                vec![Entry::Row(Row::new(Act::CleanUpGdms, dc_intl::t("RQbtb8")))]
            }
            Target::SettingsFooterMore => super::settings::footer::more_menu_items(),
            Target::PickerSort => self.picker_sort_menu(),
            Target::GdmCleanupSort => {
                let newest = self
                    .gdm_cleanup
                    .as_ref()
                    .is_some_and(|open| open.newest_first);
                vec![
                    Entry::Row(Row::new(Act::GdmSortNewest, dc_intl::t("VHmOpK")).radio(newest)),
                    Entry::Row(Row::new(Act::GdmSortOldest, dc_intl::t("NLTGck")).radio(!newest)),
                ]
            }
            Target::BrowseChannels(guild) => {
                let Some(known) = self.stores.guild(guild) else {
                    return;
                };
                let community = known.features.iter().any(|feature| feature == "COMMUNITY");
                let staff = self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|user| user.has_flag(dc_state::USER_FLAG_STAFF));
                let opt_in = self
                    .stores
                    .guild_settings
                    .guilds
                    .get(&guild)
                    .is_some_and(|settings| settings.flags & OPT_IN_CHANNELS_ON != 0);
                let items = browse_channels_items(
                    community
                        && self.my_permission(guild, None, permissions::MANAGE_GUILD)
                        && self.my_permission(guild, None, permissions::MANAGE_ROLES),
                    (community || staff).then_some(!opt_in),
                );
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::ProgressBar(guild) => progress_bar_items(
                self.stores
                    .guild(guild)
                    .is_some_and(|known| known.premium_progress_bar_enabled),
            ),
            Target::PermissionRow { role, everyone, .. } => {
                let items = permission_target_items(role, everyone, developer);
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::AuditChannel(channel) => {
                let Some(guild) = self.guild_of_channel(channel) else {
                    return;
                };
                let known = self
                    .stores
                    .guild(guild)
                    .and_then(|known| known.channels.iter().find(|c| c.id == channel))
                    .cloned();
                let category = known
                    .as_ref()
                    .is_some_and(|c| c.kind == dc_state::ChannelKind::Category);
                let can_edit = [
                    dc_state::permissions::MANAGE_CHANNELS,
                    dc_state::permissions::MANAGE_ROLES,
                    dc_state::permissions::MANAGE_WEBHOOKS,
                ]
                .into_iter()
                .any(|bit| self.my_permission(guild, known.as_ref(), bit))
                    && self.my_permission(
                        guild,
                        known.as_ref(),
                        dc_state::permissions::VIEW_CHANNEL,
                    );
                audit_channel_items(category, can_edit, developer)
            }
            // Module 551309: one group of the roles, each with its circle; a pick only closes the menu.
            Target::InviteRoles => self
                .context
                .invite_roles
                .iter()
                .map(|(name, color)| Entry::Row(Row::new(Act::Noop, name.clone()).role_dot(*color)))
                .collect(),
            Target::PickerSticker(sticker) => {
                let mut rows = picker_sticker_items(self.sticker_favorited(sticker), developer);
                if super::plugin_hooks::sticker_blocker::is_enabled() {
                    let blocked = super::plugin_hooks::sticker_blocker::is_sticker_blocked(sticker);
                    rows.push(Entry::Separator);
                    rows.push(Entry::Row(
                        Row::new(
                            Act::PluginBlockSticker,
                            if blocked {
                                "Unblock Sticker"
                            } else {
                                "Block Sticker"
                            },
                        )
                        .icon(if blocked {
                            "clips_eye"
                        } else {
                            "circle_warning"
                        }),
                    ));
                }
                rows
            }
            Target::PickerGif => gif_picker_items(),
            Target::PickerGifCollection => {
                let col_name = self.context.gc_collection.as_deref().unwrap_or("");
                let confirming = self.gif_collections_confirming_delete(col_name);
                let (rename_lbl, info_lbl, delete_lbl) =
                    super::plugin_hooks::gif_collections::gif_collections_collection_labels(
                        confirming,
                    );
                vec![
                    Entry::Row(Row::new(Act::PluginGcRenameCollection, rename_lbl)),
                    Entry::Row(Row::new(Act::PluginGcCollectionInfo, info_lbl)),
                    Entry::Separator,
                    Entry::Row(Row::new(Act::PluginGcDeleteCollection, delete_lbl).danger()),
                ]
            }
            Target::PickerCollectionGif => {
                let (info_lbl, copy_lbl, move_lbl, remove_lbl) =
                    super::plugin_hooks::gif_collections::gif_collections_item_labels();
                let mut rows = vec![
                    Entry::Row(Row::new(Act::PluginGcGifInfo, info_lbl)),
                    Entry::Row(Row::new(Act::PluginGcMoveGif, move_lbl)),
                ];
                if super::plugin_hooks::gif_collections::show_copy_image_link() {
                    rows.insert(1, Entry::Row(Row::new(Act::PluginGcCopyUrl, copy_lbl)));
                }
                rows.push(Entry::Separator);
                rows.push(Entry::Row(
                    Row::new(Act::PluginGcRemoveGif, remove_lbl).danger(),
                ));
                rows
            }
            Target::PickerEmoji => {
                let Some(item) = self.context.picker_emoji.clone() else {
                    return;
                };
                let key = super::picker::item_favorite_key(&item);
                // Not in the pinned client: CopyEmojiMarkdown's row (`plugin_hooks.rs`).
                super::plugin_hooks::with_copy_emoji_markdown_row(
                    picker_emoji_items(
                        self.emoji_favorited(&key),
                        matches!(item, super::picker::Item::Custom { .. }),
                        developer,
                    ),
                    &item,
                )
            }
            Target::PickerSound => {
                let Some((sound, call_guild)) = self.context.picker_sound.clone() else {
                    return;
                };
                let items = sound_items(self.sound_facts(&sound, call_guild, developer));
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::Guild(guild) => {
                if let Some(req) = self.stores.join_requests.get_request(guild)
                    && self.stores.guild(guild).is_none()
                {
                    join_request_guild_items(req.application_status.as_deref(), developer)
                } else {
                    let Some(known) = self.stores.guild(guild) else {
                        return;
                    };
                    let counts = self.guild_rail_counts(known);
                    let facts = GuildFacts {
                        unread: counts.unread || counts.mentions > 0,
                        can_invite: self.my_permission(guild, None, CREATE_INSTANT_INVITE)
                            || known.vanity_url_code.is_some(),
                        can_manage_channels: self.my_permission(guild, None, MANAGE_CHANNELS),
                        can_create_events: self.my_permission_any(
                            guild,
                            None,
                            permissions::ADMINISTRATOR | permissions::CREATE_EVENTS,
                        ),
                        can_manage_guild: self.my_permission_any(
                            guild,
                            None,
                            super::guild_menu::SETTINGS_ACCESS,
                        ),
                        hide_muted: self.hide_muted(guild),
                        owner: known.owner_id == self.stores.current_user.as_ref().map(|me| me.id),
                        developer,
                        security_actions: self.security_actions_item(guild),
                    };
                    guild_items(facts, self.guild_level_label(guild))
                }
            }
            Target::Channel(id) | Target::Category(id) => {
                let Some(guild) = self.guild_of_channel(id) else {
                    return;
                };
                let Some(known) = self
                    .stores
                    .guild(guild)
                    .and_then(|guild| guild.channels.iter().find(|channel| channel.id == id))
                    .cloned()
                else {
                    return;
                };
                let can_manage = self.my_permission(guild, Some(&known), MANAGE_CHANNELS);
                let level = self.channel_level_label(guild, id);
                if known.kind == ChannelKind::Category {
                    let collapsed = self.stores.guild_settings.channel(guild, id).collapsed;
                    let unread = self.stores.guild(guild).is_some_and(|guild| {
                        let children: Vec<Id> = guild
                            .channels
                            .iter()
                            .filter(|child| child.parent_id == Some(id))
                            .map(|child| child.id)
                            .collect();
                        children
                            .iter()
                            .any(|child| self.has_unread_or_mentions(*child))
                            || guild.threads.iter().any(|thread| {
                                thread.joined
                                    && !thread.archived
                                    && children.contains(&thread.parent_id)
                                    && self.has_unread_or_mentions(thread.id)
                            })
                    });
                    let mut rows = category_items(
                        unread,
                        collapsed,
                        can_manage,
                        developer,
                        level,
                        self.list_opt_in_for(guild, &known),
                    );
                    if can_manage && super::plugin_hooks::duplicate_category::is_enabled() {
                        let pos = rows
                            .iter()
                            .position(|entry| {
                                matches!(entry, Entry::Row(row) if row.act == Act::DeleteChannel)
                            })
                            .map_or(rows.len(), |idx| idx + 1);
                        rows.insert(
                            pos,
                            Entry::Row(Row::new(
                                Act::PluginDuplicateCategory,
                                "Duplicate Category",
                            )),
                        );
                    }
                    rows
                } else if known.flags & (1 << 19) != 0 {
                    // Module 907647 (`IS_MODERATOR_REPORT_CHANNEL = 524_288`): report-to-mod channel menu.
                    target = Target::ModReportChannel(id);
                    let can_edit = can_manage
                        || self.my_permission(
                            guild,
                            Some(&known),
                            dc_state::permissions::MANAGE_ROLES,
                        )
                        || self.my_permission(
                            guild,
                            Some(&known),
                            dc_state::permissions::MANAGE_WEBHOOKS,
                        );
                    let favorite = self
                        .stores
                        .favorites()
                        .channels
                        .iter()
                        .any(|(c, _)| *c == id);
                    report_to_mod_channel_items(
                        self.has_unread_or_mentions(id),
                        favorite,
                        can_edit,
                        level,
                        developer,
                    )
                } else if activity_voice {
                    activity_voice_items(
                        can_manage,
                        self.my_permission(guild, Some(&known), CREATE_INSTANT_INVITE),
                        developer,
                    )
                } else if let Some(topic) = title_menu {
                    channel_title_items(
                        TitleFacts {
                            voice: matches!(
                                known.kind,
                                ChannelKind::Voice | ChannelKind::Other(13)
                            ),
                            can_manage,
                            can_invite: self.my_permission(
                                guild,
                                Some(&known),
                                CREATE_INSTANT_INVITE,
                            ),
                            developer,
                            pinned: self.stores.guild_settings.channel(guild, id).flags & PINNED
                                != 0,
                            favorite: self.stores.favorites().is_favorite(id),
                            topic,
                            list_opt_in: self.list_opt_in_for(guild, &known),
                        },
                        level,
                    )
                } else if self.in_favorites() {
                    favorite_channel_items(self.has_unread_or_mentions(id), level)
                } else {
                    let in_channel = self.call.as_ref().is_some_and(|call| call.channel == id);
                    let has_status = self
                        .stores
                        .channel_status
                        .get_channel_status(guild, id)
                        .is_some_and(|status| !status.is_empty());
                    let facts = ChannelFacts {
                        clear_status: known.kind == ChannelKind::Voice
                            && can_manage
                            && !in_channel
                            && has_status,
                        voice: matches!(known.kind, ChannelKind::Voice | ChannelKind::Other(13)),
                        unread: self.has_unread_or_mentions(id),
                        can_manage,
                        can_invite: self.my_permission(guild, Some(&known), CREATE_INSTANT_INVITE),
                        developer,
                        hide_names: false,
                        join_quiet: matches!(
                            known.kind,
                            ChannelKind::Voice | ChannelKind::Other(13)
                        ) && !in_channel
                            && self.my_permission(guild, Some(&known), permissions::CONNECT)
                            && self.stores.join_sound_set(guild),
                        report_stage: known.kind == ChannelKind::Other(13)
                            && self.stores.stage_instances.get_by_channel(id).is_some(),
                        list_opt_in: self.list_opt_in_for(guild, &known),
                        rehide_spoiler: self.spoiler_rehide_shown(&known),
                        channel_tabs_enabled: self.channel_tabs.enabled
                            || super::plugin_hooks::channel_tabs::config().is_some(),
                    };
                    channel_items(facts, level)
                }
            }
            Target::Thread(id) => {
                let Some(guild) = self.guild_of_channel(id) else {
                    return;
                };
                let Some(thread) = self
                    .stores
                    .guild(guild)
                    .and_then(|guild| guild.threads.iter().find(|thread| thread.id == id))
                    .cloned()
                else {
                    return;
                };
                let parent = self
                    .stores
                    .guild(guild)
                    .and_then(|guild| {
                        guild
                            .channels
                            .iter()
                            .find(|channel| channel.id == thread.parent_id)
                    })
                    .cloned();
                let manage = parent
                    .as_ref()
                    .is_some_and(|parent| self.my_permission(guild, Some(parent), MANAGE_THREADS));
                let owner = thread.owner_id.is_some()
                    && thread.owner_id == self.stores.current_user.as_ref().map(|me| me.id);
                let mut facts = ThreadFacts {
                    unread: self.has_unread_or_mentions(id),
                    manage,
                    owner,
                    joined: thread.joined,
                    developer,
                    archived: thread.archived,
                    locked: thread.locked,
                    forum_post: parent.as_ref().is_some_and(Channel::is_forum),
                    pinned: thread.pinned(),
                    can_send: parent.as_ref().is_some_and(|parent| {
                        self.my_permission(guild, Some(parent), permissions::SEND_MESSAGES)
                            && self.my_permission(
                                guild,
                                Some(parent),
                                permissions::SEND_MESSAGES_IN_THREADS,
                            )
                    }),
                    media: parent.as_ref().is_some_and(Channel::is_media),
                    private_thread: thread.kind == 12,
                    invitable: thread.invitable,
                    edit_tags: false,
                    surface: Some(thread_surface),
                    in_split: if parent.as_ref().is_some_and(Channel::is_forum) {
                        self.channel == Some(id) && self.forum_post_in_split_viewport()
                    } else {
                        self.thread_side.as_ref().is_some_and(|s| s.channel == id)
                    },
                    in_full: self.channel == Some(id)
                        && (!parent.as_ref().is_some_and(Channel::is_forum)
                            || !self.forum_post_in_split_viewport()),
                    can_split: if parent.as_ref().is_some_and(Channel::is_forum) {
                        self.forum_post_can_split()
                    } else {
                        true
                    },
                };
                let tags = parent.as_ref().map_or(0, |parent| {
                    usable_tags(&parent.available_tags, manage).len()
                });
                facts.edit_tags = can_edit_tags(&facts, tags);
                thread_items(
                    facts,
                    level_label(
                        THREAD_LEVELS
                            .iter()
                            .position(|(flag, _)| *flag == self.thread_level_of(id))
                            .map_or(0, |index| index as u64),
                    ),
                )
            }
            Target::Image => {
                let Some((url, _)) = self.context.image_target.as_ref() else {
                    return;
                };
                image_context_items(url)
            }
            Target::Link => {
                let Some(href) = self.context.link_target.as_deref() else {
                    return;
                };
                let items = link_context_items(href);
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::TextSelection => {
                let Some(text) = self.context.text_selection_target.as_deref() else {
                    return;
                };
                let mut rows = text_selection_items(text);
                if let Some(mode) = super::plugin_hooks::replace_google_search::menu_mode() {
                    for entry in &mut rows {
                        if let Entry::Row(row) = entry
                            && row.act == Act::SearchGoogle
                        {
                            match &mode {
                                crate::plugins::replace_google_search::SearchMenuMode::Direct {
                                    label,
                                    ..
                                } => {
                                    row.label = label.clone();
                                }
                                crate::plugins::replace_google_search::SearchMenuMode::Submenu(
                                    _,
                                ) => {
                                    *row = Row::new(Act::PluginReplaceGoogleSearch, "Search Text")
                                        .icon("search")
                                        .caret();
                                }
                            }
                        }
                    }
                }
                rows
            }
            Target::ModReportChannel(id) => {
                let Some(guild) = self.guild_of_channel(id) else {
                    return;
                };
                let known = self
                    .stores
                    .guild(guild)
                    .and_then(|g| g.channels.iter().find(|c| c.id == id))
                    .cloned();
                let can_edit = known.as_ref().is_some_and(|ch| {
                    self.my_permission(guild, Some(ch), MANAGE_CHANNELS)
                        || self.my_permission(guild, Some(ch), dc_state::permissions::MANAGE_ROLES)
                        || self.my_permission(
                            guild,
                            Some(ch),
                            dc_state::permissions::MANAGE_WEBHOOKS,
                        )
                });
                let level = self.channel_level_label(guild, id);
                let favorite = self
                    .stores
                    .favorites()
                    .channels
                    .iter()
                    .any(|(c, _)| *c == id);
                report_to_mod_channel_items(
                    self.has_unread_or_mentions(id),
                    favorite,
                    can_edit,
                    level,
                    developer,
                )
            }
            Target::ActivityPopoutOverflow {
                show_device_permissions,
                ..
            } => activity_popout_overflow_items(show_device_permissions),
            Target::ChannelChatPanelOverflow(_) => channel_chat_panel_overflow_items(),
            Target::CommandPermId(_) => vec![Entry::Row(
                Row::new(Act::CopyId, dc_intl::t("oJ1Muw")).icon("menu_id"),
            )],
            Target::CommandPermRole { guild, role } => {
                let can_impersonate = self.can_view_as_role(guild, role);
                let items = command_perm_role_items(can_impersonate, developer);
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::GameShopSku => {
                let items = game_shop_sku_items(developer);
                if items.is_empty() {
                    return;
                }
                items
            }
            Target::FavoriteCategory(category_id) => {
                let collapsed = self
                    .stores
                    .favorites()
                    .channels
                    .iter()
                    .find(|(id, _)| *id == category_id)
                    .is_some_and(|(_, known)| known.collapsed);
                favorite_category_items(collapsed)
            }
            Target::OverlayVoiceChannel(channel) => {
                let Some(guild) = self.guild_of_channel(channel) else {
                    return;
                };
                let (is_stage, can_invite, can_set_status) = self
                    .stores
                    .guild(guild)
                    .and_then(|g| g.channels.iter().find(|c| c.id == channel))
                    .map_or((false, false, false), |ch| {
                        (
                            ch.kind == dc_state::ChannelKind::Other(13),
                            self.can_in_channel(ch, dc_state::permissions::CREATE_INSTANT_INVITE),
                            self.can_in_channel(ch, dc_state::permissions::MANAGE_CHANNELS),
                        )
                    });
                let stage_live = is_stage
                    && self
                        .stores
                        .stage_instances
                        .get_by_channel(channel)
                        .is_some();
                let chat_open = self.overlay.text_chat.is_tracked(channel)
                    || self.overlay.text_chat.selected() == Some(channel);
                let has_status = self
                    .stores
                    .channel_status
                    .get_channel_status(guild, channel)
                    .is_some();
                let (muted, _) = self.mute_state(Target::OverlayVoiceChannel(channel));
                let level = level_label(
                    self.stores
                        .guild_settings
                        .channel(guild, channel)
                        .message_notifications,
                );
                overlay_voice_channel_items(
                    is_stage,
                    stage_live,
                    self.has_unread_or_mentions(channel),
                    chat_open,
                    self.overlay.favorite_channels.contains(&channel),
                    can_invite,
                    can_set_status,
                    has_status,
                    muted,
                    level,
                    developer,
                )
            }
            Target::MemberApplication { guild, .. } => {
                let can_mod = self.my_permission(guild, None, dc_state::permissions::MANAGE_GUILD);
                let can_ban = self.my_permission(guild, None, dc_state::permissions::BAN_MEMBERS);
                member_application_items(can_mod, can_ban)
            }
            Target::ChannelTab(tab_id) => {
                let pinned = self
                    .channel_tabs
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .is_some_and(|t| t.pinned);
                channel_tab_items(pinned)
            }
            Target::OverlayChannel(channel) => {
                let Some(guild) = self.guild_of_channel(channel) else {
                    return;
                };
                let chat_open = self.overlay.text_chat.is_tracked(channel)
                    || self.overlay.text_chat.selected() == Some(channel);
                let level = level_label(
                    self.stores
                        .guild_settings
                        .channel(guild, channel)
                        .message_notifications,
                );
                let can_invite = self
                    .stores
                    .guild(guild)
                    .and_then(|g| g.channels.iter().find(|c| c.id == channel))
                    .is_some_and(|ch| {
                        self.can_in_channel(ch, dc_state::permissions::CREATE_INSTANT_INVITE)
                    });
                overlay_text_channel_items(
                    self.has_unread_or_mentions(channel),
                    chat_open,
                    self.overlay.favorite_channels.contains(&channel),
                    level,
                    can_invite,
                    developer,
                )
            }
            Target::OverlayModReportChannel(channel) => {
                let Some(guild) = self.guild_of_channel(channel) else {
                    return;
                };
                let chat_open = self.overlay.text_chat.is_tracked(channel)
                    || self.overlay.text_chat.selected() == Some(channel);
                let level = level_label(
                    self.stores
                        .guild_settings
                        .channel(guild, channel)
                        .message_notifications,
                );
                overlay_mod_report_channel_items(
                    self.has_unread_or_mentions(channel),
                    chat_open,
                    self.overlay.favorite_channels.contains(&channel),
                    level,
                    developer,
                )
            }
            Target::OverlayDm(channel) => {
                let Some(dm) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|known| known.id == channel)
                else {
                    return;
                };
                let chat_open = self.overlay.text_chat.is_tracked(channel)
                    || self.overlay.text_chat.selected() == Some(channel);
                if dm.kind == 3 {
                    overlay_group_dm_items(
                        self.has_unread_or_mentions(channel),
                        dm.owner_id.is_some()
                            && dm.owner_id == self.stores.current_user.as_ref().map(|me| me.id),
                        chat_open,
                        self.overlay.favorite_channels.contains(&channel),
                    )
                } else {
                    let Some(user) = self.stores.dm_recipient(dm).cloned() else {
                        return;
                    };
                    let facts = UserFacts {
                        name: self.private_channel_name(dm),
                        me: self
                            .stores
                            .current_user
                            .as_ref()
                            .is_some_and(|me| me.id == user.id),
                        bot: user.bot,
                        in_guild: false,
                        friend: self.stores.relationships.get(&user.id) == Some(&1),
                        nickname: self.nickname_for(user.id).is_some(),
                        blocked: self.stores.relationships.get(&user.id) == Some(&2),
                        ignored: self.stores.is_ignored(user.id),
                        developer: false,
                        dm: Some(self.has_unread_or_mentions(channel)),
                        hide_call: user.bot
                            || self.vv.popout_render
                            || self.call.as_ref().is_some_and(|call| {
                                call.connected && call.channel == channel && dm.kind == 1
                            }),
                        ring: self.ring_row_for_channel(channel),
                        ..UserFacts::default()
                    };
                    overlay_dm_user_items(
                        &facts,
                        chat_open,
                        self.overlay.favorite_users.contains(&user.id),
                    )
                }
            }
            Target::Dm(channel) => {
                let Some(dm) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|known| known.id == channel)
                else {
                    return;
                };
                let mut items = if dm.kind == 3 {
                    group_items(
                        self.has_unread_or_mentions(channel),
                        dm.owner_id.is_some()
                            && dm.owner_id == self.stores.current_user.as_ref().map(|me| me.id),
                        developer,
                    )
                } else {
                    let Some(user) = self.stores.dm_recipient(dm).cloned() else {
                        return;
                    };
                    let facts = UserFacts {
                        name: self.private_channel_name(dm),
                        me: self
                            .stores
                            .current_user
                            .as_ref()
                            .is_some_and(|me| me.id == user.id),
                        bot: user.bot,
                        in_guild: false,
                        friend: self.stores.relationships.get(&user.id) == Some(&1),
                        nickname: self.nickname_for(user.id).is_some(),
                        blocked: self.stores.relationships.get(&user.id) == Some(&2),
                        ignored: self.stores.is_ignored(user.id),
                        developer,
                        dm: Some(self.has_unread_or_mentions(channel)),
                        dm_favorite: self.stores.favorites().is_favorite(channel),
                        hide_call: user.bot
                            || self.vv.popout_render
                            || self.call.as_ref().is_some_and(|call| {
                                call.connected && call.channel == channel && dm.kind == 1
                            }),
                        invite_servers: !self.invite_servers(self.dm_user(channel)).is_empty(),
                        ring: self.ring_row_for_channel(channel),
                        ..UserFacts::default()
                    };
                    let mut items = user_items(&facts);
                    // The DM's person menu carries `useActivityMenuItems` too, as its own group after Close DM.
                    self.context.activity_actions.clear();
                    let activity_rows = self.activity_menu_rows(user.id, None, false);
                    if !activity_rows.is_empty() {
                        let at = items
                            .iter()
                            .position(
                                |entry| matches!(entry, Entry::Row(row) if row.act == Act::CloseDm),
                            )
                            .map_or(items.len(), |at| at + 1);
                        let mut group = vec![Entry::Separator];
                        group.extend(activity_rows);
                        items.splice(at..at, group);
                    }
                    items
                };
                // Module 250737 inside DM / Group DM menus (`4027` / `914907`): show "Change Nickname" (`dilOF6`)
                // when inside the Favorites server (`in_favorites()`).
                if self.in_favorites() && self.stores.favorites().is_favorite(channel) {
                    let pos = items
                        .iter()
                        .position(
                            |entry| matches!(entry, Entry::Row(row) if row.act == Act::Favorite),
                        )
                        .map_or(items.len(), |idx| idx + 1);
                    items.insert(
                        pos,
                        Entry::Row(Row::new(Act::FavoritesNickname, dc_intl::t("dilOF6"))),
                    );
                }
                if super::plugin_hooks::custom_user_colors::is_enabled() {
                    items.push(Entry::Separator);
                    items.push(Entry::Row(Row::new(Act::PluginSetCustomColor, "Set Color")));
                }
                if super::plugin_hooks::silence_users::is_enabled()
                    && let Some(uid) = self.dm_user(channel)
                    && self
                        .stores
                        .current_user
                        .as_ref()
                        .is_none_or(|me| me.id != uid)
                {
                    let silenced = super::plugin_hooks::silence_users::is_silenced(uid);
                    items.push(Entry::Row(
                        Row::new(
                            Act::PluginSilenceUser,
                            if silenced {
                                "Unsilence User"
                            } else {
                                "Silence User"
                            },
                        )
                        .check(silenced),
                    ));
                }
                if super::plugin_hooks::timezones::on() {
                    items.push(Entry::Row(Row::new(
                        Act::PluginSetTimezone,
                        "Set Local Timezone",
                    )));
                }
                items
            }
            Target::OverlayUser {
                user,
                guild,
                channel,
            } => {
                let Some(known) = resolve_context_user(&self.stores, user, guild, true) else {
                    return;
                };
                if known.username.is_empty()
                    && let Some(gid) = guild.filter(|&g| g != 0)
                    && self.requested.insert(format!("ctx-member:{gid}:{user}"))
                {
                    let _ = self.requests.send(Request::GuildMembers {
                        guilds: vec![gid],
                        query: String::new(),
                        limit: 0,
                        user_ids: vec![user],
                    });
                }
                let me = self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user);
                let can_moderate = guild.is_some_and(|guild| {
                    self.my_permission(guild, None, permissions::MODERATE_MEMBERS)
                        && self.outranks(guild, user)
                        && !self.member_is_admin(guild, user)
                });
                let facts = UserFacts {
                    name: known.username.clone(),
                    me,
                    bot: known.bot,
                    in_guild: guild.is_some(),
                    friend: self.stores.relationships.get(&user) == Some(&1),
                    nickname: self.nickname_for(user).is_some(),
                    blocked: self.stores.relationships.get(&user) == Some(&2),
                    ignored: self.stores.is_ignored(user),
                    can_moderate,
                    can_kick: guild.is_some_and(|guild| {
                        self.my_permission(guild, None, permissions::KICK_MEMBERS)
                            && self.outranks(guild, user)
                    }),
                    can_ban: !known.bot
                        && guild.is_some_and(|guild| {
                            self.my_permission(guild, None, permissions::BAN_MEMBERS)
                                && self.outranks(guild, user)
                        }),
                    developer,
                    invite_servers: !me && !self.invite_servers(Some(user)).is_empty(),
                    ring: self.ring_row_for(user, guild),
                    server_voice: guild.and_then(|guild| self.server_voice_of(guild, user, me)),
                    in_timeout: can_moderate
                        && guild.is_some_and(|guild| self.is_in_timeout(guild, user)),
                    in_call: true,
                    self_voice: me.then(|| (self.engine_mute(), self.self_deaf)),
                    voice_muted: self.context.mix.get(&user).is_some_and(|mix| mix.1),
                    soundboard_muted: self.context.soundboard_muted.contains(&user),
                    video_disabled: super::call_menus::video_disabled(user),
                    hide_call: known.bot || self.vv.popout_render,
                    ..UserFacts::default()
                };
                overlay_user_items(&facts, guild.is_some() && channel.is_some())
            }
            Target::User { user, guild } => {
                // The Apps submenu lists the user commands of the channel's index (module 173500).
                self.request_command_index();
                let Some(known) = resolve_context_user(&self.stores, user, guild, from_voice_row)
                else {
                    return;
                };
                if known.username.is_empty()
                    && let Some(gid) = guild.filter(|&g| g != 0)
                    && self.requested.insert(format!("ctx-member:{gid}:{user}"))
                {
                    let _ = self.requests.send(Request::GuildMembers {
                        guilds: vec![gid],
                        query: String::new(),
                        limit: 0,
                        user_ids: vec![user],
                    });
                }
                let display_username = if known.username.is_empty() {
                    user.to_string()
                } else {
                    known.username.clone()
                };
                let me = self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user);
                let can_moderate = guild.is_some_and(|guild| {
                    self.my_permission(guild, None, permissions::MODERATE_MEMBERS)
                        && self.outranks(guild, user)
                        && !self.member_is_admin(guild, user)
                });
                let group_dm_owner_target = guild.is_none()
                    && !me
                    && self.current_dm().is_some_and(|dm| {
                        dm.kind == 3
                            && dm.owner_id.is_some()
                            && dm.owner_id == self.stores.current_user.as_ref().map(|cur| cur.id)
                            && dm.recipients.contains(&user)
                    });
                let group_dm_managed = self
                    .current_dm()
                    .is_some_and(|dm| dm.kind == 3 && dm.application_id.is_some());
                let facts = UserFacts {
                    name: display_username,
                    me,
                    bot: known.bot,
                    in_guild: guild.is_some(),
                    friend: self.stores.relationships.get(&user) == Some(&1),
                    nickname: self.nickname_for(user).is_some(),
                    blocked: self.stores.relationships.get(&user) == Some(&2),
                    ignored: self.stores.is_ignored(user),
                    can_nick: guild.is_some_and(|guild| {
                        self.my_permission(guild, None, permissions::MANAGE_NICKNAMES)
                            && self.outranks(guild, user)
                    }),
                    can_moderate,
                    can_kick: guild.is_some_and(|guild| {
                        self.my_permission(guild, None, permissions::KICK_MEMBERS)
                            && self.outranks(guild, user)
                    }),
                    can_ban: !known.bot
                        && guild.is_some_and(|guild| {
                            self.my_permission(guild, None, permissions::BAN_MEMBERS)
                                && self.outranks(guild, user)
                        }),
                    mod_view: guild.is_some_and(|guild| self.can_open_mod_view(guild)),
                    developer,
                    dm: None,
                    invite_servers: !me && !self.invite_servers(Some(user)).is_empty(),
                    ring: if guild.is_none() {
                        self.dm_channel_for_user(user)
                            .and_then(|channel| self.ring_row_for_channel(channel))
                            .or_else(|| self.ring_row_for(user, guild))
                    } else {
                        self.ring_row_for(user, guild)
                    },
                    server_voice: guild.and_then(|guild| self.server_voice_of(guild, user, me)),
                    in_timeout: can_moderate
                        && guild.is_some_and(|guild| self.is_in_timeout(guild, user)),
                    roles: guild.map_or(0, |guild| self.role_sub_rows(guild, user).len()),
                    verify: guild.and_then(|guild| self.verify_state(guild, user, me)),
                    in_call: from_voice_row
                        || self
                            .others_in_call()
                            .is_some_and(|others| others.contains(&user)),
                    // Our own switches follow the engine; the session's voice state (what the server holds for us)
                    // counts too, so a state fed without a call shows the same ticks as the golden.
                    self_voice: (me && from_voice_row).then(|| {
                        let held = guild
                            .and_then(|guild| self.stores.voice_states.get(&guild))
                            .and_then(|states| states.iter().find(|state| state.user_id == user));
                        let deaf = self.self_deaf || held.is_some_and(|state| state.self_deaf);
                        (
                            self.engine_mute() || held.is_some_and(|state| state.self_mute),
                            deaf,
                        )
                    }),
                    voice_muted: self.context.mix.get(&user).is_some_and(|mix| mix.1),
                    soundboard_muted: self.context.soundboard_muted.contains(&user),
                    video_disabled: super::call_menus::video_disabled(user),
                    hide_call: known.bot
                        || self.vv.popout_render
                        || self.call.as_ref().is_some_and(|call| {
                            call.connected
                                && self.stores.private_channels.iter().any(|dm| {
                                    dm.id == call.channel && dm.kind == 1 && dm.recipients == [user]
                                })
                        }),
                    dm_favorite: false,
                    omit_mention,
                    stage_acts: guild.map_or_else(Vec::new, |guild| {
                        self.stage_user_acts(guild, user, stage_channel_items)
                    }),
                    can_remove_from_group: group_dm_owner_target && !group_dm_managed,
                    can_make_group_owner: group_dm_owner_target,
                };
                let mut rows = user_items(&facts);
                // Module 468389 (`useActivityMenuItems`): append Join / Ask to Join / Invite / Spotify items.
                self.context.activity_actions.clear();
                let activity_rows = self.activity_menu_rows(user, guild, from_voice_row);
                if !activity_rows.is_empty() {
                    rows.push(Entry::Separator);
                    rows.extend(activity_rows);
                }
                let show_color = super::plugin_hooks::custom_user_colors::is_enabled();
                let show_silence = super::plugin_hooks::silence_users::is_enabled()
                    && self
                        .stores
                        .current_user
                        .as_ref()
                        .is_none_or(|me| me.id != user);
                if show_color || show_silence {
                    rows.push(Entry::Separator);
                    if show_color {
                        rows.push(Entry::Row(Row::new(Act::PluginSetCustomColor, "Set Color")));
                    }
                    if show_silence {
                        let silenced = super::plugin_hooks::silence_users::is_silenced(user);
                        rows.push(Entry::Row(
                            Row::new(
                                Act::PluginSilenceUser,
                                if silenced {
                                    "Unsilence User"
                                } else {
                                    "Silence User"
                                },
                            )
                            .check(silenced),
                        ));
                    }
                    if super::plugin_hooks::timezones::on() {
                        rows.push(Entry::Row(Row::new(
                            Act::PluginSetTimezone,
                            "Set Local Timezone",
                        )));
                    }
                }
                rows
            }
        };
        let items = self.adjust_menu_rows(target, items);
        // Not in the pinned client: CopyUserURLs' row (`plugin_hooks.rs`).
        let user_url = match target {
            Target::User { user, .. } | Target::OverlayUser { user, .. } => Some(user),
            Target::Dm(channel) => self.dm_user(channel),
            _ => None,
        };
        // Not in the pinned client: CopyUserMention's row comes first, in the plugins' order (`plugin_hooks.rs`).
        let items = super::plugin_hooks::with_user_mention_row(items, user_url);
        let items = super::plugin_hooks::with_user_url_row(items, user_url);
        // Not in the pinned client: MuteChannelMentions' check (`plugin_hooks/mute_channel_mentions.rs`).
        let hide_channel = match target {
            Target::Channel(channel) | Target::Thread(channel) => Some(channel),
            _ => None,
        };
        let items = self.with_hide_mention_row(items, hide_channel);
        // Not in the pinned client: ViewIcons' group (`plugin_hooks/view_icons.rs`).
        let items = self.with_view_icons_rows(items, target);
        // Not in the pinned client: ServerInfo's row (`plugin_hooks/server_info.rs`).
        let items = self.with_server_info_row(items, target);
        // Not in the pinned client: NewGuildSettings' row, before ServerInfo's (`plugin_hooks/new_guild_settings.rs`).
        let items = self.with_new_guild_settings_row(items, target);
        // Not in the pinned client: BiggerStreamPreview's row (`plugin_hooks/bigger_stream_preview.rs`).
        let items = self.with_stream_preview_row(items, target);
        // Not in the pinned client: PinDMs' "Pin DMs" row (`plugin_hooks/pin_dms.rs`).
        let items = self.with_pin_dms_row(items, target);
        // Not in the pinned client: BypassStatus' group before the last one (`plugin_hooks/bypass_status.rs`).
        let items = self.with_bypass_status_row(items, target);
        // Not in the pinned client: UserPFP's Set Avatar, last (`plugin_hooks/userpfp.rs`).
        let items = self.with_userpfp_row(items, target);
        // Not in the pinned client: PermissionsViewer's View Permissions (`plugin_hooks/permissions_viewer.rs`).
        let items = self.with_permissions_viewer_row(items, target);
        // Not in the pinned client: MessageLogger's Clear Message Log (`plugin_hooks/message_logger.rs`).
        let items = self.with_message_logger_row(items, target);
        // Not in the pinned client: MessageLoggerEnhanced's submenu (`plugin_hooks/message_logger_enhanced.rs`).
        let items = self.with_message_logger_enhanced_row(items, target);
        // Not in the pinned client: ExpressionManager's expression rows (`plugin_hooks/expression_manager.rs`).
        let items = self.with_expression_manager_rows(items, target);
        // Not in the pinned client: GifMaker's row (`plugin_hooks/gif_maker.rs`).
        let items = self.with_gif_maker_row(items, target);
        // Not in the pinned client: GifCollections' rows (`plugin_hooks/gif_collections.rs`).
        let items = self.with_gif_collections_rows(items, target);
        // Not in the pinned client: IgnoreCalls' row (`plugin_hooks/ignore_calls.rs`).
        let items = self.with_ignore_calls_row(items, target);
        // Not in the pinned client: HideServers' row (`plugin_hooks/hide_servers.rs`).
        let items = self.with_hide_server_row(items, target);
        // Not in the pinned client: ClientSideBlock's row (`plugin_hooks/client_side_block.rs`).
        let items = self.with_client_side_block_row(items, target);
        // Not in the pinned client: CleanChannelName's row (`plugin_hooks/clean_channel_name.rs`).
        let items = self.with_clean_channel_name_row(items, target);
        // Not in the pinned client: CopyProfileColors' rows (`plugin_hooks/copy_profile_colors.rs`).
        let items = self.with_copy_profile_colors_rows(items, target);
        // Not in the pinned client: FollowVoiceUser's row (`plugin_hooks/follow_voice_user.rs`).
        let items = self.with_follow_voice_user_row(items, target);
        // Not in the pinned client: HideMessages' "Hide DM" (`plugin_hooks/hide_messages.rs`).
        let items = self.with_hide_dm_row(items, target);
        // Not in the pinned client: ViewRaw's "View Raw" (`plugin_hooks/view_raw.rs`).
        let items = self.with_view_raw_row(items, target);
        let items = self.with_friend_tags_row(items, target);
        let items = self.with_jump_to_rows(items, target);
        let items = self.with_chat_role_row(items, target);
        let items = self.with_in_role_row(items, target);
        let items = self.with_last_active_rows(items, target);
        let items = self.with_voice_chat_utilities_row(items, target);
        let items = self.with_wait_for_slot_row(items, target);
        let items = self.with_target_plugin_rows(items, target);
        self.close_all_context_menus_keeping_hover(hover_owner.as_deref());
        let hover_owner = hover_owner.filter(|owner| self.hover_popout.shown(owner));
        if let Some(owner) = hover_owner.as_ref() {
            let _ = self.hover_popout.set_pinned(owner, true);
        }
        self.menu_scroll.set_offset(gpui::point(px(0.), px(0.)));
        // The settings footer's More menu is anchored by its bottom already (`position: "top"`).
        let at = if target == Target::SettingsFooterMore {
            at
        } else {
            flip_above(at, menu_height(&items), self.viewport.1)
        };
        self.context.open = Some(Open {
            target,
            at,
            items,
            sub: None,
            nested: None,
            hover_owner,
        });
        cx.notify();
    }

    /// A right click in the composer: the field selects the misspelled word under the pointer, the checker supplies its
    /// suggestions (off the interface thread; the menu opens when they are back), and the menu lists them first.
    pub(super) fn open_composer_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let click = self
            .composer
            .update(cx, |composer, cx| composer.context_click(at, window, cx));
        let text = self.composer.read(cx).text().to_owned();
        let enabled = spellcheck::is_enabled();
        let menu = ComposerMenu {
            learned: click
                .word
                .is_none()
                .then(|| spellcheck::find_learned_word_in(&text))
                .flatten(),
            word: click.word.clone().filter(|_| enabled),
            suggestions: Vec::new(),
            selection: !click.selected.is_empty(),
            enabled,
            send_button: self.pref_on("enable_send_button_outside_experiment", false),
            ai: self.composer_ai_allowed() && !click.selected.trim().is_empty(),
            ai_busy: self.composer_ai.busy.clone(),
        };
        let Some((_, word)) = menu.word.clone() else {
            self.context.composer = Some(menu);
            self.open_context_menu(Target::Composer, at, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let suggestions = cx
                .background_executor()
                .spawn(async move {
                    spellcheck::ensure_languages();
                    spellcheck::service()
                        .suggest(&word)
                        .recv()
                        .ok()
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut menu = menu;
                menu.suggestions = suggestions;
                this.context.composer = Some(menu);
                this.open_context_menu(Target::Composer, at, cx);
            });
        })
        .detach();
    }

    /// Harness: runs the open right-click menu's row with this label, as a click on it would.
    #[cfg(feature = "capture")]
    pub(crate) fn script_context_run(
        &mut self,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        let Some(open) = self.context.open.as_ref() else {
            return "no menu".to_owned();
        };
        let target = open.target;
        let Some(row) = open.items.iter().find_map(|entry| match entry {
            Entry::Row(row) if row.label == label => Some(row.clone()),
            _ => None,
        }) else {
            return format!("no row {label}");
        };
        if row.disabled {
            return format!("row {label} is disabled");
        }
        let before = crate::inert::line_count();
        super::actions::take_effects();
        self.close_context_menu(cx);
        self.run_context(row.act, target, window, cx);
        let mut lines = vec![format!("ran {label}")];
        lines.extend(super::actions::take_effects());
        lines.extend(crate::inert::lines_since(before));
        lines.join(" | ")
    }

    pub(super) fn open_image_context_menu(
        &mut self,
        url: String,
        cache_key: Option<String>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.context.image_target = Some((url, cache_key));
        self.open_context_menu(Target::Image, at, cx);
    }

    /// Capture-only helper: opens standalone `Target::Image` (`image-context`, 177079) at `(520, 260)`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_image_context(&mut self, url: &str, cx: &mut Context<Self>) -> String {
        self.context.image_target = Some((url.to_owned(), None));
        self.open_context_menu(Target::Image, gpui::point(px(520.), px(260.)), cx);
        format!("image-context: {url}")
    }

    /// Module 945896 (`image-context` for `<a href>`): open standalone link-only native context menu.
    #[allow(dead_code)]
    pub(super) fn open_link_context_menu(
        &mut self,
        href: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if href.trim().is_empty() {
            return;
        }
        self.context.link_target = Some(href);
        self.open_context_menu(Target::Link, at, cx);
    }

    /// Capture-only helper: opens standalone `Target::Link` (`image-context`, 945896) at `(520, 260)`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_link_context(&mut self, href: &str, cx: &mut Context<Self>) -> String {
        let sample = if href.trim().is_empty() {
            "tel:+15550199"
        } else {
            href.trim()
        };
        self.open_link_context_menu(sample.to_owned(), gpui::point(px(520.), px(260.)), cx);
        format!("link-context: {sample}")
    }

    /// Module 898811 (`text-context`): open standalone text-selection context menu.
    #[allow(dead_code)]
    pub(super) fn open_text_selection_menu(
        &mut self,
        text: String,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        self.context.text_selection_target = Some(text);
        self.open_context_menu(Target::TextSelection, at, cx);
    }

    /// Capture-only helper: opens `Target::TextSelection` (`text-context`, 898811) or
    /// `Target::ActivityPopoutOverflow` (`913525`).
    #[cfg(feature = "capture")]
    pub(crate) fn script_text_selection_menu(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> String {
        let sample = if text.trim().is_empty() {
            "cloudcord GPUI"
        } else {
            text.trim()
        };
        self.open_text_selection_menu(sample.to_owned(), gpui::point(px(520.), px(260.)), cx);
        format!("text-context: {sample}")
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_activity_overflow_menu(
        &mut self,
        arg: &str,
        cx: &mut Context<Self>,
    ) -> String {
        let show_perms = arg.trim() != "plain";
        self.open_context_menu(
            Target::ActivityPopoutOverflow {
                app_id: 880218394199220334,
                show_device_permissions: show_perms,
            },
            gpui::point(px(520.), px(260.)),
            cx,
        );
        format!("activity-overflow: perms={show_perms}")
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.context.open.take() {
            if matches!(open.target, Target::Dm(_)) {
                self.hovered_dm = None;
            }
            if let Some(owner) = open.hover_owner {
                let wait = self.hover_popout.set_pinned(&owner, false);
                self.schedule_root_hover_popout(wait, cx);
            }
            self.context.apps_active_section = None;
            self.context.apps_active_bounds = None;
            cx.notify();
        }
    }

    pub(super) fn mark_channel_read(&mut self, channel: Id) {
        if !self.has_unread_or_mentions(channel) {
            return;
        }
        let latest = self.ack_target_id(channel);
        if self.channel == Some(channel) {
            self.unread_from = None;
        }
        if let Some(state) = self.stores.read_states.states.get_mut(&channel) {
            state.manual = false;
        }
        self.stores.read_states.ack_local(channel, latest, false);
        super::plugin_hooks::unread_count_badge::on_local_ack(channel, latest);
        self.data_revision += 1;
        if self.channel == Some(channel) {
            self.rebuild_rows();
        }
        let _ = self.requests.send(Request::Ack {
            channel,
            message: latest,
            manual: false,
            mention_count: 0,
            last_viewed: dc_state::read_state::days_since_epoch(super::picker::now_ms()),
        });
    }

    /// The live card's More button opens beside its measured bounds (285909).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_live_activity_menu(
        &mut self,
        user: Id,
        spotify: bool,
        game: Option<(super::report_issue::Detected, bool)>,
        popout: bool,
        hover_owner: Option<SharedString>,
        anchor: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| me.id == user);
        let embedded = game.as_ref().is_some_and(|(_, embedded)| *embedded);
        let items = if spotify {
            spotify_activity_items(own, popout)
        } else if let Some((detected, _)) = game.as_ref() {
            let profile = detected
                .application_id
                .as_deref()
                .is_some_and(|app| self.game_profile_available(app));
            game_activity_items(own, popout, embedded, profile)
        } else {
            // Another kind of activity: only View All Activity, in a popout.
            spotify_activity_items(false, popout)
        };
        if items.is_empty() {
            return;
        }
        let Some(bounds) = self.tip_anchors.borrow().get(anchor).copied() else {
            return;
        };
        let width = items
            .iter()
            .filter_map(|item| match item {
                Entry::Row(row) => Some(label_width(window, &row.label) + 34.),
                Entry::Heading(text) => Some(label_width(window, text) + 16.),
                Entry::Separator => None,
            })
            .fold(144., f32::max)
            .min(320.);
        let right = bounds.right() + px(8.);
        let x = if right + px(width) > window.viewport_size().width - px(8.) {
            bounds.left() - px(8. + width)
        } else {
            right
        };
        let target = match game {
            Some((detected, embedded)) if !spotify => {
                self.context.game_activity = Some(detected);
                Target::GameActivity {
                    user,
                    popout,
                    embedded,
                }
            }
            _ => Target::SpotifyActivity { user, popout },
        };
        self.context.pending_hover_owner = hover_owner;
        self.open_context_menu(target, gpui::point(x, bounds.top()), cx);
    }

    /// Runs a row against its target.
    pub(super) fn run_context(
        &mut self,
        act: Act,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (act, target) {
            // Not in the pinned client: AccountPanelServerProfile (`plugin_hooks/account_panel.rs`).
            (Act::PluginAlternateProfile, Target::AccountPanel) => {
                self.account_panel_alternate(cx);
            }
            (Act::PluginPrioritizeServerProfile, Target::AccountPanel) => {
                self.account_panel_toggle_prioritize(cx);
            }
            // Not in the pinned client: ServerInfo (`plugin_hooks/server_info.rs`).
            // Not in the pinned client: NewGuildSettings (`plugin_hooks/new_guild_settings.rs`).
            (Act::PluginApplyNewGuildSettings, Target::Guild(guild)) => {
                self.apply_new_guild_settings(guild);
                cx.notify();
            }
            (Act::PluginServerInfo, Target::Guild(guild)) => {
                self.server_info_open(guild, cx);
            }
            // Not in the pinned client: BypassStatus (`plugin_hooks/bypass_status.rs`).
            (Act::PluginStatusBypass, target) => self.bypass_status_toggle(target, cx),
            // Not in the pinned client: UserPFP (`plugin_hooks/userpfp.rs`).
            (Act::PluginSetAvatar, Target::User { user, .. }) => self.userpfp_open(user, cx),
            // Not in the pinned client: GlobalBadges (`plugin_hooks/global_badges.rs`).
            (Act::PluginCopyBadgeName, Target::PluginBadge) => self.global_badge_copy(false, cx),
            // Not in the pinned client: Decor (`plugin_hooks/decor.rs`).
            (Act::PluginDecorCopyHash, Target::PluginDecoration) => self.decor_menu_run(false, cx),
            (Act::PluginDecorDelete, Target::PluginDecoration) => self.decor_menu_run(true, cx),
            // Not in the pinned client: PermissionsViewer (`plugin_hooks/permissions_viewer.rs`).
            (Act::PluginViewPermissions, target) => self.permissions_viewer_open(target, cx),
            // Not in the pinned client: ExpressionManager (`plugin_hooks/expression_manager.rs`).
            (
                Act::PluginCloneSticker
                | Act::PluginEditExpression
                | Act::PluginDeleteExpression
                | Act::PluginCopyStickerLink
                | Act::PluginOpenStickerLink
                | Act::PluginRemoveFromRecents,
                target,
            ) => {
                let shift = window.modifiers().shift;
                self.expression_manager_act(act, target, shift, cx);
            }
            // Not in the pinned client: GifMaker (`plugin_hooks/gif_maker.rs`).
            (Act::PluginMakeGif, target) => self.gif_maker_open_target(target, cx),
            // Not in the pinned client: GifCollections (`plugin_hooks/gif_collections.rs`).
            (Act::PluginGcAddSub, _) => {}
            (Act::PluginGcCopyUrl, target) => {
                if let Some((url, _, _, _)) = self.gc_target_gif(target) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.show_success_toast(
                        super::plugin_hooks::gif_collections::gif_collections_copied_toast(),
                        cx,
                    );
                }
            }
            (Act::PluginGcRenameCollection, Target::PickerGifCollection) => {
                if let Some(col_name) = self.context.gc_collection.clone() {
                    self.gif_collections_open_rename(col_name, cx);
                }
            }
            (Act::PluginGcCollectionInfo, Target::PickerGifCollection) => {
                if let Some(col_name) = self.context.gc_collection.clone() {
                    self.gif_collections_open_info_collection(&col_name, cx);
                }
            }
            (Act::PluginGcDeleteCollection, Target::PickerGifCollection) => {
                if let Some(col_name) = self.context.gc_collection.clone() {
                    self.gif_collections_delete_collection(&col_name, false, cx);
                }
            }
            (Act::PluginGcGifInfo, Target::PickerCollectionGif) => {
                if let Some(gif_id) = self.context.gc_item_id.clone() {
                    self.gif_collections_open_info_gif(&gif_id, cx);
                }
            }
            (Act::PluginGcMoveGif, Target::PickerCollectionGif) => {
                if let Some(gif_id) = self.context.gc_item_id.clone() {
                    self.gif_collections_open_move(gif_id, cx);
                }
            }
            (Act::PluginGcRemoveGif, Target::PickerCollectionGif) => {
                if let Some(gif_id) = self.context.gc_item_id.clone() {
                    self.gif_collections_remove_gif(&gif_id, cx);
                }
            }
            (Act::PluginFavoriteFile, Target::AttachmentLink) => {
                if let Some((url, name)) = self.context.attachment_link.take() {
                    self.favorite_anything_toggle_url(&url, Some(&name));
                    cx.notify();
                }
            }
            (Act::PluginSidebarChatOpen, Target::Channel(channel) | Target::Thread(channel)) => {
                let gid = self.guild_of_channel(channel);
                self.sidebar_chat_open(gid, channel, cx);
            }
            (Act::PluginSidebarChatOpen, Target::Dm(channel)) => {
                self.sidebar_chat_open(None, channel, cx);
            }
            (Act::PluginSidebarChatOpen, Target::User { user, .. }) => {
                self.sidebar_chat_open_user(user, false, cx);
            }
            (
                Act::PluginSidebarChatPopout,
                Target::Channel(channel) | Target::Thread(channel) | Target::Dm(channel),
            ) => {
                self.sidebar_chat_toggle_popout(channel, cx);
            }
            (Act::PluginSidebarChatPopout, Target::User { user, .. }) => {
                self.sidebar_chat_open_user(user, true, cx);
            }
            (
                Act::PluginLastActiveSelf,
                Target::Channel(channel) | Target::Thread(channel) | Target::Dm(channel),
            ) => self.jump_to_last_active(channel, None, cx),
            (
                Act::PluginLastActiveUser,
                Target::User { user, .. } | Target::OverlayUser { user, .. },
            ) => {
                if let Some(channel) = self.channel {
                    self.jump_to_last_active(channel, Some(user), cx);
                }
            }
            (Act::PluginLastActiveUser, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.jump_to_last_active(channel, Some(user), cx);
                }
            }
            (
                Act::PluginInRole,
                Target::Role { role, guild } | Target::PluginPermissionRole { role, guild },
            ) => self.open_in_role_modal(guild, role, cx),
            (Act::PluginInRole, Target::RoleChip(role)) => {
                if let Some(guild) = self.guild {
                    self.open_in_role_modal(guild, role, cx);
                }
            }
            (Act::PluginVoiceTools, _) => {}
            (Act::PluginWaitForSlot, Target::Channel(channel)) => {
                self.wait_for_slot_toggle(channel, cx);
            }
            (Act::PluginUnghostDm, Target::Dm(channel)) => {
                self.unghost_dm(channel, cx);
            }
            (Act::PluginDumpGuildEmojis, Target::Guild(guild)) => {
                self.guild_dump_emojis(guild, cx);
            }
            (Act::PluginDumpGuildStickers, Target::Guild(guild)) => {
                self.guild_dump_stickers(guild, cx);
            }
            (Act::PluginWhitelistGuildEmojis, Target::Guild(guild)) => {
                self.whitelist_guild_emojis(guild, cx);
            }
            (Act::PluginVoiceChannelLog, Target::Channel(channel)) => {
                self.open_voice_channel_log(channel, cx);
            }
            (Act::PluginViewReviews, Target::User { user, .. }) => {
                let name = self
                    .stores
                    .users
                    .get(&user)
                    .map(|u| u.display_name().to_owned())
                    .unwrap_or_else(|| user.to_string());
                self.open_review_db_modal(user, name, cx);
            }
            (Act::PluginViewReviews, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    let name = self
                        .stores
                        .users
                        .get(&user)
                        .map(|u| u.display_name().to_owned())
                        .unwrap_or_else(|| user.to_string());
                    self.open_review_db_modal(user, name, cx);
                }
            }
            (Act::PluginViewReviews, Target::Guild(guild)) => {
                let name = self
                    .stores
                    .guild(guild)
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| guild.to_string());
                self.open_review_db_modal(guild, name, cx);
            }
            (Act::PluginBookmarkChannel, Target::Channel(channel)) => {
                if let Some(acc) = self.stores.current_user.as_ref().map(|u| u.id) {
                    let gid = self.guild_of_channel(channel);
                    super::plugin_hooks::channel_tabs::open_channel_in_new_tab(
                        acc, gid, channel, true,
                    );
                    cx.notify();
                }
            }
            // Not in the pinned client: IgnoreCalls (`plugin_hooks/ignore_calls.rs`).
            (Act::PluginIgnoreCalls, target) => self.ignore_calls_toggle(target, cx),
            // Not in the pinned client: HideServers (`plugin_hooks/hide_servers.rs`).
            (Act::PluginHideServer, Target::Guild(guild)) => {
                self.hide_server_action(guild, cx);
            }
            // Not in the pinned client: ClientSideBlock (`plugin_hooks/client_side_block.rs`).
            (Act::PluginClientSideBlock, target) => {
                self.client_side_block_toggle_target(target, cx);
            }
            // Not in the pinned client: CleanChannelName (`plugin_hooks/clean_channel_name.rs`).
            (
                Act::PluginCleanChannelNameIgnore,
                Target::Channel(id) | Target::Thread(id) | Target::Category(id),
            ) => {
                super::plugin_hooks::clean_channel_name::toggle_ignored(id);
                cx.notify();
            }
            // Not in the pinned client: CopyProfileColors (`plugin_hooks/copy_profile_colors.rs`).
            (Act::PluginCopyProfileColors, target) => {
                self.copy_profile_colors_action(target, false, cx);
            }
            (Act::PluginCopyServerProfileColors, target) => {
                self.copy_profile_colors_action(target, true, cx);
            }
            // Not in the pinned client: FollowVoiceUser (`plugin_hooks/follow_voice_user.rs`).
            (Act::PluginFollowVoiceUser, target) => {
                self.follow_voice_user_toggle(target, cx);
            }
            (Act::PluginHideDm, Target::Dm(channel)) => {
                super::plugin_hooks::hide_messages::hide_dm(channel);
                cx.notify();
            }
            (Act::PluginToggleSignature, Target::Composer) => {
                super::plugin_hooks::signature::toggle_signature();
                cx.notify();
            }
            (Act::PluginDuplicateCategory, Target::Category(category)) => {
                self.open_duplicate_category(category, window, cx);
            }
            (Act::PluginSetCustomColor, Target::User { user, .. }) => {
                let label = self
                    .stores
                    .users
                    .get(&user)
                    .map(|u| u.display_name().to_owned())
                    .unwrap_or_else(|| user.to_string());
                self.open_set_custom_color(user, label, window, cx);
            }
            (Act::PluginSetCustomColor, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    let label = self
                        .stores
                        .users
                        .get(&user)
                        .map(|u| u.display_name().to_owned())
                        .unwrap_or_else(|| user.to_string());
                    self.open_set_custom_color(user, label, window, cx);
                } else {
                    let label = self
                        .stores
                        .private_channels
                        .iter()
                        .find(|dm| dm.id == channel)
                        .and_then(|dm| dm.name.clone())
                        .unwrap_or_else(|| "Group DM".to_owned());
                    self.open_set_custom_color(channel, label, window, cx);
                }
            }
            (Act::PluginSilenceUser, Target::User { user, .. }) => {
                super::plugin_hooks::silence_users::toggle_silenced(user);
                self.rebuild_rows();
                cx.notify();
            }
            (Act::PluginSilenceUser, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    super::plugin_hooks::silence_users::toggle_silenced(user);
                    self.rebuild_rows();
                    cx.notify();
                }
            }
            (Act::PluginSetTimezone, Target::User { user, .. }) => {
                let label = self
                    .stores
                    .users
                    .get(&user)
                    .map(|u| u.display_name().to_owned())
                    .unwrap_or_else(|| user.to_string());
                self.open_timezone_modal(user, label, cx);
            }
            (Act::PluginSetTimezone, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    let label = self
                        .stores
                        .users
                        .get(&user)
                        .map(|u| u.display_name().to_owned())
                        .unwrap_or_else(|| user.to_string());
                    self.open_timezone_modal(user, label, cx);
                }
            }
            (Act::PluginViewRaw, Target::Guild(guild_id)) => {
                if let Some(guild) = self.stores.guild(guild_id).cloned() {
                    self.open_view_raw_guild(&guild, cx);
                }
            }
            (Act::PluginViewRaw, Target::Channel(channel_id)) => {
                if let Some((guild_id, channel)) = self.stores.guilds.iter().find_map(|g| {
                    g.channels
                        .iter()
                        .find(|c| c.id == channel_id)
                        .map(|c| (g.id, c.clone()))
                }) {
                    self.open_view_raw_channel(&channel, Some(guild_id), cx);
                }
            }
            (Act::PluginViewRaw, Target::Dm(channel_id)) => {
                if let Some(dm) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|dm| dm.id == channel_id)
                    .cloned()
                {
                    self.open_view_raw_dm(&dm, cx);
                }
            }
            (Act::PluginJumpToFirst, Target::Channel(ch) | Target::Thread(ch) | Target::Dm(ch)) => {
                self.jump_to_channel_edge(ch, true, cx);
            }
            (Act::PluginJumpToLast, Target::Channel(ch) | Target::Thread(ch) | Target::Dm(ch)) => {
                self.jump_to_channel_edge(ch, false, cx);
            }
            (
                Act::PluginToggleChatRole,
                Target::PluginChatRole { role, .. }
                | Target::Role { role, .. }
                | Target::RoleChip(role),
            ) => {
                super::plugin_hooks::show_roles_in_chat::toggle_excluded_role(role);
                cx.notify();
            }
            (Act::PluginFriendTags | Act::PluginUnhideChatRoles, _) => {}
            // Not in the pinned client: MessageLogger (`plugin_hooks/message_logger.rs`).
            (Act::PluginClearMessageLog, target) => {
                if let Some(channel) = self.message_logger_menu_channel(target) {
                    self.message_logger_clear_channel(channel);
                    cx.notify();
                }
            }
            (Act::PluginEditRole, Target::PluginPermissionRole { role, guild }) => {
                self.better_role_edit(role, guild, cx);
            }
            (Act::PluginCopyRoleColor, Target::PluginPermissionRole { role, guild }) => {
                self.better_role_copy_color(role, guild, cx);
            }
            (Act::PluginViewRoleIcon, Target::PluginPermissionRole { role, guild }) => {
                let format = super::plugin_hooks::role_icon_format_setting();
                self.role_icon_view(role, guild, &format, cx);
            }
            (Act::PluginViewRoleMembers, Target::PluginPermissionRole { role, .. }) => {
                let anchor = self
                    .tip_anchors
                    .borrow()
                    .get(&gpui::SharedString::from(format!(
                        "permissions-viewer-role-{role}"
                    )))
                    .copied();
                if let Some(anchor) = anchor {
                    self.better_role_members(role, anchor, cx);
                }
            }
            (Act::PluginCopyBadgeLink, Target::PluginBadge) => self.global_badge_copy(true, cx),
            // Not in the pinned client: GreetStickerPicker (`plugin_hooks/greet_sticker_picker.rs`).
            (
                Act::PluginGreetMode(_) | Act::PluginGreetSticker(_),
                Target::Greet { channel, message },
            ) => {
                self.greet_picker_run(act, channel, message, cx);
            }
            // Not in the pinned client: PinDMs' category menu (`plugin_hooks/pin_dms.rs`).
            (
                Act::PluginPinEditCategory
                | Act::PluginPinCategoryUp
                | Act::PluginPinCategoryDown
                | Act::PluginPinDeleteCategory,
                Target::PinCategory(index),
            ) => {
                self.pin_category_run(act, usize::from(index), cx);
            }
            // Not in the pinned client: BiggerStreamPreview (`plugin_hooks/bigger_stream_preview.rs`).
            (Act::PluginViewStreamPreview, Target::User { user, .. }) => {
                self.stream_preview_view(user, cx);
            }
            // Not in the pinned client: ViewIcons (`plugin_hooks/view_icons.rs`).
            (
                Act::PluginViewAvatar
                | Act::PluginViewServerAvatar
                | Act::PluginViewDecoration
                | Act::PluginViewIcon
                | Act::PluginViewBanner,
                _,
            ) => {
                self.view_icons_open(act, target, cx);
            }
            // Not in the pinned client: BetterRoleContext (`plugin_hooks/better_role_context.rs`).
            (Act::PluginEditRole, Target::Role { role, guild }) => {
                self.better_role_edit(role, guild, cx);
            }
            (Act::PluginCopyRoleColor, Target::Role { role, guild }) => {
                self.better_role_copy_color(role, guild, cx);
            }
            (Act::PluginViewRoleIcon, Target::Role { role, guild }) => {
                self.better_role_view_icon(role, guild, cx);
            }
            (Act::PluginViewRoleMembers, Target::Role { role, .. }) => {
                let anchor = self
                    .tip_anchors
                    .borrow()
                    .get(&gpui::SharedString::from(format!("member-group-{role}")))
                    .copied();
                if let Some(anchor) = anchor {
                    self.better_role_members(role, anchor, cx);
                }
            }
            (Act::ViewAsRole, Target::CommandPermRole { guild, role }) => {
                self.close_command_permissions(cx);
                self.start_view_as_role(guild, role, cx);
            }
            (Act::PluginHideMentionBadge, Target::Channel(channel) | Target::Thread(channel)) => {
                self.toggle_hidden_mentions(channel);
                cx.notify();
            }
            (
                Act::ViewAllActivity,
                Target::SpotifyActivity { user, .. } | Target::GameActivity { user, .. },
            ) => {
                self.profile = None;
                self.dismiss_hover_popout();
                self.open_full_profile_tab(user, super::full_profile::Tab::Activity, window, cx);
            }
            (Act::ManageSpotifyPrivacy, Target::SpotifyActivity { user, .. }) => {
                if self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user)
                {
                    self.profile = None;
                    self.dismiss_hover_popout();
                    self.close_full_profile(cx);
                    self.open_settings_category(
                        dc_intl::tr("Connected Apps"),
                        dc_intl::tr("Connections"),
                        cx,
                    );
                }
            }
            (Act::SortEmoji(order), Target::PickerSort) => {
                self.set_picker_sort(order, window, cx);
            }
            (Act::FavoriteExpression, Target::PickerEmoji) => {
                if let Some(item) = self.context.picker_emoji.take() {
                    self.toggle_favorite_emoji(&super::picker::item_favorite_key(&item));
                    self.refresh_open_picker(cx);
                }
            }
            (Act::FavoriteExpression, Target::PickerSticker(sticker)) => {
                self.toggle_favorite_sticker(sticker, cx);
            }
            (Act::PluginBlockSticker, Target::PickerSticker(sticker)) => {
                super::plugin_hooks::sticker_blocker::toggle_sticker_block(sticker);
                cx.notify();
            }
            (Act::CopyExpressionLink, Target::PickerSticker(sticker)) => {
                if let Some(known) = self.stores.stickers.sticker(sticker) {
                    let link = super::stickers::image_link(known, self.ui_scale.get());
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                }
            }
            // Not in the pinned client: CopyEmojiMarkdown (`plugin_hooks.rs`).
            (Act::PluginCopyEmojiMarkdown, Target::PickerEmoji) => {
                if let Some(item) = self.context.picker_emoji.take()
                    && let Some(text) = super::plugin_hooks::emoji_markdown(&item)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.put_app_toast("Success! Copied emoji markdown.".to_owned(), true, cx);
                }
            }
            (Act::PluginToggleWhitelistEmoji, Target::PickerEmoji) => {
                if let Some(item) = self.context.picker_emoji.take() {
                    self.toggle_whitelisted_emoji(&item, cx);
                }
            }
            (Act::CopyEmoji, Target::PickerEmoji) => {
                if let Some(item) = self.context.picker_emoji.take() {
                    cx.write_to_clipboard(ClipboardItem::new_string(item.message_text(0)));
                }
            }
            (Act::CopyExpressionLink, Target::PickerEmoji) => {
                if let Some(super::picker::Item::Custom { id, animated, .. }) =
                    self.context.picker_emoji.take()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        super::picker::emoji_image_link(id, animated, self.ui_scale.get()),
                    ));
                }
            }
            (
                Act::EditSound
                | Act::EntranceServer
                | Act::EntranceGlobal
                | Act::DownloadSound
                | Act::PluginSetExitSound
                | Act::CopyId,
                Target::PickerSound,
            ) => {
                let Some((sound, call_guild)) = self.context.picker_sound.take() else {
                    return;
                };
                match act {
                    Act::EditSound => {
                        if let Ok(guild) = sound.guild.parse::<Id>() {
                            let value = json!({
                                "sound_id": sound.id,
                                "name": sound.name,
                                "volume": sound.volume,
                                "emoji_id": sound.emoji_id,
                                "emoji_name": sound.emoji_name,
                            });
                            // The dialog comes over the app: the picker it was opened from goes, as Add Sound does.
                            self.close_panel_popout(cx);
                            self.edit_sound(guild, &value, window, cx);
                        }
                    }
                    Act::EntranceServer => {
                        if let Some(guild) = call_guild {
                            self.set_entrance_sound(guild, &sound);
                        }
                    }
                    Act::EntranceGlobal => self.set_entrance_sound(0, &sound),
                    Act::DownloadSound => self.download_sound(&sound, cx),
                    Act::PluginSetExitSound => self.set_global_exit_sound(&sound, cx),
                    _ => cx.write_to_clipboard(ClipboardItem::new_string(sound.id.clone())),
                }
            }
            (Act::CopyId, Target::PickerEmoji) => {
                if let Some(super::picker::Item::Custom { id, .. }) =
                    self.context.picker_emoji.take()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
                }
            }
            (Act::ViewGameProfile, Target::GameActivity { .. }) => {
                if let Some(app) = self
                    .context
                    .game_activity
                    .take()
                    .and_then(|game| game.application_id)
                {
                    self.dismiss_hover_popout();
                    self.open_game_profile(app, cx);
                }
            }
            (Act::GameWidget(kind), Target::GameAddToProfile(game)) => {
                self.toggle_game_widget(game, kind, cx);
            }
            (Act::ReportGameIssue, Target::GameProfile(game)) => {
                let game = game.to_string();
                let name = self.game_profile_name(&game);
                self.game_profile = None;
                self.open_report_issue(
                    Some(super::report_issue::Detected {
                        name,
                        application_id: Some(game),
                        art: None,
                    }),
                    window,
                    cx,
                );
            }
            (Act::ConnectSpotify, Target::RecentActivity { .. }) => {
                self.context.recent_entry = None;
                self.close_full_profile(cx);
                self.open_settings_category(
                    dc_intl::tr("Connected Apps"),
                    dc_intl::tr("Connections"),
                    cx,
                );
            }
            (Act::PlayOnSpotify, Target::RecentActivity { .. }) => {
                if let Some(track) = self.context.recent_entry.take().and_then(|entry| {
                    entry["extra"]["entries"][0]["media"]["external_id"]
                        .as_str()
                        .or_else(|| entry["extra"]["media"]["external_id"].as_str())
                        .map(str::to_owned)
                }) && let Some(url) =
                    super::full_profile_recent::spotify_open_url("track", &track)
                {
                    cx.open_url(&url);
                }
            }
            (Act::ViewGameProfile, Target::RecentActivity { .. }) => {
                if let Some(app) =
                    self.context.recent_entry.take().and_then(|entry| {
                        entry["extra"]["application_id"].as_str().map(str::to_owned)
                    })
                {
                    self.open_game_profile(app, cx);
                }
            }
            (Act::ReportGameIssue, Target::RecentActivity { .. }) => {
                let detected =
                    self.context
                        .recent_entry
                        .take()
                        .map(|entry| super::report_issue::Detected {
                            name: entry["extra"]["game_name"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            application_id: entry["extra"]["application_id"]
                                .as_str()
                                .map(str::to_owned),
                            art: None,
                        });
                self.open_report_issue(detected, window, cx);
            }
            (Act::ManageSpotifyPrivacy, Target::RecentActivity { .. }) => {
                // Module 939075 `y`: a game opens Activity Privacy (`onOpenGameSettings`); a listened, watched or
                // console entry opens Connections.
                let game = self.context.recent_entry.take().is_some_and(|entry| {
                    matches!(entry["content_type"].as_u64(), Some(1 | 3))
                        && !matches!(
                            entry["extra"]["platform"].as_str(),
                            Some("xbox" | "playstation")
                        )
                });
                self.profile = None;
                self.close_full_profile(cx);
                if game {
                    self.open_settings_page("activity_privacy", cx);
                } else {
                    self.open_settings_category(
                        dc_intl::tr("Connected Apps"),
                        dc_intl::tr("Connections"),
                        cx,
                    );
                }
            }
            (Act::DeleteActivityHistory, Target::RecentActivity { user }) => {
                if let Some(entry) = self.context.recent_entry.take() {
                    self.open_clear_activity_history(user, entry, cx);
                }
            }
            (
                Act::MarkAlertCompleted,
                Target::ModerationUser {
                    guild,
                    channel: Some(channel),
                    alert_id: Some(alert_id),
                    ..
                },
            ) => {
                let completed = self
                    .stores
                    .messages
                    .get(&channel)
                    .and_then(|list| list.iter().find(|m| m.id == alert_id))
                    .is_some_and(super::automod_alert::alert_is_completed);
                let _ = self
                    .requests
                    .send(super::automod_alert::alert_action_request(
                        guild, channel, alert_id, completed,
                    ));
            }
            (Act::TransferOwnership, Target::ModerationUser { user, guild, .. }) => {
                let target_user = self.stores.users.get(&user).cloned().unwrap_or_default();
                let nick = self
                    .stores
                    .members
                    .get(guild, user)
                    .and_then(|m| m.nick.clone());
                self.open_transfer_ownership_modal(guild, target_user, nick, cx);
            }
            (Act::ViewBadgeDetails, Target::BadgeCustomization { badge_id }) => {
                self.open_badge_modal(None, None, Some(badge_id), true, cx);
            }
            (Act::MoveBadgeFront, Target::BadgeCustomization { badge_id }) => {
                self.seed_badge_customization();
                self.context.badge_display_order = super::badge_modal::reorder_badge_ids(
                    &self.context.badge_display_order,
                    badge_id,
                    0,
                );
                if let Some(ed) = self.profile_editor.as_mut() {
                    ed.pending.badge_display_order = Some(self.context.badge_display_order.clone());
                } else {
                    let _ = self.requests.send(Request::Rest {
                        key: None,
                        method: reqwest::Method::PATCH,
                        route: "/users/@me/badges/settings".to_owned(),
                        body: Some(json!({ "display_order": self.context.badge_display_order })),
                    });
                }
            }
            (Act::MoveBadgeBack, Target::BadgeCustomization { badge_id }) => {
                self.seed_badge_customization();
                let len = self.context.badge_display_order.len();
                self.context.badge_display_order = super::badge_modal::reorder_badge_ids(
                    &self.context.badge_display_order,
                    badge_id,
                    len,
                );
                if let Some(ed) = self.profile_editor.as_mut() {
                    ed.pending.badge_display_order = Some(self.context.badge_display_order.clone());
                } else {
                    let _ = self.requests.send(Request::Rest {
                        key: None,
                        method: reqwest::Method::PATCH,
                        route: "/users/@me/badges/settings".to_owned(),
                        body: Some(json!({ "display_order": self.context.badge_display_order })),
                    });
                }
            }
            (Act::HideBadge, Target::BadgeCustomization { badge_id }) => {
                if badge_id == super::badge_modal::STAFF {
                    return;
                }
                self.seed_badge_customization();
                if !self.context.badge_hidden_badges.contains(&badge_id) {
                    self.context.badge_hidden_badges.push(badge_id);
                }
                self.context
                    .badge_display_order
                    .retain(|&id| id != badge_id);
                if let Some(ed) = self.profile_editor.as_mut() {
                    ed.pending.badge_hidden_badges = Some(self.context.badge_hidden_badges.clone());
                    ed.pending.badge_display_order = Some(self.context.badge_display_order.clone());
                } else {
                    let _ = self.requests.send(Request::Rest {
                        key: None,
                        method: reqwest::Method::PATCH,
                        route: "/users/@me/badges/settings".to_owned(),
                        body: Some(json!({ "hidden_badges": self.context.badge_hidden_badges })),
                    });
                }
            }
            (Act::UnhideBadge, Target::BadgeCustomization { badge_id }) => {
                self.seed_badge_customization();
                self.context
                    .badge_hidden_badges
                    .retain(|&id| id != badge_id);
                if !self.context.badge_display_order.contains(&badge_id) {
                    self.context.badge_display_order.push(badge_id);
                }
                if let Some(ed) = self.profile_editor.as_mut() {
                    ed.pending.badge_hidden_badges = Some(self.context.badge_hidden_badges.clone());
                    ed.pending.badge_display_order = Some(self.context.badge_display_order.clone());
                } else {
                    let _ = self.requests.send(Request::Rest {
                        key: None,
                        method: reqwest::Method::PATCH,
                        route: "/users/@me/badges/settings".to_owned(),
                        body: Some(json!({ "hidden_badges": self.context.badge_hidden_badges })),
                    });
                }
            }
            (Act::ReportGameIssue, Target::GameActivity { .. }) => {
                let detected = self.context.game_activity.take();
                self.dismiss_hover_popout();
                self.open_report_issue(detected, window, cx);
            }
            (Act::ManageSpotifyPrivacy, Target::GameActivity { user, .. }) => {
                if self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user)
                {
                    self.profile = None;
                    self.dismiss_hover_popout();
                    self.close_full_profile(cx);
                    self.open_settings_page("activity_privacy", cx);
                }
            }
            (Act::ReportApp, Target::LauncherApp(app)) => {
                self.slash.launcher = None;
                self.open_report_app(app, "app_launcher", cx);
            }
            (Act::ReportApp, Target::AppDirectory(app)) => {
                self.open_report_app(app, "app_directory", cx);
            }
            (Act::ReportApp, Target::ActivityPopoutOverflow { app_id, .. }) => {
                self.open_report_app(app_id, "activity_ui_popout", cx);
            }
            (Act::DevicePermissions, Target::ActivityPopoutOverflow { .. }) => {
                self.open_settings_page("authorized_apps", cx);
            }
            (Act::SearchGoogle, Target::TextSelection) => {
                if let Some(text) = self.context.text_selection_target.clone() {
                    cx.open_url(
                        &super::plugin_hooks::replace_google_search::direct_search_url(&text),
                    );
                }
            }
            (Act::CopySelection, Target::TextSelection) => {
                if let Some(text) = self.context.text_selection_target.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            (Act::ReportWidget, Target::ProfileWidget { user, widget }) => {
                self.open_report_widget(user, widget, cx);
            }
            (Act::InventoryAbout, Target::InventoryFeed | Target::InventoryFeedAtPointer) => {
                self.inventory.about = true
            }
            (Act::InventoryHide, Target::InventoryFeed | Target::InventoryFeedAtPointer) => {
                self.toggle_inventory_hidden()
            }
            // Module 871638: the server's Mark As Read is `BULK_ACK` of its channels and threads (module 567035).
            (Act::MarkRead, Target::Guild(guild)) => {
                self.mark_guilds_read(&[guild], cx);
            }
            (Act::MarkRead, Target::Category(category)) => {
                let targets: Vec<Id> = self
                    .guild_of_channel(category)
                    .and_then(|guild| self.stores.guild(guild))
                    .map(|guild| {
                        let children: Vec<Id> = guild
                            .channels
                            .iter()
                            .filter(|channel| channel.parent_id == Some(category))
                            .map(|channel| channel.id)
                            .collect();
                        let threads: Vec<Id> = guild
                            .threads
                            .iter()
                            .filter(|thread| {
                                thread.joined
                                    && !thread.archived
                                    && children.contains(&thread.parent_id)
                            })
                            .map(|thread| thread.id)
                            .collect();
                        children.into_iter().chain(threads).collect()
                    })
                    .unwrap_or_default();
                for channel in targets {
                    self.mark_channel_read(channel);
                }
            }
            (
                Act::MarkRead,
                Target::Channel(channel)
                | Target::Thread(channel)
                | Target::Dm(channel)
                | Target::OverlayDm(channel)
                | Target::ModReportChannel(channel)
                | Target::OverlayModReportChannel(channel)
                | Target::OverlayVoiceChannel(channel)
                | Target::OverlayChannel(channel),
            ) => {
                self.mark_channel_read(channel);
            }
            (
                Act::OverlayCloseChat,
                Target::OverlayDm(channel)
                | Target::OverlayModReportChannel(channel)
                | Target::OverlayVoiceChannel(channel)
                | Target::OverlayChannel(channel),
            ) => {
                let voice = self.call.as_ref().map(|call| call.channel);
                self.overlay.text_chat.remove(channel, voice);
            }
            (
                Act::OverlayOpenChat,
                Target::OverlayDm(channel)
                | Target::OverlayModReportChannel(channel)
                | Target::OverlayVoiceChannel(channel)
                | Target::OverlayChannel(channel),
            ) => {
                self.overlay_chat_select(channel, cx);
            }
            (Act::OverlayFavoriteUser, Target::OverlayDm(channel)) => {
                if let Some(user) = self.dm_user(channel)
                    && !self.overlay.favorite_users.remove(&user)
                {
                    self.overlay.favorite_users.insert(user);
                }
            }
            (
                Act::OverlayFavoriteChannel,
                Target::OverlayDm(channel)
                | Target::OverlayModReportChannel(channel)
                | Target::OverlayVoiceChannel(channel)
                | Target::OverlayChannel(channel),
            ) => {
                if !self.overlay.favorite_channels.remove(&channel) {
                    self.overlay.favorite_channels.insert(channel);
                }
            }
            (
                Act::Invite,
                Target::OverlayVoiceChannel(channel) | Target::OverlayChannel(channel),
            ) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.select(guild, Some(channel));
                    self.open_invite(cx);
                }
            }
            (Act::OpenModView, Target::MemberApplication { user, .. }) => {
                self.open_full_profile(user, window, cx);
            }
            (Act::Ban, Target::MemberApplication { guild, user }) => {
                self.open_member_action(super::member_actions::Kind::Ban, guild, user, window, cx);
            }
            (Act::PinChannelTab, Target::ChannelTab(tab_id)) => {
                self.channel_tabs.toggle_pin(tab_id);
            }
            (Act::CloseChannelTab, Target::ChannelTab(tab_id)) => {
                if let Some(next) = self.channel_tabs.close_tab(tab_id) {
                    if let Some(guild) = next.guild_id {
                        self.select(guild, Some(next.channel_id));
                    } else {
                        self.select_home(Some(next.channel_id));
                    }
                }
            }
            (Act::ReportStage, Target::OverlayVoiceChannel(channel)) => {
                self.open_report_stage(channel, cx);
            }
            (Act::ClearStatus, Target::OverlayVoiceChannel(channel)) => {
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::PUT,
                    route: format!("/channels/{channel}/voice-status"),
                    body: Some(json!({"status": ""})),
                });
            }
            (Act::SetVoiceStatus, Target::OverlayVoiceChannel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.select(guild, Some(channel));
                }
            }
            (Act::Invite, Target::Guild(guild)) => {
                self.select(guild, None);
                self.open_invite(cx);
            }
            (
                act @ (Act::Invite
                | Act::CopyLink
                | Act::RtcVoiceActivity
                | Act::RtcPushToTalk
                | Act::PopOutCall
                | Act::ShowVoiceUsers),
                Target::RtcChannel { channel, .. },
            ) => self.run_rtc_channel(act, channel, window, cx),
            (Act::Invite, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.select(guild, Some(channel));
                    self.open_invite(cx);
                }
            }
            (Act::HideMuted, Target::Guild(guild)) => {
                let hide = !self.hide_muted(guild);
                self.patch_guild_setting(guild, "hide_muted_channels", json!(hide));
            }
            (Act::ServerSettings, Target::Guild(guild)) => self.open_server_settings(guild, cx),
            (Act::PrivacySettings, Target::Guild(_)) => {
                self.open_settings_section(dc_intl::tr("Data & Privacy"), cx)
            }
            (
                Act::EditProfile,
                Target::Guild(guild)
                | Target::User {
                    guild: Some(guild), ..
                }
                | Target::OverlayUser {
                    guild: Some(guild), ..
                },
            ) => self.open_profile_editor_for(Some(guild), None, cx),
            (Act::EditProfile, _) => self.open_profile_editor_for(None, None, cx),
            (Act::CreateChannel | Act::CreateCategory, Target::Guild(guild)) => {
                self.select(guild, None);
                self.open_create_channel(act == Act::CreateCategory, window, cx);
            }
            (Act::CreateChannel, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.select(guild, None);
                    self.open_create_channel(false, window, cx);
                }
            }
            // Module 740024 (`attachment-link-context`): Copy Media Link refreshes expired signed CDN URLs via `POST /attachments/refresh-urls`.
            (Act::CopyGifLink, Target::PickerGif) => {
                if let Some(link) = self.context.gif_link.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    self.show_success_toast(dc_intl::t!("+5kSoW").to_owned(), cx);
                }
            }
            (Act::CopyImage, Target::Image) => {
                let target = self.context.image_target.clone();
                if let Some((url, key)) = target
                    && let Some(picture) = key.as_deref().and_then(|k| self.images.get(k).cloned())
                {
                    self.copy_picture_with_source(key, Some(url), picture, cx);
                } else {
                    self.show_app_toast(dc_intl::t("PTPbjx"), cx);
                }
            }
            (Act::SaveImage, Target::Image) => {
                let target = self.context.image_target.clone();
                if let Some((url, key)) = target
                    && let Some(picture) = key.as_deref().and_then(|k| self.images.get(k).cloned())
                {
                    self.save_picture_with_source(key, &url, picture, cx);
                } else {
                    self.show_app_toast(dc_intl::t("8Ve/S0"), cx);
                }
            }
            (Act::PluginRemixImage, Target::Image) => {
                if let Some((url, _)) = self.context.image_target.take() {
                    self.open_remix_from_url(url, cx);
                }
            }
            (Act::PluginFileUpload, Target::Image) => {
                if let Some((url, _)) = self.context.image_target.take() {
                    self.file_upload_start_url(url, cx);
                }
            }
            (Act::PluginFileUpload, Target::AttachmentLink) => {
                if let Some((url, _)) = self.context.attachment_link.take() {
                    self.file_upload_start_url(url, cx);
                }
            }
            (Act::CopyLink, Target::Image) => {
                if let Some((url, _)) = self.context.image_target.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.show_success_toast(dc_intl::t("L/PwZf").to_owned(), cx);
                }
            }
            (Act::OpenLink, Target::Image) => {
                if let Some((url, _)) = self.context.image_target.clone() {
                    cx.open_url(&url);
                }
            }
            (Act::CopyLink, Target::Link) => {
                if let Some(href) = self.context.link_target.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(href));
                    self.show_success_toast(dc_intl::t("L/PwZf").to_owned(), cx);
                }
            }
            (Act::CopyContact, Target::Link) => {
                if let Some(href) = self.context.link_target.clone() {
                    let stripped = href
                        .split_once(':')
                        .map(|(_, rest)| rest.split('?').next().unwrap_or(rest))
                        .unwrap_or(&href)
                        .to_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(stripped));
                    self.show_success_toast(dc_intl::t("L/PwZf").to_owned(), cx);
                }
            }
            (Act::SendSms, Target::Link) => {
                if let Some(href) = self.context.link_target.clone() {
                    let number = href.split_once(':').map(|(_, rest)| rest).unwrap_or(&href);
                    cx.open_url(&format!("sms:{number}"));
                }
            }
            (Act::OpenLink, Target::Link) => {
                if let Some(href) = self.context.link_target.clone() {
                    cx.open_url(&href);
                }
            }
            (Act::CopyLink, Target::AttachmentLink) => {
                if let Some((url, _)) = self.context.attachment_link.take() {
                    let now_secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    if attachment_url_needs_refresh(&url, now_secs) {
                        let _ = self.requests.send(Request::Rest {
                            key: Some(format!("attachment-refresh:{url}")),
                            method: reqwest::Method::POST,
                            route: "/attachments/refresh-urls".to_owned(),
                            body: Some(serde_json::json!({ "attachment_urls": [url] })),
                        });
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        self.show_success_toast(dc_intl::t("L/PwZf").to_owned(), cx);
                    }
                }
            }
            (Act::Copy, Target::AttachmentLink) => {
                if let Some((_, name)) = self.context.attachment_link.take() {
                    cx.write_to_clipboard(ClipboardItem::new_string(name));
                }
            }
            (Act::CopyLink, Target::ChannelMention(channel)) => {
                let guild = self.guild_of_channel(channel);
                cx.write_to_clipboard(ClipboardItem::new_string(
                    super::chat_notices::channel_link(guild, channel, None),
                ));
            }
            // Not in the pinned client: CopyUserMention's "Copy User Mention" (`plugin_hooks.rs`).
            (
                Act::PluginCopyUserMention,
                Target::User { user, .. } | Target::OverlayUser { user, .. },
            ) => super::plugin_hooks::copy_user_mention(user, cx),
            (Act::PluginCopyUserMention, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    super::plugin_hooks::copy_user_mention(user, cx);
                }
            }
            // Not in the pinned client: CopyUserURLs' "Copy User URL" (`plugin_hooks.rs`).
            (Act::CopyLink, Target::User { user, .. }) => {
                super::plugin_hooks::copy_user_url(user, cx)
            }
            (Act::CopyLink, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    super::plugin_hooks::copy_user_url(user, cx);
                }
            }
            (
                Act::CopyLink,
                Target::Channel(channel)
                | Target::Thread(channel)
                | Target::ModReportChannel(channel)
                | Target::OverlayModReportChannel(channel)
                | Target::OverlayVoiceChannel(channel)
                | Target::OverlayChannel(channel),
            ) => {
                let guild = self.guild_of_channel(channel).unwrap_or_default();
                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                    "https://discord.com/channels/{guild}/{channel}"
                )));
            }
            (Act::CopyId, Target::GameShopSku) => {
                if let Some(sku) = self.context.game_shop_sku.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(sku));
                }
            }
            (Act::CopyId, target) => {
                let id = match target {
                    Target::Guild(id)
                    | Target::Channel(id)
                    | Target::Category(id)
                    | Target::Thread(id)
                    | Target::Dm(id)
                    | Target::OverlayDm(id)
                    | Target::ModReportChannel(id)
                    | Target::OverlayModReportChannel(id)
                    | Target::OverlayVoiceChannel(id)
                    | Target::OverlayChannel(id)
                    | Target::FavoriteCategory(id)
                    | Target::ChannelMention(id)
                    | Target::GameMention(id)
                    | Target::CommandPermId(id)
                    | Target::ChannelTab(id)
                    | Target::AuditChannel(id) => id,
                    Target::User { user, .. }
                    | Target::OverlayUser { user, .. }
                    | Target::ModerationUser { user, .. }
                    | Target::MemberApplication { user, .. }
                    | Target::InventoryAuthor { user }
                    | Target::SpotifyActivity { user, .. }
                    | Target::GameActivity { user, .. }
                    | Target::RecentActivity { user } => user,
                    Target::AppDirectory(id)
                    | Target::LauncherApp(id)
                    | Target::GameProfile(id)
                    | Target::GameAddToProfile(id)
                    | Target::PickerSticker(id)
                    | Target::ForumTag(id)
                    | Target::RoleChip(id) => id,
                    Target::PermissionRow { target, .. } => target,
                    Target::ProgressBar(guild)
                    | Target::RaidAlert(guild)
                    | Target::BrowseChannels(guild)
                    | Target::EditProfileMenu(guild) => guild,
                    Target::RtcChannel { channel, .. } => channel,
                    Target::Role { role, .. }
                    | Target::PluginChatRole { role, .. }
                    | Target::PluginPermissionRole { role, .. }
                    | Target::CommandPermRole { role, .. } => role,
                    Target::PluginPermissionUser(user) => user,
                    Target::PinCategory(_)
                    | Target::Greet { .. }
                    | Target::PluginBadge
                    | Target::PluginDecoration => return,
                    Target::ProfileWidget { .. }
                    | Target::AttachmentLink
                    | Target::AccountPanel
                    | Target::InventoryFeed
                    | Target::InventoryFeedAtPointer
                    | Target::Composer
                    | Target::TextArea
                    | Target::Favorites
                    | Target::PickerEmoji
                    | Target::PickerGif
                    | Target::PickerSound
                    | Target::DmListMore
                    | Target::GdmCleanupSort
                    | Target::PickerSort
                    | Target::SettingsFooterMore
                    | Target::BadgeCustomization { .. }
                    | Target::GameShopSku
                    | Target::Image
                    | Target::Link
                    | Target::TextSelection
                    | Target::ActivityPopoutOverflow { .. }
                    | Target::ChannelChatPanelOverflow(_)
                    | Target::PickerGifCollection
                    | Target::PickerCollectionGif
                    | Target::InviteRoles => {
                        return;
                    }
                };
                cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
            }
            (
                Act::EditChannel,
                Target::Channel(channel)
                | Target::ModReportChannel(channel)
                | Target::Category(channel)
                | Target::Thread(channel)
                | Target::AuditChannel(channel),
            ) => {
                self.open_channel_settings(channel, window, cx);
            }
            // Jump to Channel of module 194195: `uh(guild, channel)`, then the settings close (`jH`).
            (Act::GoToServer, Target::AuditChannel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.server_settings = None;
                    self.select(guild, Some(channel));
                }
            }
            (Act::DeleteChannel, Target::FavoriteCategory(category_id)) => {
                self.delete_favorite_category(category_id, cx);
            }
            (Act::DeleteChannel, Target::Channel(channel) | Target::Category(channel)) => {
                self.open_channel_settings(channel, window, cx);
                if let Some(open) = self.channel_settings.as_mut() {
                    open.confirm_delete = true;
                }
            }
            // Module 307623 opens the "Delete Thread" confirmation (894533); the request goes only from its button.
            (Act::DeleteChannel, Target::Thread(thread)) => {
                let name = self
                    .stores
                    .guilds
                    .iter()
                    .find_map(|guild| guild.threads.iter().find(|known| known.id == thread))
                    .map(|known| known.name.clone())
                    .unwrap_or_default();
                self.ask_destructive(
                    super::destructive::Pending::delete_thread(thread, &name),
                    cx,
                );
            }
            (Act::Duplicate, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel)
                    && let Some(known) = self
                        .stores
                        .guild(guild)
                        .and_then(|guild| guild.channels.iter().find(|known| known.id == channel))
                {
                    let kind = match known.kind {
                        ChannelKind::Text => 0,
                        ChannelKind::Voice => 2,
                        ChannelKind::Category => 4,
                        ChannelKind::Other(other) => other,
                    };
                    let body = json!({
                        "name": known.name,
                        "type": kind,
                        "topic": known.topic,
                        "parent_id": known.parent_id.map(|parent| parent.to_string()),
                        "permission_overwrites": known.overwrites.iter().map(|overwrite| json!({
                            "id": overwrite.id.to_string(),
                            "type": overwrite.kind,
                            "allow": overwrite.allow.to_string(),
                            "deny": overwrite.deny.to_string(),
                        })).collect::<Vec<_>>(),
                    });
                    let _ = self.requests.send(Request::Rest {
                        key: None,
                        method: reqwest::Method::POST,
                        route: format!("/guilds/{guild}/channels"),
                        body: Some(body),
                    });
                }
            }
            (Act::CollapseCategory, Target::FavoriteCategory(category_id)) => {
                self.toggle_favorite_category(category_id, cx);
            }
            (Act::CollapseCategory, Target::Category(category)) => {
                if let Some(guild) = self.guild_of_channel(category) {
                    self.toggle_category(guild, category);
                }
            }
            (Act::CollapseAll, Target::Category(category)) => {
                if let Some(guild) = self.guild_of_channel(category) {
                    let categories: Vec<Id> = self
                        .stores
                        .guild(guild)
                        .map(|guild| {
                            guild
                                .channels
                                .iter()
                                .filter(|channel| channel.kind == ChannelKind::Category)
                                .map(|channel| channel.id)
                                .collect()
                        })
                        .unwrap_or_default();
                    for known in categories {
                        if !self.stores.guild_settings.channel(guild, known).collapsed {
                            self.toggle_category(guild, known);
                        }
                    }
                }
            }
            // Module 217563: the entrance sound is skipped (`SOUNDBOARD_MUTE_JOIN_SOUND`) and the channel joined. This
            // client plays no entrance sounds, so the join is the plain one.
            (Act::JoinQuiet, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.join_voice(guild, channel, cx);
                }
            }
            (Act::ReportStage, Target::Channel(channel)) => self.open_report_stage(channel, cx),
            (Act::OpenChat, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    if self.vv.full_chat.remove(&channel) {
                        self.save_channel_full_view();
                    }
                    self.vv.chat_open.insert(channel);
                    self.select(guild, Some(channel));
                    if !self.stores.messages.contains_key(&channel) {
                        let _ = self.requests.send(Request::LoadMessages { channel });
                    }
                }
            }
            // Modules 182061 (close / open), 707792 (lock / unlock) and 41402 (pin / unpin), as module 7909 sends them.
            (
                Act::CloseThread
                | Act::OpenThread
                | Act::LockThread
                | Act::UnlockThread
                | Act::UnpinPost,
                Target::Thread(thread),
            ) => {
                use super::chat_notices::ThreadStep;
                let step = match act {
                    Act::CloseThread => ThreadStep::Close,
                    Act::OpenThread => ThreadStep::Open,
                    Act::LockThread => ThreadStep::Lock,
                    Act::UnlockThread => ThreadStep::Unlock,
                    _ => ThreadStep::Unpin,
                };
                self.run_thread_step(thread, step);
            }
            (Act::PinPost, Target::Thread(thread)) => self.pin_post(thread),
            // Module 707653: `setInvitable(thread, !invitable)`, `PATCH /channels/:id {invitable}` (module 7909); the
            // gateway's THREAD_UPDATE brings the new value back.
            (Act::ToggleInvitable, Target::Thread(thread)) => {
                let invitable = self
                    .stores
                    .guilds
                    .iter()
                    .flat_map(|guild| guild.threads.iter())
                    .find(|known| known.id == thread)
                    .is_none_or(|known| known.invitable);
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::PATCH,
                    route: format!("/channels/{thread}"),
                    body: Some(serde_json::json!({ "invitable": !invitable })),
                });
            }
            (Act::OpenThreadFullView, Target::Thread(thread)) => {
                self.open_thread_full_view(thread, cx);
            }
            (Act::OpenThreadSplitView, Target::Thread(thread)) => {
                self.open_thread_in_split_view(thread, cx);
            }
            (Act::OpenChannelFullView, Target::ChannelChatPanelOverflow(channel)) => {
                self.open_channel_full_view(channel, cx);
            }
            (Act::ThreadJumpToTop, Target::Thread(thread)) => {
                if let Some(side) = self.thread_side.as_ref().filter(|s| s.channel == thread)
                    && !self.stores.window(thread).has_more_before
                {
                    side.list.scroll_to(gpui::ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                } else {
                    self.jump_to_top(thread);
                }
            }
            (Act::ThreadPins, Target::Thread(thread)) => {
                if self.channel != Some(thread) {
                    self.open_thread_full_view(thread, cx);
                }
                if self.pins_open.is_none() {
                    self.toggle_pins("pins", cx);
                }
            }
            (Act::ThreadSearch, Target::Thread(thread)) => {
                if self.channel != Some(thread) {
                    self.open_thread_full_view(thread, cx);
                }
                self.focus_search(window, cx);
            }
            // `joinThread` (module 7909): `POST /channels/:id/thread-members/@me?location=Context Menu`; the gateway's
            // THREAD_MEMBER_UPDATE puts the account into the joined-threads store.
            (Act::JoinThread, Target::Thread(thread)) => {
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::POST,
                    route: format!("/channels/{thread}/thread-members/@me?location=Context%20Menu"),
                    body: None,
                });
            }
            (Act::LeaveThread, Target::Thread(thread)) => {
                let _ = self.requests.send(Request::Rest {
                    key: None,
                    method: reqwest::Method::DELETE,
                    route: format!("/channels/{thread}/thread-members/@me"),
                    body: None,
                });
            }
            (Act::LeaveGuild, Target::Guild(guild)) => self.leave_guild = Some(guild),
            // Module 97187 (`join-request-guild-context`): Reapply (`rpFCLs`) calls `resetGuildJoinRequest`.
            (Act::ReapplyApplication, Target::Guild(guild)) => {
                self.reset_join_request(guild);
                cx.notify();
            }
            // Module 97187: Withdraw/Discard Application (`mqtdmQ`/`OQFlFD`) opens confirm dialog (`314116.A`).
            (Act::WithdrawApplication, Target::Guild(guild)) => {
                let started = self
                    .stores
                    .join_requests
                    .get_request(guild)
                    .and_then(|r| r.application_status.as_deref())
                    == Some("STARTED");
                let name = self
                    .stores
                    .guild(guild)
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| format!("Server {guild}"));
                let subtitle = if started {
                    dc_intl::t("fJwWVt").to_owned()
                } else {
                    dc_intl::t!("9ZezpN", name = &name).to_string()
                };
                self.chat_extra.alert = Some(super::chat_notices::Alert::show(
                    "join-request-withdraw",
                    dc_intl::t("y0CVes"),
                    Some(subtitle),
                    Some(dc_intl::t("oEAioF").to_owned()),
                    Some(dc_intl::t("p89ACt").to_owned()),
                    super::chat_notices::Then::WithdrawApplication { guild },
                ));
                cx.notify();
            }
            (Act::SecurityActions, Target::Guild(guild) | Target::RaidAlert(guild)) => {
                self.open_security_actions(guild, cx)
            }
            (Act::ModerationSettings, Target::RaidAlert(guild)) => {
                self.open_server_settings_at(guild, super::server_settings::Page::SafetySetup, cx)
            }
            (Act::ReportRaid, Target::RaidAlert(guild)) => self.open_report_raid(guild, cx),
            (Act::RehideSpoiler, Target::Channel(channel)) => self.clear_spoiler_agree(channel, cx),
            // `AC` of module 816662 from module 969128: the channel's (or category's) own opt-in turns.
            (Act::ChannelListOptIn, Target::Channel(channel) | Target::Category(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel) {
                    self.browser_follow(guild, channel, cx);
                }
            }
            // Unfollow Channel Category: `AC(guild, parent, false)`.
            (Act::UnfollowCategory, Target::Channel(channel)) => {
                if let Some(guild) = self.guild_of_channel(channel)
                    && let Some(parent) = self
                        .stores
                        .guild(guild)
                        .and_then(|known| known.channels.iter().find(|known| known.id == channel))
                        .and_then(|known| known.parent_id)
                {
                    self.browser_follow(guild, parent, cx);
                }
            }
            // `p5` of module 957565 (a clipboard is there) and `C(topic)`.
            (Act::CopyTopic, Target::Channel(channel)) => {
                let topic = self
                    .guild_of_channel(channel)
                    .and_then(|guild| self.stores.guild(guild))
                    .and_then(|known| known.channels.iter().find(|known| known.id == channel))
                    .and_then(|known| known.topic.clone());
                if let Some(topic) = topic {
                    cx.write_to_clipboard(ClipboardItem::new_string(topic));
                }
            }
            (Act::CleanUpGdms, Target::DmListMore) => self.open_gdm_cleanup(cx),
            (
                Act::FooterChangelog | Act::FooterAcknowledgements | Act::FooterSupport,
                Target::SettingsFooterMore,
            ) => self.run_footer_more(act, cx),
            (Act::GdmSortNewest | Act::GdmSortOldest, Target::GdmCleanupSort) => {
                if let Some(open) = self.gdm_cleanup.as_mut() {
                    open.newest_first = act == Act::GdmSortNewest;
                }
            }
            // Module 822775's rows, from the account's popout or your own full profile: the popout or profile closes
            // and the profile editor opens on the main profile, or on this server's (module 206835 sets the server).
            (Act::EditMainProfile, Target::EditProfileMenu(_)) => {
                self.profile = None;
                self.close_full_profile(cx);
                self.open_profile_editor_for(None, None, cx);
            }
            (Act::EditGuildProfile, Target::EditProfileMenu(guild)) => {
                self.profile = None;
                self.close_full_profile(cx);
                self.open_profile_editor_for(Some(guild), None, cx);
            }
            (Act::EditOnboarding, Target::BrowseChannels(guild)) => {
                self.open_server_settings_at(guild, super::server_settings::Page::Onboarding, cx)
            }
            (Act::ShowAllChannels, Target::BrowseChannels(guild)) => {
                self.toggle_show_all_channels(guild)
            }
            (Act::ToggleProgressBar, Target::ProgressBar(guild)) => {
                self.toggle_boost_progress_bar(guild, cx)
            }
            (
                Act::RemovePermission,
                Target::PermissionRow {
                    channel, target, ..
                },
            ) => self.confirm_remove_permission(channel, target, cx),
            (
                Act::Profile,
                Target::User { user, .. }
                | Target::OverlayUser { user, .. }
                | Target::InventoryAuthor { user },
            ) => {
                // 243949: the activity popout's Profile row lets the card go (`onAction`, 315246 `k = O`), then
                // `POPOUT_CLOSE` reaches the popout as its close request.
                if matches!(target, Target::InventoryAuthor { .. }) {
                    self.release_inventory_popout(cx);
                    self.request_close_inventory_popout(cx);
                } else {
                    self.close_inventory_popout();
                }
                self.open_full_profile(user, window, cx)
            }
            (Act::ViewGameProfile, Target::InventoryAuthor { .. }) => {
                // `J(t), k?.()`: the game profile opens and the activity popout lets go.
                if let Some(app) = self.inventory_menu_game_profile() {
                    self.open_inventory_game_profile(app, cx);
                }
            }
            (Act::CopyApplicationId, Target::InventoryAuthor { .. }) => {
                if let Some(app) = self.inventory_menu_application() {
                    cx.write_to_clipboard(ClipboardItem::new_string(app));
                }
            }
            (Act::Profile | Act::Message, Target::Dm(channel)) => {
                let user = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|known| known.id == channel)
                    .and_then(|dm| self.stores.dm_recipient(dm))
                    .map(|user| user.id);
                if let Some(user) = user {
                    if act == Act::Profile {
                        self.open_full_profile(user, window, cx);
                    } else {
                        self.open_dm_with(user, cx);
                    }
                }
            }
            // "Start a Call" of the DM row's menu (`dm-row-context.json`): a voice call that rings.
            // Both ask "Ready to start a call?" first (module 502054, `runVoiceCallAction` of module 949674).
            (Act::Call, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                self.start_call_or_ask(super::voice_alerts::CallTarget::Dm(channel), cx)
            }
            // "Start a Call" of a person's menu: their DM opens and the voice call rings there.
            (Act::Call, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                self.start_call_or_ask(super::voice_alerts::CallTarget::User(user), cx)
            }
            // 313998: `ring(channel, [user], "user_context_menu")` and `stopRinging(channel, [user])`.
            (
                Act::RingUser | Act::StopRinging,
                Target::Dm(channel) | Target::OverlayDm(channel),
            ) => {
                self.toggle_ring_channel(channel, cx);
            }
            (
                Act::RingUser | Act::StopRinging,
                Target::User { user, guild } | Target::OverlayUser { user, guild, .. },
            ) => {
                if guild.is_none()
                    && let Some(channel) = self
                        .dm_channel_for_user(user)
                        .filter(|channel| self.ring_row_for_channel(*channel).is_some())
                {
                    self.toggle_ring_channel(channel, cx);
                } else if let Some(channel) = self.resolved_dm_call_channel() {
                    match act {
                        Act::RingUser => {
                            self.ring_call(channel, Some(vec![user]), Some("user_context_menu"))
                        }
                        Act::StopRinging => self.stop_ringing(channel, Some(&[user])),
                        _ => {}
                    }
                }
            }
            // "Add Note": the note field of the full profile.
            (Act::Note, Target::User { user, .. }) => self.open_full_profile(user, window, cx),
            (Act::Note, Target::Dm(channel)) => {
                if let Some(user) = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|known| known.id == channel)
                    .and_then(|known| known.recipients.first().copied())
                {
                    self.open_full_profile(user, window, cx);
                }
            }
            // Module 121127: the sidebar opens on the member's info (`modViewPanel: INFO`).
            (
                Act::ModView,
                Target::User {
                    user,
                    guild: Some(guild),
                },
            ) => self.open_mod_view(guild, user, cx),
            (
                Act::Verify,
                Target::User {
                    user,
                    guild: Some(guild),
                },
            ) => {
                // Module 778858 `setMemberFlags`: the flags go back with the bit flipped.
                let flags = self
                    .stores
                    .members
                    .get(guild, user)
                    .map_or(0, |member| member.flags);
                let _ = self.requests.send(super::member_actions::member_patch(
                    guild,
                    user,
                    "flags",
                    json!(flags ^ BYPASSES_VERIFICATION),
                ));
            }
            (
                Act::ChangeNickname,
                Target::User {
                    user,
                    guild: Some(guild),
                },
            ) => self.open_nickname_dialog(guild, user, window, cx),
            (
                Act::RemoveTimeout,
                Target::User {
                    user,
                    guild: Some(guild),
                }
                | Target::OverlayUser {
                    user,
                    guild: Some(guild),
                    ..
                },
            ) => self.open_remove_timeout(guild, user, window, cx),
            (Act::CreateEvent, Target::Guild(guild)) => {
                self.select(guild, None);
                self.open_guild_events(cx);
                self.open_create_event(window, cx);
            }
            (
                Act::Timeout | Act::Kick | Act::Ban,
                Target::User {
                    user,
                    guild: Some(guild),
                }
                | Target::OverlayUser {
                    user,
                    guild: Some(guild),
                    ..
                },
            ) => {
                let kind = match act {
                    Act::Timeout => super::member_actions::Kind::Timeout,
                    Act::Kick => super::member_actions::Kind::Kick,
                    _ => super::member_actions::Kind::Ban,
                };
                self.open_member_action(kind, guild, user, window, cx);
            }
            (
                Act::ServerMute | Act::ServerDeafen | Act::Disconnect,
                Target::User {
                    user,
                    guild: Some(guild),
                }
                | Target::OverlayUser {
                    user,
                    guild: Some(guild),
                    ..
                },
            ) => {
                let state = self
                    .stores
                    .voice_states
                    .get(&guild)
                    .and_then(|states| states.iter().find(|state| state.user_id == user))
                    .cloned();
                let request = match (act, state) {
                    (Act::ServerMute, Some(state)) => {
                        super::member_actions::member_patch(guild, user, "mute", json!(!state.mute))
                    }
                    (Act::ServerDeafen, Some(state)) => {
                        super::member_actions::member_patch(guild, user, "deaf", json!(!state.deaf))
                    }
                    (_, _) => super::member_actions::member_patch(
                        guild,
                        user,
                        "channel_id",
                        serde_json::Value::Null,
                    ),
                };
                let _ = self.requests.send(request);
            }
            (Act::Mention, Target::GameMention(game_id)) => {
                let text = format!("{}<@${game_id}> ", self.composer.read(cx).text());
                self.composer.update(cx, |ed, _| ed.set_text(&text));
                cx.notify();
            }
            (Act::ViewGameProfile, Target::GameMention(game_id)) => {
                self.open_game_profile(game_id.to_string(), cx);
            }
            (Act::Mention, Target::User { user, .. }) => {
                let text = format!(
                    "{}{} ",
                    self.composer.read(cx).text(),
                    format_args!("<@{user}>")
                );
                self.composer
                    .update(cx, |composer, _| composer.set_text(&text));
                window.focus(
                    &gpui::Focusable::focus_handle(self.composer.read(cx), cx),
                    cx,
                );
            }
            (Act::ActivityAction(idx), Target::User { .. } | Target::Dm(_)) => {
                if let Some(action) = self.context.activity_actions.get(idx).cloned() {
                    match action {
                        super::live_activity::ActivityMenuAction::InviteToJoin {
                            target_user,
                            app_id,
                            party_id,
                        } => {
                            self.send_activity_invite(
                                target_user,
                                None,
                                1,
                                Some(app_id),
                                party_id,
                                cx,
                            );
                        }
                        super::live_activity::ActivityMenuAction::InviteToListen {
                            target_user,
                            party_id,
                        } => {
                            self.send_activity_invite(target_user, None, 3, None, party_id, cx);
                        }
                        super::live_activity::ActivityMenuAction::Join {
                            user_id,
                            session_id,
                            app_id,
                        } => {
                            self.join_user_activity(user_id, session_id, app_id, self.channel, cx);
                        }
                        super::live_activity::ActivityMenuAction::AskToJoin {
                            user_id,
                            app_id,
                            party_id,
                        } => {
                            self.send_activity_invite(user_id, None, 5, Some(app_id), party_id, cx);
                        }
                        super::live_activity::ActivityMenuAction::SpotifyPlay { user_id }
                        | super::live_activity::ActivityMenuAction::SpotifyListenAlong {
                            user_id,
                        } => {
                            let sync = matches!(
                                action,
                                super::live_activity::ActivityMenuAction::SpotifyListenAlong { .. }
                            );
                            if let Some(act) = self
                                .stores
                                .presence
                                .spotify_activity_merged(user_id)
                                .map(|(_, a)| a)
                                .filter(|a| dc_state::now_playing::is_spotify(a))
                                .cloned()
                                .or_else(|| {
                                    self.stores.presence.get(user_id, None).and_then(|p| {
                                        p.visible_activities()
                                            .into_iter()
                                            .find(|a| dc_state::now_playing::is_spotify(a))
                                            .cloned()
                                    })
                                })
                            {
                                self.spotify_clicked(
                                    user_id,
                                    &act,
                                    sync,
                                    super::live_activity::Surface::Popout,
                                    cx,
                                );
                            }
                        }
                        super::live_activity::ActivityMenuAction::JoinEmbedded { app_id } => {
                            if self.channel.is_some() {
                                self.launch_activity(&app_id.to_string(), cx);
                            }
                        }
                        super::live_activity::ActivityMenuAction::Separator => {}
                    }
                }
            }
            (Act::Message, Target::User { user, .. }) => self.open_dm_with(user, cx),
            // Module 803664: `addRelationship` with the menu's location, an accept included (no stranger check).
            (Act::AddFriend, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                self.put_relationship(user, super::relationship_write::location::CONTEXT_MENU);
                cx.notify();
            }
            (Act::AddFriend, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.put_relationship(user, super::relationship_write::location::CONTEXT_MENU);
                    cx.notify();
                }
            }
            (Act::RemoveFriend, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                self.confirm_remove_friend = Some(super::friends::RemoveFriend::Menu(user));
            }
            (Act::FriendNickname, Target::User { user, .. }) => {
                self.open_friend_nickname(user, window, cx)
            }
            (Act::FriendNickname, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.open_friend_nickname(user, window, cx);
                }
            }
            (Act::RemoveFriend, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.confirm_remove_friend = Some(super::friends::RemoveFriend::Menu(user));
                }
            }
            // Modules 399476 and 239211: Ignore and Block open their confirmation first; Unignore and Unblock are at once.
            (Act::Ignore, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                self.toggle_ignore(user, cx)
            }
            (Act::Ignore, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.toggle_ignore(user, cx);
                }
            }
            (Act::Block, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                self.toggle_block(user, cx)
            }
            (Act::Block, Target::Dm(channel)) => {
                if let Some(user) = self.dm_user(channel) {
                    self.toggle_block(user, cx);
                }
            }
            (Act::CloseDm, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                self.close_dm(channel, cx)
            }
            (Act::EditGroup, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                self.open_group_edit(channel, window, cx)
            }
            // The group's invite list is not built; the nearest thing is the picker that adds people.
            (Act::Invites, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                self.select_home(Some(channel));
                self.open_add_to_dm(window, cx);
            }
            (Act::LeaveGroup, Target::Dm(channel) | Target::OverlayDm(channel)) => {
                self.open_group_leave(channel, false, cx)
            }
            (
                Act::RemoveFromGroup,
                Target::User {
                    user,
                    guild: None,
                },
            ) => {
                if let Some(channel) = self
                    .current_dm()
                    .filter(|dm| dm.kind == 3)
                    .map(|dm| dm.id)
                {
                    self.remove_group_dm_recipient(channel, user, cx);
                }
            }
            (
                Act::MakeGroupOwner,
                Target::User {
                    user,
                    guild: None,
                },
            ) => {
                if let Some(channel) = self
                    .current_dm()
                    .filter(|dm| dm.kind == 3)
                    .map(|dm| dm.id)
                {
                    self.open_group_transfer_owner(channel, user, cx);
                }
            }
            (
                Act::VoiceMute | Act::VoiceDeafen,
                Target::User { user, .. } | Target::OverlayUser { user, .. },
            ) if self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|me| me.id == user) =>
            {
                if act == Act::VoiceDeafen {
                    self.toggle_self_deaf(cx);
                } else {
                    self.toggle_self_mute(cx);
                }
            }
            (Act::VoiceMute, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                let (volume, muted) = self.context.mix.get(&user).copied().unwrap_or((1., false));
                self.set_user_mix(user, volume, !muted);
            }
            (Act::SoundboardMute, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                if self.context.soundboard_muted.contains(&user) {
                    self.context.soundboard_muted.remove(&user);
                } else {
                    self.context.soundboard_muted.insert(user);
                }
                self.soundboard_mute_changed(user);
            }
            (Act::DisableVideo, Target::User { user, .. } | Target::OverlayUser { user, .. }) => {
                let disabled = !super::call_menus::video_disabled(user);
                super::call_menus::set_video_disabled(user, disabled);
            }
            (
                Act::StageSpeak | Act::StageInvite | Act::StageLeave | Act::StageMoveToAudience,
                Target::User {
                    user,
                    guild: Some(guild),
                },
            ) => self.run_stage_user_act(act, guild, user),
            (Act::Correction(index), Target::Composer | Target::TextArea) => {
                let menu = self.context.composer.clone().unwrap_or_default();
                let Some(field) = self.context_field(target) else {
                    return;
                };
                if let (Some((range, word)), Some(correction)) =
                    (menu.word, menu.suggestions.get(usize::from(index)))
                {
                    let correction = correction.clone();
                    field.update(cx, |composer, cx| {
                        // The word must still stand where it was; else the occurrence nearest the caret is used.
                        let text = composer.text().to_owned();
                        let range = if text.get(range.clone()) == Some(word.as_str()) {
                            Some(range)
                        } else {
                            text.match_indices(word.as_str())
                                .map(|(at, _)| at..at + word.len())
                                .min_by_key(|found| {
                                    let caret = composer.collapsed_caret().unwrap_or(range.start);
                                    found.start.abs_diff(caret)
                                })
                        };
                        if let Some(range) = range {
                            composer.replace_range(range, &correction, cx);
                        }
                    });
                    window.focus(&gpui::Focusable::focus_handle(field.read(cx), cx), cx);
                }
            }
            (Act::AddToDictionary, Target::Composer | Target::TextArea) => {
                if let Some((_, word)) = self.context.composer.as_ref().and_then(|m| m.word.clone())
                {
                    spellcheck::learn_word(&word);
                    self.refresh_spelling(cx);
                }
            }
            (Act::RemoveFromDictionary, Target::Composer | Target::TextArea) => {
                if let Some(word) = self
                    .context
                    .composer
                    .as_ref()
                    .and_then(|m| m.learned.clone())
                {
                    spellcheck::unlearn_word(&word);
                    self.refresh_spelling(cx);
                }
            }
            (Act::SubmitButton, Target::Composer) => {
                self.toggle_pref("enable_send_button_outside_experiment", false);
            }
            (Act::Spellcheck, Target::Composer | Target::TextArea) => {
                spellcheck::toggle();
                self.refresh_spelling(cx);
            }
            (Act::SpellLanguages, Target::Composer | Target::TextArea) => {
                cx.open_url(SPELLCHECK_HELP)
            }
            (Act::AiFixGrammar, Target::Composer) => self.composer_fix_grammar(cx),
            (Act::AiTranslate, Target::Composer) => self.composer_translate(None, cx),
            (Act::AiTransforms, Target::Composer) => {}
            (Act::Cut, Target::Composer | Target::TextArea) => {
                if let Some(field) = self.context_field(target) {
                    field.update(cx, |field, cx| field.cut_selection(cx));
                }
            }
            (Act::Copy, Target::Composer | Target::TextArea) => {
                if let Some(field) = self.context_field(target) {
                    field.update(cx, |field, cx| field.copy_selection(cx));
                }
            }
            (Act::Paste, Target::Composer | Target::TextArea) => {
                // The browser's paste reaches the composer's own paste handler whichever way it was asked for, so a
                // picture or files on the clipboard attach from the menu as they do from Ctrl+V.
                let attached = target == Target::Composer
                    && cx
                        .read_from_clipboard()
                        .is_some_and(|item| self.paste_clipboard_item(&item, cx));
                if !attached && let Some(field) = self.context_field(target) {
                    field.update(cx, |field, cx| field.paste_clipboard(cx));
                }
            }
            // The caret of a muted target's row is gone: the row itself turns the mute off.
            (
                Act::Mute,
                Target::Guild(_)
                | Target::Channel(_)
                | Target::Category(_)
                | Target::Thread(_)
                | Target::Dm(_)
                | Target::OverlayDm(_)
                | Target::ModReportChannel(_)
                | Target::OverlayModReportChannel(_)
                | Target::OverlayVoiceChannel(_)
                | Target::OverlayChannel(_),
            ) => match target {
                Target::Guild(guild) => {
                    self.patch_guild_setting(guild, "muted", json!(false));
                    self.patch_guild_setting(
                        guild,
                        "mute_config",
                        json!({"selected_time_window": null, "end_time": null}),
                    );
                }
                // Unmute Thread (module 57907): the account's thread member setting, not a channel override.
                Target::Thread(id) => self.patch_thread_settings(id, json!({"muted": false})),
                Target::Channel(id)
                | Target::Category(id)
                | Target::ModReportChannel(id)
                | Target::OverlayModReportChannel(id)
                | Target::OverlayVoiceChannel(id)
                | Target::OverlayChannel(id) => {
                    if let Some(guild) = self.guild_of_channel(id) {
                        self.patch_channel_override(
                            guild,
                            id,
                            json!({"muted": false, "mute_config": null}),
                        );
                    }
                }
                Target::Dm(id) | Target::OverlayDm(id) => {
                    self.patch_channel_override(
                        0,
                        id,
                        json!({"muted": false, "mute_config": null}),
                    );
                }
                _ => {}
            },
            // Module 687340 (`5Qo0S6`): opens the channel in a new `ChannelTabsStore` tab and selects it.
            (Act::OpenInNewTab, Target::Channel(id)) => {
                let guild = self.guild_of_channel(id);
                self.channel_tabs.open_channel(guild, id);
                let mut auto_switch = true;
                if let Some(acc) = self.stores.current_user.as_ref().map(|u| u.id)
                    && super::plugin_hooks::channel_tabs::config().is_some()
                {
                    auto_switch = super::plugin_hooks::channel_tabs::open_channel_in_new_tab(
                        acc, guild, id, false,
                    );
                }
                if auto_switch {
                    if let Some(gid) = guild {
                        self.guild = Some(gid);
                    }
                    self.channel = Some(id);
                }
                cx.notify();
            }
            // Pinning also opts the channel in (`jA` of module 816662); unpinning only clears the pin.
            (Act::PinChannel, Target::Channel(id)) => {
                if let Some(guild) = self.guild_of_channel(id) {
                    let flags = self.stores.guild_settings.channel(guild, id).flags;
                    let flags = if flags & PINNED != 0 {
                        flags & !PINNED
                    } else {
                        flags | PINNED | OPT_IN_ENABLED
                    };
                    self.patch_channel_override(guild, id, json!({"flags": flags}));
                }
            }
            (
                Act::Favorite,
                Target::Channel(id)
                | Target::ModReportChannel(id)
                | Target::Thread(id)
                | Target::Dm(id),
            ) => {
                let kind = match target {
                    Target::Dm(_) => self
                        .stores
                        .private_channels
                        .iter()
                        .find(|known| known.id == id)
                        .map_or(1, |known| known.kind),
                    _ => self
                        .guild_of_channel(id)
                        .and_then(|guild| self.stores.guild(guild))
                        .and_then(|guild| guild.channels.iter().find(|known| known.id == id))
                        .map_or(0, |known| channel_type_number(known.kind)),
                };
                let mut favorites = self.stores.favorites();
                let changed = if favorites.is_favorite(id) {
                    favorites.remove_channel(id)
                } else {
                    favorites.add_channel(id, Some(kind))
                };
                if changed {
                    let patch = self.stores.write_favorites(&favorites);
                    super::actions::log_effect(
                        "Add to Favorites",
                        "PATCH /users/@me/settings-proto/1",
                        patch.len(),
                    );
                    if let Some(request) = super::rail_folders::guild_folders_request(&patch) {
                        let _ = self.requests.send(request);
                    }
                }
            }
            // "Go to Server" of a favourite: the channel in its own server, outside the Favorites view.
            (Act::GoToServer, Target::Channel(id)) => {
                if let Some(guild) = self.guild_of_channel(id) {
                    self.select(guild, Some(id));
                    self.request_images();
                    cx.notify();
                }
            }
            (Act::HideFavorites, Target::Favorites) => self.set_favorites_guild(false, cx),
            (Act::FavoritesSettings, Target::Favorites) => self.open_favorites_settings(cx),
            (
                Act::FavoritesNickname,
                Target::Channel(id)
                | Target::Category(id)
                | Target::Dm(id)
                | Target::FavoriteCategory(id),
            ) => self.open_favorite_nickname(id, window, cx),
            // A direct message is pinned by its own override on the "@me" settings (`xl` of module 816662).
            (Act::PinDm, Target::Dm(id)) => {
                if self.hovered_dm == Some(id) {
                    self.hovered_dm = None;
                }
                let flags = self.stores.guild_settings.channel(0, id).flags ^ PINNED;
                self.patch_channel_override(0, id, json!({"flags": flags}));
            }
            (Act::ClearStatus, Target::Channel(id)) => {
                self.clear_channel_status(id);
            }
            (Act::HideNames, Target::Channel(id)) => {
                let mut stored = crate::storage::get(HIDDEN_NAMES).unwrap_or_else(|| json!({}));
                if self.names_hidden(id) {
                    if let Some(map) = stored.as_object_mut() {
                        map.remove(&id.to_string());
                    }
                } else {
                    stored[id.to_string()] = json!(true);
                }
                crate::storage::set(HIDDEN_NAMES, stored);
            }
            // A pair that reaches here is a row built for a target it has no handler for; the debug assertion below
            // reports it.
            (act, target) => {
                debug_assert!(
                    status(act) != Status::Wired,
                    "context row {act:?} has no handler for {target:?}"
                );
            }
        }
    }

    /// Applies a person's volume and mute to the call's mixer, and remembers them for the menu.
    pub(super) fn set_user_mix(&mut self, user: Id, volume: f32, muted: bool) {
        // VolumeBooster on: up to its slider top. Off: as the pinned client, the voice engine stops at 2.
        let cap = super::plugin_hooks::user_volume_cap();
        let volume = cap.map_or(volume, |cap| volume.min(cap));
        let before = self.context.mix.get(&user).copied().unwrap_or((1., false));
        self.user_mix_changed(user, before, (volume, muted));
        if volume == 1. && !muted {
            self.context.mix.remove(&user);
        } else {
            self.context.mix.insert(user, (volume, muted));
        }
        if let Some(call) = &self.call {
            call.controls
                .set_user_mix(user, volume.min(cap.unwrap_or(2.)), muted);
        }
    }

    /// The store changed: the composer draws its underlines again (a learned word is gone from them at once).
    fn refresh_spelling(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |_, cx| cx.notify());
        if let Some(field) = self
            .context
            .text_area
            .as_ref()
            .and_then(|field| field.upgrade())
        {
            field.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// A forum post's usable tags (`OT` of module 691060) and the ones applied to it.
    fn post_tags(&self, thread: Id) -> Option<(Vec<dc_state::ForumTag>, Vec<Id>)> {
        let guild = self.guild_of_channel(thread)?;
        let known = self.stores.guild(guild)?;
        let post = known.threads.iter().find(|known| known.id == thread)?;
        let forum = known
            .channels
            .iter()
            .find(|channel| channel.id == post.parent_id)?;
        let manage = self.my_permission(guild, Some(forum), MANAGE_THREADS);
        Some((
            usable_tags(&forum.available_tags, manage)
                .into_iter()
                .cloned()
                .collect(),
            post.applied_tags.clone(),
        ))
    }

    /// `updateForumPostTags` (module 919577): an archived post is opened again first (`unarchiveThreadIfNecessary`),
    /// then `PATCH /channels/{post}` with the tags.
    fn update_post_tags(&mut self, thread: Id, tags: Vec<Id>) {
        let archived = self
            .thread_state(thread)
            .is_some_and(|(archived, _)| archived);
        let mut steps = std::collections::VecDeque::new();
        if archived {
            steps.push_back((thread, json!({"archived": false})));
        }
        steps.push_back((
            thread,
            json!({"applied_tags": tags.iter().map(Id::to_string).collect::<Vec<_>>()}),
        ));
        self.send_thread_chain(steps);
    }

    /// The field a composer or text area menu acts on.
    fn context_field(&self, target: Target) -> Option<gpui::Entity<crate::editor::Editor>> {
        match target {
            Target::TextArea => self.context.text_area.as_ref()?.upgrade(),
            _ => Some(self.composer.clone()),
        }
    }

    /// A right button release that landed on a text field other than the composer (whose menu its own handler opens):
    /// the text area menu of module 216603 on that field, with the field's misspelling under the pointer.
    pub(super) fn text_area_right_click(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = crate::editor::take_right_click(at).and_then(|field| field.upgrade())
        else {
            return;
        };
        if field == self.composer {
            return;
        }
        let click = field.update(cx, |field, cx| field.context_click(at, window, cx));
        let text = field.read(cx).text().to_owned();
        let enabled = spellcheck::is_enabled();
        let menu = ComposerMenu {
            learned: click
                .word
                .is_none()
                .then(|| spellcheck::find_learned_word_in(&text))
                .flatten(),
            word: click.word.clone().filter(|_| enabled),
            suggestions: Vec::new(),
            selection: !click.selected.is_empty(),
            enabled,
            send_button: false,
            ai: false,
            ai_busy: None,
        };
        self.context.text_area = Some(field.downgrade());
        let Some((_, word)) = menu.word.clone() else {
            self.context.composer = Some(menu);
            self.open_context_menu(Target::TextArea, at, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let suggestions = cx
                .background_executor()
                .spawn(async move {
                    spellcheck::ensure_languages();
                    spellcheck::service()
                        .suggest(&word)
                        .recv()
                        .ok()
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut menu = menu;
                menu.suggestions = suggestions;
                this.context.composer = Some(menu);
                this.open_context_menu(Target::TextArea, at, cx);
            });
        })
        .detach();
    }

    pub(super) fn dm_user(&self, channel: Id) -> Option<Id> {
        self.stores
            .private_channels
            .iter()
            .find(|known| known.id == channel)
            .and_then(|dm| self.stores.dm_recipient(dm))
            .map(|user| user.id)
    }

    pub(super) fn dm_channel_for_user(&self, user: Id) -> Option<Id> {
        self.stores
            .private_channels
            .iter()
            .find(|dm| dm.kind == 1 && dm.recipients == [user])
            .map(|dm| dm.id)
    }

    fn toggle_block(&mut self, user: Id, cx: &mut Context<Self>) {
        if self.stores.relationships.get(&user) == Some(&2) {
            self.unblock_user(user, cx);
        } else {
            self.remediation = Some((user, super::remediation::Remedy::Block));
            cx.notify();
        }
    }

    fn toggle_ignore(&mut self, user: Id, cx: &mut Context<Self>) {
        if self.stores.is_ignored(user) {
            self.unignore_user(user, cx);
        } else {
            self.remediation = Some((user, super::remediation::Remedy::Ignore));
            cx.notify();
        }
    }

    /// The rows of a submenu: mute durations, notification levels, roles, voice channels or servers.
    pub(super) fn context_sub_rows(&self, act: Act, target: Target) -> Vec<SubRow> {
        let plain = |label: &str, on: bool| SubRow {
            label: label.to_owned(),
            on,
            ..SubRow::default()
        };
        match act {
            // `command-suggestions` of module 194400: Slash Commands, checked by the account's setting.
            // `translate-{locale}`: every language the client has, disabled while a request is out.
            Act::AiTranslate => super::composer_ai::languages()
                .into_iter()
                .map(|(_, name)| SubRow {
                    label: name,
                    disabled: self.composer_ai.busy.is_some(),
                    ..SubRow::default()
                })
                .collect(),
            // `text-transform-{id}` then Manage.
            Act::AiTransforms => {
                let busy = match &self.composer_ai.busy {
                    Some(super::composer_ai::Busy::Transform(name)) => Some(name.clone()),
                    _ => None,
                };
                let mut rows: Vec<SubRow> = super::composer_ai::transforms()
                    .into_iter()
                    .map(|t| SubRow {
                        label: if busy.as_deref() == Some(t.name.as_str()) {
                            format!("Applying {}", t.name)
                        } else {
                            t.name
                        },
                        disabled: self.composer_ai.busy.is_some(),
                        ..SubRow::default()
                    })
                    .collect();
                rows.push(plain(dc_intl::tr("Manage"), false));
                rows
            }
            Act::Suggestions => vec![plain(
                dc_intl::tr("Slash Commands"),
                self.pref_on("show_command_suggestions", true),
            )],
            Act::Roles => match target {
                Target::User {
                    user,
                    guild: Some(guild),
                } => self.role_sub_rows(guild, user),
                _ => Vec::new(),
            },
            // Module 173500 for a person: the user commands of the loaded index, else "No Commands Available".
            Act::Apps => {
                let commands = self.user_commands();
                if commands.is_empty() {
                    vec![SubRow {
                        label: dc_intl::tr("No Commands Available").to_owned(),
                        disabled: true,
                        ..SubRow::default()
                    }]
                } else {
                    commands
                        .into_iter()
                        .map(|(command, _)| SubRow {
                            label: command["name"].as_str().unwrap_or_default().to_owned(),
                            ..SubRow::default()
                        })
                        .collect()
                }
            }
            Act::MoveMember => match target {
                Target::User {
                    user,
                    guild: Some(guild),
                } => self
                    .move_targets(guild, user)
                    .into_iter()
                    .filter_map(|id| {
                        let name = self
                            .stores
                            .guild(guild)?
                            .channels
                            .iter()
                            .find(|channel| channel.id == id)?
                            .name
                            .clone();
                        Some(SubRow {
                            label: name,
                            id,
                            ..SubRow::default()
                        })
                    })
                    .collect(),
                _ => Vec::new(),
            },
            Act::InviteToServer => self
                .invite_servers(match target {
                    Target::Dm(channel) => self.dm_user(channel),
                    Target::User { user, .. } | Target::OverlayUser { user, .. } => Some(user),
                    _ => None,
                })
                .into_iter()
                .map(|(id, name, _)| SubRow {
                    label: name,
                    id,
                    ..SubRow::default()
                })
                .collect(),
            Act::ServerSettings => match target {
                Target::Guild(guild) => self
                    .server_settings_submenu_pages(guild)
                    .into_iter()
                    .map(|(_, label)| plain(label, false))
                    .collect(),
                _ => Vec::new(),
            },
            Act::Mute => MUTE_FOR
                .iter()
                .map(|(_, label)| plain(dc_intl::tr(label), false))
                .collect(),
            // `EU` (module 37411) with the ticked one of 607508's `l`: a thread has three levels, no inherited one.
            Act::Notifications if matches!(target, Target::Thread(_)) => {
                let Target::Thread(id) = target else {
                    return Vec::new();
                };
                let current = self.thread_level_of(id);
                THREAD_LEVELS
                    .iter()
                    .map(|(flag, label)| SubRow {
                        radio: true,
                        ..plain(dc_intl::tr(label), current == *flag)
                    })
                    .collect()
            }
            Act::Notifications => {
                let channel = matches!(
                    target,
                    Target::Channel(_)
                        | Target::ModReportChannel(_)
                        | Target::Thread(_)
                        | Target::OverlayModReportChannel(_)
                        | Target::OverlayVoiceChannel(_)
                        | Target::OverlayChannel(_)
                );
                let current = match target {
                    Target::Channel(id)
                    | Target::ModReportChannel(id)
                    | Target::Thread(id)
                    | Target::OverlayModReportChannel(id)
                    | Target::OverlayVoiceChannel(id)
                    | Target::OverlayChannel(id) => self
                        .guild_of_channel(id)
                        .map_or(INHERIT, |guild| self.channel_level(guild, id)),
                    Target::Guild(guild) => self
                        .stores
                        .guild_settings
                        .guilds
                        .get(&guild)
                        .map_or(1, |settings| settings.message_notifications),
                    _ => INHERIT,
                };
                let mut rows = Vec::new();
                if let Target::Channel(id)
                | Target::ModReportChannel(id)
                | Target::OverlayModReportChannel(id)
                | Target::OverlayVoiceChannel(id)
                | Target::OverlayChannel(id) = target
                    && let Some((guild, parent)) = self.forum_like_channel_info(id)
                {
                    let enabled = self
                        .stores
                        .new_forum_threads_created(guild, id, parent);
                    rows.push(SubRow {
                        label: dc_intl::t("Rkgjph").to_owned(),
                        on: enabled,
                        checkbox: true,
                        divider_after: true,
                        ..SubRow::default()
                    });
                }
                let radio_start = rows.len();
                if channel {
                    // What "Use Category Default" would give: the category's level, else the server's.
                    let inherited = match target {
                        Target::Channel(id)
                        | Target::ModReportChannel(id)
                        | Target::Thread(id)
                        | Target::OverlayModReportChannel(id)
                        | Target::OverlayVoiceChannel(id)
                        | Target::OverlayChannel(id) => self.inherited_level_label(id),
                        _ => dc_intl::t!("n/bTaY"),
                    };
                    rows.push(SubRow {
                        sub: Some(inherited.to_owned()),
                        ..plain(dc_intl::tr("Use Category Default"), current == INHERIT)
                    });
                }
                rows.extend(
                    LEVELS
                        .iter()
                        .map(|(value, label)| plain(dc_intl::tr(label), current == *value)),
                );
                for row in &mut rows[radio_start..] {
                    row.radio = true;
                }
                rows
            }
            Act::MoveTo => self.move_rows(target),
            // Not in the pinned client: PinDMs' submenu (`plugin_hooks/pin_dms.rs`).
            Act::PluginPinDms => self.pin_dms_sub_rows(target),
            Act::PluginSilentTyping => self.silent_typing_sub_rows(),
            // Not in the pinned client: MessageLoggerEnhanced (`plugin_hooks/message_logger_enhanced.rs`).
            Act::PluginMessageLogger => self.message_logger_enhanced_sub_rows(target),
            Act::PluginFriendTags => self.friend_tags_sub_rows(target),
            Act::PluginVoiceTools => self.voice_tools_sub_rows(target),
            Act::PluginUnhideChatRoles => {
                if let Target::PluginChatRole { guild, user, .. } = target {
                    self.show_roles_unhide_sub_rows(guild, user)
                } else {
                    Vec::new()
                }
            }
            Act::PluginReplaceGoogleSearch => {
                if let Some(crate::plugins::replace_google_search::SearchMenuMode::Submenu(
                    engines,
                )) = super::plugin_hooks::replace_google_search::menu_mode()
                {
                    engines
                        .into_iter()
                        .map(|(name, _)| SubRow {
                            label: name,
                            ..SubRow::default()
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
            Act::PluginGcAddSub => {
                let url = self.gc_target_gif(target).map(|g| g.0);
                super::plugin_hooks::gif_collections::gif_collections_sub_entries(url.as_deref())
                    .into_iter()
                    .map(|(label, on)| SubRow {
                        label,
                        on,
                        ..SubRow::default()
                    })
                    .collect()
            }
            Act::EditTags => match target {
                Target::Thread(thread) => self
                    .post_tags(thread)
                    .map(|(tags, applied)| {
                        edit_tag_rows(&tags.iter().collect::<Vec<_>>(), &applied)
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// `(guild_id, parent_id)` when `channel` is a forum or media channel (`isForumLikeChannel`, module 288104).
    fn forum_like_channel_info(&self, channel: Id) -> Option<(Id, Option<Id>)> {
        let guild = self.guild_of_channel(channel)?;
        let found = self
            .stores
            .guild(guild)?
            .channels
            .iter()
            .find(|known| known.id == channel)?;
        found.kind.is_forum_like().then_some((guild, found.parent_id))
    }

    /// The level a channel gets from "Use Category Default": its category's own, else the server's.
    fn inherited_level_label(&self, channel: Id) -> &'static str {
        let Some(guild) = self.guild_of_channel(channel) else {
            return dc_intl::t!("n/bTaY");
        };
        let parent = self
            .stores
            .guild(guild)
            .and_then(|guild| guild.channels.iter().find(|known| known.id == channel))
            .and_then(|known| known.parent_id);
        match parent.map(|parent| self.channel_level(guild, parent)) {
            Some(own) if own != INHERIT => level_label(own),
            _ => self.guild_level_label(guild),
        }
    }

    /// Move to (module 906964): a server's First and Last in List; a channel's Category list and its First and Last in
    /// Category (First and Last in List for a category, or a channel outside any category).
    fn move_rows(&self, target: Target) -> Vec<SubRow> {
        let row = |label: &str, disabled: bool, caret: bool| SubRow {
            label: label.to_owned(),
            disabled,
            caret,
            ..SubRow::default()
        };
        match target {
            Target::Guild(guild) => match self.stores.folders.placement_disabled(guild) {
                Some((first, last)) => vec![
                    row(dc_intl::tr("First in List"), first, false),
                    row(dc_intl::tr("Last in List"), last, false),
                ],
                None => Vec::new(),
            },
            Target::Channel(id) | Target::Category(id) => {
                let Some(channels) = self
                    .guild_of_channel(id)
                    .and_then(|guild| self.stores.guild(guild))
                    .map(|guild| guild.channels.as_slice())
                else {
                    return Vec::new();
                };
                let Some(me) = channels.iter().find(|known| known.id == id) else {
                    return Vec::new();
                };
                let siblings = move_siblings(channels, me);
                let mut rows = Vec::new();
                if me.kind != ChannelKind::Category {
                    let list = move_destinations(channels, me);
                    if list.iter().any(|(_, _, disabled)| !disabled) && list.len() > 1 {
                        rows.push(row(dc_intl::tr("Category"), false, true));
                    }
                }
                if siblings.len() > 1 {
                    // "First in List" / "First in Category" (`IMqgs9`, `Q9TKt6`) and their Last.
                    let list = me.kind == ChannelKind::Category || me.parent_id.is_none();
                    rows.push(row(
                        dc_intl::t(if list { "IMqgs9" } else { "Q9TKt6" }),
                        siblings.first() == Some(&id),
                        false,
                    ));
                    rows.push(row(
                        dc_intl::t(if list { "8fQe3x" } else { "/Pkxmw" }),
                        siblings.last() == Some(&id),
                        false,
                    ));
                }
                rows
            }
            _ => Vec::new(),
        }
    }

    /// The list a channel's "Category" row opens: Uncategorized, then every category; the one it is in is disabled.
    fn category_rows(&self, target: Target) -> Vec<SubRow> {
        let Target::Channel(id) = target else {
            return Vec::new();
        };
        let Some(channels) = self
            .guild_of_channel(id)
            .and_then(|guild| self.stores.guild(guild))
            .map(|guild| guild.channels.as_slice())
        else {
            return Vec::new();
        };
        let Some(me) = channels.iter().find(|known| known.id == id) else {
            return Vec::new();
        };
        move_destinations(channels, me)
            .into_iter()
            .map(|(id, label, disabled)| SubRow {
                label,
                disabled,
                id,
                ..SubRow::default()
            })
            .collect()
    }

    /// Sends a channel's reorder: the changed positions (and the new category) to the server.
    fn send_channel_move(&mut self, channel: Id, parent: Option<Option<Id>>, first: bool) {
        let Some(guild) = self.guild_of_channel(channel) else {
            return;
        };
        let Some(channels) = self.stores.guild(guild).map(|guild| guild.channels.clone()) else {
            return;
        };
        let updates = plan_channel_move(&channels, channel, parent, first);
        if updates.is_empty() {
            return;
        }
        let body: Vec<serde_json::Value> = updates
            .into_iter()
            .map(|(id, parent, position)| match parent {
                Some(parent) => json!({"id": id.to_string(), "position": position,
                    "parent_id": parent.map(|parent| parent.to_string())}),
                None => json!({"id": id.to_string(), "position": position}),
            })
            .collect();
        super::actions::log_effect("Move to", "PATCH /guilds/{id}/channels", body.len());
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::PATCH,
            route: format!("/guilds/{guild}/channels"),
            body: Some(json!(body)),
        });
    }

    /// Servers we may create an invite in, with the channel to invite to (module 777933's invite list): a text
    /// channel we can see, in a server where we hold Create Invite.
    pub(super) fn invite_servers(&self, person: Option<Id>) -> Vec<(Id, String, Id)> {
        self.stores
            .guilds
            .iter()
            // Someone who is already in the server needs no invite to it.
            .filter(|guild| {
                person.is_none_or(|user| self.stores.members.get(guild.id, user).is_none())
            })
            .filter(|guild| self.my_permission(guild.id, None, permissions::CREATE_INSTANT_INVITE))
            .filter_map(|guild| {
                let channel = guild.channels.iter().find(|channel| {
                    channel.kind == ChannelKind::Text
                        && self.my_permission(
                            guild.id,
                            Some(channel),
                            permissions::CREATE_INSTANT_INVITE,
                        )
                })?;
                Some((guild.id, guild.name.clone(), channel.id))
            })
            .collect()
    }

    /// A destination of a channel's Move to > Category: the channel goes last in that category.
    fn run_category_move(&mut self, target: Target, index: usize) {
        let Target::Channel(id) = target else {
            return;
        };
        let Some(row) = self.category_rows(target).into_iter().nth(index) else {
            return;
        };
        if row.disabled {
            return;
        }
        let parent = (row.id != 0).then_some(row.id);
        self.send_channel_move(id, Some(parent), false);
    }

    pub(super) fn run_context_sub(
        &mut self,
        act: Act,
        target: Target,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let row = self.context_sub_rows(act, target).into_iter().nth(index);
        match act {
            // Not in the pinned client: PinDMs' submenu (`plugin_hooks/pin_dms.rs`).
            Act::PluginPinDms => {
                self.pin_dms_run_sub(target, index, cx);
            }
            // Not in the pinned client: SilentTyping's submenu (`plugin_hooks/silent_typing.rs`).
            Act::PluginSilentTyping => {
                self.silent_typing_menu_toggle(index);
                cx.notify();
            }
            // Not in the pinned client: MessageLoggerEnhanced (`plugin_hooks/message_logger_enhanced.rs`).
            Act::PluginMessageLogger => {
                self.message_logger_enhanced_run_sub(target, index, cx);
            }
            Act::PluginFriendTags => {
                self.friend_tags_toggle_index(target, index);
                cx.notify();
            }
            Act::PluginUnhideChatRoles => {
                if let Target::PluginChatRole { guild, user, .. } = target
                    && let Some((role_id, _)) = self
                        .show_roles_hidden_list(guild, user)
                        .into_iter()
                        .nth(index)
                {
                    super::plugin_hooks::show_roles_in_chat::toggle_excluded_role(role_id);
                    cx.notify();
                }
            }
            Act::PluginVoiceTools => self.voice_tools_run(target, index, cx),
            Act::PluginReplaceGoogleSearch => {
                if let Some(crate::plugins::replace_google_search::SearchMenuMode::Submenu(engines)) =
                    super::plugin_hooks::replace_google_search::menu_mode()
                    && let Some((_, url_prefix)) = engines.into_iter().nth(index)
                    && let Some(text) = self.context.text_selection_target.clone()
                {
                    cx.open_url(&crate::plugins::replace_google_search::search_url(
                        &url_prefix,
                        &text,
                    ));
                }
            }
            Act::PluginGcAddSub => {
                if let Some(gif) = self.gc_target_gif(target) {
                    self.gif_collections_run_sub(index, gif, cx);
                }
            }
            Act::EditTags => {
                if let (Some(row), Target::Thread(thread)) = (row, target)
                    && let Some((_, applied)) = self.post_tags(thread)
                    && let Some(next) = toggled_tags(&applied, row.id)
                {
                    self.update_post_tags(thread, next);
                }
                return;
            }
            Act::AiTranslate => {
                if let Some((code, name)) = super::composer_ai::languages().into_iter().nth(index) {
                    self.composer_translate(Some((code, name)), cx);
                }
            }
            Act::AiTransforms => {
                if index < super::composer_ai::transforms().len() {
                    self.composer_transform(index, cx);
                } else {
                    self.composer_ai.manage_open = true;
                    cx.notify();
                }
            }
            Act::ServerSettings => {
                if let Target::Guild(guild) = target
                    && let Some((page, _)) = self
                        .server_settings_submenu_pages(guild)
                        .into_iter()
                        .nth(index)
                {
                    match page {
                        // `transitionToGlobalDiscovery({tab: APPS})` (module 871638).
                        super::server_settings::Page::AppDirectory => {
                            self.open_discover(super::discover::Place::Apps, cx);
                        }
                        _ => self.open_server_settings_at(guild, page, cx),
                    }
                }
            }
            Act::Suggestions => {
                if row.is_some() {
                    self.toggle_pref("show_command_suggestions", true);
                }
            }
            Act::Roles => {
                let (
                    Some(row),
                    Target::User {
                        user,
                        guild: Some(guild),
                    },
                ) = (row, target)
                else {
                    return;
                };
                if row.plain || row.disabled {
                    return;
                }
                // Module 180798: the whole list goes back, with the role added or taken out.
                let mut roles: Vec<Id> = self
                    .stores
                    .members
                    .get(guild, user)
                    .map(|member| member.roles.clone())
                    .unwrap_or_default();
                if row.on {
                    roles.retain(|id| *id != row.id);
                } else {
                    roles.push(row.id);
                }
                let list: Vec<String> = roles.iter().map(ToString::to_string).collect();
                let _ = self.requests.send(super::member_actions::member_patch(
                    guild,
                    user,
                    "roles",
                    json!(list),
                ));
                return;
            }
            Act::MoveMember => {
                if let (
                    Some(row),
                    Target::User {
                        user,
                        guild: Some(guild),
                    },
                ) = (row, target)
                {
                    let _ = self.requests.send(super::member_actions::member_patch(
                        guild,
                        user,
                        "channel_id",
                        json!(row.id.to_string()),
                    ));
                }
                return;
            }
            Act::Apps => {
                if let (Some(_), Target::User { user, .. }) = (row, target)
                    && let Some((command, _)) = self.user_commands().into_iter().nth(index)
                {
                    self.run_user_command(&command, user);
                }
                return;
            }
            Act::MoveTo => {
                let Some(row) = row else {
                    return;
                };
                if row.disabled || row.caret {
                    return;
                }
                let first = ["IMqgs9", "Q9TKt6", "9qpRrY"]
                    .iter()
                    .any(|key| row.label == dc_intl::t(key));
                match target {
                    Target::Guild(guild) => self.move_guild(
                        guild,
                        if first {
                            dc_state::folders::Placement::First
                        } else {
                            dc_state::folders::Placement::Last
                        },
                        cx,
                    ),
                    Target::Channel(id) | Target::Category(id) => {
                        self.send_channel_move(id, None, first)
                    }
                    _ => {}
                }
                return;
            }
            Act::InviteToServer => {
                let user = match target {
                    Target::Dm(channel) => self.dm_user(channel),
                    Target::User { user, .. } | Target::OverlayUser { user, .. } => Some(user),
                    _ => None,
                };
                let (Some(row), Some(user)) = (row, user) else {
                    return;
                };
                self.send_server_invite(row.id, user);
                return;
            }
            _ => {}
        }
        match act {
            Act::Mute => {
                let seconds = MUTE_FOR[index].0;
                let end = (seconds > 0).then(|| {
                    (chrono::Utc::now() + chrono::Duration::seconds(seconds))
                        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                        .to_string()
                });
                let config = json!({"selected_time_window": if seconds > 0 { seconds } else { -1 }, "end_time": end});
                match target {
                    Target::Guild(guild) => {
                        self.patch_guild_setting(guild, "muted", json!(true));
                        self.patch_guild_setting(guild, "mute_config", config);
                    }
                    Target::Thread(id) => {
                        self.patch_thread_settings(id, Self::thread_mute_body(seconds));
                    }
                    Target::Channel(id)
                    | Target::Category(id)
                    | Target::OverlayModReportChannel(id)
                    | Target::OverlayVoiceChannel(id)
                    | Target::OverlayChannel(id) => {
                        if let Some(guild) = self.guild_of_channel(id) {
                            self.patch_channel_override(
                                guild,
                                id,
                                json!({"muted": true, "mute_config": config}),
                            );
                        }
                    }
                    Target::Dm(id) | Target::OverlayDm(id) => {
                        self.patch_channel_override(
                            0,
                            id,
                            json!({"muted": true, "mute_config": config}),
                        );
                    }
                    _ => {}
                }
            }
            Act::Notifications => match target {
                Target::Thread(id) => {
                    if let Some((flag, _)) = THREAD_LEVELS.get(index) {
                        self.patch_thread_settings(id, json!({"flags": flag}));
                    }
                }
                Target::Guild(guild) => {
                    let value = LEVELS[index].0;
                    self.patch_guild_setting(guild, "message_notifications", json!(value));
                }
                Target::Channel(id)
                | Target::Category(id)
                | Target::ModReportChannel(id)
                | Target::OverlayModReportChannel(id)
                | Target::OverlayVoiceChannel(id)
                | Target::OverlayChannel(id) => {
                    let channel = matches!(
                        target,
                        Target::Channel(_)
                            | Target::ModReportChannel(_)
                            | Target::OverlayModReportChannel(_)
                            | Target::OverlayVoiceChannel(_)
                            | Target::OverlayChannel(_)
                    );
                    let forum_info = channel
                        .then(|| self.forum_like_channel_info(id))
                        .flatten();
                    if let Some((guild, parent)) = forum_info
                        && index == 0
                    {
                        let enabled = self
                            .stores
                            .new_forum_threads_created(guild, id, parent);
                        let flags = dc_state::guild_settings::GuildSettingsStore::set_new_forum_threads_flags(
                            self.stores.guild_settings.channel(guild, id).flags,
                            !enabled,
                        );
                        self.patch_channel_override(guild, id, json!({"flags": flags}));
                        return;
                    }
                    let level_index = index - usize::from(forum_info.is_some());
                    let value = if channel && level_index == 0 {
                        INHERIT
                    } else {
                        LEVELS[level_index - usize::from(channel)].0
                    };
                    if let Some(guild) = self.guild_of_channel(id) {
                        self.patch_channel_override(
                            guild,
                            id,
                            json!({"message_notifications": value}),
                        );
                    }
                }
                _ => {}
            },
            _ => {}
        }
        let _ = cx;
    }

    pub(super) fn context_menu_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.context.open.as_ref()?;
        let target = open.target;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, entry) in open.items.iter().enumerate() {
            match entry {
                Entry::Separator => rows.push(
                    div()
                        .my(px(8.))
                        .h(px(1.))
                        .flex_none()
                        .bg(color("--border-subtle"))
                        .into_any_element(),
                ),
                Entry::Row(row) => rows.push(self.context_row(index, row, target, cx)),
                Entry::Heading(text) => rows.push(
                    div()
                        .h(px(HEADING_HEIGHT))
                        .flex_none()
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-muted"))
                        .child(*text)
                        .into_any_element(),
                ),
            }
        }
        let menu_priority = if open.hover_owner.is_some() { 210 } else { 100 };
        let menu_card = div()
            .parity_with_border("context-menu", 1.)
            .id("context-menu-generic")
            .when_some(menu_aria_label(target), |menu, label| {
                menu.aria_label(label)
            })
            .relative()
            .child(self.anchor_probe("context-menu-generic"))
            // Official `.menu_M3qk4j` computed `min-width: 144px` (`476662.132d13bdf8dde1b6.css`).
            .when(
                !matches!(target, Target::InventoryFeed | Target::AppDirectory(_)),
                |d| d.min_w(px(144.)),
            )
            .occlude()
            .rounded(px(8.))
            .bg(color("--background-surface-higher"))
            .border_1()
            .border_color(color(super::settings::client_theme::menu_border()))
            .shadow(vec![super::shadow_high()])
            .on_mouse_down_out(cx.listener(
                |this, event: &gpui::MouseDownEvent, _, cx| {
                    let in_sub = ["submenu", "submenu2"].iter().any(|key| {
                        this.tip_anchors
                            .borrow()
                            .get(*key)
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    });
                    if !in_sub
                        && this.press_outside(super::keyboard::Layer::ContextMenu, cx)
                        && event.button != gpui::MouseButton::Right
                    {
                        cx.stop_propagation();
                    }
                },
            ))
            // `flexible_M3qk4j`: the menu grows with its labels up to 320 wide.
            .max_w(px(320.))
            // A menu taller than the window stops 96px short of its height and scrolls (user-guild: 624 of 720).
            .max_h(px(
                (f32::from(window.viewport_size().height) - 96.).max(120.)
            ))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("context-menu-scroll")
                    .track_scroll(&self.menu_scroll)
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .children(rows.into_iter().map(|row| div().flex_none().child(row))),
            )
            .child(super::menu::menu_scrollbar(self.menu_scroll.clone()))
            // The activity popout's "..." menu is a portal of the popout: the pointer over it stays on the card. Last,
            // so no part of the menu hides it from the pointer.
            .when(matches!(target, Target::InventoryAuthor { .. }), |d| {
                d.child(self.inventory_child_probe(cx))
            });
        let menu_body = if let Some(owner) = open.hover_owner.clone() {
            self.hover_popout_region(owner, super::hover_popout::Region::Submenu, menu_card, cx)
                .into_any_element()
        } else {
            menu_card.into_any_element()
        };
        let menu = deferred(
            anchored()
                .anchor(match target {
                    Target::InventoryFeed | Target::AppDirectory(_) => gpui::Anchor::TopRight,
                    // `position: "top", align: "center"`: the menu's bottom centre sits on the point.
                    Target::SettingsFooterMore => gpui::Anchor::BottomCenter,
                    _ => gpui::Anchor::TopLeft,
                })
                .position(open.at)
                // member-menu/user-guild, self-guild: a menu that would pass the right edge opens to the left of the
                // pointer (right edge at the pointer); vertically it keeps 8px from the window.
                .flip_horizontal_snap_with_margin(px(8.))
                .child(menu_body),
        )
        .with_priority(menu_priority)
        .into_any_element();
        let sub = open.sub.and_then(|(act, row)| {
            if act == Act::Apps
                && let Target::User { user, guild } = target
            {
                return Some(self.apps_user_submenu(user, guild, row, window, cx));
            }
            let labels = self.context_sub_rows(act, target);
            if labels.is_empty() {
                return None;
            }
            // A radio list is the text plus the 22px radio, 7px apart, with 17px and 15px of padding (the notification
            // submenus: 190 for 129 of text).
            let radio_list = labels.iter().any(|sub| sub.radio);
            let widest_label = labels
                .iter()
                .filter(|sub| sub.dot.is_none())
                .map(|sub| label_width(window, &sub.label))
                .fold(0., f32::max);
            let rows: Vec<(AnyElement, f32)> = labels
                .into_iter()
                .enumerate()
                .flat_map(|(index, sub)| {
                    let SubRow {
                        label,
                        on,
                        disabled,
                        plain,
                        dot,
                        sub: second,
                        radio,
                        caret,
                        checkbox,
                        divider_after,
                        emoji_id,
                        emoji_name,
                        ..
                    } = sub;
                    let separator = || {
                        (
                            div()
                                .my(px(8.))
                                .h(px(1.))
                                .flex_none()
                                .bg(color("--border-subtle"))
                                .into_any_element(),
                            17.,
                        )
                    };
                    // A role's row, or a forum tag's (Edit Tags): the check box at the end.
                    let role = dot.is_some() || checkbox;
                    if radio || caret {
                        let height = if second.is_some() { 52. } else { 36. };
                        let mut item = div()
                            .id(SharedString::from(format!("context-sub-{index}")))
                            .relative()
                            .h(px(height))
                            .py(px(8.))
                            .pl(px(8.))
                            .pr(px(6.))
                            .rounded(px(2.))
                            .cursor_pointer()
                            .hover(|style| {
                                style
                                    .bg(color("--interactive-background-hover"))
                                    .rounded(px(4.))
                            })
                            .flex()
                            .items_center()
                            .opacity(if disabled { 0.5 } else { 1. })
                            .child(self.anchor_probe(format!("context-sub-{index}")))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(18.))
                                            .font_weight(FontWeight(500.))
                                            .truncate()
                                            .text_color(color("--text-strong"))
                                            .child(label),
                                    )
                                    .children(second.map(|text| {
                                        div()
                                            .mt(px(2.))
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .text_color(color("--text-muted"))
                                            .child(text)
                                    })),
                            );
                        if radio {
                            item = item.child(
                                div()
                                    .ml(px(7.))
                                    .flex_none()
                                    .size(px(22.))
                                    .rounded_full()
                                    .border_2()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_color(if on {
                                        color("--control-brand-foreground")
                                    } else {
                                        color("--checkbox-border-default")
                                    })
                                    .bg(if on {
                                        color("--control-brand-foreground")
                                    } else {
                                        color("--checkbox-background-default")
                                    })
                                    .when(on, |d| {
                                        d.child(div().size(px(8.)).rounded_full().bg(gpui::white()))
                                    }),
                            );
                        }
                        if caret {
                            item = item.child(div().ml(px(10.)).child(icon(
                                "menu_caret",
                                18.,
                                "--interactive-text-default",
                            )));
                            let probe = format!("context-sub-{index}");
                            item = item.on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                                if !*inside {
                                    return;
                                }
                                let bounds = this.tip_anchors.borrow().get(probe.as_str()).copied();
                                if let Some(open) = this.context.open.as_mut() {
                                    open.nested = if disabled {
                                        None
                                    } else {
                                        bounds.map(|bounds| (index, bounds))
                                    };
                                }
                                cx.notify();
                            }));
                        }
                        if !plain && !disabled && !caret {
                            item = item.on_click(cx.listener(move |this, _, _, cx| {
                                this.run_context_sub(act, target, index, cx);
                                this.close_context_menu(cx);
                            }));
                        }
                        let mut out = vec![(item.into_any_element(), height)];
                        if divider_after {
                            out.push(separator());
                        }
                        return out;
                    }
                    let height = if role { 36. } else { 34. };
                    let leading = match dot {
                        Some(rgb) => Some(
                            div()
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(12.))
                                        .rounded_full()
                                        .bg(gpui::rgb(if rgb == 0 { 0x99_aab5 } else { rgb })),
                                )
                                .into_any_element(),
                        ),
                        None if checkbox => {
                            if let Some(eid) = emoji_id {
                                let key = format!("custom:{eid}");
                                let url =
                                    format!("https://cdn.discordapp.com/emojis/{eid}.webp?size=48");
                                let pic = self.images.get(&key).cloned();
                                if pic.is_none() {
                                    self.images.want(key, url);
                                }
                                pic.map(|picture| {
                                    div()
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(img(picture).size(px(16.)).rounded(px(2.)))
                                        .into_any_element()
                                })
                            } else {
                                emoji_name.filter(|em| !em.is_empty()).map(|em| {
                                    let pic = dc_tokens::emoji_file(&em).and_then(|file| {
                                        let key = format!("emoji:{em}");
                                        let url = format!(
                                            "{}/assets/{file}",
                                            dc_proto::pin::WEBAPP_ORIGIN
                                        );
                                        let cached = self.images.get(&key).cloned();
                                        if cached.is_none() {
                                            self.images.want(key, url);
                                        }
                                        cached
                                    });
                                    div()
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(match pic {
                                            Some(picture) => {
                                                img(picture).size(px(16.)).into_any_element()
                                            }
                                            None => div()
                                                .text_size(px(14.))
                                                .line_height(px(16.))
                                                .child(em)
                                                .into_any_element(),
                                        })
                                        .into_any_element()
                                })
                            }
                        }
                        None => on
                            .then(|| icon("checkbox_check", 16., "--text-link").into_any_element()),
                    };
                    let mut item = self
                        .submenu_item(
                            SharedString::from(format!("context-sub-{index}")),
                            leading,
                            label,
                            height,
                        )
                        .opacity(if disabled { 0.5 } else { 1. });
                    if role {
                        // The role's check box (module 180798): brand and checked, or a faint empty square.
                        item = item.child(div().flex_1()).child(
                            div()
                                .size(px(20.))
                                .rounded(px(4.))
                                .border_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_color(if on {
                                    color("--checkbox-border-selected-default")
                                } else {
                                    color("--checkbox-border-default")
                                })
                                .bg(if on {
                                    color("--checkbox-background-selected-default")
                                } else {
                                    color("--checkbox-background-default")
                                })
                                .when(on, |d| d.child(icon("checkbox_check", 16., "--white"))),
                        );
                    }
                    if act == Act::MoveTo {
                        item = item.on_hover(cx.listener(|this, inside: &bool, _, cx| {
                            if *inside {
                                if let Some(open) = this.context.open.as_mut() {
                                    open.nested = None;
                                }
                                cx.notify();
                            }
                        }));
                    }
                    if !plain && !disabled {
                        item = item.on_click(cx.listener(move |this, _, _, cx| {
                            this.run_context_sub(act, target, index, cx);
                            this.close_context_menu(cx);
                        }));
                    }
                    let mut out = vec![(item.into_any_element(), height)];
                    if divider_after {
                        out.push(separator());
                    }
                    out
                })
                .collect();
            // 14px medium labels with 16px of padding either side and the 1px border (invite-sub: 212 for 179 of text).
            let widest = widest_label.max(0.);
            let width = if radio_list {
                widest + 61.
            } else {
                widest + 34.
            };
            // `submenu_M3qk4j`: 188 to 320 wide.
            Some(self.submenu_frame_wide(rows, row, window, width.clamp(188., 320.)))
        });
        let nested = open.nested.and_then(|(_, row)| {
            if open.sub.map(|(act, _)| act) != Some(Act::MoveTo) {
                return None;
            }
            let labels = self.category_rows(target);
            if labels.is_empty() {
                return None;
            }
            let widest = labels
                .iter()
                .map(|sub| label_width(window, &sub.label))
                .fold(0., f32::max);
            let width = (widest + 34.).clamp(188., 320.);
            let rows: Vec<AnyElement> = labels
                .into_iter()
                .enumerate()
                .map(|(index, sub)| {
                    let disabled = sub.disabled;
                    let mut item = self
                        .submenu_item(
                            SharedString::from(format!("context-nested-{index}")),
                            None,
                            sub.label,
                            34.,
                        )
                        .opacity(if disabled { 0.5 } else { 1. });
                    if !disabled {
                        item = item.on_click(cx.listener(move |this, _, _, cx| {
                            this.run_category_move(target, index);
                            this.close_context_menu(cx);
                        }));
                    }
                    item.into_any_element()
                })
                .collect();
            let height = 2. + 16. + 34. * rows.len() as f32;
            let viewport = window.viewport_size();
            let left = if f32::from(row.right()) + 4. + width <= f32::from(viewport.width) - 8. {
                f32::from(row.right()) + 4.
            } else {
                f32::from(row.left()) - 4. - width
            };
            let top = (f32::from(row.top()) - 9.)
                .min(f32::from(viewport.height) - 8. - height)
                .max(8.);
            Some(
                deferred(
                    div()
                        .id("submenu2")
                        .child(self.anchor_probe("submenu2"))
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color(super::settings::client_theme::menu_border()))
                        .bg(color("--background-surface-higher"))
                        .shadow(vec![super::shadow_high()])
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .with_priority(menu_priority + 1)
                .into_any_element(),
            )
        });
        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .child(self.menu_backdrop(cx))
                .child(menu)
                .children(sub)
                .children(nested)
                .into_any_element(),
        )
    }

    /// User Volume: shared `58px` menu slider (`0..=200%` perceptual curve) with live `%` thumb bubble.
    fn volume_row(&self, row: &Row, target: Target, cx: &mut Context<Self>) -> AnyElement {
        let user = match target {
            Target::User { user, .. } | Target::OverlayUser { user, .. } => user,
            Target::Dm(channel) => match self.dm_user(channel) {
                Some(user) => user,
                None => return div().into_any_element(),
            },
            _ => return div().into_any_element(),
        };
        let factor = self.context.mix.get(&user).map_or(1., |mix| mix.0);
        // 200, or more with the VolumeBooster plugin.
        let top = super::plugin_hooks::user_volume_max();
        let value = super::menu_slider::amplitude_to_perceptual(factor, top);
        self.menu_slider_row(
            super::menu_slider::MenuSliderConfig {
                id: format!("context-volume-{user}").into(),
                label: row.label.clone(),
                min: 0,
                max: top,
                value,
                palette: super::menu_slider::ThemePalette::Default,
                format: super::menu_slider::percent_format(),
                on_change: std::rc::Rc::new(move |this, pct, cx| {
                    let amp = super::menu_slider::perceptual_to_amplitude(pct, top);
                    let muted = this.context.mix.get(&user).is_some_and(|mix| mix.1);
                    this.set_user_mix(user, amp, muted);
                    cx.notify();
                }),
            },
            cx,
        )
    }

    fn context_row(
        &self,
        index: usize,
        row: &Row,
        target: Target,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if row.act == Act::Volume {
            return self.volume_row(row, target, cx);
        }
        if let Some(side) = match row.act {
            Act::InputVolume => Some(super::audio_menu::Side::Input),
            Act::OutputVolume => Some(super::audio_menu::Side::Output),
            _ => None,
        } {
            return self.rtc_volume_row(row, side, cx);
        }
        let act = row.act;
        let danger = row.danger;
        let disabled = row.disabled;
        let key = format!("context-row-{index}");
        let probe = key.clone();
        let hover_key = key.clone();
        let tint = if danger {
            color("--text-feedback-critical")
        } else if disabled {
            color("--text-muted")
        } else {
            color("--text-strong")
        };
        let has_sub = row.caret;
        let is_check = row.check.is_some();
        let is_radio = row.radio;
        let label = gpui::StyledText::new(row.label.clone()).with_highlights(
            (act == Act::Mute && matches!(target, Target::Dm(_) | Target::OverlayDm(_)))
                .then(|| row.label.find('@'))
                .flatten()
                .map(|start| {
                    (
                        start..row.label.len(),
                        gpui::HighlightStyle {
                            font_weight: Some(FontWeight(600.)),
                            ..Default::default()
                        },
                    )
                }),
        );
        let row_group = SharedString::from(format!("ctx-row-{index}"));
        let icon_hover_color = if danger {
            color("--white")
        } else {
            color("--interactive-text-active")
        };
        self.menu_stop(
            div()
                .id(SharedString::from(key.clone()))
                .group(row_group.clone()),
            &key,
            if danger {
                color("--background-feedback-mod-critical")
            } else {
                color("--interactive-background-hover")
            },
            cx,
        )
        .relative()
        .when(act == Act::ViewAllActivity, |this| {
            this.parity("activity-menu-row")
        })
        .child(self.anchor_probe(probe))
        // `labelContainer_M3qk4j` has a min-height: a wrapped second line grows the row.
        .min_h(px(row.height()))
        .flex_none()
        .p(px(8.))
        .rounded(px(2.))
        .flex()
        .items_center()
        .when(!disabled, |this| {
            this.cursor_pointer().hover(move |style| {
                style
                    .bg(if danger {
                        color("--background-feedback-mod-critical")
                    } else {
                        color("--interactive-background-hover")
                    })
                    .rounded(px(4.))
            })
        })
        .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
            if !*inside {
                return;
            }
            let bounds = this.tip_anchors.borrow().get(hover_key.as_str()).copied();
            if let Some(open) = this.context.open.as_mut() {
                let next = if has_sub {
                    bounds.map(|bounds| (act, bounds))
                } else {
                    None
                };
                if next.map(|(act, _)| act) != open.sub.map(|(act, _)| act) {
                    open.nested = None;
                }
                open.sub = next;
            }
            cx.notify();
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            if disabled {
                return;
            }
            if has_sub {
                // Phoenix `871638`: "Server Settings" has both a submenu (`children`) and a direct click `action`
                // that opens Server Settings immediately.
                if matches!(act, Act::ServerSettings) && matches!(target, Target::Guild(_)) {
                    this.close_context_menu(cx);
                    this.run_context(act, target, window, cx);
                    cx.notify();
                    return;
                }
                // A click opens the submenu, as the hover does.
                let bounds = this
                    .tip_anchors
                    .borrow()
                    .get(format!("context-row-{index}").as_str())
                    .copied();
                if let (Some(open), Some(bounds)) = (this.context.open.as_mut(), bounds) {
                    open.sub = Some((act, bounds));
                }
                if matches!(act, Act::Notifications) && matches!(target, Target::Guild(_)) {
                    // The server's levels live on its own modal too; the submenu is the quick path.
                }
                cx.notify();
                return;
            }
            if !is_check {
                this.close_context_menu(cx);
            } else if is_radio {
                // A radio item stays open and its group follows the pick.
                if let Some(open) = this.context.open.as_mut() {
                    for (at, entry) in open.items.iter_mut().enumerate() {
                        if let Entry::Row(entry) = entry
                            && entry.radio
                        {
                            entry.check = Some(at == index);
                        }
                    }
                }
            } else if let Some(open) = this.context.open.as_mut()
                && let Some(Entry::Row(entry)) = open.items.get_mut(index)
                && let Some(checked) = entry.check.as_mut()
            {
                *checked = !*checked;
            }
            this.run_context(act, target, window, cx);
            cx.notify();
        }))
        .children(
            row.status_dot
                .map(|on| div().mr(px(8.)).child(status_dot(on, tint.into()))),
        )
        .children(row.role_dot.map(|color| {
            // `roleDotAccessory_M3qk4j` around `roleCircle_7RsUnm` (12px, `margin: 0 4px`).
            div()
                .mr(px(8.))
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        .bg(gpui::rgb(if color == 0 { 0x99aab5 } else { color })),
                )
        }))
        .children(row.icon.map(|name| {
            let group = row_group.clone();
            div().mr(px(8.)).child(
                icon(
                    name,
                    // `iconContainerLeft_M3qk4j`: 20px in every captured menu (menus2/dm-row, channel-row,
                    // favorites-rail-menu, guild-header-dropdown), then an 8px gap to the label.
                    20.,
                    // A danger row's icon takes the row's critical colour (frame menus2/favorites-rail-menu).
                    if danger {
                        "--text-feedback-critical"
                    } else {
                        "--interactive-text-default"
                    },
                )
                .when(!disabled, |svg| {
                    svg.group_hover(group, move |style| style.text_color(icon_hover_color))
                }),
            )
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .when(act == Act::ViewAllActivity, |this| {
                            this.parity("activity-menu-label")
                        })
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(tint)
                        // `label_M3qk4j`: one line, cut with an ellipsis; `subtext_M3qk4j` wraps.
                        .truncate()
                        .child(label),
                )
                .children(row.sub.clone().map(|sub| {
                    div()
                        .mt(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(400.))
                        .text_color(color("--text-muted"))
                        .child(sub)
                })),
        )
        .children(row.shortcut.map(|keys| {
            div()
                .ml(px(8.))
                .flex_none()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(tint)
                .child(keys)
        }))
        .children(row.check.filter(|_| !row.radio).map(menu_check_box))
        .children(
            row.check
                .filter(|_| row.radio)
                .map(|on| div().ml(px(8.)).child(super::create_channel::radio(on))),
        )
        .children(
            row.status_dot
                .map(|on| div().ml(px(8.)).child(status_dot(on, tint.into()))),
        )
        .children(row.trailing.filter(|_| !row.caret).map(|name| {
            let group = row_group.clone();
            div().ml(px(8.)).child(
                icon(name, 20., "--interactive-text-default").when(!disabled, |svg| {
                    svg.group_hover(group, move |style| style.text_color(icon_hover_color))
                }),
            )
        }))
        .when(row.caret, |this| {
            let group = row_group.clone();
            this.child(div().ml(px(8.)).child(
                icon("menu_caret", 20., "--text-muted").when(!disabled, |svg| {
                    svg.group_hover(group, |style| style.text_color(color("--white")))
                }),
            ))
        })
        .into_any_element()
    }
}

/// A menu row's check box. An 8px gap between the label and the box in every captured menu (menus2/guild-icon:
/// "Hide Muted Channels" ends 8px before the box, the menu is 192 wide).
pub(super) fn menu_check_box(on: bool) -> gpui::Div {
    div()
        .ml(px(8.))
        .size(px(20.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        // The same tokens as the role check box; the golden's ticked box is rgb(88, 101, 242) and its empty box
        // rgb(37, 37, 41) inside (voice-user-menu/self-menu).
        .border_color(if on {
            color("--checkbox-border-selected-default")
        } else {
            color("--checkbox-border-default")
        })
        .bg(if on {
            color("--checkbox-background-selected-default")
        } else {
            color("--checkbox-background-default")
        })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |this| {
            this.child(icon("checkbox_check", 16., "--white"))
        })
}

/// Module 654255 / 641290 (`game-context`): Game Profile (`f7aVGn`), Mention (`P8tvKG`), Copy Game ID (`SHQGPj`).
pub(super) fn game_mention_items(developer: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    group(
        &mut out,
        vec![
            Row::new(Act::ViewGameProfile, dc_intl::t("f7aVGn")),
            Row::new(Act::Mention, dc_intl::t("P8tvKG")),
        ],
    );
    if developer {
        group(
            &mut out,
            vec![Row::new(Act::CopyId, dc_intl::t("SHQGPj")).icon("menu_id")],
        );
    }
    tidy(out)
}

impl super::Root {
    fn with_target_plugin_rows(&self, mut items: Vec<Entry>, target: Target) -> Vec<Entry> {
        match target {
            Target::PickerSound => {
                if super::plugin_hooks::exit_sounds::active_sound().is_some()
                    || (!crate::plugins::bypassed() && crate::plugin_on!("ExitSounds"))
                {
                    items.push(Entry::Separator);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSetExitSound,
                        "Set as global exit sound",
                    )));
                }
            }
            Target::User { user, .. } => {
                let rdb = super::plugin_hooks::review_db::config().is_some();
                let sc = super::plugin_hooks::sidebar_chat::on()
                    && self
                        .stores
                        .current_user
                        .as_ref()
                        .is_none_or(|me| me.id != user);
                if rdb || sc {
                    items.push(Entry::Separator);
                }
                if rdb {
                    items.push(Entry::Row(Row::new(Act::PluginViewReviews, "View Reviews")));
                }
                if sc {
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatOpen,
                        "Open Sidebar Chat",
                    )));
                    let existing_dm = self
                        .stores
                        .private_channels
                        .iter()
                        .find(|dm| dm.recipients == [user])
                        .map(|dm| dm.id);
                    let open =
                        existing_dm.is_some_and(super::plugin_hooks::sidebar_chat::has_popout_open);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatPopout,
                        if open {
                            "Close Popout Chat"
                        } else {
                            "Popout Chat"
                        },
                    )));
                }
            }
            Target::Dm(id) => {
                let rdb_on = super::plugin_hooks::review_db::config().is_some();
                let unghost = self.is_dm_ghosted_here(id);
                let sc_on = super::plugin_hooks::sidebar_chat::on();
                if unghost || rdb_on || sc_on {
                    items.push(Entry::Separator);
                }
                if unghost {
                    items.push(Entry::Row(Row::new(
                        Act::PluginUnghostDm,
                        "Mark as Not Ghosted",
                    )));
                }
                if rdb_on {
                    items.push(Entry::Row(Row::new(Act::PluginViewReviews, "View Reviews")));
                }
                if sc_on {
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatOpen,
                        "Open Sidebar Chat",
                    )));
                    let open = super::plugin_hooks::sidebar_chat::has_popout_open(id);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatPopout,
                        if open {
                            "Close Popout Chat"
                        } else {
                            "Popout Chat"
                        },
                    )));
                }
            }
            Target::Guild(_) => {
                let dump_on = super::plugin_hooks::guild_picker_dumper::on();
                let wl_on = super::plugin_hooks::whitelisted_emojis::on();
                let rdb_on = super::plugin_hooks::review_db::config().is_some();
                if dump_on || wl_on || rdb_on {
                    items.push(Entry::Separator);
                }
                if dump_on {
                    items.push(Entry::Row(Row::new(
                        Act::PluginDumpGuildEmojis,
                        "Download Emojis",
                    )));
                    items.push(Entry::Row(Row::new(
                        Act::PluginDumpGuildStickers,
                        "Download Stickers",
                    )));
                }
                if wl_on {
                    items.push(Entry::Row(Row::new(
                        Act::PluginWhitelistGuildEmojis,
                        "Whitelist Server Emojis",
                    )));
                }
                if rdb_on {
                    items.push(Entry::Row(Row::new(Act::PluginViewReviews, "View Reviews")));
                }
            }
            Target::PickerEmoji => {
                if super::plugin_hooks::whitelisted_emojis::on()
                    && let Some(item) = self.context.picker_emoji.as_ref()
                {
                    let entry =
                        super::plugin_hooks::whitelisted_emojis::entry_for_picker_item(item);
                    let label =
                        if super::plugin_hooks::whitelisted_emojis::is_whitelisted(&entry.id) {
                            "Remove from Emoji Whitelist"
                        } else {
                            "Whitelist Emoji"
                        };
                    items.push(Entry::Separator);
                    items.push(Entry::Row(Row::new(Act::PluginToggleWhitelistEmoji, label)));
                }
            }
            Target::Channel(id) => {
                let is_voice = self
                    .stores
                    .guilds
                    .iter()
                    .flat_map(|g| &g.channels)
                    .find(|c| c.id == id)
                    .is_some_and(|c| {
                        matches!(
                            c.kind,
                            dc_state::ChannelKind::Voice | dc_state::ChannelKind::Other(13)
                        )
                    });
                let vcl = is_voice && super::plugin_hooks::voice_channel_log::on();
                let ct = super::plugin_hooks::channel_tabs::config().is_some();
                let sc = super::plugin_hooks::sidebar_chat::on();
                if vcl || ct || sc {
                    items.push(Entry::Separator);
                }
                if vcl {
                    items.push(Entry::Row(Row::new(
                        Act::PluginVoiceChannelLog,
                        "View Voice Channel Logs",
                    )));
                }
                if ct {
                    items.push(Entry::Row(Row::new(
                        Act::PluginBookmarkChannel,
                        "Open in Tab",
                    )));
                }
                if sc {
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatOpen,
                        "Open Sidebar Chat",
                    )));
                    let open = super::plugin_hooks::sidebar_chat::has_popout_open(id);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatPopout,
                        if open {
                            "Close Popout Chat"
                        } else {
                            "Popout Chat"
                        },
                    )));
                }
            }
            Target::Thread(id) => {
                if super::plugin_hooks::sidebar_chat::on() {
                    items.push(Entry::Separator);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatOpen,
                        "Open Sidebar Chat",
                    )));
                    let open = super::plugin_hooks::sidebar_chat::has_popout_open(id);
                    items.push(Entry::Row(Row::new(
                        Act::PluginSidebarChatPopout,
                        if open {
                            "Close Popout Chat"
                        } else {
                            "Popout Chat"
                        },
                    )));
                }
            }
            Target::Image => {
                let mut added_sep = false;
                if super::plugin_hooks::remix_revived::on() {
                    items.push(Entry::Separator);
                    added_sep = true;
                    items.push(Entry::Row(Row::new(Act::PluginRemixImage, "Remix")));
                }
                if super::plugin_hooks::file_upload::on() && self.context.image_target.is_some() {
                    if !added_sep {
                        items.push(Entry::Separator);
                    }
                    items.push(Entry::Row(Row::new(
                        Act::PluginFileUpload,
                        "Re-Upload File",
                    )));
                }
            }
            Target::AttachmentLink => {
                let mut added_sep = false;
                if super::plugin_hooks::favorite_anything::on()
                    && let Some((url, _)) = self.context.attachment_link.as_ref()
                {
                    let label = if crate::plugins::favorite_anything::is_favorited(url) {
                        "Unfavorite File"
                    } else {
                        "Favorite File"
                    };
                    items.push(Entry::Separator);
                    added_sep = true;
                    items.push(Entry::Row(Row::new(Act::PluginFavoriteFile, label)));
                }
                if super::plugin_hooks::file_upload::on() && self.context.attachment_link.is_some()
                {
                    if !added_sep {
                        items.push(Entry::Separator);
                    }
                    items.push(Entry::Row(Row::new(
                        Act::PluginFileUpload,
                        "Re-Upload File",
                    )));
                }
            }
            _ => {}
        }
        tidy(items)
    }
}

/// Resolves a context-menu user target across `stores.users`, guild `stores.members`, and `current_user`.
/// Voice rows (`allow_placeholder`) still open with a minimal placeholder `User` so right-clicking a visible
/// voice participant never silently drops while op 8 fetches their full record.
fn resolve_context_user(
    stores: &dc_state::Stores,
    user: Id,
    guild: Option<Id>,
    allow_placeholder: bool,
) -> Option<dc_state::User> {
    stores
        .users
        .get(&user)
        .cloned()
        .or_else(|| {
            guild
                .filter(|&g| g != 0)
                .and_then(|g| stores.members.get(g, user))
                .map(|member| member.user.clone())
        })
        .or_else(|| stores.current_user.clone().filter(|me| me.id == user))
        .or_else(|| {
            allow_placeholder.then(|| dc_state::User {
                id: user,
                ..Default::default()
            })
        })
}

#[cfg(test)]
mod tests {

    use super::Act;

    #[test]
    fn act_list_is_complete() {
        let mut seen = vec![false; Act::ALL.len()];
        for act in Act::ALL {
            let slot = &mut seen[act.ordinal()];
            assert!(!*slot, "{act:?} listed twice");
            *slot = true;
        }
        assert!(seen.iter().all(|seen| *seen));
    }

    use super::*;

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Row(row) => row.label.clone(),
                Entry::Separator => "-".to_owned(),
                Entry::Heading(text) => format!("# {text}"),
            })
            .collect()
    }

    #[test]
    fn audit_channel_menu_follows_module_194195() {
        assert_eq!(
            labels(&audit_channel_items(false, true, true)),
            ["Edit Channel", "Jump to Channel", "-", "Copy Channel ID"]
        );
        assert_eq!(
            labels(&audit_channel_items(true, true, false)),
            ["Edit Category"]
        );
        assert_eq!(
            labels(&audit_channel_items(false, false, false)),
            ["Jump to Channel"]
        );
    }

    #[test]
    fn picker_sticker_menu_follows_module_233503() {
        assert_eq!(
            labels(&picker_sticker_items(Some(true), false)),
            ["Unfavorite Sticker"]
        );
        assert_eq!(
            labels(&picker_sticker_items(Some(false), true)),
            [
                "Favorite Sticker",
                "Copy Sticker ID",
                "Copy Sticker Image Link"
            ]
        );
        assert!(picker_sticker_items(None, false).is_empty());
    }

    /// Modules 740024 and 960015, and the names of 949488's, 740024's and 960015's menus.
    #[test]
    fn link_options_and_forum_tag_menus_and_their_names() {
        assert_eq!(
            labels(&attachment_link_items()),
            ["Copy Media Link", "Copy Text"]
        );
        assert_eq!(labels(&forum_tag_items()), ["Copy Tag ID"]);
        // Modules 646938 and 50268: a profile role chip's developer menu.
        assert_eq!(labels(&role_chip_items()), ["Copy Role ID"]);
        assert_eq!(menu_aria_label(Target::RoleChip(1)), Some("Actions"));
        assert_eq!(menu_aria_label(Target::Thread(1)), Some("Thread Actions"));
        assert_eq!(
            menu_aria_label(Target::AttachmentLink),
            Some("Link Options")
        );
        assert_eq!(
            menu_aria_label(Target::ForumTag(1)),
            Some("Forum Tag Actions")
        );
        assert_eq!(menu_aria_label(Target::Channel(1)), None);
    }

    #[test]
    fn picker_emoji_menu_follows_module_233503() {
        assert_eq!(
            labels(&picker_emoji_items(Some(false), false, false)),
            ["Favorite Emoji"]
        );
        assert_eq!(
            labels(&picker_emoji_items(Some(true), false, true)),
            ["Unfavorite Emoji", "Copy Emoji"]
        );
        assert_eq!(
            labels(&picker_emoji_items(Some(false), true, true)),
            ["Favorite Emoji", "Copy Emoji ID", "Copy Emoji Image Link"]
        );
        assert!(picker_emoji_items(None, true, false).is_empty());
        assert_eq!(
            crate::ui::picker::emoji_image_link(7, true, 1.),
            "https://cdn.discordapp.com/emojis/7.webp?size=32&animated=true"
        );
        assert_eq!(
            crate::ui::picker::emoji_image_link(7, false, 1.25),
            "https://cdn.discordapp.com/emojis/7.webp?size=40"
        );
    }

    #[test]
    fn live_spotify_menu_respects_profile_surface_and_ownership() {
        assert_eq!(
            labels(&spotify_activity_items(false, true)),
            ["View All Activity"]
        );
        assert_eq!(
            labels(&spotify_activity_items(true, true)),
            ["View All Activity", "Manage Privacy"]
        );
        assert_eq!(
            labels(&spotify_activity_items(true, false)),
            ["Manage Privacy"]
        );
        assert!(spotify_activity_items(false, false).is_empty());
        assert!(matches!(
            spotify_activity_items(true, true).as_slice(),
            [
                Entry::Row(Row {
                    act: Act::ViewAllActivity,
                    ..
                }),
                Entry::Row(Row {
                    act: Act::ManageSpotifyPrivacy,
                    ..
                })
            ]
        ));
    }

    #[test]
    fn a_game_card_menu_reports_an_issue_and_manages_our_own_privacy() {
        assert_eq!(
            labels(&game_activity_items(false, false, false, false)),
            ["Report Issue"]
        );
        assert_eq!(
            labels(&game_activity_items(false, true, false, true)),
            ["View All Activity", "View Game Profile", "Report Issue"]
        );
        assert_eq!(
            labels(&game_activity_items(true, false, false, false)),
            ["Report Issue", "Manage Privacy"]
        );
        assert_eq!(
            labels(&game_activity_items(true, false, true, false)),
            ["Report Issue"]
        );
    }

    #[test]
    fn a_voice_channel_with_a_status_offers_to_clear_it_between_open_chat_and_hide_names() {
        let with = labels(&channel_items(
            ChannelFacts {
                voice: true,
                clear_status: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        let open = with.iter().position(|label| label == "Open Chat").unwrap();
        assert_eq!(with[open + 1], "Clear Channel Status");
        assert_eq!(with[open + 2], "Hide Names");
        let without = labels(&channel_items(
            ChannelFacts {
                voice: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        assert!(!without.iter().any(|label| label == "Clear Channel Status"));
    }

    #[test]
    fn the_active_now_voice_menu_is_the_channel_actions_of_module_113255() {
        assert_eq!(
            labels(&activity_voice_items(true, true, true)),
            [
                "Edit Channel",
                "-",
                "Invite to Voice",
                "Duplicate Channel",
                "Create Voice Channel",
                "-",
                "Delete Channel",
                "-",
                "Copy Channel ID"
            ]
        );
        assert_eq!(
            labels(&activity_voice_items(false, true, false)),
            ["Invite to Voice"]
        );
    }

    #[test]
    fn join_without_entrance_sound_leads_and_report_stage_ends_the_voice_actions() {
        let all = labels(&channel_items(
            ChannelFacts {
                voice: true,
                join_quiet: true,
                report_stage: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        let quiet = all
            .iter()
            .position(|label| label == "Join Without Entrance Sound")
            .unwrap();
        assert_eq!(all[quiet + 1], "Open Chat");
        assert_eq!(all[quiet + 2], "Hide Names");
        assert_eq!(all[quiet + 3], "Report Stage");
        let plain = labels(&channel_items(
            ChannelFacts {
                voice: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        assert!(
            !plain
                .iter()
                .any(|label| label == "Join Without Entrance Sound")
        );
        assert!(!plain.iter().any(|label| label == "Report Stage"));
    }

    #[test]
    fn a_text_channel_menu_for_a_manager_is_the_captured_list() {
        let items = channel_items(
            ChannelFacts {
                can_manage: true,
                can_invite: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        );
        assert_eq!(
            labels(&items),
            [
                "Mark As Read",
                "-",
                "Add to Favorites",
                "-",
                "Invite to Channel",
                "Pin Channel to Top",
                "Copy Link",
                "-",
                "Mute Channel",
                "Notification Settings",
                "-",
                "Move to...",
                "-",
                "Edit Channel",
                "Duplicate Channel",
                "Create Text Channel",
                "Delete Channel",
            ]
        );
    }

    #[test]
    fn a_voice_channel_menu_has_no_notification_settings() {
        let items = channel_items(
            ChannelFacts {
                voice: true,
                can_manage: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        );
        let shown = labels(&items);
        assert!(!shown.contains(&"Notification Settings".to_owned()));
        assert!(shown.contains(&"Hide Names".to_owned()));
        assert!(shown.contains(&"Mute Channel".to_owned()));
    }

    fn place(
        id: u64,
        kind: dc_state::ChannelKind,
        parent: Option<u64>,
        position: i64,
    ) -> dc_state::Channel {
        dc_state::Channel {
            id,
            name: format!("c{id}"),
            kind,
            position,
            parent_id: parent,
            last_message_id: None,
            overwrites: Vec::new(),
            user_limit: 0,
            bitrate: 64_000,
            video_quality_mode: 1,
            rtc_region: None,
            topic: None,
            rate_limit_per_user: 0,
            flags: 0,
            nsfw: false,
            default_auto_archive_duration: None,
            available_tags: Vec::new(),
            default_sort_order: None,
            default_forum_layout: 0,
            default_reaction_emoji: None,
            linked_lobby_application_id: None,
            member_list_id: None,
            application_id: None,
        }
    }

    #[test]
    fn moving_a_channel_renumbers_its_siblings() {
        use dc_state::ChannelKind::{Category, Text, Voice};
        let channels = [
            place(1, Category, None, 0),
            place(2, Category, None, 1),
            place(10, Text, Some(1), 0),
            place(11, Text, Some(1), 1),
            place(12, Text, Some(1), 2),
            place(20, Voice, Some(1), 0),
        ];
        // Last in its category: the others keep their places, only it moves (voice channels are a list of their own).
        assert_eq!(
            super::plan_channel_move(&channels, 10, None, false),
            [(11, None, 0), (12, None, 1), (10, None, 2)]
        );
        // First: nothing to do when it already is.
        assert!(super::plan_channel_move(&channels, 10, None, true).is_empty());
        // Into the other category: it goes last there and names its new parent.
        assert_eq!(
            super::plan_channel_move(&channels, 11, Some(Some(2)), false),
            [(11, Some(Some(2)), 0)]
        );
        // Out of every category.
        assert_eq!(
            super::plan_channel_move(&channels, 12, Some(None), false),
            [(12, Some(None), 0)]
        );
        // Categories move among themselves, never into one.
        assert_eq!(
            super::plan_channel_move(&channels, 2, None, true),
            [(2, None, 0), (1, None, 1)]
        );
        let me = &channels[2];
        let list = super::move_destinations(&channels, me);
        assert_eq!(
            list.iter()
                .map(|(id, _, off)| (*id, *off))
                .collect::<Vec<_>>(),
            [(0, false), (1, true), (2, false)]
        );
    }

    #[test]
    fn without_permissions_the_management_and_invite_rows_go() {
        let items = channel_items(ChannelFacts::default(), "All Messages");
        let shown = labels(&items);
        assert!(!shown.contains(&"Edit Channel".to_owned()));
        assert!(!shown.contains(&"Invite to Channel".to_owned()));
        assert!(!shown.contains(&"Move to...".to_owned()));
        assert!(shown.contains(&"Copy Link".to_owned()));
        // No separator is left leading, trailing or doubled.
        assert_ne!(items.first(), Some(&Entry::Separator));
        assert_ne!(items.last(), Some(&Entry::Separator));
        assert!(
            !items
                .windows(2)
                .any(|pair| pair[0] == Entry::Separator && pair[1] == Entry::Separator)
        );
    }

    #[test]
    fn mark_as_read_is_disabled_when_nothing_is_unread() {
        let items = channel_items(ChannelFacts::default(), "All Messages");
        assert!(matches!(&items[0], Entry::Row(row) if row.disabled));
        let items = channel_items(
            ChannelFacts {
                unread: true,
                ..ChannelFacts::default()
            },
            "x",
        );
        assert!(matches!(&items[0], Entry::Row(row) if !row.disabled));
    }

    #[test]
    fn a_menu_that_fits_above_the_pointer_opens_there() {
        let at = gpui::point(px(600.), px(682.));
        // The composer menu: 228px high, its bottom at the pointer.
        assert_eq!(flip_above(at, 228., 720.), gpui::point(px(600.), px(454.)));
        // Room below: unchanged.
        assert_eq!(
            flip_above(gpui::point(px(600.), px(100.)), 228., 720.),
            gpui::point(px(600.), px(100.))
        );
        // Too tall for either side: unchanged, the window snaps it.
        assert_eq!(
            flip_above(gpui::point(px(600.), px(300.)), 600., 720.),
            gpui::point(px(600.), px(300.))
        );
    }

    #[test]
    fn heights_follow_the_captures() {
        let items = channel_items(ChannelFacts::default(), "All Messages");
        let heights: Vec<f32> = items
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row(row) => Some(row.height()),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .collect();
        // Mark As Read 34, Favorites 36, Pin 34, Copy Link 34, Mute 36, Notifications 52.
        assert_eq!(heights, [34., 36., 34., 34., 36., 52.]);
    }

    #[test]
    fn the_opt_in_row_follows_module_969128() {
        assert_eq!(list_opt_in(false, false, false, true, true), None);
        assert_eq!(list_opt_in(true, true, false, true, true), None);
        assert_eq!(
            list_opt_in(true, false, true, true, false),
            Some(ListOptIn::Remove)
        );
        assert_eq!(
            list_opt_in(true, false, true, false, true),
            Some(ListOptIn::Add)
        );
        assert_eq!(
            list_opt_in(true, false, false, false, true),
            Some(ListOptIn::UnfollowCategory)
        );
        assert_eq!(
            list_opt_in(true, false, false, true, false),
            Some(ListOptIn::Remove)
        );
        let items = category_items(
            false,
            false,
            false,
            false,
            "All Messages",
            Some(ListOptIn::Add),
        );
        assert_eq!(labels(&items)[2], "Add to Channel List");
    }

    #[test]
    fn the_header_menu_swaps_notifications_for_copy_topic_on_the_topic() {
        let facts = TitleFacts {
            can_manage: true,
            can_invite: true,
            developer: true,
            ..TitleFacts::default()
        };
        let title = labels(&channel_title_items(facts, "All Messages"));
        assert!(title.contains(&"Notification Settings".to_owned()));
        assert!(!title.contains(&"Copy Topic".to_owned()));
        let topic = labels(&channel_title_items(
            TitleFacts {
                topic: true,
                ..facts
            },
            "All Messages",
        ));
        assert!(topic.contains(&"Copy Topic".to_owned()));
        assert!(!topic.contains(&"Notification Settings".to_owned()));
        assert_eq!(
            topic.first().map(String::as_str),
            Some("Pin Channel to Top")
        );
        assert_eq!(topic.last().map(String::as_str), Some("Copy Channel ID"));
        let rows = labels(&browse_channels_items(true, Some(false)));
        assert_eq!(rows, ["Edit Onboarding", "Show All Channels"]);
        assert!(browse_channels_items(false, None).is_empty());
    }

    #[test]
    fn the_category_menu_names_the_category() {
        let items = category_items(false, false, true, false, "All Messages", None);
        let shown = labels(&items);
        assert!(shown.contains(&"Mute Category".to_owned()));
        assert!(shown.contains(&"Edit Category".to_owned()));
        assert!(shown.contains(&"Delete Category".to_owned()));
    }

    #[test]
    fn a_thread_offers_join_or_leave_by_the_joined_store() {
        let joined = labels(&thread_items(
            ThreadFacts {
                joined: true,
                ..ThreadFacts::default()
            },
            "x",
        ));
        assert!(joined.contains(&"Leave Thread".to_owned()));
        assert!(!joined.contains(&"Join Thread".to_owned()));
        let apart = labels(&thread_items(ThreadFacts::default(), "x"));
        assert!(apart.contains(&"Join Thread".to_owned()));
        assert!(!apart.contains(&"Leave Thread".to_owned()));
    }

    #[test]
    fn anyone_can_invite_is_a_checkbox_of_private_threads_for_managers() {
        let row = |facts: ThreadFacts| {
            thread_items(facts, "x")
                .into_iter()
                .find_map(|entry| match entry {
                    Entry::Row(row) if row.act == Act::ToggleInvitable => Some(row),
                    _ => None,
                })
        };
        let private = ThreadFacts {
            manage: true,
            private_thread: true,
            invitable: true,
            ..ThreadFacts::default()
        };
        let shown = row(private).unwrap();
        assert_eq!(shown.label, "Anyone can invite");
        assert_eq!(shown.check, Some(true));
        assert_eq!(
            row(ThreadFacts {
                invitable: false,
                ..private
            })
            .unwrap()
            .check,
            Some(false)
        );
        // A public thread, or no Manage Threads: no row.
        assert!(
            row(ThreadFacts {
                private_thread: false,
                ..private
            })
            .is_none()
        );
        assert!(
            row(ThreadFacts {
                manage: false,
                ..private
            })
            .is_none()
        );
        // It leads the admin group, before Delete.
        let labels = labels(&thread_items(private, "x"));
        let at = |label: &str| labels.iter().position(|known| known == label).unwrap();
        assert!(at("Anyone can invite") < at("Delete Thread"));
    }

    #[test]
    fn mute_thread_waits_for_the_account_to_join() {
        // `mute-disabled` of module 57907: no durations until the thread is joined.
        let mute_row = |joined: bool| {
            thread_items(
                ThreadFacts {
                    joined,
                    ..ThreadFacts::default()
                },
                "x",
            )
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Row(row) if row.act == Act::Mute => Some(row),
                _ => None,
            })
            .unwrap()
        };
        let apart = mute_row(false);
        assert!(apart.disabled && !apart.caret);
        let joined = mute_row(true);
        assert!(!joined.disabled && joined.caret);
    }

    #[test]
    fn a_thread_owner_without_manage_threads_can_still_close_and_edit_it() {
        let items = thread_items(
            ThreadFacts {
                owner: true,
                joined: true,
                ..ThreadFacts::default()
            },
            "x",
        );
        let shown = labels(&items);
        assert!(shown.contains(&"Close Thread".to_owned()));
        assert!(shown.contains(&"Edit Thread".to_owned()));
        assert!(!shown.contains(&"Lock Thread".to_owned()));
        assert!(shown.contains(&"Leave Thread".to_owned()));
        assert!(!shown.contains(&"Pin Post".to_owned()));
    }

    #[test]
    fn a_forum_post_says_post_and_can_be_pinned_by_a_moderator() {
        // Modules 182061, 200273, 41402, 707792, 307623, 804006, 57907 name a forum post a post.
        let facts = ThreadFacts {
            manage: true,
            joined: true,
            forum_post: true,
            ..ThreadFacts::default()
        };
        let shown = labels(&thread_items(facts, "x"));
        for label in [
            "Close Post",
            "Lock Post",
            "Edit Post",
            "Mute Post",
            "Pin Post",
            "Delete Post",
            "Unfollow Post",
        ] {
            assert!(shown.contains(&label.to_owned()), "{label} in {shown:?}");
        }
        // Pin Post sits with Delete in `admin-actions`, just before it.
        let pin = shown.iter().position(|label| label == "Pin Post").unwrap();
        assert_eq!(shown[pin + 1], "Delete Post");
        let shown = labels(&thread_items(
            ThreadFacts {
                archived: true,
                locked: true,
                pinned: true,
                ..facts
            },
            "x",
        ));
        // Locked: only Manage Threads opens it again.
        assert!(shown.contains(&"Open Post".to_owned()));
        assert!(shown.contains(&"Unlock post".to_owned()));
        assert!(shown.contains(&"Unpin Post".to_owned()));
        // An archived thread that is not locked opens for whoever can send in it, manager or not.
        let shown = labels(&thread_items(
            ThreadFacts {
                archived: true,
                can_send: true,
                ..ThreadFacts::default()
            },
            "x",
        ));
        assert!(shown.contains(&"Open Thread".to_owned()));
        let locked_member = labels(&thread_items(
            ThreadFacts {
                archived: true,
                locked: true,
                can_send: true,
                ..ThreadFacts::default()
            },
            "x",
        ));
        assert!(!locked_member.contains(&"Open Thread".to_owned()));
        let media = labels(&thread_items(
            ThreadFacts {
                archived: true,
                can_send: true,
                manage: true,
                media: true,
                forum_post: true,
                ..ThreadFacts::default()
            },
            "x",
        ));
        assert!(!media.contains(&"Open Post".to_owned()));
        let shown = labels(&thread_items(
            ThreadFacts {
                archived: true,
                manage: true,
                ..ThreadFacts::default()
            },
            "x",
        ));
        assert!(shown.contains(&"Join Thread".to_owned()));
        assert!(!shown.contains(&"Pin Post".to_owned()));
    }

    #[test]
    fn the_server_menu_hides_what_the_account_may_not_do() {
        let items = guild_items(
            GuildFacts {
                owner: true,
                ..GuildFacts::default()
            },
            "Only @mentions",
        );
        let shown = labels(&items);
        assert!(!shown.contains(&"Invite to Server".to_owned()));
        assert!(!shown.contains(&"Create Channel".to_owned()));
        assert!(!shown.contains(&"Server Settings".to_owned()));
        assert!(!shown.contains(&"Leave Server".to_owned()));
        let admin = guild_items(
            GuildFacts {
                can_invite: true,
                can_manage_channels: true,
                can_create_events: true,
                can_manage_guild: true,
                ..GuildFacts::default()
            },
            "x",
        );
        let shown = labels(&admin);
        assert!(shown.contains(&"Create Event".to_owned()));
        assert!(shown.contains(&"Leave Server".to_owned()));
        assert!(!shown.contains(&"Security Actions".to_owned()));
        let event_only = labels(&guild_items(
            GuildFacts {
                can_create_events: true,
                ..GuildFacts::default()
            },
            "x",
        ));
        assert!(event_only.contains(&"Create Event".to_owned()));
        assert!(!event_only.contains(&"Create Channel".to_owned()));
        let chan_only = labels(&guild_items(
            GuildFacts {
                can_manage_channels: true,
                ..GuildFacts::default()
            },
            "x",
        ));
        assert!(chan_only.contains(&"Create Channel".to_owned()));
        assert!(!chan_only.contains(&"Create Event".to_owned()));
        // Module 664967: Edit Security Actions while a pause runs, before Leave Server.
        let lockdown = labels(&guild_items(
            GuildFacts {
                security_actions: Some(true),
                ..GuildFacts::default()
            },
            "x",
        ));
        let at = lockdown
            .iter()
            .position(|label| label == "Edit Security Actions");
        let leave = lockdown.iter().position(|label| label == "Leave Server");
        assert!(at.is_some() && at < leave);
    }

    #[test]
    fn a_person_menu_depends_on_who_and_where() {
        let other = UserFacts {
            name: "ann".to_owned(),
            in_guild: true,
            can_kick: true,
            can_ban: true,
            can_moderate: true,
            ..UserFacts::default()
        };
        let shown = labels(&user_items(&other));
        for want in [
            "Profile",
            "Mention",
            "Message",
            "Add Friend",
            "Block",
            "Timeout ann",
            "Kick ann",
            "Ban ann",
        ] {
            assert!(shown.contains(&want.to_owned()), "{want}");
        }
        let own = UserFacts {
            me: true,
            in_guild: true,
            ..UserFacts::default()
        };
        let shown = labels(&user_items(&own));
        assert!(shown.contains(&"Edit Per-server Profile".to_owned()));
        assert!(!shown.contains(&"Block".to_owned()));
        assert!(!shown.contains(&"Message".to_owned()));
        let friend = UserFacts {
            friend: true,
            ..other
        };
        assert!(!labels(&user_items(&friend)).contains(&"Add Friend".to_owned()));
    }

    #[test]
    fn the_server_voice_rows_follow_the_permissions_and_sit_in_the_moderation_group() {
        let voice = ServerVoice {
            mute: true,
            can_mute: true,
            can_deafen: true,
            can_disconnect: true,
            ..ServerVoice::default()
        };
        let other = UserFacts {
            name: "ann".to_owned(),
            in_guild: true,
            server_voice: Some(voice),
            mod_view: true,
            ..UserFacts::default()
        };
        let items = user_items(&other);
        let shown = labels(&items);
        let at = |label: &str| shown.iter().position(|shown| shown == label).unwrap();
        assert!(at("Open in Mod View") < at("Server Mute"));
        // Without a moderation permission there is no Mod View row (module 121127 `P`).
        assert!(
            !labels(&user_items(&UserFacts {
                mod_view: false,
                ..other.clone()
            }))
            .contains(&"Open in Mod View".to_owned())
        );
        assert!(at("Server Mute") < at("Server Deafen"));
        assert!(at("Server Deafen") < at("Disconnect"));
        assert!(items.iter().any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::ServerMute && row.check == Some(true))));
        assert!(items.iter().any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::ServerDeafen && row.check == Some(false))));
        // Our own row has no Disconnect (the facts already say so), and without the permission nothing shows.
        let own = UserFacts {
            me: true,
            server_voice: Some(ServerVoice {
                can_disconnect: false,
                ..voice
            }),
            ..other.clone()
        };
        let shown = labels(&user_items(&own));
        assert!(
            shown.contains(&"Server Mute".to_owned()) && !shown.contains(&"Disconnect".to_owned())
        );
        let denied = UserFacts {
            server_voice: Some(ServerVoice::default()),
            ..other
        };
        let shown = labels(&user_items(&denied));
        for gone in ["Server Mute", "Server Deafen", "Disconnect"] {
            assert!(!shown.contains(&gone.to_owned()), "{gone}");
        }
    }

    #[test]
    fn a_call_offers_ring_or_stop_ringing_by_who_is_in_it() {
        let ring = |in_guild, state| {
            labels(&user_items(&UserFacts {
                friend: true,
                in_guild,
                ring: state,
                ..Default::default()
            }))
        };
        assert!(ring(false, Some(false)).contains(&"Ring to Call".to_owned()));
        assert!(ring(true, Some(false)).contains(&"Ring to Voice".to_owned()));
        assert!(ring(false, Some(true)).contains(&"Stop Ringing".to_owned()));
        let none = ring(false, None);
        assert!(
            !none.contains(&"Ring to Call".to_owned())
                && !none.contains(&"Ring to Voice".to_owned())
                && !none.contains(&"Stop Ringing".to_owned())
        );
    }

    #[test]
    fn relationship_menu_actions_respect_friend_bot_self_and_blocked_state() {
        for dm in [None, Some(false)] {
            let mut facts = UserFacts {
                friend: true,
                dm,
                ..Default::default()
            };
            let items = user_items(&facts);
            assert!(labels(&items).contains(&"Add Friend Nickname".into()));
            facts.nickname = true;
            assert!(labels(&user_items(&facts)).contains(&"Change Friend Nickname".into()));
            let remove = items
                .iter()
                .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::RemoveFriend))
                .unwrap();
            let ignore = items
                .iter()
                .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Ignore))
                .unwrap();
            assert!(remove < ignore);
            assert!(
                !items
                    .iter()
                    .any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::AddFriend))
            );
            facts.bot = true;
            assert!(!user_items(&facts).iter().any(|entry| matches!(entry, Entry::Row(row) if matches!(row.act, Act::AddFriend | Act::RemoveFriend))));
            facts.bot = false;
            facts.me = true;
            assert!(!labels(&user_items(&facts)).contains(&"Remove Friend".into()));
            facts.me = false;
            facts.friend = false;
            facts.blocked = true;
            assert!(!labels(&user_items(&facts)).contains(&"Change Friend Nickname".into()));
            assert!(user_items(&facts).iter().any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::AddFriend && row.disabled)));
            assert!(!labels(&user_items(&facts)).contains(&"Remove Friend".into()));
        }
    }

    #[test]
    fn people_in_our_call_get_volume_and_mute_rows() {
        let in_call = UserFacts {
            name: "ann".to_owned(),
            in_call: true,
            ..UserFacts::default()
        };
        let items = user_items(&in_call);
        let shown = labels(&items);
        for want in ["User Volume", "Mute", "Mute Soundboard", "Disable Video"] {
            assert!(shown.contains(&want.to_owned()), "{want}");
        }
        let volume_row = items
            .iter()
            .find_map(|entry| match entry {
                Entry::Row(row) if row.act == Act::Volume => Some(row),
                _ => None,
            })
            .expect("User Volume row");
        assert_eq!(volume_row.sub, None);
        assert_eq!(volume_row.height(), 58.);
        let muted = UserFacts {
            soundboard_muted: true,
            voice_muted: true,
            video_disabled: true,
            ..in_call.clone()
        };
        let items = user_items(&muted);
        assert!(items.iter().any(|entry| {
            matches!(entry, Entry::Row(row) if row.label == "Mute Soundboard" && row.check == Some(true))
        }));
        assert!(items.iter().any(|entry| {
            matches!(entry, Entry::Row(row) if row.label == "Disable Video" && row.check == Some(true))
        }));
        assert!(items.iter().any(|entry| matches!(entry, Entry::Row(row) if row.label == "Mute" && row.check == Some(true))));
        // Not in a call, or ourselves: none of them.
        let outside = UserFacts {
            in_call: false,
            ..in_call.clone()
        };
        assert!(!labels(&user_items(&outside)).contains(&"User Volume".to_owned()));
        let own = UserFacts {
            me: true,
            ..in_call
        };
        assert!(!labels(&user_items(&own)).contains(&"User Volume".to_owned()));
    }

    #[test]
    fn call_and_block_and_favorite_and_stage_items_follow_official_gating() {
        // 949674: Start a Call is hidden for bots or when hide_call is set, and disabled when blocked.
        let base = UserFacts {
            name: "ann".to_owned(),
            ..UserFacts::default()
        };
        assert!(user_items(&base).iter().any(
            |entry| matches!(entry, Entry::Row(row) if row.act == Act::Call && !row.disabled)
        ));
        assert!(
            !user_items(&UserFacts {
                bot: true,
                ..base.clone()
            })
            .iter()
            .any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Call))
        );
        assert!(
            !user_items(&UserFacts {
                hide_call: true,
                ..base.clone()
            })
            .iter()
            .any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Call))
        );
        assert!(
            user_items(&UserFacts {
                blocked: true,
                ..base.clone()
            })
            .iter()
            .any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Call && row.disabled))
        );

        // 239211: Block is danger, Unblock is default color.
        assert!(user_items(&base).iter().any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Block && row.label == "Block" && row.danger)));
        assert!(user_items(&UserFacts { blocked: true, ..base.clone() }).iter().any(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Block && row.label == "Unblock" && !row.danger)));

        // 385913 / 438653: Add to Favorites sits with Pin in Group 2; Remove from Favorites moves after Mute as danger.
        let dm_unfav = user_items(&UserFacts {
            dm: Some(false),
            developer: true,
            ..base.clone()
        });
        let fav_pos = dm_unfav.iter().position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Favorite && !row.danger && row.icon == Some("clips_star"))).unwrap();
        let profile_pos = dm_unfav
            .iter()
            .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Profile))
            .unwrap();
        assert!(fav_pos < profile_pos);

        let dm_fav = user_items(&UserFacts {
            dm: Some(false),
            dm_favorite: true,
            developer: true,
            ..base.clone()
        });
        let mute_pos = dm_fav
            .iter()
            .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Mute))
            .unwrap();
        let rem_pos = dm_fav.iter().position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::Favorite && row.danger && row.icon.is_none())).unwrap();
        let copy_pos = dm_fav
            .iter()
            .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::CopyId))
            .unwrap();
        assert!(mute_pos < rem_pos && rem_pos < copy_pos);

        // 75139 / 107632: Stage audience items put Stage actions before Profile and omit Mention.
        let stage_items = user_items(&UserFacts {
            in_guild: true,
            omit_mention: true,
            stage_acts: vec![Act::StageInvite],
            ..base
        });
        let shown = labels(&stage_items);
        assert_eq!(shown[0], "Invite to Speak");
        assert_eq!(shown[1], "-");
        assert_eq!(shown[2], "Profile");
        assert!(!shown.contains(&"Mention".to_owned()));
    }

    #[test]
    fn a_dm_row_menu_has_the_channel_entries_first() {
        let facts = UserFacts {
            name: "ann".to_owned(),
            dm: Some(false),
            invite_servers: true,
            ..UserFacts::default()
        };
        let shown = labels(&user_items(&facts));
        assert_eq!(shown[0], "Mark As Read");
        assert!(shown.contains(&"Pin".to_owned()));
        assert!(shown.contains(&"Close DM".to_owned()));
        assert!(shown.contains(&"Mute @ann".to_owned()));
        assert!(shown.contains(&"Invite to Server".to_owned()));
    }

    #[test]
    fn group_dm_owner_sees_remove_from_group_and_make_group_owner() {
        let facts = UserFacts {
            name: "ann".to_owned(),
            can_remove_from_group: true,
            can_make_group_owner: true,
            ..UserFacts::default()
        };
        let items = user_items(&facts);
        let remove = items
            .iter()
            .find_map(|entry| match entry {
                Entry::Row(row) if row.act == Act::RemoveFromGroup => Some(row),
                _ => None,
            })
            .expect("Remove From Group row");
        assert_eq!(remove.label, "Remove From Group");
        assert!(remove.danger);

        let owner = items
            .iter()
            .find_map(|entry| match entry {
                Entry::Row(row) if row.act == Act::MakeGroupOwner => Some(row),
                _ => None,
            })
            .expect("Make Group Owner row");
        assert_eq!(owner.label, "Make Group Owner");
        assert!(owner.danger);

        // Managed group DM: Make Group Owner is still shown, Remove From Group is omitted.
        let managed = user_items(&UserFacts {
            can_remove_from_group: false,
            ..facts.clone()
        });
        assert!(!labels(&managed).contains(&"Remove From Group".to_owned()));
        assert!(labels(&managed).contains(&"Make Group Owner".to_owned()));

        // Non-owner or self: neither action appears.
        let non_owner = user_items(&UserFacts {
            can_remove_from_group: false,
            can_make_group_owner: false,
            ..facts
        });
        assert!(!labels(&non_owner).contains(&"Remove From Group".to_owned()));
        assert!(!labels(&non_owner).contains(&"Make Group Owner".to_owned()));
    }

    #[test]
    fn composer_menu_lists_corrections_dictionary_switch_then_clipboard() {
        let menu = ComposerMenu {
            word: Some((0..4, "helo".to_owned())),
            suggestions: ["hello", "halo", "helot", "hele", "help", "held"]
                .map(str::to_owned)
                .to_vec(),
            learned: None,
            selection: true,
            enabled: true,
            send_button: false,
            ai: false,
            ai_busy: None,
        };
        assert_eq!(
            labels(&composer_items(&menu)),
            [
                "Suggestions",
                "Send Message Button",
                "-",
                "hello",
                "halo",
                "helot",
                "hele",
                "help",
                "-",
                "Add to Dictionary",
                "Spellcheck",
                "Languages",
                "-",
                "Cut",
                "Copy",
                "Paste"
            ]
        );
        // No misspelling under the click, a learned word in the text, the switch off, nothing selected.
        let menu = ComposerMenu {
            learned: Some("zorp".to_owned()),
            enabled: false,
            ..ComposerMenu::default()
        };
        assert_eq!(
            labels(&composer_items(&menu)),
            [
                "Suggestions",
                "Send Message Button",
                "-",
                "Remove from Dictionary",
                "Spellcheck",
                "-",
                "Paste"
            ]
        );
    }

    #[test]
    fn edit_tags_follows_module_565846() {
        let post = ThreadFacts {
            forum_post: true,
            owner: true,
            can_send: true,
            ..ThreadFacts::default()
        };
        assert!(can_edit_tags(&post, 2));
        // No usable tags, not a forum post, a locked post of someone else's or our own without Manage Threads.
        assert!(!can_edit_tags(&post, 0));
        assert!(!can_edit_tags(
            &ThreadFacts {
                forum_post: false,
                ..post
            },
            2
        ));
        assert!(!can_edit_tags(
            &ThreadFacts {
                locked: true,
                ..post
            },
            2
        ));
        assert!(can_edit_tags(
            &ThreadFacts {
                locked: true,
                owner: false,
                manage: true,
                ..post
            },
            2
        ));
        assert!(!can_edit_tags(
            &ThreadFacts {
                owner: false,
                ..post
            },
            2
        ));
        // An archived post only while unlocked and the account can send in it.
        assert!(can_edit_tags(
            &ThreadFacts {
                archived: true,
                ..post
            },
            2
        ));
        assert!(!can_edit_tags(
            &ThreadFacts {
                archived: true,
                can_send: false,
                ..post
            },
            2
        ));
        // The row sits before Copy Link with a caret.
        let rows = labels(&thread_items(
            ThreadFacts {
                edit_tags: true,
                joined: true,
                ..post
            },
            "x",
        ));
        let at = rows.iter().position(|label| label == "Edit Tags").unwrap();
        assert_eq!(rows[at + 1], "Copy Link");
    }

    #[test]
    fn thread_menu_surface_adds_view_switch_and_toolbar_items() {
        let base = ThreadFacts {
            joined: true,
            can_split: true,
            ..ThreadFacts::default()
        };
        let sidebar = labels(&thread_items(
            ThreadFacts {
                surface: Some(ThreadMenuSurface::Sidebar),
                ..base
            },
            "x",
        ));
        assert!(sidebar.contains(&"Open in Full View".to_owned()));
        assert!(sidebar.contains(&"Open in Split View".to_owned()));
        assert!(!sidebar.contains(&"Jump To Top".to_owned()));

        let split_toolbar = labels(&thread_items(
            ThreadFacts {
                surface: Some(ThreadMenuSurface::Toolbar),
                in_split: true,
                ..base
            },
            "x",
        ));
        assert!(split_toolbar.contains(&"Open in Full View".to_owned()));
        assert!(!split_toolbar.contains(&"Open in Split View".to_owned()));
        assert!(split_toolbar.contains(&"Search".to_owned()));
        assert!(split_toolbar.contains(&"Pins".to_owned()));
        assert!(split_toolbar.contains(&"Jump To Top".to_owned()));

        let full_toolbar = labels(&thread_items(
            ThreadFacts {
                surface: Some(ThreadMenuSurface::Toolbar),
                in_full: true,
                ..base
            },
            "x",
        ));
        assert!(!full_toolbar.contains(&"Open in Full View".to_owned()));
        assert!(full_toolbar.contains(&"Open in Split View".to_owned()));
    }

    #[test]
    fn channel_chat_panel_overflow_offers_open_in_full_view() {
        let items = channel_chat_panel_overflow_items();
        assert_eq!(items.len(), 1);
        match &items[0] {
            Entry::Row(row) => {
                assert_eq!(row.act, Act::OpenChannelFullView);
                assert_eq!(row.label, "Open in Full View");
                assert_eq!(row.label, dc_intl::t("IxVmZi"));
                assert_eq!(status(row.act), Status::Wired);
            }
            other => panic!("expected row, got {other:?}"),
        }
        assert_eq!(
            menu_aria_label(Target::ChannelChatPanelOverflow(42)),
            Some(dc_intl::t("ogxXGq"))
        );
        assert_eq!(dc_intl::t("bX7EaG"), "Open in Split View");
    }

    #[test]
    fn edit_tags_lists_usable_tags_and_stops_at_five() {
        let tag = |id: Id, moderated: bool| dc_state::ForumTag {
            id,
            name: format!("t{id}"),
            moderated,
            emoji_name: None,
            emoji_id: None,
        };
        let forum = vec![tag(1, false), tag(2, true), tag(3, false)];
        assert_eq!(usable_tags(&forum, false).len(), 2);
        assert_eq!(usable_tags(&forum, true).len(), 3);
        let tags = usable_tags(&forum, true);
        let rows = edit_tag_rows(&tags, &[1]);
        assert!(rows[0].on && rows[0].checkbox && !rows[1].on && !rows[1].disabled);
        let full = edit_tag_rows(&tags, &[1, 4, 5, 6, 7]);
        assert!(!full[0].disabled && full[1].disabled);
        let emoji_tag = dc_state::ForumTag {
            id: 9,
            name: "bug".into(),
            moderated: false,
            emoji_name: Some("🐛".into()),
            emoji_id: Some(42),
        };
        let emoji_rows = edit_tag_rows(&[&emoji_tag], &[]);
        assert_eq!(emoji_rows[0].emoji_id, Some(42));
        assert_eq!(emoji_rows[0].emoji_name.as_deref(), Some("🐛"));
        assert_eq!(toggled_tags(&[1, 3], 1), Some(vec![3]));
        assert_eq!(toggled_tags(&[1], 3), Some(vec![1, 3]));
        assert_eq!(toggled_tags(&[1, 4, 5, 6, 7], 3), None);
        assert_eq!(dc_intl::t("436ZFw"), "Edit Tags");
    }

    #[test]
    fn gif_picker_menu_is_copy_link() {
        assert_eq!(labels(&gif_picker_items()), ["Copy Link"]);
    }

    #[test]
    fn text_area_menu_has_spelling_then_cut_copy_paste_without_the_composer_rows() {
        let menu = ComposerMenu {
            word: Some((0..4, "helo".to_owned())),
            suggestions: vec!["hello".to_owned()],
            selection: true,
            enabled: true,
            send_button: true,
            ai: true,
            ..ComposerMenu::default()
        };
        assert_eq!(
            labels(&text_area_items(&menu)),
            [
                "hello",
                "-",
                "Add to Dictionary",
                "Spellcheck",
                "Languages",
                "-",
                "Cut",
                "Copy",
                "Paste"
            ]
        );
        // Nothing selected: Paste alone in its group (module 216603 shows Cut and Copy only with text).
        let menu = ComposerMenu {
            enabled: true,
            ..ComposerMenu::default()
        };
        assert_eq!(
            labels(&text_area_items(&menu)),
            ["Spellcheck", "Languages", "-", "Paste"]
        );
    }

    #[test]
    fn game_shop_sku_menu_shows_copy_sku_id_only_in_developer_mode() {
        assert!(game_shop_sku_items(false).is_empty());
        assert_eq!(labels(&game_shop_sku_items(true)), ["Copy SKU ID"]);
    }

    #[test]
    fn overlay_dm_user_menu_hides_modal_items_and_adds_overlay_actions() {
        let facts = UserFacts {
            name: "alice".to_owned(),
            friend: true,
            dm: Some(true),
            developer: true,
            ..UserFacts::default()
        };
        let open_rows = labels(&overlay_dm_user_items(&facts, true, false));
        assert!(open_rows.contains(&"Close overlay chat".to_owned()));
        assert!(open_rows.contains(&"Favorite User".to_owned()));
        assert!(open_rows.contains(&"Close DM".to_owned()));
        assert!(!open_rows.contains(&"Profile".to_owned()));
        assert!(!open_rows.contains(&"Add Note".to_owned()));
        assert!(!open_rows.contains(&"Block".to_owned()));
        assert!(!open_rows.contains(&"Ignore".to_owned()));
        assert!(!open_rows.contains(&"Copy User ID".to_owned()));

        let closed_fav = labels(&overlay_dm_user_items(&facts, false, true));
        assert!(closed_fav.contains(&"Open Overlay Chat".to_owned()));
        assert!(closed_fav.contains(&"Unfavorite User".to_owned()));

        let gdm = labels(&overlay_group_dm_items(true, true, true, false));
        assert!(gdm.contains(&"Close overlay chat".to_owned()));
        assert!(gdm.contains(&"Add to Favorites".to_owned()));
        assert!(gdm.contains(&"Invites".to_owned()));
        assert!(gdm.contains(&"Edit Group".to_owned()));
    }

    #[test]
    fn overlay_mod_report_channel_menu_matches_95616_groups() {
        let rows = labels(&overlay_mod_report_channel_items(
            true,
            true,
            false,
            "All Messages",
            true,
        ));
        assert_eq!(
            rows,
            [
                "Mark As Read",
                "Close overlay chat",
                "Add to Favorites",
                "-",
                "Copy Link",
                "-",
                "Mute Channel",
                "Notification Settings",
                "-",
                "Copy Channel ID",
            ]
        );
        let non_dev = labels(&overlay_mod_report_channel_items(
            false,
            false,
            true,
            "All Messages",
            false,
        ));
        assert!(non_dev.contains(&"Open Overlay Chat".to_owned()));
        assert!(non_dev.contains(&"Remove from Favorites".to_owned()));
        assert!(!non_dev.contains(&"Copy Channel ID".to_owned()));
        assert_eq!(dc_intl::t("zp+z/E"), "Mod Queue Channel Actions");
    }

    #[test]
    fn favorite_category_menu_exposes_rename_category_250737() {
        let rows = labels(&favorite_category_items(false));
        assert_eq!(
            rows,
            [
                "Rename Category",
                "Collapse Category",
                "-",
                "Delete Category"
            ]
        );
    }

    #[test]
    fn image_context_menu_matches_177079_groups_and_labels() {
        assert_eq!(menu_aria_label(Target::Image), Some("Image Actions"));
        assert_eq!(
            menu_aria_label(Target::OverlayModReportChannel(1)),
            Some("Mod Queue Channel Actions")
        );
        let cdn_img = labels(&image_context_items(
            "https://cdn.discordapp.com/avatars/1/abc.png",
        ));
        assert_eq!(
            cdn_img,
            [
                "Copy Image",
                "Save Image",
                "-",
                "Copy Image Link",
                "Open Image Link",
            ]
        );
        let plain = labels(&image_context_items("https://example.com/banner"));
        assert_eq!(
            plain,
            ["Copy Image", "Save Image", "-", "Copy Link", "Open Link"]
        );
        // Official 115184 / 777933: leading icons on all 4 rows, trailing external arrow on Open Link.
        let items = image_context_items("https://media.discordapp.net/attachments/1/2/shot.png");
        let icons: Vec<Option<&str>> = items
            .iter()
            .filter_map(|e| match e {
                Entry::Row(r) => Some(r.icon),
                _ => None,
            })
            .collect();
        assert_eq!(
            icons,
            [
                Some("clips_image"),
                Some("clips_image"),
                Some("menu_copy_message_link"),
                Some("menu_browser"),
            ]
        );
        let open_trailing = items.iter().find_map(|e| match e {
            Entry::Row(r) if r.act == Act::OpenLink => r.trailing,
            _ => None,
        });
        assert_eq!(open_trailing, Some("link_external_small"));
        // Official 253400: animated `.gif` hides Copy Image (keeps Save Image); video hides both.
        assert_eq!(
            labels(&image_context_items("https://media.discordapp.net/a/b.gif")),
            ["Save Image", "-", "Copy Media Link", "Open Media Link"]
        );
        assert_eq!(
            labels(&image_context_items("https://media.discordapp.net/a/b.mp4")),
            ["Copy Media Link", "Open Media Link"]
        );
    }

    #[test]
    fn overlay_user_context_menu_588860_groups_and_gating() {
        let mut facts = UserFacts {
            name: "Alice".to_owned(),
            in_guild: true,
            in_call: true,
            can_kick: true,
            can_ban: true,
            developer: true,
            ..UserFacts::default()
        };
        let with_channel = labels(&overlay_user_items(&facts, true));
        assert!(with_channel.contains(&dc_intl::t("LYju5J").to_owned()));
        assert!(with_channel.contains(&dc_intl::t("ZeP+kK").to_owned()));
        assert!(with_channel.contains(&dc_intl::t("m7TNdF").to_owned()));
        assert!(with_channel.contains(&dc_intl::t("/AXYnE").to_owned()));
        assert!(with_channel.iter().any(|l| l.contains("Kick")));
        assert!(with_channel.iter().any(|l| l.contains("Ban")));

        // Without channel, moderation group is hidden per module 588860.
        let without_channel = labels(&overlay_user_items(&facts, false));
        assert!(!without_channel.iter().any(|l| l.contains("Kick")));
        assert!(!without_channel.iter().any(|l| l.contains("Ban")));

        // Self voice switches replace per-user volume/mute controls.
        facts.me = true;
        facts.self_voice = Some((true, false));
        let self_rows = labels(&overlay_user_items(&facts, true));
        assert!(self_rows.contains(&"Mute".to_owned()));
        assert!(self_rows.contains(&"Deafen".to_owned()));
        assert!(!self_rows.contains(&dc_intl::t("m7TNdF").to_owned()));
    }

    #[test]
    fn game_mention_context_654255_items_and_aria() {
        for k in [
            "Hf9fuS", "f7aVGn", "P8tvKG", "SHQGPj", "11pdXZ", "C5biF4", "3Dy1Rh", "BddRzS",
        ] {
            assert!(dc_intl::has_key(k), "missing 654255 key {k}");
        }
        assert_eq!(
            menu_aria_label(Target::GameMention(42)),
            Some(dc_intl::t("Hf9fuS"))
        );
        let dev = labels(&game_mention_items(true));
        assert!(dev.contains(&dc_intl::t("f7aVGn").to_owned()));
        assert!(dev.contains(&dc_intl::t("P8tvKG").to_owned()));
        assert!(dev.contains(&dc_intl::t("SHQGPj").to_owned()));
        let non_dev = labels(&game_mention_items(false));
        assert!(!non_dev.contains(&dc_intl::t("SHQGPj").to_owned()));
    }

    #[test]
    fn open_in_new_tab_687340_menu_placement_and_tabs_store() {
        assert_eq!(dc_intl::t("5Qo0S6"), "Open in New Tab");
        let with_tabs = labels(&channel_items(
            ChannelFacts {
                can_invite: true,
                channel_tabs_enabled: true,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        let inv = with_tabs
            .iter()
            .position(|l| l == "Invite to Channel")
            .unwrap();
        assert_eq!(with_tabs[inv + 1], "Open in New Tab");
        assert_eq!(with_tabs[inv + 2], "Pin Channel to Top");
        let without_tabs = labels(&channel_items(
            ChannelFacts {
                can_invite: true,
                channel_tabs_enabled: false,
                ..ChannelFacts::default()
            },
            "All Messages",
        ));
        assert!(!without_tabs.iter().any(|l| l == "Open in New Tab"));

        let mut store = ChannelTabsState {
            enabled: true,
            ..Default::default()
        };
        let first = store.open_channel(Some(1), 100);
        assert_eq!(store.active_tab_id, Some(first));
        assert_eq!(store.open_channel(Some(1), 100), first);
        assert_eq!(store.toggle_pin(first), Some(true));
        for ch in 101..130 {
            store.open_channel(Some(1), ch);
        }
        assert_eq!(store.tabs.len(), ChannelTabsState::MAX_TABS);
        assert!(store.tabs.iter().any(|t| t.id == first && t.pinned));
        let active = store.active_tab_id.unwrap();
        assert!(store.close_tab(active).is_some());
        assert_eq!(store.tabs.len(), ChannelTabsState::MAX_TABS - 1);
    }

    #[test]
    fn attachment_link_refresh_logic_740024() {
        let now = 1_700_000_000_u64;
        // Missing `ex` -> needs refresh.
        assert!(attachment_url_needs_refresh(
            "https://cdn.discordapp.com/attachments/1/2/file.png",
            now
        ));
        // `ex` within 1 hour -> needs refresh.
        let soon_hex = format!("{:x}", now + 1800);
        assert!(attachment_url_needs_refresh(
            &format!("https://cdn.discordapp.com/attachments/1/2/file.png?ex={soon_hex}&is=1"),
            now
        ));
        // `ex` > 1 hour away -> no refresh needed.
        let fresh_hex = format!("{:x}", now + 7200);
        assert!(!attachment_url_needs_refresh(
            &format!("https://cdn.discordapp.com/attachments/1/2/file.png?ex={fresh_hex}&is=1"),
            now
        ));
        // Response extraction (`refreshed_urls[0].refreshed`).
        let body = serde_json::json!({
            "refreshed_urls": [{
                "original": "https://old",
                "refreshed": "https://cdn.discordapp.com/attachments/1/2/file.png?ex=ffffffff"
            }]
        });
        assert_eq!(
            extract_refreshed_attachment_url(&body).as_deref(),
            Some("https://cdn.discordapp.com/attachments/1/2/file.png?ex=ffffffff")
        );
        assert_eq!(
            extract_refreshed_attachment_url(&serde_json::json!({})),
            None
        );
    }

    #[test]
    fn phase3an_context_menus_769192_772063_774448() {
        // Module 769192: overlay voice/stage channel context menu (4 groups, aria-label Xm41aV).
        assert_eq!(
            menu_aria_label(Target::OverlayVoiceChannel(1)),
            Some("Channel Actions")
        );
        let stage_rows = labels(&overlay_voice_channel_items(
            true, true, true, false, false, true, false, false, false, "All", true,
        ));
        assert!(stage_rows.iter().any(|l| l == "Open Overlay Chat"));
        assert!(stage_rows.iter().any(|l| l == "Add to Favorites"));
        assert!(stage_rows.iter().any(|l| l == "Report Stage"));
        assert!(stage_rows.iter().any(|l| l == "Notification Settings"));
        assert!(stage_rows.iter().any(|l| l == "Copy Channel ID"));

        let voice_rows = labels(&overlay_voice_channel_items(
            false, false, false, true, true, false, true, false, true, "All", false,
        ));
        assert!(voice_rows.iter().any(|l| l == "Close overlay chat"));
        assert!(voice_rows.iter().any(|l| l == "Remove from Favorites"));
        assert!(voice_rows.iter().any(|l| l == "Set Channel Status"));
        assert!(voice_rows.iter().any(|l| l == "Unmute Channel"));
        assert!(!voice_rows.iter().any(|l| l == "Notification Settings"));

        // Module 772063: member-application-context-menu.
        assert_eq!(
            menu_aria_label(Target::MemberApplication { guild: 1, user: 2 }),
            Some("User Settings Actions")
        );
        let mod_rows = labels(&member_application_items(true, true));
        assert_eq!(
            mod_rows,
            vec!["Open in Mod View", "-", "Ban User", "Copy User ID"]
        );
        let basic_rows = labels(&member_application_items(false, false));
        assert_eq!(basic_rows, vec!["Copy User ID"]);

        // Module 774448: channel-tab-context.
        assert_eq!(menu_aria_label(Target::ChannelTab(1)), Some("Tab actions"));
        assert_eq!(
            labels(&channel_tab_items(false)),
            vec!["Pin Tab", "-", "Close Tab"]
        );
        assert_eq!(
            labels(&channel_tab_items(true)),
            vec!["Unpin Tab", "-", "Close Tab"]
        );

        // Module 813407: overlay-channel-context (guild text channel).
        assert_eq!(
            menu_aria_label(Target::OverlayChannel(1)),
            Some("Channel Actions")
        );
        let overlay_text = labels(&overlay_text_channel_items(
            true, false, false, "All", true, true,
        ));
        assert!(overlay_text.iter().any(|l| l == dc_intl::t("KWrMk5")));
        assert!(overlay_text.iter().any(|l| l == "Copy Link"));
        assert!(overlay_text.iter().any(|l| l == "Mute Channel"));
        assert!(overlay_text.iter().any(|l| l == "Invite People"));
        assert!(overlay_text.iter().any(|l| l == "Copy Channel ID"));

        // Module 898811: standalone text-context menu (`s285pq`, `Rd/Mko`, `OpuAlK`).
        assert_eq!(menu_aria_label(Target::TextSelection), Some("Text Actions"));
        assert_eq!(
            labels(&text_selection_items("hello")),
            vec!["Search with Google", "-", "Copy"]
        );
        assert_eq!(labels(&text_selection_items("")), vec!["Copy"]);

        // Module 907647: desktop report-to-mod channel context menu (`zp+z/E`, `gFHI3k`).
        assert_eq!(
            menu_aria_label(Target::ModReportChannel(42)),
            Some(dc_intl::t("zp+z/E"))
        );
        let mod_ch = labels(&report_to_mod_channel_items(true, false, true, "All", true));
        assert!(mod_ch.iter().any(|l| l == "Mark As Read"));
        assert!(mod_ch.iter().any(|l| l == "Add to Favorites"));
        assert!(mod_ch.iter().any(|l| l == "Copy Link"));
        assert!(mod_ch.iter().any(|l| l == "Edit Channel"));
        assert!(mod_ch.iter().any(|l| l == "Copy Channel ID"));
        let mod_ch_fav = labels(&report_to_mod_channel_items(
            false, true, false, "All", false,
        ));
        assert!(mod_ch_fav.iter().any(|l| l == "Remove from Favorites"));
        assert!(!mod_ch_fav.iter().any(|l| l == "Add to Favorites"));

        // Module 913525: activity-popout-overflow-popout (`SS9Y6P`, `NgA5vp`, `wum6n2`).
        assert_eq!(
            menu_aria_label(Target::ActivityPopoutOverflow {
                app_id: 1,
                show_device_permissions: true,
            }),
            Some("Activity Actions")
        );
        let act_with_perms = labels(&activity_popout_overflow_items(true));
        assert_eq!(act_with_perms.len(), 3);
        assert_eq!(act_with_perms[2], "Report App");
        assert_eq!(
            labels(&activity_popout_overflow_items(false)),
            vec!["Report App"]
        );

        // Module 945896: standalone native link context menu (`Zow2V5`, `ZYLVKo`, `3zozoR`, `+wbjMW`).
        assert_eq!(menu_aria_label(Target::Link), Some("Image Actions"));
        assert_eq!(
            labels(&link_context_items("https://discord.com")),
            vec!["Copy Link", "Open Link"]
        );
        assert_eq!(
            labels(&link_context_items(
                "https://cdn.discordapp.com/icons/1/a.png"
            )),
            vec!["Copy Image Link", "Open Image Link"]
        );
        assert_eq!(
            labels(&link_context_items("mailto:support@discord.com")),
            vec!["Copy Link", "Copy Email Address", "Open Link"]
        );
        assert_eq!(
            labels(&link_context_items("tel:+15550199")),
            vec![
                "Copy Link",
                "Copy Phone Number",
                "Send Text Message",
                "Open Link"
            ]
        );
        assert!(link_context_items("").is_empty());
    }

    #[test]
    fn resolve_context_user_handles_member_only_and_voice_placeholders() {
        let mut stores = dc_state::Stores::default();
        // Member-only user (not yet inserted in `stores.users`): resolves via guild member store.
        stores.members.apply_member(
            77,
            &serde_json::json!({
                "user": {"id": "9001", "username": "voice_member_only"},
                "roles": []
            }),
            None,
        );
        let found = super::resolve_context_user(&stores, 9001, Some(77), false)
            .expect("member-only user must resolve");
        assert_eq!(found.username, "voice_member_only");
        // DM scope (`guild: None` or `Some(0)`) does not falsely match guild 77 without placeholder.
        assert!(super::resolve_context_user(&stores, 9001, None, false).is_none());
        assert!(super::resolve_context_user(&stores, 9001, Some(0), false).is_none());
        // Completely unknown voice participant still resolves when opened from a voice row.
        assert!(super::resolve_context_user(&stores, 9002, Some(77), false).is_none());
        let placeholder = super::resolve_context_user(&stores, 9002, Some(77), true)
            .expect("voice row placeholder must open menu");
        assert_eq!(placeholder.id, 9002);
        assert!(placeholder.username.is_empty());
    }
}
