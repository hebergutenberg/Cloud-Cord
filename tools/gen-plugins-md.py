"""Writes PLUGINS.md: the status of every plugin an Equicord backup enables, and for each ported plugin its settings
compared with the original's, setting by setting.

Usage: python tools/gen-plugins-md.py <equicord-backup.json> <Equicord checkout> PLUGINS.md

Reads the backup only for plugin names and enabled flags (never setting values or the data store), the Equicord
checkout for each plugin's source, description and settings (`definePluginSettings`), and `app/src/plugins/registry.rs`
for the ported settings. It fails (exit 1) when a ported plugin misses an original setting without a reason below,
has a setting the original does not, or when a plugin that is not ported has no reason of its own.
"""
import json, os, re, sys

BACKUP, CHECKOUT, OUT = sys.argv[1:4]
ROOT = os.path.join(CHECKOUT, 'src')
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

backup = json.load(open(BACKUP, encoding='utf-8'))
enabled = sorted((k for k, v in backup['settings']['plugins'].items() if v.get('enabled')), key=str.lower)

# Plugins renamed upstream since the backup (Equicord's `migratePluginSettings`): the backup's name, the new name.
RENAMED = {
    'BetterQuickReact': 'MoreQuickReactions',
    'ExpressionCloner': 'ExpressionManager',
    'TenorGifSearch': 'GifProviderSwitcher',
    'MessageTags': 'CustomCommands',
    # 15f8ecf0 "merge and improve YTAdblock and FixYtEmbeds".
    'FixYoutubeEmbeds': 'BetterYouTubeEmbeds',
    'IloveSpam': 'ILoveSpam',
    'LimitMiddleClickPaste': 'MiddleClickTweaks',
}
# Plugins removed upstream since the backup, with the commit that says why.
REMOVED = {
    'BetterNotesBox': 'removed from Equicord (last seen in dbca8ef2); the private note box is the client\'s own here.',
    'FavoriteGifSearch': 'removed from Equicord in 0001bab8: "now a default Discord feature".',
    'FriendsSince': 'removed from Equicord in 36c7a837: "now a stock Discord feature"; gravecord shows Friends Since '
                    'in profiles.',
    'MoreKaomoji': 'removed from Equicord in d7e6fcd3.',
    'NSFWGateBypass': 'removed from Equicord in 9a3c66ab.',
    'StreamerModeOnStream': 'no longer in the Equicord checkout of 2026-11-14 (added in 9e0aa4b2, since dropped).',
    'Summaries': 'removed from Equicord in 452241cf: "Discord killed this feature".',
    'TimeBarAllActivities': 'removed from Equicord in bcfef05a: "now a stock feature".',
}


def balanced(text, start):
    """The text of the bracketed block that opens at `start` (`{` or `(`), strings and comments skipped."""
    pairs = {'{': '}', '(': ')', '[': ']'}
    stack, i, quote = [], start, None
    while i < len(text):
        c = text[i]
        if quote:
            if c == '\\':
                i += 2
                continue
            if c == quote:
                quote = None
        elif c in '"\'`':
            quote = c
        elif text.startswith('//', i):
            i = text.find('\n', i)
            continue
        elif c in pairs:
            stack.append(pairs[c])
        elif stack and c == stack[-1]:
            stack.pop()
            if not stack:
                return text[start:i + 1]
        i += 1
    return text[start:]


def top_level_entries(block):
    """`key: { ... }` and `key: helper(...)` entries at the top of an object literal."""
    inner, depth, i, out = block[1:-1], 0, 0, []
    while i < len(inner):
        c = inner[i]
        if c in '{([':
            if depth == 0 and c == '{':
                m = re.search(r'(\w+)\s*:\s*$', inner[:i])
                if m:
                    body = balanced(inner, i)
                    out.append((m.group(1), body))
                    i += len(body)
                    continue
            if depth == 0 and c == '(':
                # `key: helper(...)`: the helper's name, for the caller to look up.
                m = re.search(r'(\w+)\s*:\s*(\w+)\s*$', inner[:i])
                if m:
                    out.append((m.group(1), m.group(2) + '('))
            depth += 1
        elif c in '})]':
            depth -= 1
        elif c in '"\'`':
            end = inner.find(c, i + 1)
            i = end if end > 0 else i
        i += 1
    return out


# The plugin authors' names (`Devs` and `EquicordDevs` of src/utils/constants.ts), for the credit column.
CONSTANTS = open(os.path.join(ROOT, 'utils', 'constants.ts'), encoding='utf-8').read()


def dev_names(table):
    start = CONSTANTS.index(f'export const {table} =')
    end = CONSTANTS.index('\n}', start)
    return dict(re.findall(r'^\s*["\']?([\w$]+)["\']?\s*:\s*\{\s*name:\s*"([^"]+)"', CONSTANTS[start:end], re.M))


DEVS = {'Devs': dev_names('Devs'), 'EquicordDevs': dev_names('EquicordDevs')}


def authors_of(block):
    """The names in a plugin's `authors: [...]`: `Devs.x`, `EquicordDevs.x`, `Devs["x"]` or an inline `{ name }`."""
    listed = re.search(r'\n(?: {4}| {2})authors:\s*\[([^\]]*)\]', block)
    if not listed:
        return []
    names = []
    for kind, key, kind2, key2, inline in re.findall(
            r'(EquicordDevs|Devs)\.([\w$]+)|(EquicordDevs|Devs)\["([^"]+)"\]|\{\s*name:\s*"([^"]+)"', listed.group(1)):
        if inline:
            names.append(inline)
        else:
            kind, key = (kind, key) if kind else (kind2, key2)
            names.append(DEVS[kind].get(key, key))
    return names


sources = {}
for dp, dn, fn in os.walk(ROOT):
    for f in fn:
        if not f.endswith(('.ts', '.tsx')):
            continue
        path = os.path.join(dp, f)
        text = open(path, encoding='utf-8', errors='replace').read()
        for m in re.finditer(r'definePlugin\(\{', text):
            block = balanced(text, m.end() - 1)
            # The definition's top level: four spaces in, or two in a file indented by two (LimitlessScreenshare).
            name = re.search(r'\n(?: {4}| {2})name:\s*"([^"]+)"', block)
            if not name:
                continue
            rel = os.path.relpath(path, ROOT).replace(os.sep, '/')
            desc = re.search(r'\n(?: {4}| {2})description:\s*"([^"]*)"', block)
            settings = []
            holder = text
            s = re.search(r'definePluginSettings\(\s*\{', holder)
            # Some plugins keep their settings in a sibling or subfolder file (`settings.ts`, `components/consts.ts`).
            if not s:
                if os.path.basename(dp) not in ('plugins', 'equicordplugins'):
                    for root_sub, dirs_sub, files_sub in os.walk(dp):
                        dirs_sub.sort()
                        for other in sorted(files_sub):
                            full = os.path.join(root_sub, other)
                            if full != path and other.endswith(('.ts', '.tsx')):
                                holder = open(full, encoding='utf-8', errors='replace').read()
                                s = re.search(r'definePluginSettings\(\s*\{', holder)
                                if s:
                                    break
                        if s:
                            break
                else:
                    for other in sorted(fn):
                        if other != f and other.endswith(('.ts', '.tsx')):
                            holder = open(os.path.join(dp, other), encoding='utf-8', errors='replace').read()
                            s = re.search(r'definePluginSettings\(\s*\{', holder)
                            if s:
                                break
            # Settings made from a table of switches (`definePluginSettings(Object.entries(Rules).reduce(...))`,
            # OpenInApp): one BOOLEAN per key of the table, default true.
            computed = re.search(r'definePluginSettings\(\s*Object\.entries\((\w+)\)', text)
            if not s and computed:
                table = re.search(r'const\s+' + computed.group(1) + r'[^=]*=\s*\{', text)
                if table:
                    for key, _ in top_level_entries(balanced(text, table.end() - 1)):
                        settings.append((key, 'BOOLEAN', 'true'))
            if s:
                for key, body in top_level_entries(balanced(holder, s.end() - 1)):
                    # A setting made by a helper of the file (`showTimeouts: opt("...")`, ShowHiddenThings): the
                    # helper's own object gives the type and default.
                    helper = re.match(r'\s*(\w+)\(', body)
                    made = helper and re.search(r'const\s+' + helper.group(1) + r'\s*=[^{]*\(\{', holder)
                    if made and not re.search(r'type:\s*OptionType', body):
                        body = balanced(holder, made.end() - 1)
                    kind = re.search(r'type:\s*OptionType\.(\w+)', body)
                    # A select marks its default option with `default: true`; take that option's value.
                    picked = re.search(r'value:\s*([^,}\n]+?),\s*default:\s*true', body)
                    default = re.search(r'\bdefault:\s*([^,\n]+)', body)
                    default = picked.group(1).strip() if picked else (default.group(1).strip() if default else '')
                    settings.append((key, kind.group(1) if kind else '?', default))
                # Settings the plugin keeps without a settings row (`.withPrivateSettings<RpcConfig>()`, CustomRPC):
                # each field of that interface, kind PRIVATE, no default.
                private = re.search(r'\}\)\.withPrivateSettings<(\w+)>\(\)', holder[s.end():])
                face = private and re.search(r'interface\s+' + private.group(1) + r'\s*\{', holder)
                if face:
                    for key in re.findall(r'^\s*(\w+)\??:', balanced(holder, face.end() - 1), re.M):
                        settings.append((key, 'PRIVATE', ''))
            sources.setdefault(name.group(1), (rel, desc.group(1) if desc else '', settings, authors_of(block)))

# The ported plugins and their settings, from the registry.
registry = open(os.path.join(REPO, 'app/src/plugins/registry.rs'), encoding='utf-8').read()
ours = {}
for m in re.finditer(r'\n    Def \{\n        id: "([^"]+)"', registry):
    block = balanced(registry, m.start() + len('\n    Def '))
    ours[m.group(1)] = re.findall(r'key: "([^"]+)"', block)
idle_src = registry.split('IDLE_SETTINGS')[1].split('];')[0]
# A reason may go on over lines with Rust's backslash-newline, which also drops the next line's indent.
idle = {(a, b): re.sub(r'\\\n\s*', '', why).replace('\\"', '"') for a, b, why in re.findall(
    r'\(\s*"([^"]+)",\s*"([^"]+)",\s*"((?:[^"\\]|\\.)*)",\s*\)', idle_src, re.S)}
# Every entry must be read, or its reason would drop out of PLUGINS.md without a word.
idle_entries = idle_src.count('\n    (')
assert len(idle) == idle_entries, f'IDLE_SETTINGS: read {len(idle)} of {idle_entries} entries'

