# PLUGINS.md

Built-in equivalents of Vencord and Equicord plugins.
Framework: `app/src/plugins.rs` (registry, state, Backup & Restore) and the Gravecord settings
group (`app/src/ui/settings/mods.rs`). Written by
`tools/gen-plugins-md.py`, which fails on a missing setting or a plugin without a reason.

Plugins off is the pinned client: `cargo xtask plugins-off` captures every scenario of
`tests/plugins-off/scenarios.txt` with the plugin code skipped, with the master switch off (every plugin on and
every setting changed), and with every plugin off, and fails on one differing pixel or on any plugin effect.

The list is every plugin of the Equicord checkout of 2026-11-14 (410): first the 156 enabled in
my Equicord backup of 2026-09-21, then the other 254, whose verdicts are in
`tools/plugin-verdicts.tsv` (`src/plugins` is Vencord's, `src/equicordplugins` Equicord's).

Totals: 328 ported, 17 native, 1 planned, 63 not applicable.

Status: **ported** works and has its proof; **native** is what gravecord already does without a plugin;
**planned** is not built yet (an import keeps its settings for when it is); **not applicable** has nothing to
port in a native client, or was removed upstream.

| plugin | status | source | authors | what it does (original) | here / what it needs | proof |
| - | - | - | - | - | - | - |
| AccountPanelServerProfile | ported | plugins/accountPanelServerProfile/index.tsx | Nuckyz, Relitrix | Right click your account panel in the bottom left to view your profile in the current server | plugin_hooks/account_panel.rs: a right click on the account panel opens View Server Profile (your profile popout in the open server, disabled outside one) and the Prioritize Server Profile check; checked, a left click shows the server profile and the row reads View Account Profile. | `the_menu_names_the_other_popout_and_shows_the_check`; frames apsp-menu/apsp-profile; plugins-off account-panel |
| AltKrispSwitch | ported | equicordplugins/altKrispSwitch/index.tsx | newwares | Makes the Noise Suppression Popout switch between None and Krisp instead of Krisp and Standard | plugin_hooks/alt_krisp_switch.rs: the voice panel's Noise Suppression popout switch turns the suppressor off to None instead of Standard (shouldCancelSuppression drops the popout's Standard dispatch); the suppressor here is DeepFilterNet in Krisp's place, so the switch goes between None and DeepFilterNet. The settings page's select is unchanged, as the original only acts on the popout's section. | `the_switch_turns_to_none_only_while_on`; replay by use: the popout switch off stores None (2) and keeps it after a restart, plugin off stores Standard (1) |
| AlwaysAnimate | ported | plugins/alwaysAnimate/index.ts | Fiery | Animates anything that can be animated | plugin_hooks/always_animate.rs: icons plays animated avatars (message rows, member list, panel) and server icons on the rail without the pointer and, for server icons, without focus, as canAnimate:!0 does; nameplates play in the member list all the time; roleGradients slides every gradient name, and with the plugin alone (its two patches without a setting) gradient names in chat and the member list slide. Reduced motion still stops gradients. | `each_switch_plays_its_part_and_two_patches_need_none`; frames aa-on/aa-off (avatar report); plugins-off chat, member-list |
| AlwaysTrust | ported | plugins/alwaysTrust/index.tsx | zt, trey | Removes the annoying untrusted domain and suspicious file popup | links.rs: any link opens without "Leaving Discord" (`domain`); server_settings.rs: Delete Server without the typed name, behind the plugin's own "Delete server?" (`noDeleteSafety`, `confirmModal`). | `always_trust_needs_its_domain_setting`, `always_trust_deletes_servers_by_its_two_settings`; frames trust-off/on, trust-settings |
| AnonymiseFileNames | ported | plugins/anonymiseFileNames/index.tsx | fawn | Anonymise uploaded file names | uploads.rs: files are renamed as they are sent, by the original's four methods; a switch first in each upload card's bar turns it off for that file. A spoilered file stays one. Its /Spoiler command is not ported: the app runs no client-side slash commands of plugins. | `anonymised_names_follow_each_method`; frames anon-on/anon-off; plugins-off upload-card |
| AudioPlayerAPI | not applicable | equicordplugins/_api/audioPlayer.ts | Etorix | API to play internal Discord audio files or external audio links. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| BadgeAPI | not applicable | plugins/_api/badges/index.tsx | Megumin, V, sunnie, kaxtusik | API to add badges to users | client-mod plumbing (an API for other plugins), nothing to port. |  |
| BetterActivities | ported | equicordplugins/betterActivities/index.tsx | D3SOX, ArjixWasTaken, AutumnVN, thororen | Shows activity icons in the member list and allows showing all activities | plugin_hooks/better_activities.rs: the member list and DM list lines (where the pinned client draws ActivityStatus) end in a row of activity icons (large else small image, mp:/spotify:/app-assets, the application icon or the Xbox mark without assets, one per picture, Twitch first with specialFirst, GIFs only with renderGifs, the default glyph when nothing else) whose tooltip is the activity card without buttons; the profile popout shows every activity as a carousel (arrows wrap, a dot per activity) or a list; removeGameActivityStatus drops the activity part and its dot. On the pinned client the plugin's regexes for removeGameActivityStatus remove the custom status instead (the first lands in a branch that never renders) and its popout patch swallows the profile widgets: the settings' meaning is ported, not those side effects. GAP: the cards are the app's visible activities; the tooltip has no spring; the arrows' tooltip colour. | `the_settings_follow_the_original_defaults`, `pictures_follow_get_application_icons`, `without_assets_the_application_icon_or_xbox_stands_in`, `twitch_goes_first_or_at_its_place` |
| BetterAudioPlayer | ported | equicordplugins/betterAudioPlayer.desktop/index.tsx | creations | Adds a spectrograph and oscilloscope visualizer to audio attachment players. | plugin_hooks/better_audio_player.rs, plugins/better_audio_player.rs: a canvas over the audio player (module 153440 type AUDIO: the attachment card and the audio embed), drawn while it plays from the player's own decoded samples through an AnalyserNode of the original's (fftSize 2048, Blackman window, smoothing 0.8, -100 to -30 dB, byte scaling as the Web Audio specification gives it), the window ending at the heard position; drawOscilloscope (three-fold swing, one colour for the whole line, the last point's, as the original strokes once) and drawSpectrograph (bars of width/1024 every width/1024 + 0.5 px, the low bins that fit, scaled to the loudest, a vertical gradient unless solid); when it stops the last frame stays, and a player that never played draws nothing; no work while not playing. Colours read as `R, G, B` or `#RRGGBB`, anything else as the default (the original's toast and rewrite of the text are not ported). The original's 12 MB cap is not ported: it guards its second download of the file into memory, and here the samples are the player's own. The analyser reads the samples before the player's volume. | `the_analyser_reads_silence_as_the_node_does`, `a_tone_lights_its_bin_and_the_wave_swings`, `the_scope_spans_the_box_and_takes_the_last_points_colour`, `bars_stop_at_the_right_edge_and_scale_to_the_loudest`, `colors_read_as_rgb_or_hex_with_the_default_otherwise`; replay by use with an injected sweep.wav attachment: nothing drawn off; on, the scope and bars over the playing card, the last frame kept when paused, spectrographSolidColor and oscilloscopeColor applied and kept after a restart |
| BetterBlockedUsers | ported | equicordplugins/betterBlockedUsers/index.tsx | TheArmagan | Allows you to search in blocked users list, make names selectable in settings, skips blocked profile prompt, and groups blocked / ignored messages. | plugin_hooks.rs (merge_hidden_messages, skip_blocked_prompt): every blocked and every ignored message of a hidden stretch folds into its kind's first row (no split by an ignored run), and a blocked person's profile opens without Show Profile? (an ignored person's question stays). GAP: the search field and Show User Profile buttons of the settings' blocked users list, which the app does not have. | plugins-off chat, dm-list (the hooks return false off) |
| BetterCommands | ported | equicordplugins/betterCommands/index.ts | thororen | Enhances the command system with miscellaneous improvements. | plugin_hooks/plugin_commands.rs: /refresh among the built-in commands fetches the open channel's or server's command index again, with Clyde's before and after lines; autoFillArguments is idle (the app's command flow already asks every option). GAP: the user option's per-application index. | command table test (`every_plugin_with_commands_is_defined`) |
| BetterFolders | ported | plugins/betterFolders/index.tsx | Juby210, AutumnVN, Nuckyz | Shows server folders on dedicated sidebar and adds folder related improvements | plugin_hooks/better_folders.rs: while a folder is open its servers leave the rail (which draws the open folder's header and strip alone) and are drawn in a 72px column beside the rail (`FolderSideBar`): the folder's icon and its tinted strip over its servers as Show Folder Icon says (Never, Always, When more than one folder is expanded), several open folders one under the other in the rail's order; the column slides open and shut over 200ms with Sidebar Animation, is not drawn while no folder is open, and the user panel and the channel list's resize handle move with it. Keep Icons draws the open folder closed in the rail (its small icons). Clicking the column's folder icon closes the folder, its right click opens the folder's menu. Rules (`CHANNEL_SELECT`, `TOGGLE_GUILD_FOLDER_EXPAND`, the Home button, `LOGOUT`): Force Open, Close Server Folder, Close All Folders (a server outside folders, or Home), Close Others, Close All Home Button, every folder closed at log out. GAP: servers in the column cannot be dragged (drags start and drop in the rail only). | `the_folder_icon_follows_its_setting`, `selecting_a_server_follows_the_flux_rules`; replay by use with a folder of three servers made by `rail folder`: the pinned open folder off, the column with the folder's icon and strip on, Keep Icons, Show Folder Icon Never, the settings kept after a restart, Close Others, Close All Folders, Close All Home Button. Force Open and Close Server Folder by their tests only (a server of a closed folder cannot be reached by a click there). |
| BetterForwards | ported | equicordplugins/betterForwards/index.tsx | thororen, sadan, nin0dev, VillainsRule, Davri | Message forward utilities including NSFW bypass and UI improvements. | plugin_hooks/better_forwards.rs + plugins/better_forwards.rs: the forward dialog of a message with attachments or embeds gets Forward everything (InfoIcon tooltip) and, in place of the file line, TagGroup pickers of its attachments (kind icons) and embeds (title over a tag per embed and extra image), sent as message_reference.forward_only (empty choice as attachment 0, embed indices sorted); resendOnFail sends failed forwards again as forwardPreface-quoted text with file links five to a message and the note last instead of Forward Failed; dontFollowForwards stays put unless Shift is held on Send; selfForward lists the current channel; a forward's footer becomes the server (other server: picture or acronym, name, opens the profile card), the channel (picture, name or italic unknown, goes to the message) and the time. | `resends_read_as_the_original_writes_them`, `embeds_split_as_the_original_splits_them` |
| BetterGifAltText | ported | plugins/betterGifAltText/index.ts | V | Change GIF alt text from simply being 'GIF' to containing the gif tags / filename | plugin_hooks/better_gif_alt_text.rs: `altify` where the app shows or exposes alt text: a GIF attachment (or one without a content type) with no description of its own gets "GIF - <words of its file name>" in the viewer's View Details "Description (Alt Text)" row (module 2323, the zoomable image's props the original patches) and as the accessible name of its tile; a GIFV embed's accessible name (module 265705 `E`, `aria-label`) reads "GIF - <words of its page address>". Names lose their digits and `.gif`, split at `,-_ ` and keep 20 words and 300 UTF-16 units, as the original's. Change from the original: the address's query and fragment are left out (attachment addresses now end in a signed `?ex=&is=&hm=` that would end up in the words). The accessible names were ported first (0228bfa0). GAP: the ALT button and its popout keep the sender's description only (read in modules 548146 and 383055, not run: `tp` decides on the mosaic item's own `alt`, while the original changes the props of the zoomable image inside it); image embeds other than GIFV have no accessible name here, so the original's patch of every zoomable image without a content type has no place. | `a_gif_reads_the_words_of_its_name`, `other_pictures_and_written_alt_text_stay`, `at_most_twenty_words_and_three_hundred_units`, `plugin_off_keeps_the_alt_as_it_is`; replay by use: an injected GIF attachment's View Details shows no Description row off and "GIF - happy cat dance" on, still on after a restart; the accessible names are not seen by use (the harness reads no accessibility tree) |
| BetterNotesBox | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord (last seen in dbca8ef2); the private note box is the client's own here. |  |
| BetterPlusReacts | ported | equicordplugins/betterPlusReacts/index.ts | Joona | The amount of plus before :emoji: is the message to add it to | plugin_hooks/better_plus_reacts.rs: the send path's `+:emoji:` rule (ui/send_rules.rs, module 751258) takes more pluses, one per message back (`+:x:` the newest, `++:x:` the one before; no plus is no message, so `:x:` is sent as written), and the composer's Add reaction list opens for a first word of several pluses; choosing an emoji there keeps the typed pluses, so it reacts to the message they pick. | `pluses_count_the_messages_back`, `the_list_opens_for_several_pluses`; replay by use: `++:thu` opens Add reaction and Enter reacts, with the plugin off it opens nothing; the enabled state survives a restart |
| BetterQuickReact | ported | plugins/moreQuickReactions/index.ts | V, Sqaaakoi, i am me | Improves the quick react buttons in the message context menu. | plugin_hooks/more_quick_reactions.rs (now MoreQuickReactions upstream): the hover bar shows reactionCount quick reactions; the message menu's row is uncut and becomes a grid of columns 44px cells (33px compact, button at 75% and emoji at 125%) showing rows rows, padded 4/1/6 and centred, the menu widening to fit; the wheel moves it a row at a time with scroll; frequentEmojis keeps the favourites out (off: they come first, as the pinned list has them). | `the_grid_scrolls_a_row_at_a_time` |
| BetterRoleContext | ported | plugins/betterRoleContext/index.tsx | V, goodbee, NightmareSan | Adds options to copy role color / edit role / view role icon when right clicking roles in the user profile or in the member list | plugin_hooks/better_role_context.rs: a right click on a member list role header opens the role menu: Edit Role (Manage Roles: Server Settings on Roles with the role open), Copy Role Color (#rrggbb), View Role Icon (role-icons/<id>/<icon>.<roleIconFileFormat> at 128 in the viewer, without sender or Forward), View Role Members (the role's member popout) and Copy Role ID, with the original's icons. GAP: the dev-context rows of a profile's role chip (the chips open no menu here). | `rows_follow_what_the_role_offers_in_the_original_order`, `colors_copy_as_css_hex_and_the_format_defaults_to_png`; frames brc-menu, brc-members, brc-icon, brc-edit (synthetic hoisted role); plugins-off role-header |
| BetterRoleDot | ported | plugins/betterRoleDot/index.ts | V, AutumnVN | Copy role colour on RoleDot (accessibility setting) click. Also allows using both RoleDot and coloured names simultaneously | plugin_hooks/better_role_dot.rs: a click on the role dot (chat, member list, and the popout's dots) copies #rrggbb with the success toast; bothStyles makes every In names / Next to names test true (names, role mentions and dots together); copyRoleColorInProfilePopout draws the popout's roles with dots. | `colours_copy_as_color_strings_and_switches_read`; frame brd-both; plugins-off chat, member-list, profile-popout |
| BetterSettings | not applicable | plugins/betterSettings/index.tsx | Kyuuhachi | Enhances your settings-menu-opening experience | settings are native here: no crossfade or lazy loading to remove. |  |
| BetterUploadButton | ported | plugins/betterUploadButton/index.ts | fawn, V | Upload with a single click, open menu with right click | ui.rs: the composer plus opens the file picker on a click and its menu on a right click. | `copy_user_urls_and_quick_mention_write_what_the_originals_write` (off); frame bub-on; plugins-off plus-click |
| BiggerStreamPreview | ported | plugins/biggerStreamPreview/index.tsx | phil | This plugin allows you to enlarge stream previews | plugin_hooks/bigger_stream_preview.rs: a streaming person's user menu ends with a separator and View Stream Preview (screen icon), opening the stream preview picture at 1280x720 in the viewer (fetched first when not cached, opened on arrival). GAP: the row on a stream tile's own menu. | frame bsp-menu (callsim peer live, row at the end of the voice row menu); plugins-off user-volume, voice-profile |
| BypassStatus | ported | equicordplugins/bypassStatus/index.tsx | Inbestigator | Still get notifications from specific sources when in do not disturb mode. Right-click on users/channels/guilds to set them to bypass do not disturb mode. | plugin_hooks/bypass_status.rs: while your status is statusToUse, a message that mentions you in a listed server or channel, or a listed person's DM (anywhere with allowOutsideOfDms when it mentions you), still notifies with the client mod's notification (the author's display name where the original reads an undefined globalName off the raw message, then (#channel, parent); mentions resolved; a click opens the message) and the message sound; own, empty, open-and-focused and (respectSilentPings) @silent messages excepted; the server, channel and user menus (a 1:1 DM row's menu is the user menu) get Add/Remove Status Bypass with the ring icons as a group before their last one. GAP: no DM channel is created for a listed person without one (the original's getOrEnsurePrivateChannel, which changes no outcome); the lists are matched with spaces removed rather than rewritten on change. | `ids_and_mentions_follow_the_original` |
| CallTimer | ported | plugins/callTimer/index.tsx | V, MaxHerbold, D3SOX | Add call timers for all users in voice channels and in the connection status. | plugin_hooks/call_timer.rs: your time under the connection panel's channel line (seconds always, code font); with `allCallTimers` everyone's time by their voice row, as the clock icon with a tooltip or, with `showWithoutHover`, as text under the name. Join times start when the app first sees someone in a channel. | `plugin_hooks::call_timer::tests` (3); frames ct-on/ct-all; plugins-off voice-profile |
| CancelFriendRequest | ported | equicordplugins/pendingFriendRequest/index.tsx | omaw | Adds a way to cancel outgoing friend requests from profiles. | profile_menu.rs, profile_other.rs, dm.rs: for an outgoing request the profile's friend button turns red and cancels it, the DM's text button reads 'Cancel Outgoing Friend Request' (critical), and the profile More menu ends with that row; each removes the relationship as the friends list's Cancel does. | frames cfr-on/cfr-off (an outgoing request set locally); plugins-off voice-profile, profile-popout |
| ChatInputButtonAPI | not applicable | plugins/_api/chatButtons.ts | V | API to add buttons to the chat input | client-mod plumbing (an API for other plugins), nothing to port. |  |
| ClearURLs | ported | plugins/clearURLs/index.ts | adryd, thororen | Automatically removes tracking elements from URLs you send | plugins/clear_urls.rs: the ClearURLs rules, bundled; messages sent and edited. | `plugins::clear_urls::tests` (6); frames clearurls-off/on; plugins-off send-link |
| ClipsEnhancements | ported | equicordplugins/clipsEnhancements.discordDesktop/index.tsx | niko, Joona, Key | Add more Clip FPS and duration options, custom clip length, RPC tagging and more | plugin_hooks/clips_enhancements.rs: Clips settings list 3-30 minute lengths, 240p/360p/2160p/4320p and 45-240 FPS beside the pinned client's choices, sorted (Source last), and the recorder keeps those rates; a clip's game is tagged with your own playing activity's application by richPresenceTagging (always, when the name's first or last word matches, never). GAP: the recorder's 384 MB video cap still bounds a long clip. | `tagging_matches_by_the_name_s_ends`, `labels_follow_the_messages`; frame ce-length (with NoNitroUpsell: the Clips page needs Nitro in a capture run, so plugins-off has no Clips scenario; the plugin-off lists are the clips label tests) |
| ClipUpload | ported | equicordplugins/clipUpload.desktop/index.tsx | qdnx, BachLe2000, pandaptable, zeyno36, jahsohsani | Adds a button to upload a local video file as a Discord clip. | plugin_hooks/clip_upload.rs + plugins/clip_upload.rs: the composer's + menu ends with Upload Clip File (CloudUploadIcon), which opens the original's dialog: Select File (MP4/M4V up to 500 MB) and Parse clip metadata from file (the clip box's game name, users and game id fill Title, Participants and Game/Application when empty), File name, Title, Participants (friends who are not bots, by label, with the consent line), Created at (datetime-local, Created at must be a valid date.), Message, Game/Application (games running, seen and candidates, or a custom id) and Spoiler/Remix/Thumbnail; Upload stamps a copy with the empty clip box (dc_clips::mp4::replace_metadata, the box updateClipMetadata writes), reserves it with is_clip and the clip fields, puts it and sends the message with the pending reply's reference (Checking clip file. / Clip uploaded. / the error toast). GAP: the FFmpeg conversion retry on not a valid clip (no FFmpeg here: a refused file ends with the original's not compatible text), the clip button on a clip attached in the composer (clips are shared from the gallery here), selects drawn as lists under their fields. | `names_read_as_the_original_reads_them`, `metadata_is_read_after_the_footer`, `dates_round_trip_through_the_field`, `bodies_carry_the_clip_fields`, `a_picked_file_is_stamped_in_a_copy` |
| ColorSighted | ported | plugins/colorSighted/index.ts | lewisakura | Removes the colorblind-friendly icons from statuses, just like 2015-2017 Discord | member_avatars.rs, ui.rs status dots, status_menu.rs: idle, Do Not Disturb and offline keep their colour but draw the plain disk; the mobile phone stays (the original leaves it too). | frames cs-on/cs-off; plugins-off dm-list, chat |
| CommandsAPI | not applicable | plugins/_api/commands.ts | ArjixWasTaken | Api required by anything that uses commands | client-mod plumbing (an API for other plugins), nothing to port. |  |
| ConcatenatedComponentExtractor | not applicable | plugins/_core/concatenatedComponentExtractor.tsx | sadan | Extract components that have been concatenated by the bundler | client-mod plumbing (an API for other plugins), nothing to port. |  |
| ConcatenatedModules | not applicable | equicordplugins/_core/concatenatedModules.tsx | thororen | Extract modules that have been concatenated by the bundler | client-mod plumbing (an API for other plugins), nothing to port. |  |
| ContextMenuAPI | not applicable | plugins/_api/contextMenu.ts | Nuckyz, V, Kyuuhachi | API for adding/removing items to/from context menus. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| CopyUserURLs | ported | plugins/copyUserURLs/index.tsx | castdrian | Adds a 'Copy User URL' option to the user context menu. | context_menu.rs: "Copy User URL" at the end of user and DM menus; copies `<https://discord.com/users/ID>` (angle brackets, as the original). | `copy_user_urls_and_quick_mention_write_what_the_originals_write`; frame url-on; plugins-off user-menu |
| CrashHandler | not applicable | plugins/crashHandler/index.ts | Nuckyz | Utility plugin for handling and possibly recovering from crashes without a restart | recovers React render crashes; there is no React here. |  |
| CustomRPC | ported | plugins/customRPC/index.tsx | Captain, AutumnVN, nin0dev, c0nnorgg | Add a fully customisable Rich Presence (Game status) to your Discord profile | plugin_hooks/custom_rpc.rs + plugins/custom_rpc.rs: a local activity of its own (LOCAL_ACTIVITY_UPDATE from the CustomRPC socket, after the games') while enablePresence is on, built as createActivity builds it (type, ids, lines and links, stream link, timestamps None/Since open/Your time/Custom with the repeating span, pictures turned into asset ids by fetchAssetIds, buttons with metadata, party); the card shows the original's notices with their buttons, help lines with links, the activity as the profile draws it, presets (saved, loaded, deleted in the store) and the whole form with each field's check and message. GAP: the toolbox toggle (no toolbox). | `activities_read_as_create_activity_builds_them`, `checks_read_as_the_form_writes_them`, `fields_check_as_the_form_checks` |
| Decor | ported | plugins/decor/index.tsx | Fiery | Create and use your own custom avatar decorations, or pick your favorite from the presets. | plugin_hooks/decor.rs, plugins/decor.rs, plugin_hooks/service_auth.rs, net.rs `Request::PluginService`, oauth.rs `oauth_begin_caller`: everyone's Decor decoration is read from the service's public list (`/api/users?ids=[…]`, no sign-in, one call of at most 100 people at a time, each person at most once in four hours and again when their full profile opens; a failed call keeps what was known) and drawn over the avatar wherever the app draws avatar decorations (member list, Active Now, profile popout, full profile) in place of the person's own, from the service CDN's still PNG (`getDecorAvatarDecorationURL`, `a_` dropped), fetched and decoded off the UI thread; the CDN and the OAuth2 application come from `baseUrl`'s `/api/config` (hidden setting). Choosing your own: the card's DecorSection (Change Decoration, Remove Decoration while one is chosen, the Profiles link) and a Decor tile after Avatar & Decoration in the profile editor (with the remove button); without a token they first open the client's own OAuth2 consent modal for Decor's application (`identify`, the service's redirect; 610056's `callback`), whose code is traded at the redirect with `client=vencord` for the token, kept per account in the system credential store (never storage.json, a backup or a log; the old backup's decor-auth is not read). Change Decoration: None, your decorations (pending review at half opacity and not choosable; a right click: Copy Decoration Hash, Delete Decoration for your own with its confirmation), Create (\"You already have a decoration pending review\" while one is), the public presets with name and description, the preview with \"Part of the … Preset\", the alt text, \"Created by @…\", Copy Preset ID, Discord Server (the server when you are in it, else its invite), Log Out with its confirmation, Cancel and Apply (`PUT /users/@me/decoration`, your avatar shows it at once). Create asks the guidelines once (\"Hold on\", `agreedToGuidelines`), then Create Decoration: the guidelines card, File (Browse, PNG/APNG, previewed on your avatar), Name, the server card, Submit for Review (multipart upload). A 401 forgets the token. GAP: chat messages and the account panel draw no avatar decorations in the app yet, so neither does Decor there; the presets' author avatars (`UserSummaryItem`); decorations are drawn still as the app draws every decoration. | plugins: `decor_addresses_and_assets`, `decor_users_are_asked_once_per_cooldown`; replay by use with capture-only stand-ins for the service: no ring off and a stand-in decoration on in the member list and over the full profile's avatar, kept after a refused refetch; the card signed out and signed in; Change Decoration with the pending one, the presets and the preview; Apply; the right-click menu; Create refused while one is pending; the profile editor's Decor tile; the guidelines step storing agreedToGuidelines; Log Out forgetting the token; signed out, the client's consent flow for Decor's application started (its refused answer shows "Failed to authorize: …"). The settings survive restarts. Not by use: the consent modal and the token trade (a capture build never posts a grant), the service's real answers, the file chooser of Create (a system dialog) and the upload, Delete Decoration's request. |
| DisableCallIdle | ported | plugins/disableCallIdle/index.ts | Nuckyz | Disables automatically getting kicked from a DM voice call after 3 minutes and being moved to an AFK voice channel. | dm_call.rs: no leave after 3 minutes alone in a DM call. The pinned client's other idle rule (`handleIdleUpdate`: leave voice after 5 h idle, move to the AFK channel) is not in the app yet, so there is nothing more to disable. | `switch_only_plugins_follow_their_switch_and_the_master`; frames idle-off/on (195 s alone) |
| DisableDeepLinks | not applicable | plugins/noDeepLinks.web/index.ts | V | Disables Discord's stupid deep linking feature which tries to force you to use their Desktop App | web build only. |  |
| DownloadAllAttachments | ported | equicordplugins/downloadAllAttachments/index.tsx | dhopcs, sprxsheep | Adds a popover button to download all attachments in a message at once. | plugin_hooks/download_all.rs: a hover bar button on messages with attachments (before QuickMention's, in plugin order); over 1 GiB a critical toast, else every attachment from its proxy URL (and with downloadAllFileTypes its URL after it), four at a time, saved into Downloads as the one file or a stored ZIP attachments-<id>.zip with unique names, then the original's success or failure toast. The app has no save dialog, so the file goes where its other downloads go. | `names_are_made_unique_as_the_original_does`, `the_archive_holds_each_file_stored_with_its_crc`, `sources_size_check_and_toasts_follow_the_original`, `download_all_saves_what_answered_as_a_zip_or_one_file` (local server); frame daa-on; plugins-off attachment-hover, hover-bar |
| DynamicImageModalAPI | not applicable | plugins/_api/dynamicImageModalApi.ts | sadan, Nuckyz | Allows you to omit either width or height when opening an image modal | client-mod plumbing (an API for other plugins), nothing to port. |  |
| EquicordHelper | not applicable | equicordplugins/equicordHelper/index.tsx | thororen, verticalsync., hs50 | Used to provide support and fix discord caused crashes. | workarounds for Discord web crashes in the mod. |  |
| Experiments | ported | plugins/experiments/index.tsx | Megumin, V, Nickyux, BanTheNons, Nuckyz | Enable Access to Experiments & other dev-only features in Discord! | plugin_hooks/experiments.rs, plugins/experiments.rs, plugins/experiments_table.rs (written by tools/gen-experiments.py from the pinned modules: 27 legacy and 250 apex experiments): the developers' "Staff Only" section after Games & Apps (module 158935 `DEVELOPER_SECTION`) with the Experiments page (`SS`): the original's warning card, the search (module 96919 `oC`: the rows matching the most words first), every registered experiment, overridden ones first, then the newest `YYYY-M`, then by title (`R3`); a row (title, name, User or Guild) opens to Bucket Override or Variant Override (module 271478) with its options (legacy: Not Eligible, Control Bucket, "Treatment N: label"; apex: "Variant N"), Clear Override while one is set, the current assignment without the override ("Currently assigned to bucket/variant N", "Currently unassigned", or the guilds' "N guilds in bucket B"), the no-config warning, and More Details (the server's and the override's descriptor). Overrides are stored (`plugin-experiments-overrides`) and given to the account's experiment stores (the override layer ported in d9417013) while the plugin is on; turned off, they are taken away. GAP: the Developer Options page (logging, overlays, tracing) and the developer flag's other effects (experiment and playground link embeds, the dev menu); apex guild experiments (the app keeps no apex guild assignments, so their override is stored but acts on nothing); the server's experiment metadata (titles of apex experiments are their names, as the official page shows unregistered metadata); Recent Exposures (no exposures are tracked); the Installation ID line; the override select is a list rather than a dropdown. | plugins: `the_table_holds_both_systems_and_their_options`, `overridden_and_newer_come_first`, `search_ranks_by_matched_words`, `overrides_round_trip_and_summaries_count`, hooks: `an_override_is_kept_and_cleared`, dc-state: `overrides_win_and_outlive_a_new_ready`; replay by use: no page off, the Staff Only page with the warning on, the search and an opened row, a user override (Variant 1 of 2026-02-friends-list puts the Friends button in the title bar) kept after a restart and gone with the plugin off, the overridden row first with Clear Override, real user and guild assignments read, a guild override (2026-04_voice_user_duration Treatment 1) opening the voice user's hover popout, Clear Override emptying the stored overrides |
| ExpressionCloner | ported | plugins/expressionManager/index.tsx | V, Nuckyz, Amelia, sadan | Clone Emotes & Stickers. Adds context menu options to quickly clone, edit, or delete them. Also adds Copy & Save options for stickers | plugin_hooks/expression_manager.rs (now ExpressionManager upstream): sticker menus in the picker and in messages get Clone Sticker (name field with the original's 2..30 check, server tiles with picture or acronym and tooltip, the sticker fetched from the media proxy at the largest size under 512 KiB and posted to the server, success or failure toast), Edit Sticker and Delete Sticker where you manage expressions (editAndDelete; delete after the original's confirmation), Copy/Open Sticker Link in place of Copy Sticker Image Link (stickerCopyAndOpen); custom emoji in the picker get Delete Emoji, a default emoji's Copy Emoji its CopyIcon; recents adds Remove From Recents after the favourite row of a frecent emoji or sticker (the frecency proto sent back without the entry; no confirmation in the reaction picker or with Shift). GAP: Clone Emoji, Edit Emoji and Upload as Emoji need the Emoji Studio the app has not got yet. | `stickers_follow_the_originals_tables`, dc-proto `an_entry_leaves_its_map_and_the_rest_stays` |
| ExtraContextMenusAPI | not applicable | (not in the 2026-11-14 checkout) |  |  | client-mod plumbing (an API for other plugins), nothing to port. |  |
| FavoriteEmojiFirst | ported | plugins/favEmojiFirst/index.tsx | Syncxv, V, justjxke | Puts your favorite emoji first in the emoji autocomplete and also has emoji alias. | autocomplete.rs + plugin_hooks.rs favorite_emoji_first: the emoji autocomplete sorts every match, puts your favourite emoji (the picker's Favorites) first and cuts the list where it was. Not 1:1 yet: the alias half (see its settings). | frames fef-on/fef-off/fef-top (:smi with smiling_imp a favourite, demo-favorite); plugins-off emoji-autocomplete |
| FavoriteGifSearch | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in 0001bab8: "now a default Discord feature". |  |
| FixImagesQuality | ported | plugins/fixImagesQuality/index.tsx | Nuckyz, V | Improves quality of images by loading them at their original resolution | media_image.rs, lightbox.rs: attachment pictures without the proxy's size in chat (scaled only past 2000 x 1200), the original file in the viewer (and in chat with originalImagesInChat). | `fix_images_quality_loads_full_resolution`; plugins-off image-menu (an attachment picture) |
| FixYoutubeEmbeds | ported | plugins/betterYoutubeEmbeds.desktop/index.tsx | coolelectronics, lillith <3, V, arHSM | Block ads & bypass UMG blocks | dc-webhost/src/youtube.rs + dc-webhost/src/lib.rs + plugin_hooks/fix_youtube_embeds.rs + ui/provider_player.rs + ui/activity_host.rs: intercepts YouTube responses natively from Rust via WebView2 CDP Fetch without injecting JS into YouTube pages (`fixBlockedEmbeds` redirects blocked `/embed/` responses to `www.youtube-nocookie.com` with HTTP 302; `blockAds` strips `adPlacements`, `playerAds`, and `adSlots` from `/youtubei/v1/player` JSON in embeds and Activity iframes), and `youtubeDescription` shows folded video embed descriptions. | `dc_webhost::youtube::tests` (3), `long_descriptions_fold_to_twenty_characters`, `youtube_policy_defaults_off_when_plugin_disabled` |
| ForceOwnerCrown | native | plugins/forceOwnerCrown/index.ts | D3SOX, Nickyux | Force the owner crown next to usernames even if the server is large. | the member list shows the owner crown at any server size. |  |
| FriendInvites | ported | plugins/friendInvites/index.ts | afn, Dziurwa | Create and manage friend invite links via slash commands (/create friend invite, /view friend invites, /revoke friend invites). | plugin_hooks/plugin_commands.rs: /create friend invite, /view friend invites and /revoke friend invites among the built-in commands (POST/GET/DELETE /users/@me/invites, the pinned client's FRIEND_INVITES route), answered privately by Clyde with discord.gg links, <t:…:R> expiry and uses; a failed request says nothing, as the original's rejected promise. | `answers_read_as_the_original_writes_them`, `every_plugin_with_commands_is_defined`; frame ssc-commands (the three commands among Built-In); plugins-off slash-list |
| FriendsSince | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in 36c7a837: "now a stock Discord feature"; gravecord shows Friends Since in profiles. |  |
| FullSearchContext | ported | plugins/fullSearchContext/index.tsx | V, Syncxv | Makes the message context menu in message search results have all options you'd expect | plugin_hooks/full_search_context.rs: a right press on a search result opens the chat's full message menu (761304) for the result's own message and channel instead of the search's short one (847342), with Copy Author ID after Copy Message ID in developer mode; Reply and Edit first open the result's channel at the message. GAP: a result from a voice channel's chat opens the channel's call view, where the chat panel (and so the reply bar) is not open. | `copy_author_id_follows_copy_message_id`; replay by use: a result from a voice channel's chat opens the short menu off and the full menu on; Copy Author ID, Copy Message Link and Reply act on the result's channel; the enabled state survives a restart |
| FullVCPFP | ported | equicordplugins/fullVcPfp/index.tsx | mochie | Makes avatars take up the entire vc tile | plugin_hooks/full_vc_pfp.rs: a call tile without video draws the avatar over the whole tile (contain, unrounded, the 80px circle gone) at 1024px, the server avatar first. Not 1:1: an animated avatar stays still while its owner speaks (the original asks for the animated file then). | `the_server_avatar_comes_first_at_1024`; frame fvp-on (callsim); plugins-off voice-profile, user-volume |
| GameActivityToggle | ported | plugins/gameActivityToggle/index.tsx | Nuckyz, RuukuLada | Adds a button next to the mic and deafen button to toggle game activity. Right click it to toggle Spotify activity. | plugin_hooks/game_activity_toggle.rs: a panel button before the microphone that turns Share my activity on and off (the account setting, so the presence changes at once), red with the struck-through gamepad while off; oldIcon draws the old line. Not 1:1: the right-click Share Spotify Activity menu is missing, because the app has no Spotify connection show_activity request yet. | `the_button_reads_its_settings_and_names_the_next_state`; frames gat-on/gat-off/gat-old; plugins-off chat (user panel) |
| GifMaker | ported | equicordplugins/gifMaker/index.tsx | Leon135, Benjii | Create and caption GIFs from any media in chat or the GIF picker. | plugin_hooks/gif_maker.rs, plugins/gif_maker.rs: "Make GIF" ends a message's menu (a message with a picture or video attachment, a .gif link, or an embed's GIF, video or picture: `getMediaInfo`) and the Image Actions menu of a picture or video link; "Edit GIF" ends the GIF picker's menu. The dialog "Make GIF" shows the GIF as it will be sent and Captions (None; Caption: its text and Font size 10 to 100, a white band over the picture with the words wrapped and centred; Bubble: the original's speech bubble, its tip placed by a click on the preview, Tip Base 0 to 80%) and Dimensions (Width and Height, 32 to 1024; the start size is the media's fitted into Max Width x Max Height, else the last one). The GIF is made off the UI thread 300ms after the last change and a newer change stops it: a still picture as one frame, an animated GIF or WebP frame by frame at its own delays, an H.264 video sampled 30 times a second, at most 200 frames, each stretched to the size, the caption drawn with tiny-skia from the app font's outlines, and encoded as it is made (one frame held). Send puts export.gif in the open channel's message box and closes; Export saves it into Downloads. Every change is stored as the original's hidden settings. The media is the full file once loaded, else the picture the chat or picker already shows. GAP: the caption is set in gg sans in place of the original's Google fonts; WebM and QuickTime videos are not decoded (H.264 MP4 only); the source has no crop or frame range, so neither has the port. | `sizes_fit_the_maximum_and_are_clamped`, `links_and_bytes_are_told_apart`, `a_video_is_sampled_thirty_times_a_second_up_to_two_hundred`, `a_still_becomes_a_one_frame_gif_with_its_caption_band`, `the_bubble_covers_the_top_and_frames_keep_their_delays`; replay by use with an injected picture message: no row off, Make GIF at the menu's end on, the dialog at the picture's size, Caption with the bubble's tip where the preview was clicked, Send putting export.gif in the message box, the mode and text kept after restarts, a GIFV MP4 through Image Actions made into a GIF with its caption at the MP4's own size, Edit GIF from a picker favourite's menu. Export's file is not seen by use (a capture run writes nothing into Downloads). |
| GifPaste | ported | plugins/gifPaste/index.ts | V | Makes picking a gif in the gif picker insert a link into the chatbox instead of instantly sending it | gifs.rs: picking a GIF inserts its link and a space in the composer and closes the picker. | `switch_only_plugins_follow_their_switch_and_the_master`; frames gifpaste-off/on; plugins-off gif-picker |
| GlobalBadges | ported | equicordplugins/globalBadges/index.tsx | HypedDomi, wolfieeeeeeee, thororen, August (auggeeo) | Adds global badges from other client mods | plugin_hooks/global_badges.rs: the badges of other client mods (apiUrl/users, fetched while on and every 30 minutes; Vencord's and Equicord's left out, each mod behind its Show switch) lead a profile's badge row, round at 90% with their text as tooltip and Copy Badge Name / Copy Badge Image Link on a right click; the card has Join GlobalBadges Server. GAP: the badge directory entry a click opens in the original, the toolbox's Refetch, the Allow Host notice; the Show switches are listed instead of the multi-select. | `badges_follow_the_switches_and_blocked_mods` |
| GreetStickerPicker | ported | plugins/greetStickerPicker/index.tsx | V | Allows you to use any greet sticker instead of only the random one by right-clicking the 'Wave to say hi!' button | plugin_hooks/greet_sticker_picker.rs: a right click on Wave to say hi! opens Greet Mode (radios Greet / Message) and Greet Stickers (Wumpus, Nelly, Clyde, Choco, Doggo, Peach); a sticker goes out as a mentioning reply by /greet in Greet mode or as an ordinary sticker message in Message mode. The app's menus gained group labels and radio rows for it. GAP: Unholy Multi-Greet (private settings without UI). | `the_menu_has_the_mode_and_the_six_stickers`; menu unit test; frame gsp-menu (synthetic join message, right click on Wave to say hi!) |
| HeaderBarAPI | not applicable | equicordplugins/_api/headerBar.ts | prism | API to add buttons to the header bar and channel toolbar. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| IgnoreActivities | ported | plugins/ignoreActivities/index.tsx | Nuckyz, Cookie | Ignore activities from showing up on your status ONLY. You can configure which ones are specifically ignored from the Registered Games and Activities tabs, or use the general settings below | plugin_hooks/ignore_activities.rs: your own activity list filtered before it goes out (op 3) and before your own status shows it: ignore* by kind (custom status untouched), idsList blacklisting or whitelisting application ids by listMode, and an Enable Activity check in a registered game's overflow menu that keeps that game off by id or exe path (re-checking turns detection back on). GAP: the eye toggle in the app launcher; start's pruning of games never seen. | `kinds_are_ignored_by_their_switch_and_custom_status_never`, `the_ids_list_blacklists_or_whitelists`, `an_ignored_game_goes_by_its_id_or_its_exe`; no frame (the capture profile has no registered game); plugins-off: the filter sits on the presence path, which a capture never sends |
| IloveSpam | native | plugins/iLoveSpam/index.ts | botato, nyako | Do not hide messages from 'likely spammers' | the app does not hide the messages of users flagged as likely spammers (the user flag 1<<20 that the pinned client's message list checks) yet (GAP: main app), so they already show as any other; when the app adds the rule, this plugin needs its hook there. |  |
| ImageZoom | ported | plugins/imageZoom/index.tsx | Syncxv | Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size | plugin_hooks/image_zoom.rs: holding the left button on a picture in the viewer shows the lens (size, round or square, grey border and glow) magnifying zoom times under the pointer, in place of the viewer's own zoom; the wheel changes zoom and Shift+wheel the size (zoomSpeed, invertScroll, kept with saveZoomValues). GAP: nearestNeighbour (idle), the lens of an animated picture, the image menu's rows. | `the_wheel_follows_the_original` |
| LimitlessScreenshare | ported | equicordplugins/limitlessScreenshare/index.tsx | KawaiianPizza | Adds a slider for screenshare resolution and fps. | plugin_hooks/limitless_screenshare.rs, plugins/limitless_screenshare.rs, dc-media `Resolution::Custom` and `Settings::unlocked`: `canStreamWithSettings` answers yes, so every Go Live choice is open whatever the account (no Nitro wheels or upsell on the choices; Gaming and Screenshare resolve to their top pairs, 1440p 60 and Source 15). The picker's Screen Resolution and Frame Rate menus and the running stream's Stream Quality menu get a slider (3p up to Max Resolution, in 10p steps with Round Resolution; 1 up to Max FPS) above the plugin's preset lists in place of the official ones (`OptionsRange`, `SettingsRange`). A choice off the official table is sent as it is: the capture is scaled to that height (16:9 box, never upscaled, at most 4K) and the encoder runs at that rate (up to 240), with the official bitrate rule; while the plugin is on such a stored choice is read back, while it is off it falls back to the pinned defaults. The Stream Quality slider restarts the stream at most once a second (`COOLDOWN_MS`). The presets (`resolutions`, `fpss`) are edited in the card's own section: chips with Delete (Source stays) and a digits-only box with the add button, `Must be >3` / `Must be >1` as the original. | `presets_follow_the_original_defaults_and_rules`, `sliders_and_the_throttle`, dc-media `unlocked_settings_take_any_height_and_rate_the_encoder_does` (900p 90 from a 1080p display is 1600x900 at 90 with the high bitrate and validates; 720p 24; no upscale; no rate past 240); replay by use: the pinned picker with the plugin off, the presets unlocked to 1440p 60 on, the Frame Rate slider dragged to 97 FPS, presets added in the card (90 fps; 900p, sorted before 1080p) and the add box's error, Round Resolution, the resolution slider in 10p steps, the settings kept after restarts, the running stream's Stream Quality menu with both sliders and the presets. Not by use: a stream restarted at an unlocked choice (a capture run cannot share a real screen), the Stream Quality slider's cooldown, a single click on the picker's slider (a drag moves it), Enter in the add box (the plus button adds). Whether Discord's servers accept a resolution or rate off the official table is not known. |
| LimitMiddleClickPaste | native | equicordplugins/middleClickTweaks/index.ts | Etorix, korzi | Various middle click tweaks, such as with pasting and link opening. | a middle click in the app neither pastes (no primary-selection paste in its text boxes) nor opens a link or a picture (a middle press starts the pinned client's autoscroll instead), which is what pasteScope and openScope ask for; the pinned client's own middle-click link opening is not ported yet (GAP: main app), and when it is, openScope needs its hook there. |  |
| MemberCount | ported | plugins/memberCount/index.tsx | V, Commandtechno, Apexo | Shows the number of online members, total members, and users in voice channels on the server - in the member list and tooltip. | plugin_hooks/member_count.rs: online, total and in-voice counts with their tooltips at the top of the member list, online and total in the server tooltip. Not ported: the original's gateway requests (`preload` of a server's online count, member list subscriptions while the list is hidden); plugin code sends nothing, so an unopened server shows '?' online until its count arrives. | `plugin_hooks::member_count::tests` (2); frames mc-on/mc-off; plugins-off member-list |
| MemberListDecoratorsAPI | not applicable | plugins/_api/memberListDecorators/index.tsx | sunnie, V | API to add decorators to member list (both in servers and DMs) | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MenuItemDemanglerAPI | not applicable | (not in the 2026-11-14 checkout) |  |  | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MessageAccessoriesAPI | not applicable | plugins/_api/messageAccessories.ts | Cynosphere | API to add message accessories. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MessageClickActions | ported | plugins/messageClickActions/index.ts | V, Key, ZcraftElite, omaw | Customize click actions on messages. | plugin_hooks/message_clicks.rs: the original's click state machine (single, double, triple click; keys held incl. Backspace and Delete; the three timeouts) and all 13 actions with the app's own Edit, Reply, Delete and Pin (without their dialogs, as the original), reactions, thread, quote. On by default (double-click to edit). System DMs are the Discord system account's DM (the app keeps no `system` flag). | `plugin_hooks::message_clicks::tests` (11); frames mca-backspace (Delete sent), mca-plain-click (nothing), mca-on/off, mca-settings; plugins-off double-click and its control |
| MessageDecorationsAPI | not applicable | plugins/_api/messageDecorations/index.tsx | sunnie | API to add decorations to messages | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MessageEventsAPI | not applicable | plugins/_api/messageEvents.ts | ArjixWasTaken, hunt-g, V | Api required by anything using message events. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MessageLogger | ported | plugins/messageLogger/index.tsx | rushii, V, AutumnVN, Nickyux, Kyuuhachi, sadan, justjxke, f3tch | Temporarily logs deleted and edited messages. | plugin_hooks/message_logger.rs: a deleted message stays (Stores::keep_deleted) in red text or the red overlay (deleteStyle), pictures grey until hovered, its hover bar down to Clear history; edits keep the replaced text with the edit's time (inlineEdits: dimmed earlier versions with their (edited) marks above the content; the message's own (edited) opens Message Edit History with its tabs and Show Diff); logDeletedAttachments keeps dropped attachments grey; showEditDiffs/separatedDiffs colour additions and removals (createWordDiff's LCS); the message menu drops the quick reactions and buttonsToRemove on a deleted message and ends with Toggle Deleted Highlight, Enable/Disable Diff View and Clear Message History; channel, thread, DM and person menus get Clear Message Log; collapseDeleted folds N deleted messages; ignore rules of shouldIgnore (bots, self, self edits, users, channels or their category, servers, the support bots); the up arrow skips deleted messages. | `diffs_follow_create_word_diff`, `ignore_rules_follow_should_ignore`, `dropped_attachments_stay_in_place` |
| MessagePeek | ported | equicordplugins/messagePeek/index.tsx | prism, justjxke | Shows the last message preview and timestamp in the Direct Messages list. | plugin_hooks/message_peek.rs, home.rs, regions.rs, jump.rs: under each DM and group the last message held locally or fetched on demand for currently visible rows among the 25 newest sorted DMs (`GET /channels/{id}/messages?limit=1`, batches of 5 spaced by 3000 ms with 429 retry-after backoff, without marking ChannelWindow ready before the DM is opened), its age at the right (inline among the name's decorators for pinned DMs or the favorites experiment; at the top right otherwise, left out there while the call timer or the blocked or ignored mark holds that end; hidden on hover); an activity instead when the message is over an hour old; BetterActivities icons; hideMuted. | `plugin_hooks::message_peek::tests` (8); replay captures (unopened DM list, DM in call vs no call, post-peek DM open); plugins-off dm-list |
| MessagePopoverAPI | not applicable | plugins/_api/messagePopover.ts | King Fish, V, Nuckyz | API to add buttons to message popovers. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MessageTags | ported | plugins/customCommands/index.ts | V, Luny | Allows you to create custom slash commands / tags | plugin_hooks/message_tags.rs: each saved tag is a built-in slash command with an option per {{argument}} (required without a default) and ephemeral (Clyde says it to you); /tags create opens the Create New Tag dialog (name, response, detected arguments, the reserved/overwrite notice, the arguments guide), /tags list and /tags delete answer through Clyde; the plugin card shows Registered Tags with Edit, Delete and Create Tag. Tags kept under plugin-message-tags. | `arguments_and_responses_follow_the_original`; frames mt-dialog (/tags create, arguments detected), mt-run (/greet with user:World sends Hello World! I am feeling great.) |
| MessageUpdaterAPI | not applicable | plugins/_api/messageUpdater.ts | Nuckyz | API for updating and re-rendering messages. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| MoreCommands | ported | equicordplugins/moreCommands/index.ts | ArjixWasTaken, Amy, Samu, zyqunix, Shady Goat, thororen, Korbo, verticalsync., Amy, Samwich, Fafa, Jacob.Tm, voidbbg | Adds various fun and useful commands | plugin_hooks/more_commands.rs: its 50 commands in the Built-In section while it is on: system info, uptime, time, choose, dice, coin, ask, random cat/dog/neko/anime-boys pictures (their public APIs), random number, transform (case, repeat, reverse, NFC/NFD/NFKC/NFKD), word count, countdown, ping, echo, lenny, mock, slap, freaky (addFreakyEnding), morse, uwuify, gifroulette (a favourite GIF, refused in the Equicord and Vencord servers), friendcloud (the affinities' avatars drawn into affinities-cloud.png off the UI thread, waiting in the message box) and 22 kaomoji; Clyde answers where the plugin's sendBotMessage does, the Commands API's error text from Equicord otherwise; uwuEveryMessage uwuifies what you send and edit. GAP: /imgtogif always answers No Image specified! (slash commands take no file option here yet), uwuEverything is idle, /systeminfo's network reads 4g and /gettime writes the en-US form. | `the_text_commands_follow_the_original`, `uwuify_replaces_words_and_keeps_links`, `transform_applies_case_form_reversal_and_repeats`, `the_cloud_follows_the_original_numbers`, `every_command_has_a_distinct_name` |
| MoreKaomoji | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in d7e6fcd3. |  |
| MuteChannelMentions | ported | userplugins/muteChannelMentions/index.tsx | ShaggyLorean | Hides mention badges from the channels you pick, both on the channel and on the server icon. Nothing is sent to Discord. | plugin_hooks/mute_channel_mentions.rs + dc-state ReadStates::hidden: the picked channels' mention badges are filtered wherever the app reads a channel's mentions (channel rows, server icons, overlay, keyboard), none at all or with onlyEveryone only your direct mentions since the last read; channel and thread menus get the Hide mention badge check after Mark As Read. Nothing is sent. | `ids_parse_as_the_original_splits_them`, dc-state `hidden_channels_show_nothing_or_only_direct_mentions_since_the_ack`; frame mcm-menu; plugins-off channel-menu, chat |
| NewGuildSettings | ported | plugins/newGuildSettings/index.tsx | Glitchy, Nuckyz, carince, Mopi, GabiRP | Automatically mute new servers and change various other settings upon joining | plugin_hooks/new_guild_settings.rs: a server you join (its GUILD_CREATE carries your joined_at from the last two minutes: invite, Discovery or an approved join request; a lurked server has none) gets the defaults in one settings patch (muted, mobile push, @everyone/roles suppressed, highlights, events, the level unless Server default), Show All Channels in a Community server that shows picked channels, and voice names hidden; Apply NewGuildSettings in the server menu's privacy group and Apply NewGuildSettings to Folder (250 ms apart). The server header dropdown's privacy group ends with the row too (CogWheel before and after the label). | `defaults_follow_the_switches`, `only_a_recent_join_counts`; frame ngs-menu; plugins-off guild-menu |
| NicknameIconsAPI | not applicable | plugins/_api/nicknameIcons.ts | Nuckyz | API to add icons to the nickname, in profiles | client-mod plumbing (an API for other plugins), nothing to port. |  |
| NoDevtoolsWarning | not applicable | plugins/noDevtoolsWarning/index.ts | V | Disables the 'HOLD UP' banner in the console. As a side effect, also prevents Discord from hiding your token, which prevents random logouts. | no web console in a native client. |  |
| NoNitroUpsell | ported | equicordplugins/noNitroUpsell/index.ts | thororen | Removes all of Discord's nitro upsells by tricking the client into thinking you have nitro. | plugin_hooks.rs premium_type_override, nitro.rs premium_wire: while on, the account's tier reads as Nitro (premiumTypeOverride 2) everywhere the app asks for it, so the upsells that depend on it are left out, as the original tricks the client; the server still applies the real tier. | `no_nitro_upsell_reads_as_nitro_only_while_on`; frames nnu-on/nnu-off (Appearance: Color Themes as Nitro); plugins-off gif-picker, settings-appearance |
| NoPendingCount | ported | plugins/noPendingCount/index.ts | amia | Removes the ping count of incoming friend requests, message requests, and nitro offers. | unread_badges.rs and home.rs: friend request count 0, no Message Requests badge (the row stays). | `no_pending_count_hides_each_badge_by_its_setting`; frames pending-off/on; plugins-off requests |
| NoPushToTalk | native | equicordplugins/noPushToTalk/index.ts | omaw | Bypasses the push-to-talk requirement for voice activity in channels that enforce it. | the app does not enforce Use Voice Activity yet (the pinned client's PermissionVADStore and its warning), so voice activity already works where a server requires push to talk; when the app adds the rule, this plugin needs its hook there. |  |
| NormalizeMessageLinks | native | equicordplugins/normalizeMessageLinks/index.ts | bb010g | Strip canary/ptb from message links | Copy Message Link already writes discord.com links. |  |
| NoticesAPI | not applicable | plugins/_api/notices.ts | V | Fixes notices being automatically dismissed | client-mod plumbing (an API for other plugins), nothing to port. |  |
| NoTrack | native | plugins/_core/noTrack.ts | Cynosphere, V, Nuckyz, arrow, Cramber | Disable Discord's tracking (analytics/'science'), metrics and Sentry crash reporting | gravecord sends no analytics, metrics or Sentry reports; its only `/science` post is the overlay problem report the user submits. |  |
| NoTypingAnimation | ported | plugins/noTypingAnimation/index.ts | AutumnVN | Disables the CPU-intensive typing dots animation | typing_avatar.rs: every typing indicator draws still dots and asks for no animation frames. | `switch_only_plugins_follow_their_switch_and_the_master`; plugins-off typing |
| NoUnblockToJump | native | plugins/noUnblockToJump/index.ts | rini | Allows you to jump to messages of blocked or ignored users and likely spammers without unblocking them | the app has no 'unblock to jump' dialog yet, so jumping to a blocked or ignored user's message already works; when the app adds the dialog, this plugin needs its hook there. |  |
| NSFWGateBypass | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in 9a3c66ab. |  |
| OnePingPerDM | ported | plugins/onePingPerDM/index.ts | ProffDea | If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit | notifications.rs: in the DMs it affects only the oldest unread message (the first after the channel's ack) plays the sound; ignored users, allowed mentions and @everyone still ping; the desktop notification is left alone; alwaysPlaySound plays the message sound for any message that notifies. | `one_ping_per_dm_lets_the_oldest_unread_ping`; no frame (a sound, not a picture) |
| OpenInApp | ported | plugins/openInApp/index.ts | V, Chloe | Open links in their respective apps instead of your browser | plugin_hooks/open_in_app.rs: links of Spotify, Steam, Epic, Tidal, Apple Music, VRChat and Telegram open in their apps (each behind its switch) before the trust checks, with the success toast; spotify.link and s.team are resolved by HEAD requests off the UI thread (Request::ResolveRedirect, five redirects) and open in the app or the browser; a profile's Spotify or Steam connection opens the account in its app. | `links_become_the_apps_addresses`, `every_switch_defaults_on`; plugins-off send-link, masked-link |
| PermissionFreeWill | native | plugins/permissionFreeWill/index.ts | lewisakura | Disables the client-side restrictions for channel permission management. | the channel permission editor here has neither the pinned client's lockout guard ("Pretty sure you don't want to do this", STAGE_CHANNEL_CANNOT_OVERWRITE_PERMISSION) nor its onboarding threshold warning yet (GAP: main app), so both edits already go through; when the app adds them, lockout and onboarding need their hooks there. |  |
| PermissionsViewer | ported | plugins/permissionsViewer/index.tsx | Nuckyz, V | View the permissions a user or channel has, and the roles of a server | plugin_hooks/permissions_viewer.rs: View Permissions in a member's menu (their roles group, or a group of its own before the last), a server channel's (after the mute rows), the server menu's and the server header dropdown's privacy group (SafetyIcon); the xl dialog <name> Permissions lists roles / overwrites / the owner (missing overwrite members asked for with GUILD_MEMBERS_REQUEST) and, for the chosen one, each PermissionsBits permission allowed or denied with its title and an info tooltip of its description (getGuildPermissionSpecMap, the four rows the server page hides included); a right click gives BetterRoleContext's rows with Copy Role ID, or Copy User ID; a member's profile role list ends with the shield button whose 500px popout shows the granted permissions as role pills with Granted By tooltips, the sort switch (permissionsSortOrder) and Role Details. | `every_bit_has_a_title_and_the_order_is_the_originals`, `entries_and_grants_follow_the_original` |
| PinDMs | ported | plugins/pinDms/index.tsx | V, Syncxv | Allows you to pin private channels to the top of your DM list. To pin/unpin or re-order pins, right click DMs | plugin_hooks/pin_dms.rs: categories at the top of the DM list (header in the category colour with a chevron, a click folds it, the open conversation stays), pinned conversations leave the plain list; pinOrder by recent message or custom; canCollapseDmSection folds the plain list from its title (dmSectionCollapsed hidden). Pin DMs submenu in the DM/user menus (Add Category, categories; Unpin DM, Move Up/Down), category menu (Edit, Move Up/Down, Delete), New/Edit Category dialog in the folder dialog's layout without the default swatch. Categories per account in storage. GAP: the friends sidebar, the quick switcher order, submenu row tints. | `categories_round_trip_and_order_by_recency_or_as_kept`, `the_pin_menu_offers_categories_or_unpin_and_moves`, `swaps_stay_inside_the_list_and_settings_default_off`; frames pd-menu, pd-sub, pd-dialog, pd-list, pd-folded, pd-catmenu; plugins-off dm-list, user-menu |
| PlatformIndicators | ported | plugins/platformIndicators/index.tsx | kemo, sunnie, Nuckyz, V, neoarz | Adds platform indicators (Desktop, Mobile, Web...) to users | plugin_hooks/platform_indicators.rs, home.rs, dm_profile.rs, profile_other.rs, profile.rs, full_profile.rs, backup.rs: an icon per client and its status colour (with tooltips) matching the original sizes and viewBoxes across message headers, member list, DM list, DM sidebar profile, profile popouts and full profiles (with legacy 'badges' backup key migrated to 'profiles'); the phone for anyone on mobile with colorMobileIndicator. Your own clients are the presence the server sent, else this desktop (the app keeps no session client list). | `plugin_hooks::platform_indicators::tests` (3), `backup::tests` (badges->profiles migration); replay captures; plugins-off member-list, chat, dm-list |
| PreviewMessage | ported | plugins/previewMessage/index.tsx | Syncxv | Lets you preview your message before sending it. | plugin_hooks/preview_message.rs: while the message box holds text or files, an eye leads the chat bar; it shows the message as one only you see, authored by you: the text and the files with their own pictures (sendBotMessage). Nothing is sent. | `the_preview_is_yours_ephemeral_and_carries_the_files`; frames pm (the eye leads the bar), pm-shown (Only you can see this) |
| ProfileSectionsAPI | not applicable | equicordplugins/_api/profileSections.ts | thororen | API to add sections near the 'Member Since' area of user profile panels. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| QuickMention | ported | plugins/quickMention/index.tsx | kemo | Adds a quick mention button to the message actions bar | hover_bar.rs: an @ button after the quick reactions and before Add Reaction, where you may write; inserts `<@ID> ` in the composer (shown as text: the composer draws no mention pill for typed syntax). | `quick_mention_sits_before_add_reaction`; frames qm-on, qm-click; plugins-off hover-bar |
| Quoter | ported | equicordplugins/quoter/index.tsx | Samwich, thororen, neoarz, prism | Adds the ability to create an inspirational quote image from a message. | plugin_hooks/quoter.rs, plugins/quoter.rs: "Quote" ends a message's menu (a message with text, a group of its own as `children.push` places it) and opens "Catch Them In 4K.": the quote picture drawn as the original's `createQuoteImage` (1200x600 on black, the author's avatar over the left 600x600 at 512 when loaded, else the chat's file, the grayscale pass as `saturation` with white, the black fade from x 200 to 600, the quote centred in the right half at the largest size from 42 down to 18 that fits 480 high, user mentions as @username, custom emojis as their pictures or a square, "- name" and "@username" under it, the watermark in the corner), drawn off the UI thread with tiny-skia from the glyph outlines of the app's own font; switches Grayscale, Save as GIF and Show Watermark with its text (32 characters), each stored when changed (the original's hidden settings); Export saves `<preview> - <username>.png|gif` into Downloads under a free name, Send puts it in the open channel's message box as an upload and closes. GAP: the quote is set in gg sans (regular, italic for the author) instead of the original's Google fonts at weight 300; glyphs gg sans lacks (emoji, CJK) draw its missing-glyph shape; no kerning. The watermark's default reads Made with Gravecord (the original names its own mod). | `custom_emojis_become_marks`, `file_names_follow_the_preview`, `grayscale_keeps_the_luminosity`, `the_quote_fits_and_draws_with_the_cached_font`, `emoji_sources_are_the_cdn_files`; replay by use with an injected message: no Quote row off, Quote at the menu's end on, the dialog's picture with grayscale, fade, fitted text, the mention as @username and the author rows, the switches and the watermark (cut at 32 characters) stored and restored after a restart, Send putting the GIF in the message box, Export logging it (a capture run writes nothing into Downloads, so the saved file is not seen by use) |
| ReactErrorDecoder | not applicable | plugins/reactErrorDecoder/index.ts | Cynosphere, maisy |  | decodes minified React errors; there is no React here. |  |
| ReadAllNotificationsButton | ported | plugins/readAllNotificationsButton/index.tsx | kemo, krystalskullofficial | Read all server notifications with a single button click! | plugin_hooks/read_all.rs: a Read All tile (or compact text) under the Home button; one BULK_ACK of every server's unread channels and joined threads (the app's own bulk ack). | `the_button_is_a_tile_or_compact_text`; frame ranb-on; plugins-off chat (rail) |
| RelationshipNotifier | ported | plugins/relationshipNotifier/index.ts | nick | Notifies you when a friend, group chat, or server removes you. | plugin_hooks/relationship_notifier.rs + plugin_notifications.rs: servers, group DMs, friends and incoming requests kept per account (written only on a change, at most once a second); a removal you did not make yourself (GUILD_DELETE not an outage, CHANNEL_DELETE of a group, RELATIONSHIP_REMOVE of a friend or incoming request) gives the original's notification, and at sign-in (and 5 s after turning it on) offlineRemovals tells what went while away; each kind has its switch, notices adds the notice bar's GENERIC notice with OK. The notification is the client mod's: the in-app card while focused (5 s, paused on hover, bottom right), else a desktop notification whose click opens the person's profile. GAP: the Notification Log, the desktop notification's icon. | `texts_and_names_follow_the_original`, `the_timeout_waits_while_hovered` |
| RevealAllSpoilers | ported | plugins/revealAllSpoilers/index.ts | whqwert | Reveal all spoilers in a message by Ctrl-clicking a spoiler, or in the chat with Ctrl+Shift-click | ui.rs: Ctrl-click a hidden spoiler opens every text spoiler of its message, Ctrl+Shift-click those of every message the chat holds now (later ones stay hidden). | `ctrl_reveals_the_message_and_ctrl_shift_every_loaded_message`; frames spoilers-off/on |
| ReverseImageSearch | ported | plugins/reverseImageSearch/index.tsx | V, Nuckyz | Adds ImageSearch to image context menus | menu.rs: "Search Image" at the end of the link group when a picture is right-clicked; a submenu of its seven engines and All, opened in the browser. The engine favicons (fetched from DuckDuckGo by the original) are not drawn: plugin code fetches nothing. | `image_search_opens_each_engine_with_the_encoded_address`; frame ris-on; plugins-off image-menu |
| RoleColorEverywhere | ported | plugins/roleColorEverywhere/index.tsx | King Fish, lewisakura, AutumnVN, Kyuuhachi, jamesbt365 | Adds the top role color anywhere possible | plugin_hooks/role_color_everywhere.rs: the top role colour (gradient in ENHANCED_ROLE_COLORS servers) on user mentions (with the role-mention tint behind), member list role headers, voice channel names, the reactions dialog and the poll voters dialog, each behind its setting; colorChatMessages mixes it into the text in OKLab at messageSaturation, not on a failed send. GAP: the message box has no mention pills; --text-strong/--text-muted inside a message; CustomUserColors. | `each_place_has_its_switch_and_messages_need_theirs`, `oklab_mix_matches_the_css_ends_and_middle`; frames msg-on/msg-off (mention and message colour), brc-menu (role header); plugins-off mentions, role-header |
| SearchFix | ported | equicordplugins/searchFix/index.tsx | Jaxx |  | plugin_hooks/search_fix.rs: a search page past offset 5000 is asked for in the other sort order from offset 0, as the plugin rewrites the query; the card carries its note. | `past_5000_the_order_flips_from_the_start` |
| SedEnhanced | ported | equicordplugins/sedEnhanced/index.ts | dawn, Willow, kat | Expands on Discord's rudimentary `sed` support. | plugin_hooks/sed_enhanced.rs, plugins/sed_enhanced.rs: the send path's `s/find/replace` rule (ui/send_rules.rs, module 751258) takes the original's wider pattern (separators `/|$#@!`, the closing one optional, modes `rgmisudyv`), edits the message replied to when it is yours (a reply to someone else's sends nothing) or else your last editable message; `r` (inverted by regexByDefault) makes the find a regular expression with `gmisudyv` as flags, `g` changes every match, JavaScript `$` forms expand, a pattern that does not compile sends nothing, an empty result without attachments deletes. GAP: expressions run on Rust's linear-time `regex`, without look-around or back references (such a pattern sends nothing). | `the_wider_pattern_matches_as_the_original`, `text_and_expressions_follow_the_original`, base `the_sed_rule_follows_the_pinned_pattern`, `text_replacement_is_javascripts`, `groups_expand_by_number_and_name`; replay by use: off `s|world|there|g` is sent as text, on it and `s/w(or)ld/[$1]/` (regexByDefault true) edit with nothing sent, `s/(/x/` sends nothing; regexByDefault stored and kept after a restart |
| ServerInfo | ported | plugins/serverInfo/index.tsx | V, Nuckyz, Z1xus | Allows you to view info about a server | plugin_hooks/server_info.rs: Server Info after Edit Per-server Profile in the server menu opens the dialog: icon (or acronym), name and description, the banner on the first tab, tabs Server Info / Friends / Mutual Users / Blocked Users / Ignored Users with counts once shown; the info grid (owner, created, joined, vanity, locale, verification, boosts, channels, roles); relationship lists of members (missing ones asked for once by GUILD_MEMBERS_REQUEST) sorted by sorting; mutual users with up to three server icons and +n; rows open the profile, icon and banner the viewer. The server header dropdown's privacy group ends with the row too (InfoIcon). | `acronyms_and_levels_follow_the_original`, `sorting_defaults_to_display_names`; frames si-menu, si-info, si-friends, si-mutual; plugins-off guild-menu |
| ServerListAPI | not applicable | plugins/_api/serverList.ts | kemo, Etorix | API required for plugins that modify the server list. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| ServerListIndicators | ported | plugins/serverListIndicators/index.tsx | rini, Panniku | Add online friend count or server count in the server list | plugin_hooks/server_list_indicators.rs: under the Home button an item with the friends online and/or the servers (mode), and the same as its tooltip. Pending join requests of servers not joined are not counted yet (the app keeps no UserGuildJoinRequestStore id list). | `the_item_says_what_its_mode_counts`; frame sli-on; plugins-off chat (rail) |
| Settings | not applicable | plugins/_core/settings.tsx | V, Megumin | Adds Settings UI and debug info | its settings UI is the Gravecord settings group itself; `settingsLocation` not ported (the group sits before Developer). |  |
| ShowConnections | ported | plugins/showConnections/index.tsx | TheKodeToad | Show connected accounts in user popouts and the DM sidebar | plugin_hooks/show_connections.rs: the connected accounts as platform icons (size, spacing) with their names as tooltips in the profile popout and the DM sidebar, and with showOnModal in place of the full profile's connection cards; a click opens the page or copies the name. | `spacing_and_settings_read_as_the_original`; frame sc-on; plugins-off profile-popout, voice-profile |
| ShowHiddenThings | ported | plugins/showHiddenThings/index.ts | Dolfies | Displays various hidden & moderator-only things regardless of permissions. | plugin_hooks/show_hidden_things.rs: showTimeouts drops the moderator test of the chat timeout clock (showCommunicationDisabledStyles, 549587), showInvitesPaused the Manage Server test of the rail tooltip's Invites paused line (347951 `Fi`, read only while paused), showModView makes the Mod View gate (985925) answer yes in every server, so the user menu offers Open in Mod View everywhere. The pinned pieces were ported in 1ee62c8d. GAP: the user popout's Mod View button (348434, `PRESS_MOD_VIEW`, which the original also shows on yourself) is not ported, so that part has nothing to act on; the highest-role fix is not needed here (Mod View reads the member's roles itself). | `every_switch_is_on_by_default_and_off_with_the_plugin`; replay by use with the account made a non-moderator by GUILD_UPDATE: the timeout clock, the rail's Invites paused line and the user menu's Open in Mod View, each off and on; showModView and showInvitesPaused stored false and kept after a restart |
| SilentMessageToggle | ported | plugins/silentMessageToggle/index.tsx | Nuckyz, CatNoir, Z1xus | Adds a button to the chat bar to toggle sending a silent message. | plugin_hooks/silent_message_toggle.rs: the chat bar's bell after PreviewMessage's eye (1.2 times larger, crossed out in the danger colour while off, Enable/Disable Silent Message); while on, a message that goes out gets the @silent prefix (the base's silentPrefix send turns it into SUPPRESS_NOTIFICATIONS) and a voice message the flag itself; autoDisable turns it off after one; persistState none resets it on a channel change, restarts keeps it in storage plugin-silent-message-toggle. | `the_prefix_and_settings_follow_the_original`, `auto_disable_takes_the_toggle_once` |
| SpotifyCrack | ported | plugins/spotifyCrack/index.ts | Cynosphere, Nuckyz | Free listen along, no auto-pausing in voice chat, and allows activity to continue playing when idling | plugin_hooks/spotify_crack.rs: every Spotify account reads as Premium in SPOTIFY_PROFILE_UPDATE (listen along without Premium); noSpotifyAutoPause keeps speaking in voice from pausing Spotify after 30 seconds. keepSpotifyActivityOnIdle is idle: this client does not send your Spotify activity yet. | `the_defaults_follow_the_original` |
| SpotifyShareCommands | ported | plugins/spotifyShareCommands/index.ts | katlyn | Share your current Spotify track, album or artist via slash command (/track, /album, /artist) | plugin_hooks/plugin_commands.rs: /track, /album and /artist among the built-in commands send open.spotify.com links of what your Spotify plays (album and first artist kept from the player state), after the optional message; without music Clyde says "You're not listening to any music.". GAP: a local file reads as no music. | `answers_read_as_the_original_writes_them`; frames ssc-commands, ssc-none (Clyde: not listening); plugins-off slash-list |
| SteamStatusSync | ported | equicordplugins/steamStatusSync/index.tsx | niko | Sync your status to Steam! (Online, Away, Invisible, or Offline.) | plugin_hooks/steam_status_sync.rs: a change of your status (or of game activity sharing) opens steam://friends/status/ with the Steam status chosen for it (Disabled leaves Steam alone; Invisible while game activity is hidden with goInvisibleIfActivityIsHidden); the first status seen only starts the watch, a capture run opens nothing. | `statuses_map_as_the_original` |
| StopAutoUnread | native | equicordplugins/stopAutoUnread/index.ts | sobakintech |  | the app never raises a channel to All Messages by itself: the pinned client's `maybeAutoUpgradeChannel` (called by the unreads notice hook in module 626977) is not ported (GAP: main app), so there is nothing to stop. |  |
| Streaks | ported | equicordplugins/streaks/index.tsx | Moowi, thororen | Shows a streak next to a user when you exchange DMs with them on consecutive days. | plugin_hooks/streaks.rs, plugins/streaks.rs, plugin_hooks/service_auth.rs: a flame and the day count (tooltip "N day streak") after the name of a person's messages (in a DM; elsewhere with showOutsideDMs; your own DM messages show the other person's with showOnSelf) and in their row of the direct messages list (`renderMemberListDecorator` type dm), in the tier's colour from the seven colour settings (100/60/45/30/14/7/1 days) while both of you wrote today (`didUserSendToday` on the activity dates, else the day's flags), grey otherwise. The streaks come from the service (`GET /api/streaks` with the service's token, once per account at the start and after signing in); a DM message (`MESSAGE_CREATE`, not a bot's) is reported (`POST /api/streaks/{recipient}` with the sender and this machine's time zone) until both sides are in today or when the service has another time zone for you. The card's account component: "Log In to Streaks API" opens the client's own OAuth2 consent modal for the service's application (`identify`, its redirect), whose code is traded at `AUTHORIZE_URL?code=` for `access_token`, kept per account in the system credential store (never storage.json, a backup or a log; the old backup's vc-streaks-auth is not read); "Log Out of Streaks API" forgets it. A 401 forgets the token with "Streaks authorization expired. Reauthorize in the Streaks plugin settings.". GAP: `backfillRecentActivity` (today's messages of each streak DM read back at the start and reported) and `reauthorize` (a silent grant renewing a refused token) are left out, signing in stays the user's own act; `migrate` has nothing to move here; a day in another person's time zone is taken as this machine's date or UTC's (the app has no time zone database). | plugins: `streak_days_follow_the_activity_dates`, `streak_messages_report_until_the_day_is_complete`; replay by use with capture-only stand-ins for the service and injected DM messages: no badge off, the card's Log In to Streaks API, the 31-day badge in the DM list in the gold tier's colour and grey while your side is not in today, goldColor and showOnSelf kept after a restart, the badge on DM messages, a 401 forgetting the token with the expiry toast, your own DM message reported to the service. Not by use: the consent modal for the service's application and the token trade (a capture build never posts a grant), the service's real answers. |
| StreamerModeOnStream | not applicable | (not in the 2026-11-14 checkout) |  |  | no longer in the Equicord checkout of 2026-11-14 (added in 9e0aa4b2, since dropped). |  |
| StreamingCodecDisabler | ported | equicordplugins/streamingCodecDisabler/index.ts | davidkra230 | Disable video codecs of your choice for streaming and cameras. | plugin_hooks/streaming_codec_disabler.rs + dc-voice signal.rs: disableH264Codec puts H264 into a voice connection's codec list (ops 1 and 14) with encode false, as filterCodecs does; the other four codecs are not offered by this client. | `only_the_switch_takes_h264_out` |
| Summaries | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in 452241cf: "Discord killed this feature". |  |
| SuperReactionTweaks | ported | plugins/superReactionTweaks/index.ts | Fiery, ant0n | Customize the limit of Super Reactions playing at once, and super react by default | plugin_hooks/super_reaction_tweaks.rs: superReactByDefault opens the reaction picker with its Super Reactions toggle on, for an account with real Nitro (not the plugins' override). The two playing-limit settings are idle (no super reaction effects play in the app yet). | `super_reactions_start_on_only_with_the_switch`; plugins-off reactions |
| SupportHelper | not applicable | plugins/_core/supportHelper.tsx | V | Helps us provide support to you | support-channel helper of the mod. |  |
| TenorGifSearch | ported | plugins/gifProviderSwitcher/index.tsx | Lunascape, V | Allows you to use Tenor or Giphy GIF search instead of Klipy | plugin_hooks/gif_provider_switcher.rs + plugins/gif_provider.rs (now GifProviderSwitcher upstream): the GIF picker's category tiles, trending results, searches and shares go to Tenor or Giphy (provider; Klipy keeps Discord's), their answers turned into Discord's shapes off the UI thread (Request::GifProvider, paged to the picker's 50); the search field reads Search Tenor and each result tile has its source's badge (in the pinned client's primary badge colours: the client mod's --badge-background-brand is not a token of this Discord build). GAP: the provider choice beside the search field and several providers at once (provider is set in the plugin settings), search suggestions and the /tenor command (the app has neither). | `the_provider_and_badges_follow_the_original`, `answers_take_discord_shapes` |
| ThemeAttributes | not applicable | plugins/themeAttributes/index.ts | V, BoardTM | Adds data attributes to various elements for theming purposes | adds DOM attributes for CSS themes; there is no DOM or CSS here. |  |
| TimeBarAllActivities | not applicable | (not in the 2026-11-14 checkout) |  |  | removed from Equicord in bcfef05a: "now a stock feature". |  |
| Translate+ | ported | equicordplugins/translatePlus/index.tsx | V, Prince527 | Vencord's translate plugin but with support for artistic languages! | plugin_hooks/translate_plus.rs + plugins/translate_plus.rs: Translate after Copy Text in a message's menu (icon before and after the label) and a hover bar button, for a message with text; Toki Pona (isTokiPona's word share), sitelen pona glyphs (read back with the pinned sitelen-pona dictionary when sitelen is on) and Shavian (the pinned shavian dictionary, one punctuation mark off each end) as the original detects them, the Toki Pona translator for the first, Google Translate (gtx) to target for the rest and for a non-English target; the translation is drawn last under the message as icon, markdown text and (translated from <language> - Dismiss) in muted italic; a failed Google call shows the original's notice, a failed Toki Pona call nothing. | `languages_are_found_as_the_original_finds_them`, `dictionaries_apply_as_in_the_original`, `nothing_is_offered_while_off` |
| TypingIndicator | ported | plugins/typingIndicator/index.tsx | Nuckyz, fawn, Sqaaakoi | Adds an indicator if someone is typing on a channel. | plugin_hooks/typing_indicator.rs: by a channel's name, up to three 16px avatars and the dots of who is typing, the chat's typing line as the tooltip. Not ported: thread rows (the original also patches the thread spine), and TypingTweaks' several-users line (TypingTweaks is not built yet). | `the_indicator_leaves_out_who_its_settings_leave_out`; frames ti-on/ti-off; plugins-off channel-typing |
| TypingTweaks | ported | plugins/typingTweaks/index.tsx | zt, sadan, MrDiamond | Show avatars and role colours in the typing indicator | plugin_hooks/typing_tweaks.rs: in the typing line every bold name is the person, with a 16px avatar (showAvatars), the role colour (showRoleColors) and a click to the full profile; over three people the alternative line (alternativeFormatting, with the original's count); amITyping keeps you in the list; blocked and ignored people are left out as useTypingUsers does. | `bold_runs_become_people_and_many_use_the_alternative_line`; frames tt-on/tt-off; plugins-off typing |
| UnlimitedAccounts | ported | equicordplugins/unlimitedAccounts/index.ts | thororen | Increases the amount of accounts you can add. | account_switcher.rs: `maxAccounts` (0 = no limit) for the list and the Add button. | `unlimited_accounts_lifts_the_five_account_limit`; frames ua-off/ua-on; plugins-off accounts |
| UnlockedAvatarZoom | ported | plugins/unlockedAvatarZoom/index.ts | nakoyasha | Allows you to zoom in further in the image crop tool when changing your avatar | plugin_hooks/unlocked_avatar_zoom.rs: the image crop tool's zoom slider (every picture it edits, as the patched maxValue of module 142630) reaches zoomMultiplier instead of 2; the slider, the arrow keys and the clamp follow it. | `the_slider_reaches_the_multiplier` |
| UserAreaAPI | not applicable | equicordplugins/_api/userArea.ts | prism | API to add buttons to the user area panel. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| UserMessagesPronouns | ported | plugins/userMessagesPronouns/index.ts | Tyman, TheKodeToad, V, Elvyra | Adds pronouns to chat user messages | plugin_hooks/message_pronouns.rs: after a message's time, '• pronouns' in the time's style with a Pronouns tooltip, server profile pronouns first, from profiles already loaded (nothing fetched), lowercased unless Capitalized; not for bots, system or AutoMod messages, nor yourself without showSelf. Not 1:1: its compact-mode place is not drawn, the app has no compact message display. | `server_pronouns_first_then_the_accounts_formatted`; frame ump-on; plugins-off chat |
| UserPFP | ported | equicordplugins/userpfp/index.tsx | Nexpid, thororen, soap phia, sketchmyname | Allows you to set local static or animated avatars for yourself and other users | plugin_hooks/userpfp.rs: the UserPFP list (databaseSource, fetched while on, hidden as in a release build) and the avatars you set with Set Avatar in a person's menu (stored locally, the Custom Avatar dialog with Original/Local previews, the PNG/GIF URL field, a PNG/JPEG dropped or chosen as a data URL, Delete and Save) replace avatars wherever they are drawn, unless preferNitro and the avatar is animated; UserPFP-hosted pictures are asked for still and GIFs play where avatars animate; overrideServerAvatars puts the custom (else the person's own) avatar over server avatars; the card has the local-only note and the Join UserPFP Server and Support UserPFP here buttons. GAP: the Allow Host notice (no content security policy here). | `userpfp_pictures_are_asked_for_still` |
| UserSettingsAPI | not applicable | plugins/_api/userSettings.ts | Nuckyz | Patches Discord's UserSettings to expose their group and name. | client-mod plumbing (an API for other plugins), nothing to port. |  |
| USRBG | ported | plugins/usrbg/index.tsx | AutumnVN, katlyn, pylix, TheKodeToad | Displays user banners from USRBG, allowing anyone to get a banner without Nitro | plugin_hooks/usrbg.rs: the USRBG list is fetched once while the plugin is on; a listed person's profiles show that banner (in place of their own unless nitroFirst) and, with voiceBackground, their voice tile without video shows it as a cover background; the card has the Get your own USRBG banner button. | `banners_follow_the_list_and_nitro_first` |
| ValidReply | ported | plugins/validReply/index.ts | newwares |  | plugin_hooks/valid_reply.rs: the pointer entering a reply's "Message could not be loaded" bar (448368, ported in 1ee62c8d) fetches GET /channels/<c>/messages?limit=1&around=<id> once at a time; the first message of the answer is the reply's message and the bar shows it, another one means it is gone and the bar reads "Original message was deleted"; a failed fetch changes nothing. The fetched message is kept for the bar only. | `the_first_message_of_the_answer_decides`; replay by use: two not-loaded reply bars; after a restart with the plugin kept on, hovering loads the real message and the unknown id reads deleted; with the plugin off nothing changes |
| ValidUser | ported | plugins/validUser/index.tsx | V, Dolfies | Fix mentions for unknown users showing up as '@unknown-user' (hover over a mention to fix it) | plugin_hooks/valid_user.rs: the pointer on an @unknown-user mention queues GET /users/<id> (newest first, 300 ms apart, never twice) and merges the user, so the mention shows the name. GAP: the badges the original deduces for a profile it cannot fetch. | `keys_carry_the_user`; frame vu-after (hover logs the GET, `plugin demo-user` answer shows @Discord); plugins-off mentions |
| VCSupport | not applicable | (not in the 2026-11-14 checkout) |  |  | Equicord support-server helper. |  |
| ViewIcons | ported | plugins/viewIcons/index.tsx | V, TheKodeToad, Nuckyz, verticalsync. | Makes avatars and banners in user profiles clickable, adds View Icon/Banner/Avatar Decoration entries in the user, server and group channel context menu. | plugin_hooks/view_icons.rs: View Avatar / View Server Avatar / View Avatar Decoration as a group before the user menu's last one, View Icon / View Banner in the server menu, View Icon in a group DM's menu, each opening the picture viewer (no sender or Forward) at imgSize in format (animated stays webp, client assets png), Open in Browser and Save at size=4096. GAP: the clickable profile avatars, banners and DM header icons. | `addresses_follow_open_image`, `settings_default_to_webp_at_1024`, `the_group_goes_before_the_last_one`; frames vi-menu (View Avatar group before Open in Mod View), vi-guild (no icon, no rows); plugins-off user-menu, channel-menu |
| VoiceDownload | ported | plugins/voiceDownload/index.tsx | puv | Adds a download to voice messages. (Opens a new browser tab) | voice_message.rs: a download arrow after a voice message's volume that opens the file in the browser (the original's desktop behaviour). | frames vd-on/vd-off/vd-pair; plugins-off chat (the voice message is in view) |
| VoiceMessages | ported | plugins/voiceMessages/index.tsx | V, Vap0r1ze, Nickyux | Allows you to send voice messages like on mobile. To do so, right click the upload button and click Send Voice Message | plugin_hooks/voice_messages.rs: the + menu ends with Send Voice Message (Send Audio File as Voice Message beside the client's own Record Voice Message row; in a server with Send Messages and Send Voice Messages); Record Voice Message records from the microphone with the plugin's echoCancellation and noiseSuppression (Ogg Opus) or takes a chosen or dropped audio file, previews it in the voice message player (the plugin's RECORDING / ---- pill otherwise), decodes it off the UI thread for the plugin's own waveform and length, warns when it is not Ogg Opus, and sends it as a voice message with the pending reply and SilentMessageToggle's flag. GAP: the sending toast's clock icon; the warning's link drawn as text. | `the_waveform_follows_generate_waveform` |
| VoiceMessageTranscriber | ported | equicordplugins/voiceMessageTranscriber.desktop/index.tsx | sunnie, _.tt | On-device transcriptions for voice messages powered by Whisper | plugin_hooks/voice_message_transcriber.rs, plugins/voice_message_transcriber.rs: a Transcribe Voice Message button after a voice message's controls. Without embed it opens Transcription Options (Audio Language: Auto Detect or one of Whisper's 99 languages, with a search box; Action: Transcribe or Translate to English; Start), then Voice Message Transcription (or Translation): Downloading Audio..., Processing Audio..., Loading Model..., Transcribing..., the text as it grows, Show/Hide Timestamps (`[mm:ss - mm:ss]` per chunk) and Copy Text, or Transcription Failed with the reason and Retry. With embed the button opens a box under the player instead (maintainHorizontal keeps it to the player's width): the status dot and title, the timestamps, copy and close buttons, Retry. The audio is the player's own decoded file (loaded if it was not), brought to 16 kHz mono with a windowed-sinc low-pass off the UI thread, and handed to the transcription engine off the UI thread; legacy model names read as their new ones (`migrateLegacyModel`). The card shows the chosen model and its download size and \"Delete all cached files (N MB)\" for the model folder. GAP: the app has no on-device speech model runner, so every transcription ends in Transcription Failed (\"No on-device speech model runner is built into this app yet\"); what remains is a Whisper runner behind the `Engine` trait: the encoder and decoder ONNX graphs on a runtime the app can carry (tract 0.21 is already in the tree for DeepFilterNet but is not proven to load Whisper), the 80-bin log-mel features, the tokenizer's byte-level decoding, greedy decoding with timestamp tokens and language detection, the compression-ratio retry, and the model files downloaded on demand by a settings button; selectedModel, useGpu and quantized wait for it. | plugins: `transcripts_read_with_and_without_timestamps`, `audio_is_brought_to_sixteen_kilohertz` (a 440 Hz tone keeps its level, 12 kHz is removed, one second stays one second); replay by use on a synthetic voice message: no button off, the button and Transcription Options on, the language search, Start running the real path to Transcription Failed with the missing-runner reason and Retry, a stand-in engine's transcript with Show Timestamps and Copy Text, embed kept after a restart and the embedded box. Not by use: a real transcription (no runner), Delete all cached files with files in the folder, the timestamps and copy buttons' clicks. |
| VoiceStats | ported | equicordplugins/voiceStats/index.tsx | Moowi | Shows how long you've spent in voice with each user in their profile | plugin_hooks/voice_stats.rs: seconds with each person in your voice channel, saved every 30 s; "Voice Time" after Member Since in the DM sidebar and the full profile. An Equicord backup brings its totals (`VoiceStats_totals`, the one data store key read). | `plugin_hooks::voice_stats::tests` (5), backup import test; frames vs-dm-on/off, vs-full-on |
| VolumeBooster | ported | plugins/volumeBooster/index.ts | Nuckyz, sadan | Allows you to set the user and stream volume above the default maximum | User Volume (context menu, call tile menu, call tray) and Stream Volume sliders to their top x `multiplier`; the voice engine takes the higher gain. The app syncs no volumes to the account, so the original's 200% cap on the sync has nothing to cap. | `volume_booster_raises_the_slider_top_by_its_multiplier`; frames vb-off/vb-on; plugins-off user-volume |
| WebContextMenus | not applicable | plugins/webContextMenus.web/index.ts | V | Re-adds context menus missing in the web version of Discord: Links & Images (Copy/Open Link/Image), Text Area (Copy, Cut, Paste, SpellCheck) | web build only (the desktop app has these menus). |  |
| WebKeybinds | not applicable | plugins/webKeybinds.web/index.ts | V, Davri | Re-adds keybinds missing in the web version of Discord. Only works fully on Vesktop/Equibop/Legcord, not inside your browser | web build only. |  |
| WebScreenShareFixes | not applicable | plugins/webScreenShareFixes.web/index.ts | kaitlyn, ThaUnknown_ | Removes 2500kbps bitrate cap on chromium and vesktop clients, enables stereo stream audio with a higher bitrate, raises the start bitrate of streams, uses hardware H264 encoding, fixes CPU usage growing endlessly while screensharing and prevents local audio playback during thumbnail generation. | web build only (Chromium bitrate cap). |  |
| WhoReacted | ported | plugins/whoReacted/index.tsx | V, Kanna, newwares, paige | Renders the avatars of users who reacted to a message | plugin_hooks/who_reacted.rs: after each reaction's count up to five avatars at 90% (four and +N past five), from GET reactions?limit=100&type=0 queued one per 250 ms newest first and merged into the users; nothing on a message with over ten reactions; clickableAvatars opens the profile popout instead of reacting. Super reactions (type 1) are not fetched: the app draws no burst pills. | `five_at_most_with_the_rest_counted`; frame wr-on (demo-reactors); plugins-off reactions, chat |
| YoutubeAdblock | not applicable | (not in the 2026-11-14 checkout) |  |  | needs an ad filter inside the YouTube web view of embeds; deferred with the web host. |  |
| ZipPreview | ported | equicordplugins/zipPreview/index.tsx | justjxke | Previews ZIP contents inside file attachments. | plugin_hooks/zip_preview.rs + plugins/zip_preview.rs: a .zip file attachment gets the chevron row under its name; opening it asks the native question for a Discord attachment (Cancel / Preview ZIP), fetches at most 50 MB off the UI thread, reads it as fflate's unzipSync (stored and deflated entries, folders dropped, sorted, 1000 at most) and lists it with the folder path as links; a text or picture file of 10 MB at most opens in the 680 wide dialog (code block with Copy and Download, or the picture with Download); the states and errors are the original's. GAP: the 180 ms open and close animation. | `an_archive_reads_as_unzip_sync_does`, `helpers_follow_the_original` |
| AddAttachments | ported | plugins/addAttachments/index.tsx | Lumap | Allows you to add new attachments while editing messages | plugins/add_attachments.rs + plugin_hooks/add_attachments.rs + net.rs + ui/hover_bar.rs + ui/menu.rs + ui.rs: adds a toolbar, message menu, and edit-box attach button to upload and append files to your own edited messages. | `plugins::add_attachments::tests` (2) |
| AdvancedPermissions | native | equicordplugins/advancedPermissions/index.tsx | bastih18 | Show advanced permissions card by default. | the channel permission editor (`app/src/ui/channel_settings.rs`) and role permission editor (`app/src/ui/server_role_editor.rs`) always show the full permission grid directly with no collapsed simplified permissions card (`PrivateChannelSettingCard` / `collapsedByDefault`). |  |
| AlwaysExpandProfiles | ported | equicordplugins/alwaysExpandProfiles/index.ts | thororen | Always expands profile popouts to the full modal | profile.rs: whatever opens a profile popout (a name, an avatar, a member row) opens the full profile instead, as the patched popout calls its `openUserProfileModal` at once; your own opens the profile editor where the full profile would. | `switch_only_plugins_follow_their_switch_and_the_master`; frame aep-on (a profile popout opens the full profile) |
| AlwaysExpandRoles | native | plugins/alwaysExpandRoles/index.ts | Chloe | Always expands the role list in profile popouts | profile popouts and modals (`profile_other.rs`, `full_profile.rs`) already display all member role chips without a collapse toggle or chevron (GAP: main app), so there is no collapsed role list to expand; if role collapsing is added later, `hideArrow` needs its hook there. |  |
| Animalese | ported | equicordplugins/animalese/index.ts | ryanamay, Mocha | Plays animal crossing animalese for every message sent (they yap a lot) | plugins/animalese.rs + plugin_hooks/animalese.rs + sounds.rs + ui.rs: synthesizes Animal Crossing style speech babble from incoming messages (`volume`, `speed`, `pitch`, `messageLengthLimit`, `processOwnMessages`, `soundQuality`). | `plugins::animalese::tests` (2), `plugin_hooks::animalese::tests` (1) |
| AtSomeone | ported | equicordplugins/atSomeone/index.ts | Joona | Mention someone randomly | crates/dc-state/autocomplete.rs + plugins/at_someone.rs + plugin_hooks/at_someone.rs: adds `@someone` to composer autocomplete (`Global::Someone`) and replaces standalone `@someone` tokens on send with `<@id>` picked from viewable channel or DM participants. | `replaces_standalone_tokens_only`, `empty_candidates_leaves_message_unchanged`, `off_state_disables_at_someone`, `dc-state` `game_and_time_rows_follow_the_query_and_the_setting` |
| AutoDNDWhilePlaying | ported | plugins/autoDndWhilePlaying.discordDesktop/index.ts | thororen | Automatically updates your online status (online, idle, dnd) when launching games | plugin_hooks/auto_dnd_while_playing.rs, running_games.rs: when the running games change (`RUNNING_GAMES_CHANGE`), with a game running and a status that is neither `statusToSet` nor Invisible the status is kept and `statusToSet` written to the account; with none running the kept status comes back. A status you change meanwhile is not overwritten (`handleUserSettingsChange`). | `the_status_follows_the_games_and_comes_back` |
| AutoJumpToMessage | ported | equicordplugins/autoJumpToMessage/index.ts | k304 | Automatically opens the channel from new messages. | plugin_hooks/auto_jump_to_message.rs + notifications.rs: opens the channel from desktop notifications on unmuted channels when `onlyWhenUnfocused` allows. | `plugin_hooks::auto_jump_to_message::tests` (1) |
| AutoZipper | ported | equicordplugins/autoZipper/index.ts | Snowy | Automatically zips specified file types and folders before uploading to Discord | plugins/auto_zipper.rs + plugin_hooks/auto_zipper.rs + upload_area.rs + uploads.rs: packs files matching `extensions` and dropped folders into temporary store-only `.zip` archives using `plugins::zip::stored`. | `parses_extensions_and_matches_filenames`, `zips_targeted_files_and_folders_using_store_zip`, hooks `off_state_leaves_paths_untouched_and_reads_extensions` |
| BannersEverywhere | ported | equicordplugins/bannersEverywhere/index.tsx | lillith <3, AutumnVN | Displays banners in the member list  | plugins/banners_everywhere.rs + plugin_hooks/banners_everywhere.rs + ui.rs + home.rs: draws cached profile or USRBG banners behind member list and DM rows, stripping animated extensions when `animate` is false and respecting `preferNameplate`. | `plugins::banners_everywhere::tests` (1), `plugin_hooks::banners_everywhere::tests` (1) |
| BetterBackreading | ported | equicordplugins/betterBackreading/index.tsx | Etorix | Improve backreading with earlier message loading and less rubberbanding. | plugins/better_backreading.rs + plugin_hooks/better_backreading.rs + jump.rs + unread.rs + message_window.rs: configures `messageLoadBuffer` for edge history fetching, `imageScrollMargin` for preloading cached edge attachment images, custom `messageCount` / `useDiscordMessageCount` fetch & window truncation bounds, per-account saved channel scroll position & oldest-unread opening (`channelOpenScrollMode`, `maximumLastReadAge`), earlier Jump To Present bar (`showJumpToPresentSooner`, scrolling to bottom without replacing loaded messages), `addChatbarButton` opening-position radio menu, and `Clear Saved History` on the plugin card. | `plugins::better_backreading::tests` (3), `plugin_hooks::better_backreading::tests` (1), `ui::jump::tests` (issue #14 anchors intact), before/after replay pixel diff (plugins off) |
| BetterBanReasons | ported | equicordplugins/betterBanReasons/index.tsx | Inbestigator, yonn2222 | Create custom reasons to use in the Discord ban modal, and/or show a text input by default instead of the options. | plugins/better_ban_reasons.rs + plugin_hooks/better_ban_reasons.rs + member_actions.rs: adds custom ban `reasons` presets, per-reason history deletion defaults, and `isTextInputDefault` in the ban dialog. | `plugins::better_ban_reasons::tests` (1), `plugin_hooks::better_ban_reasons::tests` (1) |
| BetterGifPicker | ported | plugins/betterGifPicker/index.ts | Samwich | Makes the gif picker open the favorite category by default | gifs.rs: opening the GIF picker shows Favorites (`state={resultType:"Favorites"}`) instead of the categories; a search typed before stays. | `switch_only_plugins_follow_their_switch_and_the_master`; frames bgp-off/bgp-on |
| BetterImageEditor | ported | equicordplugins/betterImageEditor/index.tsx | heart_menace | Keeps a shelf of your pictures in the avatar and banner editor, and remembers how you cropped each one. | plugins/better_image_editor.rs + plugin_hooks/better_image_editor.rs + ui/image_crop.rs + ui/profile_editor.rs + ui/paste.rs + ui/uploads.rs + ui.rs: persistent local picture library with SHA-256 deduplication and PNG thumbnails, recent/pinned/cropped shelf inside image select & crop dialogs, remembered crop/zoom/rotation framing (`rememberCrop`), cropped-copy saving (`saveCropped`, `askBeforeSavingCropped`), applied history tracking, and v2 JSON export/import. | `plugins::better_image_editor::tests` (1), `plugin_hooks::better_image_editor::tests` (1) |
| BetterInvites | ported | equicordplugins/betterInvites/index.tsx | i am me, thororen | See invites expiration date, view inviter profile and preview servers before joining by clicking the name | plugin_hooks/better_invites.rs + invite_embed.rs: shows invite expiration tooltips (`expires_at`), clickable inviter profile avatars & subtitles (`inviter`), and discoverable guild previews on server name click. | `off_state_disables_better_invites_and_formats_expiry` |
| BetterMutualServers | ported | equicordplugins/betterMutualServers/index.tsx | Z1xus | Shows roles and join dates in the Mutual Servers list. | plugin_hooks/better_mutual_servers.rs + full_profile.rs + dm_profile.rs: displays member join dates and up to two sorted role chips (with a `+N` hidden roles tooltip) inside profile and DM sidebar mutual server rows. | `off_state_and_role_limits_follow_better_mutual_servers` |
| BetterPollDetails | ported | equicordplugins/betterPollDetails/index.ts | lethied | Shows poll percentages and vote counts before voting or expiration without disabling the ability to vote | poll.rs: the model returns `canShowVoteCounts:true` after `canTapAnswers` is worked out, so an open poll shows its counts, percentages and bars before you vote while its radio buttons or checkboxes still take a vote; the Show results link (`tertiaryAction`) is gone. | `an_open_poll_before_voting_takes_clicks`; frames bpd-off/bpd-on |
| BetterSearch | ported | plugins/betterSearch/index.ts | theo | Allows you to use channel message search options that aren't normally available | plugin_hooks/better_search.rs, search.rs: the search bar takes `includeNsfw:`, `mentionEveryone:` (true or false), `repliedToMessageId:`, `repliedToUserId:`, `mentionsRoleId:`, `commandId:` (17 to 20 digits), `embedType:`, `embedProvider:`, `commandName:` (a word) and `slop:` (0 to 100), keys without regard to case, sent as the snake-case query parameter (`include_nsfw=true`); an answer that does not match stays in the searched text. The keys join the Filters list without icon or label, as the original adds them. | `filters_read_their_answers_and_name_their_query_keys` |
| BetterSessions | ported | plugins/betterSessions/index.tsx | amia | Enhances the sessions (devices) menu. Allows you to view exact timestamps, give each session a custom name, and receive notifications about new sessions. | plugins/better_sessions.rs + plugin_hooks/better_sessions.rs + settings/account_panels.rs + running_games.rs + ui.rs: adds custom session naming, NEW login badges, OS tinting, RFC3339 hover tooltips, and periodic background login alerts (`backgroundCheck`, `checkInterval`). | `plugins::better_sessions::tests` (2), `plugin_hooks::better_sessions::tests` (1) |
| BlockKeywords | ported | equicordplugins/blockKeywords/index.tsx | catcraft, secp192k1 | Blocks messages containing specific user-defined keywords, as if the user sending them was blocked. | plugin_hooks/block_keywords.rs: a message whose text, or an embed's title or description, matches `blockedWords` (split at commas outside `[...]` and `{n,m}`; whole words, or regular expressions with `useRegex`; `caseSensitive`) folds into the blocked messages row as if its author were blocked; with `ignoreBlockedMessages` a new matching message is dropped before the stores take it (no unread, no notification). With NoBlockedMessages such messages are suppressed too. A pattern the regex engine here refuses (look-around, back-references) matches nothing, and `\b` also counts Unicode letters. | `patterns_split_at_commas_outside_classes_and_quantifiers`, `words_match_whole_and_regexes_as_written`; frames 80-off/81-on (with NoBlockedMessages) |
| BlockKrisp | not applicable | equicordplugins/blockKrisp/index.ts | D3SOX | Prevent Krisp from loading | Stops the Krisp noise module from loading (privacy); gravecord has no Krisp module at all, the "Krisp" choice in voice settings is local DeepFilterNet, so there is nothing to block. |  |
| BlurNSFW | ported | plugins/blurNsfw/index.ts | V | Blur attachments in NSFW channels until hovered | plugin_hooks/blur_nsfw.rs + ui.rs + embed.rs: blurs attachments, videos, inline media embeds, and rich embed thumbnails in NSFW channels (or all channels with `blurAllChannels`) by `blurAmount` px until hovered, skipping `ignoredChannels`. | `off_state_and_channel_filters_behave_as_expected` |
| BypassPinPrompt | ported | equicordplugins/bypassPinPrompt/index.ts | thororen | Bypass the pin prompt when using the pin functions | actions.rs, pins.rs: Pin and Unpin from the message menu and the hover bar, and the pins popout's unpin, act without the question, as the three patched modules do. | `switch_only_plugins_follow_their_switch_and_the_master`; frames pin-off (Pin Message asks) / pin-on (it does not) |
| ChannelBadges | ported | equicordplugins/channelBadges/index.tsx | creations, thororen | Adds badges to channels based on their type | plugins/channel_badges.rs + plugin_hooks/channel_badges.rs + ui.rs + threads.rs: draws colored channel-type badges in sidebar channel rows and thread rows (including NSFW, locked, and rules badges) with configurable per-type colors and visibility switches. | `plugins::channel_badges::tests` (2), `plugin_hooks::channel_badges::tests` (1) |
| ChannelTabs | ported | equicordplugins/channelTabs/index.tsx | sunnie, TheKodeToad, keifufu, Nickyux, DiabeloDEV, justjxke, Key | Group your commonly visited channels in tabs, like a browser | plugins/channel_tabs.rs + plugin_hooks/channel_tabs.rs + ui/context_menu.rs + ui/settings/voice/extra.rs + ui/keyboard/focus.rs: browser-style top or bottom channel tab strip and bookmark bar with persisted tabs, folders, unread dots, keyboard shortcuts, and context menus. | `plugins::channel_tabs::tests` (2), `plugin_hooks::channel_tabs::tests` (1) |
| CharacterCounter | ported | plugins/characterCounter/index.tsx | thororen, creations | Adds a character counter to the chat input | plugin_hooks/character_counter.rs: `count/max` (UTF-16 units, the account's limit) at the bottom right of the message box while it holds text, 12px, 4px from the bottom and 11px from the right, `selected/` in `--brand-500` before it while text is selected; `colorEffects` colours it `--text-muted`, `--yellow-330`, `--orange-330` or `--red-360` at 50, 75 and 90% of the limit (else `--primary-330`). Waiting: the second patch, which removes the Nitro message-length upsell, belongs to the Nitro surfaces another branch is changing. | `the_colour_follows_the_share_of_the_limit`; frames cc-off/cc-on |
| CleanChannelName | ported | equicordplugins/cleanChannelName/index.tsx | AutumnVN | Remove emoji and decoration from channel names. Reverts to the original while you're editing the channel. | plugins/clean_channel_name.rs + plugin_hooks/clean_channel_name.rs + ui.rs + context_menu.rs: strips emojis, small caps, and decorative separators from channel names (preserving unedited names when in `ignoredChannels` or open in channel settings) with a "Keep Original Name" channel context menu toggle. | `cleans_emojis_pipes_and_small_caps_like_original`, `toggles_ignored_channels_csv_cleanly`, hooks `off_state_ignored_and_editing_preserve_original_channel_name` |
| CleanerChannelGroups | ported | equicordplugins/cleanerChannelGroups/index.ts | justjxke | Hides all channels in collapsed categories, even if they have unread messages. | ui.rs + plugin_hooks.rs: hides all child channels of collapsed categories even when they have unread activity. | `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled` |
| ClickableRoles | ported | equicordplugins/clickableRoles/index.tsx | prism | Click on roles in user profiles and the member list to see which members have them. | plugin_hooks/clickable_roles.rs + profile_other.rs + ui.rs: clicking role pills in profile popouts or role headers in the member list opens the role members popout. | `plugin_hooks::clickable_roles::tests` (1) |
| ClientSideBlock | ported | equicordplugins/clientSideBlock/index.tsx | Samwich, KamiRu | Allows you to locally hide almost all content from any user | plugin_hooks/client_side_block.rs + ui.rs + voice.rs + context_menu.rs: hides messages, replies (`blockedReplyDisplay`), member list rows and empty roles (`hideEmptyRoles`), and voice channels/participants (`hideVc`) for `usersToBlock` and optionally Discord-blocked users (`hideBlockedUsers`), respecting `guildBlackList`/`guildWhiteList` with a Block/Unblock Locally context menu toggle. | `off_state_and_guild_filters_follow_client_side_block` |
| ClientTheme | ported | plugins/clientTheme/index.tsx | Nuckyz | Recreation of the old client theme experiment. Add a color to your Discord client theme | plugins/client_theme.rs + plugin_hooks/client_theme.rs + ui.rs: applies hex `color` surface and text tinting across theme tokens when native Client Themes preview is inactive, with luminance contrast warnings, preset swatches, and a Reset Color action. | `plugins::client_theme::tests` (1), `plugin_hooks::client_theme::tests` (1) |
| CollapsibleUI | ported | equicordplugins/collapsibleUi/index.tsx | Benjii | Native collapsible channel, member, chat button, and user area surfaces. | plugins/collapsible_ui.rs + plugin_hooks/collapsible_ui.rs + ui/settings/voice/extra.rs + ui.rs: adds header collapse buttons for server rail, channel list, members list, chat buttons, titlebar, header, and user panel with draggable detached user area. | `plugins::collapsible_ui::tests` (1), `plugin_hooks::collapsible_ui::tests` (1) |
| CommandPalette | ported | equicordplugins/commandPalette/index.tsx | justjxke | Raycast style command palette for running actions anywhere in Discord | plugins/command_palette.rs + plugin_hooks/command_palette.rs + ui.rs: configurable hotkey palette (`hotkey`, `closeAfterExecute`) searching navigation, settings pages, plugin toggles, status/audio actions, and pinned/recent commands. | `combo_formatting_and_capture`, `scoring_ranks_exact_prefixes_highest`, hooks `off_state_disables_palette_and_setting` |
| ConsoleJanitor | not applicable | plugins/consoleJanitor/index.tsx | Nuckyz, sadan | Disables annoying console messages/errors | Silences Discord's console loggers and the Spotify logger that leaks a token into the devtools console; gravecord has no devtools console or JS loggers. |  |
| ConsoleShortcuts | not applicable | plugins/consoleShortcuts/index.ts | V | Adds shorter Aliases for many things on the window. Run `shortcutList` for a list. | Adds short aliases on window for the devtools console (webpack finders and stores); a dev tool for the mod, gravecord has no JS window or console. |  |
| ContentWarning | ported | equicordplugins/contentWarning/index.tsx | camila314 | Allows you to specify certain trigger words that will be blurred by default. Hovering/Clicking on the blurred content will reveal it. | plugins/content_warning.rs + plugin_hooks/content_warning.rs + ui.rs: blurs message content matching `flagged` trigger words until hovered or clicked (`onClick`). | `extracts_and_matches_trigger_words`, `off_state_and_words_follow_settings` |
| CopyEmojiMarkdown | ported | plugins/copyEmojiMarkdown/index.tsx | Happy enderman, Vishnya | Allows you to copy emojis as formatted string (<:blobcatcozy:1026533070955872337>) | context_menu.rs, plugin_hooks.rs: "Copy Emoji Markdown" (the copy glyph before it) at the end of the expression picker's menu for a server emoji copies `<:name:id>` (`<a:...>` when animated, a `~N` suffix dropped) with the toast "Success! Copied emoji markdown.". `copyUnicode` is read, but as in the original the menu only shows for emojis with an id, so it never applies. | `copy_user_urls_and_quick_mention_write_what_the_originals_write` |
| CopyFileContents | ported | plugins/copyFileContents/index.tsx | Obsidian, Nuckyz | Adds a button to text file attachments to copy their contents | plugin_hooks/copy_file_contents.rs + files.rs + file_actions.rs: adds a Copy File Contents button to plaintext attachment cards and the expanded file preview dialog. | `off_state_and_tooltips_follow_copy_file_contents` |
| CopyProfileColors | ported | equicordplugins/copyProfileColors/index.tsx | Crxa, Cortex, gir0fa | A plugin to copy people's profile gradient colors to clipboard. | plugin_hooks/copy_profile_colors.rs + context_menu.rs: adds "Copy Profile Colors" and "Copy Server Profile Colors" user context menu entries that copy formatted primary and secondary hex colors. | `off_state_and_hex_color_formatting_match_original` |
| CopyStatusUrls | ported | equicordplugins/copyStatusUrls/index.ts | sadan | Copy the users status url when you right-click it | plugin_hooks/copy_status_urls.rs + live_activity.rs: right-clicking a presence activity button copies its `button_urls[index]` link. | `off_state_disables_copy_status_urls` |
| CopyUserMention | ported | equicordplugins/copyUserMention/index.tsx | Cortex, castdrian | Adds a button to copy user's mention on the user context menu, works best with ValidUser. | context_menu.rs: "Copy User Mention" pushed onto user and DM menus (before CopyUserURLs' row, in the plugins' order), the at-sign glyph before the label and as the row's icon; copies `<@ID>`. | `copy_user_urls_and_quick_mention_write_what_the_originals_write`; frames cum-off/cum-on |
| CursorBuddy | ported | equicordplugins/cursorBuddy/index.tsx | V, adryd, Nexpid, ZcraftElite | Adds a sprite that follows your cursor. | plugins/cursor_buddy.rs + plugin_hooks/cursor_buddy.rs + ui.rs: renders an animated Oneko cat or roaming horse sprite following the cursor across the window (`buddy`, `speed`, `fps`, `size`, `fade`, `freeroam`, `shake`, `furColor`, `outlineColor`). | `plugins::cursor_buddy::tests` (1), `plugin_hooks::cursor_buddy::tests` (1) |
| CustomFolderIcons | ported | equicordplugins/customFolderIcons/index.tsx | sadan | Customize folder icons with any png | plugins/custom_folder_icons.rs + plugin_hooks/custom_folder_icons.rs + rail_folders.rs + rail_folder_menu.rs: sets custom local or HTTPS icons with size scaling and optional solid backdrop (`solidIcon`) on closed rail folders. | `plugins::custom_folder_icons::tests` (1), `plugin_hooks::custom_folder_icons::tests` (1) |
| CustomIdle | ported | plugins/customIdle/index.ts | newwares | Allows you to set the time before Discord goes idle (or disable auto-idle) | plugin_hooks/custom_idle.rs, idle.rs `Limit`: the idle limit is `idleTimeout` minutes (never at 0, in 1-minute steps where the original's slider is free) and the AFK limit loses its ten-minute cap; with `remainInIdle` coming back keeps the account idle and queues the notice bar's "Welcome back! Click the button to go online. Click the X to stay idle until reload." with Exit idle, which goes online; closed, it comes back on the next ten-second beat with activity, as the original's `handleOnline` does. | `the_limit_follows_idle_timeout_and_zero_never_idles`, `coming_back_stays_idle_while_remain_in_idle_is_on` |
| CustomSounds | ported | equicordplugins/customSounds/index.tsx | ScattrdBlade, TheKodeToad | Customize Discord's sounds. | plugins/custom_sounds.rs + plugin_hooks/custom_sounds.rs + sounds.rs: overrides UI soundpacks (`soundpack`) and individual UI sounds with custom audio files and per-sound volume scaling. | `plugins::custom_sounds::tests` (2), `plugin_hooks::custom_sounds::tests` (1) |
| CustomStatusTimeouts | ported | equicordplugins/customStatusTimeouts/index.tsx | Kiri, thororen | Adds configurable timeout presets to the status (presence) menu. | plugins/custom_status_timeouts.rs + plugin_hooks/custom_status_timeouts.rs + status_menu.rs: adds configurable seconds/minutes/hours/days/weeks/months timeout presets and `showForeverOnTop` ordering to the status duration menu and custom status clear-after dropdown. | `plugins::custom_status_timeouts::tests` (2), `plugin_hooks::custom_status_timeouts::tests` (1) |
| CustomTimestamps | ported | equicordplugins/customTimestamps/index.tsx | rini, nvhhr, Suffocate, Obsidian | Custom timestamps on messages and tooltips | plugins/custom_timestamps.rs + plugin_hooks/custom_timestamps.rs + ui.rs: formats cozy, compact, and tooltip timestamps with Moment.js tokens, `[calendar]`, and `[relative]` templates (`plugin-custom-timestamps`), with live preview and reset controls in the plugin card. | `formats_calendar_relative_and_moment_tokens`, hooks `off_state_keeps_default_timestamps` |
| CustomUserColors | ported | equicordplugins/customUserColors/index.tsx | mochie | Lets you add a custom color to any user, anywhere! Highly recommend to use with typingTweaks and roleColorEverywhere | plugins/custom_user_colors.rs + plugin_hooks/custom_user_colors.rs + ui.rs + home.rs + group_manage.rs + context_menu.rs: stores per-user/group hex colors (`plugin-custom-user-colors`) with a Set Color dialog and applies them in chat, member list, replies (`colorInServers`), and DM sidebars (`dmList`), yielding to active `IrcColors`. | `plugins::custom_user_colors::tests` (1), `plugin_hooks::custom_user_colors::tests` (1) |
| Dearrow | ported | plugins/dearrow/index.tsx | V | Makes YouTube embed titles and thumbnails less sensationalist, powered by Dearrow | plugins/dearrow.rs + plugin_hooks/dearrow.rs + net.rs + ui/embed.rs: replaces YouTube embed titles and thumbnails from the DeArrow API (`hideButton`, `replaceElements`, `dearrowByDefault`) with per-embed title/thumbnail toggle chips. | `plugins::dearrow::tests` (2), `plugin_hooks::dearrow::tests` (1) |
| Declutter | ported | equicordplugins/declutter/index.tsx | Leon135, prism, Kyuuhachi, SomeAspy | Cleans up Discord by removing non-essential UI elements like profile effects, shop tabs, boosts, and more. | plugin_hooks/declutter.rs + ui.rs + home.rs + status_menu.rs + picker.rs + tooltip.rs + settings.rs + member_avatars.rs + nameplates.rs + profile_effects.rs + profile_frames.rs + server_boost.rs: hides avatar decorations, nameplates, profile effects/frames, clan tags, styled member names, Shop/Quests/Library/Family Center rows, server boost banners, Billing settings, composer gift button, unavailable emojis, audio menus, tooltips, badges, orbs, and invisible warnings. | `off_state_keeps_all_ui_elements_visible` |
| DecodeBase64 | ported | equicordplugins/baseDecoder/index.tsx | ThePirateStoner | Decode base64 content of any message and copy the decoded content. | plugins/decode_base64.rs + plugin_hooks/decode_base64.rs + menu.rs + hover_bar.rs + ui.rs: detects valid UTF-8 Base64 segments in message content via hover button or message menu and opens a dialog with per-result Copy and Copy All actions. | `plugins::decode_base64::tests` (2), `plugin_hooks::decode_base64::tests` (1) |
| DevCompanion | not applicable | plugins/devCompanion.dev/index.tsx | V, sadan | Dev Companion Plugin. Please report anything not working or being weird (most likely its a bug) to sadan, either ping or dm, thanks! | Dev tool for the mod itself: a websocket (port 8485) to the Vencord Companion VS Code extension to extract, diff and test webpack modules and patches. gravecord has no webpack or patch system. |  |
| DirectFileDownload | native | plugins/directFileDownload.desktop/index.tsx | I'm not playing in real life | Directly download files from Discord instead of opening them in the browser | An attachment's Download item already saves straight into the Downloads folder without a browser: app/src/ui/file_actions.rs (download_attachment, attachment_downloaded toast), plus download_all.rs for DownloadAllAttachments. |  |
| DisableCameras | ported | equicordplugins/disableCameras/index.tsx | Joona | Disables cameras in a call by default | dm_call.rs + plugin_hooks.rs: prevents starting or accepting a DM/group call from turning on the camera automatically. | `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled` |
| DiscordDevBanner | ported | equicordplugins/discordDevBanner/index.tsx | krystalskullofficial, thororen | Enables the Discord developer banner, in which displays the build-ID | plugins/discord_dev_banner.rs + plugin_hooks/discord_dev_banner.rs + ui.rs: draws a slim developer banner across the top of the window formatted from `format`. | `plugins::discord_dev_banner::tests` (1), `plugin_hooks::discord_dev_banner::tests` (1) |
| DontRoundMyTimestamps | ported | plugins/dontRoundMyTimestamps/index.ts | Lexi | Always rounds relative timestamps down, so 7.6y becomes 7y instead of 8y | dc-intl `set_round_down`, ui.rs `relative_time`: relative times (`<t:R>` stamps, `humanize` durations) floor every unit instead of rounding it, `moment.relativeTimeRounding(Math.floor)`, while on. | `dont_round_my_timestamps_floors_relative_times`, `relative_time_follows_the_captured_wording`; frames 80-off/81-on (a <t:R> 2.6 hours ago reads 3 hours, then 2) |
| DraftNavigator | ported | equicordplugins/draftNavigator/index.tsx | rot | Search unsent drafts, preview their text, and jump to the channel. | plugin_hooks/draft_navigator.rs + ui.rs: composer button and searchable dialog listing unsent channel and DM drafts (`DraftStore`) with 500-char previews and one-click navigation. | `off_state_and_preview_filtering_behave_cleanly` |
| DragFavoriteEmotes | ported | equicordplugins/dragFavoriteEmotes/index.tsx | PWall | Adds the ability to change the order of your favorite emotes | plugins/drag_favorite_emotes.rs + plugin_hooks/drag_favorite_emotes.rs + ui/picker.rs: drags favorite emojis inside the Favorites category of the emoji picker to reorder and persist them via `favoriteEmojis` frecency updates. | `plugins::drag_favorite_emotes::tests` (2), `plugin_hooks::drag_favorite_emotes::tests` (1) |
| Dragify | ported | equicordplugins/dragify/index.tsx | justjxke | Drop users, channels, or servers into chat to insert mentions or invites. | plugins/dragify.rs + plugin_hooks/dragify.rs + ui.rs + ui/channel_drag.rs: supports dragging members, channels, DMs, and servers to the composer (or chat body with `allowChatBodyDrop`) to insert `userOutput`, `channelOutput`, or REST-created/reused invites (`inviteExpireAfter`, `inviteMaxUses`, `inviteTemporaryMembership`, `reuseExistingInvites`). | `plugins::dragify::tests` (3), `plugin_hooks::dragify::tests` (1) |
| DuplicateCategory | ported | equicordplugins/duplicateCategory/index.tsx | lethied | Adds an option to duplicate a category with the same permissions. | plugin_hooks/duplicate_category.rs + context_menu.rs + ui.rs: adds Duplicate Category to category context menus and opens a prefilled Create Category modal with optional permission overwrite cloning. | `plugin_hooks::duplicate_category::tests` (1) |
| ElementHighlighter | not applicable | equicordplugins/elementHighlighter.dev/index.tsx | prism | Highlight and inspect elements easily. | Dev tool: highlights the hovered DOM element and shows its CSS classes, id, font, padding, margin, border radius, position and display. gravecord has no DOM or CSS. |  |
| EquibopStreamFixes | ported | equicordplugins/equibopStreamFixes.equibop/index.tsx | creations | Tries to fix stream quality on Equibop by patching Discord's encoder and quality restrictions. | plugin_hooks/equibop_stream_fixes.rs, plugins/equibop_stream_fixes.rs, go_live.rs, dc-media `screen::{Settings, Overrides}`, `encode`, dc-voice `stream_conn.rs`: unlocks Go Live quality options (`unlockQualityOptions`, `removeResolutionCap` past 720p60), forces preset box dimensions (`forceEncoderSettings`) and unlocked resolution (`preventDownscale`), computes bpp-scaled target/raised max bitrates up to 40 Mbps (`bitsPerPixelPct`, `raiseBitrateCaps`, `minBitrate`), applies explicit GOP/periodic keyframe interval (`keyframeInterval`, 0 leaves encoder default), and disables pacer queue backpressure hold (`preventFramerateReduction`; gravecord already has no idle-silence framerate reduction). | plugins: `unlock_and_resolution_cap_switches_control_720p_vs_higher_60fps`, `bitrates_follow_bpp_and_raise_caps_only_when_enabled`, `screen_settings_force_preset_box_and_validate_raised_bitrate`, hooks `off_state_leaves_stream_unchanged_and_on_applies_overrides` |
| EquicordToolbox | ported | equicordplugins/equicordToolbox/index.tsx | V, AutumnVN | Adds a button next to the inbox button in the channel header that houses Equicord quick actions | plugin_hooks/equicord_toolbox.rs + ui.rs: adds a header-bar toolbox button and popout with quick actions and an inline plugin toggle list (`showPluginMenu`). | `plugin_hooks::equicord_toolbox::tests` (1) |
| Equissant | ported | equicordplugins/equissant/index.ts | SomeAspy, thororen | Crossant every specified amount of clicks :trolley: | plugin_hooks/equissant.rs + ui.rs + sounds.rs: plays a croissant sound through `sounds.rs` every `amount` window clicks. | `plugin_hooks::equissant::tests` (2) |
| EquiTweaks | ported | equicordplugins/equiTweaks/index.tsx | thororen, verticalsync., hs50, Key, SerStars, mja00, omaw, Samwich, AutumnVN, August (auggeeo), secp192k1, tie, ItzMeShadow999, luqenov, lethied | A collection of small tweaks and fixes for Discord. | plugins/equi_tweaks.rs + plugin_hooks/equi_tweaks.rs + dc-gateway + ui.rs + editor.rs + dm_profile.rs + message_header.rs + settings.rs + favorites.rs + active_now.rs + member_onboarding.rs + user_voice_show.rs + files.rs + live_activity.rs + sounds.rs + motion/layers.rs + plugin_hooks/equicord_toolbox.rs: toggles `removeActivitySection`, `showYourOwnActivityButtons`, `refreshSlashCommands`, `forceRoleIcon`, `accountStandingButton`, `restoreFileDownloadButton`, `noBulletPoints`, `noModalAnimation`, `disableHolidayNotifications`, `jsonGateway` (live ETF/JSON switch in `dc-gateway`), `hideVoiceIndicatorForMutedChannels`, `noOnboarding`, `removeChannelSuggestions` (Favorites Suggested Channels), `showAllBadges`, `gifPickerTyping`, and `autoCorrect`/`enableAutoCorrect` via `spellcheck.rs`. GAP: `noMirroredCamera` and `disableAdoptTagPrompt` stay in settings/hooks without patch targets because Gravecord already renders camera tiles unmirrored and has no auto-shown adopt-tag coachmark. | `plugins::equi_tweaks::tests` (2), `plugin_hooks::equi_tweaks::tests` (1) |
| ExitSounds | ported | equicordplugins/exitSounds/index.tsx | prism | Play soundboard sounds when you disconnect from voice. | plugin_hooks/exit_sounds.rs + context_menu.rs + voice.rs: adds "Set as global exit sound" to soundboard menus (`soundGuildId`, `soundId`) and plays the sound in channel before disconnecting unless deafened. | `plugin_hooks::exit_sounds::tests` (1) |
| ExportMessages | ported | equicordplugins/exportMessages/index.tsx | veygax, dat_insanity | Allows you to export any message to a file | plugins/export_messages.rs + plugin_hooks/export_messages.rs + menu.rs + friends.rs: exports any message to Downloads (`openFileAfterExport`) via the message context menu and optionally adds an Export Contacts button (`exportContacts`) in the Friends header. | `plugins::export_messages::tests` (2), `plugin_hooks::export_messages::tests` (1) |
| F8Break | not applicable | plugins/f8break/index.ts | lewisakura | Pause the client when you press F8 with DevTools (+ breakpoints) open. | Dev tool: runs a debugger statement when F8 is pressed with DevTools open. gravecord has no Chrome devtools. |  |
| FakeNitro | ported | plugins/fakeNitro/index.tsx | ArjixWasTaken, D3SOX, V, fawn, Captain, Nuckyz, AutumnVN, sadan | Allows you to send fake emojis/stickers, use nitro themes, and stream in nitro quality | plugin_hooks/fake_nitro.rs, go_live.rs `Account::can`: the stream quality part only (`enableStreamQualityBypass`). `canStreamQuality` answers yes, so the Go Live table (module 753070) is open whatever the account and the server's boosts, as the original's two patches (`canStreamQuality:()=>true` and the table without `guildPremiumTier`): no Nitro wheels or upsell on the choices, Gaming resolves to 1440p 60 and Screenshare to Source 15, and the share is sent as the pinned client sends it for Nitro (the preset's box or Source, up to 9 Mb/s). Unlike LimitlessScreenshare nothing off the official table is offered. GAP: the emoji and sticker bypasses and their settings (fake emojis and stickers sent as links and drawn back), `canUseHighVideoUploadQuality`, client themes and app icons are not built; whether Discord's servers hold a free account to a lower quality is not known. | `the_stream_bypass_needs_the_plugin_and_its_setting`, go_live `fake_nitro_opens_every_pair_to_a_free_account` (a free account with the bypass gets 720p/1080p/1440p 60 and Source 15/60, no HD upsell, Gaming at 1440p 60, and a 2560x1440 display at 1440p 60 is sent as 2560x1440 at 60 fps and 9 Mb/s with a 2560x1440 `max_resolution`; Source 5 stays Screenshare's). |
| FakeProfileThemes | ported | plugins/fakeProfileThemes/index.tsx | Alyxia Sother, Remty | Allows profile theming by hiding the colors in your bio thanks to invisible 3y3 encoding | plugins/fake_profile_themes.rs + plugin_hooks/fake_profile_themes.rs + dm_profile.rs + profile_editor/panel.rs: encodes and decodes invisible 3y3 `[#rrggbb,#rrggbb]` profile themes in bios, arbitrates priority with `nitroFirst`, strips raw tag characters from displayed bios, and adds Copy 3y3 controls. | `plugins::fake_profile_themes::tests` (1), `plugin_hooks::fake_profile_themes::tests` (1) |
| FastDeleteChannels | ported | equicordplugins/fastDeleteChannels/index.tsx | thororen | Adds a trash icon to delete channels | plugins/fast_delete_channels.rs + plugin_hooks/fast_delete_channels.rs + ui.rs: displays quick channel-delete trash icons on manageable rows while holding `keyBind` with `reqCtrl`, `reqShift`, and `reqAlt`. | `plugins::fast_delete_channels::tests` (2), `plugin_hooks::fast_delete_channels::tests` (1) |
| FavoriteAnything | ported | equicordplugins/favoriteAnything/index.tsx | Davri, nin0dev | Favorite any image, video, or file attachment | plugins/favorite_anything.rs + plugin_hooks/favorite_anything.rs + ui/picker.rs + ui/media_image.rs + ui/files.rs + ui/context_menu.rs: toggles attachment/file favorites via hover stars or link context menus (`localThumbnails` renders media thumbnails locally) and adds a searchable `Files` tab in the expression picker to send or insert them. | `plugins::favorite_anything::tests` (2), `plugin_hooks::favorite_anything::tests` (1) |
| FileUpload | ported | equicordplugins/fileUpload/index.tsx | creations, Key, ScattrdBlade | Upload files to hosting services like Zipline, Nest, S3, and WebDAV | plugins/file_upload.rs + net/file_upload.rs + net.rs + plugin_hooks/file_upload.rs + ui/uploads.rs + ui/paste.rs + ui/composer_plus.rs + ui/context_menu.rs + ui/menu.rs + ui.rs: multi-provider file uploader (Zipline, Nest, E-Z Host, Catbox, Litterbox, Gofile, PixelVault, PixelDrain, EncryptingHost, WebDAV Nextcloud/OwnCloud/Generic, S3 SigV4, and ShareX `.sxcu` configs) with OS keyring secret storage (`dc-auth::credentials`), automatic size-limit bypass, APNG-to-GIF conversion, fallback chain, `discord.nfp.is` embed proxy, live progress bar with cancellation, and auto-copy/chat insertion. | `plugins::file_upload::tests` (3), `plugin_hooks::file_upload::tests` (1) |
| FindReply | ported | equicordplugins/findReply/index.tsx | newwares | Jumps to the earliest reply to a message in a channel (lets you follow past conversations more easily). | plugin_hooks/find_reply.rs + hover_bar.rs + menu.rs + ui.rs: adds a Find Reply hover button (`hideButtonIfNoReply`) and menu entry that scans channel messages (`includePings`, `includeAuthor`), jumps to replies, and opens a composer reply navigator bar. | `plugin_hooks::find_reply::tests` (1) |
| FixCodeblockGap | ported | plugins/fixCodeblockGap/index.ts | Grzesiek11 | Removes the gap between codeblocks and text below it | dc-markdown `parse_with` + ui.rs: consumes an extra trailing newline after closing a fenced code block so text right below has no extra blank gap. | dc-markdown `fix_codeblock_gap_swallows_extra_trailing_newline`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled` |
| FixDiscordCss | not applicable | plugins/_core/fixDiscordCss.ts | V | Fixes Discord's css lag | Web-only: deletes a CSS rule (:has(.gameOption_)) that makes the browser style engine lag. gravecord has no CSS. Required (always on) in Vencord. |  |
| FixFileExtensions | ported | equicordplugins/fixFileExtensions/index.tsx | thororen | Fixes file extensions by renaming them to a compatible supported format if possible | plugins/fix_file_extensions.rs + uploads.rs + plugin_hooks.rs: remaps unsupported attachment extensions (such as `.avi`, `.bmp`, `.ico`, `.aiff`) to previewable formats at upload time, yielding when `AnonymiseFileNames` is active. | plugins `remaps_unsupported_extensions_and_preserves_tar_and_unknown`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled` |
| FixSpotifyEmbeds | ported | plugins/fixSpotifyEmbeds.desktop/index.tsx | V | Fixes spotify embeds being incredibly loud by letting you customise the volume | plugins/fix_spotify_embeds.rs + plugin_hooks/fix_spotify_embeds.rs + ui/web_frames.rs: injects an idempotent `_vcVolume` Audio playback override via `WebHost::evaluate` onto `open.spotify.com/embed/` web frames using the configured `volume` percentage. | `plugins::fix_spotify_embeds::tests` (2), `plugin_hooks::fix_spotify_embeds::tests` (1) |
| FollowVoiceUser | ported | equicordplugins/followVoiceUser/index.tsx | TheArmagan | Follow a friend in voice chat. | plugins/follow_voice_user.rs + plugin_hooks/follow_voice_user.rs + context_menu.rs + ui.rs: adds a "Follow User" checkbox to friend menus and follows their `VOICE_STATE_UPDATE` channel moves (`onlyWhenInVoice`, `leaveWhenUserLeaves`). | plugins `follows_friend_moves_and_respects_flags`, hooks `off_state_and_settings_follow_follow_voice_user` |
| FontLoader | ported | equicordplugins/fontLoader/index.tsx | vMohammad | Loads any font from Google Fonts | plugins/font_loader.rs + plugin_hooks/font_loader.rs + net.rs + fonts.rs + editor.rs + code_copy.rs + ui.rs: searches Google Fonts and loads CSS2/WOFF2 font files through `net::Request::PluginFontLoad` into the local font cache, applying `selectedFont` across the UI and optionally code blocks/editors (`applyOnCodeBlocks`). | `plugins::font_loader::tests` (3), `plugin_hooks::font_loader::tests` (1) |
| FrequentQuickSwitcher | ported | equicordplugins/frequentQuickSwitcher/index.tsx | Samwich | Rewrites and filters the quick switcher results to be your most frequent channels | quickswitcher.rs + plugin_hooks.rs: ranks quick switcher results strictly by descending channel `total_uses` filtered by the search query. | quickswitcher `frequent_quick_switcher_sorts_by_total_uses_and_filters_by_query`, hooks `batch_e_switch_helpers_are_off_by_default_and_act_when_enabled` |
| FriendCodes | ported | equicordplugins/friendCodes/index.tsx | HypedDomi | Generate FriendCodes to easily add friends | plugin_hooks/friend_codes.rs + friends.rs + ui.rs: lists, generates, copies, and revokes friend codes directly inside the Add Friend page. | `plugin_hooks::friend_codes::tests` (1) |
| FriendshipRanks | ported | equicordplugins/friendshipRanks/index.tsx | Samwich, luca.beyer | Adds badges showcasing how long you have been friends with a user for | plugins/friendship_ranks.rs + plugin_hooks/friendship_ranks.rs + badge_modal.rs + message_header.rs + ui.rs: computes seven friendship milestone tiers from relationship `since` dates, adds clickable profile badges opening the rank modal, and optionally displays rank icons beside chat headers (`showFriendsInChat`). | `plugins::friendship_ranks::tests` (2), `plugin_hooks::friendship_ranks::tests` (1) |
| FriendTags | ported | equicordplugins/friendTags/index.tsx | Samwich | Allows you to filter by custom tags in the quick switcher by starting a search with & | plugins/friend_tags.rs + plugin_hooks/friend_tags.rs + context_menu.rs + quickswitcher.rs: stores user-defined friend tag groups in `tagConfiguration` with user context menu toggles and `&tag` filtering in Quick Switcher. | `plugins::friend_tags::tests` (1), `plugin_hooks::friend_tags::tests` (1) |
| Ghosted | ported | equicordplugins/ghosted/index.tsx | Vei, sadan, justjxke, i am me | A cute ghost will appear if you don't answer their DMs | plugins/ghosted.rs + plugin_hooks/ghosted.rs + ui.rs + home.rs + context_menu.rs: detects unanswered DMs with filters (`ignoreGroupDms`, `ignoreBots`, `exemptedChannels`, `maxInactiveTimeMs`), renders a rail counter (`showIndicator`) and DM badges (`showDmIcons`), adds Mark as Not Ghosted, and opens a Ghosted DMs modal. | `plugins::ghosted::tests` (1), `plugin_hooks::ghosted::tests` (1) |
| GifCollections | ported | equicordplugins/gifCollections/index.tsx | creations | Allows you to create collections of gifs. | plugins/gif_collections.rs + plugin_hooks/gif_collections.rs + ui/gifs.rs + ui/context_menu.rs: persists named GIF collections (`collectionsSortType`, `collectionsSortOrder`, `itemPrefix`, `collectionPrefix`, `defaultEmptyCollectionImage`, `onlyShowCollections`, `stopWarnings`, `showCopyImageLink`, `preventDuplicates`), prepends collection cover tiles to the GIF picker with collection search, adds Add to Collection / Copy Image Link context menus, and provides Rename/Info/Delete/Move/Remove dialogs and JSON import/export/reset controls. | `plugins::gif_collections::tests` (2), `plugin_hooks::gif_collections::tests` (1) |
| GitHubRepos | ported | equicordplugins/githubRepos/index.tsx | talhakf, Panniku, Benjii | Displays a user's public GitHub repositories in their profile | plugins/github_repos.rs + plugin_hooks/github_repos.rs + net.rs + ui/full_profile.rs + ui/profile_other.rs: displays public GitHub repositories in full profile tabs and profile popouts (`showStars`, `showLanguage`). | `plugins::github_repos::tests` (1), `plugin_hooks::github_repos::tests` (1) |
| GoogleThat | ported | equicordplugins/googleThat/index.tsx | Samwich, krystalskullofficial | Adds a command to send a internet search link | plugins/google_that.rs + plugin_hooks/plugin_commands.rs: registers `/googlethat <input>` supporting `defaultEngine`, `customEngineURL`, `hyperlink`, and `embed` formatting. | `plugins::google_that::tests` (1) |
| GuildPickerDumper | ported | equicordplugins/guildPickerDumper/index.tsx | Cortex, Samwich, synthxcx, thororen | Context menu to dump and download a server's emojis and stickers. | plugin_hooks/guild_picker_dumper.rs + context_menu.rs: adds server menu Download Emojis and Download Stickers actions that pack server assets into a ZIP in Downloads. | `plugin_hooks::guild_picker_dumper::tests` (1) |
| HideChatButtons | ported | equicordplugins/hideChatButtons/index.tsx | i am me | Able to hide the chat buttons | plugin_hooks/hide_chat_buttons.rs + ui.rs: collapses composer right-side accessory buttons behind a toggle button (`open` default state and `color` danger tint). | `plugin_hooks::hide_chat_buttons::tests` (1) |
| HideMedia | ported | plugins/hideAttachments/index.tsx | V, c0nnorgg | Hide attachments and embeds for individual messages via hover button | plugin_hooks/hide_media.rs + hover_bar.rs + ui.rs + embed.rs: toggles hiding attachments and embeds on individual messages from the hover bar. | `plugin_hooks::hide_media::tests` (1) |
| HideMessages | ported | equicordplugins/hideMessages/index.tsx | yash | Temporarily hide messages and DMs until you restart. | plugins/hide_messages.rs + plugin_hooks/hide_messages.rs + hover_bar.rs + menu.rs + context_menu.rs + home.rs + ui.rs: temporarily hides individual messages or DMs until restart (`hidePopoverButton`). | `plugins::hide_messages::tests` (1), `plugin_hooks::hide_messages::tests` (1) |
| HideServers | ported | equicordplugins/hideServers/index.tsx | bep, Panniku | Allows you to hide servers from the guild list and quick switcher by right clicking them | plugins/hide_servers.rs + plugin_hooks/hide_servers.rs + rail_folders.rs + rail_folder_menu.rs + quickswitcher.rs: right-click a server or folder to hide it from the server rail and Quick Switcher (`plugin-hide-servers`), with a rail Hidden Servers modal and card management (`showIndicator`). | `hides_and_restores_guilds_and_folders`, `off_state_and_indicator_default_follow_settings` |
| HomeTyping | ported | equicordplugins/homeTyping/index.tsx | Samwich | Changes the home button to a typing indicator if someone in your dms is typing | plugin_hooks/home_typing.rs + home.rs: switches the server rail Home button icon to animated typing dots when anyone is typing in DMs. | `plugin_hooks::home_typing::tests` (1) |
| HopOn | ported | equicordplugins/hopOn/index.tsx | lillith <3 | Hop on! Opens a configurable URL when a message matches a custom regex in the current channel. | plugins/hop_on.rs + plugin_hooks/hop_on.rs + ui.rs: matches incoming messages in the active channel against `regex` and opens `url`. | `plugins::hop_on::tests` (1), `plugin_hooks::hop_on::tests` (1) |
| Husk | ported | equicordplugins/husk/index.tsx | nin0dev | Adds Husk button (check settings to change used emoji) | plugins/husk.rs + plugin_hooks/husk.rs + hover_bar.rs + ui.rs: adds a message hover bar reaction button using server lookup (`findInServer`) or fallback (`emojiName`, `emojiID`). | `plugins::husk::tests` (1), `plugin_hooks::husk::tests` (1) |
| IconViewer | not applicable | equicordplugins/iconViewer/index.tsx | i am me | Adds a new tab to settings to preview all icons. | Dev tool: a settings tab that previews Discord's web icon components found through webpack. gravecord draws its own icons natively and has no component registry. |  |
| IdleAutoRestart | ported | equicordplugins/idleAutoRestart/index.tsx | SteelTech | Automatically restarts the client after being idle for a configurable amount of time, but avoids restarting while you are in VC. | plugins/idle_auto_restart.rs + plugin_hooks/idle_auto_restart.rs + running_games.rs: relaunches the client when system idle time exceeds `idleMinutes` while enabled (`isEnabled`) and not in a voice call. | `plugins::idle_auto_restart::tests` (1), `plugin_hooks::idle_auto_restart::tests` (1) |
| IgnoreCalls | ported | equicordplugins/ignoreCalls/index.tsx | TheArmagan, thororen | Allows you to ignore calls from specific users or dm groups. | plugin_hooks/ignore_calls.rs + context_menu.rs + incoming_call.rs: adds Ignore Calls / Unignore Calls to user and DM context menus (`permanentlyIgnoredUsers`) and suppresses incoming call cards and ringtones. | `off_state_and_id_parsing` |
| ImageFilename | ported | plugins/imageFilename/index.ts | V | Display the file name of images & GIFs as a tooltip when hovering over them | plugin_hooks/image_filename.rs, plugins/image_filename.rs, media_image.rs, embed.rs: shows the filename (or full URL when `showFullUrl` is enabled or for tenor/giphy/imgur GIF hosts) as a hover tooltip on images and GIFs. | plugins: `resolves_filenames_and_gif_host_urls_like_original`, hooks `off_state_returns_no_tooltip_and_on_respects_show_full_url` |
| ImageLink | ported | plugins/imageLink/index.ts | Kyuuhachi, Sqaaakoi | Never hide image links in messages, even if it's the only content | plugin_hooks/image_link.rs, embed.rs: `hides_inline_media_content` returns false while active so image and GIF URLs remain visible even when they are the message's sole content. | hooks: `off_state_keeps_default_inline_link_hiding` |
| ImplicitRelationships | ported | plugins/implicitRelationships/index.ts | Dolfies | Shows your implicit relationships in the Friends tab. | plugin_hooks/implicit_relationships.rs + ui/friends.rs: adds an Implicit tab in Friends listing communication-affinity users without existing relationships (`sortByAffinity`). | `plugin_hooks::implicit_relationships::tests` (1) |
| Ingtoninator | ported | equicordplugins/ingtoninator/index.tsx | zyqunix, BioTomateDE | Suffixes 'ington' to a random word in your message | plugins/ingtoninator.rs + plugins.rs `outgoing_send` + plugin_hooks/ingtoninator.rs + ui.rs: suffixes `-ington` to one eligible outgoing word and adds a composer toggle button (`showIcon`, `isEnabled`). | `plugins::ingtoninator::tests` (1), `plugin_hooks::ingtoninator::tests` (1) |
| InRole | ported | equicordplugins/inRole/index.tsx | nin0dev | Know who is in a role with the role context menu or /inrole command (read plugin info!) | plugin_hooks/in_role.rs + plugin_commands.rs + context_menu.rs + menu.rs + ui.rs: lists loaded guild members holding a role via `/inrole`, role context menus, or message role mentions. | `plugin_hooks::in_role::tests` (1) |
| InstantScreenshare | ported | equicordplugins/instantScreenshare/index.tsx | HAHALOSAH, thororen, mja00 | Instantly screenshare when joining a voice channel with support for desktop sources, windows, and video input devices (cameras, capture cards) | plugin_hooks/instant_screenshare.rs, plugins/instant_screenshare.rs, voice.rs, keybinds.rs: automatically starts a Go Live screen share (or call camera when `includeVideoDevices` is enabled and a camera is chosen) once on connecting to a voice channel (not Stage channels, checking `STREAM` permission in guild channels) with `autoDeafen` / `autoMute` priority, persists the chosen `streamMedia` display/window/camera (resetting to first source if missing), registers the optional `INSTANT_SCREEN_SHARE` keybind gated by `keybindScreenshare` and `focusDiscord`, and provides a `Media source to stream` card picker + `toolboxManagement` switch. | plugins: `resolves_saved_source_and_falls_back_to_first`, `channel_gate_and_join_audio_precedence_match_original`, hooks `off_state_keeps_auto_start_and_keybind_disabled` |
| InvisibleChat | ported | equicordplugins/invisibleChat.desktop/index.tsx | Samm-Cheese | Encrypt your Messages in a non-suspicious way! | plugins/invisible_chat.rs + plugin_hooks/invisible_chat.rs + ui/menu.rs + ui/hover_bar.rs + ui.rs: hides secret messages under cover text using authenticated zero-width steganography with encryption and decryption modals (`savedPasswords`). | `plugins::invisible_chat::tests` (1), `plugin_hooks::invisible_chat::tests` (1) |
| InviteDefaults | ported | equicordplugins/inviteDefaults/index.ts | VillainsRule | Allows you to edit the default values when creating server invites. | invite.rs: the Create Invite modal opens with `inviteDuration`, `maxUses` and `temporaryMembership` (the original's `maxAge`, `maxUses` and `temporary`) in place of 30 days, no limit and off, and its first link is asked with them. | `invite_defaults_start_forever_unlimited_and_not_temporary`; frames invite-off (expires in 30 days) / invite-on (never expires) |
| IrcColors | ported | plugins/ircColors/index.ts | Grzesiek11, jamesbt365 | Makes username colors in chat unique, like in IRC clients | plugins/irc_colors.rs + plugin_hooks/irc_colors.rs + ui.rs: xxHash64-based deterministic HSL username colors across chat and optionally the member list (`memberListColors`), with `lightness`, `saturation`, `seed`, `applyColorOnlyToUsersWithoutColor`, `applyColorOnlyInDms`, and DM hue-distance separation. | `xxhash64_matches_reference_vectors`, `hsl_conversion_maps_primaries_and_grays`, `off_state_and_filters_follow_irc_colors_rules` |
| IRememberYou | ported | equicordplugins/iRememberYou/index.tsx | zoodogood, Key, _.tt | Locally saves everyone you've been communicating with (including servers), in case of lose | plugins/i_remember_you.rs + plugin_hooks/i_remember_you.rs + ui.rs: maintains a local persistent JSON backup of DM contacts, server owners, and guild members (capped at 1000 per guild) with searchable preview and JSON export in settings. | `plugins::i_remember_you::tests` (1), `plugin_hooks::i_remember_you::tests` (1) |
| JumpTo | ported | equicordplugins/jumpTo/index.tsx | Samwich, thororen | Adds context menu options to jump to the start or bottom of a channel/DM. | plugin_hooks/jump_to.rs + menu.rs + context_menu.rs + ui.rs: adds Jump To First Message and Jump To Last Message to channel, thread, and DM menus using channel history fetches from ID `0` or present jumps. | `plugin_hooks::jump_to::tests` (1) |
| JumpToTop | ported | plugins/jumpToTop/index.tsx | Kaerion | Adds a button to jump to the first message in a channel | plugin_hooks/jump_to_top.rs, jump.rs, ui.rs: adds a "Jump to Top" button to DM, group DM, and server channel header toolbars (excluding forum posts) that scrolls to the earliest message of the channel (`has_more_before` fetches around the channel id). | hooks: `off_state_adds_no_jump_to_top_button` |
| KeepCurrentChannel | ported | plugins/keepCurrentChannel/index.ts | Nuckyz | Attempt to navigate to the channel you were in before switching accounts or loading Discord. | plugin_hooks/keep_current_channel.rs, plugins/keep_current_channel.rs, ui.rs, home.rs, favorites.rs: persists the active place (server channel, `@me` DM channel, or `@favorites`) in `KeepCurrentChannel_previousData` and restores it after `READY` across restarts and account switches. | plugins: `round_trips_saved_place_and_resolves_dm_guild_and_favorites`, hooks `off_state_disables_keep_current_channel_hooks` |
| KeyboardNavigation | ported | equicordplugins/keyboardNavigation/index.tsx | Ethan | Allows you to navigate the UI with a keyboard. | plugins/keyboard_navigation.rs + plugin_hooks/keyboard_navigation.rs + ui.rs + plugin_hooks/equicord_toolbox.rs: opens a keyboard-first navigation and action palette on the configured hotkey (`allowMouseControl` enables pointer wheel and click control) with navigation, mute/deafen/plugin toggles, debug copy, URL/fetch prompts, and card hotkey recorder. | `plugins::keyboard_navigation::tests` (2), `plugin_hooks::keyboard_navigation::tests` (1) |
| KeyboardSounds | ported | equicordplugins/keyboardSounds/index.ts | HypedDomi, Etorix | Adds OperaGX or osu! sound effects when typing on your keyboard. | plugins/keyboard_sounds.rs + plugin_hooks/keyboard_sounds.rs + ui.rs + sounds.rs: plays OperaGX or osu! keypress audio (`volume`, `soundPack`) on global keystrokes. | `plugins::keyboard_sounds::tests` (2), `plugin_hooks::keyboard_sounds::tests` (1) |
| KeywordNotify | ported | equicordplugins/keywordNotify/index.tsx | camila314, x3rt, benjas333 | Sends a notification if a given message matches certain keywords or regexes | plugin_hooks/keyword_notify.rs, plugins/keyword_notify.rs: a message that matches a keyword entry gets you added to its mentions before the client sees it (`m.mentions.push`), so the client's own mention path gives the mention highlight, the unread mention count and the desktop notification and sound by the notification settings; this for MESSAGE_CREATE and MESSAGE_UPDATE, and for loaded pages (LOAD_MESSAGES_SUCCESS: highlight only). An entry matches by its expression (Ignore Case adds `i`) on the content, then each embed's description, title, fields' values and names, through applyKeywordEntries' rules: the whitelist (channel, author or server id) lets only its ids through, the blacklist leaves its ids out, on both the List priority decides, Ignore Bots leaves bots out unless whitelisted; the older listIds/listType form is read as the original moves it, and entries without Ignore Bots take the hidden ignoreBots setting. A matching message by someone else is logged, newest first, at most amountToKeep, kept across restarts (storage plugin-keyword-notify-log, written once per event or loaded page and only when the log changed). The Inbox gets a Keywords tab after Scheduled: each logged message under its channel with Jump to Message and Mark As Read, its first match highlighted (`.highlight`, yellow 300 at 30%), and Clear All (the double check) in the header. The entries are edited in the card's own section (KeywordEntries): a Keyword Entry N fold per entry with its expression box and delete button, Ignore Case, Ignore Bots, Whitelist and Blacklist with Add ID and a box with delete per ID, List priority (Advanced), and Add Keyword Entry; stored as plugin-keyword-notify-entries. The original's Mark As Read only hides the message until the next start (its discardMessage is never called); here it leaves the stored log too. GAP: expressions run on Rust's linear-time `regex`, so look-around and back references match nothing. | plugins: `lists_follow_apply_keyword_entries`, `content_and_embeds_are_matched_with_the_flags`, `stored_entries_read_their_old_form_and_defaults`, `the_log_keeps_the_newest_once`; replay by use with injected messages: a matching message plain while off; with an entry (`deploy|fail`, Ignore Case) the mention highlight, the Keywords tab with its match highlighted, Jump and Mark As Read; the entry and the log kept after a restart; a matching DM raising the DM's mention badge while a bot's matching message stays plain; Mark As Read and Clear All. Not by use: the desktop notification itself (the fixture account is on Do Not Disturb), MESSAGE_UPDATE and loaded pages, the whitelist and blacklist boxes. |
| LastActive | ported | equicordplugins/lastActive/index.tsx | Crxa | A plugin to jump to last active message from yourself or another user in a channel/server. | plugin_hooks/last_active.rs + context_menu.rs + menu.rs + ui.rs: adds "Your Last Message" and "User's Last Message" menu actions using channel message search to jump to the latest message. | `plugin_hooks::last_active::tests` (1) |
| LoadingQuotes | ported | plugins/loadingQuotes/index.ts | V, KraXen72, UlyssesZhan | Replace Discords loading quotes | plugins/loading_quotes.rs + plugin_hooks/loading_quotes.rs + splash.rs: replaces startup loading quotes from preset, custom `additionalQuotes` (`additionalQuotesDelimiter`), and seasonal sets (`enableDiscordPresetQuotes`, `enablePluginPresetQuotes`). | `plugins::loading_quotes::tests` (1), `plugin_hooks::loading_quotes::tests` (1) |
| LoginWithQR | ported | equicordplugins/loginWithQR/index.tsx | Nexpid | Allows you to login to another device by scanning a login QR code, just like on mobile! | plugins/login_with_qr.rs + plugin_hooks/login_with_qr.rs + ui/settings.rs + ui.rs: pure-Rust QR decoder (image picker, clipboard paste, or RA link) sending `/users/@me/remote-auth`, `/finish`, and `/cancel` via `Request::Rest` with hold-to-confirm verification modal. | `plugins::login_with_qr::tests` (3), `plugin_hooks::login_with_qr::tests` (1) |
| MarkdownTables | ported | equicordplugins/markdownTables/index.tsx | kiniyaku | Render GitHub-style markdown tables in Discord messages. | plugins/markdown_tables.rs + plugin_hooks/markdown_tables.rs + ui.rs: parses GitHub-Flavored Markdown and loose pipe tables outside code blocks and renders native aligned tables with Table/Raw toggle (`hideToggle`). | `plugins::markdown_tables::tests` (3), `plugin_hooks::markdown_tables::tests` (1) |
| MediaPlaybackSpeed | ported | equicordplugins/mediaPlaybackSpeed/index.tsx | D3SOX | Allows changing the (default) playback speed of media embeds | plugin_hooks/media_playback_speed.rs + video_player.rs + video_vod.rs + voice_message.rs + audio_attachment.rs + dc-voice `voice_player.rs`: applies default speeds (`defaultVoiceMessageSpeed`, `defaultVideoSpeed`, `defaultAudioSpeed`) and cycles 0.25x-3.5x on inline players. | `plugin_hooks::media_playback_speed::tests` (1) |
| MentionAvatars | ported | plugins/mentionAvatars/index.tsx | V, SerStars | Shows user avatars and role icons inside mentions | plugin_hooks/mention_avatars.rs + ui.rs: draws user avatars and role icons inside inline mention chips and optionally hides `@` (`showAtSymbol`). | `plugin_hooks::mention_avatars::tests` (1) |
| MessageBurst | ported | equicordplugins/messageBurst/index.ts | port | Merges messages sent within a time period with your previous sent message if no one else sends a message before you. | plugins/message_burst.rs + plugin_hooks/message_burst.rs + ui.rs: edits your previous message to merge consecutive sends within `timePeriod` (`shouldMergeWithAttachment`, `useSpace`). | `plugins::message_burst::tests` (1), `plugin_hooks::message_burst::tests` (1) |
| MessageColors | ported | equicordplugins/messageColors/index.tsx | Hen | Displays color codes like #FF0042 inside of messages | plugins/message_colors.rs + plugin_hooks/message_colors.rs + ui.rs: renders inline color swatches (`LEFT`, `RIGHT`, or `BOTH`) or foreground/background colored spans for hex, `rgb`, `rgba`, `hsl`, and `hsla` tokens in messages (`renderType`, `enableShortHexCodes`, `blockView`). | `plugins::message_colors::tests` (1), `plugin_hooks::message_colors::tests` (1) |
| MessageFetchTimer | ported | equicordplugins/messageFetchTimer/index.tsx | GroupXyz | Shows how long it took to fetch messages for the current channel | plugin_hooks/message_fetch_timer.rs + jump.rs + ui.rs: times channel message loads and renders the elapsed badge and tooltip in the composer (`showIcon`, `showMs`, `iconColor`). | `plugin_hooks::message_fetch_timer::tests` (1) |
| MessageLatency | ported | plugins/messageLatency/index.tsx | arHSM | Displays an indicator for messages that took ≥n seconds to send | dc-state `Message::nonce` + plugins/message_latency.rs + plugin_hooks/message_latency.rs + message_header.rs: compares message snowflake and nonce timestamps (`latency`, `detectDiscordKotlin`, `showMillis`, `ignoreSelf`) to render signal bars and latency tooltips in message headers. | `plugins::message_latency::tests` (2), `plugin_hooks::message_latency::tests` (1) |
| MessageLinkEmbeds | ported | plugins/messageLinkEmbeds/index.tsx | sunnie, V, RyanCaoDev | Adds a preview to messages that link another message | plugins/message_links.rs + plugin_hooks/message_link_embeds.rs + ui.rs: fetches linked Discord message URLs with permission checks and displays rich or AutoMod-style message preview cards below messages (`messageBackgroundColor`, `automodEmbeds`, `listMode`, `idList`). | `plugins::message_links::tests` (2), `plugin_hooks::message_link_embeds::tests` (1) |
| MessageLinkTooltip | ported | equicordplugins/messageLinkTooltip/index.tsx | Kyuuhachi | Adds a tooltip with a message preview when hovering over message links, replies, and forwarded messages. | plugins/message_links.rs + plugin_hooks/message_link_tooltip.rs + ui.rs: shows message preview tooltips when hovering message links, reply headers, and forwarded messages (`onLink`, `onReply`, `onForward`, `display`). | `plugins::message_links::tests` (2), `plugin_hooks::message_link_tooltip::tests` (1) |
| MessageLoggerEnhanced | ported | equicordplugins/messageLoggerEnhanced/index.tsx | Syncxv, Key | Improves MessageLogger with edited message history, ghost ping detection and more | plugin_hooks/message_logger_enhanced.rs, plugins/message_logger_enhanced.rs, on MessageLogger's base (plugin_hooks/message_logger.rs: its dispatch look, keep decision, restore and Clear): a log of deleted, edited and ghost-pinging messages kept on disk across restarts (MessageLoggerData/messages.json beside the data folder, written off the UI thread with a rename; the original's IndexedDB). It sees every message of a loaded page (the start cache keeps the page as the server sent it) and, from the gateway, every DM message and every server message of an open channel, plus other servers' with cacheMessagesFromServers or when whitelisted (cacheSentMessages, at most cacheLimit); a message the stores hold but the cache missed (loaded before the plugin was on) is taken from the stores, as the original falls back on MessageStore. A delete is logged as Deleted, or Ghost Pinged when it mentioned you or everyone; an edit as Edited with its earlier texts; shouldIgnore decides (ephemeral, ignoreSelf, alwaysLogDirectMessages, ignoreBots and ignoreWebhooks unless the author is whitelisted, ghost pings kept, then the author's and channel's lists, alwaysLogCurrentChannel, any whitelisting, a server message only the cache saw, any blacklisting with MessageLogger's ignoreUsers/ignoreChannels/ignoreGuilds, the muted switches); a delete it ignores also leaves the chat (mlDeleted). saveMessages off keeps nothing new. saveImages: a deleted message's attachments within attachmentSizeLimitInMegabytes, of the listed attachmentFileExtensions (the blocked types never) and on Discord's CDN are fetched (the proxy address, then the original once) and saved as <attachment id>.<ext> in imageCacheDir (default MessageLoggerData/savedImages; an imported Equicord backup's folder is used as it is); a re-added picture is drawn from its file, its links stay Discord's. With MessageLogger on, a loaded page gets the logged deleted messages of its stretch back (reAddDeletedMessages), drawn deleted by MessageLogger with their saved pictures, and its messages their logged edits; with MessageLogger off the log is kept and shown in the log view only. messageLimit drops the oldest past it, timeBasedCleanupMinutes drops server messages older than that at most once a minute (the open channel spared with preserveCurrentChannel), clearLogsOnRestart empties it at start, permanentlyRemoveLogByDefault makes MessageLogger's Clear Message History remove the record too. The log view (LogsModal, opened from the title bar's Open Logs button with ShowLogsButton, the card and the menus): Deleted, Edited and Ghost Pinged tabs, the filter (from:, user:, in:, channel:, server:, guild:, message:, has:attachment/image/video/embed/link, before:, after:, around: and words, ! negating), messages grouped as the chat groups them with their pictures, edited ones with their earlier texts above, deleted ones in MessageLogger's red, From ... with ShowWhereMessageIsFrom, messagesToDisplayAtOnceInLogs at a time with Load More, Sort Oldest/Newest First (stored as sortNewest), Clear Visible Logs and Clear All Logs with their questions, No results in ... and the empty log's Import Logs, and a right-click menu per message (Jump To Message, Open user profile, Copy Content, Copy User ID, Copy Message ID, Copy Channel ID, Copy Server ID, Delete Log); Escape closes the menu, the question, then the view, and the view counts as a modal for the key layer. The message, channel, person, server and group DM menus end with a Message Logger submenu: Open Logs, Open Logs For Server/User/Channel, Blacklist/Whitelist (or Move to, Remove From) Server/User/Channel, and on a logged message Remove Message (Permanent) or Remove Message History (Permanent). The card's own section: the image and logs folders with Browse, Open Logs, Import Logs, Export Logs (the original's {"messages": [...]} file), Open Image Cache Folder, Clear Logs with its question. With both on, a delete is kept in the chat only when both keep it; ghost pings are logged even when MessageLogger lets them go. At the defaults MessageLogger ignores bots and this plugin does not, so a bot's deleted message leaves the chat yet is logged and comes back red after a restart, as with the original. GAP: the submenu's Folder rows (a server folder's menu); the folder selector does not move pictures already saved; saved videos and audio stay saved but are drawn from Discord's address; a log's message draws its text and pictures, not embeds or reactions (and a message taken from the stores keeps no embeds); the log is read on the UI thread the first time the plugin needs it (one file). | plugins: `should_ignore_follows_its_priorities`, `deleted_messages_rejoin_their_stretch`, `the_query_reads_filters_and_words`, `attachments_are_saved_by_size_and_type`, `saved_addresses_stay_in_the_folder`, `ghost_pings_and_statuses`; replay by use with injected messages, an edit and deletes: deleted, edited and ghost-pinged messages kept in the chat and in the log (with the saved picture) and restored after a restart; the log view's tabs, filter, row menu, Delete Log, Load More and Jump To Message; the message and channel menus' rows; Blacklist User, Sort and Clear Logs; Clear Message History with permanentlyRemoveLogByDefault and Remove Message (Permanent); the plugin with MessageLogger off; no logged message drawn with the master switch off. Not by use: Import and Export (system file dialogs), Browse, Open Image Cache Folder, Clear Visible/All confirmed, the time and count limits, muted switches, MESSAGE_DELETE_BULK. |
| MessageNotifier | ported | equicordplugins/messageNotifier/index.ts | cassie, mochie | Get toasts for when chosen users send a message | plugin_hooks/message_notifier.rs + ui.rs: raises clickable desktop notifications when tracked `users` send messages outside the current channel. | `plugin_hooks::message_notifier::tests` (1) |
| MessageTranslate | ported | equicordplugins/messageTranslate/index.tsx | creations | Auto translate messages to your language with caching, per-channel toggles, and more options. | plugins/translate_ext.rs + plugin_hooks/message_translate.rs + net.rs + ui.rs: translates incoming messages automatically (`targetLanguage`, `excludedLanguages`, `confidenceRequirement`, `autoTranslate`, `skipOwnMessages`, `skipBotMessages`, `ignoredGuilds`, `ignoredChannels`, `ignoredUsers`, `showIndicator`, `showOriginal`). | `plugins::translate_ext::tests` (1), `plugin_hooks::message_translate::tests` (1) |
| MicLoopbackTester | ported | equicordplugins/micLoopbackTester/index.tsx | Benjii | Adds mic loopback test icon to the user panel | plugin_hooks/mic_loopback_tester.rs + ui/settings/voice.rs + ui.rs: adds a user-panel mic loopback toggle button backed by the native voice preview and loopback path. | `plugin_hooks::mic_loopback_tester::tests` (1) |
| MoreStickers | ported | equicordplugins/moreStickers.desktop/index.tsx | Leko, ArjixWasTaken | Adds sticker packs from other social media platforms. (e.g. LINE) | plugins/more_stickers.rs + plugin_hooks/more_stickers.rs + net.rs + ui/picker.rs: imports LINE Sticker Store packs by URL/ID and custom URL sticker packs into local storage, adds a `Stickers+` picker tab with pack rail and search, and uploads or inserts picked stickers respecting `promptToUpload`. GAP: animated APNG-to-GIF FFmpeg transcoding is not bundled; animated stickers upload or link as their source image. | `plugins::more_stickers::tests` (3), `plugin_hooks::more_stickers::tests` (1) |
| MoreUserTags | ported | equicordplugins/moreUserTags/index.tsx | Cynosphere, sunnie, RyanCaoDev, LordElias, AutumnVN, Hen, meowabyte | Adds tags for webhooks and moderative roles (owner, admin, etc.) | plugin_hooks/more_user_tags.rs, plugins/more_user_tags.rs, message_header.rs, ui.rs, dm_profile.rs, profile.rs, profile_other.rs, full_profile.rs, report.rs: adds role and webhook tags (WEBHOOK, OWNER, ADMIN, STAFF, MOD, VC MOD, CHAT MOD) beside names in message headers (`renderMessageDecoration`, cozy pill), the member list (`renderMemberListDecorator`, px pill) and profile popouts/modals (`renderNicknameIcon`) using `dc_state::permissions::member_channel_permissions` and guild ownership, respecting per-tag `text`, `showInChat`, `showInNotChat`, `dontShowForBots`, `showWebhookTagFully` (and hiding owner fallback tags when OWNER is disabled on that surface); `dontShowBotTag` hides Discord's APP tag and `noAppsAllowed` renames APP to BOT. `tagSettings` stores an array of per-tag records and also imports Equicord's keyed object format unchanged. | plugins: `resolves_tags_in_priority_order_with_channel_overwrites`, `hiding_owner_tag_suppresses_lower_permission_tags_for_owner`, `bot_flags_and_webhook_full_setting_follow_original`, registry `list_settings_normalize_arrays_and_keyed_objects_and_scramble`, hooks `app_tag_flags_are_inactive_while_off` |
| Moyai | ported | equicordplugins/moyai/index.ts | Megumin, Nuckyz | Plays a 🗿 sound effect whenever a moyai emoji is sent, reacted, or used as a voice effect in your current channel. | plugins/moyai.rs + plugin_hooks/moyai.rs + ui.rs + soundboard.rs + sounds.rs: plays Moyai audio on 🗿 messages, reactions, and voice effects (`volume`, `quality`, `triggerWhenUnfocused`, `ignoreBots`, `ignoreBlocked`). | `plugins::moyai::tests` (2), `plugin_hooks::moyai::tests` (1) |
| MusicControls | ported | equicordplugins/musicControls/index.tsx | V, afn, KraXen72, Av32000, nin0dev, thororen, vMohammad, Joona | Music Controls and Lyrics for multiple services  | plugins/music_controls.rs + plugin_hooks/music_controls.rs + dc-state/spotify.rs + dc-http/spotify.rs + spotify.rs + net.rs + ui.rs: renders Spotify and TidaLuna WebSocket (`websocketURL`) playback cards above the user panel (`showSpotifyControls`, `showTidalControls`, `hoverControls`, `useSpotifyUris`, `previousButtonRestartsTrack`) alongside cached synced lyrics (`lyrica.thororen.com`) with `lyricsPosition`, `lyricDelay`, `showMusicNoteOnNoLyrics`, `showFailedToasts`, and `translateTo` / `lyricsConversion`. GAP: Romanized conversion falls back to original lines when only translation is fetched. | `plugins::music_controls::tests` (2), `plugin_hooks::music_controls::tests` (1) |
| MusicRichPresence | ported | plugins/musicRichPresence/index.tsx | rini, V, angelcube, RuiNtD, blahaj.zip, archer_uwu | Rich Presence for Last.FM/Listenbrainz | plugins/music_rich_presence.rs + plugin_hooks/music_rich_presence.rs + net.rs + ui/running_games.rs + ui.rs: polls Last.fm or ListenBrainz with MusicBrainz/Cover Art Archive artwork lookup and sets Listening/Playing Discord Rich Presence in a dedicated activity slot. | `plugins::music_rich_presence::tests` (2), `plugin_hooks::music_rich_presence::tests` (1) |
| MutedServersActivityBadge | ported | plugins/mutedServersActivityBadge/index.ts | NiNoX | Keeps the servers activity badge visible even when server is muted. | unread_dms.rs, plugin_hooks.rs, ui.rs: bypasses the mute gate in `compute_guild_media_state` so server rail activity badges stay visible on muted servers even when not connected. No settings. | `unread_dms::tests::guild_media_badge_and_mute_gate_follow_spec`, `plugin_hooks::tests::muted_servers_activity_badge_is_registered_and_follows_switch` |
| MutualGroupDMs | ported | plugins/mutualGroupDMs/index.tsx | amia | Shows mutual group dms in profiles | plugin_hooks/mutual_group_dms.rs + dm_profile.rs + full_profile.rs: adds mutual group DM counts in DM/profile mutuals and a browsable Mutual Groups tab on full profiles. | `plugin_hooks::mutual_group_dms::tests` (1) |
| NeverPausePreviews | not applicable | equicordplugins/neverPausePreviews/index.tsx | vappstar | Prevents in-call/PiP previews (screenshare, streams, etc) from pausing even if the client loses focus | Stops the web client from pausing in-call stream previews when the window loses focus; gravecord's native stream tiles have no visibility-based pause, so there is nothing to prevent. |  |
| NewPluginsManager | ported | equicordplugins/newPluginsManager/index.tsx | Sqaaakoi | Utility that notifies you when new plugins are added to Equicord | plugins/new_plugins_manager.rs + plugin_hooks/new_plugins_manager.rs + settings/mods.rs + ui.rs: compares current plugins and settings against the saved baseline on startup to show a summary modal and NEW pills in Plugins settings. | `plugins::new_plugins_manager::tests` (1), `plugin_hooks::new_plugins_manager::tests` (1) |
| NoBlockedMessages | ported | plugins/noBlockedMessages/index.ts | rushii, Samu, jamesbt365, Elvyra, Etorix | Hide all blocked/ignored messages from chat completely. | plugin_hooks/no_blocked_messages.rs: the message list (`filterStream`) leaves out messages whose author, whose command's user (`interaction.user`) or whose prefix command's author (a bot's reply) is blocked, or ignored with `alsoHideIgnoredUsers`; `defaultHideUsers` hides them and folds those of `overrideUsers` as the client does (off, the other way round); `hideBlockedUserReplies` does the same to replies to such messages; AutoMod's messages stay with `allowAutoModMessages`; a date or new-messages divider left last goes. A new message that is hidden, or suppressed with `disableNotifications`, is dropped before the stores take it (`disableNotification`), so it neither shows nor counts as unread or notifies. GAP: BlockKeywords' `ignoreBlockedMessages` (BlockKeywords not ported) and the thread starter's regrouping. | `blocked_and_ignored_messages_are_hidden_but_the_overrides_fold`, `commands_automod_and_replies_follow_their_settings`; frames 80-off/81-on (the blocked fold and the keyword message gone) |
| NoF1 | ported | plugins/noF1/index.ts | Cynosphere | Disables F1 help bind. | keyboard.rs: F1 no longer toggles help (`TOGGLE_HELP` keeps Ctrl+Shift+H). | `switch_only_plugins_follow_their_switch_and_the_master` |
| NoMaskedUrlPaste | native | plugins/noMaskedUrlPaste/index.ts | CatNoir | Pasting a link while having text selected will not paste as masked URL | Pasting a link over selected text never makes a masked link here: ui/paste.rs `paste_clipboard_item` leaves text to the field, which inserts it as typed in place of the selection (editor.rs), which is what the plugin forces. |  |
| NoMiddleClickPaste | not applicable | plugins/noMiddleClickPaste/index.ts | Darxoon | Disable Linux middle-click paste - Linux only | Disables the Linux-only middle-click paste of the primary selection; gravecord is a Windows client where middle click does not paste, so there is nothing to disable. |  |
| NoMosaic | ported | plugins/noMosaic/index.ts | AutumnVN | Removes Discord image mosaic | plugin_hooks/no_mosaic.rs + ui.rs: disables multi-image mosaic layout so attachments stack vertically at full width, with `inlineVideo` optionally rendering videos as click-to-open tiles. | `plugin_hooks::no_mosaic::tests` (1) |
| NoOnboardingDelay | native | plugins/noOnboardingDelay/index.ts | nekohaxx | Skips the slow and annoying onboarding delay | the server onboarding questionnaire modal (`member_onboarding.rs`) enables Next immediately with no 3-second countdown lock (GAP: main app). |  |
| NoProfileThemes | ported | plugins/noProfileThemes/index.ts | TheKodeToad | Completely removes Nitro profile themes from everyone but yourself | plugin_hooks/no_profile_themes.rs + dm_profile.rs: disables custom Nitro profile theme gradients and colors on other users' profiles while keeping your own. | `plugin_hooks::no_profile_themes::tests` (1) |
| NoReplyMention | ported | plugins/noReplyMention/index.tsx | DustyAngel47, rae, pylix, outfoxxed | Disables reply pings by default | plugin_hooks/no_reply_mention.rs: the hover bar's Reply (`source:"message-actions"`) asks `shouldMention`: the author is listed when `userList` holds their id or, in a server, `roleList` one of their roles (text searched as the original's `includes`); `shouldPingListed` pings only the listed or everyone else, and `inverseShiftReply` makes Shift add the mention instead of removing it. Off, a Shift click replies without the mention. | `replies_ping_only_the_listed_people_by_default`, `the_behaviour_and_shift_follow_their_settings` |
| NoRoleHeaders | ported | equicordplugins/noRoleHeaders/index.ts | Samwich | We are all equal!! Removes the role headers in the member list. | plugin_hooks/no_role_headers.rs + member_subscriptions.rs + ui.rs: collapses member list `MemberRow::Group` headers to zero height when enabled. | `plugin_hooks::no_role_headers::tests` (1) |
| NoRPC | ported | equicordplugins/noRPC.discordDesktop/index.ts | Cynosphere | Disables Discord's RPC server. | plugin_hooks/no_rpc.rs + rpc.rs: keeps the local Discord RPC server from starting while enabled. | `plugin_hooks::no_rpc::tests` (1) |
| NoServerEmojis | ported | plugins/noServerEmojis/index.ts | UlyssesZhan | Do not show server emojis in the autocomplete menu. | autocomplete.rs: the emoji autocomplete (and the `+:emoji:` reaction list, which searches the same way) skips server emojis by `shownEmojis`: every one ("onlyUnicode"), the other servers' ("currentServer"), or none ("all"). | `no_server_emojis_skips_by_its_choice`; no frame (the capture server has no custom emoji) |
| NoSystemBadge | ported | plugins/noSystemBadge.discordDesktop/index.ts | rushii | Disables the taskbar and system tray unread count badge. | notifications.rs, tray.rs: `setBadge` does nothing (no taskbar overlay count is set while on) and `setSystemTrayIcon` does nothing (the tray keeps the plain icon: no unread, connected, speaking, muted or deafened icon); the tray menu still follows the call. | `switch_only_plugins_follow_their_switch_and_the_master`, tray `connected_voice_overrides_unread_with_deaf_mute_speaking_priority` |
| NotificationTitle | ported | equicordplugins/notificationTitle.discordDesktop/index.tsx | Kyuuhachi | Makes desktop notifications more informative | plugin_hooks/notification_title.rs, notifications.rs: a desktop notification (and the overlay's text toast, which takes the same title) is titled with the author's name (server nickname or DM name), "{author} replying to {repliedAuthor}" for a reply with its replied message, and outside a one-to-one DM a second line `(#channel, Server)`, `("thread" in #parent, Server)` or `(Group)`. | `the_place_line_names_the_channel_thread_and_server` |
| NotificationVolume | ported | plugins/notificationVolume/index.ts | philipbry | Save your ears and set a separate volume for notifications and in-app sounds | plugin_hooks/notification_volume.rs, sounds.rs, dc-voice `sound.rs`: scales UI and notification sound gain independently by `notificationVolume / 100` applied after `min(outputVolume / 100 * volume, 1)`. | dc-voice: `volume_is_the_output_volume_times_the_factor_capped_at_one`, hooks `off_state_keeps_none_and_on_scales_slider_value` |
| OrbolayBridge | not applicable | equicordplugins/orbolayBridge/index.tsx | SpikeHD | Bridge plugin to connect Orbolay to Discord | Pure websocket bridge (setting port, 6888) that streams Discord voice and message state to the external Orbolay overlay app; the user gets nothing without that third-party app, and gravecord has its own native state and overlay path. |  |
| OverrideForumDefaults | ported | plugins/overrideForumDefaults/index.tsx | Inbestigator | Allows you to override default forum layout/sort order. you can still change it on a per-channel basis | plugin_hooks/override_forum_defaults.rs + forums.rs: seeds `defaultLayout` and `defaultSortOrder` for forum channels without a stored user override. | `plugin_hooks::override_forum_defaults::tests` (1) |
| PartyMode | ported | equicordplugins/partyMode/index.ts | UwU | Allows you to use party mode cause the party never ends ✨ | plugins/party_mode.rs + plugin_hooks/party_mode.rs + ui.rs: triggers typing combo bursts and window-edge confetti/shake overlays scaled by `superIntensePartyMode`. | `plugins::party_mode::tests` (1), `plugin_hooks::party_mode::tests` (1) |
| PauseInvitesForever | ported | plugins/pauseInvitesForever/index.tsx | Dolfies, amia | Brings back the option to pause invites indefinitely that stupit Discord removed. | plugin_hooks/pause_invites_forever.rs + raid_alerts.rs: restores the indefinite "Pause Indefinitely." duration toggle inside server Security Actions invite pause controls. | `plugin_hooks::pause_invites_forever::tests` (1) |
| PetPet | ported | plugins/petpet/index.ts | V, u32 | Adds a /petpet slash command to create headpet gifs from any image | plugins/petpet.rs + plugin_hooks/petpet.rs + net.rs + ui/plugin_hooks/plugin_commands.rs + ui.rs: implements `/petpet` slash command downloading VenPlugs petpet frames, encoding an animated headpat GIF natively, and attaching it as an upload. | `plugins::petpet::tests` (1) |
| PictureInPicture | ported | plugins/pictureInPicture/index.tsx | Lumap | Adds picture in picture to videos (next to the Download button) | plugins/picture_in_picture.rs + plugin_hooks/picture_in_picture.rs + ui/video_player.rs: adds a PiP toggle button next to video Download and controls, pausing inline playback and launching a resizable topmost GPUI floating PiP window with continuous looping (`loop`). | `plugins::picture_in_picture::tests` (1), `plugin_hooks::picture_in_picture::tests` (1) |
| PingNotifications | ported | equicordplugins/pingNotifications/index.tsx | smuki | Customizable notifications with improved mention formatting | plugin_hooks/ping_notifications.rs + notifications.rs: customizable in-app and desktop notifications for DMs, @mentions, and friends in servers with formatted mentions, `showInActive`, and `ignoreMuted`. | `off_state_defaults_and_mention_formatting` |
| PinIcon | ported | equicordplugins/pinIcon/index.tsx | i am me | Adds a pin icon to pinned messages | ui.rs (`content_colored`): a pinned message's content box gets the 16px pin glyph at its top right (`position: absolute; right: 0; top: 0` in `.messageContent`, which is `position: relative`), in the content's text colour. | `switch_only_plugins_follow_their_switch_and_the_master`; frames chat-off/rt-pin-on |
| PlainFolderIcon | ported | plugins/plainFolderIcon/index.ts | botato | Dont show the small guild icons in folders | plugin_hooks/plain_folder_icon.rs + rail_folders.rs: keeps closed server folders on the plain folder icon rather than mini server icon grids. | `plugin_hooks::plain_folder_icon::tests` (1) |
| PolishWording | ported | equicordplugins/polishWording/index.ts | Samwich, WKoA | Tweaks your messages to make them look nicer and have better grammar. See settings | plugins/polish_wording.rs + plugin_hooks/polish_wording.rs + plugins.rs: rewrites outgoing messages before send (`fixApostrophes`, `expandContractions`, `fixCapitalization`, `fixPunctuation`, `fixPunctuationFrequency`, `blockedWords`, `quickDisable`) while keeping code spans, mentions, and URLs intact. | `plugins::polish_wording::tests` (2), `plugin_hooks::polish_wording::tests` (1) |
| ProfileCollectionsAPI | not applicable | equicordplugins/_api/profileCollections.ts | thororen | API to add collections to the user profile panel like discords game collection. | Internal API so other plugins can add collection sections to the profile panel; nothing user-visible by itself. Ports that need such a section add it in their own code. |  |
| ProfileSets | ported | equicordplugins/profileSets/index.tsx | omaw, justjxke | Allows you to save and load different profile presets. | plugins/profile_sets.rs + plugin_hooks/profile_sets.rs + profile_editor.rs + profile_editor/panel.rs: saves and restores local profile presets (name, pronouns, bio, colors, avatar, banner) inside Edit Profiles (`avatarSize`). | `plugins::profile_sets::tests` (1), `plugin_hooks::profile_sets::tests` (1) |
| Questify | ported | equicordplugins/questify/index.tsx | Etorix | Enhance specific Quest features, disable annoyances, or completely remove Quests. | plugins/questify.rs + plugin_hooks/questify.rs + home.rs + discover.rs + quests.rs + quest_bar.rs + quest_activity_header.rs + quest_menu.rs + quest_promoted.rs + profile.rs + orb_wallet.rs + net.rs + dc-http: hides Quest promos, tabs, banners, bars, and profile badges; adds the server-rail Quest button with badge/pill indicators and context menu, Quest status grouping/sorting/hiding, sort/filter memory, tile restyling, claim deadlines, Orbs balance formatting, completion/new-quest notifications and alert sounds, and opt-in auto-complete (all off by default) for video, play, stream, and Activity achievement quests (`<app_id>.discordsays.com` via the Chromium client). `disableFriendsListPromo` and `disableMembersListPromo` are registered and kept idle until the main app renders Friends/Members list Quest promos. | `plugins::questify::tests` (8), `plugin_hooks::questify::tests` (3), `dc_http::tests::quest_activity_complete_*` (2), `net::tests::quest_activity_complete_flow_*` (1), `inert::tests` (quest/activity deny checks) |
| QuickReply | ported | plugins/quickReply/index.ts | fawn, V, pylix | Reply to (ctrl + up/down) and edit (ctrl + shift + up/down) messages via keybinds | plugin_hooks/quick_reply.rs, keyboard/focus.rs: Ctrl+Up and Ctrl+Down (Cmd on a Mac; not with Alt or the Windows key) reply to the previous or next message of the open channel and Ctrl+Shift+Up/Down edit the previous or next of your own, through the key layer before the official table (also while the composer has focus; left alone under a modal or settings layer). The first press takes the newest message, each next one steps from the message being replied to or edited (a reply or edit started another way counts too); past the newest the reply is cancelled or the edit ended. Deleted (MessageLogger), not replyable, ephemeral and unsent messages are passed over, and with ignoreBlockedAndIgnored those of blocked or ignored people. shouldMention sets the reply's mention (its Follow NoReplyMention choice mentions, as the original without that plugin, which is not built in). The composer takes focus for a reply, the edit box for an edit, and the list scrolls only when the message is out of view, without a flash. In a server channel where you cannot send, the key does nothing. | `the_keys_follow_the_original`, `steps_start_at_the_newest_and_end_past_either_side`, `should_mention_follows_its_three_choices`; replay by use with three injected messages: Ctrl+Up does nothing off; on it replies to the newest and then the one before, two Ctrl+Down cancel past the newest, Ctrl+Shift+Up edits your own message, shouldMention Disabled replies without the mention; the settings kept after a restart. Not by use: skipping blocked or ignored people's messages, the key in a channel without Send Messages. |
| QuickThemeSwitcher | ported | equicordplugins/quickThemeSwitcher.discordDesktop/index.tsx | prism | Quickly switch between themes using keyboard shortcuts. | plugins/quick_theme_switcher.rs + plugin_hooks/quick_theme_switcher.rs + settings/theme_state.rs + ui.rs: cycles built-in themes, client presets, and local JSON themes via Ctrl+Shift+Arrows (`includeLocal`, `includeOnline`, `sortOrder`, `autoRefresh`, `showNotifications`). | `plugins::quick_theme_switcher::tests` (2), `plugin_hooks::quick_theme_switcher::tests` (1) |
| RandomVoice | ported | equicordplugins/randomVoice/index.tsx | xijexo, omaw, thororen | Adds a button near mute to join a random voice channel. | plugins/random_voice.rs + plugin_hooks/random_voice.rs + ui.rs: adds a user panel button and keybind (`keybind`, `keybindEnabled`) to join random voice channels matching user, slot, limit, server, and state filters, plus `leaveEmpty`. | `plugins::random_voice::tests` (2), `plugin_hooks::random_voice::tests` (1) |
| ReactionTimestamps | ported | equicordplugins/reactionTimestamps/index.tsx | Kurt | Shows each reaction time in the reaction popout. | plugins/reaction_timestamps.rs + plugin_hooks/reaction_timestamps.rs + reactions_modal.rs + ui.rs: records live reaction timestamps from gateway dispatches and displays them in the reactions modal. | `plugins::reaction_timestamps::tests` (1), `plugin_hooks::reaction_timestamps::tests` (1) |
| RecentDMSwitcher | ported | equicordplugins/recentDMSwitcher/index.tsx | mmeta | Ctrl+Tab between most recently used DMs (Ctrl+Shift+Tab reverse) | plugins/recent_dm_switcher.rs + plugin_hooks/recent_dm_switcher.rs + home.rs + ui.rs: cycles recently opened 1:1 and group DMs on Ctrl+Tab / Ctrl+Shift+Tab with Alt+Tab overlay or toast feedback (`visualStyle`, `overlayMode`, `amountOfUsers`, `overlayRowLength`, `overlayShowAvatars`, `toastDurationMs`) and Clear RDMS History button. | `promotes_deduplicates_and_bounds_dm_history`, hooks `off_state_and_step_wrapping_follow_recent_dm_switcher` |
| RemixRevived | ported | equicordplugins/remix/index.tsx | MrDiamond, meowabyte | Revives Remix and brings it to Desktop | plugins/remix_revived.rs + plugin_hooks/remix_revived.rs + ui/uploads.rs + ui/lightbox.rs + ui/context_menu.rs + ui/menu.rs + ui.rs: native CPU pixel image markup editor (`Brush`, `Erase`, `Rectangle`, `Circle`, `Line`, `Arrow` with stroke/fill, interactive `Crop` overlay, color swatches & hex picker, size slider, and bounded undo) accessible from image menus, lightbox toolbar, and pending upload cards. | `plugins::remix_revived::tests` (1), `plugin_hooks::remix_revived::tests` (1) |
| RepeatMessages | ported | equicordplugins/repeatMessages/index.tsx | ✨Tolgchu✨, thororen | Allows you to repeat messages quickly. If you hold shift while clicking the Repeat option, it will reply to the message. | plugin_hooks/repeat_messages.rs + hover_bar.rs + menu.rs + ui.rs: adds Repeat hover button and context menu entry (Shift+click repeats as reply) with suppressed mentions. | `plugin_hooks::repeat_messages::tests` (1) |
| ReplaceGoogleSearch | ported | plugins/replaceGoogleSearch/index.tsx | Moxxie, Ethan | Replaces the Google search with different Engine(s) | plugins/replace_google_search.rs + plugin_hooks/replace_google_search.rs + actions.rs + menu.rs + context_menu.rs: replaces selected-text Search with Google with a configured search engine or multi-engine submenu (`replacementEngine`, `customEngineName`, `customEngineURL`). | `plugins::replace_google_search::tests` (1), `plugin_hooks::replace_google_search::tests` (1) |
| ReplyPingControl | ported | equicordplugins/replyPingControl/index.ts | ant0n, MrDiamond, Key | Control whether to always or never get pinged on message replies, with whitelist and blacklist features | plugin_hooks/reply_ping_control.rs: a new message (`MESSAGE_CREATE`) that someone else wrote in reply to a message of yours the store holds pings you or not by the plugin's rules: never from `replyPingBlacklist`, always from `replyPingWhitelist` or with `alwaysPingOnReply`, otherwise never (you join or leave its `mentions`). The original changes the message as the MessageStore receives it; here the event is changed before every store takes it, so the highlight, the badges and the notification agree. The whitelist box is not greyed out while `alwaysPingOnReply` is on (`disabled`). | `replies_ping_by_the_lists_and_the_switch`, `you_join_or_leave_the_mentions_once` |
| ReplyTimestamp | ported | plugins/replyTimestamp/index.tsx | Kyuuhachi | Shows a timestamp on replied-message previews | plugin_hooks/reply_timestamp.rs: a loaded reply preview starts, after its spine, with the replied message's time in 12px `--text-muted` with an 8px gap: the time alone on the reply's day (`LT`), the calendar otherwise ("Yesterday at", `L LT`). | `the_same_day_shows_the_time_and_others_the_calendar`; frames chat-off/rt-pin-on |
| ReviewDB | ported | plugins/reviewDB/index.tsx | mantikafasi, V | Review other users (Adds a new settings to profiles) | plugins/review_db.rs + plugin_hooks/review_db.rs + plugin_hooks/service_auth.rs + net.rs + ui/full_profile.rs + ui/profile_other.rs + ui/context_menu.rs + ui.rs: integrates ReviewDB OAuth sign-in, profile review sections, interactive review modal, voting, reporting, blocking, and unread review alerts. | `plugins::review_db::tests` (2), `plugin_hooks::review_db::tests` (1) |
| RichMagnetLinks | ported | equicordplugins/richMagnetLinks/index.tsx | cassie, mochie, secp192k1 | Renders magnet links like message links | plugins/rich_magnet_links.rs + plugin_hooks/rich_magnet_links.rs + message_colors.rs: parses `magnet:?` links into clickable inline chips displaying the decoded filename (`dn`) and tracker count. | `plugins::rich_magnet_links::tests` (1), `plugin_hooks::rich_magnet_links::tests` (1) |
| RichPresence | ported | equicordplugins/richPresence/index.tsx | vMohammad, AutumnVN, Crxa, SerStars, ZcraftElite, qouesm, RyanCaoDev, Prince527, creations, Star123451, dev0xz02 | Unified rich presence hub for AudioBookShelf, osu!, stats.fm, Jellyfin, Plex, Navidrome, and Gensokyo Radio. | plugins/rich_presence.rs + plugin_hooks/rich_presence.rs + net.rs + ui/running_games.rs: polls enabled providers (AudioBookShelf, osu!/tosu local WebSocket, Stats.fm, Jellyfin, Plex, Navidrome + Last.fm art fallback, Gensokyo Radio) off the UI thread and updates dedicated slot `u64::MAX - 2` (`enablePresence`) with a tabbed provider settings panel. | `plugins::rich_presence::tests` (2), `plugin_hooks::rich_presence::tests` (1) |
| RPCEditor | ported | equicordplugins/rpcEditor/index.tsx | nyako, nin0dev | Edit the type and content of any Rich Presence | plugins/rpc_editor.rs + plugin_hooks/rpc_editor.rs + running_games.rs: applies `replacedAppIds` override rules with placeholder expansion (`:name:`, `:details:`, `:state:`, `:large_image:`, `:large_text:`, `:small_image:`, `:small_text:`), `null` clearing, activity type changes, and asset/timestamp removal. | `plugins::rpc_editor::tests` (1), `plugin_hooks::rpc_editor::tests` (1) |
| SaveFavoriteGIFs | ported | equicordplugins/saveFavoriteGIFs/index.tsx | thororen | Export favorited GIF urls | plugins/save_favorite_gifs.rs + plugin_hooks/save_favorite_gifs.rs + plugin_commands.rs + gifs.rs: exports favorite GIF URLs via native save dialog (`/savegifs`, `/saveworkinggifs`, `showToolboxButton`, and settings card actions). | `plugins::save_favorite_gifs::tests` (1), `plugin_hooks::save_favorite_gifs::tests` (1) |
| ScheduledMessages | ported | equicordplugins/scheduledMessages/index.tsx | mmeta, prism | Schedule messages to be sent at a specific time or after a delay. | plugins/scheduled_messages.rs + plugin_hooks/scheduled_messages.rs + ui.rs: composer schedule toggle, time/delay modal, per-channel rate-limited background sender (`maxMessagesPerMinute`, `checkIntervalSeconds`), notifications, phantom chat rows, and queue manager dialog. | `rate_limit_caps_due_messages_per_channel`, `parses_relative_delays_and_minutes`, hooks `off_state_and_settings_validation` |
| ScreenRecorder | ported | equicordplugins/screenRecorder.equibop/index.tsx | AutumnVN | Adds an option to record your screen and upload the recording to the channel | plugin_hooks/screen_recorder.rs, plugins/screen_recorder.rs, composer_plus.rs, ui.rs: adds Start Recording / Stop Recording to the composer "+" attach menu, opens a source picker with system-audio toggle, captures H.264 video and 48 kHz stereo Opus audio via `dc_media::screen::Worker` + `dc_clips::audio::TrackEncoder`, muxes atomically into a playable MP4 via `dc_clips::mp4::write`, and attaches the recording to the active channel composer. GAP: outputs `.mp4` (H.264/Opus) rather than WebM (`MediaRecorder`). | plugins: `collector_writes_valid_mp4_from_h264_and_pcm`, hooks `plus_label_toggles_between_start_and_stop_only_while_on` |
| SecretRingToneEnabler | ported | plugins/secretRingTone/index.ts | Andrew-DLO, Fiery, RamziAH | Always play the secret version of the discord ringtone (except during special ringtone events) | plugin_hooks/secret_ringtone.rs + incoming_call.rs: replaces the regular incoming call ringtone (`onlySnow` or snowflake-seeded variants) with the secret ringtone audio variants. | `plugin_hooks::secret_ringtone::tests` (1) |
| SekaiStickers | ported | equicordplugins/sekaiStickers/index.tsx | Mai | Sekai Stickers built in discord originally from github.com/TheOriginalAyaka | plugins/sekai_stickers.rs + plugins/sekai_stickers_data.rs + plugin_hooks/sekai_stickers.rs + net.rs + ui.rs: adds the Kanade composer button and modal with 359 Project Sekai presets, `wuff` WOFF2-decompressed font and `tiny-skia`/`ttf-parser` stroked/curved text rendering, character picker, copy PNG, save PNG, and channel attach/send (`AutoCloseModal`). | `plugins::sekai_stickers::tests` (2), `plugin_hooks::sekai_stickers::tests` (1) |
| SendTimestamps | ported | plugins/sendTimestamps/index.tsx | V, \\\\GGTyler\\\\, Grzesiek11 | Send timestamps easily via chat box button & text shortcuts. Read the extended description! | plugins/outgoing_text.rs: with `replaceMessageContents`, a time in backticks in a message being sent (`` `17:59` ``, `` `3:51 PM` ``, `` `0:13PM` ``) becomes `<t:unix:t>` for that time today, or tomorrow once it has passed (`parseTime`), before WriteUpperCase. The chat bar button (calendar, "Insert Timestamp", before SilentMessageToggle's) opens the Timestamp Picker (plugin_hooks/send_timestamps.rs): a date and time field typed as `YYYY-MM-DD HH:MM` (the original's `datetime-local` input; empty is now), the nine formats as stamps in a three-column grid, the raw markdown, Copy (with its toast) and Insert (into the message box, with a space).' | `backticked_times_become_stamps_of_their_next_occurrence` |
| ServerSearch | ported | equicordplugins/serverSearch/index.tsx | camila314 | Navigate your servers better with a quick search button | plugin_hooks/server_search.rs, ui.rs: adds a Search button above the server rail separator (`ServerListRenderPosition.Above`) that opens the Quick Switcher. | hooks: `off_state_shows_no_server_search_button` |
| ShikiCodeblocks | ported | plugins/shikiCodeblocks.desktop/index.tsx | Vap0r1ze | Brings vscode-style codeblocks into Discord, powered by Shiki | plugins/shiki_codeblocks.rs + plugin_hooks/shiki_codeblocks.rs + net.rs + ui/code_copy.rs + ui.rs: styles fenced code blocks with bundled VS Code themes or downloaded `customTheme` JSON files, language headers (`tryHljs`), Copy button, optional devicon badges (`useDevIcon`), and `ignoredLanguages` opt-out. | `plugins::shiki_codeblocks::tests` (2), `plugin_hooks::shiki_codeblocks::tests` (1) |
| ShowAllMessageButtons | ported | plugins/showAllMessageButtons/index.ts | Nuckyz | Always show all message buttons no matter if you are holding the shift key or not. | plugin_hooks/show_all_message_buttons.rs, hover_bar.rs: the hover bar is the expanded one without Shift (`isExpanded` keeps its other conditions: no keyboard mode, no picker or menu of the bar open); `noShiftDelete` and `noShiftPin` make its Delete and Pin act at once, and `noQuickReacts` off keeps the quick reactions in it. | `the_bar_is_expanded_and_its_buttons_ask_nothing`; frames sam-off/sam-on |
| ShowBadgesInChat | ported | equicordplugins/showBadgesInChat/index.tsx | Inbestigator, krystalskullofficial | Shows the message author's badges beside their name in chat. | plugin_hooks/show_badges_in_chat.rs + message_header.rs + ui.rs: renders Discord profile flag badges (`showDiscordProfile`) and cached Nitro badges (`showDiscordNitro`) ordered by position beside author names in chat headers, with visibility controls in the plugin card. | `off_state_and_flag_decoding_follow_show_badges_in_chat` |
| ShowMessageEmbeds | ported | equicordplugins/showMessageEmbeds/index.tsx | Suffocate | Adds a context menu option to show embeds for links that don't have one | plugins/show_message_embeds.rs + plugin_hooks/show_message_embeds.rs + menu.rs: adds Show Embed / Remove Embed context actions normalizing YouTube/X/TikTok URLs and unfurling embeds via Discord. | `plugins::show_message_embeds::tests` (1), `plugin_hooks::show_message_embeds::tests` (1) |
| ShowMeYourName | ported | plugins/showMeYourName/index.tsx | Etorix, rini, TheKodeToad, sadan, prism, penguinwokrs | Display any permutation of custom nicknames, friend nicknames, server nicknames, display names, and usernames in chat. | plugins/show_me_your_name.rs + plugin_hooks/show_me_your_name.rs + ui.rs + home.rs + autocomplete.rs + voice.rs + reaction_tip.rs + full_profile.rs: template-based formatting (`includedNames`) and brightness/hex styling across messages, replies, mentions, member list, DMs, typing, autocomplete, profiles, voice, and reactions with custom nickname storage. | `template_fallbacks_and_deduplication_match_upstream`, `role_color_brightness_adjusts_cleanly`, hooks `off_state_disables_all_places_and_formatting` |
| ShowResourceChannels | native | equicordplugins/showResourceChannels/index.ts | VillainsRule | shows the channels hidden behind the server resources in the channel list | gravecord's channel list and `dc-state` never hide resource channels or check channel flag `1 << 7` (`IS_GUILD_RESOURCE_CHANNEL`), so resource channels always appear directly. |  |
| ShowRolesInChat | ported | equicordplugins/showRolesInChat/index.tsx | luca.beyer | Shows a user's highest role next to their name in chat messages. Hide/show specific roles in their context menu (right-click). | plugins/show_roles_in_chat.rs + plugin_hooks/show_roles_in_chat.rs + message_header.rs + context_menu.rs: shows the author's highest unexcluded role pill (`useRoleColor`, `showBots`) in message headers with role context menu actions to hide or unhide roles (`plugin-show-roles-in-chat-excluded`). | `plugins::show_roles_in_chat::tests` (1), `plugin_hooks::show_roles_in_chat::tests` (1) |
| ShowSongName | ported | equicordplugins/showSongName/index.tsx | prism | Shows song name instead of artist for Spotify activity | plugin_hooks/show_song_name.rs + presence.rs: displays the Spotify track title instead of the artist on presence status lines. | `plugin_hooks::show_song_name::tests` (1) |
| ShowTimeoutDuration | ported | plugins/showTimeoutDuration/index.tsx | V, Sqaaakoi | Shows how much longer a user's timeout will last, either in the timeout icon tooltip or next to it | plugins/show_timeout_duration.rs + plugin_hooks/show_timeout_duration.rs + message_header.rs: formats remaining timeout duration from `member.timeout_until` in timeout clock tooltips and optionally inline (`displayStyle`). | `plugins::show_timeout_duration::tests` (1), `plugin_hooks::show_timeout_duration::tests` (1) |
| SidebarChat | ported | equicordplugins/sidebarChat/index.tsx | Joona, justjxke | Open a channel or DM as a sidebar or a popout. | plugins/sidebar_chat.rs + plugin_hooks/sidebar_chat.rs + ui/context_menu.rs + ui.rs: opens any channel, thread, DM, or user DM in a docked resizable secondary chat sidebar or native floating popout window (`persistSidebar`, `persistPopoutWindows`, `popoutAlwaysOnTop`) with Swap, Popout, and inline messaging. | `plugins::sidebar_chat::tests` (1), `plugin_hooks::sidebar_chat::tests` (1) |
| Signature | ported | equicordplugins/signature/index.tsx | V, rini, Im_Banana, krystalskullofficial | Automated fingerprint/end text | plugins/signature.rs + plugin_hooks/signature.rs + plugin_commands.rs + context_menu.rs + ui.rs + plugins.rs: appends `textHeader` + `name` to sent messages (`isEnabled`), with composer bar icon (`showIcon`), composer menu toggle (`contextMenu`), and `/signature`. | `plugins::signature::tests` (1), `plugin_hooks::signature::tests` (1) |
| SilenceUsers | ported | equicordplugins/silenceUsers/index.ts | DKA | Silences @mention pings and server badge counts from specific users. Regular messages and DMs are untouched. | dc-state `Stores::silenced_author` + unread.rs + notifications.rs + plugins/silence_users.rs + plugin_hooks/silence_users.rs + context_menu.rs + ui.rs: suppresses mention badges and notifications for listed users (`mutedUserIds`) while leaving messages visible, with user/DM context menu toggles. | `plugins::silence_users::tests` (1), `plugin_hooks::silence_users::tests` (1) |
| SilentTyping | ported | plugins/silentTyping/index.tsx | V, rini, Im_Banana, Etorix | Hide that you are typing | plugin_hooks/silent_typing.rs: the typing notice (`startTyping`) is not sent where a location is explicitly disallowed (with `defaultHidden` everywhere but `disabledLocations`, else only `enabledLocations`; nowhere with `enabledGlobally` off) and not implicitly allowed (the voice channel you are in with `alwaysEnableInActiveVoiceChat`, or within the server or DM threshold after your last editable message). The chat bar button after SilentMessageToggle's (the keyboard at 1.2 times, struck through in `--status-danger` while typing is hidden here) shows where the rule comes from and runs the left, middle and right click actions (toggle globally, the channel or the server in the list, or open the plugin card). `chatContextMenu` adds the Silent Typing submenu before Send Message Button in the text area's menu with its six checks; `/silent-typing` toggles a location and sets the switches (its `chat-bar-indicators` option changes nothing, as in the original). `hideChatBoxTypingIndicators` empties the typing line and `hideDmListTypingIndicators` the DM and group rows' typing pills; `hideMembersListTypingIndicators` has nothing to hide, as the member list here draws no typing indicator. | `typing_is_hidden_everywhere_but_the_listed_places_by_default`, `voice_and_a_recent_message_allow_typing_for_a_while`, `the_button_and_toggles_follow_the_original`; frames st-on (the struck-through button), st-menu (the text area submenu) |
| Snowfall | ported | equicordplugins/snowfall/index.tsx | ZcraftElite, square | Let it snow on Discord | plugins/snowfall.rs + plugin_hooks/snowfall.rs + ui.rs: draws non-blocking falling snow particles over the viewport (`typeOfSnow`, `maxSize`, `speed`, `flakesPerSecond`). | `plugins::snowfall::tests` (1), `plugin_hooks::snowfall::tests` (1) |
| SongLink | ported | equicordplugins/songLink.desktop/index.tsx | nin0dev, NassCT | Adds streaming service buttons below song links | plugins/song_link.rs + plugin_hooks/song_link.rs + net.rs + ui.rs: resolves music URLs via song.link and displays quick platform links and metadata under messages (`servicesSettings`, `userCountry`, `includeMetadata`). | `plugins::song_link::tests` (2), `plugin_hooks::song_link::tests` (1) |
| SongSpotlight | ported | equicordplugins/songSpotlight.desktop/index.tsx | Nexpid | Show off songs on your profile | plugins/song_spotlight.rs + net.rs + net/song_spotlight.rs + plugin_hooks/song_spotlight.rs + plugin_hooks/service_auth.rs + ui/profile.rs + ui/profile_other.rs + ui/dm_profile.rs + ui/full_profile.rs + ui.rs: Discord OAuth2 sign-in and auto-refresh for `dc.songspotlight.nexpid.xyz`, native Spotify/Apple Music/SoundCloud/Tidal/song.link parsing and metadata cards, `dc-voice` audio preview playback, profile widgets, `Tab::SongSpotlight`, and song list manager (`collapseSongList`, `profileSongsLimit`, `previewVolume`). | `plugins::song_spotlight::tests` (2), `plugin_hooks::song_spotlight::tests` (1) |
| SortFriends | ported | plugins/sortFriendRequests/index.tsx | Megumin, gii | Sorts friend requests by date of receipt | plugins/sort_friends.rs + plugin_hooks/sort_friends.rs + friends.rs: sorts pending friend requests newest-first by `since` timestamp and appends receipt dates when `showDates` is enabled. | `plugins::sort_friends::tests` (1), `plugin_hooks::sort_friends::tests` (1) |
| SplitLargeMessages | ported | equicordplugins/splitLargeMessages/index.ts | Reycko, justjxke | Splits oversized messages into Discord-sized chunks before sending. | plugin_hooks/split_large_messages.rs, plugins/split_large_messages.rs, ui.rs: splits oversized composer messages at `newlines`, `spaces`, or `characters` UTF-16 boundaries up to the account limit, enforces `splitInSlowmode` / `slowmodeMax` (bypassed with Manage Messages / Manage Channels / Bypass Slowmode), delays chunks by `max(sendDelay, rateLimit + 250ms)`, and restores unsent chunks or copies to clipboard if interrupted. GAP: gravecord already allows pasting text without automatic `message.txt` conversion. | plugins: `splits_respect_newlines_spaces_character_limit_and_utf16_surrogates`, `slowmode_gate_and_delay_match_original`, hooks `off_state_leaves_submit_path_untouched_and_on_reads_settings` |
| StartupTimings | ported | plugins/startupTimings/index.tsx | Megumin | Adds Startup Timings to the Settings menu | plugins/startup_timings.rs + plugin_hooks/startup_timings.rs + start_trace.rs: captures startup trace timestamps and displays the timing breakdown with clipboard export in settings. | `plugins::startup_timings::tests` (1), `plugin_hooks::startup_timings::tests` (1) |
| StatusPresets | ported | equicordplugins/statusPresets/index.tsx | i am me | Allows you to remember your statuses and set them later | plugins/status_presets.rs + plugin_hooks/status_presets.rs + status_menu.rs: adds Keep to the Set Custom Status modal, a Presets submenu in the account status popout, and persistent preset management (`plugin-status-presets`) in the plugin card. | `imports_equicord_map_and_deduplicates_kept_presets`, hooks `off_state_disables_status_presets` |
| StatusWhileActive | ported | equicordplugins/statusWhileActive.desktop/index.ts | smuki | Automatically updates your online status when in a voice channel. | plugin_hooks/status_while_active.rs + voice.rs + ui.rs: saves your previous status and switches to `statusToSet` while connected to a voice channel, restoring the saved status when disconnecting. | `plugin_hooks::status_while_active::tests` (1) |
| StickerBlocker | ported | equicordplugins/stickerBlocker/index.tsx | Samwich | Allows you to block stickers from being displayed. | plugins/sticker_blocker.rs + plugin_hooks/sticker_blocker.rs + stickers.rs + menu.rs + context_menu.rs: blocks listed stickers (`blockedStickers`) in chat with configurable placeholder card (`showGif`, `showMessage`, `showButton`) and menu toggle actions. | `plugins::sticker_blocker::tests` (1), `plugin_hooks::sticker_blocker::tests` (1) |
| StickerPaste | ported | plugins/stickerPaste/index.ts | Im_Banana | Makes picking a sticker in the sticker picker insert it into the chatbox instead of instantly sending | plugin_hooks/sticker_paste.rs + stickers.rs: picking a sticker stages it in the composer pending sticker slot instead of sending immediately. | `plugin_hooks::sticker_paste::tests` (1) |
| StreamerModeOn | ported | plugins/streamerModeOnStream/index.ts | icedmarina | Automatically enables streamer mode when you start streaming in Discord | plugin_hooks/streamer_mode_on.rs + voice_video.rs: enables Streamer Mode when starting a Go Live stream and restores it when the stream ends. | `plugin_hooks::streamer_mode_on::tests` (1) |
| SurfaceClassesAPI | not applicable | equicordplugins/_api/surfaceClasses.ts | Benjii | API to add plugin-owned semantic data attributes and limited props to stable Discord layout surfaces. | Client-mod plumbing: adds data attributes and CSS class props to Discord layout surfaces so themes can target them; gravecord has no DOM or CSS to style. |  |
| TalkInReverse | ported | equicordplugins/talkInReverse/index.tsx | ✨Tolgchu✨ | Reverses the message content before sending it. | plugins/talk_in_reverse.rs + plugin_hooks/talk_in_reverse.rs + plugins.rs + ui.rs: adds a composer toggle button that reverses outgoing message text via `outgoing_send` when active. | `plugins::talk_in_reverse::tests` (1), `plugin_hooks::talk_in_reverse::tests` (1) |
| TextReplace | ported | plugins/textReplace/index.tsx | AutumnVN, TheKodeToad, Etorix, Ape, rot | Replace text in your messages. You can find pre-made rules in the #textreplace-rules channel in Vencord's Server | plugin_hooks/text_replace.rs, plugins/text_replace.rs, plugins.rs `outgoing_send`, ui.rs `content_colored`: applies `stringRules` (with space-padded edge-strip matching and `\n` escapes) and `regexRules` (`/pattern/flags` or plain global regexes with JS `$` replacement expansion) filtered by `onlyIfIncludes` and `scope` (`myMessages` on outgoing messages outside exempt support/rules channels, `othersMessages` on incoming messages by other authors, `allMessages` in the Rule Tester and everywhere); card adds Rule Tester, inline invalid-regex diagnostics, and Import/Export JSON. GAP: regexes run on Rust's linear-time `regex` engine (no look-around or backreferences; unsupported patterns show an error in the rule editor and are skipped). | plugins: `string_rules_pad_edges_and_respect_scope_and_only_if_includes`, `regex_rules_parse_flags_and_skip_unsupported_patterns`, `export_and_import_json_merge_non_empty_rules`, hooks `hooks_rewrite_only_when_on_and_respect_exempt_channels`, mods `list_editor_helpers_keep_an_empty_row_last_and_update_cleanly` |
| ThemeLibrary | not applicable | equicordplugins/themeLibrary/index.tsx | Fafa | A library of themes for Vencord. | Browses and installs community CSS themes from a web library. gravecord has no CSS injection; its own theme tokens and custom themes (client_theme.rs, custom_theme.rs) cannot take CSS themes. |  |
| TidalEmbeds | ported | equicordplugins/tidalEmbeds/index.tsx | vMohammad | Embeds TIDAL songs to make them playable in Discord. | plugin_hooks/tidal_embeds.rs + ui/embed.rs: embeds TIDAL track, album, playlist, video, and mix cards directly via the client web frame host. | `plugin_hooks::tidal_embeds::tests` (1) |
| Timezones | ported | equicordplugins/timezones/index.tsx | Syncxv, creations | Shows the local time of users in profiles and message headers | plugins/timezones.rs + plugin_hooks/timezones.rs + net.rs + ui.rs + ui/full_profile.rs + ui/profile_other.rs + ui/context_menu.rs: shows local times on message headers and profiles with database lookups and local per-user overrides (`showOwnTimezone`, `twentyFourHourFormat`, `showTimezoneInfo`, `showMessageHeaderTime`, `recipientTimezoneInDms`, `showProfileTime`, `useDatabase`, `preferDatabaseOverLocal`, `databaseUrl`, `showLocalTimezone`, `askedTimezone`). | `plugins::timezones::tests` (2), `plugin_hooks::timezones::tests` (1) |
| Title | ported | equicordplugins/title/index.ts | Kyuuhachi | Replaces the window title prefix | plugin_hooks/title.rs + main.rs + oauth.rs + ui.rs: replaces the default Gravecord window title prefix with the configured `title` text. | `plugin_hooks::title::tests` (1) |
| ToastNotifications | ported | equicordplugins/toastNotifications/index.tsx | Skully, Ethan, Buzzy | Show a pop-up toast notification, configurable for DMs, group, friends, or guild channels. | plugins/toast_notifications.rs + plugin_hooks/toast_notifications.rs + ui/notifications.rs + ui.rs: shows configurable in-window toast cards for DMs, groups, friends, and servers (`position`, `timeout`, `opacity`, `maxNotifications`, `disableInStreamerMode`, `respectDoNotDisturb`, `directMessages`, `groupMessages`, `friendServerNotifications`, `ignoreUsers`, `notifyFor`). | `plugins::toast_notifications::tests` (1), `plugin_hooks::toast_notifications::tests` (1) |
| ToggleVideoBind | ported | equicordplugins/toggleVideoBind/index.ts | mochie | Adds a customizable bind to toggle webcam. | plugins/toggle_video_bind.rs + plugin_hooks/toggle_video_bind.rs + ui.rs: toggles your call camera when `keyBind` is pressed with `reqCtrl`, `reqShift`, and `reqAlt`. | `plugins::toggle_video_bind::tests` (1), `plugin_hooks::toggle_video_bind::tests` (1) |
| ToneIndicators | ported | equicordplugins/toneIndicators/index.tsx | justjxke | Show tooltips for tone indicators like /srs, /gen, etc. in sent messages. | plugins/tone_indicators.rs + plugin_hooks/message_colors.rs + plugin_hooks/tone_indicators.rs + ui.rs: matches built-in and `customIndicators` tone tags with `prefix` and attaches hover tooltips explaining each tag. | `plugins::tone_indicators::tests` (1), `plugin_hooks::tone_indicators::tests` (1) |
| Translate | ported | plugins/translate/index.tsx | V, AshtonMemer, koish1 | Translate messages with Google Translate, DeepL or Kagi. | plugins/translate_ext.rs + plugin_hooks/translate.rs + net.rs + ui/menu.rs + ui/hover_bar.rs + ui.rs: translates received messages on demand and outgoing composer text automatically (`service`, `deeplApiKey`, `kagiSession`, `receivedInput`, `receivedOutput`, `sentInput`, `sentOutput`, `autoTranslate`, `showAutoTranslateTooltip`). | `plugins::translate_ext::tests` (1), `plugin_hooks::translate::tests` (1) |
| TriviaAI | planned | equicordplugins/triviaAI/index.tsx | yash | A plugin that helps you answer trivia questions using AI. | usefulness 1/5. Message menu entry Answer With AI sends the message text (and optionally images) to an AI API with the user's own key and shows the answer as a local note under the message. Keep it off by default; needs an API key setting and a local-only message annotation. |  |
| Unindent | ported | plugins/unindent/index.ts | V | Trims leading indentation from codeblocks | plugins/outgoing_text.rs: a code block is drawn without the indentation its lines share (tabs as four spaces), and a message being sent or edited has each fenced block of more than one line unindented below its first line (`onBeforeMessageSend`, `onBeforeMessageEdit`, after ClearURLs and MoreCommands). | `code_blocks_lose_their_shared_indent`; frames 80-off/81-on |
| UnitConverter | ported | equicordplugins/unitConverter/index.tsx | sadan | Converts metric units to Imperal units and vice versa | plugins/unit_converter.rs + plugin_hooks/unit_converter.rs + hover_bar.rs + menu.rs + ui.rs: parses metric and imperial units in messages (`myUnits`) and shows a dismissible conversion accessory bar under the message on click. | `plugins::unit_converter::tests` (1), `plugin_hooks::unit_converter::tests` (1) |
| UniversalMention | ported | equicordplugins/universalMention/index.tsx | justjxke | Mention any user, regardless of channel access. | plugin_hooks/universal_mention.rs + autocomplete.rs: expands `@` mention autocomplete candidates beyond the current channel to all known users (`globalMention`, `onlyDMUsers`). | `plugin_hooks::universal_mention::tests` (1) |
| UnreadCountBadge | ported | equicordplugins/unreadBadgeCount/index.tsx | Joona | Shows unread message count badges on channels in the channel list | plugins/unread_count_badge.rs + plugin_hooks/unread_count_badge.rs + ui.rs + threads.rs + unread.rs + mark_read.rs + context_menu.rs: tracks unread counts across creates, deletes, and acks and renders numeric badges on channel and thread rows (`showOnMutedChannels`, `notificationCountLimit`). | `plugins::unread_count_badge::tests` (2), `plugin_hooks::unread_count_badge::tests` (1) |
| UnsuppressEmbeds | ported | plugins/unsuppressEmbeds/index.tsx | rad, HypedDomi | Allows you to unsuppress embeds in messages | plugin_hooks/unsuppress_embeds.rs + menu.rs: adds Unsuppress Embeds / Suppress Embeds to the message context menu (`PATCH` flags bit `1 << 2`) for own messages or moderators. | `plugin_hooks::unsuppress_embeds::tests` (1) |
| UrlHighlighter | ported | equicordplugins/urlHighlighter/index.tsx | prism | Highlights URLs in messages that match your patterns. | plugins/url_highlighter.rs + plugin_hooks/url_highlighter.rs + embed.rs + ui.rs: highlights URLs matching glob `patterns` (`boldUrls`, `highlightEmbeds`). | `plugins::url_highlighter::tests` (1), `plugin_hooks::url_highlighter::tests` (1) |
| UserpluginInstaller | not applicable | equicordplugins/userpluginInstaller.dev/index.tsx | nin0dev | Install userplugins with a simple button click | Installs Equicord userplugins (git-cloned JS source) from a channel button; gravecord plugins are compiled in Rust, so there is nothing to install or update at runtime. |  |
| UserVoiceShow | ported | plugins/userVoiceShow/index.tsx | Nuckyz, LordElias, omaw | Shows an indicator when a user is in a Voice Channel | plugin_hooks/user_voice_show.rs: a speaker after the name of someone in a voice channel you may see, in the member list and the DM list (`showInMemberList`), message headers (`showInMessages`) and after the name in the DM sidebar's profile, the profile popout and the full profile (`showInUserProfileModal`): the locked speaker where you may not connect, else deafened, muted or plain by their state, 16px in `--interactive-icon-default` (hover `-hover`); its tooltip "In Voice Chat", the channel, the speaker and the avatars of who is in it (at most 13); a click opens the channel after 250 ms, a double click joins it (or "You cannot join the user's Voice Channel"). GAP: the Friends list button. | `places_follow_their_switches_and_the_glyph_its_state`; frames uvs-off/uvs-on |
| VcNarrator | ported | plugins/vcNarrator/index.tsx | V | Announces when users join, leave, or move voice channels via narrator | plugins/vc_narrator.rs + plugin_hooks/vc_narrator.rs + speech.rs + ui/voice.rs: speaks voice join, leave, move, mute, unmute, deafen, and undeafen events via `speech.rs` (`Speech::speak_with` / `RefreshVoices`) with volume, rate, `sayOwnName`, `latinOnly`, custom message templates, and voice preview/refresh actions. | `plugins::vc_narrator::tests` (1), `plugin_hooks::vc_narrator::tests` (1) |
| VCPanelSettings | ported | equicordplugins/vcPanelSettings/index.tsx | nin0dev | Control voice settings right from the voice panel | plugin_hooks/vc_panel_settings.rs + voice.rs: renders collapsible output/input volume sliders and output/input/camera selectors in the voice panel with configurable visibility, default collapse (`uncollapseSettingsByDefault`), and headers. | `off_state_and_defaults_follow_vc_panel_settings` |
| VesktopPatches | not applicable | plugins/_core/vesktopPatches.vesktop.tsx | V | Contains patches for Vesktop and Equibop | Fixes for the Vesktop and Equibop Electron shells (title bar, Wayland, tray); gravecord is not those shells. |  |
| ViewRaw | ported | plugins/viewRaw/index.tsx | King Fish, V, rad, lillith <3 | Copy and view the raw content/data of any message, channel or guild | plugins/view_raw.rs + plugin_hooks/view_raw.rs + hover_bar.rs + menu.rs + context_menu.rs + ui.rs: adds a modal raw-JSON inspector and copy actions for messages (`clickMethod`, `messageContextMenu`), channels, DMs, and servers (`sortKeys`, `stripSensitiveData`). | `plugins::view_raw::tests` (2), `plugin_hooks::view_raw::tests` (1) |
| VoiceButtons | ported | equicordplugins/voiceButtons/index.tsx | nicola02nb, omaw | Quickly DM, mute, or deafen any user right from the voice-call panel. | plugin_hooks/voice_buttons.rs + voice.rs: renders quick DM chat, local or server mute, and deafen buttons on voice channel participant rows with configurable placement, naming, and self-button modes. | `plugin_hooks::voice_buttons::tests` (1) |
| VoiceChannelLog | ported | equicordplugins/voiceChannelLog/index.tsx | Sqaaakoi, thororen, verticalsync., Moxxie, fres, Amy | Logs voice channel activity including joins, leaves, soundboard, mute, camera, screenshare, and more. | plugins/voice_channel_log.rs + plugin_hooks/voice_channel_log.rs + ui.rs + soundboard.rs + context_menu.rs: records voice joins, leaves, moves, mute/deafen, camera, screenshare, stage requests, and soundboard effects (`logJoinLeave`, `logSoundboard`, `logMuteDeafen`, `logVideo`, `logStream`, `logActivity`, `ignoreBlockedUsers`, `soundboardFileType`, `soundboardVolume`) with header/channel menu viewer and audio preview/save. | `plugins::voice_channel_log::tests` (1), `plugin_hooks::voice_channel_log::tests` (1) |
| VoiceChatDoubleClick | ported | plugins/vcDoubleClick/index.ts | V, D3SOX, sadan | Join voice chats via double click instead of single click | plugin_hooks/voice_chat_double_click.rs: a voice or stage channel's row in the channel list joins on the second click within 500 ms (`schedule`), at once when you are already in it; the count is per channel. A mention of a voice or stage channel in a message also acts on the second click (`shouldRunOnClick`, a second click within 500 ms here), and the Active Now section's channel name opens the channel without joining it (`goToChannel`). | `the_second_click_within_half_a_second_joins` |
| VoiceChatUtilities | ported | equicordplugins/voiceChatUtils/index.tsx | D3SOX, nickwoah | This plugin allows you to perform multiple actions on an entire channel (move, mute, disconnect, etc.) (originally by dutake) | plugin_hooks/voice_chat_utilities.rs + context_menu.rs: adds a "Voice Tools" submenu on populated voice and stage channels to mention, mute, deafen, disconnect, or move members (`waitAfter`, `waitSeconds`). | `plugin_hooks::voice_chat_utilities::tests` (1) |
| VoiceJoinMessages | ported | equicordplugins/voiceJoinMessages/index.ts | Sqaaakoi, thororen | Recieve client-side ephemeral messages when your friends join voice channels | plugins/voice_join_messages.rs + plugin_hooks/voice_join_messages.rs + ui.rs: emits local ephemeral DM notices when filtered friends join voice channels with optional channel member lists and counts. | `plugins::voice_join_messages::tests` (1), `plugin_hooks::voice_join_messages::tests` (1) |
| VoiceMessagesInBackground | ported | equicordplugins/voiceMessagesInBackground/index.tsx | ELJoOker | Keeps voice messages playing across chats with a synchronized mini player. | plugin_hooks/voice_messages_in_background.rs + voice_message.rs + ui.rs: keeps voice message audio playing across channel switches with a header mini player for pause/resume, jump to message, and stop. | `plugin_hooks::voice_messages_in_background::tests` (1) |
| VoiceRejoin | ported | equicordplugins/voiceRejoin/index.tsx | omaw, Key | Rejoins DM/Server call automatically when restarting Discord. | plugins/voice_rejoin.rs + plugin_hooks/voice_rejoin.rs + voice.rs + ui.rs: persists active voice channel state across abrupt disconnects or restarts (`rejoinDelay`, `rejoinTimeout`, `applyOnlyToDms`, `preventReconnectIfCallEnded`) and automatically rejoins when eligible. | `plugins::voice_rejoin::tests` (1), `plugin_hooks::voice_rejoin::tests` (1) |
| WaitForSlot | ported | equicordplugins/waitForSlot/index.tsx | omaw, prism | Automatically join a full voice channel when a slot opens. | plugin_hooks/wait_for_slot.rs + context_menu.rs + voice.rs + plugin_notifications.rs + ui.rs: queues on full limited voice channels, notifies with optional sound (`notificationSound`), and joins when a slot opens (`autoJoin`). | `plugin_hooks::wait_for_slot::tests` (1) |
| WebpackTarball | not applicable | equicordplugins/webpackTarball/index.tsx | Kyuuhachi | Converts Discord's webpack sources into a tarball. | A developer tool that exports Discord webpack modules as a tarball for mod authors; gravecord has no webpack. |  |
| WebPWA | not applicable | plugins/webPWA.browser/index.tsx | ThaUnknown_ | Makes Discord installable as an App (PWA). Enables notification badges, global key-binds and Discord's custom title bar. | Makes the Discord web app installable as a PWA; gravecord is already a native installed app. |  |
| WebRichPresence | native | plugins/arRPC.web/index.tsx | Ducko | Client plugin for arRPC to enable RPC on Discord Web (experimental) | gravecord detects games and takes local RPC activity itself (ui/running_games.rs, dc_rpc), which is what this plugin adds to Discord Web through arRPC. |  |
| WebScreenShare | native | plugins/webScreenShare.browser/index.tsx | ThaUnknown_ | Adds a screenshare options menu. Allows for changing resolution, framerate, encoding hints, and system audio settings. | gravecord's own Go Live flow (ui/go_live.rs) offers the resolution, frame rate and audio choices the plugin adds to the browser's screen share; the content hint is a browser WebRTC flag with no counterpart. |  |
| WhitelistedEmojis | ported | equicordplugins/whitelistedEmojis/index.tsx | creations | Adds the ability to disable all message emojis except for a whitelisted set. | plugins/whitelisted_emojis.rs + plugin_hooks/whitelisted_emojis.rs + picker.rs + autocomplete.rs + context_menu.rs: filters picker categories, search, and autocomplete by the persisted whitelist (`defaultEmojis`, `serverEmojis`, `disableToasts`) with context menu toggles and JSON import/export/reset in settings. | `plugins::whitelisted_emojis::tests` (1), `plugin_hooks::whitelisted_emojis::tests` (1) |
| WhosWatching | ported | equicordplugins/whosWatching/index.tsx | fres, thororen | Hover over the screenshare icon to view what users are watching your stream | plugin_hooks/whos_watching.rs + voice.rs: shows active stream spectators on hover over the stream icon and in a clickable avatar row below the stream panel (`showPanel`). | `plugin_hooks::whos_watching::tests` (1) |
| WigglyText | ported | equicordplugins/wigglyText/index.tsx | Nexpid | Adds a new markdown formatting that makes text wiggly. | plugins/wiggly_text.rs + plugin_hooks/wiggly_text.rs + message_colors.rs + inline.rs: animates `<~text~>`, `^~text~^`, and `)~text~(` segments per glyph according to `intensity` (honoring reduced motion). | `plugins::wiggly_text::tests` (1), `plugin_hooks::wiggly_text::tests` (1) |
| WriteUpperCase | ported | equicordplugins/writeUpperCase/index.ts | Samwich, krystalskullofficial | Changes the first Letter of each Sentence in Message Inputs to Uppercase | plugins/outgoing_text.rs: a message being sent (not an edit) has each sentence (split after `.`, `!` or `?` and any closing quotes or brackets) start with a capital unless it starts with one of `blockedWords` (split at ", ", ignoring case). | `sentences_start_with_a_capital` |
| XSOverlay | ported | plugins/xsOverlay/index.tsx | nyako | Forwards discord notifications to XSOverlay, for easy viewing in VR | plugins/xs_overlay.rs + plugin_hooks/xs_overlay.rs + net.rs + ui/notifications.rs + ui/incoming_call.rs: forwards DM, group, server, bot, and incoming call notifications to local XSOverlay VR over UDP or WebSocket. | `plugins::xs_overlay::tests` (2), `plugin_hooks::xs_overlay::tests` (1) |

## Settings of the ported plugins

Every setting of each original (`definePluginSettings`), its type and default there, and what it does here.

| plugin | setting | type | default (original) | here |
| - | - | - | - | - |
| AccountPanelServerProfile | `prioritizeServerProfile` | BOOLEAN | `false` | ported |
| AlwaysAnimate | `icons` | BOOLEAN | `true` | ported |
| AlwaysAnimate | `statusEmojis` | BOOLEAN | `true` | nothing to act on yet: the app draws every custom status emoji as a still picture (the pinned client's member list plays an animated one), so there is nothing playing to force |
| AlwaysAnimate | `serverBanners` | BOOLEAN | `true` | nothing to act on yet: the channel list header does not draw the server's banner yet, so there is no banner to play |
| AlwaysAnimate | `nameplates` | BOOLEAN | `true` | ported |
| AlwaysAnimate | `roleGradients` | BOOLEAN | `true` | ported |
| AlwaysTrust | `domain` | BOOLEAN | `true` | ported |
| AlwaysTrust | `file` | BOOLEAN | `true` | nothing to act on yet: the app does not show the pinned client's "Potentially Dangerous Download" dialog yet (module 432518, opened from module 889558), so there is no dialog to remove |
| AlwaysTrust | `noDeleteSafety` | BOOLEAN | `true` | ported |
| AlwaysTrust | `confirmModal` | BOOLEAN | `true` | ported |
| AnonymiseFileNames | `anonymiseByDefault` | BOOLEAN | `true` | ported |
| AnonymiseFileNames | `spoilerMessages` | BOOLEAN | `false` | ported |
| AnonymiseFileNames | `method` | SELECT | `Methods.Random` | ported |
| AnonymiseFileNames | `randomisedLength` | NUMBER | `7` | ported |
| AnonymiseFileNames | `consistent` | STRING | `"image"` | ported |
| AnonymiseFileNames | `dateFormat` | STRING | `"YYYY-MM-DD_HH-mm-ss-SSS"` | ported |
| BetterActivities | `memberList` | BOOLEAN | `true` | ported |
| BetterActivities | `iconSize` | SLIDER | `15` | ported |
| BetterActivities | `specialFirst` | BOOLEAN | `true` | ported |
| BetterActivities | `renderGifs` | BOOLEAN | `true` | ported |
| BetterActivities | `removeGameActivityStatus` | BOOLEAN | `false` | ported |
| BetterActivities | `divider` | COMPONENT | `` | not ported: a 1px line between the member list and the popout settings in the plugin card (a COMPONENT, no value); the card here lists the settings without it. |
| BetterActivities | `userPopout` | BOOLEAN | `true` | ported |
| BetterActivities | `hideTooltip` | BOOLEAN | `true` | ported |
| BetterActivities | `allActivitiesStyle` | SELECT | `true` | ported |
| BetterAudioPlayer | `oscilloscope` | BOOLEAN | `true` | ported |
| BetterAudioPlayer | `spectrograph` | BOOLEAN | `true` | ported |
| BetterAudioPlayer | `oscilloscopeSolidColor` | BOOLEAN | `false` | ported |
| BetterAudioPlayer | `oscilloscopeColor` | STRING | `"255` | ported |
| BetterAudioPlayer | `spectrographSolidColor` | BOOLEAN | `false` | ported |
| BetterAudioPlayer | `spectrographColor` | STRING | `"33` | ported |
| BetterCommands | `autoFillArguments` | BOOLEAN | `true` | nothing to act on yet: the app's command flow already asks every option in turn, optional ones too, so there is nothing more to fill |
| BetterFolders | `sidebar` | BOOLEAN | `true` | ported |
| BetterFolders | `sidebarAnim` | BOOLEAN | `true` | ported |
| BetterFolders | `closeAllFolders` | BOOLEAN | `false` | ported |
| BetterFolders | `closeAllHomeButton` | BOOLEAN | `false` | ported |
| BetterFolders | `closeOthers` | BOOLEAN | `false` | ported |
| BetterFolders | `closeServerFolder` | BOOLEAN | `false` | ported |
| BetterFolders | `forceOpen` | BOOLEAN | `false` | ported |
| BetterFolders | `keepIcons` | BOOLEAN | `false` | ported |
| BetterFolders | `showFolderIcon` | SELECT | `FolderIconDisplay.Always` | ported |
| BetterForwards | `resendOnFail` | BOOLEAN | `true` | ported |
| BetterForwards | `forwardPreface` | SELECT | `">"` | ported |
| BetterForwards | `dontFollowForwards` | BOOLEAN | `false` | ported |
| BetterForwards | `selfForward` | BOOLEAN | `false` | ported |
| BetterQuickReact | `reactionCount` | NUMBER | `5` | ported |
| BetterQuickReact | `frequentEmojis` | BOOLEAN | `true` | ported |
| BetterQuickReact | `rows` | SLIDER | `2` | ported |
| BetterQuickReact | `columns` | SLIDER | `4` | ported |
| BetterQuickReact | `compactMode` | BOOLEAN | `false` | ported |
| BetterQuickReact | `scroll` | BOOLEAN | `true` | ported |
| BetterRoleContext | `roleIconFileFormat` | SELECT | `"png"` | ported |
| BetterRoleDot | `bothStyles` | BOOLEAN | `false` | ported |
| BetterRoleDot | `copyRoleColorInProfilePopout` | BOOLEAN | `false` | ported |
| BypassStatus | `guilds` | STRING | `""` | ported |
| BypassStatus | `channels` | STRING | `""` | ported |
| BypassStatus | `users` | STRING | `""` | ported |
| BypassStatus | `allowOutsideOfDms` | BOOLEAN | `` | ported |
| BypassStatus | `notificationSound` | BOOLEAN | `true` | ported |
| BypassStatus | `respectSilentPings` | BOOLEAN | `true` | ported |
| BypassStatus | `statusToUse` | SELECT | `"dnd"` | ported |
| CallTimer | `format` | SELECT | `"stopwatch"` | ported |
| CallTimer | `allCallTimers` | BOOLEAN | `false` | ported |
| CallTimer | `showWithoutHover` | BOOLEAN | `false` | ported |
| CallTimer | `showRoleColor` | BOOLEAN | `false` | ported |
| CallTimer | `trackSelf` | BOOLEAN | `false` | ported |
| CallTimer | `showSeconds` | BOOLEAN | `false` | ported |
| CallTimer | `watchLargeGuilds` | BOOLEAN | `false` | nothing to act on yet: the original subscribes to every server's events for it (`GUILD_SUBSCRIPTIONS_FLUSH`); plugin code sends nothing, so times come from the voice states the app already receives |
| ClipsEnhancements | `richPresenceTagging` | SELECT | `"whenMatched"` | ported |
| ClipsEnhancements | `clipsLink` | COMPONENT | `` | ported as the plugin card's own section: the button that opens Clips settings, not a setting. |
| CustomRPC | `enablePresence` | BOOLEAN | `true` | ported |
| CustomRPC | `config` | COMPONENT | `` | ported as the plugin card's own section: the RPC form (notices, presets, every field), not a setting. |
| CustomRPC | `appID` | PRIVATE | `` | ported |
| CustomRPC | `appName` | PRIVATE | `` | ported |
| CustomRPC | `details` | PRIVATE | `` | ported |
| CustomRPC | `detailsURL` | PRIVATE | `` | ported |
| CustomRPC | `state` | PRIVATE | `` | ported |
| CustomRPC | `stateURL` | PRIVATE | `` | ported |
| CustomRPC | `type` | PRIVATE | `` | ported |
| CustomRPC | `streamLink` | PRIVATE | `` | ported |
| CustomRPC | `timestampMode` | PRIVATE | `` | ported |
| CustomRPC | `startTime` | PRIVATE | `` | ported |
| CustomRPC | `endTime` | PRIVATE | `` | ported |
| CustomRPC | `imageBig` | PRIVATE | `` | ported |
| CustomRPC | `imageBigURL` | PRIVATE | `` | ported |
| CustomRPC | `imageBigTooltip` | PRIVATE | `` | ported |
| CustomRPC | `imageSmall` | PRIVATE | `` | ported |
| CustomRPC | `imageSmallURL` | PRIVATE | `` | ported |
| CustomRPC | `imageSmallTooltip` | PRIVATE | `` | ported |
| CustomRPC | `buttonOneText` | PRIVATE | `` | ported |
| CustomRPC | `buttonOneURL` | PRIVATE | `` | ported |
| CustomRPC | `buttonTwoText` | PRIVATE | `` | ported |
| CustomRPC | `buttonTwoURL` | PRIVATE | `` | ported |
| CustomRPC | `partySize` | PRIVATE | `` | ported |
| CustomRPC | `partyMaxSize` | PRIVATE | `` | ported |
| Decor | `changeDecoration` | COMPONENT | `` | ported as the plugin card's own section (DecorSection: Change Decoration, Remove Decoration, the Profiles link), not a setting. |
| Decor | `baseUrl` | STRING | `"https://decor.fieryflames.dev"` | ported |
| Decor | `agreedToGuidelines` | BOOLEAN | `false` | ported |
| DownloadAllAttachments | `downloadAllFileTypes` | BOOLEAN | `false` | ported |
| Experiments | `toolbarDevMenu` | BOOLEAN | `false` | not ported: not ported: it swaps the chat header's Help button for Discord's developer menu (`staff-help-popout`), whose rows open the Developer Options page and overrides that are not ported (GAP). |
| ExpressionCloner | `editAndDelete` | BOOLEAN | `true` | ported |
| ExpressionCloner | `stickerCopyAndOpen` | BOOLEAN | `true` | ported |
| ExpressionCloner | `recents` | BOOLEAN | `true` | ported |
| FavoriteEmojiFirst | `aliases` | COMPONENT | `` | not ported: not ported yet: the emoji alias editor (Set Alias in the emoji menus, this list, `:alias:` written out on send and offered in the autocomplete) is the next step of this port. |
| FavoriteEmojiFirst | `clearAll` | COMPONENT | `` | not ported: not ported yet: comes with the alias editor (see aliases). |
| FixImagesQuality | `originalImagesInChat` | BOOLEAN | `false` | ported |
| FixYoutubeEmbeds | `fixBlockedEmbeds` | BOOLEAN | `true` | ported |
| FixYoutubeEmbeds | `blockAds` | BOOLEAN | `true` | ported |
| FixYoutubeEmbeds | `youtubeDescription` | BOOLEAN | `false` | ported |
| GameActivityToggle | `oldIcon` | BOOLEAN | `false` | ported |
| GameActivityToggle | `location` | SELECT | `"PANEL"` | nothing to act on yet: the original only reads it while EquicordToolbox is on, which is not ported; the button stays next to Mute/Deafen as with the default |
| GifMaker | `lastWidth` | NUMBER | `DEFAULT_OPTIONS.width` | ported |
| GifMaker | `lastHeight` | NUMBER | `DEFAULT_OPTIONS.height` | ported |
| GifMaker | `lastCaptionMode` | STRING | `DEFAULT_OPTIONS.captionMode` | ported |
| GifMaker | `lastCaptionText` | STRING | `DEFAULT_OPTIONS.captionText` | ported |
| GifMaker | `lastCaptionSize` | NUMBER | `DEFAULT_OPTIONS.captionSize` | ported |
| GifMaker | `lastFontFamily` | STRING | `DEFAULT_OPTIONS.fontFamily` | not ported: not ported: the font list is Google Fonts' metadata and font files, fetched from fonts.google.com at start; plugin code sends no requests and the app has none of them, so the caption is set in the app's own gg sans. |
| GifMaker | `lastBubbleTipBase` | NUMBER | `DEFAULT_OPTIONS.bubbleTipBase` | ported |
| GifMaker | `maxWidth` | NUMBER | `1024` | ported |
| GifMaker | `maxHeight` | NUMBER | `576` | ported |
| GlobalBadges | `apiUrl` | STRING | `"https://badges.equicord.org/"` | ported |
| GlobalBadges | `apiUrlPermission` | COMPONENT | `` | not ported: not ported: the desktop client's content security policy notice (Allow Host); this client reaches any host. |
| GlobalBadges | `showClientMods` | COMPONENT | `` | ported as the sixteen Show switches it edits, listed one by one instead of one multi-select. |
| GlobalBadges | `showCustom` | BOOLEAN | `true` | ported |
| GlobalBadges | `showNekocord` | BOOLEAN | `true` | ported |
| GlobalBadges | `showReviewDB` | BOOLEAN | `true` | ported |
| GlobalBadges | `showAero` | BOOLEAN | `true` | ported |
| GlobalBadges | `showAliucord` | BOOLEAN | `true` | ported |
| GlobalBadges | `showRaincord` | BOOLEAN | `true` | ported |
| GlobalBadges | `showVelocity` | BOOLEAN | `true` | ported |
| GlobalBadges | `showEnmity` | BOOLEAN | `true` | ported |
| GlobalBadges | `showPaicord` | BOOLEAN | `true` | ported |
| GlobalBadges | `showBunny` | BOOLEAN | `true` | ported |
| GlobalBadges | `showGooseMod` | BOOLEAN | `true` | ported |
| GlobalBadges | `showReplugged` | BOOLEAN | `true` | ported |
| GlobalBadges | `showBetterDiscord` | BOOLEAN | `true` | ported |
| GlobalBadges | `showVendroidEnhanced` | BOOLEAN | `true` | ported |
| GlobalBadges | `showRevenge` | BOOLEAN | `true` | ported |
| GlobalBadges | `showReCord` | BOOLEAN | `true` | ported |
| GreetStickerPicker | `greetMode` | SELECT | `GreetMode.Greet` | ported |
| IgnoreActivities | `importCustomRPC` | COMPONENT | `` | not ported: not applicable yet: it copies CustomRPC's application id, and CustomRPC is not ported. |
| IgnoreActivities | `listMode` | SELECT | `FilterMode.Whitelist` | ported |
| IgnoreActivities | `idsList` | COMPONENT | `""` | ported |
| IgnoreActivities | `ignorePlaying` | BOOLEAN | `false` | ported |
| IgnoreActivities | `ignoreStreaming` | BOOLEAN | `false` | ported |
| IgnoreActivities | `ignoreListening` | BOOLEAN | `false` | ported |
| IgnoreActivities | `ignoreWatching` | BOOLEAN | `false` | ported |
| IgnoreActivities | `ignoreCompeting` | BOOLEAN | `false` | ported |
| IgnoreActivities | `ignoredActivities` | CUSTOM | `[] as IgnoredActivity[]` | not ported: kept apart from the settings (storage key plugin-ignore-activities), written by the Enable Activity check of a registered game. |
| ImageZoom | `saveZoomValues` | BOOLEAN | `true` | ported |
| ImageZoom | `invertScroll` | BOOLEAN | `true` | ported |
| ImageZoom | `nearestNeighbour` | BOOLEAN | `false` | nothing to act on yet: the renderer samples pictures smoothly and has no pixelated mode yet, so the lens cannot switch to nearest neighbour |
| ImageZoom | `square` | BOOLEAN | `false` | ported |
| ImageZoom | `zoom` | SLIDER | `2` | ported |
| ImageZoom | `size` | SLIDER | `100` | ported |
| ImageZoom | `zoomSpeed` | SLIDER | `0.5` | ported |
| LimitlessScreenshare | `maxFPS` | NUMBER | `120` | ported |
| LimitlessScreenshare | `fpsComponent` | COMPONENT | `` | ported as the plugin card's own section (Frame rate presets: chips with Delete and the add box), not a setting. |
| LimitlessScreenshare | `maxResolution` | NUMBER | `1080` | ported |
| LimitlessScreenshare | `resolutionComponent` | COMPONENT | `` | ported as the plugin card's own section (Resolution presets), not a setting. |
| LimitlessScreenshare | `roundResolution` | BOOLEAN | `false` | ported |
| LimitlessScreenshare | `resolutions` | CUSTOM | `[{ label: "480p"` | not ported: kept apart from the settings (storage key plugin-limitless-screenshare, the original's {label, value} list), written by the card's section. |
| LimitlessScreenshare | `fpss` | CUSTOM | `[{ label: "15fps"` | not ported: kept apart from the settings (storage key plugin-limitless-screenshare), written by the card's section. |
| MemberCount | `toolTip` | BOOLEAN | `true` | ported |
| MemberCount | `memberList` | BOOLEAN | `true` | ported |
| MemberCount | `voiceActivity` | BOOLEAN | `true` | ported |
| MessageClickActions | `singleClickAction` | SELECT | `"DELETE"` | ported |
| MessageClickActions | `singleClickModifier` | SELECT | `"BACKSPACE"` | ported |
| MessageClickActions | `singleClickOthersAction` | SELECT | `"DELETE"` | ported |
| MessageClickActions | `singleClickOthersModifier` | SELECT | `"BACKSPACE"` | ported |
| MessageClickActions | `doubleClickAction` | SELECT | `"EDIT"` | ported |
| MessageClickActions | `doubleClickOthersAction` | SELECT | `"REPLY"` | ported |
| MessageClickActions | `doubleClickModifier` | SELECT | `"NONE"` | ported |
| MessageClickActions | `tripleClickAction` | SELECT | `"REACT"` | ported |
| MessageClickActions | `tripleClickModifier` | SELECT | `"NONE"` | ported |
| MessageClickActions | `reactEmoji` | COMPONENT | `"💀"` | ported |
| MessageClickActions | `addAdditionalReacts` | BOOLEAN | `false` | ported |
| MessageClickActions | `additionalReactEmojis` | COMPONENT | `""` | ported |
| MessageClickActions | `disableInDms` | BOOLEAN | `false` | ported |
| MessageClickActions | `disableInSystemDms` | BOOLEAN | `true` | ported |
| MessageClickActions | `clickTimeout` | NUMBER | `300` | ported |
| MessageClickActions | `doubleClickHoldThreshold` | NUMBER | `150` | ported |
| MessageClickActions | `deferDoubleClickForTriple` | BOOLEAN | `false` | ported |
| MessageClickActions | `selectionHoldTimeout` | NUMBER | `300` | ported |
| MessageClickActions | `quoteWithReply` | BOOLEAN | `true` | ported |
| MessageClickActions | `useSelectionForQuote` | BOOLEAN | `false` | ported |
| MessageLogger | `deleteStyle` | SELECT | `"text"` | ported |
| MessageLogger | `logDeletes` | BOOLEAN | `true` | ported |
| MessageLogger | `collapseDeleted` | BOOLEAN | `false` | ported |
| MessageLogger | `logEdits` | BOOLEAN | `true` | ported |
| MessageLogger | `logDeletedAttachments` | BOOLEAN | `true` | ported |
| MessageLogger | `inlineEdits` | BOOLEAN | `true` | ported |
| MessageLogger | `ignoreBots` | BOOLEAN | `true` | ported |
| MessageLogger | `ignoreSelf` | BOOLEAN | `false` | ported |
| MessageLogger | `ignoreSelfEdits` | BOOLEAN | `false` | ported |
| MessageLogger | `ignoreUsers` | STRING | `""` | ported |
| MessageLogger | `ignoreChannels` | STRING | `""` | ported |
| MessageLogger | `ignoreGuilds` | STRING | `""` | ported |
| MessageLogger | `showEditDiffs` | BOOLEAN | `false` | ported |
| MessageLogger | `separatedDiffs` | BOOLEAN | `false` | ported |
| MessagePeek | `hideMuted` | BOOLEAN | `false` | ported |
| MessageTags | `tagsList` | CUSTOM | `{} as Record<string` | not ported: kept apart from the settings (storage key plugin-message-tags), written by the tag dialog and /tags delete. |
| MessageTags | `tagComponent` | COMPONENT | `` | ported as the plugin card's own section (Registered Tags with Edit, Delete, Create Tag), not as a setting. |
| MoreCommands | `addFreakyEnding` | BOOLEAN | `false` | ported |
| MoreCommands | `uwuEveryMessage` | BOOLEAN | `false` | ported |
| MoreCommands | `uwuEverything` | BOOLEAN | `false` | nothing to act on yet: it uwuifies every text node of the interface (a patch of React's element creation); the app's text is drawn          by each view itself and has no single place to pass it through yet |
| MuteChannelMentions | `channelIds` | STRING | `""` | ported |
| MuteChannelMentions | `onlyEveryone` | BOOLEAN | `true` | ported |
| NewGuildSettings | `guild` | BOOLEAN | `true` | ported |
| NewGuildSettings | `messages` | SELECT | `3` | ported |
| NewGuildSettings | `everyone` | BOOLEAN | `true` | ported |
| NewGuildSettings | `role` | BOOLEAN | `true` | ported |
| NewGuildSettings | `highlights` | BOOLEAN | `true` | ported |
| NewGuildSettings | `events` | BOOLEAN | `true` | ported |
| NewGuildSettings | `showAllChannels` | BOOLEAN | `true` | ported |
| NewGuildSettings | `mobilePush` | BOOLEAN | `true` | ported |
| NewGuildSettings | `voiceChannels` | BOOLEAN | `false` | ported |
| NoPendingCount | `hideFriendRequestsCount` | BOOLEAN | `true` | ported |
| NoPendingCount | `hideMessageRequestsCount` | BOOLEAN | `true` | ported |
| NoPendingCount | `hidePremiumOffersCount` | BOOLEAN | `true` | nothing to act on yet: the app's Home badge does not count unseen Nitro offers yet (`getUnacknowledgedOffers`), so there is no count to hide |
| OnePingPerDM | `channelToAffect` | SELECT | `"both_dms"` | ported |
| OnePingPerDM | `allowMentions` | BOOLEAN | `false` | ported |
| OnePingPerDM | `allowEveryone` | BOOLEAN | `false` | ported |
| OnePingPerDM | `ignoreUsers` | STRING | `""` | ported |
| OnePingPerDM | `alwaysPlaySound` | BOOLEAN | `false` | ported |
| OpenInApp | `spotify` | BOOLEAN | `true` | ported |
| OpenInApp | `steam` | BOOLEAN | `true` | ported |
| OpenInApp | `epic` | BOOLEAN | `true` | ported |
| OpenInApp | `tidal` | BOOLEAN | `true` | ported |
| OpenInApp | `itunes` | BOOLEAN | `true` | ported |
| OpenInApp | `vrcx` | BOOLEAN | `true` | ported |
| OpenInApp | `telegram` | BOOLEAN | `true` | ported |
| PermissionsViewer | `permissionsSortOrder` | SELECT | `PermissionsSortOrder.HighestRole` | ported |
| PinDMs | `pinOrder` | SELECT | `PinOrder.LastMessage` | ported |
| PinDMs | `canCollapseDmSection` | BOOLEAN | `false` | ported |
| PinDMs | `dmSectionCollapsed` | BOOLEAN | `false` | ported |
| PinDMs | `friendsSidebarGroupDms` | BOOLEAN | `true` | nothing to act on yet: it lists pinned group DMs in the friends sidebar's pinned sections, and the app has no friends sidebar yet |
| PinDMs | `userBasedCategoryList` | CUSTOM | `{} as Record<string` | not ported: kept apart from the settings (storage key plugin-pin-dms, per account), written by the Pin DMs menus and the category dialog. |
| PlatformIndicators | `list` | BOOLEAN | `true` | ported |
| PlatformIndicators | `profiles` | BOOLEAN | `true` | ported |
| PlatformIndicators | `messages` | BOOLEAN | `true` | ported |
| PlatformIndicators | `colorMobileIndicator` | BOOLEAN | `true` | ported |
| PlatformIndicators | `showBots` | BOOLEAN | `false` | ported |
| PlatformIndicators | `ConsoleIcon` | SELECT | `"equicord"` | ported |
| Quoter | `quoteFont` | SELECT | `QuoteFont.MPlusRounded` | not ported: not ported: its five choices are Google fonts the original loads from fonts.googleapis.com at start; plugin code sends no requests and the app has none of them, so the quote is set in the app's own gg sans. |
| Quoter | `watermark` | STRING | `"Made with Equicord"` | ported |
| Quoter | `grayscale` | BOOLEAN | `true` | ported |
| Quoter | `showWatermark` | BOOLEAN | `false` | ported |
| Quoter | `saveAsGif` | BOOLEAN | `false` | ported |
| ReadAllNotificationsButton | `compact` | BOOLEAN | `false` | ported |
| RelationshipNotifier | `notices` | BOOLEAN | `false` | ported |
| RelationshipNotifier | `offlineRemovals` | BOOLEAN | `true` | ported |
| RelationshipNotifier | `friends` | BOOLEAN | `true` | ported |
| RelationshipNotifier | `friendRequestCancels` | BOOLEAN | `true` | ported |
| RelationshipNotifier | `servers` | BOOLEAN | `true` | ported |
| RelationshipNotifier | `groups` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `chatMentions` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `memberList` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `voiceUsers` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `reactorsList` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `pollResults` | BOOLEAN | `true` | ported |
| RoleColorEverywhere | `colorChatMessages` | BOOLEAN | `false` | ported |
| RoleColorEverywhere | `messageSaturation` | SLIDER | `30` | ported |
| SedEnhanced | `regexByDefault` | BOOLEAN | `false` | ported |
| ServerInfo | `sorting` | SELECT | `"displayname"` | ported |
| ServerListIndicators | `mode` | SELECT | `IndicatorType.FRIEND` | ported |
| ShowConnections | `iconSize` | NUMBER | `32` | ported |
| ShowConnections | `iconSpacing` | SELECT | `Spacing.COZY` | ported |
| ShowConnections | `showGithubOrgs` | BOOLEAN | `true` | nothing to act on yet: the original asks api.github.com for the organisations of a GitHub account; plugin code sends nothing, so only the accounts Discord lists show |
| ShowConnections | `showOnModal` | BOOLEAN | `true` | ported |
| ShowHiddenThings | `showTimeouts` | BOOLEAN | `true` | ported |
| ShowHiddenThings | `showInvitesPaused` | BOOLEAN | `true` | ported |
| ShowHiddenThings | `showModView` | BOOLEAN | `true` | ported |
| SilentMessageToggle | `persistState` | SELECT | `"none"` | ported |
| SilentMessageToggle | `autoDisable` | BOOLEAN | `true` | ported |
| SpotifyCrack | `noSpotifyAutoPause` | BOOLEAN | `true` | ported |
| SpotifyCrack | `keepSpotifyActivityOnIdle` | BOOLEAN | `false` | nothing to act on yet: this client does not put your Spotify listening activity into your presence yet (shouldShowActivity's          place), so there is no idle check to lift |
| SteamStatusSync | `onlineStatus` | SELECT | `SteamStatus.Online` | ported |
| SteamStatusSync | `idleStatus` | SELECT | `SteamStatus.Away` | ported |
| SteamStatusSync | `dndStatus` | SELECT | `SteamStatus.None` | ported |
| SteamStatusSync | `invisibleStatus` | SELECT | `SteamStatus.Invisible` | ported |
| SteamStatusSync | `goInvisibleIfActivityIsHidden` | BOOLEAN | `` | ported |
| Streaks | `account` | COMPONENT | `` | ported as the plugin card's own section (Log In to Streaks API / Log Out of Streaks API), not a setting. |
| Streaks | `showOnSelf` | BOOLEAN | `false` | ported |
| Streaks | `showOutsideDMs` | BOOLEAN | `true` | ported |
| Streaks | `eliteColor` | STRING | `"#9b39fe"` | ported |
| Streaks | `diamondColor` | STRING | `"#f7409c"` | ported |
| Streaks | `platinumColor` | STRING | `"#856bfe"` | ported |
| Streaks | `goldColor` | STRING | `"#f75340"` | ported |
| Streaks | `silverColor` | STRING | `"#f57b0b"` | ported |
| Streaks | `bronzeColor` | STRING | `"#b08d57"` | ported |
| Streaks | `defaultColor` | STRING | `"#f59e0b"` | ported |
| StreamingCodecDisabler | `disableAv1Codec` | BOOLEAN | `false` | nothing to act on yet: this client offers H264 only in a voice connection's codec list, so there is no AV1 entry to take out |
| StreamingCodecDisabler | `disableH265Codec` | BOOLEAN | `false` | nothing to act on yet: this client offers H264 only in a voice connection's codec list, so there is no H265 entry to take out |
| StreamingCodecDisabler | `disableH264Codec` | BOOLEAN | `false` | ported |
| StreamingCodecDisabler | `disableVP8Codec` | BOOLEAN | `false` | nothing to act on yet: this client offers H264 only in a voice connection's codec list, so there is no VP8 entry to take out |
| StreamingCodecDisabler | `disableVP9Codec` | BOOLEAN | `false` | nothing to act on yet: this client offers H264 only in a voice connection's codec list, so there is no VP9 entry to take out |
| SuperReactionTweaks | `superReactByDefault` | BOOLEAN | `true` | ported |
| SuperReactionTweaks | `unlimitedSuperReactionPlaying` | BOOLEAN | `false` | nothing to act on yet: it lifts the cap on super reaction effects playing at once, and the app plays no super reaction effects yet |
| SuperReactionTweaks | `superReactionPlayingLimit` | SLIDER | `20` | nothing to act on yet: it caps the super reaction effects playing at once, and the app plays no super reaction effects yet |
| TenorGifSearch | `provider` | COMPONENT | `defineDefault<Provider | Provider[]>(["tenor"])` | ported |
| Translate+ | `target` | STRING | `"en"` | ported |
| Translate+ | `toki` | BOOLEAN | `true` | ported |
| Translate+ | `sitelen` | BOOLEAN | `true` | ported |
| Translate+ | `shavian` | BOOLEAN | `true` | ported |
| TypingIndicator | `includeCurrentChannel` | BOOLEAN | `true` | ported |
| TypingIndicator | `includeMutedChannels` | BOOLEAN | `false` | ported |
| TypingIndicator | `includeIgnoredUsers` | BOOLEAN | `false` | ported |
| TypingIndicator | `includeBlockedUsers` | BOOLEAN | `false` | ported |
| TypingIndicator | `indicatorMode` | SELECT | `IndicatorMode.Dots | IndicatorMode.Avatars` | ported |
| TypingTweaks | `showAvatars` | BOOLEAN | `true` | ported |
| TypingTweaks | `showRoleColors` | BOOLEAN | `true` | ported |
| TypingTweaks | `alternativeFormatting` | BOOLEAN | `true` | ported |
| TypingTweaks | `amITyping` | BOOLEAN | `false` | ported |
| UnlimitedAccounts | `maxAccounts` | NUMBER | `0` | ported |
| UnlockedAvatarZoom | `zoomMultiplier` | SLIDER | `4` | ported |
| UserMessagesPronouns | `pronounsFormat` | SELECT | `PronounsFormat.Lowercase` | ported |
| UserMessagesPronouns | `showSelf` | BOOLEAN | `true` | ported |
| UserPFP | `overrideServerAvatars` | BOOLEAN | `true` | ported |
| UserPFP | `preferNitro` | SELECT | `true` | ported |
| UserPFP | `databaseSource` | STRING | `"https://userpfp.github.io/UserPFP/source/data.json"` | ported |
| USRBG | `nitroFirst` | SELECT | `true` | ported |
| USRBG | `voiceBackground` | BOOLEAN | `true` | ported |
| ViewIcons | `format` | SELECT | `"webp"` | ported |
| ViewIcons | `imgSize` | SELECT | `n === "1024" }))` | ported |
| VoiceMessages | `noiseSuppression` | BOOLEAN | `true` | ported |
| VoiceMessages | `echoCancellation` | BOOLEAN | `true` | ported |
| VoiceMessageTranscriber | `embed` | BOOLEAN | `false` | ported |
| VoiceMessageTranscriber | `maintainHorizontal` | BOOLEAN | `false` | ported |
| VoiceMessageTranscriber | `selectedModel` | SELECT | `"onnx-community/whisper-base"` | ported |
| VoiceMessageTranscriber | `useGpu` | BOOLEAN | `true` | ported |
| VoiceMessageTranscriber | `quantized` | BOOLEAN | `true` | ported |
| VoiceMessageTranscriber | `deleteModalFiles` | COMPONENT | `` | ported as the plugin card's own section (Delete all cached files with the folder's size), not a setting. |
| VolumeBooster | `multiplier` | SLIDER | `2` | ported |
| WhoReacted | `clickableAvatars` | BOOLEAN | `true` | ported |
| Animalese | `volume` | SLIDER | `0.5` | ported |
| Animalese | `speed` | SLIDER | `1` | ported |
| Animalese | `pitch` | SLIDER | `1` | ported |
| Animalese | `messageLengthLimit` | NUMBER | `50` | ported |
| Animalese | `processOwnMessages` | BOOLEAN | `true` | ported |
| Animalese | `soundQuality` | SELECT | `"high"` | ported |
| AutoDNDWhilePlaying | `statusToSet` | SELECT | `"dnd"` | ported |
| AutoJumpToMessage | `onlyWhenUnfocused` | BOOLEAN | `true` | ported |
| AutoZipper | `extensions` | STRING | `".psd` | ported |
| BannersEverywhere | `animate` | BOOLEAN | `false` | ported |
| BannersEverywhere | `preferNameplate` | BOOLEAN | `false` | ported |
| BetterBackreading | `imageScrollMargin` | STRING | `"1500"` | ported |
| BetterBackreading | `messageLoadBuffer` | STRING | `"1500"` | ported |
| BetterBackreading | `useDiscordMessageCount` | BOOLEAN | `true` | ported |
| BetterBackreading | `messageCount` | STRING | `"50"` | ported |
| BetterBackreading | `channelOpenScrollMode` | SELECT | `"saved"` | ported |
| BetterBackreading | `maximumLastReadAge` | STRING | `"10080"` | ported |
| BetterBackreading | `showJumpToPresentSooner` | BOOLEAN | `true` | ported |
| BetterBackreading | `addChatbarButton` | BOOLEAN | `false` | ported |
| BetterBackreading | `clearSavedHistory` | COMPONENT | `` | ported as the plugin card's Clear Saved History button (`better_backreading_settings`), not a setting. |
| BetterBanReasons | `reasons` | COMPONENT | `[] as BanReason[]` | ported |
| BetterBanReasons | `isTextInputDefault` | BOOLEAN | `` | ported |
| BetterImageEditor | `librarySize` | SLIDER | `24` | ported |
| BetterImageEditor | `rememberCrop` | BOOLEAN | `true` | ported |
| BetterImageEditor | `forgetFraming` | COMPONENT | `` | ported as the Forget Framing action button with confirmation modal in `better_image_editor_settings` (`has_own_section`), not a stored setting. |
| BetterImageEditor | `saveCropped` | BOOLEAN | `true` | ported |
| BetterImageEditor | `askBeforeSavingCropped` | BOOLEAN | `false` | ported |
| BetterImageEditor | `transfer` | COMPONENT | `` | ported as the Export/Import library JSON controls in `better_image_editor_settings` (`has_own_section`), not a stored setting. |
| BetterImageEditor | `clearLibrary` | COMPONENT | `` | ported as the Clear Saved Pictures action button with confirmation modal in `better_image_editor_settings` (`has_own_section`), not a stored setting. |
| BetterSessions | `backgroundCheck` | BOOLEAN | `false` | ported |
| BetterSessions | `checkInterval` | NUMBER | `20` | ported |
| BlockKeywords | `blockedWords` | STRING | `""` | ported |
| BlockKeywords | `useRegex` | BOOLEAN | `false` | ported |
| BlockKeywords | `regexHelper` | COMPONENT | `` | not ported: not ported yet: the card's Regex Helper section (a test box listing which pattern matches). |
| BlockKeywords | `caseSensitive` | BOOLEAN | `false` | ported |
| BlockKeywords | `ignoreBlockedMessages` | BOOLEAN | `true` | ported |
| BlurNSFW | `blurAmount` | NUMBER | `10` | ported |
| BlurNSFW | `blurAllChannels` | BOOLEAN | `false` | ported |
| BlurNSFW | `ignoredChannels` | STRING | `""` | ported |
| ChannelBadges | `oneBadgePerChannel` | BOOLEAN | `false` | ported |
| ChannelBadges | `showTextBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showVoiceBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showCategoryBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showDirectoryBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showAnnouncementThreadBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showPublicThreadBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showPrivateThreadBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showStageBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showAnnouncementBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showForumBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showMediaBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showNSFWBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showLockedBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showRulesBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `showUnknownBadge` | BOOLEAN | `true` | ported |
| ChannelBadges | `textBadgeLabel` | STRING | `"Text"` | ported |
| ChannelBadges | `voiceBadgeLabel` | STRING | `"Voice"` | ported |
| ChannelBadges | `categoryBadgeLabel` | STRING | `"Category"` | ported |
| ChannelBadges | `announcementBadgeLabel` | STRING | `"News"` | ported |
| ChannelBadges | `announcementThreadBadgeLabel` | STRING | `"News Thread"` | ported |
| ChannelBadges | `publicThreadBadgeLabel` | STRING | `"Thread"` | ported |
| ChannelBadges | `privateThreadBadgeLabel` | STRING | `"Private Thread"` | ported |
| ChannelBadges | `stageBadgeLabel` | STRING | `"Stage"` | ported |
| ChannelBadges | `directoryBadgeLabel` | STRING | `"Directory"` | ported |
| ChannelBadges | `forumBadgeLabel` | STRING | `"Forum"` | ported |
| ChannelBadges | `mediaBadgeLabel` | STRING | `"Media"` | ported |
| ChannelBadges | `nsfwBadgeLabel` | STRING | `"NSFW"` | ported |
| ChannelBadges | `lockedBadgeLabel` | STRING | `"Locked"` | ported |
| ChannelBadges | `rulesBadgeLabel` | STRING | `"Rules"` | ported |
| ChannelBadges | `unknownBadgeLabel` | STRING | `"Unknown"` | ported |
| ChannelBadges | `textBadgeColor` | STRING | `` | ported |
| ChannelBadges | `voiceBadgeColor` | STRING | `` | ported |
| ChannelBadges | `categoryBadgeColor` | STRING | `` | ported |
| ChannelBadges | `announcementBadgeColor` | STRING | `` | ported |
| ChannelBadges | `announcementThreadBadgeColor` | STRING | `` | ported |
| ChannelBadges | `publicThreadBadgeColor` | STRING | `` | ported |
| ChannelBadges | `privateThreadBadgeColor` | STRING | `` | ported |
| ChannelBadges | `stageBadgeColor` | STRING | `` | ported |
| ChannelBadges | `directoryBadgeColor` | STRING | `` | ported |
| ChannelBadges | `forumBadgeColor` | STRING | `` | ported |
| ChannelBadges | `mediaBadgeColor` | STRING | `` | ported |
| ChannelBadges | `nsfwBadgeColor` | STRING | `` | ported |
| ChannelBadges | `lockedBadgeColor` | STRING | `` | ported |
| ChannelBadges | `rulesBadgeColor` | STRING | `` | ported |
| ChannelBadges | `unknownBadgeColor` | STRING | `` | ported |
| ChannelTabs | `onStartup` | SELECT | `"nothing"` | ported |
| ChannelTabs | `tabSet` | COMPONENT | `{}` | ported as persisted browser-style tabs (`plugin-channel-tabs`) managed directly in the tab bar and its context menus, not a setting. |
| ChannelTabs | `bookmarks` | CUSTOM | `{} as Record<string` | ported as persistent bookmark folders and bookmarks (`plugin-channel-tabs`) managed in the bookmark bar and channel menus, not a setting. |
| ChannelTabs | `showStatusIndicators` | BOOLEAN | `true` | ported |
| ChannelTabs | `showBookmarkBar` | BOOLEAN | `true` | ported |
| ChannelTabs | `bookmarkNotificationDot` | BOOLEAN | `true` | ported |
| ChannelTabs | `persistUnreadCountFallback` | BOOLEAN | `true` | ported |
| ChannelTabs | `widerTabsAndBookmarks` | BOOLEAN | `false` | ported |
| ChannelTabs | `tabWidthScale` | NUMBER | `100` | ported |
| ChannelTabs | `tabHeightScale` | NUMBER | `100` | ported |
| ChannelTabs | `renderAllTabs` | BOOLEAN | `false` | ported |
| ChannelTabs | `switchToExistingTab` | BOOLEAN | `false` | ported |
| ChannelTabs | `createNewTabIfNotExists` | BOOLEAN | `false` | ported |
| ChannelTabs | `enableRapidNavigation` | BOOLEAN | `false` | ported |
| ChannelTabs | `rapidNavigationThreshold` | SLIDER | `3` | ported |
| ChannelTabs | `tabBarPosition` | SELECT | `"top"` | ported |
| ChannelTabs | `enableNumberKeySwitching` | BOOLEAN | `true` | ported |
| ChannelTabs | `numberKeySwitchCount` | SLIDER | `3` | ported |
| ChannelTabs | `enableCloseTabShortcut` | BOOLEAN | `true` | ported |
| ChannelTabs | `enableNewTabShortcut` | BOOLEAN | `true` | ported |
| ChannelTabs | `enableTabCycleShortcut` | BOOLEAN | `true` | ported |
| ChannelTabs | `keybindsSection` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; keybind toggles and keybind strings appear directly on ChannelTabs. |
| ChannelTabs | `closeTabKeybind` | STRING | `"CTRL+W"` | ported |
| ChannelTabs | `newTabKeybind` | STRING | `"CTRL+T"` | ported |
| ChannelTabs | `cycleTabForwardKeybind` | STRING | `"CTRL+TAB"` | ported |
| ChannelTabs | `cycleTabBackwardKeybind` | STRING | `"CTRL+SHIFT+TAB"` | ported |
| ChannelTabs | `showTabNumbers` | BOOLEAN | `false` | ported |
| ChannelTabs | `tabNumberPosition` | SELECT | `"left"` | ported |
| ChannelTabs | `animations` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; animation toggles appear directly on ChannelTabs. |
| ChannelTabs | `animationHover` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationSelection` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationDragDrop` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationEnterExit` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationIconPop` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationCloseRotation` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationPlusPulse` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationMentionGlow` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationCompactExpand` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationSelectedBorder` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationSelectedBackground` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationTabShadows` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationTabPositioning` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationResizeHandle` | BOOLEAN | `true` | ported |
| ChannelTabs | `animationQuestsActive` | BOOLEAN | `true` | nothing to act on yet: no animated gradient is drawn on Quests tabs in this client |
| ChannelTabs | `compactAutoExpandSelected` | BOOLEAN | `true` | ported |
| ChannelTabs | `compactAutoExpandOnHover` | BOOLEAN | `true` | ported |
| ChannelTabs | `openInNewTabAutoSwitch` | BOOLEAN | `true` | ported |
| ChannelTabs | `bookmarksIndependentFromTabs` | BOOLEAN | `true` | ported |
| ChannelTabs | `showResizeHandle` | BOOLEAN | `true` | ported |
| ChannelTabs | `openNewTabsInCompactMode` | BOOLEAN | `false` | ported |
| ChannelTabs | `newTabButtonBehavior` | BOOLEAN | `true` | ported |
| ChannelTabs | `oneTabPerServer` | BOOLEAN | `false` | ported |
| ChannelTabs | `maxOpenTabs` | SLIDER | `0` | ported |
| CharacterCounter | `colorEffects` | BOOLEAN | `true` | ported |
| CleanChannelName | `ignoredChannels` | STRING | `""` | ported |
| ClientSideBlock | `hideVc` | BOOLEAN | `false` | ported |
| ClientSideBlock | `usersToBlock` | STRING | `""` | ported |
| ClientSideBlock | `hideBlockedUsers` | BOOLEAN | `true` | ported |
| ClientSideBlock | `hideBlockedMessages` | BOOLEAN | `true` | ported |
| ClientSideBlock | `hideEmptyRoles` | BOOLEAN | `true` | ported |
| ClientSideBlock | `blockedReplyDisplay` | SELECT | `true }` | ported |
| ClientSideBlock | `guildBlackList` | STRING | `""` | ported |
| ClientSideBlock | `guildWhiteList` | STRING | `""` | ported |
| ClientTheme | `color` | COMPONENT | `"313338"` | ported |
| ClientTheme | `resetColor` | COMPONENT | `` | ported as the plugin card's Reset Color button (`client_theme_settings`), not a setting. |
| CollapsibleUI | `detachUserArea` | BOOLEAN | `false` | ported |
| CollapsibleUI | `detachedUserAreaX` | NUMBER | `-1` | ported |
| CollapsibleUI | `detachedUserAreaY` | NUMBER | `-1` | ported |
| CollapsibleUI | `guildBarCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `channelListCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `membersListCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `chatButtonsCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `titleBarCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `headerBarCollapsed` | BOOLEAN | `false` | ported |
| CollapsibleUI | `userAreaCollapsed` | BOOLEAN | `false` | ported |
| CommandPalette | `hotkey` | COMPONENT | `DEFAULT_HOTKEY` | ported as the plugin card's own hotkey recorder section (`command_palette_settings`, persisted in `plugin-command-palette`), not a setting. |
| CommandPalette | `closeAfterExecute` | BOOLEAN | `true` | ported |
| ContentWarning | `flagged` | COMPONENT | `` | ported |
| ContentWarning | `onClick` | BOOLEAN | `false` | ported |
| CopyEmojiMarkdown | `copyUnicode` | BOOLEAN | `true` | ported |
| CursorBuddy | `buddy` | SELECT | `"oneko"` | ported |
| CursorBuddy | `speed` | NUMBER | `10` | ported |
| CursorBuddy | `fps` | NUMBER | `24` | ported |
| CursorBuddy | `onekoSection` | COMPONENT | `` | ported as fur color preset buttons in the plugin card's own section (`cursor_buddy_settings`), not a setting. |
| CursorBuddy | `onekoColorSettings` | COMPONENT | `` | ported as `furColor` and `outlineColor` settings and preset controls in `cursor_buddy_settings`, not a separate setting. |
| CursorBuddy | `furColor` | STRING | `"#FFFFFF"` | ported |
| CursorBuddy | `outlineColor` | STRING | `"#000000"` | ported |
| CursorBuddy | `fathorseSection` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; horse size and shared settings appear directly on CursorBuddy. |
| CursorBuddy | `size` | NUMBER | `120` | ported |
| CursorBuddy | `fade` | BOOLEAN | `true` | ported |
| CursorBuddy | `freeroam` | BOOLEAN | `true` | ported |
| CursorBuddy | `shake` | BOOLEAN | `false` | ported |
| CustomFolderIcons | `solidIcon` | BOOLEAN | `false` | ported |
| CustomFolderIcons | `folderIcons` | COMPONENT | `` | not ported: kept apart from the settings (storage key `plugin-custom-folder-icons`), written by the folder context menu icon picker modal. |
| CustomIdle | `idleTimeout` | SLIDER | `10` | ported |
| CustomIdle | `remainInIdle` | BOOLEAN | `true` | ported |
| CustomSounds | `soundpack` | SELECT | `""` | ported |
| CustomSounds | `overrides` | COMPONENT | `` | ported as the plugin card's own section (`custom_sounds_settings`, storage key `plugin-custom-sounds`), not a setting. |
| CustomStatusTimeouts | `showForeverOnTop` | BOOLEAN | `true` | ported |
| CustomStatusTimeouts | `extraSeconds` | STRING | `"15` | ported |
| CustomStatusTimeouts | `extraMinutes` | STRING | `"5` | ported |
| CustomStatusTimeouts | `extraHours` | STRING | `"2` | ported |
| CustomStatusTimeouts | `extraDays` | STRING | `"1` | ported |
| CustomTimestamps | `formats` | COMPONENT | `` | ported as persistent Moment.js templates (`plugin-custom-timestamps`), edited in the plugin card's own section (`custom_timestamps_settings`), not a setting. |
| CustomUserColors | `dmList` | BOOLEAN | `true` | ported |
| CustomUserColors | `colorInServers` | BOOLEAN | `true` | ported |
| Dearrow | `hideButton` | BOOLEAN | `false` | ported |
| Dearrow | `replaceElements` | SELECT | `ReplaceElements.ReplaceAllElements` | ported |
| Dearrow | `dearrowByDefault` | BOOLEAN | `true` | ported |
| Declutter | `userProfileHeader` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; settings appear directly on Declutter. |
| Declutter | `removeAvatarDecoration` | BOOLEAN | `false` | ported |
| Declutter | `removeNameplate` | BOOLEAN | `true` | ported |
| Declutter | `removeProfileEffect` | BOOLEAN | `true` | ported |
| Declutter | `removeProfileFrame` | BOOLEAN | `true` | ported |
| Declutter | `removeClanTag` | BOOLEAN | `true` | ported |
| Declutter | `removeDisplayNameStyles` | BOOLEAN | `true` | ported |
| Declutter | `alwaysShowUsername` | BOOLEAN | `true` | ported |
| Declutter | `accessibilityNotice` | COMPONENT | `` | not ported: UI notice in the upstream card UI; Discord built-in accessibility username style remains available. |
| Declutter | `friendsListHeader` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; settings appear directly on Declutter. |
| Declutter | `removeShopAboveDms` | BOOLEAN | `false` | ported |
| Declutter | `removeQuestsAboveDms` | BOOLEAN | `false` | ported |
| Declutter | `removeLibraryAboveDms` | BOOLEAN | `false` | ported |
| Declutter | `removeFamilyCenterAboveDms` | BOOLEAN | `false` | ported |
| Declutter | `miscHeader` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; settings appear directly on Declutter. |
| Declutter | `removeServerBoostInfo` | BOOLEAN | `true` | ported |
| Declutter | `removeBillingSettings` | BOOLEAN | `true` | ported |
| Declutter | `removeGiftButton` | BOOLEAN | `true` | ported |
| Declutter | `removeUnavailableEmojiPicker` | BOOLEAN | `true` | ported |
| Declutter | `removeAudioMenus` | BOOLEAN | `true` | ported |
| Declutter | `removeButtonTooltips` | BOOLEAN | `false` | ported |
| Declutter | `removeAccountPopoutBadges` | BOOLEAN | `false` | ported |
| Declutter | `removeAccountPopoutOrbs` | BOOLEAN | `false` | ported |
| Declutter | `removeInvisibleWarning` | BOOLEAN | `false` | ported |
| DecodeBase64 | `clickMethod` | SELECT | `"Left"` | ported |
| DiscordDevBanner | `format` | COMPONENT | `"{equicordIcon} Equicord {equicordVersion} ({equicordHash})"` | ported |
| Dragify | `userOutput` | SELECT | `"mention"` | ported |
| Dragify | `channelOutput` | SELECT | `"mention"` | ported |
| Dragify | `inviteExpireAfter` | SELECT | `0` | ported |
| Dragify | `inviteMaxUses` | SELECT | `0` | ported |
| Dragify | `inviteTemporaryMembership` | BOOLEAN | `false` | ported |
| Dragify | `reuseExistingInvites` | BOOLEAN | `false` | ported |
| Dragify | `allowChatBodyDrop` | BOOLEAN | `false` | ported |
| EquibopStreamFixes | `unlockQualityOptions` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `removeResolutionCap` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `forceEncoderSettings` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `preventDownscale` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `keyframeInterval` | NUMBER | `5000` | ported |
| EquibopStreamFixes | `minBitrate` | NUMBER | `500` | ported |
| EquibopStreamFixes | `raiseBitrateCaps` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `preventFramerateReduction` | BOOLEAN | `true` | ported |
| EquibopStreamFixes | `bitsPerPixelPct` | NUMBER | `8` | ported |
| EquicordToolbox | `showPluginMenu` | BOOLEAN | `true` | ported |
| Equissant | `amount` | NUMBER | `10` | ported |
| EquiTweaks | `noMirroredCamera` | BOOLEAN | `false` | ported |
| EquiTweaks | `removeActivitySection` | BOOLEAN | `false` | ported |
| EquiTweaks | `showYourOwnActivityButtons` | BOOLEAN | `false` | ported |
| EquiTweaks | `refreshSlashCommands` | BOOLEAN | `false` | ported |
| EquiTweaks | `forceRoleIcon` | BOOLEAN | `false` | ported |
| EquiTweaks | `accountStandingButton` | BOOLEAN | `false` | ported |
| EquiTweaks | `restoreFileDownloadButton` | BOOLEAN | `false` | ported |
| EquiTweaks | `noBulletPoints` | BOOLEAN | `false` | ported |
| EquiTweaks | `noModalAnimation` | BOOLEAN | `false` | ported |
| EquiTweaks | `disableAdoptTagPrompt` | BOOLEAN | `false` | ported |
| EquiTweaks | `disableHolidayNotifications` | BOOLEAN | `false` | ported |
| EquiTweaks | `jsonGateway` | BOOLEAN | `false` | ported |
| EquiTweaks | `hideVoiceIndicatorForMutedChannels` | BOOLEAN | `false` | ported |
| EquiTweaks | `noOnboarding` | BOOLEAN | `false` | ported |
| EquiTweaks | `removeChannelSuggestions` | BOOLEAN | `false` | ported |
| EquiTweaks | `showAllBadges` | BOOLEAN | `false` | ported |
| EquiTweaks | `gifPickerTyping` | BOOLEAN | `false` | ported |
| EquiTweaks | `enableAutoCorrect` | BOOLEAN | `false` | ported |
| EquiTweaks | `autoCorrect` | BOOLEAN | `false` | ported |
| ExitSounds | `soundGuildId` | COMPONENT | `` | ported |
| ExitSounds | `soundId` | COMPONENT | `` | ported |
| ExportMessages | `openFileAfterExport` | BOOLEAN | `true` | ported |
| ExportMessages | `exportContacts` | BOOLEAN | `false` | ported |
| FakeNitro | `enableEmojiBypass` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake emojis are not rewritten into links yet |
| FakeNitro | `emojiSize` | SELECT | `DEFAULT_EMOJI_SIZE` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake emojis are not rewritten into links yet |
| FakeNitro | `transformEmojis` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; emoji links in messages are not drawn as emojis yet |
| FakeNitro | `enableStickerBypass` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake stickers are not rewritten into links yet |
| FakeNitro | `stickerSize` | SELECT | `DEFAULT_STICKER_SIZE` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake stickers are not rewritten into links yet |
| FakeNitro | `transformStickers` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; sticker links in messages are not drawn as stickers yet |
| FakeNitro | `transformCompoundSentence` | BOOLEAN | `false` | nothing to act on yet: only the stream quality part of FakeNitro is built; emoji and sticker links in messages are not drawn as emojis or stickers yet |
| FakeNitro | `enableStreamQualityBypass` | BOOLEAN | `true` | ported |
| FakeNitro | `useStickerHyperLinks` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake stickers are not rewritten into links yet |
| FakeNitro | `useEmojiHyperLinks` | BOOLEAN | `true` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake emojis are not rewritten into links yet |
| FakeNitro | `hyperLinkText` | STRING | `"{{NAME}}"` | nothing to act on yet: only the stream quality part of FakeNitro is built; fake emojis and stickers are not sent as links yet |
| FakeNitro | `disableEmbedPermissionCheck` | BOOLEAN | `false` | nothing to act on yet: only the stream quality part of FakeNitro is built; nothing sends fake emojis or stickers, so there is no embed permission to check |
| FakeProfileThemes | `nitroFirst` | SELECT | `true` | ported |
| FastDeleteChannels | `keyBind` | STRING | `"KeyZ"` | ported |
| FastDeleteChannels | `reqCtrl` | BOOLEAN | `true` | ported |
| FastDeleteChannels | `reqShift` | BOOLEAN | `true` | ported |
| FastDeleteChannels | `reqAlt` | BOOLEAN | `false` | ported |
| FavoriteAnything | `localThumbnails` | BOOLEAN | `false` | ported |
| FileUpload | `serviceType` | SELECT | `` | ported |
| FileUpload | `serviceUrl` | STRING | `""` | ported |
| FileUpload | `ziplineToken` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-ziplineToken`), never stored in plain-text settings. |
| FileUpload | `ziplineStripExtension` | BOOLEAN | `false` | ported |
| FileUpload | `ziplineOriginalName` | BOOLEAN | `false` | ported |
| FileUpload | `folderId` | STRING | `""` | ported |
| FileUpload | `ezHostKey` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-ezHostKey`), never stored in plain-text settings. |
| FileUpload | `nestToken` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-nestToken`), never stored in plain-text settings. |
| FileUpload | `encryptingHostKey` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-encryptingHostKey`), never stored in plain-text settings. |
| FileUpload | `encryptingHostUrlStyle` | SELECT | `"query"` | ported |
| FileUpload | `encryptingHostDomains` | STRING | `"[\"offensive\"]"` | ported |
| FileUpload | `encryptingHostTitle` | STRING | `""` | ported |
| FileUpload | `encryptingHostColor` | STRING | `""` | ported |
| FileUpload | `encryptingHostFakelink` | STRING | `""` | ported |
| FileUpload | `s3Endpoint` | STRING | `""` | ported |
| FileUpload | `s3Bucket` | STRING | `""` | ported |
| FileUpload | `s3Region` | STRING | `"auto"` | ported |
| FileUpload | `s3AccessKeyId` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3AccessKeyId`), never stored in plain-text settings. |
| FileUpload | `s3SecretAccessKey` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3SecretAccessKey`), never stored in plain-text settings. |
| FileUpload | `s3SessionToken` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-s3SessionToken`), never stored in plain-text settings. |
| FileUpload | `s3PublicUrl` | STRING | `""` | ported |
| FileUpload | `s3Prefix` | STRING | `""` | ported |
| FileUpload | `s3ForcePathStyle` | BOOLEAN | `true` | ported |
| FileUpload | `litterboxExpiry` | SELECT | `"24h"` | ported |
| FileUpload | `catboxUserhash` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-catboxUserhash`), never stored in plain-text settings. |
| FileUpload | `sharexConfig` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-sharexConfig`), never stored in plain-text settings. |
| FileUpload | `disableFallbacks` | BOOLEAN | `false` | ported |
| FileUpload | `autoSend` | BOOLEAN | `false` | ported |
| FileUpload | `autoFormat` | BOOLEAN | `false` | ported |
| FileUpload | `bypassDiscordUpload` | BOOLEAN | `true` | ported |
| FileUpload | `bypassDiscordUploadOnlyOverLimit` | BOOLEAN | `true` | ported |
| FileUpload | `customDiscordFileSizeLimitMB` | NUMBER | `0` | ported |
| FileUpload | `gofileToken` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-gofileToken`), never stored in plain-text settings. |
| FileUpload | `fallbackOrder` | STRING | `defaultFallbackOrder` | ported |
| FileUpload | `pixelVaultKey` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-pixelVaultKey`), never stored in plain-text settings. |
| FileUpload | `pixelDrainKey` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-pixelDrainKey`), never stored in plain-text settings. |
| FileUpload | `uploadTimeoutMs` | NUMBER | `300000` | ported |
| FileUpload | `stripQueryParams` | BOOLEAN | `false` | ported |
| FileUpload | `embedProxyEnabled` | BOOLEAN | `false` | ported |
| FileUpload | `embedProxyService` | SELECT | `"nfp"` | ported |
| FileUpload | `corsProxyUrl` | STRING | `""` | not ported: dropped because the native client performs direct HTTP requests via `dc-http` with no browser CORS preflight restriction. |
| FileUpload | `apngToGif` | BOOLEAN | `false` | ported |
| FileUpload | `preserveOriginalFilename` | BOOLEAN | `true` | ported |
| FileUpload | `autoCopy` | BOOLEAN | `true` | ported |
| FileUpload | `autoUploadPastedFiles` | BOOLEAN | `false` | ported |
| FileUpload | `webdavUrl` | STRING | `""` | ported |
| FileUpload | `webdavUsername` | STRING | `""` | ported |
| FileUpload | `webdavPassword` | STRING | `""` | not ported: kept in Windows Credential Manager via `dc-auth::credentials::Store` (`gravecord-plugins` / `file-upload-webdavPassword`), never stored in plain-text settings. |
| FileUpload | `webdavDirectory` | STRING | `""` | ported |
| FileUpload | `webdavServerType` | SELECT | `"nextcloud"` | ported |
| FileUpload | `webdavShareType` | SELECT | `"share-page"` | ported |
| FileUpload | `uploadAllowedFileTypes` | STRING | `""` | ported |
| FileUpload | `settingsComponent` | COMPONENT | `` | not ported: ported natively as the multi-provider configuration panel in `file_upload_settings` (`has_own_section`), not a stored setting. |
| FindReply | `includePings` | BOOLEAN | `false` | ported |
| FindReply | `includeAuthor` | BOOLEAN | `false` | ported |
| FindReply | `hideButtonIfNoReply` | BOOLEAN | `true` | ported |
| FixSpotifyEmbeds | `volume` | SLIDER | `10` | ported |
| FollowVoiceUser | `onlyWhenInVoice` | BOOLEAN | `true` | ported |
| FollowVoiceUser | `leaveWhenUserLeaves` | BOOLEAN | `false` | ported |
| FontLoader | `selectedFont` | STRING | `""` | ported |
| FontLoader | `fontSearch` | COMPONENT | `` | ported as the searchable Google Fonts selector and reset controls in `font_loader_settings`, not a stored setting. |
| FontLoader | `applyOnCodeBlocks` | BOOLEAN | `false` | ported |
| FriendshipRanks | `showFriendsInChat` | BOOLEAN | `false` | ported |
| FriendTags | `tagConfiguration` | COMPONENT | `` | ported |
| Ghosted | `showIndicator` | BOOLEAN | `true` | ported |
| Ghosted | `showDmIcons` | BOOLEAN | `true` | ported |
| Ghosted | `ignoreGroupDms` | BOOLEAN | `false` | ported |
| Ghosted | `exemptedChannels` | STRING | `""` | ported |
| Ghosted | `ignoreBots` | BOOLEAN | `true` | ported |
| Ghosted | `maxInactiveTimeMs` | SELECT | `0` | ported |
| GifCollections | `itemPrefix` | STRING | `"gc-item:"` | ported |
| GifCollections | `collectionPrefix` | STRING | `"gc:"` | ported |
| GifCollections | `onlyShowCollections` | BOOLEAN | `false` | ported |
| GifCollections | `stopWarnings` | BOOLEAN | `false` | ported |
| GifCollections | `showCopyImageLink` | BOOLEAN | `false` | ported |
| GifCollections | `preventDuplicates` | BOOLEAN | `false` | ported |
| GifCollections | `defaultEmptyCollectionImage` | STRING | `"https://c.tenor.com/YEG33HsLEaIAAAAC/parksandrec-oops.gif"` | ported |
| GifCollections | `collectionsSortType` | NUMBER | `SortingOptions.NAME` | ported |
| GifCollections | `collectionsSortOrder` | STRING | `"asc"` | ported |
| GifCollections | `collectionsSort` | COMPONENT | `` | not ported: UI placeholder in upstream settings; sorting uses `collectionsSortType` and `collectionsSortOrder` directly and card sort controls in `gif_collections_settings`. |
| GifCollections | `importGifs` | COMPONENT | `` | ported as the Import GIFs JSON modal and button in `gif_collections_settings`, not a setting. |
| GifCollections | `exportGifs` | COMPONENT | `` | ported as the Export JSON to Clipboard button in `gif_collections_settings`, not a setting. |
| GifCollections | `resetCollections` | COMPONENT | `` | ported as the Reset Collections button in `gif_collections_settings`, not a setting. |
| GitHubRepos | `showStars` | BOOLEAN | `true` | ported |
| GitHubRepos | `showLanguage` | BOOLEAN | `true` | ported |
| GoogleThat | `hyperlink` | BOOLEAN | `false` | ported |
| GoogleThat | `embed` | BOOLEAN | `true` | ported |
| GoogleThat | `defaultEngine` | SELECT | `index === 0` | ported |
| GoogleThat | `customEngineURL` | STRING | `` | ported |
| HideChatButtons | `color` | BOOLEAN | `false` | ported |
| HideChatButtons | `open` | BOOLEAN | `false` | ported |
| HideMessages | `hidePopoverButton` | BOOLEAN | `false` | ported |
| HideServers | `showIndicator` | BOOLEAN | `true` | ported |
| HideServers | `guildsList` | COMPONENT | `` | ported as the plugin card's own section (`hide_servers_settings`) and the rail Hidden Servers modal. |
| HideServers | `resetHidden` | COMPONENT | `` | ported as the Clear/Reset Hidden Servers button in the card section and modal. |
| HopOn | `regex` | STRING | `"hop on (?:fortnite|fn)"` | ported |
| HopOn | `url` | STRING | `"com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true"` | ported |
| Husk | `findInServer` | BOOLEAN | `true` | ported |
| Husk | `emojiName` | STRING | `"husk"` | ported |
| Husk | `emojiID` | BIGINT | `1026532993923293184n` | ported |
| IdleAutoRestart | `isEnabled` | BOOLEAN | `true` | ported |
| IdleAutoRestart | `idleMinutes` | SLIDER | `30` | ported |
| IgnoreCalls | `permanentlyIgnoredUsers` | STRING | `""` | ported |
| ImageFilename | `showFullUrl` | BOOLEAN | `false` | ported |
| ImplicitRelationships | `sortByAffinity` | BOOLEAN | `true` | ported |
| Ingtoninator | `showIcon` | BOOLEAN | `true` | ported |
| Ingtoninator | `isEnabled` | BOOLEAN | `true` | ported |
| InstantScreenshare | `streamMedia` | COMPONENT | `` | ported as the plugin card's own section (Media source to stream list and Refresh, stored in `plugin-instant-screenshare`), not a setting. |
| InstantScreenshare | `includeVideoDevices` | BOOLEAN | `false` | ported |
| InstantScreenshare | `autoMute` | BOOLEAN | `false` | ported |
| InstantScreenshare | `autoDeafen` | BOOLEAN | `false` | ported |
| InstantScreenshare | `instantScreenshare` | BOOLEAN | `true` | ported |
| InstantScreenshare | `keybindScreenshare` | BOOLEAN | `false` | ported |
| InstantScreenshare | `focusDiscord` | BOOLEAN | `true` | ported |
| InstantScreenshare | `toolboxManagement` | BOOLEAN | `true` | ported |
| InvisibleChat | `savedPasswords` | STRING | `"password` | ported |
| InviteDefaults | `inviteDuration` | SELECT | `0` | ported |
| InviteDefaults | `maxUses` | SELECT | `0` | ported |
| InviteDefaults | `temporaryMembership` | BOOLEAN | `false` | ported |
| IrcColors | `lightness` | NUMBER | `70` | ported |
| IrcColors | `saturation` | NUMBER | `100` | ported |
| IrcColors | `seed` | STRING | `""` | ported |
| IrcColors | `memberListColors` | BOOLEAN | `true` | ported |
| IrcColors | `applyColorOnlyToUsersWithoutColor` | BOOLEAN | `false` | ported |
| IrcColors | `applyColorOnlyInDms` | BOOLEAN | `false` | ported |
| KeyboardNavigation | `hotkey` | COMPONENT | `["Control"` | ported as the persistent hotkey recorder in `keyboard_navigation_settings` (`plugins::keyboard_navigation::hotkey`), not a setting. |
| KeyboardNavigation | `allowMouseControl` | BOOLEAN | `true` | ported |
| KeyboardSounds | `volume` | SLIDER | `100` | ported |
| KeyboardSounds | `soundPack` | SELECT | `"operagx" as "operagx"` | ported |
| KeywordNotify | `ignoreBots` | BOOLEAN | `true` | ported |
| KeywordNotify | `amountToKeep` | NUMBER | `50` | ported |
| KeywordNotify | `keywords` | COMPONENT | `` | ported as the plugin card's own section (KeywordEntries: the entries with their expression, switches, lists and priority, and Add Keyword Entry), not a setting. |
| LoadingQuotes | `replaceEvents` | BOOLEAN | `true` | ported |
| LoadingQuotes | `enablePluginPresetQuotes` | BOOLEAN | `true` | ported |
| LoadingQuotes | `enableDiscordPresetQuotes` | BOOLEAN | `false` | ported |
| LoadingQuotes | `additionalQuotes` | STRING | `""` | ported |
| LoadingQuotes | `additionalQuotesDelimiter` | STRING | `"|"` | ported |
| LoginWithQR | `scanQr` | COMPONENT | `` | ported as the Scan QR Code action in `login_with_qr_settings` (`has_own_section`) and under User Settings > Password & Security, not a stored setting. |
| MarkdownTables | `hideToggle` | BOOLEAN | `true` | ported |
| MediaPlaybackSpeed | `defaultVoiceMessageSpeed` | SLIDER | `1` | ported |
| MediaPlaybackSpeed | `defaultVideoSpeed` | SLIDER | `1` | ported |
| MediaPlaybackSpeed | `defaultAudioSpeed` | SLIDER | `1` | ported |
| MentionAvatars | `showAtSymbol` | BOOLEAN | `true` | ported |
| MessageBurst | `timePeriod` | NUMBER | `3` | ported |
| MessageBurst | `shouldMergeWithAttachment` | BOOLEAN | `false` | ported |
| MessageBurst | `useSpace` | BOOLEAN | `false` | ported |
| MessageColors | `renderType` | SELECT | `RenderType.FOREGROUND` | ported |
| MessageColors | `enableShortHexCodes` | BOOLEAN | `true` | ported |
| MessageColors | `blockView` | SELECT | `BlockDisplayType.RIGHT` | ported |
| MessageFetchTimer | `showIcon` | BOOLEAN | `true` | ported |
| MessageFetchTimer | `showMs` | BOOLEAN | `true` | ported |
| MessageFetchTimer | `iconColor` | STRING | `"#00d166"` | ported |
| MessageLatency | `latency` | NUMBER | `2` | ported |
| MessageLatency | `detectDiscordKotlin` | BOOLEAN | `true` | ported |
| MessageLatency | `showMillis` | BOOLEAN | `false` | ported |
| MessageLatency | `ignoreSelf` | BOOLEAN | `false` | ported |
| MessageLinkEmbeds | `messageBackgroundColor` | BOOLEAN | `` | ported |
| MessageLinkEmbeds | `automodEmbeds` | SELECT | `"never"` | ported |
| MessageLinkEmbeds | `listMode` | SELECT | `"blacklist"` | ported |
| MessageLinkEmbeds | `idList` | STRING | `""` | ported |
| MessageLinkEmbeds | `clearMessageCache` | COMPONENT | `` | ported as the plugin card's Clear Message Cache button (`message_link_embeds_settings`), not a setting. |
| MessageLinkTooltip | `onLink` | BOOLEAN | `true` | ported |
| MessageLinkTooltip | `onReply` | BOOLEAN | `true` | ported |
| MessageLinkTooltip | `onForward` | BOOLEAN | `true` | ported |
| MessageLinkTooltip | `display` | SELECT | `"auto"` | ported |
| MessageLoggerEnhanced | `saveMessages` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `saveImages` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `sortNewest` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `cacheMessagesFromServers` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreBots` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreWebhooks` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreSelf` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreMutedGuilds` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreMutedCategories` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `ignoreMutedChannels` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `alwaysLogDirectMessages` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `alwaysLogCurrentChannel` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `permanentlyRemoveLogByDefault` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `hideMessageFromMessageLoggers` | BOOLEAN | `false` | not ported: its menu row deletes your message and at once sends a decoy message with the deleted one's nonce from your account ("Might not be safe"); a write from the account meant to mislead other clients is held back. |
| MessageLoggerEnhanced | `ShowLogsButton` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `ShowWhereMessageIsFrom` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `messagesToDisplayAtOnceInLogs` | NUMBER | `100` | ported |
| MessageLoggerEnhanced | `hideMessageFromMessageLoggersDeletedMessage` | STRING | `"redacted eh"` | not ported: the decoy text of hideMessageFromMessageLoggers, held back with it. |
| MessageLoggerEnhanced | `messageLimit` | NUMBER | `200` | ported |
| MessageLoggerEnhanced | `attachmentSizeLimitInMegabytes` | NUMBER | `12` | ported |
| MessageLoggerEnhanced | `attachmentFileExtensions` | STRING | `"png` | ported |
| MessageLoggerEnhanced | `cacheLimit` | NUMBER | `1000` | ported |
| MessageLoggerEnhanced | `timeBasedCleanupMinutes` | NUMBER | `0` | ported |
| MessageLoggerEnhanced | `preserveCurrentChannel` | BOOLEAN | `true` | ported |
| MessageLoggerEnhanced | `whitelistedIds` | STRING | `""` | ported |
| MessageLoggerEnhanced | `blacklistedIds` | STRING | `""` | ported |
| MessageLoggerEnhanced | `imageCacheDir` | COMPONENT | `` | ported |
| MessageLoggerEnhanced | `logsDir` | COMPONENT | `` | ported |
| MessageLoggerEnhanced | `importLogs` | COMPONENT | `` | ported as the plugin card's own section (Import Logs), not a setting. |
| MessageLoggerEnhanced | `exportLogs` | COMPONENT | `` | ported as the plugin card's own section (Export Logs), not a setting. |
| MessageLoggerEnhanced | `clearLogsOnRestart` | BOOLEAN | `false` | ported |
| MessageLoggerEnhanced | `openLogs` | COMPONENT | `` | ported as the plugin card's own section (Open Logs), not a setting. |
| MessageLoggerEnhanced | `openImageCacheFolder` | COMPONENT | `` | ported as the plugin card's own section (Open Image Cache Folder), not a setting. |
| MessageLoggerEnhanced | `clearLogs` | COMPONENT | `` | ported as the plugin card's own section (Clear Logs with its question), not a setting. |
| MessageNotifier | `users` | STRING | `""` | ported |
| MessageTranslate | `targetLanguage` | STRING | `"en"` | ported |
| MessageTranslate | `excludedLanguages` | STRING | `"en"` | ported |
| MessageTranslate | `confidenceRequirement` | SLIDER | `0.8` | ported |
| MessageTranslate | `autoTranslate` | BOOLEAN | `true` | ported |
| MessageTranslate | `skipOwnMessages` | BOOLEAN | `true` | ported |
| MessageTranslate | `skipBotMessages` | BOOLEAN | `false` | ported |
| MessageTranslate | `ignoredGuilds` | STRING | `""` | ported |
| MessageTranslate | `ignoredChannels` | STRING | `""` | ported |
| MessageTranslate | `ignoredUsers` | STRING | `""` | ported |
| MessageTranslate | `showIndicator` | BOOLEAN | `true` | ported |
| MessageTranslate | `showOriginal` | SELECT | `"no-orig"` | ported |
| MoreStickers | `promptToUpload` | BOOLEAN | `false` | ported |
| MoreStickers | `packs` | COMPONENT | `` | ported as the custom LINE & URL pack manager inside `more_stickers_settings` (`has_own_section`), stored in `more_stickers.json`. |
| MoreUserTags | `dontShowForBots` | BOOLEAN | `false` | ported |
| MoreUserTags | `dontShowBotTag` | BOOLEAN | `false` | ported |
| MoreUserTags | `showWebhookTagFully` | BOOLEAN | `false` | ported |
| MoreUserTags | `noAppsAllowed` | BOOLEAN | `false` | ported |
| MoreUserTags | `tagSettings` | COMPONENT | `` | ported |
| Moyai | `volume` | SLIDER | `0.5` | ported |
| Moyai | `quality` | SELECT | `"Normal"` | ported |
| Moyai | `triggerWhenUnfocused` | BOOLEAN | `true` | ported |
| Moyai | `ignoreBots` | BOOLEAN | `true` | ported |
| Moyai | `ignoreBlocked` | BOOLEAN | `true` | ported |
| MusicControls | `hoverControls` | BOOLEAN | `false` | ported |
| MusicControls | `showMusicNoteOnNoLyrics` | BOOLEAN | `true` | ported |
| MusicControls | `lyricsPosition` | SELECT | `true }` | ported |
| MusicControls | `translateTo` | SELECT | `` | ported |
| MusicControls | `lyricsConversion` | SELECT | `true }` | ported |
| MusicControls | `showFailedToasts` | BOOLEAN | `true` | ported |
| MusicControls | `lyricDelay` | SLIDER | `0` | ported |
| MusicControls | `purgeLyricsCache` | COMPONENT | `` | ported as the Purge Cache button in `music_controls_settings` (`clear_lyrics_cache`). |
| MusicControls | `spotifySectionTitle` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; Spotify controls settings appear directly on MusicControls. |
| MusicControls | `showSpotifyControls` | BOOLEAN | `false` | ported |
| MusicControls | `showSpotifyLyrics` | BOOLEAN | `false` | ported |
| MusicControls | `useSpotifyUris` | BOOLEAN | `false` | ported |
| MusicControls | `previousButtonRestartsTrack` | BOOLEAN | `true` | ported |
| MusicControls | `tdalSectionTitle` | COMPONENT | `` | not ported: UI section heading in the upstream card UI; Tidal controls settings appear directly on MusicControls. |
| MusicControls | `installTidalWithWS` | COMPONENT | `` | ported as the TidaLuna installation note and guide button inside `music_controls_settings`. |
| MusicControls | `showTidalControls` | BOOLEAN | `false` | ported |
| MusicControls | `showTidalLyrics` | BOOLEAN | `false` | ported |
| MusicControls | `websocketURL` | STRING | `"ws://localhost:24123"` | ported |
| MusicRichPresence | `scrobblerBackend` | SELECT | `` | ported |
| MusicRichPresence | `instanceBaseURL` | STRING | `` | ported |
| MusicRichPresence | `instanceAPIBaseUrl` | STRING | `` | ported |
| MusicRichPresence | `apiKey` | STRING | `` | ported |
| MusicRichPresence | `username` | STRING | `` | ported |
| MusicRichPresence | `shareUsername` | BOOLEAN | `false` | ported |
| MusicRichPresence | `clickableLinks` | BOOLEAN | `true` | ported |
| MusicRichPresence | `hideWithSpotify` | BOOLEAN | `true` | ported |
| MusicRichPresence | `hideWithActivity` | BOOLEAN | `false` | ported |
| MusicRichPresence | `statusName` | STRING | `"some music"` | ported |
| MusicRichPresence | `statusDisplayType` | SELECT | `"artist"` | ported |
| MusicRichPresence | `nameFormat` | SELECT | `NameFormat.StatusName` | ported |
| MusicRichPresence | `useListeningStatus` | BOOLEAN | `false` | ported |
| MusicRichPresence | `missingArt` | SELECT | `"logo"` | ported |
| MusicRichPresence | `showLogo` | BOOLEAN | `true` | ported |
| MusicRichPresence | `showAlbumCover` | BOOLEAN | `true` | ported |
| NoBlockedMessages | `alsoHideIgnoredUsers` | BOOLEAN | `true` | ported |
| NoBlockedMessages | `disableNotifications` | BOOLEAN | `false` | ported |
| NoBlockedMessages | `allowAutoModMessages` | BOOLEAN | `true` | ported |
| NoBlockedMessages | `hideBlockedUserReplies` | BOOLEAN | `false` | ported |
| NoBlockedMessages | `defaultHideUsers` | BOOLEAN | `true` | ported |
| NoBlockedMessages | `overrideUsers` | STRING | `""` | ported |
| NoMosaic | `inlineVideo` | BOOLEAN | `true` | ported |
| NoReplyMention | `userList` | STRING | `"1234567890123445` | ported |
| NoReplyMention | `roleList` | STRING | `"1234567890123445` | ported |
| NoReplyMention | `shouldPingListed` | SELECT | `true` | ported |
| NoReplyMention | `inverseShiftReply` | BOOLEAN | `false` | ported |
| NoServerEmojis | `shownEmojis` | SELECT | `"onlyUnicode"` | ported |
| NotificationVolume | `notificationVolume` | SLIDER | `100` | ported |
| OverrideForumDefaults | `defaultLayout` | SELECT | `1` | ported |
| OverrideForumDefaults | `defaultSortOrder` | SELECT | `0` | ported |
| PartyMode | `superIntensePartyMode` | SELECT | `Intensity.Normal` | ported |
| PictureInPicture | `loop` | BOOLEAN | `true` | ported |
| PingNotifications | `friends` | BOOLEAN | `false` | ported |
| PingNotifications | `mentions` | BOOLEAN | `true` | ported |
| PingNotifications | `dms` | BOOLEAN | `true` | ported |
| PingNotifications | `showInActive` | BOOLEAN | `false` | ported |
| PingNotifications | `ignoreMuted` | BOOLEAN | `true` | ported |
| PolishWording | `quickDisable` | BOOLEAN | `false` | ported |
| PolishWording | `blockedWords` | STRING | `""` | ported |
| PolishWording | `fixApostrophes` | BOOLEAN | `true` | ported |
| PolishWording | `expandContractions` | BOOLEAN | `false` | ported |
| PolishWording | `fixCapitalization` | BOOLEAN | `false` | ported |
| PolishWording | `fixPunctuation` | BOOLEAN | `false` | ported |
| PolishWording | `fixPunctuationFrequency` | SLIDER | `100` | ported |
| ProfileSets | `avatarSize` | SLIDER | `56` | ported |
| Questify | `migrationVersion` | NUMBER | `MIGRATION_TARGET` | not ported: internal Equicord settings migration marker; not a user setting. |
| Questify | `acknowledgedNotices` | CUSTOM | `{ ...defaultAcknowledgedNotices }` | not ported: internal Equicord one-time notice state; replaced by the inline notice in `questify_settings`. |
| Questify | `settingsSearch` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); gravecord's Plugins page provides built-in settings search. |
| Questify | `questFeatures` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); its underlying boolean settings are exposed directly. |
| Questify | `disableQuestsEverything` | BOOLEAN | `defaultDisableQuestsEverything` | ported |
| Questify | `disableRelocationNotices` | BOOLEAN | `defaultDisableRelocationNotices` | ported |
| Questify | `disableSponsoredBanner` | BOOLEAN | `defaultDisableSponsoredBanner` | ported |
| Questify | `disableAccountPanelPromo` | BOOLEAN | `defaultDisableAccountPanelPromo` | ported |
| Questify | `disableAccountPanelQuestProgress` | BOOLEAN | `defaultDisableAccountPanelQuestProgress` | ported |
| Questify | `disableOrbsAndQuestsBadges` | BOOLEAN | `defaultDisableOrbsAndQuestsBadges` | ported |
| Questify | `disableFriendsListPromo` | BOOLEAN | `defaultDisableFriendsListPromo` | nothing to act on yet: the Friends Active Now column does not draw game Quest promotion cards in the main app yet |
| Questify | `disableMembersListPromo` | BOOLEAN | `defaultDisableMembersListPromo` | nothing to act on yet: the server Members list does not draw active-Quest icons beside members in the main app yet |
| Questify | `allowChangingDangerousSettings` | BOOLEAN | `defaultAllowChangingDangerousSettings` | ported |
| Questify | `resumeInterruptedQuests` | BOOLEAN | `defaultResumeInterruptedQuests` | ported |
| Questify | `makeMobileVideoQuestsDesktopCompatible` | BOOLEAN | `defaultMakeMobileVideoQuestsDesktopCompatible` | ported |
| Questify | `hideNonAutoCompletableQuests` | BOOLEAN | `defaultHideNonAutoCompletableQuests` | ported |
| Questify | `autoEnrollQuests` | BOOLEAN | `defaultAutoEnrollQuests` | ported |
| Questify | `autoCompleteQuests` | BOOLEAN | `defaultAutoCompleteQuests` | ported |
| Questify | `autoCompleteQuestsSimultaneously` | BOOLEAN | `defaultAutoCompleteQuestsSimultaneously` | ported |
| Questify | `completeVideoQuestsQuicker` | BOOLEAN | `defaultCompleteVideoQuestsQuicker` | ported |
| Questify | `preventVideoQuestsPausing` | BOOLEAN | `defaultPreventVideoQuestsPausing` | ported |
| Questify | `autoCompleteQuestTypes` | CUSTOM | `defaultAutoCompleteQuestTypes` | ported |
| Questify | `questButton` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); ported as `questify_settings` preview plus the `questButton*` settings. |
| Questify | `questButtonDisplay` | CUSTOM | `defaultQuestButtonDisplay as QuestButtonDisplayMode` | ported |
| Questify | `questButtonIncludedTypes` | CUSTOM | `defaultQuestButtonIncludedTypes as QuestButtonIncludedTypes` | ported |
| Questify | `questButtonIndicator` | CUSTOM | `defaultQuestButtonIndicator as QuestButtonIndicatorMode` | ported |
| Questify | `questButtonBadgeCount` | NUMBER | `defaultQuestButtonBadgeCount` | not ported: internal cached badge count; computed live from `QuestStore`. |
| Questify | `questButtonBadgeColor` | NUMBER | `defaultQuestButtonBadgeColor as number | null` | ported |
| Questify | `questButtonLeftClickAction` | CUSTOM | `defaultLeftClickAction as QuestButtonAction` | ported |
| Questify | `questButtonMiddleClickAction` | CUSTOM | `defaultMiddleClickAction as QuestButtonAction` | ported |
| Questify | `questButtonRightClickAction` | CUSTOM | `defaultRightClickAction as QuestButtonAction` | ported |
| Questify | `questNotifications` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); its underlying notification and sound settings are exposed directly. |
| Questify | `notifyOnQuestComplete` | BOOLEAN | `defaultNotifyOnQuestComplete` | ported |
| Questify | `notifyOnNewQuests` | BOOLEAN | `defaultNotifyOnNewQuests` | ported |
| Questify | `notifyOnNewExcludedQuests` | BOOLEAN | `defaultNotifyOnNewExcludedQuests` | ported |
| Questify | `questCompletedAlertSound` | STRING | `defaultQuestCompletedAlertSound as string | null` | ported |
| Questify | `questCompletedAlertVolume` | NUMBER | `defaultQuestCompletedAlertVolume` | ported |
| Questify | `questFetchInterval` | NUMBER | `defaultQuestFetchInterval` | ported |
| Questify | `newQuestAlertSound` | STRING | `defaultNewQuestAlertSound as string | null` | ported |
| Questify | `newQuestAlertVolume` | NUMBER | `defaultNewQuestAlertVolume` | ported |
| Questify | `newExcludedQuestAlertSound` | STRING | `defaultNewExcludedQuestAlertSound as string | null` | ported |
| Questify | `newExcludedQuestAlertVolume` | NUMBER | `defaultNewExcludedQuestAlertVolume` | ported |
| Questify | `questTiles` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); its underlying tile color, gradient, and preload settings are exposed directly. |
| Questify | `questTileUnclaimedColor` | CUSTOM | `{ ...defaultQuestTileUnclaimedColorSetting }` | ported |
| Questify | `questTileClaimedColor` | CUSTOM | `{ ...defaultQuestTileClaimedColorSetting }` | ported |
| Questify | `questTileIgnoredColor` | CUSTOM | `{ ...defaultQuestTileIgnoredColorSetting }` | ported |
| Questify | `questTileExpiredColor` | CUSTOM | `{ ...defaultQuestTileExpiredColorSetting }` | ported |
| Questify | `questTileGradient` | STRING | `defaultQuestTileGradient` | ported |
| Questify | `questTilePreload` | BOOLEAN | `defaultQuestTilePreload` | ported |
| Questify | `reorderQuests` | COMPONENT | `` | not ported: UI section component (`OptionType.COMPONENT`); ported as the status order and visibility editor in `questify_settings`. |
| Questify | `questOrder` | CUSTOM | `Array.from(defaultQuestOrder) as QuestOrderStatus[]` | ported |
| Questify | `hiddenQuestStatuses` | CUSTOM | `Array.from(defaultHiddenQuestStatuses)` | ported |
| Questify | `unclaimedSubsort` | STRING | `defaultUnclaimedSubsort` | ported |
| Questify | `claimedSubsort` | STRING | `defaultClaimedSubsort` | ported |
| Questify | `ignoredSubsort` | STRING | `defaultIgnoredSubsort` | ported |
| Questify | `expiredSubsort` | STRING | `defaultExpiredSubsort` | ported |
| Questify | `isOnQuestsPage` | BOOLEAN | `defaultIsOnQuestsPage` | not ported: internal page state flag; tracked directly by `Root::quests_active()`. |
| Questify | `rememberQuestPageSort` | BOOLEAN | `defaultRememberQuestPageSort` | ported |
| Questify | `rememberQuestPageFilters` | BOOLEAN | `defaultRememberQuestPageFilters` | ported |
| Questify | `lastQuestPageSort` | STRING | `defaultLastQuestPageSort` | not ported: kept apart from settings (storage key `plugin-questify-last-sort`), written by the Quests sort menu. |
| Questify | `lastQuestPageFilters` | CUSTOM | `defaultLastQuestPageFilters` | not ported: kept apart from settings (storage key `plugin-questify-last-filters`), written by the Quests filter menu. |
| Questify | `ignoredQuestIDs` | CUSTOM | `defaultIgnoredQuestIDs` | not ported: kept apart from settings (storage key `plugin-questify-ignored-ids`), written by the Quest tile and rail button menus. |
| Questify | `resumeQuestIDs` | CUSTOM | `defaultResumeQuestIDs` | not ported: kept apart from settings (storage key `plugin-questify-resume-ids`), written by the auto-complete queue. |
| QuickReply | `shouldMention` | SELECT | `MentionOptions.NO_REPLY_MENTION_PLUGIN` | ported |
| QuickReply | `ignoreBlockedAndIgnored` | BOOLEAN | `true` | ported |
| QuickThemeSwitcher | `includeLocal` | BOOLEAN | `true` | ported |
| QuickThemeSwitcher | `includeOnline` | BOOLEAN | `true` | ported |
| QuickThemeSwitcher | `sortOrder` | SELECT | `"alphabetical"` | ported |
| QuickThemeSwitcher | `autoRefresh` | BOOLEAN | `true` | ported |
| QuickThemeSwitcher | `showNotifications` | BOOLEAN | `true` | ported |
| RandomVoice | `keybind` | COMPONENT | `DEFAULT_KEYBIND` | ported |
| RandomVoice | `keybindEnabled` | BOOLEAN | `false` | ported |
| RandomVoice | `UserAmountOperation` | SELECT | `"<"` | ported |
| RandomVoice | `UserAmount` | SLIDER | `3` | ported |
| RandomVoice | `spacesLeftOperation` | SELECT | `"<"` | ported |
| RandomVoice | `spacesLeft` | SLIDER | `3` | ported |
| RandomVoice | `vcLimitOperation` | SELECT | `"<"` | ported |
| RandomVoice | `vcLimit` | SLIDER | `5` | ported |
| RandomVoice | `Servers` | STRING | `""` | ported |
| RandomVoice | `autoNavigate` | BOOLEAN | `false` | ported |
| RandomVoice | `autoCamera` | BOOLEAN | `false` | ported |
| RandomVoice | `autoStream` | BOOLEAN | `false` | ported |
| RandomVoice | `selfMute` | BOOLEAN | `false` | ported |
| RandomVoice | `selfDeafen` | BOOLEAN | `false` | ported |
| RandomVoice | `leaveEmpty` | BOOLEAN | `false` | ported |
| RandomVoice | `prioritizeFriends` | BOOLEAN | `false` | ported |
| RandomVoice | `avoidStages` | BOOLEAN | `false` | ported |
| RandomVoice | `avoidAfk` | BOOLEAN | `false` | ported |
| RandomVoice | `video` | BOOLEAN | `false` | ported |
| RandomVoice | `stream` | BOOLEAN | `false` | ported |
| RandomVoice | `mute` | BOOLEAN | `false` | ported |
| RandomVoice | `deafen` | BOOLEAN | `false` | ported |
| RandomVoice | `includeStates` | BOOLEAN | `false` | ported |
| RandomVoice | `avoidStates` | BOOLEAN | `false` | ported |
| RecentDMSwitcher | `visualStyle` | SELECT | `"overlay"` | ported |
| RecentDMSwitcher | `overlayMode` | SELECT | `"row"` | ported |
| RecentDMSwitcher | `amountOfUsers` | SLIDER | `20` | ported |
| RecentDMSwitcher | `overlayRowLength` | SLIDER | `5` | ported |
| RecentDMSwitcher | `overlayShowAvatars` | BOOLEAN | `true` | ported |
| RecentDMSwitcher | `toastDurationMs` | SLIDER | `600` | ported |
| RecentDMSwitcher | `clearRdms` | COMPONENT | `` | ported as the plugin card's own section (Clear RDMS History button), not a setting. |
| ReplaceGoogleSearch | `customEngineName` | STRING | `` | ported |
| ReplaceGoogleSearch | `customEngineURL` | STRING | `` | ported |
| ReplaceGoogleSearch | `replacementEngine` | SELECT | `ReplacementEngineValue.OFF` | ported |
| ReplyPingControl | `alwaysPingOnReply` | BOOLEAN | `false` | ported |
| ReplyPingControl | `replyPingWhitelist` | STRING | `""` | ported |
| ReplyPingControl | `replyPingBlacklist` | STRING | `""` | ported |
| ReviewDB | `authorize` | COMPONENT | `` | ported as the plugin card's Log In / Log Out controls (`review_db_settings`), not a setting. |
| ReviewDB | `notifyReviews` | BOOLEAN | `true` | ported |
| ReviewDB | `showWarning` | BOOLEAN | `true` | ported |
| ReviewDB | `hideTimestamps` | BOOLEAN | `false` | ported |
| ReviewDB | `hideBlockedUsers` | BOOLEAN | `true` | ported |
| ReviewDB | `buttons` | COMPONENT | `` | ported as the plugin card's review management actions (`review_db_settings`), not a setting. |
| RichPresence | `enabled` | BOOLEAN | `true` | ported |
| RichPresence | `serviceSettings` | COMPONENT | `` | ported as the tabbed provider configuration controls in `rich_presence_settings`, editing each backend's settings directly. |
| RichPresence | `abs_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `tosu_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `sfm_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `jf_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `gr_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `nd_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `px_enabled` | BOOLEAN | `false` | ported |
| RichPresence | `abs_serverUrl` | STRING | `""` | ported |
| RichPresence | `abs_username` | STRING | `""` | ported |
| RichPresence | `abs_password` | STRING | `""` | ported |
| RichPresence | `sfm_username` | STRING | `""` | ported |
| RichPresence | `sfm_shareUsername` | BOOLEAN | `false` | ported |
| RichPresence | `sfm_shareSong` | BOOLEAN | `true` | ported |
| RichPresence | `sfm_hideWithSpotify` | BOOLEAN | `false` | ported |
| RichPresence | `sfm_hideWithExternalRPC` | BOOLEAN | `false` | ported |
| RichPresence | `sfm_statusName` | STRING | `"Stats.fm"` | ported |
| RichPresence | `sfm_nameFormat` | SELECT | `NameFormat.StatusName` | ported |
| RichPresence | `sfm_useListeningStatus` | BOOLEAN | `true` | ported |
| RichPresence | `sfm_missingArt` | SELECT | `"StatsFmLogo"` | ported |
| RichPresence | `sfm_showLogo` | BOOLEAN | `true` | ported |
| RichPresence | `sfm_alwaysHideArt` | BOOLEAN | `false` | ported |
| RichPresence | `tosu_serverUrl` | STRING | `""` | ported |
| RichPresence | `tosu_privacyMode` | BOOLEAN | `false` | ported |
| RichPresence | `jf_serverUrl` | STRING | `""` | ported |
| RichPresence | `jf_apiKey` | STRING | `""` | ported |
| RichPresence | `jf_userId` | STRING | `""` | ported |
| RichPresence | `jf_nameDisplay` | SELECT | `"default"` | ported |
| RichPresence | `jf_customName` | STRING | `""` | ported |
| RichPresence | `jf_coverType` | SELECT | `"series"` | ported |
| RichPresence | `jf_episodeFormat` | SELECT | `"long"` | ported |
| RichPresence | `jf_showEpisodeName` | BOOLEAN | `false` | ported |
| RichPresence | `jf_overrideType` | SELECT | `"off"` | ported |
| RichPresence | `jf_showPausedState` | BOOLEAN | `true` | ported |
| RichPresence | `jf_privacyMode` | BOOLEAN | `false` | ported |
| RichPresence | `px_serverUrl` | STRING | `""` | ported |
| RichPresence | `px_token` | STRING | `""` | ported |
| RichPresence | `px_username` | STRING | `""` | ported |
| RichPresence | `px_showEpisodeName` | BOOLEAN | `true` | ported |
| RichPresence | `px_showCover` | BOOLEAN | `false` | ported |
| RichPresence | `px_showPausedState` | BOOLEAN | `true` | ported |
| RichPresence | `px_privacyMode` | BOOLEAN | `false` | ported |
| RichPresence | `gr_refreshInterval` | SLIDER | `15` | ported |
| RichPresence | `nd_serverUrl` | STRING | `""` | ported |
| RichPresence | `nd_username` | STRING | `""` | ported |
| RichPresence | `nd_password` | STRING | `""` | ported |
| RichPresence | `nd_clientId` | STRING | `""` | ported |
| RichPresence | `nd_showSmallImage` | BOOLEAN | `false` | ported |
| RichPresence | `nd_showAlbum` | BOOLEAN | `true` | ported |
| RichPresence | `nd_albumArtMode` | SELECT | `"none"` | ported |
| RichPresence | `nd_lastfmApiKey` | STRING | `""` | ported |
| RichPresence | `nd_refreshInterval` | SLIDER | `10` | ported |
| RichPresence | `nd_activityType` | SELECT | `2` | ported |
| RichPresence | `nd_nameString` | STRING | `"Navidrome"` | ported |
| RichPresence | `nd_detailsString` | STRING | `"{song}"` | ported |
| RichPresence | `nd_stateString` | STRING | `"{artist}"` | ported |
| RichPresence | `nd_largeTextString` | STRING | `"{album}"` | ported |
| RichPresence | `nd_statusDisplayType` | SELECT | `"artist"` | ported |
| RichPresence | `nd_hideOnPause` | BOOLEAN | `true` | ported |
| RPCEditor | `replacedAppIds` | COMPONENT | `` | ported |
| SaveFavoriteGIFs | `showToolboxButton` | BOOLEAN | `true` | ported |
| ScheduledMessages | `maxMessagesPerMinute` | SLIDER | `3` | ported |
| ScheduledMessages | `checkIntervalSeconds` | SLIDER | `10` | ported |
| ScheduledMessages | `showNotifications` | BOOLEAN | `true` | ported |
| ScheduledMessages | `showPhantomMessages` | BOOLEAN | `true` | ported |
| SecretRingToneEnabler | `onlySnow` | BOOLEAN | `false` | ported |
| SekaiStickers | `AutoCloseModal` | BOOLEAN | `true` | ported |
| SendTimestamps | `replaceMessageContents` | BOOLEAN | `true` | ported |
| ShikiCodeblocks | `theme` | SELECT | `themes[themeName] === themes.DarkPlus` | ported |
| ShikiCodeblocks | `customTheme` | STRING | `` | ported |
| ShikiCodeblocks | `tryDiscordHighlighter` | SELECT | `HighlighterSetting.Secondary` | ported |
| ShikiCodeblocks | `ignoredLanguages` | STRING | `"ansi"` | ported |
| ShikiCodeblocks | `useDevIcon` | SELECT | `DeviconSetting.Greyscale` | ported |
| ShikiCodeblocks | `bgOpacity` | SLIDER | `100` | ported |
| ShowAllMessageButtons | `noShiftDelete` | BOOLEAN | `true` | ported |
| ShowAllMessageButtons | `noShiftPin` | BOOLEAN | `true` | ported |
| ShowAllMessageButtons | `noQuickReacts` | BOOLEAN | `true` | ported |
| ShowBadgesInChat | `showEquicordDonor` | BOOLEAN | `true` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `EquicordDonorPosition` | NUMBER | `0` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `showEquicordContributor` | BOOLEAN | `true` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `EquicordContributorPosition` | NUMBER | `1` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `showVencordDonor` | BOOLEAN | `true` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `VencordDonorPosition` | NUMBER | `4` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `showVencordContributor` | BOOLEAN | `true` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `VencordContributorPosition` | NUMBER | `5` | nothing to act on yet: mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat |
| ShowBadgesInChat | `showDiscordProfile` | BOOLEAN | `true` | ported |
| ShowBadgesInChat | `DiscordProfilePosition` | NUMBER | `6` | ported |
| ShowBadgesInChat | `showDiscordNitro` | BOOLEAN | `true` | ported |
| ShowBadgesInChat | `DiscordNitroPosition` | NUMBER | `7` | ported |
| ShowBadgesInChat | `badgeSettings` | COMPONENT | `` | ported as the plugin card's own section (`show_badges_in_chat_settings`), not a setting. |
| ShowMeYourName | `messages` | BOOLEAN | `true` | ported |
| ShowMeYourName | `replies` | BOOLEAN | `true` | ported |
| ShowMeYourName | `mentions` | BOOLEAN | `true` | ported |
| ShowMeYourName | `typingIndicator` | BOOLEAN | `true` | ported |
| ShowMeYourName | `memberList` | BOOLEAN | `true` | ported |
| ShowMeYourName | `searchAutocomplete` | BOOLEAN | `true` | ported |
| ShowMeYourName | `profilePopout` | BOOLEAN | `true` | ported |
| ShowMeYourName | `voiceChannels` | BOOLEAN | `true` | ported |
| ShowMeYourName | `reactions` | BOOLEAN | `true` | ported |
| ShowMeYourName | `styleDirectMessagesList` | BOOLEAN | `true` | ported |
| ShowMeYourName | `styleDirectMessagesMessages` | BOOLEAN | `true` | ported |
| ShowMeYourName | `styleFriendsList` | BOOLEAN | `true` | ported |
| ShowMeYourName | `styleActiveNow` | BOOLEAN | `true` | ported |
| ShowMeYourName | `discriminators` | BOOLEAN | `true` | ported |
| ShowMeYourName | `hideDefaultAtSign` | BOOLEAN | `false` | ported |
| ShowMeYourName | `truncateAllNamesWithStreamerMode` | BOOLEAN | `true` | ported |
| ShowMeYourName | `removeDuplicates` | BOOLEAN | `true` | ported |
| ShowMeYourName | `ignoreFonts` | BOOLEAN | `false` | ported |
| ShowMeYourName | `ignoreEffects` | BOOLEAN | `true` | ported |
| ShowMeYourName | `animateEffects` | BOOLEAN | `false` | ported |
| ShowMeYourName | `alwaysAnimateEffects` | BOOLEAN | `false` | ported |
| ShowMeYourName | `gradientGlow` | BOOLEAN | `true` | ported |
| ShowMeYourName | `nameSeparator` | STRING | `" "` | ported |
| ShowMeYourName | `friendNameOnlyInDirectMessages` | BOOLEAN | `false` | ported |
| ShowMeYourName | `customNameOnlyInDirectMessages` | BOOLEAN | `false` | ported |
| ShowMeYourName | `includedNames` | STRING | `"{custom` | ported |
| ShowMeYourName | `customNameColor` | STRING | `"Role-25"` | ported |
| ShowMeYourName | `friendNameColor` | STRING | `"Role-25"` | ported |
| ShowMeYourName | `nicknameColor` | STRING | `"Role-25"` | ported |
| ShowMeYourName | `displayNameColor` | STRING | `"Role-25"` | ported |
| ShowMeYourName | `usernameColor` | STRING | `"Role-25"` | ported |
| ShowMeYourName | `triggerNameRerender` | BOOLEAN | `false` | ported |
| ShowRolesInChat | `showBots` | BOOLEAN | `false` | ported |
| ShowRolesInChat | `useRoleColor` | BOOLEAN | `true` | ported |
| ShowTimeoutDuration | `displayStyle` | SELECT | `DisplayStyle.Inline` | ported |
| SidebarChat | `persistSidebar` | BOOLEAN | `true` | ported |
| SidebarChat | `persistPopoutWindows` | BOOLEAN | `true` | ported |
| SidebarChat | `persistedPopoutWindowIds` | CUSTOM | `[] as string[]` | not ported: hidden internal popout persistence list managed automatically in `sidebar_chat.json` when `persistPopoutWindows` is enabled. |
| SidebarChat | `popoutAlwaysOnTop` | BOOLEAN | `true` | ported |
| Signature | `name` | STRING | `"a chronic discord user"` | ported |
| Signature | `textHeader` | STRING | `">"` | ported |
| Signature | `showIcon` | BOOLEAN | `true` | ported |
| Signature | `contextMenu` | BOOLEAN | `true` | ported |
| Signature | `isEnabled` | BOOLEAN | `true` | ported |
| SilenceUsers | `mutedUserIds` | STRING | `""` | ported |
| SilentTyping | `enabledGlobally` | BOOLEAN | `true` | ported |
| SilentTyping | `hideChatBoxTypingIndicators` | BOOLEAN | `false` | ported |
| SilentTyping | `hideMembersListTypingIndicators` | BOOLEAN | `false` | ported |
| SilentTyping | `hideDmListTypingIndicators` | BOOLEAN | `false` | ported |
| SilentTyping | `chatIcon` | BOOLEAN | `true` | ported |
| SilentTyping | `chatIconLeftClickAction` | SELECT | `"channel"` | ported |
| SilentTyping | `chatIconMiddleClickAction` | SELECT | `"settings"` | ported |
| SilentTyping | `chatIconRightClickAction` | SELECT | `"global"` | ported |
| SilentTyping | `chatContextMenu` | BOOLEAN | `true` | ported |
| SilentTyping | `defaultHidden` | BOOLEAN | `true` | ported |
| SilentTyping | `alwaysEnableInActiveVoiceChat` | BOOLEAN | `false` | ported |
| SilentTyping | `temporaryEnableThresholdServers` | NUMBER | `0` | ported |
| SilentTyping | `temporaryEnableThresholdDirectMessages` | NUMBER | `0` | ported |
| SilentTyping | `enabledLocations` | STRING | `""` | ported |
| SilentTyping | `disabledLocations` | STRING | `""` | ported |
| Snowfall | `typeOfSnow` | SELECT | `"text"` | ported |
| Snowfall | `maxSize` | SLIDER | `30` | ported |
| Snowfall | `speed` | SLIDER | `50` | ported |
| Snowfall | `flakesPerSecond` | SLIDER | `5` | ported |
| SongLink | `servicesSettings` | CUSTOM | `Object.fromEntries(Object.entries(Providers).map(([name` | ported |
| SongLink | `userCountry` | STRING | `"US"` | ported |
| SongLink | `includeMetadata` | BOOLEAN | `true` | ported |
| SongLink | `servicesComponent` | COMPONENT | `` | ported as interactive service enable/disable toggle chips in the plugin card's own section (`song_link_settings`), not a setting. |
| SongSpotlight | `collapseSongList` | BOOLEAN | `false` | ported |
| SongSpotlight | `profileSongsLimit` | SLIDER | `apiConstants.songLimit` | ported |
| SongSpotlight | `previewVolume` | SLIDER | `100` | ported |
| SongSpotlight | `manager` | COMPONENT | `` | ported as the Song Spotlight Manager controls and modal in `song_spotlight_settings` (`has_own_section`), not a stored setting. |
| SortFriends | `showDates` | BOOLEAN | `false` | ported |
| SplitLargeMessages | `sendDelay` | SLIDER | `1` | ported |
| SplitLargeMessages | `splitMode` | SELECT | `true }` | ported |
| SplitLargeMessages | `splitInSlowmode` | BOOLEAN | `false` | ported |
| SplitLargeMessages | `slowmodeMax` | SLIDER | `5` | ported |
| StatusPresets | `StatusPresets` | COMPONENT | `{}` | ported as persistent status presets (`plugin-status-presets`) via Keep in Set Custom Status, the Presets account submenu, and the plugin card's own section, not a setting. |
| StatusWhileActive | `statusToSet` | SELECT | `"dnd"` | ported |
| StickerBlocker | `showGif` | BOOLEAN | `true` | ported |
| StickerBlocker | `showMessage` | BOOLEAN | `false` | ported |
| StickerBlocker | `showButton` | BOOLEAN | `true` | ported |
| StickerBlocker | `blockedStickers` | STRING | `""` | ported |
| TextReplace | `replace` | COMPONENT | `` | ported as the plugin card's own section (Rule Tester and Import/Export JSON) alongside `stringRules` and `regexRules`, not a setting. |
| TextReplace | `stringRules` | CUSTOM | `makeEmptyRuleArray()` | ported |
| TextReplace | `regexRules` | CUSTOM | `makeEmptyRuleArray()` | ported |
| Timezones | `showOwnTimezone` | BOOLEAN | `true` | ported |
| Timezones | `twentyFourHourFormat` | BOOLEAN | `false` | ported |
| Timezones | `showTimezoneInfo` | BOOLEAN | `true` | ported |
| Timezones | `showMessageHeaderTime` | BOOLEAN | `true` | ported |
| Timezones | `recipientTimezoneInDms` | BOOLEAN | `false` | ported |
| Timezones | `showProfileTime` | BOOLEAN | `true` | ported |
| Timezones | `useDatabase` | BOOLEAN | `true` | ported |
| Timezones | `preferDatabaseOverLocal` | BOOLEAN | `true` | ported |
| Timezones | `showLocalTimezone` | BOOLEAN | `false` | ported |
| Timezones | `databaseUrl` | STRING | `"https://timezone.creations.works"` | ported |
| Timezones | `databaseUrlPermission` | COMPONENT | `` | not ported: not needed in a native desktop client (requests go only when `useDatabase` is enabled). |
| Timezones | `setDatabaseTimezone` | COMPONENT | `` | ported as the timezone zone picker and local override controls in `timezones_settings` and user context menus, not a setting. |
| Timezones | `resetDatabaseTimezone` | COMPONENT | `` | ported as the reset action button in `timezones_settings` and user context menus, not a setting. |
| Timezones | `askedTimezone` | BOOLEAN | `false` | ported |
| Title | `title` | STRING | `"Equicord"` | ported |
| ToastNotifications | `position` | SELECT | `"bottom-left"` | ported |
| ToastNotifications | `timeout` | SLIDER | `5` | ported |
| ToastNotifications | `opacity` | SLIDER | `100` | ported |
| ToastNotifications | `maxNotifications` | SLIDER | `3` | ported |
| ToastNotifications | `disableInStreamerMode` | BOOLEAN | `true` | ported |
| ToastNotifications | `respectDoNotDisturb` | BOOLEAN | `false` | ported |
| ToastNotifications | `directMessages` | BOOLEAN | `true` | ported |
| ToastNotifications | `groupMessages` | BOOLEAN | `true` | ported |
| ToastNotifications | `friendServerNotifications` | BOOLEAN | `true` | ported |
| ToastNotifications | `ignoreUsers` | STRING | `""` | ported |
| ToastNotifications | `notifyFor` | STRING | `""` | ported |
| ToastNotifications | `exampleButton` | COMPONENT | `` | ported as the Preview Example Toast button in `toast_notifications_settings`, not a setting. |
| ToggleVideoBind | `keyBind` | STRING | `"KeyX"` | ported |
| ToggleVideoBind | `reqCtrl` | BOOLEAN | `true` | ported |
| ToggleVideoBind | `reqShift` | BOOLEAN | `true` | ported |
| ToggleVideoBind | `reqAlt` | BOOLEAN | `false` | ported |
| ToneIndicators | `prefix` | STRING | `"/"` | ported |
| ToneIndicators | `customIndicators` | STRING | `""` | ported |
| Translate | `receivedInput` | STRING | `"auto"` | ported |
| Translate | `receivedOutput` | STRING | `"en"` | ported |
| Translate | `sentInput` | STRING | `"auto"` | ported |
| Translate | `sentOutput` | STRING | `"en"` | ported |
| Translate | `service` | SELECT | `"google"` | ported |
| Translate | `deeplApiKey` | STRING | `""` | ported |
| Translate | `kagiSession` | STRING | `""` | ported |
| Translate | `autoTranslate` | BOOLEAN | `false` | ported |
| Translate | `showAutoTranslateTooltip` | BOOLEAN | `true` | ported |
| Translate | `manageTranslateSettings` | COMPONENT | `` | ported as interactive service, language pair, and key selection controls in `translate_settings`, not a setting. |
| UnitConverter | `myUnits` | SELECT | `true` | ported |
| UniversalMention | `globalMention` | BOOLEAN | `false` | ported |
| UniversalMention | `onlyDMUsers` | BOOLEAN | `false` | ported |
| UnreadCountBadge | `showOnMutedChannels` | BOOLEAN | `false` | ported |
| UnreadCountBadge | `notificationCountLimit` | BOOLEAN | `false` | ported |
| UrlHighlighter | `patterns` | COMPONENT | `[] as PatternEntry[]` | ported |
| UrlHighlighter | `boldUrls` | BOOLEAN | `false` | ported |
| UrlHighlighter | `highlightEmbeds` | BOOLEAN | `false` | ported |
| UserVoiceShow | `showInUserProfileModal` | BOOLEAN | `true` | ported |
| UserVoiceShow | `showInMemberList` | BOOLEAN | `true` | ported |
| UserVoiceShow | `showInMessages` | BOOLEAN | `true` | ported |
| VcNarrator | `voice` | COMPONENT | `` | ported as the OS TTS voice selector in `vc_narrator_settings` (`plugins::vc_narrator::selected_voice_id`), refreshed via `Speech::refresh_voices`. |
| VcNarrator | `volume` | SLIDER | `1` | ported |
| VcNarrator | `rate` | SLIDER | `1` | ported |
| VcNarrator | `sayOwnName` | BOOLEAN | `false` | ported |
| VcNarrator | `latinOnly` | BOOLEAN | `false` | ported |
| VcNarrator | `joinMessage` | STRING | `"{{USER}} joined"` | ported |
| VcNarrator | `leaveMessage` | STRING | `"{{USER}} left"` | ported |
| VcNarrator | `moveMessage` | STRING | `"{{USER}} moved to {{CHANNEL}}"` | ported |
| VcNarrator | `muteMessage` | STRING | `"{{USER}} muted"` | ported |
| VcNarrator | `unmuteMessage` | STRING | `"{{USER}} unmuted"` | ported |
| VcNarrator | `deafenMessage` | STRING | `"{{USER}} deafened"` | ported |
| VcNarrator | `undeafenMessage` | STRING | `"{{USER}} undeafened"` | ported |
| VCPanelSettings | `title1` | COMPONENT | `` | not ported: section heading in the upstream card UI; settings appear directly on VCPanelSettings. |
| VCPanelSettings | `uncollapseSettingsByDefault` | BOOLEAN | `false` | ported |
| VCPanelSettings | `title2` | COMPONENT | `` | not ported: section heading in the upstream card UI; settings appear directly on VCPanelSettings. |
| VCPanelSettings | `outputVolume` | BOOLEAN | `true` | ported |
| VCPanelSettings | `inputVolume` | BOOLEAN | `true` | ported |
| VCPanelSettings | `outputDevice` | BOOLEAN | `true` | ported |
| VCPanelSettings | `inputDevice` | BOOLEAN | `true` | ported |
| VCPanelSettings | `camera` | BOOLEAN | `false` | ported |
| VCPanelSettings | `title3` | COMPONENT | `` | not ported: section heading in the upstream card UI; settings appear directly on VCPanelSettings. |
| VCPanelSettings | `showOutputVolumeHeader` | BOOLEAN | `true` | ported |
| VCPanelSettings | `showInputVolumeHeader` | BOOLEAN | `true` | ported |
| VCPanelSettings | `showOutputDeviceHeader` | BOOLEAN | `false` | ported |
| VCPanelSettings | `showInputDeviceHeader` | BOOLEAN | `false` | ported |
| VCPanelSettings | `showVideoDeviceHeader` | BOOLEAN | `false` | ported |
| ViewRaw | `clickMethod` | SELECT | `"Left"` | ported |
| ViewRaw | `messageContextMenu` | BOOLEAN | `false` | ported |
| ViewRaw | `sortKeys` | BOOLEAN | `true` | ported |
| ViewRaw | `stripSensitiveData` | BOOLEAN | `true` | ported |
| VoiceButtons | `showChatButton` | BOOLEAN | `true` | ported |
| VoiceButtons | `showMuteButton` | BOOLEAN | `true` | ported |
| VoiceButtons | `showDeafenButton` | BOOLEAN | `true` | ported |
| VoiceButtons | `muteSoundboard` | BOOLEAN | `true` | ported |
| VoiceButtons | `disableVideo` | BOOLEAN | `true` | ported |
| VoiceButtons | `useServer` | BOOLEAN | `false` | ported |
| VoiceButtons | `serverSelf` | BOOLEAN | `false` | ported |
| VoiceButtons | `showButtonsSelf` | SELECT | `"display"` | ported |
| VoiceButtons | `whichNameToShow` | SELECT | `"both"` | ported |
| VoiceButtons | `buttonPosition` | SELECT | `"left"` | ported |
| VoiceChannelLog | `logJoinLeave` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `logSoundboard` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `logMuteDeafen` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `logVideo` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `logStream` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `logActivity` | BOOLEAN | `true` | ported |
| VoiceChannelLog | `ignoreBlockedUsers` | BOOLEAN | `false` | ported |
| VoiceChannelLog | `soundboardFileType` | SELECT | `".ogg"` | ported |
| VoiceChannelLog | `soundboardVolume` | SLIDER | `0.5` | ported |
| VoiceChatUtilities | `waitAfter` | SLIDER | `5` | ported |
| VoiceChatUtilities | `waitSeconds` | SLIDER | `2` | ported |
| VoiceJoinMessages | `friendDirectMessages` | BOOLEAN | `true` | ported |
| VoiceJoinMessages | `friendDirectMessagesShowMembers` | BOOLEAN | `true` | ported |
| VoiceJoinMessages | `friendDirectMessagesShowMemberCount` | BOOLEAN | `false` | ported |
| VoiceJoinMessages | `friendDirectMessagesSelf` | BOOLEAN | `false` | ported |
| VoiceJoinMessages | `friendDirectMessagesSilent` | BOOLEAN | `false` | ported |
| VoiceJoinMessages | `allowedFriends` | STRING | `""` | ported |
| VoiceJoinMessages | `ignoredFriends` | STRING | `""` | ported |
| VoiceJoinMessages | `ignoreBlockedUsers` | BOOLEAN | `true` | ported |
| VoiceRejoin | `rejoinDelay` | SLIDER | `2` | ported |
| VoiceRejoin | `rejoinTimeout` | SLIDER | `30` | ported |
| VoiceRejoin | `preventReconnectIfCallEnded` | SELECT | `"both"` | ported |
| VoiceRejoin | `applyOnlyToDms` | BOOLEAN | `false` | ported |
| WaitForSlot | `autoJoin` | BOOLEAN | `false` | ported |
| WaitForSlot | `notificationSound` | BOOLEAN | `true` | ported |
| WhitelistedEmojis | `defaultEmojis` | BOOLEAN | `true` | ported |
| WhitelistedEmojis | `serverEmojis` | BOOLEAN | `true` | ported |
| WhitelistedEmojis | `disableToasts` | BOOLEAN | `false` | ported |
| WhitelistedEmojis | `whiteListedEmojis` | COMPONENT | `` | not ported: kept apart from the settings (storage key plugin-whitelisted-emojis), edited by the picker and settings card. |
| WhitelistedEmojis | `exportEmojis` | COMPONENT | `` | ported as the plugin card's Export JSON button (`whitelisted_emojis_settings`), not a setting. |
| WhitelistedEmojis | `importEmojis` | COMPONENT | `` | ported as the plugin card's Import JSON box and button (`whitelisted_emojis_settings`), not a setting. |
| WhitelistedEmojis | `resetEmojis` | COMPONENT | `` | ported as the plugin card's Reset button (`whitelisted_emojis_settings`), not a setting. |
| WhosWatching | `showPanel` | BOOLEAN | `true` | ported |
| WigglyText | `intensity` | SLIDER | `4` | ported |
| WriteUpperCase | `blockedWords` | STRING | `"http` | ported |
| XSOverlay | `webSocketPort` | NUMBER | `42070` | ported |
| XSOverlay | `preferUDP` | BOOLEAN | `false` | ported |
| XSOverlay | `botNotifications` | BOOLEAN | `false` | ported |
| XSOverlay | `serverNotifications` | BOOLEAN | `true` | ported |
| XSOverlay | `dmNotifications` | BOOLEAN | `true` | ported |
| XSOverlay | `groupDmNotifications` | BOOLEAN | `true` | ported |
| XSOverlay | `callNotifications` | BOOLEAN | `true` | ported |
| XSOverlay | `pingColor` | STRING | `"#7289da"` | ported |
| XSOverlay | `channelPingColor` | STRING | `"#8a2be2"` | ported |
| XSOverlay | `soundPath` | STRING | `"default"` | ported |
| XSOverlay | `timeout` | NUMBER | `3` | ported |
| XSOverlay | `lengthBasedTimeout` | BOOLEAN | `true` | ported |
| XSOverlay | `opacity` | SLIDER | `1` | ported |
| XSOverlay | `volume` | SLIDER | `0.2` | ported |