# How each ported plugin is built here, and its proof.
PORTED = {
    'ImageFilename': 'plugin_hooks/image_filename.rs, plugins/image_filename.rs, media_image.rs, embed.rs: shows the filename (or full URL when `showFullUrl` is enabled or for tenor/giphy/imgur GIF hosts) as a hover tooltip on images and GIFs.',
    'ImageLink': 'plugin_hooks/image_link.rs, embed.rs: `hides_inline_media_content` returns false while active so image and GIF URLs remain visible even when they are the message\'s sole content.',
    'JumpToTop': 'plugin_hooks/jump_to_top.rs, jump.rs, ui.rs: adds a "Jump to Top" button to DM, group DM, and server channel header toolbars (excluding forum posts) that scrolls to the earliest message of the channel (`has_more_before` fetches around the channel id).',
    'KeepCurrentChannel': 'plugin_hooks/keep_current_channel.rs, plugins/keep_current_channel.rs, ui.rs, home.rs, favorites.rs: persists the active place (server channel, `@me` DM channel, or `@favorites`) in `KeepCurrentChannel_previousData` and restores it after `READY` across restarts and account switches.',
    'NotificationVolume': 'plugin_hooks/notification_volume.rs, sounds.rs, dc-voice `sound.rs`: scales UI and notification sound gain independently by `notificationVolume / 100` applied after `min(outputVolume / 100 * volume, 1)`.',
    'ServerSearch': 'plugin_hooks/server_search.rs, ui.rs: adds a Search button above the server rail separator (`ServerListRenderPosition.Above`) that opens the Quick Switcher.',
    'SplitLargeMessages': 'plugin_hooks/split_large_messages.rs, plugins/split_large_messages.rs, ui.rs: splits oversized composer messages at `newlines`, `spaces`, or `characters` UTF-16 boundaries up to the account limit, enforces `splitInSlowmode` / `slowmodeMax` (bypassed with Manage Messages / Manage Channels / Bypass Slowmode), delays chunks by `max(sendDelay, rateLimit + 250ms)`, and restores unsent chunks or copies to clipboard if interrupted. GAP: gravecord already allows pasting text without automatic `message.txt` conversion.',
    'EquibopStreamFixes': 'plugin_hooks/equibop_stream_fixes.rs, plugins/equibop_stream_fixes.rs, go_live.rs, dc-media `screen::{Settings, Overrides}`, `encode`, dc-voice `stream_conn.rs`: unlocks Go Live quality options (`unlockQualityOptions`, `removeResolutionCap` past 720p60), forces preset box dimensions (`forceEncoderSettings`) and unlocked resolution (`preventDownscale`), computes bpp-scaled target/raised max bitrates up to 40 Mbps (`bitsPerPixelPct`, `raiseBitrateCaps`, `minBitrate`), applies explicit GOP/periodic keyframe interval (`keyframeInterval`, 0 leaves encoder default), and disables pacer queue backpressure hold (`preventFramerateReduction`; gravecord already has no idle-silence framerate reduction).',
    'InstantScreenshare': 'plugin_hooks/instant_screenshare.rs, plugins/instant_screenshare.rs, voice.rs, keybinds.rs: automatically starts a Go Live screen share (or call camera when `includeVideoDevices` is enabled and a camera is chosen) once on connecting to a voice channel (not Stage channels, checking `STREAM` permission in guild channels) with `autoDeafen` / `autoMute` priority, persists the chosen `streamMedia` display/window/camera (resetting to first source if missing), registers the optional `INSTANT_SCREEN_SHARE` keybind gated by `keybindScreenshare` and `focusDiscord`, and provides a `Media source to stream` card picker + `toolboxManagement` switch.',
    'ScreenRecorder': 'plugin_hooks/screen_recorder.rs, plugins/screen_recorder.rs, composer_plus.rs, ui.rs: adds Start Recording / Stop Recording to the composer "+" attach menu, opens a source picker with system-audio toggle, captures H.264 video and 48 kHz stereo Opus audio via `dc_media::screen::Worker` + `dc_clips::audio::TrackEncoder`, muxes atomically into a playable MP4 via `dc_clips::mp4::write`, and attaches the recording to the active channel composer. GAP: outputs `.mp4` (H.264/Opus) rather than WebM (`MediaRecorder`).',
    'MoreUserTags': 'plugin_hooks/more_user_tags.rs, plugins/more_user_tags.rs, message_header.rs, ui.rs, dm_profile.rs, profile.rs, profile_other.rs, full_profile.rs, report.rs: adds role and webhook tags (WEBHOOK, OWNER, ADMIN, STAFF, MOD, VC MOD, CHAT MOD) beside names in message headers (`renderMessageDecoration`, cozy pill), the member list (`renderMemberListDecorator`, px pill) and profile popouts/modals (`renderNicknameIcon`) using `dc_state::permissions::member_channel_permissions` and guild ownership, respecting per-tag `text`, `showInChat`, `showInNotChat`, `dontShowForBots`, `showWebhookTagFully` (and hiding owner fallback tags when OWNER is disabled on that surface); `dontShowBotTag` hides Discord\'s APP tag and `noAppsAllowed` renames APP to BOT. `tagSettings` stores an array of per-tag records and also imports Equicord\'s keyed object format unchanged.',
    'TextReplace': 'plugin_hooks/text_replace.rs, plugins/text_replace.rs, plugins.rs `outgoing_send`, ui.rs `content_colored`: applies `stringRules` (with space-padded edge-strip matching and `\\n` escapes) and `regexRules` (`/pattern/flags` or plain global regexes with JS `$` replacement expansion) filtered by `onlyIfIncludes` and `scope` (`myMessages` on outgoing messages outside exempt support/rules channels, `othersMessages` on incoming messages by other authors, `allMessages` in the Rule Tester and everywhere); card adds Rule Tester, inline invalid-regex diagnostics, and Import/Export JSON. GAP: regexes run on Rust\'s linear-time `regex` engine (no look-around or backreferences; unsupported patterns show an error in the rule editor and are skipped).',
    'BetterSearch': 'plugin_hooks/better_search.rs, search.rs: the search bar takes `includeNsfw:`, `mentionEveryone:` (true or false), `repliedToMessageId:`, `repliedToUserId:`, `mentionsRoleId:`, `commandId:` (17 to 20 digits), `embedType:`, `embedProvider:`, `commandName:` (a word) and `slop:` (0 to 100), keys without regard to case, sent as the snake-case query parameter (`include_nsfw=true`); an answer that does not match stays in the searched text. The keys join the Filters list without icon or label, as the original adds them.',
    'FakeNitro': "plugins/fake_nitro.rs, plugin_hooks/fake_nitro.rs, go_live.rs `Account::can`, ui.rs, ui/stickers.rs, ui/files.rs, ui/embed.rs, ui/picker/nitro_packs.rs, ui/destructive.rs: the stream quality part (`enableStreamQualityBypass`) and the emoji and sticker bypasses. `canStreamQuality` answers yes, so the Go Live table (module 753070) is open whatever the account and the server's boosts, as the original's two patches (`canStreamQuality:()=>true` and the table without `guildPremiumTier`): no Nitro wheels or upsell on the choices, Gaming resolves to 1440p 60 and Screenshare to Source 15, and the share is sent as the pinned client sends it for Nitro (the preset's box or Source, up to 9 Mb/s). Unlike LimitlessScreenshare nothing off the official table is offered. The emoji and sticker bypasses rewrite an outgoing custom emoji, or a staged guild sticker, the account may not use into its CDN link (`enableEmojiBypass`, `enableStickerBypass`, sized by `emojiSize` and `stickerSize`, optionally a masked link labelled by `hyperLinkText` with `useEmojiHyperLinks` and `useStickerHyperLinks`, after the Hold on! question unless `disableEmbedPermissionCheck`), stop the emoji and sticker pickers locking those items, and draw an incoming link back as the emoji or sticker, with its image embed and GIF upload hidden (`transformEmojis`, `transformStickers`, `transformCompoundSentence`). GAP: an APNG sticker goes out as its still `.png` link, where the original turns it into a GIF upload; `canUseHighVideoUploadQuality`, client themes and app icons are not built; the emoji model keeps no role-subscription or managed flag, so those two branches of `canUseEmote` always take the plain path; whether Discord's servers hold a free account to a lower quality is not known.",
    'NotificationTitle': 'plugin_hooks/notification_title.rs, notifications.rs: a desktop notification (and the overlay\'s text toast, which takes the same title) is titled with the author\'s name (server nickname or DM name), "{author} replying to {repliedAuthor}" for a reply with its replied message, and outside a one-to-one DM a second line `(#channel, Server)`, `("thread" in #parent, Server)` or `(Group)`.',
    'AutoDNDWhilePlaying': 'plugin_hooks/auto_dnd_while_playing.rs, running_games.rs: when the running games change (`RUNNING_GAMES_CHANGE`), with a game running and a status that is neither `statusToSet` nor Invisible the status is kept and `statusToSet` written to the account; with none running the kept status comes back. A status you change meanwhile is not overwritten (`handleUserSettingsChange`).',
    'CopyEmojiMarkdown': 'context_menu.rs, plugin_hooks.rs: "Copy Emoji Markdown" (the copy glyph before it) at the end of the expression picker\'s menu for a server emoji copies `<:name:id>` (`<a:...>` when animated, a `~N` suffix dropped) with the toast "Success! Copied emoji markdown.". `copyUnicode` is read, but as in the original the menu only shows for emojis with an id, so it never applies.',
    'VoiceChatDoubleClick': "plugin_hooks/voice_chat_double_click.rs: a voice or stage channel's row in the channel list joins on the second click within 500 ms (`schedule`), at once when you are already in it; the count is per channel. A mention of a voice or stage channel in a message also acts on the second click (`shouldRunOnClick`, a second click within 500 ms here), and the Active Now section's channel name opens the channel without joining it (`goToChannel`).",
    'BlockKeywords': "plugin_hooks/block_keywords.rs: a message whose text, or an embed's title or description, matches `blockedWords` (split at commas outside `[...]` and `{n,m}`; whole words, or regular expressions with `useRegex`; `caseSensitive`) folds into the blocked messages row as if its author were blocked; with `ignoreBlockedMessages` a new matching message is dropped before the stores take it (no unread, no notification). With NoBlockedMessages such messages are suppressed too. A pattern the regex engine here refuses (look-around, back-references) matches nothing, and `\\b` also counts Unicode letters.",
    'CharacterCounter': "plugin_hooks/character_counter.rs: `count/max` (UTF-16 units, the account's limit) at the bottom right of the message box while it holds text, 12px, 4px from the bottom and 11px from the right, `selected/` in `--brand-500` before it while text is selected; `colorEffects` colours it `--text-muted`, `--yellow-330`, `--orange-330` or `--red-360` at 50, 75 and 90% of the limit (else `--primary-330`). Waiting: the second patch, which removes the Nitro message-length upsell, belongs to the Nitro surfaces another branch is changing.",
    'SendTimestamps': 'plugins/outgoing_text.rs: with `replaceMessageContents`, a time in backticks in a message being sent (`` `17:59` ``, `` `3:51 PM` ``, `` `0:13PM` ``) becomes `<t:unix:t>` for that time today, or tomorrow once it has passed (`parseTime`), before WriteUpperCase. The chat bar button (calendar, "Insert Timestamp", before SilentMessageToggle\'s) opens the Timestamp Picker (plugin_hooks/send_timestamps.rs): a date and time field typed as `YYYY-MM-DD HH:MM` (the original\'s `datetime-local` input; empty is now), the nine formats as stamps in a three-column grid, the raw markdown, Copy (with its toast) and Insert (into the message box, with a space).\'',
    'NoBlockedMessages': "plugin_hooks/no_blocked_messages.rs: the message list (`filterStream`) leaves out messages whose author, whose command's user (`interaction.user`) or whose prefix command's author (a bot's reply) is blocked, or ignored with `alsoHideIgnoredUsers`; `defaultHideUsers` hides them and folds those of `overrideUsers` as the client does (off, the other way round); `hideBlockedUserReplies` does the same to replies to such messages; AutoMod's messages stay with `allowAutoModMessages`; a date or new-messages divider left last goes. A new message that is hidden, or suppressed with `disableNotifications`, is dropped before the stores take it (`disableNotification`), so it neither shows nor counts as unread or notifies. GAP: BlockKeywords' `ignoreBlockedMessages` (BlockKeywords not ported) and the thread starter's regrouping.",
    'WriteUpperCase': 'plugins/outgoing_text.rs: a message being sent (not an edit) has each sentence (split after `.`, `!` or `?` and any closing quotes or brackets) start with a capital unless it starts with one of `blockedWords` (split at ", ", ignoring case).',
    'Unindent': 'plugins/outgoing_text.rs: a code block is drawn without the indentation its lines share (tabs as four spaces), and a message being sent or edited has each fenced block of more than one line unindented below its first line (`onBeforeMessageSend`, `onBeforeMessageEdit`, after ClearURLs and MoreCommands).',
    'UserVoiceShow': 'plugin_hooks/user_voice_show.rs: a speaker after the name of someone in a voice channel you may see, in the member list and the DM list (`showInMemberList`), message headers (`showInMessages`) and after the name in the DM sidebar\'s profile, the profile popout and the full profile (`showInUserProfileModal`): the locked speaker where you may not connect, else deafened, muted or plain by their state, 16px in `--interactive-icon-default` (hover `-hover`); its tooltip "In Voice Chat", the channel, the speaker and the avatars of who is in it (at most 13); a click opens the channel after 250 ms, a double click joins it (or "You cannot join the user\'s Voice Channel"). GAP: the Friends list button.',
    'InviteDefaults': "invite.rs: the Create Invite modal opens with `inviteDuration`, `maxUses` and `temporaryMembership` (the original's `maxAge`, `maxUses` and `temporary`) in place of 30 days, no limit and off, and its first link is asked with them.",
    'ReplyPingControl': "plugin_hooks/reply_ping_control.rs: a new message (`MESSAGE_CREATE`) that someone else wrote in reply to a message of yours the store holds pings you or not by the plugin's rules: never from `replyPingBlacklist`, always from `replyPingWhitelist` or with `alwaysPingOnReply`, otherwise never (you join or leave its `mentions`). The original changes the message as the MessageStore receives it; here the event is changed before every store takes it, so the highlight, the badges and the notification agree. The whitelist box is not greyed out while `alwaysPingOnReply` is on (`disabled`).",
    'PinIcon': "ui.rs (`content_colored`): a pinned message's content box gets the 16px pin glyph at its top right (`position: absolute; right: 0; top: 0` in `.messageContent`, which is `position: relative`), in the content's text colour.",
    'NoServerEmojis': 'autocomplete.rs: the emoji autocomplete (and the `+:emoji:` reaction list, which searches the same way) skips server emojis by `shownEmojis`: every one ("onlyUnicode"), the other servers\' ("currentServer"), or none ("all").',
    'NoSystemBadge': 'notifications.rs, tray.rs: `setBadge` does nothing (no taskbar overlay count is set while on) and `setSystemTrayIcon` does nothing (the tray keeps the plain icon: no unread, connected, speaking, muted or deafened icon); the tray menu still follows the call.',
    'CopyUserMention': 'context_menu.rs: "Copy User Mention" pushed onto user and DM menus (before CopyUserURLs\' row, in the plugins\' order), the at-sign glyph before the label and as the row\'s icon; copies `<@ID>`.',
    'SilentTyping': "plugin_hooks/silent_typing.rs: the typing notice (`startTyping`) is not sent where a location is explicitly disallowed (with `defaultHidden` everywhere but `disabledLocations`, else only `enabledLocations`; nowhere with `enabledGlobally` off) and not implicitly allowed (the voice channel you are in with `alwaysEnableInActiveVoiceChat`, or within the server or DM threshold after your last editable message). The chat bar button after SilentMessageToggle's (the keyboard at 1.2 times, struck through in `--status-danger` while typing is hidden here) shows where the rule comes from and runs the left, middle and right click actions (toggle globally, the channel or the server in the list, or open the plugin card). `chatContextMenu` adds the Silent Typing submenu before Send Message Button in the text area's menu with its six checks; `/silent-typing` toggles a location and sets the switches (its `chat-bar-indicators` option changes nothing, as in the original). `hideChatBoxTypingIndicators` empties the typing line and `hideDmListTypingIndicators` the DM and group rows' typing pills; `hideMembersListTypingIndicators` has nothing to hide, as the member list here draws no typing indicator.",
    'CustomIdle': 'plugin_hooks/custom_idle.rs, idle.rs `Limit`: the idle limit is `idleTimeout` minutes (never at 0, in 1-minute steps where the original\'s slider is free) and the AFK limit loses its ten-minute cap; with `remainInIdle` coming back keeps the account idle and queues the notice bar\'s "Welcome back! Click the button to go online. Click the X to stay idle until reload." with Exit idle, which goes online; closed, it comes back on the next ten-second beat with activity, as the original\'s `handleOnline` does.',
    'BetterPollDetails': 'poll.rs: the model returns `canShowVoteCounts:true` after `canTapAnswers` is worked out, so an open poll shows its counts, percentages and bars before you vote while its radio buttons or checkboxes still take a vote; the Show results link (`tertiaryAction`) is gone.',
    'AlwaysExpandProfiles': 'profile.rs: whatever opens a profile popout (a name, an avatar, a member row) opens the full profile instead, as the patched popout calls its `openUserProfileModal` at once; your own opens the profile editor where the full profile would.',
    'MessageLoggerEnhanced': "plugin_hooks/message_logger_enhanced.rs, plugins/message_logger_enhanced.rs, on MessageLogger's base (plugin_hooks/message_logger.rs: its dispatch look, keep decision, restore and Clear): a log of deleted, edited and ghost-pinging messages kept on disk across restarts (MessageLoggerData/messages.json beside the data folder, written off the UI thread with a rename; the original's IndexedDB). It sees every message of a loaded page (the start cache keeps the page as the server sent it) and, from the gateway, every DM message and every server message of an open channel, plus other servers' with cacheMessagesFromServers or when whitelisted (cacheSentMessages, at most cacheLimit); a message the stores hold but the cache missed (loaded before the plugin was on) is taken from the stores, as the original falls back on MessageStore. A delete is logged as Deleted, or Ghost Pinged when it mentioned you or everyone; an edit as Edited with its earlier texts; shouldIgnore decides (ephemeral, ignoreSelf, alwaysLogDirectMessages, ignoreBots and ignoreWebhooks unless the author is whitelisted, ghost pings kept, then the author's and channel's lists, alwaysLogCurrentChannel, any whitelisting, a server message only the cache saw, any blacklisting with MessageLogger's ignoreUsers/ignoreChannels/ignoreGuilds, the muted switches); a delete it ignores also leaves the chat (mlDeleted). saveMessages off keeps nothing new. saveImages: a deleted message's attachments within attachmentSizeLimitInMegabytes, of the listed attachmentFileExtensions (the blocked types never) and on Discord's CDN are fetched (the proxy address, then the original once) and saved as <attachment id>.<ext> in imageCacheDir (default MessageLoggerData/savedImages; an imported Equicord backup's folder is used as it is); a re-added picture is drawn from its file, its links stay Discord's. With MessageLogger on, a loaded page gets the logged deleted messages of its stretch back (reAddDeletedMessages), drawn deleted by MessageLogger with their saved pictures, and its messages their logged edits; with MessageLogger off the log is kept and shown in the log view only. messageLimit drops the oldest past it, timeBasedCleanupMinutes drops server messages older than that at most once a minute (the open channel spared with preserveCurrentChannel), clearLogsOnRestart empties it at start, permanentlyRemoveLogByDefault makes MessageLogger's Clear Message History remove the record too. The log view (LogsModal, opened from the title bar's Open Logs button with ShowLogsButton, the card and the menus): Deleted, Edited and Ghost Pinged tabs, the filter (from:, user:, in:, channel:, server:, guild:, message:, has:attachment/image/video/embed/link, before:, after:, around: and words, ! negating), messages grouped as the chat groups them with their pictures, edited ones with their earlier texts above, deleted ones in MessageLogger's red, From ... with ShowWhereMessageIsFrom, messagesToDisplayAtOnceInLogs at a time with Load More, Sort Oldest/Newest First (stored as sortNewest), Clear Visible Logs and Clear All Logs with their questions, No results in ... and the empty log's Import Logs, and a right-click menu per message (Jump To Message, Open user profile, Copy Content, Copy User ID, Copy Message ID, Copy Channel ID, Copy Server ID, Delete Log); Escape closes the menu, the question, then the view, and the view counts as a modal for the key layer. The message, channel, person, server and group DM menus end with a Message Logger submenu: Open Logs, Open Logs For Server/User/Channel, Blacklist/Whitelist (or Move to, Remove From) Server/User/Channel, and on a logged message Remove Message (Permanent) or Remove Message History (Permanent). The card's own section: the image and logs folders with Browse, Open Logs, Import Logs, Export Logs (the original's {\"messages\": [...]} file), Open Image Cache Folder, Clear Logs with its question. With both on, a delete is kept in the chat only when both keep it; ghost pings are logged even when MessageLogger lets them go. At the defaults MessageLogger ignores bots and this plugin does not, so a bot's deleted message leaves the chat yet is logged and comes back red after a restart, as with the original. GAP: the submenu's Folder rows (a server folder's menu); the folder selector does not move pictures already saved; saved videos and audio stay saved but are drawn from Discord's address; a log's message draws its text and pictures, not embeds or reactions (and a message taken from the stores keeps no embeds); the log is read on the UI thread the first time the plugin needs it (one file).",
    'KeywordNotify': "plugin_hooks/keyword_notify.rs, plugins/keyword_notify.rs: a message that matches a keyword entry gets you added to its mentions before the client sees it (`m.mentions.push`), so the client's own mention path gives the mention highlight, the unread mention count and the desktop notification and sound by the notification settings; this for MESSAGE_CREATE and MESSAGE_UPDATE, and for loaded pages (LOAD_MESSAGES_SUCCESS: highlight only). An entry matches by its expression (Ignore Case adds `i`) on the content, then each embed's description, title, fields' values and names, through applyKeywordEntries' rules: the whitelist (channel, author or server id) lets only its ids through, the blacklist leaves its ids out, on both the List priority decides, Ignore Bots leaves bots out unless whitelisted; the older listIds/listType form is read as the original moves it, and entries without Ignore Bots take the hidden ignoreBots setting. A matching message by someone else is logged, newest first, at most amountToKeep, kept across restarts (storage plugin-keyword-notify-log, written once per event or loaded page and only when the log changed). The Inbox gets a Keywords tab after Scheduled: each logged message under its channel with Jump to Message and Mark As Read, its first match highlighted (`.highlight`, yellow 300 at 30%), and Clear All (the double check) in the header. The entries are edited in the card's own section (KeywordEntries): a Keyword Entry N fold per entry with its expression box and delete button, Ignore Case, Ignore Bots, Whitelist and Blacklist with Add ID and a box with delete per ID, List priority (Advanced), and Add Keyword Entry; stored as plugin-keyword-notify-entries. The original's Mark As Read only hides the message until the next start (its discardMessage is never called); here it leaves the stored log too. GAP: expressions run on Rust's linear-time `regex`, so look-around and back references match nothing.",
    'QuickReply': "plugin_hooks/quick_reply.rs, keyboard/focus.rs: Ctrl+Up and Ctrl+Down (Cmd on a Mac; not with Alt or the Windows key) reply to the previous or next message of the open channel and Ctrl+Shift+Up/Down edit the previous or next of your own, through the key layer before the official table (also while the composer has focus; left alone under a modal or settings layer). The first press takes the newest message, each next one steps from the message being replied to or edited (a reply or edit started another way counts too); past the newest the reply is cancelled or the edit ended. Deleted (MessageLogger), not replyable, ephemeral and unsent messages are passed over, and with ignoreBlockedAndIgnored those of blocked or ignored people. shouldMention sets the reply's mention (its Follow NoReplyMention choice mentions, as the original without that plugin, which is not built in). The composer takes focus for a reply, the edit box for an edit, and the list scrolls only when the message is out of view, without a flash. In a server channel where you cannot send, the key does nothing.",
    'VoiceMessageTranscriber': 'plugin_hooks/voice_message_transcriber.rs, plugins/voice_message_transcriber.rs: a Transcribe Voice Message button after a voice message\'s controls. Without embed it opens Transcription Options (Audio Language: Auto Detect or one of Whisper\'s 99 languages, with a search box; Action: Transcribe or Translate to English; Start), then Voice Message Transcription (or Translation): Downloading Audio..., Processing Audio..., Loading Model..., Transcribing..., the text as it grows, Show/Hide Timestamps (`[mm:ss - mm:ss]` per chunk) and Copy Text, or Transcription Failed with the reason and Retry. With embed the button opens a box under the player instead (maintainHorizontal keeps it to the player\'s width): the status dot and title, the timestamps, copy and close buttons, Retry. The audio is the player\'s own decoded file (loaded if it was not), brought to 16 kHz mono with a windowed-sinc low-pass off the UI thread, and handed to the transcription engine off the UI thread; legacy model names read as their new ones (`migrateLegacyModel`). The card shows the chosen model and its download size and \\"Delete all cached files (N MB)\\" for the model folder. GAP: the app has no on-device speech model runner, so every transcription ends in Transcription Failed (\\"No on-device speech model runner is built into this app yet\\"); what remains is a Whisper runner behind the `Engine` trait: the encoder and decoder ONNX graphs on a runtime the app can carry (tract 0.21 is already in the tree for DeepFilterNet but is not proven to load Whisper), the 80-bin log-mel features, the tokenizer\'s byte-level decoding, greedy decoding with timestamp tokens and language detection, the compression-ratio retry, and the model files downloaded on demand by a settings button; selectedModel, useGpu and quantized wait for it.',
    'Streaks': 'plugin_hooks/streaks.rs, plugins/streaks.rs, plugin_hooks/service_auth.rs: a flame and the day count (tooltip "N day streak") after the name of a person\'s messages (in a DM; elsewhere with showOutsideDMs; your own DM messages show the other person\'s with showOnSelf) and in their row of the direct messages list (`renderMemberListDecorator` type dm), in the tier\'s colour from the seven colour settings (100/60/45/30/14/7/1 days) while both of you wrote today (`didUserSendToday` on the activity dates, else the day\'s flags), grey otherwise. The streaks come from the service (`GET /api/streaks` with the service\'s token, once per account at the start and after signing in); a DM message (`MESSAGE_CREATE`, not a bot\'s) is reported (`POST /api/streaks/{recipient}` with the sender and this machine\'s time zone) until both sides are in today or when the service has another time zone for you. The card\'s account component: "Log In to Streaks API" opens the client\'s own OAuth2 consent modal for the service\'s application (`identify`, its redirect), whose code is traded at `AUTHORIZE_URL?code=` for `access_token`, kept per account in the system credential store (never storage.json, a backup or a log; the old backup\'s vc-streaks-auth is not read); "Log Out of Streaks API" forgets it. A 401 forgets the token with "Streaks authorization expired. Reauthorize in the Streaks plugin settings.". GAP: `backfillRecentActivity` (today\'s messages of each streak DM read back at the start and reported) and `reauthorize` (a silent grant renewing a refused token) are left out, signing in stays the user\'s own act; `migrate` has nothing to move here; a day in another person\'s time zone is taken as this machine\'s date or UTC\'s (the app has no time zone database).',
    'Decor': 'plugin_hooks/decor.rs, plugins/decor.rs, plugin_hooks/service_auth.rs, net.rs `Request::PluginService`, oauth.rs `oauth_begin_caller`: everyone\'s Decor decoration is read from the service\'s public list (`/api/users?ids=[…]`, no sign-in, one call of at most 100 people at a time, each person at most once in four hours and again when their full profile opens; a failed call keeps what was known) and drawn over the avatar wherever the app draws avatar decorations (member list, Active Now, profile popout, full profile) in place of the person\'s own, from the service CDN\'s still PNG (`getDecorAvatarDecorationURL`, `a_` dropped), fetched and decoded off the UI thread; the CDN and the OAuth2 application come from `baseUrl`\'s `/api/config` (hidden setting). Choosing your own: the card\'s DecorSection (Change Decoration, Remove Decoration while one is chosen, the Profiles link) and a Decor tile after Avatar & Decoration in the profile editor (with the remove button); without a token they first open the client\'s own OAuth2 consent modal for Decor\'s application (`identify`, the service\'s redirect; 610056\'s `callback`), whose code is traded at the redirect with `client=vencord` for the token, kept per account in the system credential store (never storage.json, a backup or a log; the old backup\'s decor-auth is not read). Change Decoration: None, your decorations (pending review at half opacity and not choosable; a right click: Copy Decoration Hash, Delete Decoration for your own with its confirmation), Create (\\"You already have a decoration pending review\\" while one is), the public presets with name and description, the preview with \\"Part of the … Preset\\", the alt text, \\"Created by @…\\", Copy Preset ID, Discord Server (the server when you are in it, else its invite), Log Out with its confirmation, Cancel and Apply (`PUT /users/@me/decoration`, your avatar shows it at once). Create asks the guidelines once (\\"Hold on\\", `agreedToGuidelines`), then Create Decoration: the guidelines card, File (Browse, PNG/APNG, previewed on your avatar), Name, the server card, Submit for Review (multipart upload). A 401 forgets the token. GAP: chat messages and the account panel draw no avatar decorations in the app yet, so neither does Decor there; the presets\' author avatars (`UserSummaryItem`); decorations are drawn still as the app draws every decoration.',
    'LimitlessScreenshare': "plugin_hooks/limitless_screenshare.rs, plugins/limitless_screenshare.rs, dc-media `Resolution::Custom` and `Settings::unlocked`: `canStreamWithSettings` answers yes, so every Go Live choice is open whatever the account (no Nitro wheels or upsell on the choices; Gaming and Screenshare resolve to their top pairs, 1440p 60 and Source 15). The picker's Screen Resolution and Frame Rate menus and the running stream's Stream Quality menu get a slider (3p up to Max Resolution, in 10p steps with Round Resolution; 1 up to Max FPS) above the plugin's preset lists in place of the official ones (`OptionsRange`, `SettingsRange`). A choice off the official table is sent as it is: the capture is scaled to that height (16:9 box, never upscaled, at most 4K) and the encoder runs at that rate (up to 240), with the official bitrate rule; while the plugin is on such a stored choice is read back, while it is off it falls back to the pinned defaults. The Stream Quality slider restarts the stream at most once a second (`COOLDOWN_MS`). The presets (`resolutions`, `fpss`) are edited in the card's own section: chips with Delete (Source stays) and a digits-only box with the add button, `Must be >3` / `Must be >1` as the original.",
    'GifMaker': "plugin_hooks/gif_maker.rs, plugins/gif_maker.rs: \"Make GIF\" ends a message's menu (a message with a picture or video attachment, a .gif link, or an embed's GIF, video or picture: `getMediaInfo`) and the Image Actions menu of a picture or video link; \"Edit GIF\" ends the GIF picker's menu. The dialog \"Make GIF\" shows the GIF as it will be sent and Captions (None; Caption: its text and Font size 10 to 100, a white band over the picture with the words wrapped and centred; Bubble: the original's speech bubble, its tip placed by a click on the preview, Tip Base 0 to 80%) and Dimensions (Width and Height, 32 to 1024; the start size is the media's fitted into Max Width x Max Height, else the last one). The GIF is made off the UI thread 300ms after the last change and a newer change stops it: a still picture as one frame, an animated GIF or WebP frame by frame at its own delays, an H.264 video sampled 30 times a second, at most 200 frames, each stretched to the size, the caption drawn with tiny-skia from the app font's outlines, and encoded as it is made (one frame held). Send puts export.gif in the open channel's message box and closes; Export saves it into Downloads. Every change is stored as the original's hidden settings. The media is the full file once loaded, else the picture the chat or picker already shows. GAP: the caption is set in gg sans in place of the original's Google fonts; WebM and QuickTime videos are not decoded (H.264 MP4 only); the source has no crop or frame range, so neither has the port.",
    'BetterFolders': "plugin_hooks/better_folders.rs: while a folder is open its servers leave the rail (which draws the open folder's header and strip alone) and are drawn in a 72px column beside the rail (`FolderSideBar`): the folder's icon and its tinted strip over its servers as Show Folder Icon says (Never, Always, When more than one folder is expanded), several open folders one under the other in the rail's order; the column slides open and shut over 200ms with Sidebar Animation, is not drawn while no folder is open, and the user panel and the channel list's resize handle move with it. Keep Icons draws the open folder closed in the rail (its small icons). Clicking the column's folder icon closes the folder, its right click opens the folder's menu. Rules (`CHANNEL_SELECT`, `TOGGLE_GUILD_FOLDER_EXPAND`, the Home button, `LOGOUT`): Force Open, Close Server Folder, Close All Folders (a server outside folders, or Home), Close Others, Close All Home Button, every folder closed at log out. GAP: servers in the column cannot be dragged (drags start and drop in the rail only).",
    'Experiments': "plugin_hooks/experiments.rs, plugins/experiments.rs, plugins/experiments_table.rs (written by tools/gen-experiments.py from the pinned modules: 27 legacy and 250 apex experiments): the developers' \"Staff Only\" section after Games & Apps (module 158935 `DEVELOPER_SECTION`) with the Experiments page (`SS`): the original's warning card, the search (module 96919 `oC`: the rows matching the most words first), every registered experiment, overridden ones first, then the newest `YYYY-M`, then by title (`R3`); a row (title, name, User or Guild) opens to Bucket Override or Variant Override (module 271478) with its options (legacy: Not Eligible, Control Bucket, \"Treatment N: label\"; apex: \"Variant N\"), Clear Override while one is set, the current assignment without the override (\"Currently assigned to bucket/variant N\", \"Currently unassigned\", or the guilds' \"N guilds in bucket B\"), the no-config warning, and More Details (the server's and the override's descriptor). Overrides are stored (`plugin-experiments-overrides`) and given to the account's experiment stores (the override layer ported in d9417013) while the plugin is on; turned off, they are taken away. GAP: the Developer Options page (logging, overlays, tracing) and the developer flag's other effects (experiment and playground link embeds, the dev menu); apex guild experiments (the app keeps no apex guild assignments, so their override is stored but acts on nothing); the server's experiment metadata (titles of apex experiments are their names, as the official page shows unregistered metadata); Recent Exposures (no exposures are tracked); the Installation ID line; the override select is a list rather than a dropdown.",
    'Quoter': "plugin_hooks/quoter.rs, plugins/quoter.rs: \"Quote\" ends a message's menu (a message with text, a group of its own as `children.push` places it) and opens \"Catch Them In 4K.\": the quote picture drawn as the original's `createQuoteImage` (1200x600 on black, the author's avatar over the left 600x600 at 512 when loaded, else the chat's file, the grayscale pass as `saturation` with white, the black fade from x 200 to 600, the quote centred in the right half at the largest size from 42 down to 18 that fits 480 high, user mentions as @username, custom emojis as their pictures or a square, \"- name\" and \"@username\" under it, the watermark in the corner), drawn off the UI thread with tiny-skia from the glyph outlines of the app's own font; switches Grayscale, Save as GIF and Show Watermark with its text (32 characters), each stored when changed (the original's hidden settings); Export saves `<preview> - <username>.png|gif` into Downloads under a free name, Send puts it in the open channel's message box as an upload and closes. GAP: the quote is set in gg sans (regular, italic for the author) instead of the original's Google fonts at weight 300; glyphs gg sans lacks (emoji, CJK) draw its missing-glyph shape; no kerning. The watermark's default reads Made with Gravecord (the original names its own mod).",
    'BetterGifAltText': "plugin_hooks/better_gif_alt_text.rs: `altify` where the app shows or exposes alt text: a GIF attachment (or one without a content type) with no description of its own gets \"GIF - <words of its file name>\" in the viewer's View Details \"Description (Alt Text)\" row (module 2323, the zoomable image's props the original patches) and as the accessible name of its tile; a GIFV embed's accessible name (module 265705 `E`, `aria-label`) reads \"GIF - <words of its page address>\". Names lose their digits and `.gif`, split at `,-_ ` and keep 20 words and 300 UTF-16 units, as the original's. Change from the original: the address's query and fragment are left out (attachment addresses now end in a signed `?ex=&is=&hm=` that would end up in the words). The accessible names were ported first (0228bfa0). GAP: the ALT button and its popout keep the sender's description only (read in modules 548146 and 383055, not run: `tp` decides on the mosaic item's own `alt`, while the original changes the props of the zoomable image inside it); image embeds other than GIFV have no accessible name here, so the original's patch of every zoomable image without a content type has no place.",
    'BetterAudioPlayer': "plugin_hooks/better_audio_player.rs, plugins/better_audio_player.rs: a canvas over the audio player (module 153440 type AUDIO: the attachment card and the audio embed), drawn while it plays from the player's own decoded samples through an AnalyserNode of the original's (fftSize 2048, Blackman window, smoothing 0.8, -100 to -30 dB, byte scaling as the Web Audio specification gives it), the window ending at the heard position; drawOscilloscope (three-fold swing, one colour for the whole line, the last point's, as the original strokes once) and drawSpectrograph (bars of width/1024 every width/1024 + 0.5 px, the low bins that fit, scaled to the loudest, a vertical gradient unless solid); when it stops the last frame stays, and a player that never played draws nothing; no work while not playing. Colours read as `R, G, B` or `#RRGGBB`, anything else as the default (the original's toast and rewrite of the text are not ported). The original's 12 MB cap is not ported: it guards its second download of the file into memory, and here the samples are the player's own. The analyser reads the samples before the player's volume.",
    'BetterPlusReacts': "plugin_hooks/better_plus_reacts.rs: the send path's `+:emoji:` rule (ui/send_rules.rs, module 751258) takes more pluses, one per message back (`+:x:` the newest, `++:x:` the one before; no plus is no message, so `:x:` is sent as written), and the composer's Add reaction list opens for a first word of several pluses; choosing an emoji there keeps the typed pluses, so it reacts to the message they pick.",
    'FullSearchContext': "plugin_hooks/full_search_context.rs: a right press on a search result opens the chat's full message menu (761304) for the result's own message and channel instead of the search's short one (847342), with Copy Author ID after Copy Message ID in developer mode; Reply and Edit first open the result's channel at the message. GAP: a result from a voice channel's chat opens the channel's call view, where the chat panel (and so the reply bar) is not open.",
    'SedEnhanced': "plugin_hooks/sed_enhanced.rs, plugins/sed_enhanced.rs: the send path's `s/find/replace` rule (ui/send_rules.rs, module 751258) takes the original's wider pattern (separators `/|$#@!`, the closing one optional, modes `rgmisudyv`), edits the message replied to when it is yours (a reply to someone else's sends nothing) or else your last editable message; `r` (inverted by regexByDefault) makes the find a regular expression with `gmisudyv` as flags, `g` changes every match, JavaScript `$` forms expand, a pattern that does not compile sends nothing, an empty result without attachments deletes. GAP: expressions run on Rust's linear-time `regex`, without look-around or back references (such a pattern sends nothing).",
    'ShowHiddenThings': "plugin_hooks/show_hidden_things.rs: showTimeouts drops the moderator test of the chat timeout clock (showCommunicationDisabledStyles, 549587), showInvitesPaused the Manage Server test of the rail tooltip's Invites paused line (347951 `Fi`, read only while paused), showModView makes the Mod View gate (985925) answer yes in every server, so the user menu offers Open in Mod View everywhere. The pinned pieces were ported in 1ee62c8d. GAP: the user popout's Mod View button (348434, `PRESS_MOD_VIEW`, which the original also shows on yourself) is not ported, so that part has nothing to act on; the highest-role fix is not needed here (Mod View reads the member's roles itself).",
    'ValidReply': 'plugin_hooks/valid_reply.rs: the pointer entering a reply\'s "Message could not be loaded" bar (448368, ported in 1ee62c8d) fetches GET /channels/<c>/messages?limit=1&around=<id> once at a time; the first message of the answer is the reply\'s message and the bar shows it, another one means it is gone and the bar reads "Original message was deleted"; a failed fetch changes nothing. The fetched message is kept for the bar only.',
    'AltKrispSwitch': "plugin_hooks/alt_krisp_switch.rs: the voice panel's Noise Suppression popout switch turns the suppressor off to None instead of Standard (shouldCancelSuppression drops the popout's Standard dispatch); the suppressor here is DeepFilterNet in Krisp's place, so the switch goes between None and DeepFilterNet. The settings page's select is unchanged, as the original only acts on the popout's section.",
    'ClipUpload': "plugin_hooks/clip_upload.rs + plugins/clip_upload.rs: the composer's + menu ends with Upload Clip File (CloudUploadIcon), which opens the original's dialog: Select File (MP4/M4V up to 500 MB) and Parse clip metadata from file (the clip box's game name, users and game id fill Title, Participants and Game/Application when empty), File name, Title, Participants (friends who are not bots, by label, with the consent line), Created at (datetime-local, Created at must be a valid date.), Message, Game/Application (games running, seen and candidates, or a custom id) and Spoiler/Remix/Thumbnail; Upload stamps a copy with the empty clip box (dc_clips::mp4::replace_metadata, the box updateClipMetadata writes), reserves it with is_clip and the clip fields, puts it and sends the message with the pending reply's reference (Checking clip file. / Clip uploaded. / the error toast). GAP: the FFmpeg conversion retry on not a valid clip (no FFmpeg here: a refused file ends with the original's not compatible text), the clip button on a clip attached in the composer (clips are shared from the gallery here), selects drawn as lists under their fields.",
    'CustomRPC': "plugin_hooks/custom_rpc.rs + plugins/custom_rpc.rs: a local activity of its own (LOCAL_ACTIVITY_UPDATE from the CustomRPC socket, after the games') while enablePresence is on, built as createActivity builds it (type, ids, lines and links, stream link, timestamps None/Since open/Your time/Custom with the repeating span, pictures turned into asset ids by fetchAssetIds, buttons with metadata, party); the card shows the original's notices with their buttons, help lines with links, the activity as the profile draws it, presets (saved, loaded, deleted in the store) and the whole form with each field's check and message. GAP: the toolbox toggle (no toolbox).",
    'ExpressionCloner': "plugin_hooks/expression_manager.rs (now ExpressionManager upstream): sticker menus in the picker and in messages get Clone Sticker (name field with the original's 2..30 check, server tiles with picture or acronym and tooltip, the sticker fetched from the media proxy at the largest size under 512 KiB and posted to the server, success or failure toast), Edit Sticker and Delete Sticker where you manage expressions (editAndDelete; delete after the original's confirmation), Copy/Open Sticker Link in place of Copy Sticker Image Link (stickerCopyAndOpen); custom emoji in the picker get Delete Emoji, a default emoji's Copy Emoji its CopyIcon; recents adds Remove From Recents after the favourite row of a frecent emoji or sticker (the frecency proto sent back without the entry; no confirmation in the reaction picker or with Shift). GAP: Clone Emoji, Edit Emoji and Upload as Emoji need the Emoji Studio the app has not got yet.",
    'BetterForwards': "plugin_hooks/better_forwards.rs + plugins/better_forwards.rs: the forward dialog of a message with attachments or embeds gets Forward everything (InfoIcon tooltip) and, in place of the file line, TagGroup pickers of its attachments (kind icons) and embeds (title over a tag per embed and extra image), sent as message_reference.forward_only (empty choice as attachment 0, embed indices sorted); resendOnFail sends failed forwards again as forwardPreface-quoted text with file links five to a message and the note last instead of Forward Failed; dontFollowForwards stays put unless Shift is held on Send; selfForward lists the current channel; a forward's footer becomes the server (other server: picture or acronym, name, opens the profile card), the channel (picture, name or italic unknown, goes to the message) and the time.",
    'MessageLogger': "plugin_hooks/message_logger.rs: a deleted message stays (Stores::keep_deleted) in red text or the red overlay (deleteStyle), pictures grey until hovered, its hover bar down to Clear history; edits keep the replaced text with the edit's time (inlineEdits: dimmed earlier versions with their (edited) marks above the content; the message's own (edited) opens Message Edit History with its tabs and Show Diff); logDeletedAttachments keeps dropped attachments grey; showEditDiffs/separatedDiffs colour additions and removals (createWordDiff's LCS); the message menu drops the quick reactions and buttonsToRemove on a deleted message and ends with Toggle Deleted Highlight, Enable/Disable Diff View and Clear Message History; channel, thread, DM and person menus get Clear Message Log; collapseDeleted folds N deleted messages; ignore rules of shouldIgnore (bots, self, self edits, users, channels or their category, servers, the support bots); the up arrow skips deleted messages.",
    'PermissionsViewer': "plugin_hooks/permissions_viewer.rs: View Permissions in a member's menu (their roles group, or a group of its own before the last), a server channel's (after the mute rows), the server menu's and the server header dropdown's privacy group (SafetyIcon); the xl dialog <name> Permissions lists roles / overwrites / the owner (missing overwrite members asked for with GUILD_MEMBERS_REQUEST) and, for the chosen one, each PermissionsBits permission allowed or denied with its title and an info tooltip of its description (getGuildPermissionSpecMap, the four rows the server page hides included); a right click gives BetterRoleContext's rows with Copy Role ID, or Copy User ID; a member's profile role list ends with the shield button whose 500px popout shows the granted permissions as role pills with Granted By tooltips, the sort switch (permissionsSortOrder) and Role Details.",
    'Translate+': "plugin_hooks/translate_plus.rs + plugins/translate_plus.rs: Translate after Copy Text in a message's menu (icon before and after the label) and a hover bar button, for a message with text; Toki Pona (isTokiPona's word share), sitelen pona glyphs (read back with the pinned sitelen-pona dictionary when sitelen is on) and Shavian (the pinned shavian dictionary, one punctuation mark off each end) as the original detects them, the Toki Pona translator for the first, Google Translate (gtx) to target for the rest and for a non-English target; the translation is drawn last under the message as icon, markdown text and (translated from <language> - Dismiss) in muted italic; a failed Google call shows the original's notice, a failed Toki Pona call nothing.",
    'SteamStatusSync': "plugin_hooks/steam_status_sync.rs: a change of your status (or of game activity sharing) opens steam://friends/status/ with the Steam status chosen for it (Disabled leaves Steam alone; Invisible while game activity is hidden with goInvisibleIfActivityIsHidden); the first status seen only starts the watch, a capture run opens nothing.",
    'FixYoutubeEmbeds': "dc-webhost/src/youtube.rs + dc-webhost/src/lib.rs + plugin_hooks/fix_youtube_embeds.rs + ui/provider_player.rs + ui/activity_host.rs: intercepts YouTube responses natively from Rust via WebView2 CDP Fetch without injecting JS into YouTube pages (`fixBlockedEmbeds` redirects blocked `/embed/` responses to `www.youtube-nocookie.com` with HTTP 302; `blockAds` strips `adPlacements`, `playerAds`, and `adSlots` from `/youtubei/v1/player` JSON in embeds and Activity iframes), and `youtubeDescription` shows folded video embed descriptions.",
    'TenorGifSearch': "plugin_hooks/gif_provider_switcher.rs + plugins/gif_provider.rs (now GifProviderSwitcher upstream): the GIF picker's category tiles, trending results, searches and shares go to Tenor or Giphy (provider; Klipy keeps Discord's), their answers turned into Discord's shapes off the UI thread (Request::GifProvider, paged to the picker's 50); the search field reads Search Tenor and each result tile has its source's badge (in the pinned client's primary badge colours: the client mod's --badge-background-brand is not a token of this Discord build). GAP: the provider choice beside the search field and several providers at once (provider is set in the plugin settings), search suggestions and the /tenor command (the app has neither).",
    'SpotifyCrack': "plugin_hooks/spotify_crack.rs: every Spotify account reads as Premium in SPOTIFY_PROFILE_UPDATE (listen along without Premium); noSpotifyAutoPause keeps speaking in voice from pausing Spotify after 30 seconds. keepSpotifyActivityOnIdle is idle: this client does not send your Spotify activity yet.",
    'SearchFix': "plugin_hooks/search_fix.rs: a search page past offset 5000 is asked for in the other sort order from offset 0, as the plugin rewrites the query; the card carries its note.",
    'GlobalBadges': "plugin_hooks/global_badges.rs: the badges of other client mods (apiUrl/users, fetched while on and every 30 minutes; Vencord's and Equicord's left out, each mod behind its Show switch) lead a profile's badge row, round at 90% with their text as tooltip and Copy Badge Name / Copy Badge Image Link on a right click; the card has Join GlobalBadges Server. GAP: the badge directory entry a click opens in the original, the toolbox's Refetch, the Allow Host notice; the Show switches are listed instead of the multi-select.",
    'UserPFP': "plugin_hooks/userpfp.rs: the UserPFP list (databaseSource, fetched while on, hidden as in a release build) and the avatars you set with Set Avatar in a person's menu (stored locally, the Custom Avatar dialog with Original/Local previews, the PNG/GIF URL field, a PNG/JPEG dropped or chosen as a data URL, Delete and Save) replace avatars wherever they are drawn, unless preferNitro and the avatar is animated; UserPFP-hosted pictures are asked for still and GIFs play where avatars animate; overrideServerAvatars puts the custom (else the person's own) avatar over server avatars; the card has the local-only note and the Join UserPFP Server and Support UserPFP here buttons. GAP: the Allow Host notice (no content security policy here).",
    'USRBG': "plugin_hooks/usrbg.rs: the USRBG list is fetched once while the plugin is on; a listed person's profiles show that banner (in place of their own unless nitroFirst) and, with voiceBackground, their voice tile without video shows it as a cover background; the card has the Get your own USRBG banner button.",
    'StreamingCodecDisabler': "plugin_hooks/streaming_codec_disabler.rs + dc-voice signal.rs: disableH264Codec puts H264 into a voice connection's codec list (ops 1 and 14) with encode false, as filterCodecs does; the other four codecs are not offered by this client.",
    'VoiceMessages': "plugin_hooks/voice_messages.rs: the + menu ends with Send Voice Message (Send Audio File as Voice Message beside the client's own Record Voice Message row; in a server with Send Messages and Send Voice Messages); Record Voice Message records from the microphone with the plugin's echoCancellation and noiseSuppression (Ogg Opus) or takes a chosen or dropped audio file, previews it in the voice message player (the plugin's RECORDING / ---- pill otherwise), decodes it off the UI thread for the plugin's own waveform and length, warns when it is not Ogg Opus, and sends it as a voice message with the pending reply and SilentMessageToggle's flag. GAP: the sending toast's clock icon; the warning's link drawn as text.",
    'UnlockedAvatarZoom': "plugin_hooks/unlocked_avatar_zoom.rs: the image crop tool's zoom slider (every picture it edits, as the patched maxValue of module 142630) reaches zoomMultiplier instead of 2; the slider, the arrow keys and the clamp follow it.",
    'BetterQuickReact': "plugin_hooks/more_quick_reactions.rs (now MoreQuickReactions upstream): the hover bar shows reactionCount quick reactions; the message menu's row is uncut and becomes a grid of columns 44px cells (33px compact, button at 75% and emoji at 125%) showing rows rows, padded 4/1/6 and centred, the menu widening to fit; the wheel moves it a row at a time with scroll; frequentEmojis keeps the favourites out (off: they come first, as the pinned list has them).",
    'BypassStatus': "plugin_hooks/bypass_status.rs: while your status is statusToUse, a message that mentions you in a listed server or channel, or a listed person's DM (anywhere with allowOutsideOfDms when it mentions you), still notifies with the client mod's notification (the author's display name where the original reads an undefined globalName off the raw message, then (#channel, parent); mentions resolved; a click opens the message) and the message sound; own, empty, open-and-focused and (respectSilentPings) @silent messages excepted; the server, channel and user menus (a 1:1 DM row's menu is the user menu) get Add/Remove Status Bypass with the ring icons as a group before their last one. GAP: no DM channel is created for a listed person without one (the original's getOrEnsurePrivateChannel, which changes no outcome); the lists are matched with spaces removed rather than rewritten on change.",
    'RelationshipNotifier': "plugin_hooks/relationship_notifier.rs + plugin_notifications.rs: servers, group DMs, friends and incoming requests kept per account (written only on a change, at most once a second); a removal you did not make yourself (GUILD_DELETE not an outage, CHANNEL_DELETE of a group, RELATIONSHIP_REMOVE of a friend or incoming request) gives the original's notification, and at sign-in (and 5 s after turning it on) offlineRemovals tells what went while away; each kind has its switch, notices adds the notice bar's GENERIC notice with OK. The notification is the client mod's: the in-app card while focused (5 s, paused on hover, bottom right), else a desktop notification whose click opens the person's profile. GAP: the Notification Log, the desktop notification's icon.",
    'ZipPreview': "plugin_hooks/zip_preview.rs + plugins/zip_preview.rs: a .zip file attachment gets the chevron row under its name; opening it asks the native question for a Discord attachment (Cancel / Preview ZIP), fetches at most 50 MB off the UI thread, reads it as fflate's unzipSync (stored and deflated entries, folders dropped, sorted, 1000 at most) and lists it with the folder path as links; a text or picture file of 10 MB at most opens in the 680 wide dialog (code block with Copy and Download, or the picture with Download); the states and errors are the original's. GAP: the 180 ms open and close animation.",
    'SilentMessageToggle': "plugin_hooks/silent_message_toggle.rs: the chat bar's bell after PreviewMessage's eye (1.2 times larger, crossed out in the danger colour while off, Enable/Disable Silent Message); while on, a message that goes out gets the @silent prefix (the base's silentPrefix send turns it into SUPPRESS_NOTIFICATIONS) and a voice message the flag itself; autoDisable turns it off after one; persistState none resets it on a channel change, restarts keeps it in storage plugin-silent-message-toggle.",
    'MoreCommands': "plugin_hooks/more_commands.rs: its 50 commands in the Built-In section while it is on: system info, uptime, time, choose, dice, coin, ask, random cat/dog/neko/anime-boys pictures (their public APIs), random number, transform (case, repeat, reverse, NFC/NFD/NFKC/NFKD), word count, countdown, ping, echo, lenny, mock, slap, freaky (addFreakyEnding), morse, uwuify, gifroulette (a favourite GIF, refused in the Equicord and Vencord servers), friendcloud (the affinities' avatars drawn into affinities-cloud.png off the UI thread, waiting in the message box) and 22 kaomoji; Clyde answers where the plugin's sendBotMessage does, the Commands API's error text from Equicord otherwise; uwuEveryMessage uwuifies what you send and edit. GAP: /imgtogif always answers No Image specified! (slash commands take no file option here yet), uwuEverything is idle, /systeminfo's network reads 4g and /gettime writes the en-US form.",
    'MuteChannelMentions': "plugin_hooks/mute_channel_mentions.rs + dc-state ReadStates::hidden: the picked channels' mention badges are filtered wherever the app reads a channel's mentions (channel rows, server icons, overlay, keyboard), none at all or with onlyEveryone only your direct mentions since the last read; channel and thread menus get the Hide mention badge check after Mark As Read. Nothing is sent.",
    'AccountPanelServerProfile': "plugin_hooks/account_panel.rs: a right click on the account panel opens View Server Profile (your profile popout in the open server, disabled outside one) and the Prioritize Server Profile check; checked, a left click shows the server profile and the row reads View Account Profile.",
    'FavoriteEmojiFirst': "autocomplete.rs + plugin_hooks.rs favorite_emoji_first: the emoji autocomplete sorts every match, puts your favourite emoji (the picker's Favorites) first and cuts the list where it was. Not 1:1 yet: the alias half (see its settings).",
    'FullVCPFP': "plugin_hooks/full_vc_pfp.rs: a call tile without video draws the avatar over the whole tile (contain, unrounded, the 80px circle gone) at 1024px, the server avatar first. Not 1:1: an animated avatar stays still while its owner speaks (the original asks for the animated file then).",
    'BetterRoleDot': "plugin_hooks/better_role_dot.rs: a click on the role dot (chat, member list, and the popout's dots) copies #rrggbb with the success toast; bothStyles makes every In names / Next to names test true (names, role mentions and dots together); copyRoleColorInProfilePopout draws the popout's roles with dots.",
    'NoNitroUpsell': "plugin_hooks.rs premium_type_override, nitro.rs premium_wire: while on, the account's tier reads as Nitro (premiumTypeOverride 2) everywhere the app asks for it, so the upsells that depend on it are left out, as the original tricks the client; the server still applies the real tier.",
    'WhoReacted': "plugin_hooks/who_reacted.rs: after each reaction's count up to five avatars at 90% (four and +N past five), from GET reactions?limit=100&type=0 queued one per 250 ms newest first and merged into the users; nothing on a message with over ten reactions; clickableAvatars opens the profile popout instead of reacting. Super reactions (type 1) are not fetched: the app draws no burst pills.",
    'BetterActivities': "plugin_hooks/better_activities.rs: the member list and DM list lines (where the pinned client draws ActivityStatus) end in a row of activity icons (large else small image, mp:/spotify:/app-assets, the application icon or the Xbox mark without assets, one per picture, Twitch first with specialFirst, GIFs only with renderGifs, the default glyph when nothing else) whose tooltip is the activity card without buttons; the profile popout shows every activity as a carousel (arrows wrap, a dot per activity) or a list; removeGameActivityStatus drops the activity part and its dot. On the pinned client the plugin's regexes for removeGameActivityStatus remove the custom status instead (the first lands in a branch that never renders) and its popout patch swallows the profile widgets: the settings' meaning is ported, not those side effects. GAP: the cards are the app's visible activities; the tooltip has no spring; the arrows' tooltip colour.",
    'BetterBlockedUsers': "plugin_hooks.rs (merge_hidden_messages, skip_blocked_prompt): every blocked and every ignored message of a hidden stretch folds into its kind's first row (no split by an ignored run), and a blocked person's profile opens without Show Profile? (an ignored person's question stays). GAP: the search field and Show User Profile buttons of the settings' blocked users list, which the app does not have.",
    'BetterCommands': "plugin_hooks/plugin_commands.rs: /refresh among the built-in commands fetches the open channel's or server's command index again, with Clyde's before and after lines; autoFillArguments is idle (the app's command flow already asks every option). GAP: the user option's per-application index.",
    'BetterRoleContext': "plugin_hooks/better_role_context.rs: a right click on a member list role header opens the role menu: Edit Role (Manage Roles: Server Settings on Roles with the role open), Copy Role Color (#rrggbb), View Role Icon (role-icons/<id>/<icon>.<roleIconFileFormat> at 128 in the viewer, without sender or Forward), View Role Members (the role's member popout) and Copy Role ID, with the original's icons. GAP: the dev-context rows of a profile's role chip (the chips open no menu here).",
    'BiggerStreamPreview': "plugin_hooks/bigger_stream_preview.rs: a streaming person's user menu ends with a separator and View Stream Preview (screen icon), opening the stream preview picture at 1280x720 in the viewer (fetched first when not cached, opened on arrival). GAP: the row on a stream tile's own menu.",
    'ClipsEnhancements': "plugin_hooks/clips_enhancements.rs: Clips settings list 3-30 minute lengths, 240p/360p/2160p/4320p and 45-240 FPS beside the pinned client's choices, sorted (Source last), and the recorder keeps those rates; a clip's game is tagged with your own playing activity's application by richPresenceTagging (always, when the name's first or last word matches, never). GAP: the recorder's 384 MB video cap still bounds a long clip.",
    'FriendInvites': "plugin_hooks/plugin_commands.rs: /create friend invite, /view friend invites and /revoke friend invites among the built-in commands (POST/GET/DELETE /users/@me/invites, the pinned client's FRIEND_INVITES route), answered privately by Clyde with discord.gg links, <t:…:R> expiry and uses; a failed request says nothing, as the original's rejected promise.",
    'SpotifyShareCommands': "plugin_hooks/plugin_commands.rs: /track, /album and /artist among the built-in commands send open.spotify.com links of what your Spotify plays (album and first artist kept from the player state), after the optional message; without music Clyde says \"You're not listening to any music.\". GAP: a local file reads as no music.",
    'MessageTags': "plugin_hooks/message_tags.rs: each saved tag is a built-in slash command with an option per {{argument}} (required without a default) and ephemeral (Clyde says it to you); /tags create opens the Create New Tag dialog (name, response, detected arguments, the reserved/overwrite notice, the arguments guide), /tags list and /tags delete answer through Clyde; the plugin card shows Registered Tags with Edit, Delete and Create Tag. Tags kept under plugin-message-tags.",
    'NewGuildSettings': "plugin_hooks/new_guild_settings.rs: a server you join (its GUILD_CREATE carries your joined_at from the last two minutes: invite, Discovery or an approved join request; a lurked server has none) gets the defaults in one settings patch (muted, mobile push, @everyone/roles suppressed, highlights, events, the level unless Server default), Show All Channels in a Community server that shows picked channels, and voice names hidden; Apply NewGuildSettings in the server menu's privacy group and Apply NewGuildSettings to Folder (250 ms apart). The server header dropdown's privacy group ends with the row too (CogWheel before and after the label).",
    'OpenInApp': "plugin_hooks/open_in_app.rs: links of Spotify, Steam, Epic, Tidal, Apple Music, VRChat and Telegram open in their apps (each behind its switch) before the trust checks, with the success toast; spotify.link and s.team are resolved by HEAD requests off the UI thread (Request::ResolveRedirect, five redirects) and open in the app or the browser; a profile's Spotify or Steam connection opens the account in its app.",
    'PinDMs': "plugin_hooks/pin_dms.rs: categories at the top of the DM list (header in the category colour with a chevron, a click folds it, the open conversation stays), pinned conversations leave the plain list; pinOrder by recent message or custom; canCollapseDmSection folds the plain list from its title (dmSectionCollapsed hidden). Pin DMs submenu in the DM/user menus (Add Category, categories; Unpin DM, Move Up/Down), category menu (Edit, Move Up/Down, Delete), New/Edit Category dialog in the folder dialog's layout without the default swatch. Categories per account in storage. GAP: the friends sidebar, the quick switcher order, submenu row tints.",
    'SuperReactionTweaks': "plugin_hooks/super_reaction_tweaks.rs: superReactByDefault opens the reaction picker with its Super Reactions toggle on, for an account with real Nitro (not the plugins' override). The two playing-limit settings are idle (no super reaction effects play in the app yet).",
    'PreviewMessage': "plugin_hooks/preview_message.rs: while the message box holds text or files, an eye leads the chat bar; it shows the message as one only you see, authored by you: the text and the files with their own pictures (sendBotMessage). Nothing is sent.",
    'ServerInfo': "plugin_hooks/server_info.rs: Server Info after Edit Per-server Profile in the server menu opens the dialog: icon (or acronym), name and description, the banner on the first tab, tabs Server Info / Friends / Mutual Users / Blocked Users / Ignored Users with counts once shown; the info grid (owner, created, joined, vanity, locale, verification, boosts, channels, roles); relationship lists of members (missing ones asked for once by GUILD_MEMBERS_REQUEST) sorted by sorting; mutual users with up to three server icons and +n; rows open the profile, icon and banner the viewer. The server header dropdown's privacy group ends with the row too (InfoIcon).",
    'GreetStickerPicker': "plugin_hooks/greet_sticker_picker.rs: a right click on Wave to say hi! opens Greet Mode (radios Greet / Message) and Greet Stickers (Wumpus, Nelly, Clyde, Choco, Doggo, Peach); a sticker goes out as a mentioning reply by /greet in Greet mode or as an ordinary sticker message in Message mode. The app's menus gained group labels and radio rows for it. GAP: Unholy Multi-Greet (private settings without UI).",
    'ImageZoom': "plugin_hooks/image_zoom.rs: holding the left button on a picture in the viewer shows the lens (size, round or square, grey border and glow) magnifying zoom times under the pointer, in place of the viewer's own zoom; the wheel changes zoom and Shift+wheel the size (zoomSpeed, invertScroll, kept with saveZoomValues). GAP: nearestNeighbour (idle), the lens of an animated picture, the image menu's rows.",
    'IgnoreActivities': "plugin_hooks/ignore_activities.rs: your own activity list filtered before it goes out (op 3) and before your own status shows it: ignore* by kind (custom status untouched), idsList blacklisting or whitelisting application ids by listMode, and an Enable Activity check in a registered game's overflow menu that keeps that game off by id or exe path (re-checking turns detection back on). GAP: the eye toggle in the app launcher; start's pruning of games never seen.",
    'ViewIcons': "plugin_hooks/view_icons.rs: View Avatar / View Server Avatar / View Avatar Decoration as a group before the user menu's last one, View Icon / View Banner in the server menu, View Icon in a group DM's menu, each opening the picture viewer (no sender or Forward) at imgSize in format (animated stays webp, client assets png), Open in Browser and Save at size=4096. GAP: the clickable profile avatars, banners and DM header icons.",
    'ValidUser': "plugin_hooks/valid_user.rs: the pointer on an @unknown-user mention queues GET /users/<id> (newest first, 300 ms apart, never twice) and merges the user, so the mention shows the name. GAP: the badges the original deduces for a profile it cannot fetch.",
    'RoleColorEverywhere': "plugin_hooks/role_color_everywhere.rs: the top role colour (gradient in ENHANCED_ROLE_COLORS servers) on user mentions (with the role-mention tint behind), member list role headers, voice channel names, the reactions dialog and the poll voters dialog, each behind its setting; colorChatMessages mixes it into the text in OKLab at messageSaturation, not on a failed send. GAP: the message box has no mention pills; --text-strong/--text-muted inside a message; CustomUserColors.",
    'TypingTweaks': "plugin_hooks/typing_tweaks.rs: in the typing line every bold name is the person, with a 16px avatar (showAvatars), the role colour (showRoleColors) and a click to the full profile; over three people the alternative line (alternativeFormatting, with the original's count); amITyping keeps you in the list; blocked and ignored people are left out as useTypingUsers does.",
    'UserMessagesPronouns': "plugin_hooks/message_pronouns.rs: after a message's time, '• pronouns' in the time's style with a Pronouns tooltip, server profile pronouns first, from profiles already loaded (nothing fetched), lowercased unless Capitalized; not for bots, system or AutoMod messages, nor yourself without showSelf. Not 1:1: its compact-mode place is not drawn, the app has no compact message display.",
    'DownloadAllAttachments': "plugin_hooks/download_all.rs: a hover bar button on messages with attachments (before QuickMention's, in plugin order); over 1 GiB a critical toast, else every attachment from its proxy URL (and with downloadAllFileTypes its URL after it), four at a time, saved into Downloads as the one file or a stored ZIP attachments-<id>.zip with unique names, then the original's success or failure toast. The app has no save dialog, so the file goes where its other downloads go.",
    'AlwaysAnimate': "plugin_hooks/always_animate.rs: icons plays animated avatars (message rows, member list, panel) and server icons on the rail without the pointer and, for server icons, without focus, as canAnimate:!0 does; nameplates play in the member list all the time; roleGradients slides every gradient name, and with the plugin alone (its two patches without a setting) gradient names in chat and the member list slide. Reduced motion still stops gradients.",
    'GameActivityToggle': "plugin_hooks/game_activity_toggle.rs: a panel button before the microphone that turns Share my activity on and off (the account setting, so the presence changes at once), red with the struck-through gamepad while off; oldIcon draws the old line. Not 1:1: the right-click Share Spotify Activity menu is missing, because the app has no Spotify connection show_activity request yet.",
    'CancelFriendRequest': "profile_menu.rs, profile_other.rs, dm.rs: for an outgoing request the profile's friend button turns red and cancels it, the DM's text button reads 'Cancel Outgoing Friend Request' (critical), and the profile More menu ends with that row; each removes the relationship as the friends list's Cancel does.",
    'ServerListIndicators': "plugin_hooks/server_list_indicators.rs: under the Home button an item with the friends online and/or the servers (mode), and the same as its tooltip. Pending join requests of servers not joined are not counted yet (the app keeps no UserGuildJoinRequestStore id list).",
    'ShowConnections': "plugin_hooks/show_connections.rs: the connected accounts as platform icons (size, spacing) with their names as tooltips in the profile popout and the DM sidebar, and with showOnModal in place of the full profile's connection cards; a click opens the page or copies the name.",
    'MessagePeek': "plugin_hooks/message_peek.rs, home.rs, regions.rs, jump.rs: under each DM and group the last message held locally or fetched on demand for currently visible rows among the 25 newest sorted DMs (`GET /channels/{id}/messages?limit=1`, batches of 5 spaced by 3000 ms with 429 retry-after backoff, without marking ChannelWindow ready before the DM is opened), its age at the right (inline among the name's decorators for pinned DMs or the favorites experiment; at the top right otherwise, left out there while the call timer or the blocked or ignored mark holds that end; hidden on hover); an activity instead when the message is over an hour old; BetterActivities icons; hideMuted.",
    'PlatformIndicators': "plugin_hooks/platform_indicators.rs, home.rs, dm_profile.rs, profile_other.rs, profile.rs, full_profile.rs, backup.rs: an icon per client and its status colour (with tooltips) matching the original sizes and viewBoxes across message headers, member list, DM list, DM sidebar profile, profile popouts and full profiles (with legacy 'badges' backup key migrated to 'profiles'); the phone for anyone on mobile with colorMobileIndicator. Your own clients are the presence the server sent, else this desktop (the app keeps no session client list).",
    'TypingIndicator': "plugin_hooks/typing_indicator.rs: by a channel's name, up to three 16px avatars and the dots of who is typing, the chat's typing line as the tooltip. Not ported: thread rows (the original also patches the thread spine), and TypingTweaks' several-users line (TypingTweaks is not built yet).",
    'ReadAllNotificationsButton': "plugin_hooks/read_all.rs: a Read All tile (or compact text) under the Home button; one BULK_ACK of every server's unread channels and joined threads (the app's own bulk ack).",
    'FixImagesQuality': "media_image.rs, lightbox.rs: attachment pictures without the proxy's size in chat (scaled only past 2000 x 1200), the original file in the viewer (and in chat with originalImagesInChat).",
    'OnePingPerDM': "notifications.rs: in the DMs it affects only the oldest unread message (the first after the channel's ack) plays the sound; ignored users, allowed mentions and @everyone still ping; the desktop notification is left alone; alwaysPlaySound plays the message sound for any message that notifies.",
    'VoiceDownload': "voice_message.rs: a download arrow after a voice message's volume that opens the file in the browser (the original's desktop behaviour).",
    'CallTimer': "plugin_hooks/call_timer.rs: your time under the connection panel's channel line (seconds always, code font); with `allCallTimers` everyone's time by their voice row, as the clock icon with a tooltip or, with `showWithoutHover`, as text under the name. Join times start when the app first sees someone in a channel.",
    'MemberCount': "plugin_hooks/member_count.rs: online, total and in-voice counts with their tooltips at the top of the member list, online and total in the server tooltip. Not ported: the original's gateway requests (`preload` of a server's online count, member list subscriptions while the list is hidden); plugin code sends nothing, so an unopened server shows '?' online until its count arrives.",
    'AnonymiseFileNames': "uploads.rs: files are renamed as they are sent, by the original's four methods; a switch first in each upload card's bar turns it off for that file. A spoilered file stays one. Its /Spoiler command is not ported: the app runs no client-side slash commands of plugins.",
    'ReverseImageSearch': 'menu.rs: "Search Image" at the end of the link group when a picture is right-clicked; a '
                          'submenu of its seven engines and All, opened in the browser. The engine favicons (fetched '
                          'from DuckDuckGo by the original) are not drawn: plugin code fetches nothing.',
    'BetterUploadButton': 'ui.rs: the composer plus opens the file picker on a click and its menu on a right click.',
    'ColorSighted': 'member_avatars.rs, ui.rs status dots, status_menu.rs: idle, Do Not Disturb and offline keep their '
                    'colour but draw the plain disk; the mobile phone stays (the original leaves it too).',
    'CopyUserURLs': 'context_menu.rs: "Copy User URL" at the end of user and DM menus; copies '
                    '`<https://discord.com/users/ID>` (angle brackets, as the original).',
    'Questify': 'plugins/questify.rs + plugin_hooks/questify.rs + home.rs + discover.rs + quests.rs + quest_bar.rs + quest_activity_header.rs + quest_menu.rs + quest_promoted.rs + profile.rs + orb_wallet.rs + net.rs + dc-http: hides Quest promos, tabs, banners, bars, and profile badges; adds the server-rail Quest button with badge/pill indicators and context menu, Quest status grouping/sorting/hiding, sort/filter memory, tile restyling, claim deadlines, Orbs balance formatting, completion/new-quest notifications and alert sounds, and opt-in auto-complete (all off by default) for video, play, stream, and Activity achievement quests (`<app_id>.discordsays.com` via the Chromium client). `disableFriendsListPromo` and `disableMembersListPromo` are registered and kept idle until the main app renders Friends/Members list Quest promos.',
    'QuickMention': 'hover_bar.rs: an @ button after the quick reactions and before Add Reaction, where you may write; '
                    'inserts `<@ID> ` in the composer (shown as text: the composer draws no mention pill for typed '
                    'syntax).',
    'AlwaysTrust': 'links.rs: any link opens without "Leaving Discord" (`domain`); server_settings.rs: Delete Server '
                   'without the typed name, behind the plugin\'s own "Delete server?" (`noDeleteSafety`, `confirmModal`).',
    'ClearURLs': 'plugins/clear_urls.rs: the ClearURLs rules, bundled; messages sent and edited.',
    'DisableCallIdle': 'dm_call.rs: no leave after 3 minutes alone in a DM call. The pinned client\'s other idle rule '
                       '(`handleIdleUpdate`: leave voice after 5 h idle, move to the AFK channel) is not in the app '
                       'yet, so there is nothing more to disable.',
    'GifPaste': 'gifs.rs: picking a GIF inserts its link and a space in the composer and closes the picker.',
    'NoReplyMention': 'plugin_hooks/no_reply_mention.rs: the hover bar\'s Reply (`source:"message-actions"`) asks '
                      '`shouldMention`: the author is listed when `userList` holds their id or, in a server, '
                      '`roleList` one of their roles (text searched as the original\'s `includes`); '
                      '`shouldPingListed` pings only the listed or everyone else, and `inverseShiftReply` makes '
                      'Shift add the mention instead of removing it. Off, a Shift click replies without the mention.',
    'AtSomeone': 'crates/dc-state/autocomplete.rs + plugins/at_someone.rs + plugin_hooks/at_someone.rs: adds `@someone` to composer autocomplete (`Global::Someone`) and replaces standalone `@someone` tokens on send with `<@id>` picked from viewable channel or DM participants.',
    'BetterInvites': 'plugin_hooks/better_invites.rs + invite_embed.rs: shows invite expiration tooltips (`expires_at`), clickable inviter profile avatars & subtitles (`inviter`), and discoverable guild previews on server name click.',
    'BlurNSFW': 'plugin_hooks/blur_nsfw.rs + ui.rs + embed.rs: blurs attachments, videos, inline media embeds, and rich embed thumbnails in NSFW channels (or all channels with `blurAllChannels`) by `blurAmount` px until hovered, skipping `ignoredChannels`.',
    'ClientSideBlock': 'plugin_hooks/client_side_block.rs + ui.rs + voice.rs + context_menu.rs: hides messages, replies (`blockedReplyDisplay`), member list rows and empty roles (`hideEmptyRoles`), and voice channels/participants (`hideVc`) for `usersToBlock` and optionally Discord-blocked users (`hideBlockedUsers`), respecting `guildBlackList`/`guildWhiteList` with a Block/Unblock Locally context menu toggle.',
    'CommandPalette': 'plugins/command_palette.rs + plugin_hooks/command_palette.rs + ui.rs: configurable hotkey palette (`hotkey`, `closeAfterExecute`) searching navigation, settings pages, plugin toggles, status/audio actions, and pinned/recent commands.',
    'ContentWarning': 'plugins/content_warning.rs + plugin_hooks/content_warning.rs + ui.rs: blurs message content matching `flagged` trigger words until hovered or clicked (`onClick`).',
    'Declutter': 'plugin_hooks/declutter.rs + ui.rs + home.rs + status_menu.rs + picker.rs + tooltip.rs + settings.rs + member_avatars.rs + nameplates.rs + profile_effects.rs + profile_frames.rs + server_boost.rs: hides avatar decorations, nameplates, profile effects/frames, clan tags, styled member names, Shop/Quests/Library/Family Center rows, server boost banners, Billing settings, composer gift button, unavailable emojis, audio menus, tooltips, badges, orbs, and invisible warnings.',
    'DraftNavigator': 'plugin_hooks/draft_navigator.rs + ui.rs: composer button and searchable dialog listing unsent channel and DM drafts (`DraftStore`) with 500-char previews and one-click navigation.',
    'CustomTimestamps': 'plugins/custom_timestamps.rs + plugin_hooks/custom_timestamps.rs + ui.rs: formats cozy, compact, and tooltip timestamps with Moment.js tokens, `[calendar]`, and `[relative]` templates (`plugin-custom-timestamps`), with live preview and reset controls in the plugin card.',
    'CustomStatusTimeouts': 'plugins/custom_status_timeouts.rs + plugin_hooks/custom_status_timeouts.rs + status_menu.rs: adds configurable seconds/minutes/hours/days/weeks/months timeout presets and `showForeverOnTop` ordering to the status duration menu and custom status clear-after dropdown.',
    'DecodeBase64': 'plugins/decode_base64.rs + plugin_hooks/decode_base64.rs + menu.rs + hover_bar.rs + ui.rs: detects valid UTF-8 Base64 segments in message content via hover button or message menu and opens a dialog with per-result Copy and Copy All actions.',
    'ExportMessages': 'plugins/export_messages.rs + plugin_hooks/export_messages.rs + menu.rs + friends.rs: exports any message to Downloads (`openFileAfterExport`) via the message context menu and optionally adds an Export Contacts button (`exportContacts`) in the Friends header.',
    'GoogleThat': 'plugins/google_that.rs + plugin_hooks/plugin_commands.rs: registers `/googlethat <input>` supporting `defaultEngine`, `customEngineURL`, `hyperlink`, and `embed` formatting.',
    'HideMedia': 'plugin_hooks/hide_media.rs + hover_bar.rs + ui.rs + embed.rs: toggles hiding attachments and embeds on individual messages from the hover bar.',
    'HideMessages': 'plugins/hide_messages.rs + plugin_hooks/hide_messages.rs + hover_bar.rs + menu.rs + context_menu.rs + home.rs + ui.rs: temporarily hides individual messages or DMs until restart (`hidePopoverButton`).',
    'MutualGroupDMs': 'plugin_hooks/mutual_group_dms.rs + dm_profile.rs + full_profile.rs: adds mutual group DM counts in DM/profile mutuals and a browsable Mutual Groups tab on full profiles.',
    'NoProfileThemes': 'plugin_hooks/no_profile_themes.rs + dm_profile.rs: disables custom Nitro profile theme gradients and colors on other users\' profiles while keeping your own.',
    'PolishWording': 'plugins/polish_wording.rs + plugin_hooks/polish_wording.rs + plugins.rs: rewrites outgoing messages before send (`fixApostrophes`, `expandContractions`, `fixCapitalization`, `fixPunctuation`, `fixPunctuationFrequency`, `blockedWords`, `quickDisable`) while keeping code spans, mentions, and URLs intact.',
    'RepeatMessages': 'plugin_hooks/repeat_messages.rs + hover_bar.rs + menu.rs + ui.rs: adds Repeat hover button and context menu entry (Shift+click repeats as reply) with suppressed mentions.',
    'Signature': 'plugins/signature.rs + plugin_hooks/signature.rs + plugin_commands.rs + context_menu.rs + ui.rs + plugins.rs: appends `textHeader` + `name` to sent messages (`isEnabled`), with composer bar icon (`showIcon`), composer menu toggle (`contextMenu`), and `/signature`.',
    'UnsuppressEmbeds': 'plugin_hooks/unsuppress_embeds.rs + menu.rs: adds Unsuppress Embeds / Suppress Embeds to the message context menu (`PATCH` flags bit `1 << 2`) for own messages or moderators.',
    'ViewRaw': 'plugins/view_raw.rs + plugin_hooks/view_raw.rs + hover_bar.rs + menu.rs + context_menu.rs + ui.rs: adds a modal raw-JSON inspector and copy actions for messages (`clickMethod`, `messageContextMenu`), channels, DMs, and servers (`sortKeys`, `stripSensitiveData`).',
    'CustomUserColors': 'plugins/custom_user_colors.rs + plugin_hooks/custom_user_colors.rs + ui.rs + home.rs + group_manage.rs + context_menu.rs: stores per-user/group hex colors (`plugin-custom-user-colors`) with a Set Color dialog and applies them in chat, member list, replies (`colorInServers`), and DM sidebars (`dmList`), yielding to active `IrcColors`.',
    'DuplicateCategory': 'plugin_hooks/duplicate_category.rs + context_menu.rs + ui.rs: adds Duplicate Category to category context menus and opens a prefilled Create Category modal with optional permission overwrite cloning.',
    'FindReply': 'plugin_hooks/find_reply.rs + hover_bar.rs + menu.rs + ui.rs: adds a Find Reply hover button (`hideButtonIfNoReply`) and menu entry that scans channel messages (`includePings`, `includeAuthor`), jumps to replies, and opens a composer reply navigator bar.',
    'HideChatButtons': 'plugin_hooks/hide_chat_buttons.rs + ui.rs: collapses composer right-side accessory buttons behind a toggle button (`open` default state and `color` danger tint).',
    'MessageLatency': 'dc-state `Message::nonce` + plugins/message_latency.rs + plugin_hooks/message_latency.rs + message_header.rs: compares message snowflake and nonce timestamps (`latency`, `detectDiscordKotlin`, `showMillis`, `ignoreSelf`) to render signal bars and latency tooltips in message headers.',
    'NoMosaic': 'plugin_hooks/no_mosaic.rs + ui.rs: disables multi-image mosaic layout so attachments stack vertically at full width, with `inlineVideo` optionally rendering videos as click-to-open tiles.',
    'NoRoleHeaders': 'plugin_hooks/no_role_headers.rs + member_subscriptions.rs + ui.rs: collapses member list `MemberRow::Group` headers to zero height when enabled.',
    'OverrideForumDefaults': 'plugin_hooks/override_forum_defaults.rs + forums.rs: seeds `defaultLayout` and `defaultSortOrder` for forum channels without a stored user override.',
    'PlainFolderIcon': 'plugin_hooks/plain_folder_icon.rs + rail_folders.rs: keeps closed server folders on the plain folder icon rather than mini server icon grids.',
    'ReplaceGoogleSearch': 'plugins/replace_google_search.rs + plugin_hooks/replace_google_search.rs + actions.rs + menu.rs + context_menu.rs: replaces selected-text Search with Google with a configured search engine or multi-engine submenu (`replacementEngine`, `customEngineName`, `customEngineURL`).',
    'ShowTimeoutDuration': 'plugins/show_timeout_duration.rs + plugin_hooks/show_timeout_duration.rs + message_header.rs: formats remaining timeout duration from `member.timeout_until` in timeout clock tooltips and optionally inline (`displayStyle`).',
    'SilenceUsers': 'dc-state `Stores::silenced_author` + unread.rs + notifications.rs + plugins/silence_users.rs + plugin_hooks/silence_users.rs + context_menu.rs + ui.rs: suppresses mention badges and notifications for listed users (`mutedUserIds`) while leaving messages visible, with user/DM context menu toggles.',
    'StickerBlocker': 'plugins/sticker_blocker.rs + plugin_hooks/sticker_blocker.rs + stickers.rs + menu.rs + context_menu.rs: blocks listed stickers (`blockedStickers`) in chat with configurable placeholder card (`showGif`, `showMessage`, `showButton`) and menu toggle actions.',
    'StickerPaste': 'plugin_hooks/sticker_paste.rs + stickers.rs: picking a sticker stages it in the composer pending sticker slot instead of sending immediately.',
    'TalkInReverse': 'plugins/talk_in_reverse.rs + plugin_hooks/talk_in_reverse.rs + plugins.rs + ui.rs: adds a composer toggle button that reverses outgoing message text via `outgoing_send` when active.',
    'UnitConverter': 'plugins/unit_converter.rs + plugin_hooks/unit_converter.rs + hover_bar.rs + menu.rs + ui.rs: parses metric and imperial units in messages (`myUnits`) and shows a dismissible conversion accessory bar under the message on click.',
    'UniversalMention': 'plugin_hooks/universal_mention.rs + autocomplete.rs: expands `@` mention autocomplete candidates beyond the current channel to all known users (`globalMention`, `onlyDMUsers`).',
    'HideServers': 'plugins/hide_servers.rs + plugin_hooks/hide_servers.rs + rail_folders.rs + rail_folder_menu.rs + quickswitcher.rs: right-click a server or folder to hide it from the server rail and Quick Switcher (`plugin-hide-servers`), with a rail Hidden Servers modal and card management (`showIndicator`).',
    'IgnoreCalls': 'plugin_hooks/ignore_calls.rs + context_menu.rs + incoming_call.rs: adds Ignore Calls / Unignore Calls to user and DM context menus (`permanentlyIgnoredUsers`) and suppresses incoming call cards and ringtones.',
    'AutoZipper': 'plugins/auto_zipper.rs + plugin_hooks/auto_zipper.rs + upload_area.rs + uploads.rs: packs files matching `extensions` and dropped folders into temporary store-only `.zip` archives using `plugins::zip::stored`.',
    'BetterMutualServers': 'plugin_hooks/better_mutual_servers.rs + full_profile.rs + dm_profile.rs: displays member join dates and up to two sorted role chips (with a `+N` hidden roles tooltip) inside profile and DM sidebar mutual server rows.',
    'CleanChannelName': 'plugins/clean_channel_name.rs + plugin_hooks/clean_channel_name.rs + ui.rs + context_menu.rs: strips emojis, small caps, and decorative separators from channel names (preserving unedited names when in `ignoredChannels` or open in channel settings) with a "Keep Original Name" channel context menu toggle.',
    'CleanerChannelGroups': 'ui.rs + plugin_hooks.rs: hides all child channels of collapsed categories even when they have unread activity.',
    'CopyFileContents': 'plugin_hooks/copy_file_contents.rs + files.rs + file_actions.rs: adds a Copy File Contents button to plaintext attachment cards and the expanded file preview dialog.',
    'CopyProfileColors': 'plugin_hooks/copy_profile_colors.rs + context_menu.rs: adds "Copy Profile Colors" and "Copy Server Profile Colors" user context menu entries that copy formatted primary and secondary hex colors.',
    'CopyStatusUrls': 'plugin_hooks/copy_status_urls.rs + live_activity.rs: right-clicking a presence activity button copies its `button_urls[index]` link.',
    'DisableCameras': 'dm_call.rs + plugin_hooks.rs: prevents starting or accepting a DM/group call from turning on the camera automatically.',
    'FixCodeblockGap': 'dc-markdown `parse_with` + ui.rs: consumes an extra trailing newline after closing a fenced code block so text right below has no extra blank gap.',
    'FixFileExtensions': 'plugins/fix_file_extensions.rs + uploads.rs + plugin_hooks.rs: remaps unsupported attachment extensions (such as `.avi`, `.bmp`, `.ico`, `.aiff`) to previewable formats at upload time, yielding when `AnonymiseFileNames` is active.',
    'FollowVoiceUser': 'plugins/follow_voice_user.rs + plugin_hooks/follow_voice_user.rs + context_menu.rs + ui.rs: adds a "Follow User" checkbox to friend menus and follows their `VOICE_STATE_UPDATE` channel moves (`onlyWhenInVoice`, `leaveWhenUserLeaves`).',
    'FrequentQuickSwitcher': 'quickswitcher.rs + plugin_hooks.rs: ranks quick switcher results strictly by descending channel `total_uses` filtered by the search query.',
    'IrcColors': 'plugins/irc_colors.rs + plugin_hooks/irc_colors.rs + ui.rs: xxHash64-based deterministic HSL username colors across chat and optionally the member list (`memberListColors`), with `lightness`, `saturation`, `seed`, `applyColorOnlyToUsersWithoutColor`, `applyColorOnlyInDms`, and DM hue-distance separation.',
    'PingNotifications': 'plugin_hooks/ping_notifications.rs + notifications.rs: customizable in-app and desktop notifications for DMs, @mentions, and friends in servers with formatted mentions, `showInActive`, and `ignoreMuted`.',
    'RecentDMSwitcher': 'plugins/recent_dm_switcher.rs + plugin_hooks/recent_dm_switcher.rs + home.rs + ui.rs: cycles recently opened 1:1 and group DMs on Ctrl+Tab / Ctrl+Shift+Tab with Alt+Tab overlay or toast feedback (`visualStyle`, `overlayMode`, `amountOfUsers`, `overlayRowLength`, `overlayShowAvatars`, `toastDurationMs`) and Clear RDMS History button.',
    'ScheduledMessages': 'plugins/scheduled_messages.rs + plugin_hooks/scheduled_messages.rs + ui.rs: composer schedule toggle, time/delay modal, per-channel rate-limited background sender (`maxMessagesPerMinute`, `checkIntervalSeconds`), notifications, phantom chat rows, and queue manager dialog.',
    'ShowBadgesInChat': 'plugin_hooks/show_badges_in_chat.rs + message_header.rs + ui.rs: renders Discord profile flag badges (`showDiscordProfile`) and cached Nitro badges (`showDiscordNitro`) ordered by position beside author names in chat headers, with visibility controls in the plugin card.',
    'ShowMeYourName': 'plugins/show_me_your_name.rs + plugin_hooks/show_me_your_name.rs + ui.rs + home.rs + autocomplete.rs + voice.rs + reaction_tip.rs + full_profile.rs: template-based formatting (`includedNames`) and brightness/hex styling across messages, replies, mentions, member list, DMs, typing, autocomplete, profiles, voice, and reactions with custom nickname storage.',
    'StatusPresets': 'plugins/status_presets.rs + plugin_hooks/status_presets.rs + status_menu.rs: adds Keep to the Set Custom Status modal, a Presets submenu in the account status popout, and persistent preset management (`plugin-status-presets`) in the plugin card.',
    'VCPanelSettings': 'plugin_hooks/vc_panel_settings.rs + voice.rs: renders collapsible output/input volume sliders and output/input/camera selectors in the voice panel with configurable visibility, default collapse (`uncollapseSettingsByDefault`), and headers.',
    'ShowAllMessageButtons': 'plugin_hooks/show_all_message_buttons.rs, hover_bar.rs: the hover bar is the expanded '
                             'one without Shift (`isExpanded` keeps its other conditions: no keyboard mode, no '
                             'picker or menu of the bar open); `noShiftDelete` and `noShiftPin` make its Delete and '
                             'Pin act at once, and `noQuickReacts` off keeps the quick reactions in it.',
    'BetterGifPicker': 'gifs.rs: opening the GIF picker shows Favorites (`state={resultType:"Favorites"}`) instead '
                       'of the categories; a search typed before stays.',
    'BypassPinPrompt': 'actions.rs, pins.rs: Pin and Unpin from the message menu and the hover bar, and the pins '
                       'popout\'s unpin, act without the question, as the three patched modules do.',
    'ReplyTimestamp': 'plugin_hooks/reply_timestamp.rs: a loaded reply preview starts, after its spine, with the '
                      'replied message\'s time in 12px `--text-muted` with an 8px gap: the time alone on the reply\'s '
                      'day (`LT`), the calendar otherwise ("Yesterday at", `L LT`).',
    'DontRoundMyTimestamps': 'dc-intl `set_round_down`, ui.rs `relative_time`: relative times (`<t:R>` stamps, `humanize` durations) floor every unit instead of rounding it, `moment.relativeTimeRounding'
                             '(Math.floor)`, while on.',
    'NoF1': 'keyboard.rs: F1 no longer toggles help (`TOGGLE_HELP` keeps Ctrl+Shift+H).',
    'MessageClickActions': 'plugin_hooks/message_clicks.rs: the original\'s click state machine (single, double, '
                           'triple click; keys held incl. Backspace and Delete; the three timeouts) and all 13 '
                           'actions with the app\'s own Edit, Reply, Delete and Pin (without their dialogs, as the '
                           'original), reactions, thread, quote. On by default (double-click to edit). '
                           'System DMs are the Discord system account\'s DM (the app keeps no `system` flag).',
    'NoPendingCount': 'unread_badges.rs and home.rs: friend request count 0, no Message Requests badge (the row stays).',
    'NoTypingAnimation': 'typing_avatar.rs: every typing indicator draws still dots and asks for no animation frames.',
    'RevealAllSpoilers': 'ui.rs: Ctrl-click a hidden spoiler opens every text spoiler of its message, Ctrl+Shift-click '
                         'those of every message the chat holds now (later ones stay hidden).',
    'UnlimitedAccounts': 'account_switcher.rs: `maxAccounts` (0 = no limit) for the list and the Add button.',
    'VoiceStats': 'plugin_hooks/voice_stats.rs: seconds with each person in your voice channel, saved every 30 s; '
                  '"Voice Time" after Member Since in the DM sidebar and the full profile. An Equicord backup brings '
                  'its totals (`VoiceStats_totals`, the one data store key read).',
    'VolumeBooster': 'User Volume (context menu, call tile menu, call tray) and Stream Volume sliders to their top x '
                     '`multiplier`; the voice engine takes the higher gain. The app syncs no volumes to the account, '
                     'so the original\'s 200% cap on the sync has nothing to cap.',
    'ChannelBadges': 'plugins/channel_badges.rs + plugin_hooks/channel_badges.rs + ui.rs + threads.rs: draws colored channel-type badges in sidebar channel rows and thread rows (including NSFW, locked, and rules badges) with configurable per-type colors and visibility switches.',
    'FriendTags': 'plugins/friend_tags.rs + plugin_hooks/friend_tags.rs + context_menu.rs + quickswitcher.rs: stores user-defined friend tag groups in `tagConfiguration` with user context menu toggles and `&tag` filtering in Quick Switcher.',
    'FriendshipRanks': 'plugins/friendship_ranks.rs + plugin_hooks/friendship_ranks.rs + badge_modal.rs + message_header.rs + ui.rs: computes seven friendship milestone tiers from relationship `since` dates, adds clickable profile badges opening the rank modal, and optionally displays rank icons beside chat headers (`showFriendsInChat`).',
    'HomeTyping': 'plugin_hooks/home_typing.rs + home.rs: switches the server rail Home button icon to animated typing dots when anyone is typing in DMs.',
    'JumpTo': 'plugin_hooks/jump_to.rs + menu.rs + context_menu.rs + ui.rs: adds Jump To First Message and Jump To Last Message to channel, thread, and DM menus using channel history fetches from ID `0` or present jumps.',
    'MessageColors': 'plugins/message_colors.rs + plugin_hooks/message_colors.rs + ui.rs: renders inline color swatches (`LEFT`, `RIGHT`, or `BOTH`) or foreground/background colored spans for hex, `rgb`, `rgba`, `hsl`, and `hsla` tokens in messages (`renderType`, `enableShortHexCodes`, `blockView`).',
    'PauseInvitesForever': 'plugin_hooks/pause_invites_forever.rs + raid_alerts.rs: restores the indefinite "Pause Indefinitely." duration toggle inside server Security Actions invite pause controls.',
    'SecretRingToneEnabler': 'plugin_hooks/secret_ringtone.rs + incoming_call.rs: replaces the regular incoming call ringtone (`onlySnow` or snowflake-seeded variants) with the secret ringtone audio variants.',
    'ShowRolesInChat': 'plugins/show_roles_in_chat.rs + plugin_hooks/show_roles_in_chat.rs + message_header.rs + context_menu.rs: shows the author\'s highest unexcluded role pill (`useRoleColor`, `showBots`) in message headers with role context menu actions to hide or unhide roles (`plugin-show-roles-in-chat-excluded`).',
    'ShowSongName': 'plugin_hooks/show_song_name.rs + presence.rs: displays the Spotify track title instead of the artist on presence status lines.',
    'SortFriends': 'plugins/sort_friends.rs + plugin_hooks/sort_friends.rs + friends.rs: sorts pending friend requests newest-first by `since` timestamp and appends receipt dates when `showDates` is enabled.',
    'StatusWhileActive': 'plugin_hooks/status_while_active.rs + voice.rs + ui.rs: saves your previous status and switches to `statusToSet` while connected to a voice channel, restoring the saved status when disconnecting.',
    'Title': 'plugin_hooks/title.rs + main.rs + oauth.rs + ui.rs: replaces the default Gravecord window title prefix with the configured `title` text.',
    'ToneIndicators': 'plugins/tone_indicators.rs + plugin_hooks/message_colors.rs + plugin_hooks/tone_indicators.rs + ui.rs: matches built-in and `customIndicators` tone tags with `prefix` and attaches hover tooltips explaining each tag.',
    'UnreadCountBadge': 'plugins/unread_count_badge.rs + plugin_hooks/unread_count_badge.rs + ui.rs + threads.rs + unread.rs + mark_read.rs + context_menu.rs: tracks unread counts across creates, deletes, and acks and renders numeric badges on channel and thread rows (`showOnMutedChannels`, `notificationCountLimit`).',
    'VoiceButtons': 'plugin_hooks/voice_buttons.rs + voice.rs: renders quick DM chat, local or server mute, and deafen buttons on voice channel participant rows with configurable placement, naming, and self-button modes.',
    'VoiceJoinMessages': 'plugins/voice_join_messages.rs + plugin_hooks/voice_join_messages.rs + ui.rs: emits local ephemeral DM notices when filtered friends join voice channels with optional channel member lists and counts.',
    'VoiceRejoin': 'plugins/voice_rejoin.rs + plugin_hooks/voice_rejoin.rs + voice.rs + ui.rs: persists active voice channel state across abrupt disconnects or restarts (`rejoinDelay`, `rejoinTimeout`, `applyOnlyToDms`, `preventReconnectIfCallEnded`) and automatically rejoins when eligible.',
    'AutoJumpToMessage': 'plugin_hooks/auto_jump_to_message.rs + notifications.rs: opens the channel from desktop notifications on unmuted channels when `onlyWhenUnfocused` allows.',
    'BetterBackreading': 'plugins/better_backreading.rs + plugin_hooks/better_backreading.rs + jump.rs + unread.rs + message_window.rs: configures `messageLoadBuffer` for edge history fetching, `imageScrollMargin` for preloading cached edge attachment images, custom `messageCount` / `useDiscordMessageCount` fetch & window truncation bounds, per-account saved channel scroll position & oldest-unread opening (`channelOpenScrollMode`, `maximumLastReadAge`), earlier Jump To Present bar (`showJumpToPresentSooner`, scrolling to bottom without replacing loaded messages), `addChatbarButton` opening-position radio menu, and `Clear Saved History` on the plugin card.',
    'BetterBanReasons': 'plugins/better_ban_reasons.rs + plugin_hooks/better_ban_reasons.rs + member_actions.rs: adds custom ban `reasons` presets, per-reason history deletion defaults, and `isTextInputDefault` in the ban dialog.',
    'ClickableRoles': 'plugin_hooks/clickable_roles.rs + profile_other.rs + ui.rs: clicking role pills in profile popouts or role headers in the member list opens the role members popout.',
    'DiscordDevBanner': 'plugins/discord_dev_banner.rs + plugin_hooks/discord_dev_banner.rs + ui.rs: draws a slim developer banner across the top of the window formatted from `format`.',
    'HopOn': 'plugins/hop_on.rs + plugin_hooks/hop_on.rs + ui.rs: matches incoming messages in the active channel against `regex` and opens `url`.',
    'Ingtoninator': 'plugins/ingtoninator.rs + plugins.rs `outgoing_send` + plugin_hooks/ingtoninator.rs + ui.rs: suffixes `-ington` to one eligible outgoing word and adds a composer toggle button (`showIcon`, `isEnabled`).',
    'InRole': 'plugin_hooks/in_role.rs + plugin_commands.rs + context_menu.rs + menu.rs + ui.rs: lists loaded guild members holding a role via `/inrole`, role context menus, or message role mentions.',
    'LastActive': 'plugin_hooks/last_active.rs + context_menu.rs + menu.rs + ui.rs: adds "Your Last Message" and "User\'s Last Message" menu actions using channel message search to jump to the latest message.',
    'LoadingQuotes': 'plugins/loading_quotes.rs + plugin_hooks/loading_quotes.rs + splash.rs: replaces startup loading quotes from preset, custom `additionalQuotes` (`additionalQuotesDelimiter`), and seasonal sets (`enableDiscordPresetQuotes`, `enablePluginPresetQuotes`).',
    'MediaPlaybackSpeed': 'plugin_hooks/media_playback_speed.rs + video_player.rs + video_vod.rs + voice_message.rs + audio_attachment.rs + dc-voice `voice_player.rs`: applies default speeds (`defaultVoiceMessageSpeed`, `defaultVideoSpeed`, `defaultAudioSpeed`) and cycles 0.25x-3.5x on inline players.',
    'MentionAvatars': 'plugin_hooks/mention_avatars.rs + ui.rs: draws user avatars and role icons inside inline mention chips and optionally hides `@` (`showAtSymbol`).',
    'MessageBurst': 'plugins/message_burst.rs + plugin_hooks/message_burst.rs + ui.rs: edits your previous message to merge consecutive sends within `timePeriod` (`shouldMergeWithAttachment`, `useSpace`).',
    'MessageFetchTimer': 'plugin_hooks/message_fetch_timer.rs + jump.rs + ui.rs: times channel message loads and renders the elapsed badge and tooltip in the composer (`showIcon`, `showMs`, `iconColor`).',
    'MessageNotifier': 'plugin_hooks/message_notifier.rs + ui.rs: raises clickable desktop notifications when tracked `users` send messages outside the current channel.',
    'NoRPC': 'plugin_hooks/no_rpc.rs + rpc.rs: keeps the local Discord RPC server from starting while enabled.',
    'ReactionTimestamps': 'plugins/reaction_timestamps.rs + plugin_hooks/reaction_timestamps.rs + reactions_modal.rs + ui.rs: records live reaction timestamps from gateway dispatches and displays them in the reactions modal.',
    'StreamerModeOn': 'plugin_hooks/streamer_mode_on.rs + voice_video.rs: enables Streamer Mode when starting a Go Live stream and restores it when the stream ends.',
    'ToggleVideoBind': 'plugins/toggle_video_bind.rs + plugin_hooks/toggle_video_bind.rs + ui.rs: toggles your call camera when `keyBind` is pressed with `reqCtrl`, `reqShift`, and `reqAlt`.',
    'UrlHighlighter': 'plugins/url_highlighter.rs + plugin_hooks/url_highlighter.rs + embed.rs + ui.rs: highlights URLs matching glob `patterns` (`boldUrls`, `highlightEmbeds`).',
    'VoiceChatUtilities': 'plugin_hooks/voice_chat_utilities.rs + context_menu.rs: adds a "Voice Tools" submenu on populated voice and stage channels to mention, mute, deafen, disconnect, or move members (`waitAfter`, `waitSeconds`).',
    'WaitForSlot': 'plugin_hooks/wait_for_slot.rs + context_menu.rs + voice.rs + plugin_notifications.rs + ui.rs: queues on full limited voice channels, notifies with optional sound (`notificationSound`), and joins when a slot opens (`autoJoin`).',
    'WhosWatching': 'plugin_hooks/whos_watching.rs + voice.rs: shows active stream spectators on hover over the stream icon and in a clickable avatar row below the stream panel (`showPanel`).',
    'BannersEverywhere': 'plugins/banners_everywhere.rs + plugin_hooks/banners_everywhere.rs + ui.rs + home.rs: draws cached profile or USRBG banners behind member list and DM rows, stripping animated extensions when `animate` is false and respecting `preferNameplate`.',
    'ClientTheme': 'plugins/client_theme.rs + plugin_hooks/client_theme.rs + ui.rs: applies hex `color` surface and text tinting across theme tokens when native Client Themes preview is inactive, with luminance contrast warnings, preset swatches, and a Reset Color action.',
    'ExitSounds': 'plugin_hooks/exit_sounds.rs + context_menu.rs + voice.rs: adds "Set as global exit sound" to soundboard menus (`soundGuildId`, `soundId`) and plays the sound in channel before disconnecting unless deafened.',
    'FakeProfileThemes': 'plugins/fake_profile_themes.rs + plugin_hooks/fake_profile_themes.rs + dm_profile.rs + profile_editor/panel.rs: encodes and decodes invisible 3y3 `[#rrggbb,#rrggbb]` profile themes in bios, arbitrates priority with `nitroFirst`, strips raw tag characters from displayed bios, and adds Copy 3y3 controls.',
    'Ghosted': 'plugins/ghosted.rs + plugin_hooks/ghosted.rs + ui.rs + home.rs + context_menu.rs: detects unanswered DMs with filters (`ignoreGroupDms`, `ignoreBots`, `exemptedChannels`, `maxInactiveTimeMs`), renders a rail counter (`showIndicator`) and DM badges (`showDmIcons`), adds Mark as Not Ghosted, and opens a Ghosted DMs modal.',
    'GuildPickerDumper': 'plugin_hooks/guild_picker_dumper.rs + context_menu.rs: adds server menu Download Emojis and Download Stickers actions that pack server assets into a ZIP in Downloads.',
    'Husk': 'plugins/husk.rs + plugin_hooks/husk.rs + hover_bar.rs + ui.rs: adds a message hover bar reaction button using server lookup (`findInServer`) or fallback (`emojiName`, `emojiID`).',
    'IdleAutoRestart': 'plugins/idle_auto_restart.rs + plugin_hooks/idle_auto_restart.rs + running_games.rs: relaunches the client when system idle time exceeds `idleMinutes` while enabled (`isEnabled`) and not in a voice call.',
    'IRememberYou': 'plugins/i_remember_you.rs + plugin_hooks/i_remember_you.rs + ui.rs: maintains a local persistent JSON backup of DM contacts, server owners, and guild members (capped at 1000 per guild) with searchable preview and JSON export in settings.',
    'RichMagnetLinks': 'plugins/rich_magnet_links.rs + plugin_hooks/rich_magnet_links.rs + message_colors.rs: parses `magnet:?` links into clickable inline chips displaying the decoded filename (`dn`) and tracker count.',
    'RPCEditor': 'plugins/rpc_editor.rs + plugin_hooks/rpc_editor.rs + running_games.rs: applies `replacedAppIds` override rules with placeholder expansion (`:name:`, `:details:`, `:state:`, `:large_image:`, `:large_text:`, `:small_image:`, `:small_text:`), `null` clearing, activity type changes, and asset/timestamp removal.',
    'SaveFavoriteGIFs': 'plugins/save_favorite_gifs.rs + plugin_hooks/save_favorite_gifs.rs + plugin_commands.rs + gifs.rs: exports favorite GIF URLs via native save dialog (`/savegifs`, `/saveworkinggifs`, `showToolboxButton`, and settings card actions).',
    'ShowMessageEmbeds': 'plugins/show_message_embeds.rs + plugin_hooks/show_message_embeds.rs + menu.rs: adds Show Embed / Remove Embed context actions normalizing YouTube/X/TikTok URLs and unfurling embeds via Discord.',
    'VoiceChannelLog': 'plugins/voice_channel_log.rs + plugin_hooks/voice_channel_log.rs + ui.rs + soundboard.rs + context_menu.rs: records voice joins, leaves, moves, mute/deafen, camera, screenshare, stage requests, and soundboard effects (`logJoinLeave`, `logSoundboard`, `logMuteDeafen`, `logVideo`, `logStream`, `logActivity`, `ignoreBlockedUsers`, `soundboardFileType`, `soundboardVolume`) with header/channel menu viewer and audio preview/save.',
    'VoiceMessagesInBackground': 'plugin_hooks/voice_messages_in_background.rs + voice_message.rs + ui.rs: keeps voice message audio playing across channel switches with a header mini player for pause/resume, jump to message, and stop.',
    'WhitelistedEmojis': 'plugins/whitelisted_emojis.rs + plugin_hooks/whitelisted_emojis.rs + picker.rs + autocomplete.rs + context_menu.rs: filters picker categories, search, and autocomplete by the persisted whitelist (`defaultEmojis`, `serverEmojis`, `disableToasts`) with context menu toggles and JSON import/export/reset in settings.',
    'WigglyText': 'plugins/wiggly_text.rs + plugin_hooks/wiggly_text.rs + message_colors.rs + inline.rs: animates `<~text~>`, `^~text~^`, and `)~text~(` segments per glyph according to `intensity` (honoring reduced motion).',
    'Animalese': 'plugins/animalese.rs + plugin_hooks/animalese.rs + sounds.rs + ui.rs: synthesizes Animal Crossing style speech babble from incoming messages (`volume`, `speed`, `pitch`, `messageLengthLimit`, `processOwnMessages`, `soundQuality`).',
    'BetterSessions': 'plugins/better_sessions.rs + plugin_hooks/better_sessions.rs + settings/account_panels.rs + running_games.rs + ui.rs: adds custom session naming, NEW login badges, OS tinting, RFC3339 hover tooltips, and periodic background login alerts (`backgroundCheck`, `checkInterval`).',
    'CustomFolderIcons': 'plugins/custom_folder_icons.rs + plugin_hooks/custom_folder_icons.rs + rail_folders.rs + rail_folder_menu.rs: sets custom local or HTTPS icons with size scaling and optional solid backdrop (`solidIcon`) on closed rail folders.',
    'CustomSounds': 'plugins/custom_sounds.rs + plugin_hooks/custom_sounds.rs + sounds.rs: overrides UI soundpacks (`soundpack`) and individual UI sounds with custom audio files and per-sound volume scaling.',
    'EquicordToolbox': 'plugin_hooks/equicord_toolbox.rs + ui.rs: adds a header-bar toolbox button and popout with quick actions and an inline plugin toggle list (`showPluginMenu`).',
    'Equissant': 'plugin_hooks/equissant.rs + ui.rs + sounds.rs: plays a croissant sound through `sounds.rs` every `amount` window clicks.',
    'FastDeleteChannels': 'plugins/fast_delete_channels.rs + plugin_hooks/fast_delete_channels.rs + ui.rs: displays quick channel-delete trash icons on manageable rows while holding `keyBind` with `reqCtrl`, `reqShift`, and `reqAlt`.',
    'FriendCodes': 'plugin_hooks/friend_codes.rs + friends.rs + ui.rs: lists, generates, copies, and revokes friend codes directly inside the Add Friend page.',
    'KeyboardSounds': 'plugins/keyboard_sounds.rs + plugin_hooks/keyboard_sounds.rs + ui.rs + sounds.rs: plays OperaGX or osu! keypress audio (`volume`, `soundPack`) on global keystrokes.',
    'Moyai': 'plugins/moyai.rs + plugin_hooks/moyai.rs + ui.rs + soundboard.rs + sounds.rs: plays Moyai audio on 🗿 messages, reactions, and voice effects (`volume`, `quality`, `triggerWhenUnfocused`, `ignoreBots`, `ignoreBlocked`).',
    'NewPluginsManager': 'plugins/new_plugins_manager.rs + plugin_hooks/new_plugins_manager.rs + settings/mods.rs + ui.rs: compares current plugins and settings against the saved baseline on startup to show a summary modal and NEW pills in Plugins settings.',
    'PartyMode': 'plugins/party_mode.rs + plugin_hooks/party_mode.rs + ui.rs: triggers typing combo bursts and window-edge confetti/shake overlays scaled by `superIntensePartyMode`.',
    'ProfileSets': 'plugins/profile_sets.rs + plugin_hooks/profile_sets.rs + profile_editor.rs + profile_editor/panel.rs: saves and restores local profile presets (name, pronouns, bio, colors, avatar, banner) inside Edit Profiles (`avatarSize`).',
    'QuickThemeSwitcher': 'plugins/quick_theme_switcher.rs + plugin_hooks/quick_theme_switcher.rs + settings/theme_state.rs + ui.rs: cycles built-in themes, client presets, and local JSON themes via Ctrl+Shift+Arrows (`includeLocal`, `includeOnline`, `sortOrder`, `autoRefresh`, `showNotifications`).',
    'RandomVoice': 'plugins/random_voice.rs + plugin_hooks/random_voice.rs + ui.rs: adds a user panel button and keybind (`keybind`, `keybindEnabled`) to join random voice channels matching user, slot, limit, server, and state filters, plus `leaveEmpty`.',
    'StartupTimings': 'plugins/startup_timings.rs + plugin_hooks/startup_timings.rs + start_trace.rs: captures startup trace timestamps and displays the timing breakdown with clipboard export in settings.',
    'CursorBuddy': 'plugins/cursor_buddy.rs + plugin_hooks/cursor_buddy.rs + ui.rs: renders an animated Oneko cat or roaming horse sprite following the cursor across the window (`buddy`, `speed`, `fps`, `size`, `fade`, `freeroam`, `shake`, `furColor`, `outlineColor`).',
    'Dearrow': 'plugins/dearrow.rs + plugin_hooks/dearrow.rs + net.rs + ui/embed.rs: replaces YouTube embed titles and thumbnails from the DeArrow API (`hideButton`, `replaceElements`, `dearrowByDefault`) with per-embed title/thumbnail toggle chips.',
    'GitHubRepos': 'plugins/github_repos.rs + plugin_hooks/github_repos.rs + net.rs + ui/full_profile.rs + ui/profile_other.rs: displays public GitHub repositories in full profile tabs and profile popouts (`showStars`, `showLanguage`).',
    'ImplicitRelationships': 'plugin_hooks/implicit_relationships.rs + ui/friends.rs: adds an Implicit tab in Friends listing communication-affinity users without existing relationships (`sortByAffinity`).',
    'InvisibleChat': 'plugins/invisible_chat.rs + plugin_hooks/invisible_chat.rs + ui/menu.rs + ui/hover_bar.rs + ui.rs: hides secret messages under cover text using authenticated zero-width steganography with encryption and decryption modals (`savedPasswords`).',
    'MessageTranslate': 'plugins/translate_ext.rs + plugin_hooks/message_translate.rs + net.rs + ui.rs: translates incoming messages automatically (`targetLanguage`, `excludedLanguages`, `confidenceRequirement`, `autoTranslate`, `skipOwnMessages`, `skipBotMessages`, `ignoredGuilds`, `ignoredChannels`, `ignoredUsers`, `showIndicator`, `showOriginal`).',
    'MicLoopbackTester': 'plugin_hooks/mic_loopback_tester.rs + ui/settings/voice.rs + ui.rs: adds a user-panel mic loopback toggle button backed by the native voice preview and loopback path.',
    'Snowfall': 'plugins/snowfall.rs + plugin_hooks/snowfall.rs + ui.rs: draws non-blocking falling snow particles over the viewport (`typeOfSnow`, `maxSize`, `speed`, `flakesPerSecond`).',
    'SongLink': 'plugins/song_link.rs + plugin_hooks/song_link.rs + net.rs + ui.rs: resolves music URLs via song.link and displays quick platform links and metadata under messages (`servicesSettings`, `userCountry`, `includeMetadata`).',
    'TidalEmbeds': 'plugin_hooks/tidal_embeds.rs + ui/embed.rs: embeds TIDAL track, album, playlist, video, and mix cards directly via the client web frame host.',
    'Timezones': 'plugins/timezones.rs + plugin_hooks/timezones.rs + net.rs + ui.rs + ui/full_profile.rs + ui/profile_other.rs + ui/context_menu.rs: shows local times on message headers and profiles with database lookups and local per-user overrides (`showOwnTimezone`, `twentyFourHourFormat`, `showTimezoneInfo`, `showMessageHeaderTime`, `recipientTimezoneInDms`, `showProfileTime`, `useDatabase`, `preferDatabaseOverLocal`, `databaseUrl`, `showLocalTimezone`, `askedTimezone`).',
    'ToastNotifications': 'plugins/toast_notifications.rs + plugin_hooks/toast_notifications.rs + ui/notifications.rs + ui.rs: shows configurable in-window toast cards for DMs, groups, friends, and servers (`position`, `timeout`, `opacity`, `maxNotifications`, `disableInStreamerMode`, `respectDoNotDisturb`, `directMessages`, `groupMessages`, `friendServerNotifications`, `ignoreUsers`, `notifyFor`).',
    'Translate': 'plugins/translate_ext.rs + plugin_hooks/translate.rs + net.rs + ui/menu.rs + ui/hover_bar.rs + ui.rs: translates received messages on demand and outgoing composer text automatically (`service`, `deeplApiKey`, `kagiSession`, `receivedInput`, `receivedOutput`, `sentInput`, `sentOutput`, `autoTranslate`, `showAutoTranslateTooltip`).',
    'AddAttachments': 'plugins/add_attachments.rs + plugin_hooks/add_attachments.rs + net.rs + ui/hover_bar.rs + ui/menu.rs + ui.rs: adds a toolbar, message menu, and edit-box attach button to upload and append files to your own edited messages.',
    'ChannelTabs': 'plugins/channel_tabs.rs + plugin_hooks/channel_tabs.rs + ui/context_menu.rs + ui/settings/voice/extra.rs + ui/keyboard/focus.rs: browser-style top or bottom channel tab strip and bookmark bar with persisted tabs, folders, unread dots, keyboard shortcuts, and context menus.',
    'CollapsibleUI': 'plugins/collapsible_ui.rs + plugin_hooks/collapsible_ui.rs + ui/settings/voice/extra.rs + ui.rs: adds header collapse buttons for server rail, channel list, members list, chat buttons, titlebar, header, and user panel with draggable detached user area.',
    'MarkdownTables': 'plugins/markdown_tables.rs + plugin_hooks/markdown_tables.rs + ui.rs: parses GitHub-Flavored Markdown and loose pipe tables outside code blocks and renders native aligned tables with Table/Raw toggle (`hideToggle`).',
    'MessageLinkEmbeds': 'plugins/message_links.rs + plugin_hooks/message_link_embeds.rs + ui.rs: fetches linked Discord message URLs with permission checks and displays rich or AutoMod-style message preview cards below messages (`messageBackgroundColor`, `automodEmbeds`, `listMode`, `idList`).',
    'MessageLinkTooltip': 'plugins/message_links.rs + plugin_hooks/message_link_tooltip.rs + ui.rs: shows message preview tooltips when hovering message links, reply headers, and forwarded messages (`onLink`, `onReply`, `onForward`, `display`).',
    'MusicRichPresence': 'plugins/music_rich_presence.rs + plugin_hooks/music_rich_presence.rs + net.rs + ui/running_games.rs + ui.rs: polls Last.fm or ListenBrainz with MusicBrainz/Cover Art Archive artwork lookup and sets Listening/Playing Discord Rich Presence in a dedicated activity slot.',
    'PetPet': 'plugins/petpet.rs + plugin_hooks/petpet.rs + net.rs + ui/plugin_hooks/plugin_commands.rs + ui.rs: implements `/petpet` slash command downloading VenPlugs petpet frames, encoding an animated headpat GIF natively, and attaching it as an upload.',
    'ReviewDB': 'plugins/review_db.rs + plugin_hooks/review_db.rs + plugin_hooks/service_auth.rs + net.rs + ui/full_profile.rs + ui/profile_other.rs + ui/context_menu.rs + ui.rs: integrates ReviewDB OAuth sign-in, profile review sections, interactive review modal, voting, reporting, blocking, and unread review alerts.',
    'XSOverlay': 'plugins/xs_overlay.rs + plugin_hooks/xs_overlay.rs + net.rs + ui/notifications.rs + ui/incoming_call.rs: forwards DM, group, server, bot, and incoming call notifications to local XSOverlay VR over UDP or WebSocket.',
    'Dragify': 'plugins/dragify.rs + plugin_hooks/dragify.rs + ui.rs + ui/channel_drag.rs: supports dragging members, channels, DMs, and servers to the composer (or chat body with `allowChatBodyDrop`) to insert `userOutput`, `channelOutput`, or REST-created/reused invites (`inviteExpireAfter`, `inviteMaxUses`, `inviteTemporaryMembership`, `reuseExistingInvites`).',
    'EquiTweaks': 'plugins/equi_tweaks.rs + plugin_hooks/equi_tweaks.rs + dc-gateway + ui.rs + editor.rs + dm_profile.rs + message_header.rs + settings.rs + favorites.rs + active_now.rs + member_onboarding.rs + user_voice_show.rs + files.rs + live_activity.rs + sounds.rs + motion/layers.rs + plugin_hooks/equicord_toolbox.rs: toggles `removeActivitySection`, `showYourOwnActivityButtons`, `refreshSlashCommands`, `forceRoleIcon`, `accountStandingButton`, `restoreFileDownloadButton`, `noBulletPoints`, `noModalAnimation`, `disableHolidayNotifications`, `jsonGateway` (live ETF/JSON switch in `dc-gateway`), `hideVoiceIndicatorForMutedChannels`, `noOnboarding`, `removeChannelSuggestions` (Favorites Suggested Channels), `showAllBadges`, `gifPickerTyping`, and `autoCorrect`/`enableAutoCorrect` via `spellcheck.rs`. GAP: `noMirroredCamera` and `disableAdoptTagPrompt` stay in settings/hooks without patch targets because Gravecord already renders camera tiles unmirrored and has no auto-shown adopt-tag coachmark.',
    'FontLoader': 'plugins/font_loader.rs + plugin_hooks/font_loader.rs + net.rs + fonts.rs + editor.rs + code_copy.rs + ui.rs: searches Google Fonts and loads CSS2/WOFF2 font files through `net::Request::PluginFontLoad` into the local font cache, applying `selectedFont` across the UI and optionally code blocks/editors (`applyOnCodeBlocks`).',
    'GifCollections': 'plugins/gif_collections.rs + plugin_hooks/gif_collections.rs + ui/gifs.rs + ui/context_menu.rs: persists named GIF collections (`collectionsSortType`, `collectionsSortOrder`, `itemPrefix`, `collectionPrefix`, `defaultEmptyCollectionImage`, `onlyShowCollections`, `stopWarnings`, `showCopyImageLink`, `preventDuplicates`), prepends collection cover tiles to the GIF picker with collection search, adds Add to Collection / Copy Image Link context menus, and provides Rename/Info/Delete/Move/Remove dialogs and JSON import/export/reset controls.',
    'KeyboardNavigation': 'plugins/keyboard_navigation.rs + plugin_hooks/keyboard_navigation.rs + ui.rs + plugin_hooks/equicord_toolbox.rs: opens a keyboard-first navigation and action palette on the configured hotkey (`allowMouseControl` enables pointer wheel and click control) with navigation, mute/deafen/plugin toggles, debug copy, URL/fetch prompts, and card hotkey recorder.',
    'RichPresence': 'plugins/rich_presence.rs + plugin_hooks/rich_presence.rs + net.rs + ui/running_games.rs: polls enabled providers (AudioBookShelf, osu!/tosu local WebSocket, Stats.fm, Jellyfin, Plex, Navidrome + Last.fm art fallback, Gensokyo Radio) off the UI thread and updates dedicated slot `u64::MAX - 2` (`enablePresence`) with a tabbed provider settings panel.',
    'ShikiCodeblocks': 'plugins/shiki_codeblocks.rs + plugin_hooks/shiki_codeblocks.rs + net.rs + ui/code_copy.rs + ui.rs: styles fenced code blocks with bundled VS Code themes or downloaded `customTheme` JSON files, language headers (`tryHljs`), Copy button, optional devicon badges (`useDevIcon`), and `ignoredLanguages` opt-out.',
    'VcNarrator': 'plugins/vc_narrator.rs + plugin_hooks/vc_narrator.rs + speech.rs + ui/voice.rs: speaks voice join, leave, move, mute, unmute, deafen, and undeafen events via `speech.rs` (`Speech::speak_with` / `RefreshVoices`) with volume, rate, `sayOwnName`, `latinOnly`, custom message templates, and voice preview/refresh actions.',
    'DragFavoriteEmotes': 'plugins/drag_favorite_emotes.rs + plugin_hooks/drag_favorite_emotes.rs + ui/picker.rs: drags favorite emojis inside the Favorites category of the emoji picker to reorder and persist them via `favoriteEmojis` frecency updates.',
    'FavoriteAnything': 'plugins/favorite_anything.rs + plugin_hooks/favorite_anything.rs + ui/picker.rs + ui/media_image.rs + ui/files.rs + ui/context_menu.rs: toggles attachment/file favorites via hover stars or link context menus (`localThumbnails` renders media thumbnails locally) and adds a searchable `Files` tab in the expression picker to send or insert them.',
    'FixSpotifyEmbeds': 'plugins/fix_spotify_embeds.rs + plugin_hooks/fix_spotify_embeds.rs + ui/web_frames.rs: injects an idempotent `_vcVolume` Audio playback override via `WebHost::evaluate` onto `open.spotify.com/embed/` web frames using the configured `volume` percentage.',
    'MoreStickers': 'plugins/more_stickers.rs + plugin_hooks/more_stickers.rs + net.rs + ui/picker.rs: imports LINE Sticker Store packs by URL/ID and custom URL sticker packs into local storage, adds a `Stickers+` picker tab with pack rail and search, and uploads or inserts picked stickers respecting `promptToUpload`. GAP: animated APNG-to-GIF FFmpeg transcoding is not bundled; animated stickers upload or link as their source image.',
    'MusicControls': 'plugins/music_controls.rs + plugin_hooks/music_controls.rs + dc-state/spotify.rs + dc-http/spotify.rs + spotify.rs + net.rs + ui.rs: renders Spotify and TidaLuna WebSocket (`websocketURL`) playback cards above the user panel (`showSpotifyControls`, `showTidalControls`, `hoverControls`, `useSpotifyUris`, `previousButtonRestartsTrack`) alongside cached synced lyrics (`lyrica.thororen.com`) with `lyricsPosition`, `lyricDelay`, `showMusicNoteOnNoLyrics`, `showFailedToasts`, and `translateTo` / `lyricsConversion`. GAP: Romanized conversion falls back to original lines when only translation is fetched.',
    'SidebarChat': 'plugins/sidebar_chat.rs + plugin_hooks/sidebar_chat.rs + ui/context_menu.rs + ui.rs: opens any channel, thread, DM, or user DM in a docked resizable secondary chat sidebar or native floating popout window (`persistSidebar`, `persistPopoutWindows`, `popoutAlwaysOnTop`) with Swap, Popout, and inline messaging.',
    'LoginWithQR': 'plugins/login_with_qr.rs + plugin_hooks/login_with_qr.rs + ui/settings.rs + ui.rs: pure-Rust QR decoder (image picker, clipboard paste, or RA link) sending `/users/@me/remote-auth`, `/finish`, and `/cancel` via `Request::Rest` with hold-to-confirm verification modal.',
    'PictureInPicture': 'plugins/picture_in_picture.rs + plugin_hooks/picture_in_picture.rs + ui/video_player.rs: adds a PiP toggle button next to video Download and controls, pausing inline playback and launching a resizable topmost GPUI floating PiP window with continuous looping (`loop`).',
    'SekaiStickers': 'plugins/sekai_stickers.rs + plugins/sekai_stickers_data.rs + plugin_hooks/sekai_stickers.rs + net.rs + ui.rs: adds the Kanade composer button and modal with 359 Project Sekai presets, `wuff` WOFF2-decompressed font and `tiny-skia`/`ttf-parser` stroked/curved text rendering, character picker, copy PNG, save PNG, and channel attach/send (`AutoCloseModal`).',
    'SongSpotlight': 'plugins/song_spotlight.rs + net.rs + net/song_spotlight.rs + plugin_hooks/song_spotlight.rs + plugin_hooks/service_auth.rs + ui/profile.rs + ui/profile_other.rs + ui/dm_profile.rs + ui/full_profile.rs + ui.rs: Discord OAuth2 sign-in and auto-refresh for `dc.songspotlight.nexpid.xyz`, native Spotify/Apple Music/SoundCloud/Tidal/song.link parsing and metadata cards, `dc-voice` audio preview playback, profile widgets, `Tab::SongSpotlight`, and song list manager (`collapseSongList`, `profileSongsLimit`, `previewVolume`).',
    'BetterImageEditor': 'plugins/better_image_editor.rs + plugin_hooks/better_image_editor.rs + ui/image_crop.rs + ui/profile_editor.rs + ui/paste.rs + ui/uploads.rs + ui.rs: persistent local picture library with SHA-256 deduplication and PNG thumbnails, recent/pinned/cropped shelf inside image select & crop dialogs, remembered crop/zoom/rotation framing (`rememberCrop`), cropped-copy saving (`saveCropped`, `askBeforeSavingCropped`), applied history tracking, and v2 JSON export/import.',
    'FileUpload': 'plugins/file_upload.rs + net/file_upload.rs + net.rs + plugin_hooks/file_upload.rs + ui/uploads.rs + ui/paste.rs + ui/composer_plus.rs + ui/context_menu.rs + ui/menu.rs + ui.rs: multi-provider file uploader (Zipline, Nest, E-Z Host, Catbox, Litterbox, Gofile, PixelVault, PixelDrain, EncryptingHost, WebDAV Nextcloud/OwnCloud/Generic, S3 SigV4, and ShareX `.sxcu` configs) with OS keyring secret storage (`dc-auth::credentials`), automatic size-limit bypass, APNG-to-GIF conversion, fallback chain, `discord.nfp.is` embed proxy, live progress bar with cancellation, and auto-copy/chat insertion.',
    'RemixRevived': 'plugins/remix_revived.rs + plugin_hooks/remix_revived.rs + ui/uploads.rs + ui/lightbox.rs + ui/context_menu.rs + ui/menu.rs + ui.rs: native CPU pixel image markup editor (`Brush`, `Erase`, `Rectangle`, `Circle`, `Line`, `Arrow` with stroke/fill, interactive `Crop` overlay, color swatches & hex picker, size slider, and bounded undo) accessible from image menus, lightbox toolbar, and pending upload cards.',
}
TESTS = {
    'ImageFilename': 'plugins: `resolves_filenames_and_gif_host_urls_like_original`, hooks `off_state_returns_no_tooltip_and_on_respects_show_full_url`',
    'ImageLink': 'hooks: `off_state_keeps_default_inline_link_hiding`',
    'JumpToTop': 'hooks: `off_state_adds_no_jump_to_top_button`',
    'KeepCurrentChannel': 'plugins: `round_trips_saved_place_and_resolves_dm_guild_and_favorites`, hooks `off_state_disables_keep_current_channel_hooks`',
    'NotificationVolume': 'dc-voice: `volume_is_the_output_volume_times_the_factor_capped_at_one`, hooks `off_state_keeps_none_and_on_scales_slider_value`',
    'ServerSearch': 'hooks: `off_state_shows_no_server_search_button`',
    'SplitLargeMessages': 'plugins: `splits_respect_newlines_spaces_character_limit_and_utf16_surrogates`, `slowmode_gate_and_delay_match_original`, hooks `off_state_leaves_submit_path_untouched_and_on_reads_settings`',
    'EquibopStreamFixes': 'plugins: `unlock_and_resolution_cap_switches_control_720p_vs_higher_60fps`, `bitrates_follow_bpp_and_raise_caps_only_when_enabled`, `screen_settings_force_preset_box_and_validate_raised_bitrate`, hooks `off_state_leaves_stream_unchanged_and_on_applies_overrides`',
    'InstantScreenshare': 'plugins: `resolves_saved_source_and_falls_back_to_first`, `channel_gate_and_join_audio_precedence_match_original`, hooks `off_state_keeps_auto_start_and_keybind_disabled`',
    'ScreenRecorder': 'plugins: `collector_writes_valid_mp4_from_h264_and_pcm`, hooks `plus_label_toggles_between_start_and_stop_only_while_on`',
    'MoreUserTags': 'plugins: `resolves_tags_in_priority_order_with_channel_overwrites`, `hiding_owner_tag_suppresses_lower_permission_tags_for_owner`, `bot_flags_and_webhook_full_setting_follow_original`, registry `list_settings_normalize_arrays_and_keyed_objects_and_scramble`, hooks `app_tag_flags_are_inactive_while_off`',
    'TextReplace': 'plugins: `string_rules_pad_edges_and_respect_scope_and_only_if_includes`, `regex_rules_parse_flags_and_skip_unsupported_patterns`, `export_and_import_json_merge_non_empty_rules`, hooks `hooks_rewrite_only_when_on_and_respect_exempt_channels`, mods `list_editor_helpers_keep_an_empty_row_last_and_update_cleanly`',
    'BetterSearch': '`filters_read_their_answers_and_name_their_query_keys`',
    'FakeNitro': "`the_stream_bypass_needs_the_plugin_and_its_setting`, `the_emoji_and_sticker_bypasses_read_their_own_settings`, `the_receive_settings_need_the_plugin_and_read_the_three_switches`, plugins `unusable_emoji_tokens_become_links_with_the_original_s_word_boundaries`, `a_sticker_link_is_read_from_its_path_and_from_a_gif_attachment`, go_live `fake_nitro_opens_every_pair_to_a_free_account` (a free account with the bypass gets 720p/1080p/1440p 60 and Source 15/60, no HD upsell, Gaming at 1440p 60, and a 2560x1440 display at 1440p 60 is sent as 2560x1440 at 60 fps and 9 Mb/s with a 2560x1440 `max_resolution`; Source 5 stays Screenshare's).",
    'NotificationTitle': '`the_place_line_names_the_channel_thread_and_server`',
    'AutoDNDWhilePlaying': '`the_status_follows_the_games_and_comes_back`',
    'CopyEmojiMarkdown': '`copy_user_urls_and_quick_mention_write_what_the_originals_write`',
    'VoiceChatDoubleClick': '`the_second_click_within_half_a_second_joins`',
    'BlockKeywords': '`patterns_split_at_commas_outside_classes_and_quantifiers`, `words_match_whole_and_regexes_as_written`; frames 80-off/81-on (with NoBlockedMessages)',
    'CharacterCounter': '`the_colour_follows_the_share_of_the_limit`; frames cc-off/cc-on',
    'SendTimestamps': '`backticked_times_become_stamps_of_their_next_occurrence`',
    'NoBlockedMessages': '`blocked_and_ignored_messages_are_hidden_but_the_overrides_fold`, `commands_automod_and_replies_follow_their_settings`; frames 80-off/81-on (the blocked fold and the keyword message gone)',
    'WriteUpperCase': '`sentences_start_with_a_capital`',
    'Unindent': '`code_blocks_lose_their_shared_indent`; frames 80-off/81-on',
    'UserVoiceShow': '`places_follow_their_switches_and_the_glyph_its_state`; frames uvs-off/uvs-on',
    'InviteDefaults': '`invite_defaults_start_forever_unlimited_and_not_temporary`; frames invite-off (expires in 30 days) / invite-on (never expires)',
    'ReplyPingControl': '`replies_ping_by_the_lists_and_the_switch`, `you_join_or_leave_the_mentions_once`',
    'PinIcon': '`switch_only_plugins_follow_their_switch_and_the_master`; frames chat-off/rt-pin-on',
    'NoServerEmojis': '`no_server_emojis_skips_by_its_choice`; no frame (the capture server has no custom emoji)',
    'NoSystemBadge': '`switch_only_plugins_follow_their_switch_and_the_master`, tray `connected_voice_overrides_unread_with_deaf_mute_speaking_priority`',
    'CopyUserMention': '`copy_user_urls_and_quick_mention_write_what_the_originals_write`; frames cum-off/cum-on',
    'SilentTyping': '`typing_is_hidden_everywhere_but_the_listed_places_by_default`, `voice_and_a_recent_message_allow_typing_for_a_while`, `the_button_and_toggles_follow_the_original`; frames st-on (the struck-through button), st-menu (the text area submenu)',
    'CustomIdle': '`the_limit_follows_idle_timeout_and_zero_never_idles`, `coming_back_stays_idle_while_remain_in_idle_is_on`',
    'BetterPollDetails': '`an_open_poll_before_voting_takes_clicks`; frames bpd-off/bpd-on',
    'AlwaysExpandProfiles': '`switch_only_plugins_follow_their_switch_and_the_master`; frame aep-on (a profile popout opens the full profile)',
    'MessageLoggerEnhanced': "plugins: `should_ignore_follows_its_priorities`, `deleted_messages_rejoin_their_stretch`, `the_query_reads_filters_and_words`, `attachments_are_saved_by_size_and_type`, `saved_addresses_stay_in_the_folder`, `ghost_pings_and_statuses`; replay by use with injected messages, an edit and deletes: deleted, edited and ghost-pinged messages kept in the chat and in the log (with the saved picture) and restored after a restart; the log view's tabs, filter, row menu, Delete Log, Load More and Jump To Message; the message and channel menus' rows; Blacklist User, Sort and Clear Logs; Clear Message History with permanentlyRemoveLogByDefault and Remove Message (Permanent); the plugin with MessageLogger off; no logged message drawn with the master switch off. Not by use: Import and Export (system file dialogs), Browse, Open Image Cache Folder, Clear Visible/All confirmed, the time and count limits, muted switches, MESSAGE_DELETE_BULK.",
    'KeywordNotify': "plugins: `lists_follow_apply_keyword_entries`, `content_and_embeds_are_matched_with_the_flags`, `stored_entries_read_their_old_form_and_defaults`, `the_log_keeps_the_newest_once`; replay by use with injected messages: a matching message plain while off; with an entry (`deploy|fail`, Ignore Case) the mention highlight, the Keywords tab with its match highlighted, Jump and Mark As Read; the entry and the log kept after a restart; a matching DM raising the DM's mention badge while a bot's matching message stays plain; Mark As Read and Clear All. Not by use: the desktop notification itself (the fixture account is on Do Not Disturb), MESSAGE_UPDATE and loaded pages, the whitelist and blacklist boxes.",
    'QuickReply': "`the_keys_follow_the_original`, `steps_start_at_the_newest_and_end_past_either_side`, `should_mention_follows_its_three_choices`; replay by use with three injected messages: Ctrl+Up does nothing off; on it replies to the newest and then the one before, two Ctrl+Down cancel past the newest, Ctrl+Shift+Up edits your own message, shouldMention Disabled replies without the mention; the settings kept after a restart. Not by use: skipping blocked or ignored people's messages, the key in a channel without Send Messages.",
    'VoiceMessageTranscriber': "plugins: `transcripts_read_with_and_without_timestamps`, `audio_is_brought_to_sixteen_kilohertz` (a 440 Hz tone keeps its level, 12 kHz is removed, one second stays one second); replay by use on a synthetic voice message: no button off, the button and Transcription Options on, the language search, Start running the real path to Transcription Failed with the missing-runner reason and Retry, a stand-in engine's transcript with Show Timestamps and Copy Text, embed kept after a restart and the embedded box. Not by use: a real transcription (no runner), Delete all cached files with files in the folder, the timestamps and copy buttons' clicks.",
    'Streaks': "plugins: `streak_days_follow_the_activity_dates`, `streak_messages_report_until_the_day_is_complete`; replay by use with capture-only stand-ins for the service and injected DM messages: no badge off, the card's Log In to Streaks API, the 31-day badge in the DM list in the gold tier's colour and grey while your side is not in today, goldColor and showOnSelf kept after a restart, the badge on DM messages, a 401 forgetting the token with the expiry toast, your own DM message reported to the service. Not by use: the consent modal for the service's application and the token trade (a capture build never posts a grant), the service's real answers.",
    'Decor': 'plugins: `decor_addresses_and_assets`, `decor_users_are_asked_once_per_cooldown`; replay by use with capture-only stand-ins for the service: no ring off and a stand-in decoration on in the member list and over the full profile\'s avatar, kept after a refused refetch; the card signed out and signed in; Change Decoration with the pending one, the presets and the preview; Apply; the right-click menu; Create refused while one is pending; the profile editor\'s Decor tile; the guidelines step storing agreedToGuidelines; Log Out forgetting the token; signed out, the client\'s consent flow for Decor\'s application started (its refused answer shows "Failed to authorize: …"). The settings survive restarts. Not by use: the consent modal and the token trade (a capture build never posts a grant), the service\'s real answers, the file chooser of Create (a system dialog) and the upload, Delete Decoration\'s request.',
    'LimitlessScreenshare': "`presets_follow_the_original_defaults_and_rules`, `sliders_and_the_throttle`, dc-media `unlocked_settings_take_any_height_and_rate_the_encoder_does` (900p 90 from a 1080p display is 1600x900 at 90 with the high bitrate and validates; 720p 24; no upscale; no rate past 240); replay by use: the pinned picker with the plugin off, the presets unlocked to 1440p 60 on, the Frame Rate slider dragged to 97 FPS, presets added in the card (90 fps; 900p, sorted before 1080p) and the add box's error, Round Resolution, the resolution slider in 10p steps, the settings kept after restarts, the running stream's Stream Quality menu with both sliders and the presets. Not by use: a stream restarted at an unlocked choice (a capture run cannot share a real screen), the Stream Quality slider's cooldown, a single click on the picker's slider (a drag moves it), Enter in the add box (the plus button adds). Whether Discord's servers accept a resolution or rate off the official table is not known.",
    'GifMaker': "`sizes_fit_the_maximum_and_are_clamped`, `links_and_bytes_are_told_apart`, `a_video_is_sampled_thirty_times_a_second_up_to_two_hundred`, `a_still_becomes_a_one_frame_gif_with_its_caption_band`, `the_bubble_covers_the_top_and_frames_keep_their_delays`; replay by use with an injected picture message: no row off, Make GIF at the menu's end on, the dialog at the picture's size, Caption with the bubble's tip where the preview was clicked, Send putting export.gif in the message box, the mode and text kept after restarts, a GIFV MP4 through Image Actions made into a GIF with its caption at the MP4's own size, Edit GIF from a picker favourite's menu. Export's file is not seen by use (a capture run writes nothing into Downloads).",
    'BetterFolders': "`the_folder_icon_follows_its_setting`, `selecting_a_server_follows_the_flux_rules`; replay by use with a folder of three servers made by `rail folder`: the pinned open folder off, the column with the folder's icon and strip on, Keep Icons, Show Folder Icon Never, the settings kept after a restart, Close Others, Close All Folders, Close All Home Button. Force Open and Close Server Folder by their tests only (a server of a closed folder cannot be reached by a click there).",
    'Experiments': "plugins: `the_table_holds_both_systems_and_their_options`, `overridden_and_newer_come_first`, `search_ranks_by_matched_words`, `overrides_round_trip_and_summaries_count`, hooks: `an_override_is_kept_and_cleared`, dc-state: `overrides_win_and_outlive_a_new_ready`; replay by use: no page off, the Staff Only page with the warning on, the search and an opened row, a user override (Variant 1 of 2026-02-friends-list puts the Friends button in the title bar) kept after a restart and gone with the plugin off, the overridden row first with Clear Override, real user and guild assignments read, a guild override (2026-04_voice_user_duration Treatment 1) opening the voice user's hover popout, Clear Override emptying the stored overrides",
    'Quoter': "`custom_emojis_become_marks`, `file_names_follow_the_preview`, `grayscale_keeps_the_luminosity`, `the_quote_fits_and_draws_with_the_cached_font`, `emoji_sources_are_the_cdn_files`; replay by use with an injected message: no Quote row off, Quote at the menu's end on, the dialog's picture with grayscale, fade, fitted text, the mention as @username and the author rows, the switches and the watermark (cut at 32 characters) stored and restored after a restart, Send putting the GIF in the message box, Export logging it (a capture run writes nothing into Downloads, so the saved file is not seen by use)",
    'BetterGifAltText': '`a_gif_reads_the_words_of_its_name`, `other_pictures_and_written_alt_text_stay`, `at_most_twenty_words_and_three_hundred_units`, `plugin_off_keeps_the_alt_as_it_is`; replay by use: an injected GIF attachment\'s View Details shows no Description row off and "GIF - happy cat dance" on, still on after a restart; the accessible names are not seen by use (the harness reads no accessibility tree)',
    'BetterAudioPlayer': '`the_analyser_reads_silence_as_the_node_does`, `a_tone_lights_its_bin_and_the_wave_swings`, `the_scope_spans_the_box_and_takes_the_last_points_colour`, `bars_stop_at_the_right_edge_and_scale_to_the_loudest`, `colors_read_as_rgb_or_hex_with_the_default_otherwise`; replay by use with an injected sweep.wav attachment: nothing drawn off; on, the scope and bars over the playing card, the last frame kept when paused, spectrographSolidColor and oscilloscopeColor applied and kept after a restart',
    'BetterPlusReacts': '`pluses_count_the_messages_back`, `the_list_opens_for_several_pluses`; replay by use: `++:thu` opens Add reaction and Enter reacts, with the plugin off it opens nothing; the enabled state survives a restart',
    'FullSearchContext': "`copy_author_id_follows_copy_message_id`; replay by use: a result from a voice channel's chat opens the short menu off and the full menu on; Copy Author ID, Copy Message Link and Reply act on the result's channel; the enabled state survives a restart",
    'SedEnhanced': '`the_wider_pattern_matches_as_the_original`, `text_and_expressions_follow_the_original`, base `the_sed_rule_follows_the_pinned_pattern`, `text_replacement_is_javascripts`, `groups_expand_by_number_and_name`; replay by use: off `s|world|there|g` is sent as text, on it and `s/w(or)ld/[$1]/` (regexByDefault true) edit with nothing sent, `s/(/x/` sends nothing; regexByDefault stored and kept after a restart',
    'ShowHiddenThings': "`every_switch_is_on_by_default_and_off_with_the_plugin`; replay by use with the account made a non-moderator by GUILD_UPDATE: the timeout clock, the rail's Invites paused line and the user menu's Open in Mod View, each off and on; showModView and showInvitesPaused stored false and kept after a restart",
    'ValidReply': '`the_first_message_of_the_answer_decides`; replay by use: two not-loaded reply bars; after a restart with the plugin kept on, hovering loads the real message and the unknown id reads deleted; with the plugin off nothing changes',
    'AltKrispSwitch': '`the_switch_turns_to_none_only_while_on`; replay by use: the popout switch off stores None (2) and keeps it after a restart, plugin off stores Standard (1)',
    'ClipUpload': '`names_read_as_the_original_reads_them`, `metadata_is_read_after_the_footer`, `dates_round_trip_through_the_field`, `bodies_carry_the_clip_fields`, `a_picked_file_is_stamped_in_a_copy`',
    'CustomRPC': '`activities_read_as_create_activity_builds_them`, `checks_read_as_the_form_writes_them`, `fields_check_as_the_form_checks`',
    'ExpressionCloner': '`stickers_follow_the_originals_tables`, dc-proto `an_entry_leaves_its_map_and_the_rest_stays`',
    'BetterForwards': '`resends_read_as_the_original_writes_them`, `embeds_split_as_the_original_splits_them`',
    'MessageLogger': '`diffs_follow_create_word_diff`, `ignore_rules_follow_should_ignore`, `dropped_attachments_stay_in_place`',
    'PermissionsViewer': '`every_bit_has_a_title_and_the_order_is_the_originals`, `entries_and_grants_follow_the_original`',
    'Translate+': '`languages_are_found_as_the_original_finds_them`, `dictionaries_apply_as_in_the_original`, `nothing_is_offered_while_off`',
    'SteamStatusSync': '`statuses_map_as_the_original`',
    'FixYoutubeEmbeds': '`dc_webhost::youtube::tests` (3), `long_descriptions_fold_to_twenty_characters`, `youtube_policy_defaults_off_when_plugin_disabled`',
    'TenorGifSearch': '`the_provider_and_badges_follow_the_original`, `answers_take_discord_shapes`',
    'SpotifyCrack': '`the_defaults_follow_the_original`',
    'SearchFix': '`past_5000_the_order_flips_from_the_start`',
    'GlobalBadges': '`badges_follow_the_switches_and_blocked_mods`',
    'UserPFP': '`userpfp_pictures_are_asked_for_still`',
    'USRBG': '`banners_follow_the_list_and_nitro_first`',
    'StreamingCodecDisabler': '`only_the_switch_takes_h264_out`',
    'VoiceMessages': '`the_waveform_follows_generate_waveform`',
    'UnlockedAvatarZoom': '`the_slider_reaches_the_multiplier`',
    'BetterQuickReact': '`the_grid_scrolls_a_row_at_a_time`',
    'BypassStatus': '`ids_and_mentions_follow_the_original`',
    'RelationshipNotifier': '`texts_and_names_follow_the_original`, `the_timeout_waits_while_hovered`',
    'ZipPreview': '`an_archive_reads_as_unzip_sync_does`, `helpers_follow_the_original`',
    'SilentMessageToggle': '`the_prefix_and_settings_follow_the_original`, `auto_disable_takes_the_toggle_once`',
    'MoreCommands': '`the_text_commands_follow_the_original`, `uwuify_replaces_words_and_keeps_links`, `transform_applies_case_form_reversal_and_repeats`, `the_cloud_follows_the_original_numbers`, `every_command_has_a_distinct_name`',
    'MuteChannelMentions': '`ids_parse_as_the_original_splits_them`, dc-state `hidden_channels_show_nothing_or_only_direct_mentions_since_the_ack`; frame mcm-menu; plugins-off channel-menu, chat',
    'AccountPanelServerProfile': '`the_menu_names_the_other_popout_and_shows_the_check`; frames apsp-menu/apsp-profile; plugins-off account-panel',
    'FavoriteEmojiFirst': 'frames fef-on/fef-off/fef-top (:smi with smiling_imp a favourite, demo-favorite); plugins-off emoji-autocomplete',
    'FullVCPFP': '`the_server_avatar_comes_first_at_1024`; frame fvp-on (callsim); plugins-off voice-profile, user-volume',
    'BetterRoleDot': '`colours_copy_as_color_strings_and_switches_read`; frame brd-both; plugins-off chat, member-list, profile-popout',
    'NoNitroUpsell': '`no_nitro_upsell_reads_as_nitro_only_while_on`; frames nnu-on/nnu-off (Appearance: Color Themes as Nitro); plugins-off gif-picker, settings-appearance',
    'WhoReacted': '`five_at_most_with_the_rest_counted`; frame wr-on (demo-reactors); plugins-off reactions, chat',
    'BetterActivities': '`the_settings_follow_the_original_defaults`, `pictures_follow_get_application_icons`, `without_assets_the_application_icon_or_xbox_stands_in`, `twitch_goes_first_or_at_its_place`',
    'BetterBlockedUsers': 'plugins-off chat, dm-list (the hooks return false off)',
    'BetterCommands': 'command table test (`every_plugin_with_commands_is_defined`)',
    'BetterRoleContext': '`rows_follow_what_the_role_offers_in_the_original_order`, `colors_copy_as_css_hex_and_the_format_defaults_to_png`; frames brc-menu, brc-members, brc-icon, brc-edit (synthetic hoisted role); plugins-off role-header',
    'BiggerStreamPreview': 'frame bsp-menu (callsim peer live, row at the end of the voice row menu); plugins-off user-volume, voice-profile',
    'ClipsEnhancements': '`tagging_matches_by_the_name_s_ends`, `labels_follow_the_messages`; frame ce-length (with NoNitroUpsell: the Clips page needs Nitro in a capture run, so plugins-off has no Clips scenario; the plugin-off lists are the clips label tests)',
    'FriendInvites': '`answers_read_as_the_original_writes_them`, `every_plugin_with_commands_is_defined`; frame ssc-commands (the three commands among Built-In); plugins-off slash-list',
    'SpotifyShareCommands': '`answers_read_as_the_original_writes_them`; frames ssc-commands, ssc-none (Clyde: not listening); plugins-off slash-list',
    'MessageTags': '`arguments_and_responses_follow_the_original`; frames mt-dialog (/tags create, arguments detected), mt-run (/greet with user:World sends Hello World! I am feeling great.)',
    'NewGuildSettings': '`defaults_follow_the_switches`, `only_a_recent_join_counts`; frame ngs-menu; plugins-off guild-menu',
    'OpenInApp': '`links_become_the_apps_addresses`, `every_switch_defaults_on`; plugins-off send-link, masked-link',
    'PinDMs': '`categories_round_trip_and_order_by_recency_or_as_kept`, `the_pin_menu_offers_categories_or_unpin_and_moves`, `swaps_stay_inside_the_list_and_settings_default_off`; frames pd-menu, pd-sub, pd-dialog, pd-list, pd-folded, pd-catmenu; plugins-off dm-list, user-menu',
    'SuperReactionTweaks': '`super_reactions_start_on_only_with_the_switch`; plugins-off reactions',
    'PreviewMessage': '`the_preview_is_yours_ephemeral_and_carries_the_files`; frames pm (the eye leads the bar), pm-shown (Only you can see this)',
    'ServerInfo': '`acronyms_and_levels_follow_the_original`, `sorting_defaults_to_display_names`; frames si-menu, si-info, si-friends, si-mutual; plugins-off guild-menu',
    'GreetStickerPicker': '`the_menu_has_the_mode_and_the_six_stickers`; menu unit test; frame gsp-menu (synthetic join message, right click on Wave to say hi!)',
    'ImageZoom': '`the_wheel_follows_the_original`',
    'IgnoreActivities': '`kinds_are_ignored_by_their_switch_and_custom_status_never`, `the_ids_list_blacklists_or_whitelists`, `an_ignored_game_goes_by_its_id_or_its_exe`; no frame (the capture profile has no registered game); plugins-off: the filter sits on the presence path, which a capture never sends',
    'ViewIcons': '`addresses_follow_open_image`, `settings_default_to_webp_at_1024`, `the_group_goes_before_the_last_one`; frames vi-menu (View Avatar group before Open in Mod View), vi-guild (no icon, no rows); plugins-off user-menu, channel-menu',
    'ValidUser': '`keys_carry_the_user`; frame vu-after (hover logs the GET, `plugin demo-user` answer shows @Discord); plugins-off mentions',
    'RoleColorEverywhere': '`each_place_has_its_switch_and_messages_need_theirs`, `oklab_mix_matches_the_css_ends_and_middle`; frames msg-on/msg-off (mention and message colour), brc-menu (role header); plugins-off mentions, role-header',
    'TypingTweaks': '`bold_runs_become_people_and_many_use_the_alternative_line`; frames tt-on/tt-off; plugins-off typing',
    'UserMessagesPronouns': '`server_pronouns_first_then_the_accounts_formatted`; frame ump-on; plugins-off chat',
    'DownloadAllAttachments': '`names_are_made_unique_as_the_original_does`, `the_archive_holds_each_file_stored_with_its_crc`, `sources_size_check_and_toasts_follow_the_original`, `download_all_saves_what_answered_as_a_zip_or_one_file` (local server); frame daa-on; plugins-off attachment-hover, hover-bar',
    'AlwaysAnimate': '`each_switch_plays_its_part_and_two_patches_need_none`; frames aa-on/aa-off (avatar report); plugins-off chat, member-list',
    'GameActivityToggle': '`the_button_reads_its_settings_and_names_the_next_state`; frames gat-on/gat-off/gat-old; plugins-off chat (user panel)',
    'CancelFriendRequest': 'frames cfr-on/cfr-off (an outgoing request set locally); plugins-off voice-profile, profile-popout',
    'ServerListIndicators': '`the_item_says_what_its_mode_counts`; frame sli-on; plugins-off chat (rail)',
    'ShowConnections': '`spacing_and_settings_read_as_the_original`; frame sc-on; plugins-off profile-popout, voice-profile',
    'MessagePeek': '`plugin_hooks::message_peek::tests` (8); replay captures (unopened DM list, DM in call vs no call, post-peek DM open); plugins-off dm-list',
    'PlatformIndicators': '`plugin_hooks::platform_indicators::tests` (3), `backup::tests` (badges->profiles migration); replay captures; plugins-off member-list, chat, dm-list',
    'TypingIndicator': '`the_indicator_leaves_out_who_its_settings_leave_out`; frames ti-on/ti-off; plugins-off channel-typing',
    'ReadAllNotificationsButton': '`the_button_is_a_tile_or_compact_text`; frame ranb-on; plugins-off chat (rail)',
    'FixImagesQuality': '`fix_images_quality_loads_full_resolution`; plugins-off image-menu (an attachment picture)',
    'OnePingPerDM': '`one_ping_per_dm_lets_the_oldest_unread_ping`; no frame (a sound, not a picture)',
    'VoiceDownload': 'frames vd-on/vd-off/vd-pair; plugins-off chat (the voice message is in view)',
    'CallTimer': '`plugin_hooks::call_timer::tests` (3); frames ct-on/ct-all; plugins-off voice-profile',
    'MemberCount': '`plugin_hooks::member_count::tests` (2); frames mc-on/mc-off; plugins-off member-list',
    'AnonymiseFileNames': '`anonymised_names_follow_each_method`; frames anon-on/anon-off; plugins-off upload-card',
    'ReverseImageSearch': '`image_search_opens_each_engine_with_the_encoded_address`; frame ris-on; plugins-off image-menu',
    'BetterUploadButton': '`copy_user_urls_and_quick_mention_write_what_the_originals_write` (off); frame bub-on; '
                          'plugins-off plus-click',
    'ColorSighted': 'frames cs-on/cs-off; plugins-off dm-list, chat',
    'CopyUserURLs': '`copy_user_urls_and_quick_mention_write_what_the_originals_write`; frame url-on; plugins-off user-menu',
    'Questify': '`plugins::questify::tests` (8), `plugin_hooks::questify::tests` (3), `dc_http::tests::quest_activity_complete_*` (2), `net::tests::quest_activity_complete_flow_*` (1), `inert::tests` (quest/activity deny checks)',
    'QuickMention': '`quick_mention_sits_before_add_reaction`; frames qm-on, qm-click; plugins-off hover-bar',
    'AlwaysTrust': '`always_trust_needs_its_domain_setting`, `always_trust_deletes_servers_by_its_two_settings`; '
                   'frames trust-off/on, trust-settings',
    'ClearURLs': '`plugins::clear_urls::tests` (6); frames clearurls-off/on; plugins-off send-link',
    'DisableCallIdle': '`switch_only_plugins_follow_their_switch_and_the_master`; frames idle-off/on (195 s alone)',
    'GifPaste': '`switch_only_plugins_follow_their_switch_and_the_master`; frames gifpaste-off/on; plugins-off gif-picker',
    'NoReplyMention': '`replies_ping_only_the_listed_people_by_default`, `the_behaviour_and_shift_follow_their_settings`',
    'ShowAllMessageButtons': '`the_bar_is_expanded_and_its_buttons_ask_nothing`; frames sam-off/sam-on',
    'BetterGifPicker': '`switch_only_plugins_follow_their_switch_and_the_master`; frames bgp-off/bgp-on',
    'BypassPinPrompt': '`switch_only_plugins_follow_their_switch_and_the_master`; frames pin-off (Pin Message asks) / pin-on (it does not)',
    'ReplyTimestamp': '`the_same_day_shows_the_time_and_others_the_calendar`; frames chat-off/rt-pin-on',
    'DontRoundMyTimestamps': '`dont_round_my_timestamps_floors_relative_times`, `relative_time_follows_the_captured_wording`; frames 80-off/81-on (a <t:R> 2.6 hours ago reads 3 hours, then 2)',
    'NoF1': '`switch_only_plugins_follow_their_switch_and_the_master`',
    'MessageClickActions': '`plugin_hooks::message_clicks::tests` (11); frames mca-backspace (Delete sent), '
                           'mca-plain-click (nothing), mca-on/off, mca-settings; plugins-off double-click and its control',
    'NoPendingCount': '`no_pending_count_hides_each_badge_by_its_setting`; frames pending-off/on; plugins-off requests',
    'NoTypingAnimation': '`switch_only_plugins_follow_their_switch_and_the_master`; plugins-off typing',
    'RevealAllSpoilers': '`ctrl_reveals_the_message_and_ctrl_shift_every_loaded_message`; frames spoilers-off/on',
    'UnlimitedAccounts': '`unlimited_accounts_lifts_the_five_account_limit`; frames ua-off/ua-on; plugins-off accounts',
    'VoiceStats': '`plugin_hooks::voice_stats::tests` (5), backup import test; frames vs-dm-on/off, vs-full-on',
    'VolumeBooster': '`volume_booster_raises_the_slider_top_by_its_multiplier`; frames vb-off/vb-on; plugins-off user-volume',
    'AtSomeone': '`replaces_standalone_tokens_only`, `empty_candidates_leaves_message_unchanged`, `off_state_disables_at_someone`, `dc-state` `game_and_time_rows_follow_the_query_and_the_setting`',
    'AutoZipper': '`parses_extensions_and_matches_filenames`, `zips_targeted_files_and_folders_using_store_zip`, hooks `off_state_leaves_paths_untouched_and_reads_extensions`',
    'BetterInvites': '`off_state_disables_better_invites_and_formats_expiry`',
    'BetterMutualServers': '`off_state_and_role_limits_follow_better_mutual_servers`',
    'CleanChannelName': '`cleans_emojis_pipes_and_small_caps_like_original`, `toggles_ignored_channels_csv_cleanly`, hooks `off_state_ignored_and_editing_preserve_original_channel_name`',
    'CleanerChannelGroups': '`batch_e_switch_helpers_are_off_by_default_and_act_when_enabled`',
    'CopyFileContents': '`off_state_and_tooltips_follow_copy_file_contents`',
    'CopyProfileColors': '`off_state_and_hex_color_formatting_match_original`',
    'CopyStatusUrls': '`off_state_disables_copy_status_urls`',
    'DisableCameras': '`batch_e_switch_helpers_are_off_by_default_and_act_when_enabled`',
    'FixCodeblockGap': 'dc-markdown `fix_codeblock_gap_swallows_extra_trailing_newline`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled`',
    'FixFileExtensions': 'plugins `remaps_unsupported_extensions_and_preserves_tar_and_unknown`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled`',
    'FollowVoiceUser': 'plugins `follows_friend_moves_and_respects_flags`, hooks `off_state_and_settings_follow_follow_voice_user`',
    'FrequentQuickSwitcher': 'quickswitcher `frequent_quick_switcher_sorts_by_total_uses_and_filters_by_query`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled`',
    'CustomStatusTimeouts': '`plugins::custom_status_timeouts::tests` (2), `plugin_hooks::custom_status_timeouts::tests` (1)',
    'DecodeBase64': '`plugins::decode_base64::tests` (2), `plugin_hooks::decode_base64::tests` (1)',
    'ExportMessages': '`plugins::export_messages::tests` (2), `plugin_hooks::export_messages::tests` (1)',
    'GoogleThat': '`plugins::google_that::tests` (1)',
    'HideMedia': '`plugin_hooks::hide_media::tests` (1)',
    'HideMessages': '`plugins::hide_messages::tests` (1), `plugin_hooks::hide_messages::tests` (1)',
    'MutualGroupDMs': '`plugin_hooks::mutual_group_dms::tests` (1)',
    'NoProfileThemes': '`plugin_hooks::no_profile_themes::tests` (1)',
    'PolishWording': '`plugins::polish_wording::tests` (2), `plugin_hooks::polish_wording::tests` (1)',
    'RepeatMessages': '`plugin_hooks::repeat_messages::tests` (1)',
    'Signature': '`plugins::signature::tests` (1), `plugin_hooks::signature::tests` (1)',
    'UnsuppressEmbeds': '`plugin_hooks::unsuppress_embeds::tests` (1)',
    'ViewRaw': '`plugins::view_raw::tests` (2), `plugin_hooks::view_raw::tests` (1)',
    'CustomUserColors': '`plugins::custom_user_colors::tests` (1), `plugin_hooks::custom_user_colors::tests` (1)',
    'DuplicateCategory': '`plugin_hooks::duplicate_category::tests` (1)',
    'FindReply': '`plugin_hooks::find_reply::tests` (1)',
    'HideChatButtons': '`plugin_hooks::hide_chat_buttons::tests` (1)',
    'MessageLatency': '`plugins::message_latency::tests` (2), `plugin_hooks::message_latency::tests` (1)',
    'NoMosaic': '`plugin_hooks::no_mosaic::tests` (1)',
    'NoRoleHeaders': '`plugin_hooks::no_role_headers::tests` (1)',
    'OverrideForumDefaults': '`plugin_hooks::override_forum_defaults::tests` (1)',
    'PlainFolderIcon': '`plugin_hooks::plain_folder_icon::tests` (1)',
    'ReplaceGoogleSearch': '`plugins::replace_google_search::tests` (1), `plugin_hooks::replace_google_search::tests` (1)',
    'ShowTimeoutDuration': '`plugins::show_timeout_duration::tests` (1), `plugin_hooks::show_timeout_duration::tests` (1)',
    'SilenceUsers': '`plugins::silence_users::tests` (1), `plugin_hooks::silence_users::tests` (1)',
    'StickerBlocker': '`plugins::sticker_blocker::tests` (1), `plugin_hooks::sticker_blocker::tests` (1)',
    'StickerPaste': '`plugin_hooks::sticker_paste::tests` (1)',
    'TalkInReverse': '`plugins::talk_in_reverse::tests` (1), `plugin_hooks::talk_in_reverse::tests` (1)',
    'UnitConverter': '`plugins::unit_converter::tests` (1), `plugin_hooks::unit_converter::tests` (1)',
    'UniversalMention': '`plugin_hooks::universal_mention::tests` (1)',
    'BlurNSFW': '`off_state_and_channel_filters_behave_as_expected`',
    'ClientSideBlock': '`off_state_and_guild_filters_follow_client_side_block`',
    'CommandPalette': '`combo_formatting_and_capture`, `scoring_ranks_exact_prefixes_highest`, hooks `off_state_disables_palette_and_setting`',
    'ContentWarning': '`extracts_and_matches_trigger_words`, `off_state_and_words_follow_settings`',
    'Declutter': '`off_state_keeps_all_ui_elements_visible`',
    'DraftNavigator': '`off_state_and_preview_filtering_behave_cleanly`',
    'CustomTimestamps': '`formats_calendar_relative_and_moment_tokens`, hooks `off_state_keeps_default_timestamps`',
    'HideServers': '`hides_and_restores_guilds_and_folders`, `off_state_and_indicator_default_follow_settings`',
    'IgnoreCalls': '`off_state_and_id_parsing`',
    'IrcColors': '`xxhash64_matches_reference_vectors`, `hsl_conversion_maps_primaries_and_grays`, `off_state_and_filters_follow_irc_colors_rules`',
    'PingNotifications': '`off_state_defaults_and_mention_formatting`',
    'RecentDMSwitcher': '`promotes_deduplicates_and_bounds_dm_history`, hooks `off_state_and_step_wrapping_follow_recent_dm_switcher`',
    'ScheduledMessages': '`rate_limit_caps_due_messages_per_channel`, `parses_relative_delays_and_minutes`, hooks `off_state_and_settings_validation`',
    'ShowBadgesInChat': '`off_state_and_flag_decoding_follow_show_badges_in_chat`',
    'ShowMeYourName': '`template_fallbacks_and_deduplication_match_upstream`, `role_color_brightness_adjusts_cleanly`, hooks `off_state_disables_all_places_and_formatting`',
    'StatusPresets': '`imports_equicord_map_and_deduplicates_kept_presets`, hooks `off_state_disables_status_presets`',
    'VCPanelSettings': '`off_state_and_defaults_follow_vc_panel_settings`',
    'ChannelBadges': '`plugins::channel_badges::tests` (2), `plugin_hooks::channel_badges::tests` (1)',
    'FriendTags': '`plugins::friend_tags::tests` (1), `plugin_hooks::friend_tags::tests` (1)',
    'FriendshipRanks': '`plugins::friendship_ranks::tests` (2), `plugin_hooks::friendship_ranks::tests` (1)',
    'HomeTyping': '`plugin_hooks::home_typing::tests` (1)',
    'JumpTo': '`plugin_hooks::jump_to::tests` (1)',
    'MessageColors': '`plugins::message_colors::tests` (1), `plugin_hooks::message_colors::tests` (1)',
    'PauseInvitesForever': '`plugin_hooks::pause_invites_forever::tests` (1)',
    'SecretRingToneEnabler': '`plugin_hooks::secret_ringtone::tests` (1)',
    'ShowRolesInChat': '`plugins::show_roles_in_chat::tests` (1), `plugin_hooks::show_roles_in_chat::tests` (1)',
    'ShowSongName': '`plugin_hooks::show_song_name::tests` (1)',
    'SortFriends': '`plugins::sort_friends::tests` (1), `plugin_hooks::sort_friends::tests` (1)',
    'StatusWhileActive': '`plugin_hooks::status_while_active::tests` (1)',
    'Title': '`plugin_hooks::title::tests` (1)',
    'ToneIndicators': '`plugins::tone_indicators::tests` (1), `plugin_hooks::tone_indicators::tests` (1)',
    'UnreadCountBadge': '`plugins::unread_count_badge::tests` (2), `plugin_hooks::unread_count_badge::tests` (1)',
    'VoiceButtons': '`plugin_hooks::voice_buttons::tests` (1)',
    'VoiceJoinMessages': '`plugins::voice_join_messages::tests` (1), `plugin_hooks::voice_join_messages::tests` (1)',
    'VoiceRejoin': '`plugins::voice_rejoin::tests` (1), `plugin_hooks::voice_rejoin::tests` (1)',
    'AutoJumpToMessage': '`plugin_hooks::auto_jump_to_message::tests` (1)',
    'BetterBackreading': '`plugins::better_backreading::tests` (3), `plugin_hooks::better_backreading::tests` (1), `ui::jump::tests` (issue #14 anchors intact), before/after replay pixel diff (plugins off)',
    'BetterBanReasons': '`plugins::better_ban_reasons::tests` (1), `plugin_hooks::better_ban_reasons::tests` (1)',
    'ClickableRoles': '`plugin_hooks::clickable_roles::tests` (1)',
    'DiscordDevBanner': '`plugins::discord_dev_banner::tests` (1), `plugin_hooks::discord_dev_banner::tests` (1)',
    'HopOn': '`plugins::hop_on::tests` (1), `plugin_hooks::hop_on::tests` (1)',
    'Ingtoninator': '`plugins::ingtoninator::tests` (1), `plugin_hooks::ingtoninator::tests` (1)',
    'InRole': '`plugin_hooks::in_role::tests` (1)',
    'LastActive': '`plugin_hooks::last_active::tests` (1)',
    'LoadingQuotes': '`plugins::loading_quotes::tests` (1), `plugin_hooks::loading_quotes::tests` (1)',
    'MediaPlaybackSpeed': '`plugin_hooks::media_playback_speed::tests` (1)',
    'MentionAvatars': '`plugin_hooks::mention_avatars::tests` (1)',
    'MessageBurst': '`plugins::message_burst::tests` (1), `plugin_hooks::message_burst::tests` (1)',
    'MessageFetchTimer': '`plugin_hooks::message_fetch_timer::tests` (1)',
    'MessageNotifier': '`plugin_hooks::message_notifier::tests` (1)',
    'NoRPC': '`plugin_hooks::no_rpc::tests` (1)',
    'ReactionTimestamps': '`plugins::reaction_timestamps::tests` (1), `plugin_hooks::reaction_timestamps::tests` (1)',
    'StreamerModeOn': '`plugin_hooks::streamer_mode_on::tests` (1)',
    'ToggleVideoBind': '`plugins::toggle_video_bind::tests` (1), `plugin_hooks::toggle_video_bind::tests` (1)',
    'UrlHighlighter': '`plugins::url_highlighter::tests` (1), `plugin_hooks::url_highlighter::tests` (1)',
    'VoiceChatUtilities': '`plugin_hooks::voice_chat_utilities::tests` (1)',
    'WaitForSlot': '`plugin_hooks::wait_for_slot::tests` (1)',
    'WhosWatching': '`plugin_hooks::whos_watching::tests` (1)',
    'BannersEverywhere': '`plugins::banners_everywhere::tests` (1), `plugin_hooks::banners_everywhere::tests` (1)',
    'ClientTheme': '`plugins::client_theme::tests` (1), `plugin_hooks::client_theme::tests` (1)',
    'ExitSounds': '`plugin_hooks::exit_sounds::tests` (1)',
    'FakeProfileThemes': '`plugins::fake_profile_themes::tests` (1), `plugin_hooks::fake_profile_themes::tests` (1)',
    'Ghosted': '`plugins::ghosted::tests` (1), `plugin_hooks::ghosted::tests` (1)',
    'GuildPickerDumper': '`plugin_hooks::guild_picker_dumper::tests` (1)',
    'Husk': '`plugins::husk::tests` (1), `plugin_hooks::husk::tests` (1)',
    'IdleAutoRestart': '`plugins::idle_auto_restart::tests` (1), `plugin_hooks::idle_auto_restart::tests` (1)',
    'IRememberYou': '`plugins::i_remember_you::tests` (1), `plugin_hooks::i_remember_you::tests` (1)',
    'RichMagnetLinks': '`plugins::rich_magnet_links::tests` (1), `plugin_hooks::rich_magnet_links::tests` (1)',
    'RPCEditor': '`plugins::rpc_editor::tests` (1), `plugin_hooks::rpc_editor::tests` (1)',
    'SaveFavoriteGIFs': '`plugins::save_favorite_gifs::tests` (1), `plugin_hooks::save_favorite_gifs::tests` (1)',
    'ShowMessageEmbeds': '`plugins::show_message_embeds::tests` (1), `plugin_hooks::show_message_embeds::tests` (1)',
    'VoiceChannelLog': '`plugins::voice_channel_log::tests` (1), `plugin_hooks::voice_channel_log::tests` (1)',
    'VoiceMessagesInBackground': '`plugin_hooks::voice_messages_in_background::tests` (1)',
    'WhitelistedEmojis': '`plugins::whitelisted_emojis::tests` (1), `plugin_hooks::whitelisted_emojis::tests` (1)',
    'WigglyText': '`plugins::wiggly_text::tests` (1), `plugin_hooks::wiggly_text::tests` (1)',
    'Animalese': '`plugins::animalese::tests` (2), `plugin_hooks::animalese::tests` (1)',
    'BetterSessions': '`plugins::better_sessions::tests` (2), `plugin_hooks::better_sessions::tests` (1)',
    'CustomFolderIcons': '`plugins::custom_folder_icons::tests` (1), `plugin_hooks::custom_folder_icons::tests` (1)',
    'CustomSounds': '`plugins::custom_sounds::tests` (2), `plugin_hooks::custom_sounds::tests` (1)',
    'EquicordToolbox': '`plugin_hooks::equicord_toolbox::tests` (1)',
    'Equissant': '`plugin_hooks::equissant::tests` (2)',
    'FastDeleteChannels': '`plugins::fast_delete_channels::tests` (2), `plugin_hooks::fast_delete_channels::tests` (1)',
    'FriendCodes': '`plugin_hooks::friend_codes::tests` (1)',
    'KeyboardSounds': '`plugins::keyboard_sounds::tests` (2), `plugin_hooks::keyboard_sounds::tests` (1)',
    'Moyai': '`plugins::moyai::tests` (2), `plugin_hooks::moyai::tests` (1)',
    'NewPluginsManager': '`plugins::new_plugins_manager::tests` (1), `plugin_hooks::new_plugins_manager::tests` (1)',
    'PartyMode': '`plugins::party_mode::tests` (1), `plugin_hooks::party_mode::tests` (1)',
    'ProfileSets': '`plugins::profile_sets::tests` (1), `plugin_hooks::profile_sets::tests` (1)',
    'QuickThemeSwitcher': '`plugins::quick_theme_switcher::tests` (2), `plugin_hooks::quick_theme_switcher::tests` (1)',
    'RandomVoice': '`plugins::random_voice::tests` (2), `plugin_hooks::random_voice::tests` (1)',
    'StartupTimings': '`plugins::startup_timings::tests` (1), `plugin_hooks::startup_timings::tests` (1)',
    'CursorBuddy': '`plugins::cursor_buddy::tests` (1), `plugin_hooks::cursor_buddy::tests` (1)',
    'Dearrow': '`plugins::dearrow::tests` (2), `plugin_hooks::dearrow::tests` (1)',
    'GitHubRepos': '`plugins::github_repos::tests` (1), `plugin_hooks::github_repos::tests` (1)',
    'ImplicitRelationships': '`plugin_hooks::implicit_relationships::tests` (1)',
    'InvisibleChat': '`plugins::invisible_chat::tests` (1), `plugin_hooks::invisible_chat::tests` (1)',
    'MessageTranslate': '`plugins::translate_ext::tests` (1), `plugin_hooks::message_translate::tests` (1)',
    'MicLoopbackTester': '`plugin_hooks::mic_loopback_tester::tests` (1)',
    'Snowfall': '`plugins::snowfall::tests` (1), `plugin_hooks::snowfall::tests` (1)',
    'SongLink': '`plugins::song_link::tests` (2), `plugin_hooks::song_link::tests` (1)',
    'TidalEmbeds': '`plugin_hooks::tidal_embeds::tests` (1)',
    'Timezones': '`plugins::timezones::tests` (2), `plugin_hooks::timezones::tests` (1)',
    'ToastNotifications': '`plugins::toast_notifications::tests` (1), `plugin_hooks::toast_notifications::tests` (1)',
    'Translate': '`plugins::translate_ext::tests` (1), `plugin_hooks::translate::tests` (1)',
    'AddAttachments': '`plugins::add_attachments::tests` (2)',
    'ChannelTabs': '`plugins::channel_tabs::tests` (2), `plugin_hooks::channel_tabs::tests` (1)',
    'CollapsibleUI': '`plugins::collapsible_ui::tests` (1), `plugin_hooks::collapsible_ui::tests` (1)',
    'MarkdownTables': '`plugins::markdown_tables::tests` (3), `plugin_hooks::markdown_tables::tests` (1)',
    'MessageLinkEmbeds': '`plugins::message_links::tests` (2), `plugin_hooks::message_link_embeds::tests` (1)',
    'MessageLinkTooltip': '`plugins::message_links::tests` (2), `plugin_hooks::message_link_tooltip::tests` (1)',
    'MusicRichPresence': '`plugins::music_rich_presence::tests` (2), `plugin_hooks::music_rich_presence::tests` (1)',
    'PetPet': '`plugins::petpet::tests` (1)',
    'ReviewDB': '`plugins::review_db::tests` (2), `plugin_hooks::review_db::tests` (1)',
    'XSOverlay': '`plugins::xs_overlay::tests` (2), `plugin_hooks::xs_overlay::tests` (1)',
    'Dragify': '`plugins::dragify::tests` (3), `plugin_hooks::dragify::tests` (1)',
    'EquiTweaks': '`plugins::equi_tweaks::tests` (2), `plugin_hooks::equi_tweaks::tests` (1)',
    'FontLoader': '`plugins::font_loader::tests` (3), `plugin_hooks::font_loader::tests` (1)',
    'GifCollections': '`plugins::gif_collections::tests` (2), `plugin_hooks::gif_collections::tests` (1)',
    'KeyboardNavigation': '`plugins::keyboard_navigation::tests` (2), `plugin_hooks::keyboard_navigation::tests` (1)',
    'RichPresence': '`plugins::rich_presence::tests` (2), `plugin_hooks::rich_presence::tests` (1)',
    'ShikiCodeblocks': '`plugins::shiki_codeblocks::tests` (2), `plugin_hooks::shiki_codeblocks::tests` (1)',
    'VcNarrator': '`plugins::vc_narrator::tests` (1), `plugin_hooks::vc_narrator::tests` (1)',
    'DragFavoriteEmotes': '`plugins::drag_favorite_emotes::tests` (2), `plugin_hooks::drag_favorite_emotes::tests` (1)',
    'FavoriteAnything': '`plugins::favorite_anything::tests` (2), `plugin_hooks::favorite_anything::tests` (1)',
    'FixSpotifyEmbeds': '`plugins::fix_spotify_embeds::tests` (2), `plugin_hooks::fix_spotify_embeds::tests` (1)',
    'MoreStickers': '`plugins::more_stickers::tests` (3), `plugin_hooks::more_stickers::tests` (1)',
    'MusicControls': '`plugins::music_controls::tests` (2), `plugin_hooks::music_controls::tests` (1)',
    'SidebarChat': '`plugins::sidebar_chat::tests` (1), `plugin_hooks::sidebar_chat::tests` (1)',
    'LoginWithQR': '`plugins::login_with_qr::tests` (3), `plugin_hooks::login_with_qr::tests` (1)',
    'PictureInPicture': '`plugins::picture_in_picture::tests` (1), `plugin_hooks::picture_in_picture::tests` (1)',
    'SekaiStickers': '`plugins::sekai_stickers::tests` (2), `plugin_hooks::sekai_stickers::tests` (1)',
    'SongSpotlight': '`plugins::song_spotlight::tests` (2), `plugin_hooks::song_spotlight::tests` (1)',
    'BetterImageEditor': '`plugins::better_image_editor::tests` (1), `plugin_hooks::better_image_editor::tests` (1)',
    'FileUpload': '`plugins::file_upload::tests` (3), `plugin_hooks::file_upload::tests` (1)',
    'RemixRevived': '`plugins::remix_revived::tests` (1), `plugin_hooks::remix_revived::tests` (1)',
}
# Original settings a port does not have, with why (none today).
SKIPPED_SETTINGS = {
    'CommandPalette': {
        'hotkey': "ported as the plugin card's own hotkey recorder section (`command_palette_settings`, persisted in `plugin-command-palette`), not a setting.",
    },
    'CustomTimestamps': {
        'formats': "ported as persistent Moment.js templates (`plugin-custom-timestamps`), edited in the plugin card's own section (`custom_timestamps_settings`), not a setting.",
    },
    'Declutter': {
        'userProfileHeader': "UI section heading in the upstream card UI; settings appear directly on Declutter.",
        'accessibilityNotice': "UI notice in the upstream card UI; Discord built-in accessibility username style remains available.",
        'friendsListHeader': "UI section heading in the upstream card UI; settings appear directly on Declutter.",
        'miscHeader': "UI section heading in the upstream card UI; settings appear directly on Declutter.",
    },
    'HideServers': {
        'guildsList': "ported as the plugin card's own section (`hide_servers_settings`) and the rail Hidden Servers modal.",
        'resetHidden': "ported as the Clear/Reset Hidden Servers button in the card section and modal.",
    },
    'RecentDMSwitcher': {
        'clearRdms': "ported as the plugin card's own section (Clear RDMS History button), not a setting.",
    },
    'ShowBadgesInChat': {
        'badgeSettings': "ported as the plugin card's own section (`show_badges_in_chat_settings`), not a setting.",
    },
    'StatusPresets': {
        'StatusPresets': "ported as persistent status presets (`plugin-status-presets`) via Keep in Set Custom Status, the Presets account submenu, and the plugin card's own section, not a setting.",
    },
    'VCPanelSettings': {
        'title1': "section heading in the upstream card UI; settings appear directly on VCPanelSettings.",
        'title2': "section heading in the upstream card UI; settings appear directly on VCPanelSettings.",
        'title3': "section heading in the upstream card UI; settings appear directly on VCPanelSettings.",
    },
    'TextReplace': {
        'replace': "ported as the plugin card's own section (Rule Tester and Import/Export JSON) alongside `stringRules` and `regexRules`, not a setting.",
    },
    'InstantScreenshare': {
        'streamMedia': "ported as the plugin card's own section (Media source to stream list and Refresh, stored in `plugin-instant-screenshare`), not a setting.",
    },
    'BlockKeywords': {
        'regexHelper': "not ported yet: the card's Regex Helper section (a test box listing which pattern matches).",
    },
    'CursorBuddy': {
        'onekoSection': "ported as fur color preset buttons in the plugin card's own section (`cursor_buddy_settings`), not a setting.",
        'onekoColorSettings': "ported as `furColor` and `outlineColor` settings and preset controls in `cursor_buddy_settings`, not a separate setting.",
        'fathorseSection': "UI section heading in the upstream card UI; horse size and shared settings appear directly on CursorBuddy.",
    },
    'SongLink': {
        'servicesComponent': "ported as interactive service enable/disable toggle chips in the plugin card's own section (`song_link_settings`), not a setting.",
    },
    'Timezones': {
        'databaseUrlPermission': "not needed in a native desktop client (requests go only when `useDatabase` is enabled).",
        'setDatabaseTimezone': "ported as the timezone zone picker and local override controls in `timezones_settings` and user context menus, not a setting.",
        'resetDatabaseTimezone': "ported as the reset action button in `timezones_settings` and user context menus, not a setting.",
    },
    'ToastNotifications': {
        'exampleButton': "ported as the Preview Example Toast button in `toast_notifications_settings`, not a setting.",
    },
    'Translate': {
        'manageTranslateSettings': "ported as interactive service, language pair, and key selection controls in `translate_settings`, not a setting.",
    },
    'MessageLoggerEnhanced': {
        'hideMessageFromMessageLoggers': "its menu row deletes your message and at once sends a decoy message with the deleted one's nonce from your account (\"Might not be safe\"); a write from the account meant to mislead other clients is held back.",
        'hideMessageFromMessageLoggersDeletedMessage': "the decoy text of hideMessageFromMessageLoggers, held back with it.",
        'importLogs': "ported as the plugin card's own section (Import Logs), not a setting.",
        'exportLogs': "ported as the plugin card's own section (Export Logs), not a setting.",
        'openLogs': "ported as the plugin card's own section (Open Logs), not a setting.",
        'openImageCacheFolder': "ported as the plugin card's own section (Open Image Cache Folder), not a setting.",
        'clearLogs': "ported as the plugin card's own section (Clear Logs with its question), not a setting.",
    },
    'KeywordNotify': {
        'keywords': "ported as the plugin card's own section (KeywordEntries: the entries with their expression, switches, lists and priority, and Add Keyword Entry), not a setting.",
    },
    'VoiceMessageTranscriber': {
        'deleteModalFiles': "ported as the plugin card's own section (Delete all cached files with the folder's size), not a setting.",
    },
    'Streaks': {
        'account': "ported as the plugin card's own section (Log In to Streaks API / Log Out of Streaks API), not a setting.",
    },
    'Decor': {
        'changeDecoration': "ported as the plugin card's own section (DecorSection: Change Decoration, Remove Decoration, the Profiles link), not a setting.",
    },
    'LimitlessScreenshare': {
        'fpsComponent': "ported as the plugin card's own section (Frame rate presets: chips with Delete and the add box), not a setting.",
        'resolutionComponent': "ported as the plugin card's own section (Resolution presets), not a setting.",
        'resolutions': "kept apart from the settings (storage key plugin-limitless-screenshare, the original's {label, value} list), written by the card's section.",
        'fpss': "kept apart from the settings (storage key plugin-limitless-screenshare), written by the card's section.",
    },
    'GifMaker': {
        'lastFontFamily': "not ported: the font list is Google Fonts' metadata and font files, fetched from fonts.google.com at start; plugin code sends no requests and the app has none of them, so the caption is set in the app's own gg sans.",
    },
    'Experiments': {
        'toolbarDevMenu': "not ported: it swaps the chat header's Help button for Discord's developer menu (`staff-help-popout`), whose rows open the Developer Options page and overrides that are not ported (GAP).",
    },
    'Quoter': {
        'quoteFont': "not ported: its five choices are Google fonts the original loads from fonts.googleapis.com at start; plugin code sends no requests and the app has none of them, so the quote is set in the app's own gg sans.",
    },
    'CustomRPC': {
        'config': "ported as the plugin card's own section: the RPC form (notices, presets, every field), not a setting.",
    },
    'GlobalBadges': {
        'apiUrlPermission': "not ported: the desktop client's content security policy notice (Allow Host); this client reaches any host.",
        'showClientMods': 'ported as the sixteen Show switches it edits, listed one by one instead of one multi-select.',
    },
    'BetterActivities': {
        'divider': 'a 1px line between the member list and the popout settings in the plugin card (a COMPONENT, no value); the card here lists the settings without it.',
    },
    'MessageTags': {
        'tagsList': 'kept apart from the settings (storage key plugin-message-tags), written by the tag dialog and /tags delete.',
        'tagComponent': 'ported as the plugin card\'s own section (Registered Tags with Edit, Delete, Create Tag), not as a setting.',
    },
    'ClipsEnhancements': {
        'clipsLink': 'ported as the plugin card\'s own section: the button that opens Clips settings, not a setting.',
    },
    'PinDMs': {
        'userBasedCategoryList': 'kept apart from the settings (storage key plugin-pin-dms, per account), written by the Pin DMs menus and the category dialog.',
    },
    'IgnoreActivities': {
        'importCustomRPC': "not applicable yet: it copies CustomRPC's application id, and CustomRPC is not ported.",
        'ignoredActivities': 'kept apart from the settings (storage key plugin-ignore-activities), written by the Enable Activity check of a registered game.',
    },
    'ClientTheme': {
        'resetColor': "ported as the plugin card's Reset Color button (`client_theme_settings`), not a setting.",
    },
    'WhitelistedEmojis': {
        'whiteListedEmojis': 'kept apart from the settings (storage key plugin-whitelisted-emojis), edited by the picker and settings card.',
        'exportEmojis': "ported as the plugin card's Export JSON button (`whitelisted_emojis_settings`), not a setting.",
        'importEmojis': "ported as the plugin card's Import JSON box and button (`whitelisted_emojis_settings`), not a setting.",
        'resetEmojis': "ported as the plugin card's Reset button (`whitelisted_emojis_settings`), not a setting.",
    },
    'FavoriteEmojiFirst': {
        'aliases': 'not ported yet: the emoji alias editor (Set Alias in the emoji menus, this list, `:alias:` written '
                   'out on send and offered in the autocomplete) is the next step of this port.',
        'clearAll': 'not ported yet: comes with the alias editor (see aliases).',
    },
    'CustomFolderIcons': {
        'folderIcons': 'kept apart from the settings (storage key `plugin-custom-folder-icons`), written by the folder context menu icon picker modal.',
    },
    'CustomSounds': {
        'overrides': 'ported as the plugin card\'s own section (`custom_sounds_settings`, storage key `plugin-custom-sounds`), not a setting.',
    },
    'BetterBackreading': {
        'clearSavedHistory': 'ported as the plugin card\'s Clear Saved History button (`better_backreading_settings`), not a setting.',
    },
    'Questify': {
        'migrationVersion': 'internal Equicord settings migration marker; not a user setting.',
        'acknowledgedNotices': 'internal Equicord one-time notice state; replaced by the inline notice in `questify_settings`.',
        'settingsSearch': 'UI section component (`OptionType.COMPONENT`); gravecord\'s Plugins page provides built-in settings search.',
        'questFeatures': 'UI section component (`OptionType.COMPONENT`); its underlying boolean settings are exposed directly.',
        'questButton': 'UI section component (`OptionType.COMPONENT`); ported as `questify_settings` preview plus the `questButton*` settings.',
        'questButtonBadgeCount': 'internal cached badge count; computed live from `QuestStore`.',
        'questNotifications': 'UI section component (`OptionType.COMPONENT`); its underlying notification and sound settings are exposed directly.',
        'questTiles': 'UI section component (`OptionType.COMPONENT`); its underlying tile color, gradient, and preload settings are exposed directly.',
        'reorderQuests': 'UI section component (`OptionType.COMPONENT`); ported as the status order and visibility editor in `questify_settings`.',
        'isOnQuestsPage': 'internal page state flag; tracked directly by `Root::quests_active()`.',
        'lastQuestPageSort': 'kept apart from settings (storage key `plugin-questify-last-sort`), written by the Quests sort menu.',
        'lastQuestPageFilters': 'kept apart from settings (storage key `plugin-questify-last-filters`), written by the Quests filter menu.',
        'ignoredQuestIDs': 'kept apart from settings (storage key `plugin-questify-ignored-ids`), written by the Quest tile and rail button menus.',
        'resumeQuestIDs': 'kept apart from settings (storage key `plugin-questify-resume-ids`), written by the auto-complete queue.',
    },
    'ChannelTabs': {
        'tabSet': 'ported as persisted browser-style tabs (`plugin-channel-tabs`) managed directly in the tab bar and its context menus, not a setting.',
        'bookmarks': 'ported as persistent bookmark folders and bookmarks (`plugin-channel-tabs`) managed in the bookmark bar and channel menus, not a setting.',
        'keybindsSection': 'UI section heading in the upstream card UI; keybind toggles and keybind strings appear directly on ChannelTabs.',
        'animations': 'UI section heading in the upstream card UI; animation toggles appear directly on ChannelTabs.',
    },
    'MessageLinkEmbeds': {
        'clearMessageCache': "ported as the plugin card's Clear Message Cache button (`message_link_embeds_settings`), not a setting.",
    },
    'ReviewDB': {
        'authorize': "ported as the plugin card's Log In / Log Out controls (`review_db_settings`), not a setting.",
        'buttons': "ported as the plugin card's review management actions (`review_db_settings`), not a setting.",
    },
    'FontLoader': {
        'fontSearch': "ported as the searchable Google Fonts selector and reset controls in `font_loader_settings`, not a stored setting.",
    },
    'GifCollections': {
        'collectionsSort': "UI placeholder in upstream settings; sorting uses `collectionsSortType` and `collectionsSortOrder` directly and card sort controls in `gif_collections_settings`.",
        'importGifs': "ported as the Import GIFs JSON modal and button in `gif_collections_settings`, not a setting.",
        'exportGifs': "ported as the Export JSON to Clipboard button in `gif_collections_settings`, not a setting.",
        'resetCollections': "ported as the Reset Collections button in `gif_collections_settings`, not a setting.",
    },
    'KeyboardNavigation': {
        'hotkey': "ported as the persistent hotkey recorder in `keyboard_navigation_settings` (`plugins::keyboard_navigation::hotkey`), not a setting.",
    },
    'RichPresence': {
        'serviceSettings': "ported as the tabbed provider configuration controls in `rich_presence_settings`, editing each backend's settings directly.",
    },
    'VcNarrator': {
        'voice': "ported as the OS TTS voice selector in `vc_narrator_settings` (`plugins::vc_narrator::selected_voice_id`), refreshed via `Speech::refresh_voices`.",
    },
    'MoreStickers': {
        'packs': "ported as the custom LINE & URL pack manager inside `more_stickers_settings` (`has_own_section`), stored in `more_stickers.json`.",
    },
    'MusicControls': {
        'purgeLyricsCache': "ported as the Purge Cache button in `music_controls_settings` (`clear_lyrics_cache`).",
        'spotifySectionTitle': "UI section heading in the upstream card UI; Spotify controls settings appear directly on MusicControls.",
        'tdalSectionTitle': "UI section heading in the upstream card UI; Tidal controls settings appear directly on MusicControls.",
        'installTidalWithWS': "ported as the TidaLuna installation note and guide button inside `music_controls_settings`.",
    },
    'SidebarChat': {
        'persistedPopoutWindowIds': "hidden internal popout persistence list managed automatically in `sidebar_chat.json` when `persistPopoutWindows` is enabled.",
    },
    'LoginWithQR': {
        'scanQr': "ported as the Scan QR Code action in `login_with_qr_settings` (`has_own_section`) and under User Settings > Password & Security, not a stored setting.",
    },
    'SongSpotlight': {
        'manager': "ported as the Song Spotlight Manager controls and modal in `song_spotlight_settings` (`has_own_section`), not a stored setting.",
    },
    'BetterImageEditor': {
        'forgetFraming': "ported as the Forget Framing action button with confirmation modal in `better_image_editor_settings` (`has_own_section`), not a stored setting.",
        'transfer': "ported as the Export/Import library JSON controls in `better_image_editor_settings` (`has_own_section`), not a stored setting.",
        'clearLibrary': "ported as the Clear Saved Pictures action button with confirmation modal in `better_image_editor_settings` (`has_own_section`), not a stored setting.",
    },
    'FileUpload': {
        'ziplineToken': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-ziplineToken`), never stored in plain-text settings.",
        'ezHostKey': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-ezHostKey`), never stored in plain-text settings.",
        'nestToken': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-nestToken`), never stored in plain-text settings.",
        'encryptingHostKey': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-encryptingHostKey`), never stored in plain-text settings.",
        's3AccessKeyId': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3AccessKeyId`), never stored in plain-text settings.",
        's3SecretAccessKey': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3SecretAccessKey`), never stored in plain-text settings.",
        's3SessionToken': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3SessionToken`), never stored in plain-text settings.",
        'catboxUserhash': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-catboxUserhash`), never stored in plain-text settings.",
        'sharexConfig': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-sharexConfig`), never stored in plain-text settings.",
        'gofileToken': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-gofileToken`), never stored in plain-text settings.",
        'pixelVaultKey': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-pixelVaultKey`), never stored in plain-text settings.",
        'pixelDrainKey': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-pixelDrainKey`), never stored in plain-text settings.",
        'webdavPassword': "kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-webdavPassword`), never stored in plain-text settings.",
        'corsProxyUrl': "dropped because the native client performs direct HTTP requests via `dc-http` with no browser CORS preflight restriction.",
        'settingsComponent': "ported natively as the multi-provider configuration panel in `file_upload_settings` (`has_own_section`), not a stored setting.",
    },
}

# Already what gravecord does without a plugin.
NATIVE = {
    'PermissionFreeWill': "the channel permission editor here has neither the pinned client's lockout guard (\"Pretty sure "
                          "you don't want to do this\", STAGE_CHANNEL_CANNOT_OVERWRITE_PERMISSION) nor its onboarding "
                          "threshold warning yet (GAP: main app), so both edits already go through; when the app adds "
                          "them, lockout and onboarding need their hooks there.",
    'LimitMiddleClickPaste': "a middle click in the app neither pastes (no primary-selection paste in its text boxes) nor "
                             "opens a link or a picture (a middle press starts the pinned client's autoscroll instead), "
                             "which is what pasteScope and openScope ask for; the pinned client's own middle-click link "
                             "opening is not ported yet (GAP: main app), and when it is, openScope needs its hook there.",
    'IloveSpam': "the app does not hide the messages of users flagged as likely spammers (the user flag 1<<20 that the "
                 "pinned client's message list checks) yet (GAP: main app), so they already show as any other; when the "
                 "app adds the rule, this plugin needs its hook there.",
    'StopAutoUnread': 'the app never raises a channel to All Messages by itself: the pinned client\'s '
                      '`maybeAutoUpgradeChannel` (called by the unreads notice hook in module 626977) is not ported '
                      '(GAP: main app), so there is nothing to stop.',
    'NoTrack': 'gravecord sends no analytics, metrics or Sentry reports; its only `/science` post is the overlay problem '
               'report the user submits.',
    'ForceOwnerCrown': 'the member list shows the owner crown at any server size.',
    'NormalizeMessageLinks': 'Copy Message Link already writes discord.com links.',
    'NoPushToTalk': "the app does not enforce Use Voice Activity yet (the pinned client's PermissionVADStore and its "
                    "warning), so voice activity already works where a server requires push to talk; when the app adds "
                    "the rule, this plugin needs its hook there.",
    'NoUnblockToJump': "the app has no 'unblock to jump' dialog yet, so jumping to a blocked or ignored user's message "
                       "already works; when the app adds the dialog, this plugin needs its hook there.",
    'AlwaysExpandRoles': 'profile popouts and modals (`profile_other.rs`, `full_profile.rs`) already display all member '
                         'role chips without a collapse toggle or chevron (GAP: main app), so there is no collapsed '
                         'role list to expand; if role collapsing is added later, `hideArrow` needs its hook there.',
    'NoOnboardingDelay': 'the server onboarding questionnaire modal (`member_onboarding.rs`) enables Next immediately '
                         'with no 3-second countdown lock (GAP: main app).',
    'ShowResourceChannels': "gravecord's channel list and `dc-state` never hide resource channels or check channel "
                            'flag `1 << 7` (`IS_GUILD_RESOURCE_CHANNEL`), so resource channels always appear directly.',
    'AdvancedPermissions': "the channel permission editor (`app/src/ui/channel_settings.rs`) and role permission "
                           "editor (`app/src/ui/server_role_editor.rs`) always show the full permission grid "
                           "directly with no collapsed simplified permissions card (`PrivateChannelSettingCard` / `collapsedByDefault`).",
}

# Plumbing of the client mod itself: nothing to port.
API = {n for n in enabled if n.endswith('API')} | {
    'ConcatenatedComponentExtractor', 'ConcatenatedModules', 'CrashHandler', 'EquicordHelper', 'NoDevtoolsWarning',
    'ReactErrorDecoder', 'SupportHelper', 'ThemeAttributes',
}
NOT_APPLICABLE = {
    'WebContextMenus': 'web build only (the desktop app has these menus).',
    'WebKeybinds': 'web build only.',
    'WebScreenShareFixes': 'web build only (Chromium bitrate cap).',
    'DisableDeepLinks': 'web build only.',
    'BetterSettings': 'settings are native here: no crossfade or lazy loading to remove.',
    'Settings': 'its settings UI is the Gravecord settings group itself; `settingsLocation` not ported (the group sits '
                'before Developer).',
    'YoutubeAdblock': 'needs an ad filter inside the YouTube web view of embeds; deferred with the web host.',
    'VCSupport': 'Equicord support-server helper.',
    'NoDevtoolsWarning': 'no web console in a native client.',
    'CrashHandler': 'recovers React render crashes; there is no React here.',
    'ReactErrorDecoder': 'decodes minified React errors; there is no React here.',
    'ThemeAttributes': 'adds DOM attributes for CSS themes; there is no DOM or CSS here.',
    'EquicordHelper': 'workarounds for Discord web crashes in the mod.',
    'SupportHelper': 'support-channel helper of the mod.',
}
# Not built yet: what each needs in this app.
PLANNED = {
}

errors = []
rows, setting_rows = [], []
counts = {'ported': 0, 'native': 0, 'not applicable': 0, 'planned': 0}
# Every other plugin of the checkout, with its verdict from tools/plugin-verdicts.tsv (name, port|native|n/a,
# usefulness, text) until it is built.
VERDICTS = {}
for line in open(os.path.join(REPO, 'tools/plugin-verdicts.tsv'), encoding='utf-8'):
    if line.startswith('#') or not line.strip():
        continue
    name, verdict, useful, text = line.rstrip('\n').split('\t')
    VERDICTS[name] = (verdict, useful, text)
covered = set(enabled) | {RENAMED.get(name, name) for name in enabled}
extra = sorted((name for name in sources if name not in covered), key=str.lower)
for name in extra:
    if name not in VERDICTS and name not in ours:
        errors.append(f'{name} is in the checkout but has no verdict in tools/plugin-verdicts.tsv')
for name in VERDICTS:
    if name not in sources:
        errors.append(f'{name} has a verdict but is not in the checkout')
in_backup = set(enabled)

for name in enabled + extra:
    upstream = RENAMED.get(name, name)
    src, desc, original, authors = sources.get(upstream, ('', '', [], []))
    if name in ours:
        if name not in PORTED:
            errors.append(f'{name} is in the registry but has no PORTED note')
            continue
        status, note, test = 'ported', PORTED[name], TESTS[name]
        here = set(ours[name])
        for key, kind, default in original:
            if key in here:
                why = idle.get((name, key))
                state = f'nothing to act on yet: {why}' if why else 'ported'
            elif key in SKIPPED_SETTINGS.get(name, {}):
                why = SKIPPED_SETTINGS[name][key]
                state = why if why.startswith('ported as') else 'not ported: ' + why
            else:
                errors.append(f'{name}.{key} of the original is missing and has no reason')
                state = 'MISSING'
            setting_rows.append(f'| {name} | `{key}` | {kind} | `{default}` | {state} |')
        for key in sorted(here - {key for key, _, _ in original}):
            errors.append(f'{name}.{key} is not a setting of the original')
    elif name in NATIVE:
        status, note, test = 'native', NATIVE[name], ''
    elif name not in in_backup:
        verdict, useful, text = VERDICTS.get(name, ('port', '-', ''))
        status, test = {'port': 'planned', 'native': 'native', 'n/a': 'not applicable'}[verdict], ''
        note = text if verdict != 'port' else f'usefulness {useful}/5. {text}'
    elif name in API or name in NOT_APPLICABLE:
        status, test = 'not applicable', ''
        note = NOT_APPLICABLE.get(name, 'client-mod plumbing (an API for other plugins), nothing to port.')
    elif name in REMOVED:
        status, note, test = 'not applicable', REMOVED[name], ''
    else:
        status, test = 'planned', ''
        note = PLANNED.get(name, '')
        if not note:
            errors.append(f'{name} is planned without a reason')
        if upstream != name:
            note = f'now {upstream} upstream. ' + note
    counts[status] += 1
    if not src:
        src = '(not in the 2026-11-14 checkout)'
    desc = desc.replace('|', '/')
    rows.append(f'| {name} | {status} | {src} | {", ".join(authors)} | {desc} | {note} | {test} |')

with open(OUT, 'w', encoding='utf-8', newline='\n') as out:
    out.write('# PLUGINS.md\n\n')
    out.write('Built-in equivalents of Vencord and Equicord plugins.\n')
    out.write('Framework: `app/src/plugins.rs` (registry, state, Backup & Restore) and the Gravecord settings\n')
    out.write('group (`app/src/ui/settings/mods.rs`). Written by\n')
    out.write('`tools/gen-plugins-md.py`, which fails on a missing setting or a plugin without a reason.\n\n')
    out.write('Plugins off is the pinned client: `cargo xtask plugins-off` captures every scenario of\n')
    out.write('`tests/plugins-off/scenarios.txt` with the plugin code skipped, with the master switch off (every plugin on and\n')
    out.write('every setting changed), and with every plugin off, and fails on one differing pixel or on any plugin effect.\n\n')
    out.write(f'The list is every plugin of the Equicord checkout of 2026-11-14 ({len(enabled) + len(extra)}): first the {len(enabled)} enabled in\n')
    out.write(f'my Equicord backup of 2026-09-21, then the other {len(extra)}, whose verdicts are in\n')
    out.write('`tools/plugin-verdicts.tsv` (`src/plugins` is Vencord\'s, `src/equicordplugins` Equicord\'s).\n\n')
    out.write(f'Totals: {counts["ported"]} ported, {counts["native"]} native, {counts["planned"]} planned, '
              f'{counts["not applicable"]} not applicable.\n\n')
    out.write('Status: **ported** works and has its proof; **native** is what gravecord already does without a plugin;\n')
    out.write('**planned** is not built yet (an import keeps its settings for when it is); **not applicable** has nothing to\n')
    out.write('port in a native client, or was removed upstream.\n\n')
    out.write('| plugin | status | source | authors | what it does (original) | here / what it needs | proof |\n')
    out.write('| - | - | - | - | - | - | - |\n')
    out.write('\n'.join(rows) + '\n\n')
    out.write('## Settings of the ported plugins\n\n')
    out.write('Every setting of each original (`definePluginSettings`), its type and default there, and what it does here.\n\n')
    out.write('| plugin | setting | type | default (original) | here |\n| - | - | - | - | - |\n')
    out.write('\n'.join(setting_rows) + '\n')
print(counts)
if errors:
    print('\n'.join('error: ' + e for e in errors))
    sys.exit(1)
