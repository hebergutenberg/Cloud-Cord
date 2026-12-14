<div align="center">

# gravecord

<img src="docs/media/icon.svg" alt="gravecord icon" width="128" height="128">

**The Discord desktop client, rebuilt as a native Windows app in Rust.**<br>
No Electron and no browser engine behind the interface. It looks and behaves like the official client, and it ships with 328 Vencord and Equicord plugins built in.

<a href="https://github.com/LoreanXavier/gravecord/releases/latest"><img src="https://img.shields.io/badge/Download%20for%20Windows-5865F2?style=for-the-badge&logo=windows&logoColor=white" alt="Download gravecord for Windows"></a>
<a href="https://www.patreon.com/loreanxavier"><img src="https://img.shields.io/badge/Support%20gravecord%20on%20Patreon-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Support gravecord on Patreon"></a>
<a href="https://discord.gg/8UV9SQTtAB"><img src="https://img.shields.io/badge/Join%20the%20Discord%20server-5865F2?style=for-the-badge&logo=discord&logoColor=white" alt="Join the official gravecord Discord server"></a>

![Release](https://img.shields.io/github/v/release/LoreanXavier/gravecord?style=flat-square&label=release&color=5865F2)
![Downloads](https://img.shields.io/github/downloads/LoreanXavier/gravecord/total?style=flat-square&color=2b2b2b)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-2b2b2b?style=flat-square)
![Built with](https://img.shields.io/badge/Rust%20%2B%20GPUI-2b2b2b?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-GPL--3.0--or--later-2b2b2b?style=flat-square)

<img src="docs/media/demo.gif" alt="gravecord running: switching servers, opening a chat, a profile and the plugin list" width="100%">

**[Why](#why-gravecord) · [Screenshots](#screenshots) · [Install](#install) · [Features](#features) · [Plugins](#built-in-plugins) · [Your data](#your-account-and-your-data) · [Status](#status) · [Building](#building-from-source) · [Community](#community) · [Support](#support)**

</div>

> [!IMPORTANT]
> **gravecord is made by one person in their spare time.** If you want to see it finished, please consider supporting it on [**Patreon**](https://www.patreon.com/loreanxavier).

> [!WARNING]
> gravecord is an unofficial client. It is not made or endorsed by Discord, and third-party clients are against Discord's terms: using one is your own decision, on your own account. It is pre-1.0, so some screens are still missing (see [Status](#status)).

## Why gravecord

The official Discord desktop app is a web application running inside Electron. gravecord is the same client written
again as one native program: Rust throughout, drawn on the GPU with [GPUI](https://github.com/zed-industries/zed), the
UI framework of the Zed editor.

- **Native, not a wrapper.** One program and a ~45 MB installer (down from 61.1 MB). No Chromium, no Node, no web page
  behind the interface.
- **Low memory use, measured locally.** No `SetProcessWorkingSetSize` page-out tricks. On a recorded account replay
  (untrimmed focused working set, 0 plugins), 0.5.0 starts at **30.9 MiB** (`32.4 MB`) and settles at **40.8 MiB**
  (`42.8 MB`) idle, compared to **74.7 MB** on Discord Phoenix 2.0.2 and **141.6 MB** on gravecord 0.4. On a real
  logged-in 19-server account (901 channels, 19k member rows, photo browsing, Shop and Discover), 0.5.0 stays around
  **60.7 to 66.1 MiB** with 0 plugins and **73.7 to 85.7 MiB** with **155 plugins enabled**, and occluded windows draw
  **0 frames/min**.
- **It looks like Discord, because it is measured against Discord.** Every screen is compared element by element
  against captures of a pinned official build (desktop 1.0.9267, web build 667580). Stores, actions, routes and
  strings keep their official names.
- **Calls that work with everyone else.** Voice, camera and Go Live with end-to-end encryption (DAVE), zero-copy D3D11
  NV12 hardware H.264 encode and decode on isolated capture and encode devices, noise suppression and echo cancellation.
- **Spotify Listen Along.** Launches Spotify if it is closed, stays in sync with clock-skew and drift correction,
  supports podcasts and shared-server listeners, and includes a native status bar with re-sync and device picker controls.
- **328 plugins built in.** Vencord and Equicord plugins rewritten in Rust and compiled into the client. Nothing is
  injected and nothing is patched, so a Discord update cannot break them. All of them are off until you turn them on.
- **Nothing phones home.** There is no gravecord server, account or analytics. It talks to Discord, and to GitHub
  for updates.

Web content that has to stay web content (Activities, the captcha, embedded video players) runs in a separate
WebView2 host. Everything else is native.

### Memory and footprint (measured locally)

All numbers below were measured directly on the same Windows machine using `GetProcessMemoryInfo`, `VirtualQueryEx` and
`Win32_PerfRawData_PerfProc_Process.WorkingSetPrivate`. Windows Task Manager displays binary `MiB` labeled as "MB".
Both replay and real multi-server account figures are shown separately below with no `SetProcessWorkingSetSize(-1, -1)`
trimming.

**1. Real multi-server account (19 servers, 901 channels, ~19k member rows, untrimmed `MiB`):**

| Stage | 0 plugins (PWS) | 0 plugins (Commit / Heap) | 155 plugins enabled (PWS) | 155 plugins (Commit / Heap) |
| - | -: | -: | -: | -: |
| Fresh start (1 channel) | **62.0 MiB** *(was 72.2)* | 120.6 / 27.3 MiB | **73.7 MiB** *(was 83.5)* | 136.1 / 33.1 MiB |
| Active browse (4 photo channels) | **60.7 MiB** *(was 93.2, -35%)* | 125.0 / 21.7 MiB | **85.7 MiB** *(was 137.4, -38%)* | 156.9 / 50.4 MiB |
| Live Shop open (peak screen) | 114.4 MiB *(was 121.5)* | 192.2 / 61.8 MiB | 136.4 MiB *(was 199.8, -32%)* | 220.0 / 93.5 MiB |
| After Shop + Discover | **76.4 MiB** *(was 116.9, -35%)* | 140.1 / 36.5 MiB | **92.6 MiB** *(was 173.8, -47%)* | 180.3 / 63.0 MiB |
| Idle 30 s | **66.1 MiB** *(was 95.2, -31%)* | 134.7 / 34.5 MiB | **80.2 MiB** *(was 143.1, -44%)* | 154.7 / 49.1 MiB |
| Unfocused | **65.3 MiB** *(was 90.4, -28%)* | 131.3 / 30.7 MiB | **82.1 MiB** *(was 136.8, -40%)* | 151.6 / 45.0 MiB |
| Session peak commit | - | **297.4 MiB** *(was 375.4)* | - | **312.2 MiB** *(was 457.2, -32%)* |

**2. Recorded account replay (0 plugins, focused, untrimmed):**

| Client | Private Working Set | Private Commit (`PrivateUsage`) | `MEM_PRIVATE` | Peak Commit |
| - | -: | -: | -: | -: |
| **gravecord 0.5.0** (fresh start) | **30.9 MiB** *(32.4 MB)* | - | - | - |
| **gravecord 0.5.0** (post-browse idle) | **40.8 MiB** *(42.8 MB)* | **100.2 MiB** *(105.1 MB)* | **59.0 MiB** *(61.8 MB)* | **218.5 MiB** *(229.1 MB)* |
| **Discord Phoenix 2.0.2** (focused) | 74.7 MB | - | - | - |
| **gravecord before 0.5.0 memory work** | 97.0 MiB *(101.7 MB)* | 219.3 MiB *(230.0 MB)* | 176.2 MiB *(184.8 MB)* | 633.8 MiB *(664.6 MB)* |
| **gravecord 0.4** (focused) | 141.6 MB | - | - | - |

**3. Unauthenticated login screen (isolated `AppData`, 60 s open) and package size:**

| Metric | **gravecord 0.5.0** | **RustCord v0.4.45** *(tested locally)* |
| - | -: | -: |
| Installer (`.exe`) | ~44.7 MB *(42.6 MiB)* | **19.6 MB** |
| Unpacked `.exe` *(gravecord includes 7 MiB DeepFilterNet 3 model)* | 146.7 MB *(139.9 MiB)* | **48.5 MB** |
| Built-in plugins *(counted in source)* | **328** | 22 |
| First visible window *(warm / cold)* | **0.23 s** / 1.63 s | 0.74 s / **1.18 s** |
| Child processes on login | **0** *(native login)* | **7** `msedgewebview2.exe` *(266.2 to 268.7 MiB PWS, 365.5 to 367.1 MiB commit)* |
| Main process Private Working Set (60 s) | 46.5 MiB *(48.8 MB, untrimmed)* | 3.8 to 4.0 MiB *(calls `SetProcessWorkingSetSize(-1, -1)`)* |
| Main process `MEM_PRIVATE` (60 s, excl. children) | **64.4 MiB** *(67.5 MB)* | 78.5 MiB *(82.3 MB)* |
| Main process `PrivateUsage` commit (60 s, excl. children) | 105.7 MiB *(110.8 MB)* | **90.3 MiB** *(94.7 MB)* |
| **Total process-tree Private Working Set (60 s)** | **46.5 MiB** *(48.8 MB)* | 270.1 to 272.5 MiB *(5.8x higher)* |
| **Total process-tree Commit (60 s)** | **105.7 MiB** *(110.8 MB)* | 455.8 to 457.4 MiB *(4.3x higher)* |

*(RustCord uses WebView2 for its login screen, captchas and embeds; its login WebView2 closes after sign-in. Logged-in RAM numbers for RustCord are omitted because it has no local replay server and this table only lists numbers measured directly on identical workloads.)*

## Screenshots

| | |
| - | - |
| <img src="docs/media/dm-profile.webp" alt="A direct message with the profile panel open"> | <img src="docs/media/voice-call.webp" alt="A voice channel with several people in a call"> |
| **Direct messages and profiles** | **Voice and video calls** |
| <img src="docs/media/go-live.webp" alt="Sharing a screen with Go Live"> | <img src="docs/media/plugins.webp" alt="The built-in plugin list in settings"> |
| **Go Live** | **328 built-in plugins** |
| <img src="docs/media/pickers.webp" alt="The emoji picker open over a chat"> | <img src="docs/media/settings.webp" alt="The appearance settings with the theme list"> |
| **Emoji picker with server emoji** | **Settings and themes** |
| <img src="docs/media/quick-switcher.webp" alt="The quick switcher listing recent channels, mentions and unread channels"> | <img src="docs/media/hero-light.webp" alt="A server text channel in the light theme"> |
| **Quick switcher (Ctrl+K)** | **Light, dark and Midnight themes** |

## Your account and your data

gravecord talks to Discord. It does not talk to me: there is no gravecord server, no gravecord account and no
analytics service, so there is nothing of yours that I receive, keep or could sell.

- **What it connects to:**
  - **Discord's own services:** the API, gateway, CDN, media proxy and voice servers, the same ones the official app
    uses.
  - **With default settings, only a few other hosts:**
    - GitHub, for update checks
    - content Discord shows from other sites, loaded as the official app loads it: Spotify players and cover art,
      Twitch and YouTube previews, GIF previews, and hCaptcha when Discord asks for a captcha
  - YouTube, Twitch and TikTok players load only when you press Play.
  - If your system's DNS cannot reach Discord, gravecord looks up Discord's host names through Cloudflare and
    Google DNS-over-HTTPS for the rest of that session.
  - BetterDiscord's theme store is contacted only when you open the Store tab in Themes settings.
  - **Other sites get nothing of your Discord identity.** Requests gravecord makes to any host that is not Discord's
    use a separate, plain connection: a generic browser user agent and none of the Discord client's headers (no
    client information, no system language or time zone, no Discord referer), no cookies and no token. Such a site
    sees your IP address and the address that was asked for. Two official headers remain, as in the official app:
    video and Spotify players in a web view send the referer `https://discord.com/`, and the Spotify connection for
    Listen Along sends the origin `https://discordapp.com` ([PRIVACY.md](PRIVACY.md)).
- **What Discord receives:**
  - What it needs to work: your messages, actions and presence.
  - The same client-information header the official app sends: Windows version, system language, client version.
  - gravecord does not send the official app's background analytics: tracking events, metrics, crash reports.
  - Two buttons send diagnostics to Discord, and only when you use them: the Game Overlay's Report a Problem form and
    Upload Logs.
  - What the official app's protocol also sends: the experiments request before login, gateway heartbeats that say
    whether the app is in use, and which GIF you picked from the picker. [PRIVACY.md](PRIVACY.md) lists them.
- **Your token:**
  - **Where it is kept:** in Windows Credential Manager, encrypted by Windows for your user account. It is never
    kept in gravecord's own files, logs or backups.
  - **Where it goes:** only to Discord. Picture and file downloads, plugin services and update checks never carry it.
- **Plugins:**
  - Every plugin is off until you turn it on, except MessageClickActions, which talks only to Discord.
  - The few plugins that use another service say so in the list below and in [PRIVACY.md](PRIVACY.md). For example,
    Translate+ sends a message's text to Google's translation service when you click Translate.
- **On your PC:** settings, a start cache (your server list and the last channel's recent messages) and picture
  caches, in `%LOCALAPPDATA%\gravecord`. Logs are written only while Debug Logging is on (nightly tester builds always
  keep one), plus a crash log if the app crashes. Nothing is uploaded unless you click Upload Logs.
- **Open source:** every statement here can be checked in the code. [PRIVACY.md](PRIVACY.md) lists each kind of
  connection the app makes and what it receives.

| Destination | Why | On by default? |
| - | - | - |
| Discord (API, gateway, CDN, media proxy, voice) | Everything the client does | Yes |
| GitHub API and downloads | Update checks and update downloads (installed copies only) | Yes |
| Cloudflare and Google DNS-over-HTTPS | Looking up Discord's hosts when the system DNS fails to reach them | Yes, only after that failure |
| BetterDiscord theme store | The Store tab in Themes settings | Only when you open it |
| Spotify (images, embedded player; API only if your Discord account has Spotify connected) | Activities, Spotify link players, Listen Along | Yes, as in the official app |
| Twitch and YouTube image servers, the GIF provider's image host | Activity pictures and GIF previews | Yes, as in the official app |
| hCaptcha, Activities (`*.discordsays.com`) | Captcha when Discord asks for one; an Activity you launch | When needed |
| YouTube, Twitch, TikTok players | A video embed you press Play on | When you press Play |
| Equicord badges, UserPFP, USRBG | GlobalBadges, UserPFP and USRBG plugins | No, plugin only |
| Decor, Streaks | Decor and Streaks plugins (Streaks only after you sign in to it) | No, plugin only |
| Google Translate, serversmp (Toki Pona) | Translate+ plugin, on click | No, plugin only |
| `sponsor.ajay.app`, `dearrow-thumb.ajay.app` | Dearrow plugin, when a YouTube embed renders | No, plugin only |
| `api.github.com` | GitHubRepos plugin, when viewing GitHub tabs/cards | No, plugin only |
| `api.song.link` | SongLink plugin, on music links | No, plugin only |
| `embed.tidal.com` | TidalEmbeds plugin, when viewing TIDAL embeds | No, plugin only |
| `timezone.creations.works` (or configured database URL) | Timezones plugin, when database lookup is on | No, plugin only |
| Google Translate, DeepL, Kagi | Translate and MessageTranslate plugins, on demand or when enabled | No, plugin only |
| Tenor or Giphy | GifProviderSwitcher plugin | No, plugin only |
| The Dog API, The Cat API, nekos.best, Reddit | MoreCommands plugin, when you run its commands | No, plugin only |
| `spotify.link`, `s.team` | OpenInApp plugin, to expand a short link you click | No, plugin only |
| `github.com/Equicord/Equibored` | Animalese, Equissant, KeyboardSounds, and Moyai audio assets | No, plugin only |
| `ws.audioscrobbler.com`, `api.listenbrainz.org` (or custom URL), `musicbrainz.org`, `coverartarchive.org` | MusicRichPresence plugin, to fetch your current scrobble and cover art | No, plugin only |
| `raw.githubusercontent.com` (`VenPlugs/petpet`) | PetPet plugin, to download hand overlay frames when `/petpet` runs | No, plugin only |
| `manti.vendicated.dev` | ReviewDB plugin, to read and post profile user reviews | No, plugin only |
| `fonts.google.com`, `fonts.googleapis.com`, `fonts.gstatic.com` | FontLoader plugin, to search and load Google Fonts | No, plugin only |
| User-configured servers (AudioBookShelf, Jellyfin, Plex, Navidrome, tosu), `api.stats.fm`, `gensokyoradio.net`, `ws.audioscrobbler.com` | RichPresence plugin, to poll active media and presence status | No, plugin only |
| `cdn.jsdelivr.net` or configured `customTheme` URL | ShikiCodeblocks plugin, to download VS Code code block themes | No, plugin only |
| `store.line.me`, sticker CDNs | MoreStickers plugin, to import LINE packs and download sticker files | No, plugin only |
| `lyrica.thororen.com`, `translate.googleapis.com`, local Tidal WebSocket | MusicControls plugin, for synced lyrics, translations, and TidaLuna controls | No, plugin only |
| `st.ayaka.one`, `raw.githubusercontent.com` | SekaiStickers plugin | No, plugin only |
| `dc.songspotlight.nexpid.xyz`, music preview APIs | SongSpotlight plugin (sign-in on request; public profile preview lookups) | No, plugin only |
| User-chosen file host (Zipline, S3, WebDAV, Nest, E-Z Host, Gofile, Catbox, Litterbox, PixelDrain, PixelVault, custom/ShareX) and `discord.nfp.is` | FileUpload plugin, when uploading files outside Discord | No, plugin only |

**Verifying what you run:**

- **Updates:** an installed copy downloads updates from GitHub over HTTPS, and runs one only if it matches GitHub's
  checksum and is signed with the project's Ed25519 release key, which is built into the app (see
  [Automatic updates](#automatic-updates)).
- **What the signature proves:** who published the build, not which source it came from. Releases are built by the
  maintainer, not on a public build server.
- **Which commit a build says it is:** every build is stamped with the git commit it was built from, and marked
  `dirty` when its source had uncommitted changes. The settings sidebar shows it next to the version, for example
  `0.1.0 (1a2b3c4) (x64)`, and every `panic.log` entry names it. `cargo xtask package` refuses to make a release from
  a working tree with changes or from a commit that is on neither `integration` nor `main`, and prints the commit,
  which the release notes give. The stamp says which source a release claims; it does not prove it.
- **How to be sure:** [build it from source](#building-from-source) yourself, from the commit a release names.

## Built-in plugins

gravecord ships native ports of popular [Vencord](https://github.com/Vendicated/Vencord) and
[Equicord](https://github.com/Equicord/Equicord) plugins:

- **How they are built:** they are rewritten in Rust and compiled into the client. There is no injection, no mod
  loader and no patching of Discord's code, so a Discord update cannot break them the way it breaks a client-mod
  patch. They update with the app.
- **Defaults:** every plugin is off until you turn it on in Settings > Gravecord > Plugins. The one exception is
  MessageClickActions, which provides double-click to edit.
- **Turning them all off:** the master switch on the Gravecord page turns every plugin off at once.
- **Plugins off means official:** `cargo xtask plugins-off` checks a set of scenarios with the plugins off against
  the app without plugin code, and fails on one differing pixel.
- **Settings:** plugin ids and setting names are the originals', so an Equicord or Vencord backup imports as it is
  (see [Backup & Restore](#backup--restore)).

**Credit:** every port is a rewrite of a Vencord or Equicord plugin and follows its behaviour, so each one is a
derivative of that plugin and keeps its licence: GPL-3.0-or-later, the same as gravecord. The authors column below
names the people each original credits in its `authors` field, and [PLUGINS.md](PLUGINS.md) gives the source file
each port follows. MuteChannelMentions is a user plugin by ShaggyLorean. Thanks to these authors and to everyone who
contributed to the two projects:

- [Vencord](https://github.com/Vendicated/Vencord): Copyright (c) Vendicated and contributors, GPL-3.0-or-later.
- [Equicord](https://github.com/Equicord/Equicord): Copyright (c) Equicord contributors (a fork of Vencord),
  GPL-3.0-or-later.

**Coverage:** 328 plugins are ported. 17 more are things gravecord already does without a plugin, and 1 is
planned and not listed here. [PLUGINS.md](PLUGINS.md) has the full status table, with each plugin's source and settings.
Plugin names are the ones the Plugins page shows. Plugins marked † can reach a site outside Discord once turned on; [PRIVACY.md](PRIVACY.md) says what each one sends.

<details>
<summary><b>The 328 ported plugins</b></summary>

| Plugin | From | Authors | What it does |
| - | - | - | - |
| AccountPanelServerProfile | Vencord | Nuckyz, Relitrix | Right-click your account panel to view your profile in the current server. |
| AddAttachments | Vencord | Lumap | Adds an attach button while editing your own message to upload and append more files. |
| AltKrispSwitch | Equicord | newwares | The voice panel's noise suppression switch turns suppression off instead of falling back to Standard. |
| AlwaysAnimate | Vencord | Fiery | Plays animated avatars, server icons, nameplates and gradient role names without hovering. |
| AlwaysExpandProfiles | Equicord | thororen | Opens the full profile wherever a profile popout would open. |
| AlwaysTrust | Vencord | zt, trey | Opens links without the "Leaving Discord" prompt; deleting a server asks a simple confirmation instead of its typed name. |
| Animalese † | Equicord | ryanamay, Mocha | Plays Animal Crossing style babble when incoming messages arrive. |
| AnonymiseFileNames | Vencord | fawn | Renames uploaded files as they are sent, with a per-file switch. |
| AtSomeone | Equicord | Joona | Offers `@someone` in autocomplete and replaces it with a random member mention on send. |
| AutoDNDWhilePlaying | Vencord | thororen | Switches your status (Do Not Disturb by default) while a game runs, and back after. |
| AutoJumpToMessage | Equicord | k304 | Automatically opens the channel when a desktop notification arrives on an unmuted channel. |
| AutoZipper | Equicord | SSnowly | Zips files matching configured extensions and dropped folders before upload. |
| BannersEverywhere | Equicord | lillith <3, AutumnVN | Draws user profile or USRBG banners behind member list and DM rows. |
| BetterActivities † | Equicord | D3SOX, ArjixWasTaken, AutumnVN, thororen | Shows activity icons in the member and DM lists, and every activity in profiles. |
| BetterAudioPlayer | Equicord | creations | Draws a waveform and frequency bars over audio players while they play. |
| BetterBackreading | Equicord | Etorix | Improves scrolling through older messages with larger buffers, custom fetch counts, saved channel scroll positions, and an earlier Jump To Present button. |
| BetterBanReasons | Equicord | Inbestigator, yonn2222 | Adds custom ban reason presets and a free-text default to the ban dialog. |
| BetterBlockedUsers | Equicord | TheArmagan | Groups blocked and ignored messages and opens a blocked person's profile without the prompt. |
| BetterCommands | Equicord | thororen | Adds /refresh to reload the command list of the open channel or server. |
| BetterFolders | Vencord | Juby210, AutumnVN, Nuckyz | Shows open server folders in a sidebar of their own, with folder rules. |
| BetterForwards | Equicord | thororen, sadan, nin0dev, VillainsRule, Davri | Lets you choose which attachments and embeds to forward, and shows where a forward came from. |
| BetterGifAltText | Vencord | V | Gives GIFs without a description an alt text made from the words of their file name. |
| BetterGifPicker | Vencord | Samwich | Opens the GIF picker on Favorites. |
| BetterImageEditor | Equicord | heart_menace | Adds a persistent recent-pictures library shelf, crop memory, and cropped copy saving to the native image cropper. |
| BetterInvites | Equicord | iamme, thororen | Shows invite expiration tooltips, inviter headers with profile click, and server preview on click for discoverable guilds. |
| BetterMutualServers | Equicord | Z1xus | Shows join dates and role chips in profile Mutual Servers lists. |
| BetterPlusReacts | Equicord | Joona | Each extra plus in `+:emoji:` reacts to a message one further back. |
| BetterPollDetails | Equicord | lethied | Shows a poll's votes and percentages before you vote, without blocking the vote. |
| BetterRoleContext | Vencord | V, goodbee, NightmareSan | Right-click a role header to edit the role, copy its colour, view its icon or members, or copy its id. |
| BetterRoleDot | Vencord | V, AutumnVN | Click a role dot to copy its colour; show role dots and coloured names together. |
| BetterSearch | Vencord | theo | Search filters the API knows but the search bar hides: replies, role mentions, embed type, NSFW and more. |
| BetterSessions | Vencord | amia | Adds custom session names, NEW badges, OS tinting, hover timestamps, and background login alerts. |
| BetterUploadButton | Vencord | fawn, V | Click the upload button to pick a file at once; right-click for its menu. |
| BiggerStreamPreview | Vencord | phil | View a stream's preview picture at full size from the streamer's menu. |
| BlockKeywords | Equicord | catcraft, secp192k1 | Folds messages with your keywords as if their author were blocked. |
| BlurNSFW | Vencord | V | Blurs attachment and embed media in NSFW channels (or all channels) until hovered. |
| BypassPinPrompt | Equicord | thororen | Pins and unpins messages without the confirmation. |
| BypassStatus | Equicord | Inbestigator | Still get notifications from chosen people, channels and servers while on Do Not Disturb. |
| CallTimer | Vencord | V, MaxHerbold, D3SOX | Shows how long you, and optionally everyone, have been in the call. |
| CancelFriendRequest | Equicord | omaw | Cancel an outgoing friend request from the person's profile or DM. |
| ChannelBadges | Equicord | creations, thororen | Adds colored badges to sidebar channel and thread rows by type, NSFW, locked, and rules state. |
| ChannelTabs | Equicord | sunnie, TheKodeToad, keifufu, Nickyux, DiabeloDEV, justjxke, Key | Browser-style channel tab strip and bookmark bar with persisted tabs, folders, unread badges, and keyboard shortcuts. |
| CharacterCounter | Vencord | thororen, creations | Shows how many characters your message has out of the limit. |
| CleanChannelName | Equicord | AutumnVN | Strips emojis, small caps, and decorations from channel names in the sidebar. |
| CleanerChannelGroups | Equicord | justjxke | Hides all child channels in collapsed categories even if they are unread. |
| ClearURLs | Vencord | adryd, thororen | Removes tracking parameters from links you send or edit, with the bundled ClearURLs rules. |
| ClickableRoles | Equicord | prism | Click role pills in profiles or role headers in the member list to inspect members holding them. |
| ClientSideBlock | Equicord | Samwich, KamiRu | Locally hides listed or Discord-blocked users across messages, replies, member lists, and voice channels. |
| ClientTheme | Vencord | Nuckyz | Tints client interface surfaces with a chosen hex theme color. |
| ClipsEnhancements | Equicord | niko, Joona, Key | Adds more clip lengths, resolutions and frame rates, and tags clips with your game. |
| ClipUpload | Equicord | qdnx, BachLe2000, pandaptable, zeyno36, jahsohsani | Uploads a local MP4 file as a Discord clip, with its metadata. |
| CollapsibleUI | Equicord | Benjii | Adds collapse toggles for the server rail, channel list, members list, chat buttons, titlebar, header, and user panel. |
| ColorSighted | Vencord | lewisakura | Draws status dots as plain coloured circles, without the colourblind shapes. |
| CommandPalette | Equicord | justjxke | Raycast style command palette for running actions anywhere with a configurable hotkey. |
| ContentWarning | Equicord | camila314 | Blurs messages matching trigger words until hovered or clicked. |
| CopyEmojiMarkdown | Vencord | Happy enderman, Vishnya | Copy a server emoji as <:name:id> from the emoji picker's menu. |
| CopyFileContents | Vencord | Obsidian, Nuckyz | Adds a Copy button to plaintext file attachments and previews. |
| CopyProfileColors | Equicord | Crxa, Cortex, Gir0fa | Adds user menu items to copy primary and secondary profile gradient hex colors. |
| CopyStatusUrls | Equicord | sadan | Right-clicking an activity status button copies its link URL to the clipboard. |
| CopyUserMention | Equicord | Cortex, castdrian | Adds Copy User Mention to user menus. |
| CopyUserURLs | Vencord | castdrian | Adds Copy User URL to user menus. |
| CursorBuddy | Equicord | V, adryd, Nexpid, ZcraftElite | Adds an animated cat or roaming horse sprite that follows your cursor across the window. |
| CustomIdle | Vencord | newwares | Sets how long until you go idle, or turns auto-idle off, and keeps you idle until you confirm. |
| CustomFolderIcons | Equicord | sadan | Customizes closed server folder icons in the rail with local or HTTPS images. |
| CustomRPC | Vencord | Captain, AutumnVN, nin0dev, c0nnorgg | Sets a fully custom Rich Presence activity on your profile. |
| CustomSounds | Equicord | ScattrdBlade, TheKodeToad | Overrides Discord UI soundpacks and individual UI sounds with custom audio files. |
| CustomStatusTimeouts | Equicord | Kiri, thororen | Adds configurable seconds, minutes, hours, and days presets to the status clear-after menus. |
| CustomTimestamps | Equicord | Rini, nvhhr, Suffocate, Obsidian | Formats message and tooltip timestamps using customizable Moment.js, `[calendar]`, and `[relative]` templates. |
| CustomUserColors | Equicord | mochienya | Gives chosen users and DM groups custom name colours across chat, member lists, replies, and DM sidebars. |
| Dearrow † | Vencord | V | Replaces YouTube embed titles and thumbnails with community versions from the DeArrow API. |
| Declutter | Equicord | Leon135, prism, Kyuuhachi, SomeAspy | Hides profile decorations, nameplates, Shop/Quests/Family Center links, boosts, gift button, tooltips, and popout clutter. |
| DecodeBase64 | Equicord | ThePirateStoner | Decodes Base64 strings inside messages into a modal with one-click copy buttons. |
| Decor † | Vencord | Fiery | Custom avatar decorations made by the community, and your own. |
| DisableCallIdle | Vencord | Nuckyz | Stops a DM call from disconnecting you after three minutes alone. |
| DisableCameras | Equicord | Joona | Prevents joining or accepting calls from turning your camera on by default. |
| DiscordDevBanner | Equicord | krystalskullofficial, thororen | Displays a customizable build info banner at the top of the window. |
| DontRoundMyTimestamps | Vencord | Lexi | Rounds relative times down, so 7.6 years reads 7 years. |
| DownloadAllAttachments | Equicord | dhopcs, sprxsheep | A hover bar button that saves every attachment of a message at once. |
| DraftNavigator | Equicord | rot | Search unsent channel and DM drafts, preview text, and jump directly to them. |
| DragFavoriteEmotes | Equicord | PWall | Drag favorite emojis inside the Favorites category of the emoji picker to reorder them. |
| Dragify | Equicord | justjxke | Drop users, channels, DMs, or servers into chat to insert mentions or invites. |
| DuplicateCategory | Equicord | lethied | Duplicates a channel category along with optional permission overwrites from its context menu. |
| EquibopStreamFixes | Equicord | creations | Unlocks Go Live quality and resolution caps, forces configured encoder sizes/fps, and raises bitrates and keyframe intervals. |
| EquicordToolbox | Equicord | V, AutumnVN | Adds a header toolbox button with quick actions and live plugin toggles. |
| Equissant † | Equicord | SomeAspy, thororen | Plays a croissant sound every N clicks inside the window. |
| EquiTweaks | Equicord | thororen, verticalsync., hs50, Key, SerStars, mja00, omaw, Samwich, AutumnVN, August (auggeeo), secp192k1, tie, ItzMeShadow999, luqenov, lethied | Bundle of UI, gateway JSON mode, notification sound, spellcheck autocorrect, and activity tweaks. |
| ExitSounds | Equicord | prism | Plays a soundboard sound when disconnecting from voice unless deafened. |
| Experiments | Vencord | Megumin, V, Nickyux, BanTheNons, Nuckyz | Adds a Staff Only Experiments page where you can override experiment buckets and variants. |
| ExportMessages | Equicord | veygax, dat_insanity | Saves messages to Downloads as text files and can export your friends list from the Friends header. |
| ExpressionManager | Vencord | V, Nuckyz, Amelia, sadan | Clone stickers into your servers, and edit, delete or copy stickers and emoji from their menus. |
| FakeNitro | Vencord | ArjixWasTaken, D3SOX, V, fawn, Captain, Nuckyz, AutumnVN, sadan | Every Go Live resolution and frame rate, 1440p 60 and Source included, without Nitro or server boosts; and fake emojis and stickers: the custom ones the account may not use go out as CDN links and are drawn back as the real emoji or sticker. |
| FakeProfileThemes | Vencord | Alyxia Sother, Remty | Encodes and decodes 3y3 profile theme colors hidden in user bios. |
| FastDeleteChannels | Equicord | thororen | Displays quick trash icons on channel rows while holding the configured hotkey. |
| FavoriteAnything | Equicord | Davri, nin0dev | Favourite attachments and files via star buttons or context menus and browse them in a Files picker tab. |
| FavoriteEmojiFirst | Vencord | Syncxv, V, justjxke | Puts your favourite emoji first in emoji autocomplete. |
| FileUpload † | Equicord | creations, Key, ScattrdBlade | Uploads oversized or pasted files and re-uploaded media to Zipline, S3, WebDAV, Nest, E-Z Host, Gofile, Catbox, Litterbox, PixelDrain, PixelVault, ShareX, or custom hosts. |
| FindReply | Equicord | newwares | Adds a hover button and menu action to jump to and step through replies to a message. |
| FixCodeblockGap | Vencord | Grzesiek11 | Removes extra blank line gaps immediately after fenced code blocks. |
| FixFileExtensions | Vencord | thororen | Renames unsupported attachment extensions to previewable formats at upload time. |
| FixImagesQuality | Vencord | Nuckyz, V | Loads attachment pictures at their original resolution. |
| FixSpotifyEmbeds | Vencord | Ven | Sets a custom playback volume for Spotify embeds in chat. |
| FixYoutubeEmbeds | Vencord | coolelectronics, lillith <3, V, arHSM | Recovers blocked YouTube embeds via youtube-nocookie, strips ad fields from player responses natively in `dc-webhost`, and adds foldable embed descriptions. |
| FollowVoiceUser | Equicord | TheArmagan | Right-click a friend to follow their voice channel joins and moves automatically. |
| FontLoader † | Equicord | vMohammad | Loads any Google Font for the client interface and optionally code blocks. |
| FrequentQuickSwitcher | Equicord | Samwich | Sorts Quick Switcher results by descending channel usage frequency. |
| FriendCodes | Equicord | HypedDomi | Lists, generates, copies, and revokes friend codes inside the Add Friend tab. |
| FriendInvites | Vencord | afn, Dziurwa | Slash commands to create, view and revoke friend invite links. |
| FriendshipRanks | Equicord | Samwich, luca.beyer | Adds clickable friendship milestone badges to profiles and optionally chat headers. |
| FriendTags | Equicord | Samwich | Organizes friends into named tag groups and filters them with `&` in Quick Switcher. |
| FullSearchContext | Vencord | V, Syncxv | Right-click a search result for the full message menu instead of the short one. |
| FullVCPFP | Equicord | mochie | Makes avatars fill the whole call tile. |
| GameActivityToggle | Vencord | Nuckyz, RuukuLada | A panel button that turns sharing your activity on and off. |
| Ghosted | Equicord | Vei, sadan, justjxke, i am me | Highlights unanswered DMs with a server rail counter and DM badges. |
| GifCollections | Equicord | creations | Organizes saved GIFs into custom collections inside the GIF picker. |
| GifMaker | Equicord | Leon135, Benjii | Makes and captions GIFs from media in chat. |
| GifPaste | Vencord | V | Picking a GIF puts its link in the message box instead of sending it. |
| GifProviderSwitcher † | Vencord | Lunascape, V | Uses Tenor or Giphy for GIF search instead of Discord's provider. |
| GitHubRepos † | Equicord | talhakf, Panniku, Benjii | Displays a user's public GitHub repositories in their profile modal and popout. |
| GlobalBadges † | Equicord | HypedDomi, wolfieeeeeeee, thororen, August (auggeeo) | Shows badges from other client mods on profiles. |
| GoogleThat | Equicord | Samwich, krystalskullofficial | Adds `/googlethat` to send formatted search links using a configurable search engine. |
| GreetStickerPicker | Vencord | V | Choose which greet sticker to send instead of a random one. |
| GuildPickerDumper | Equicord | Cortex, Samwich, synthxcx, thororen | Downloads all emojis or stickers of a server into a ZIP archive. |
| HideChatButtons | Equicord | iamme | Collapses the composer's right-side accessory buttons behind a toggle button. |
| HideMedia | Vencord | V, c0nnorgg | Hover button to toggle hiding attachments and embeds on individual messages. |
| HideMessages | Equicord | yash | Temporarily hides individual messages or DMs until restart from hover bar or context menus. |
| HideServers | Equicord | bep, Panniku | Hides servers and folders from the rail and quick switcher, with a panel to restore them. |
| HomeTyping | Equicord | Samwich | Changes the Home rail button into a typing indicator while someone in your DMs is typing. |
| HopOn | Equicord | lillith <3 | Opens a configured URL when an incoming message in the current channel matches a regex. |
| Husk | Equicord | nin0dev | Adds a message hover button to react with a configured custom emoji. |
| IdleAutoRestart | Equicord | SteelTech | Restarts the client automatically after sustained inactivity outside voice calls. |
| IgnoreActivities | Vencord | Nuckyz, Cookie | Hides chosen activities from your status. |
| IgnoreCalls | Equicord | TheArmagan, thororen | Ignores incoming calls from chosen users or DM groups, skipping ringtones and popups. |
| ImageFilename | Vencord | V | Shows image and GIF filenames or URLs in a hover tooltip. |
| ImageLink | Vencord | Kyuuhachi, Sqaaakoi | Keeps image URLs visible even when they are the only message content. |
| ImageZoom | Vencord | Syncxv | A magnifying lens on pictures in the viewer, sized with the wheel. |
| ImplicitRelationships | Vencord | Dolfies | Shows your implicit communication-affinity relationships in the Friends tab. |
| Ingtoninator | Equicord | zyqunix, BioTomateDE | Appends `-ington` to a random eligible word in outgoing messages, with a chat bar toggle. |
| InRole | Equicord | nin0dev | Lists loaded members holding a role via role menus, message mentions, or `/inrole`. |
| InstantScreenshare | Equicord | HAHALOSAH, thororen, mart | Automatically starts a Go Live screen share (or call camera) on joining voice, with optional auto mute/deafen and keybind toggle. |
| InvisibleChat | Equicord | Samm-Cheese | Hides secret messages inside zero-width characters under cover text with optional password encryption. |
| InviteDefaults | Equicord | VillainsRule | Sets the expiry, use limit and temporary membership new invites start with. |
| IrcColors | Vencord | Grzesiek11, jamesbt365 | Gives usernames deterministic hash-based colours in chat and the member list. |
| IRememberYou | Equicord | zoodogood, Key, _.tt | Locally backs up DM partners, guild owners, and server members. |
| JumpTo | Equicord | Samwich, thororen | Adds Jump To First Message and Jump To Last Message actions to channel, thread, and DM context menus. |
| JumpToTop | Vencord | Kaerion | Adds a header toolbar button to jump to the first message in a channel. |
| KeepCurrentChannel | Vencord | Nuckyz | Reopens your last active channel, DM, or favorite after launch or account switch. |
| KeyboardNavigation | Equicord | Ethan | Opens a keyboard-first navigation and action palette on a configurable hotkey. |
| KeyboardSounds † | Equicord | HypedDomi, Etorix | Plays OperaGX or osu! keypress sound effects while typing. |
| KeywordNotify | Equicord | camila314, x3rt, benjas333 | Notifies you when a message matches your keywords or regexes. |
| LastActive | Equicord | Crxa | Jumps to your own or another user's most recent message in a channel or server. |
| LimitlessScreenshare | Equicord | KawaiianPizza | Sliders for any screen share resolution and frame rate. |
| LoadingQuotes | Vencord | V, KraXen72, UlyssesZhan | Replaces startup loading quotes with presets or your own custom quotes. |
| LoginWithQR | Equicord | nexpid | Scans or pastes a Discord Remote Auth login QR image and approves logging in another device with hold-to-confirm verification. |
| MarkdownTables | Equicord | kiniyaku | Renders GitHub-Flavored Markdown and loose pipe tables natively inside messages with a Table/Raw toggle. |
| MediaPlaybackSpeed | Equicord | D3SOX | Configures default playback speeds and cycles playback rates on voice messages, videos, and audio attachments. |
| MemberCount | Vencord | V, Commandtechno, Apexo | Shows online, total and in-voice member counts in the member list and server tooltip. |
| MentionAvatars | Vencord | V, SerStars | Shows user avatars and role icons inside inline chat mentions. |
| MessageBurst | Equicord | port | Edits your previous message to merge consecutive messages sent within a short time window. |
| MessageClickActions | Vencord | V, Key, ZcraftElite, omaw | Double-click to edit or reply, and other click and key actions on messages. On by default. |
| MessageColors | Equicord | Hen | Displays inline color swatches or colored text for hex, RGB, and HSL codes in messages. |
| MessageFetchTimer | Equicord | GroupXyz | Shows how long each channel's message fetch took in the composer bar. |
| MessageLatency | Vencord | arHSM | Shows signal bars and send-to-arrival latency tooltips in message headers. |
| MessageLinkEmbeds | Vencord | sunnie, V, RyanCaoDev | Embeds preview cards under Discord message links with permission checks and rich/AutoMod styles. |
| MessageLinkTooltip | Equicord | Kyuuhachi | Shows message preview tooltips when hovering message links, replies, and forwarded messages. |
| MessageLogger | Vencord | rushii, V, AutumnVN, Nickyux, Kyuuhachi, sadan, justjxke, f3tch | Keeps deleted messages visible in red and shows the edit history of edited ones. |
| MessageLoggerEnhanced | Equicord | Syncxv, Key | Keeps deleted and edited messages and ghost pings in a log across restarts. |
| MessageNotifier | Equicord | cassie, mochie | Raises desktop notifications when chosen users send a message outside the open channel. |
| MessagePeek | Equicord | prism, justjxke | Shows the last message and its time under each DM. |
| MessageTags | Vencord | V, Luny | Saved text snippets you send with your own slash commands. |
| MessageTranslate † | Equicord | creations | Automatically translates incoming messages to your language with caching and per-channel toggles. |
| MicLoopbackTester | Equicord | Benjii | Adds a mic loopback toggle icon to the user area panel. |
| MoreCommands † | Equicord | ArjixWasTaken, Amy, Samu, zyqunix, Shady Goat, thororen, Korbo, verticalsync., Amy, Samwich, Fafa, Jacob.Tm, voidbbg | Fifty extra slash commands: dice, coin flip, text transforms, random pictures and more. |
| MoreQuickReactions | Vencord | V, Sqaaakoi, i am me | Shows more quick reactions in the hover bar and as a scrolling grid in the message menu. |
| MoreStickers † | Equicord | Leko, Arjix | Imports LINE Sticker Store and custom URL sticker packs into a `Stickers+` expression picker tab. |
| MoreUserTags | Equicord | Cynosphere, sunnie, RyanCaoDev, LordElias, AutumnVN, Hen, meowabyte | Adds tags beside names for webhooks and moderation roles (Owner, Admin, Staff, Mod, VC Mod, Chat Mod). |
| Moyai † | Equicord | Megumin, Nuckyz | Plays a Moyai sound when moyai emoji is sent, reacted, or played via voice effect. |
| MusicControls † | Equicord | Ven, afn, KraXen72, Av32000, nin0dev, thororen, vmohammad, Joona | Adds Spotify and TidaLuna playback controls and synced lyrics above the user account panel. |
| MusicRichPresence † | Vencord | rini, V, angelcube, RuiNtD, blahaj.zip, archer_uwu | Sets Discord Rich Presence from your Last.fm or ListenBrainz listening activity with cover artwork. |
| MuteChannelMentions | User plugin | ShaggyLorean | Hides mention badges of channels you pick. |
| MutedServersActivityBadge | Equicord | NiNoX | Keeps the server activity badge visible on the server rail even when the server is muted. |
| MutualGroupDMs | Vencord | amia | Lists mutual group DMs in user profiles and DM sidebars. |
| NewGuildSettings | Vencord | Glitchy, Nuckyz, carince, Mopi, GabiRP | Applies your chosen notification settings to servers you join. |
| NewPluginsManager | Equicord | Sqaaakoi | Highlights newly added plugins and settings on startup and in Plugins settings. |
| NoBlockedMessages | Vencord | rushii, Samu, jamesbt365, Elvyra, Etorix | Removes blocked and ignored people's messages from chat instead of folding them. |
| NoF1 | Vencord | Cynosphere | F1 no longer opens help. |
| NoMosaic | Vencord | AutumnVN | Displays multiple attached images individually instead of in a mosaic grid, with optional click-to-open videos. |
| NoNitroUpsell | Equicord | thororen | Hides Nitro upsells. Discord still applies your real plan. |
| NoPendingCount | Vencord | amia | Removes the friend request and message request counts. |
| NoProfileThemes | Vencord | TheKodeToad | Ignores other users' Nitro profile theme colors while keeping your own. |
| NoReplyMention | Vencord | DustyAngel47, rae, pylix, outfoxxed | Replies don't ping by default, with lists of people and roles who still get pinged. |
| NoRoleHeaders | Equicord | Samwich | Removes role group headers from the member list so members appear in a flat list. |
| NoRPC | Equicord | Cynosphere | Stops the local Discord RPC server from starting. |
| NoServerEmojis | Vencord | UlyssesZhan | Keeps server emojis out of the emoji autocomplete. |
| NoSystemBadge | Vencord | rushii | No unread count on the taskbar icon and no changing tray icon. |
| NotificationTitle | Equicord | Kyuuhachi | Desktop notifications say who replied to whom and in which channel and server. |
| NotificationVolume | Vencord | philipbry | Scales notification and in-app sound volume independently from voice output. |
| NoTypingAnimation | Vencord | AutumnVN | Draws still typing dots. |
| OnePingPerDM | Vencord | ProffDea | Plays one sound per DM until you read it, not one per message. |
| OpenInApp † | Vencord | V, Chloe | Opens Spotify, Steam, Epic, Tidal, Apple Music, VRChat and Telegram links in their apps. |
| OverrideForumDefaults | Vencord | Inbestigator | Applies configured default layout and sort order to forum channels without a saved override. |
| PartyMode | Equicord | UwU | Displays combo counters and confetti/shake effects while typing in chat. |
| PauseInvitesForever | Vencord | Dolfies, amia | Restores the option to pause server invites indefinitely in Security Actions. |
| PermissionsViewer | Vencord | Nuckyz, V | Shows the permissions of a member, a channel or a server's roles. |
| PetPet | Vencord | V, u32 | Adds `/petpet` slash command to render a headpat GIF from an avatar, attachment, or image URL. |
| PictureInPicture | Vencord | Lumap | Adds a Picture-in-Picture toggle button to video attachments and players, opening a topmost looping PiP window. |
| PinDMs | Vencord | V, Syncxv | Pin DMs into categories at the top of the DM list. |
| PingNotifications | Equicord | smuki | Shows customizable notifications for DMs, mentions, and friends talking in servers. |
| PinIcon | Equicord | i am me | Shows a pin on pinned messages. |
| PlainFolderIcon | Vencord | botato | Displays closed server folders as plain folder icons instead of mini server grids. |
| PlatformIndicators | Equicord | kemo, sunnie, Nuckyz, V, neoarz | Shows which clients people are on: desktop, mobile, web and others. |
| PolishWording | Equicord | Samwich, WKoA | Cleans up outgoing messages with apostrophes, contraction expansion, capitalization, and punctuation. |
| PreviewMessage | Vencord | Syncxv | Shows your message as it will look before you send it. |
| ProfileSets | Equicord | omaw, justjxke | Saves and loads local profile presets inside Edit Profiles. |
| Questify † | Equicord | Etorix | Hide Quest promos/tabs/badges, add a rail Quest button with sorting, tile restyling, and notifications, plus opt-in Quest auto-complete. |
| QuickMention | Vencord | kemo | A hover bar button that mentions the message's author. |
| QuickReply | Vencord | fawn, V, pylix | Reply and edit with Ctrl+Up and Ctrl+Down. |
| QuickThemeSwitcher | Equicord | prism | Cycles through built-in, preset, and local custom themes via keyboard shortcuts. |
| Quoter | Equicord | Samwich, thororen, neoarz, prism | Turns a message into a quote picture you can save or send. |
| RandomVoice | Equicord | xijexo, omaw, thororen | Adds a button and keybind to join a random matching voice channel. |
| ReactionTimestamps | Equicord | Kurt | Records reaction timestamps over the gateway and shows them in the reactions modal. |
| ReadAllNotificationsButton | Vencord | kemo, krystalskullofficial | A button that marks every server as read. |
| RecentDMSwitcher | Equicord | mmeta | Cycles recently opened DMs and group DMs on Ctrl+Tab / Ctrl+Shift+Tab with an Alt+Tab style overlay or toast. |
| RelationshipNotifier | Vencord | nick | Tells you when a friend, group DM or server removes you. |
| RemixRevived | Equicord | MrDiamond, meowabyte | Adds a native Remix image markup editor (brush, eraser, shapes, crop, colors) to image menus, lightboxes, and pending uploads. |
| RepeatMessages | Equicord | tolgchu, thororen | Resends any message from the hover bar or menu (Shift+click repeats as a reply). |
| ReplaceGoogleSearch | Vencord | Moxxie, Ethan | Replaces the selected-text Search with Google entry with a configured search engine or multi-engine submenu. |
| ReplyPingControl | Equicord | ant0n, MrDiamond, Key | Choose whether replies to your messages ping you, with allow and block lists. |
| ReplyTimestamp | Vencord | Kyuuhachi | Shows when the replied message was sent in reply previews. |
| RevealAllSpoilers | Vencord | whqwert | Ctrl-click a spoiler to open every spoiler of the message, Ctrl+Shift-click for the whole chat. |
| ReverseImageSearch † | Vencord | V, Nuckyz | Search a picture with an image search engine, opened in your browser. |
| ReviewDB † | Vencord | mantikafasi, V | Shows third-party community user reviews on profiles with interactive voting, reporting, and blocking. |
| RichMagnetLinks | Equicord | cassie, mochie, secp192k1 | Renders magnet URIs as clickable inline chips showing filename and trackers. |
| RichPresence † | Equicord | vMohammad, AutumnVN, Crxa, SerStars, ZcraftElite, qouesm, RyanCaoDev, Prince527, creations, Star123451, dev0xz02 | Unified Rich Presence hub for AudioBookShelf, osu!, stats.fm, Jellyfin, Plex, Navidrome, and Gensokyo Radio. |
| RoleColorEverywhere | Vencord | King Fish, lewisakura, AutumnVN, Kyuuhachi, jamesbt365 | Uses role colours on mentions, role headers, voice channels and reaction lists. |
| RPCEditor | Equicord | nyako, nin0dev | Overrides Rich Presence activity types, fields, and images per rule. |
| SaveFavoriteGIFs | Equicord | thororen | Exports favorited GIF URLs and checks working links to a text file. |
| ScheduledMessages | Equicord | mmeta, prism | Schedules outgoing messages by delay or timestamp with phantom rows and a local queue. |
| ScreenRecorder | Equicord | AutumnVN | Adds Start/Stop Recording to the composer "+" menu, captures screen + audio to MP4, and attaches it to chat. |
| SearchFix | Equicord | Jaxx | Lets search go past Discord's 5,000-result limit by flipping the sort order. |
| SecretRingToneEnabler | Vencord | Andrew-DLO, Fiery, RamziAH | Plays the secret incoming call ringtone instead of the standard one. |
| SedEnhanced | Equicord | dawn, Willow, kat | Lets `s/find/replace` edits use more separators, regular expressions and replace-all. |
| SekaiStickers † | Equicord | MaiKokain | Adds a composer button and modal to build, preview, copy, save, and send Project Sekai character stickers with custom outlined text. |
| SendTimestamps | Vencord | V, \\GGTyler\\, Grzesiek11 | Turns a time in backticks, like `17:59`, into a timestamp when you send it. |
| ServerInfo | Vencord | V, Nuckyz, Z1xus | A Server Info dialog with friends, mutual, blocked and ignored members. |
| ServerListIndicators | Vencord | rini, Panniku | Shows how many friends are online or how many servers you are in, under Home. |
| ServerSearch | Equicord | camila314 | Adds a Search tile above the server list separator to open Quick Switcher. |
| ShikiCodeblocks † | Vencord | Vap0r1ze | Adds VS Code color themes, headers, copy buttons, and devicon badges to code blocks. |
| ShowAllMessageButtons | Vencord | Nuckyz | Shows every message button without holding Shift. |
| ShowBadgesInChat | Equicord | Inbestigator, KrystalSkull | Renders Discord profile flag badges and cached Nitro badges beside message authors in chat headers. |
| ShowConnections | Vencord | TheKodeToad | Shows people's connected accounts as icons in profiles. |
| ShowHiddenThings | Vencord | Dolfies | Shows timeout clocks, paused invites and Open in Mod View without moderator permissions. |
| ShowMessageEmbeds | Equicord | Suffocate | Adds message context actions to unfurl missing embeds or hide embeds locally. |
| ShowMeYourName | Equicord | Riolubruh, Kyuuhachi, Grzesiek11 | Displays customizable templates of custom, friend, server, display, and usernames across chat and lists. |
| ShowRolesInChat | Equicord | luca.beyer | Displays the author's highest role next to their name in chat headers with per-role hide controls. |
| ShowSongName | Equicord | prism | Displays the song title instead of the artist for Spotify presence lines. |
| ShowTimeoutDuration | Vencord | Ven, Sqaaakoi | Shows remaining timeout duration on timed-out members inline or in the clock tooltip. |
| SidebarChat | Equicord | Joona, justjxke | Opens any channel, thread, or DM in a docked secondary sidebar chat panel or popout window. |
| Signature | Equicord | V, rini, Im_Banana, krystalskullofficial | Appends a configurable signature line to sent messages with a chat bar toggle and `/signature`. |
| SilenceUsers | Equicord | dka | Suppresses mention notifications and unread badges from chosen users while keeping their messages visible. |
| SilentMessageToggle | Vencord | Nuckyz, CatNoir, Z1xus | A chat bar button that sends messages as @silent. |
| SilentTyping | Vencord | V, rini, Im_Banana, Etorix | Stops sending your typing indicator, per channel or server, and can hide other people's. |
| Snowfall | Equicord | ZcraftElite, square | Renders animated falling snowflakes across the client window. |
| SongLink † | Equicord | nin0dev, NassCT | Shows streaming platform links under music URLs using song.link. |
| SongSpotlight † | Equicord | nexpid | Lets you authenticate via Discord OAuth2 to showcase tracks and playlists on user profiles and a dedicated full-profile tab with audio previews. |
| SortFriends | Vencord | Megumin, gii | Sorts pending friend requests by date received and optionally displays receipt dates. |
| SplitLargeMessages | Equicord | Reycko, justjxke | Splits oversized messages into chunks with configurable boundaries and slowmode delay. |
| SpotifyCrack | Vencord | Cynosphere, Nuckyz | Lets Listen Along work without Spotify Premium and keeps Spotify playing while you talk. |
| SpotifyShareCommands | Vencord | katlyn | /track, /album and /artist share what you are listening to. |
| StartupTimings | Vencord | Megumin | Displays client startup phase timings in plugin settings. |
| StatusPresets | Equicord | iamme | Saves custom status presets to keep and apply from the status menu or plugin card. |
| StatusWhileActive | Equicord | smuki | Switches your online status to a configured preset while in a voice call and restores it afterward. |
| SteamStatusSync | Equicord | niko | Mirrors your Discord status to Steam through the Steam client. |
| StickerBlocker | Equicord | Samwich | Hides chosen stickers in chat behind a placeholder card with toggle and context menu actions. |
| StickerPaste | Vencord | ImBanana | Choosing a sticker in the picker stages it into the composer instead of sending immediately. |
| Streaks † | Equicord | Moowi, thororen | Shows DM streaks with people you talk to on consecutive days. |
| StreamerModeOn | Vencord | icedmarina | Turns Streamer Mode on automatically while you are streaming Go Live and restores it after. |
| StreamingCodecDisabler | Equicord | davidkra230 | Can turn off H.264 encoding for streaming and camera. |
| SuperReactionTweaks | Vencord | Fiery, ant0n | Opens the reaction picker with Super Reactions on. |
| TalkInReverse | Equicord | Tolgchu | Adds a chat bar toggle that reverses outgoing message text when active. |
| TextReplace | Vencord | AutumnVN, TheKodeToad, Etorix, Ape, rot | Replaces message text using plain string and regular expression rules, with a rule tester. |
| TidalEmbeds † | Equicord | vMohammad | Embeds TIDAL tracks, albums, playlists, videos, and mixes directly in chat. |
| Timezones † | Equicord | Syncxv, creations | Displays users' local time in message headers, DM headers, and profiles with local and database overrides. |
| Title | Equicord | Kyuuhachi | Replaces the window title prefix with custom text. |
| ToastNotifications | Equicord | Skully, Ethan, Buzzy | Shows configurable in-window toast notifications for DMs, groups, friends, and servers. |
| ToggleVideoBind | Equicord | mochie | Toggles your call camera when you press a configured keybind. |
| ToneIndicators | Equicord | justjxke | Adds hover tooltips explaining built-in and custom tone indicators such as `/srs` and `/gen` in messages. |
| Translate † | Vencord | V, AshtonMemer, koish1 | Translates received and outgoing messages with Google Translate, DeepL, or Kagi. |
| Translate+ † | Equicord | V, Prince527 | Translates messages, including Toki Pona, sitelen pona and Shavian. |
| TypingIndicator | Vencord | Nuckyz, fawn, Sqaaakoi | Shows who is typing next to the channel's name. |
| TypingTweaks | Vencord | zt, sadan, MrDiamond | Shows avatars and role colours in the typing line. |
| Unindent | Vencord | V | Removes the indentation code blocks share, when shown and when sent. |
| UnitConverter | Equicord | sadan | Converts metric and imperial units in messages with a dismissible conversion bar below the message. |
| UniversalMention | Equicord | justjxke | Lets `@` mention autocomplete find users across servers or DM contacts regardless of channel access. |
| UnlimitedAccounts | Equicord | thororen | Raises the number of accounts in Switch Accounts. |
| UnlockedAvatarZoom | Vencord | nakoyasha | Lets you zoom further when cropping an avatar. |
| UnreadCountBadge | Equicord | Joona | Shows numeric unread message counts on channels and threads, optionally including muted channels. |
| UnsuppressEmbeds | Vencord | rad, HypedDomi | Adds a message context menu entry to unsuppress or suppress link embeds. |
| UrlHighlighter | Equicord | prism | Highlights URLs in messages matching custom glob patterns. |
| UserMessagesPronouns | Vencord | Tyman, TheKodeToad, V, Elvyra | Shows people's pronouns next to their messages. |
| UserPFP † | Equicord | Nexpid, thororen, soap phia, sketchmyname | Shows avatars from the UserPFP list, and lets you set local avatars for anyone. |
| UserVoiceShow | Vencord | Nuckyz, LordElias, omaw | A speaker next to people in a voice channel; click to open it, double-click to join. |
| USRBG † | Vencord | AutumnVN, katlyn, pylix, TheKodeToad | Shows profile banners from USRBG. |
| ValidReply | Vencord | newwares | Hover a reply whose message could not be loaded to fetch it, or to see that it was deleted. |
| ValidUser | Vencord | V, Dolfies | Fixes @unknown-user mentions when you hover them. |
| VcNarrator | Vencord | V | Speaks voice channel joins, leaves, moves, mutes, and deafens via system TTS. |
| VCPanelSettings | Equicord | nin0dev | Puts collapsible volume sliders and audio/camera selectors directly inside the voice panel. |
| ViewIcons | Vencord | V, TheKodeToad, Nuckyz, verticalsync. | View avatars, banners, decorations and server icons at full size. |
| ViewRaw | Vencord | King Fish, V, rad, lillith | Opens a modal with formatted raw JSON (and copy actions) for messages, channels, DMs, and servers. |
| VoiceButtons | Equicord | nicola02nb, omaw | Adds quick DM chat, mute, and deafen buttons beside each user in the voice channel panel. |
| VoiceChannelLog | Equicord | Sqaaakoi, thororen, verticalsync., Moxxie, fres, Amy | Logs voice joins, leaves, moves, mute/deafen, video, stream, and soundboard events. |
| VoiceChatDoubleClick | Vencord | V, D3SOX, sadan | Voice channels join on a double click instead of a single one. |
| VoiceChatUtilities | Equicord | D3SOX, nickwoah | Adds Voice Tools menu actions to mention, disconnect, mute, deafen, or move everyone in a voice channel. |
| VoiceDownload | Vencord | puv | A download button on voice messages. |
| VoiceJoinMessages | Equicord | Sqaaakoi, thororen | Sends local DM notices when selected friends join a voice channel. |
| VoiceMessages | Vencord | V, Vap0r1ze, Nickyux | Send voice messages from desktop, recorded or from an audio file. |
| VoiceMessagesInBackground | Equicord | ELJoOker | Keeps voice messages playing across navigation with a header mini player. |
| VoiceMessageTranscriber | Equicord | sunnie, _.tt | Transcribes voice messages on your PC. |
| VoiceRejoin | Equicord | omaw, Key | Automatically rejoins your active voice call after disconnects or restarts within a timeout. |
| VoiceStats | Equicord | Moowi | Shows how long you have spent in voice with each person. |
| VolumeBooster | Vencord | Nuckyz, sadan | Lets user and stream volume go past 200%. |
| WaitForSlot | Equicord | omaw, prism | Queues when a limited voice channel is full and notifies or auto-joins when a spot opens. |
| WhitelistedEmojis | Equicord | creations | Restricts picker and autocomplete emojis to a configurable whitelist. |
| WhoReacted | Vencord | V, Kanna, newwares, paige | Shows the avatars of who reacted next to each reaction. |
| WhosWatching | Equicord | fres, thororen | Lists stream spectators on hover over the stream icon and below the stream panel. |
| WigglyText | Equicord | Nexpid | Animates `<~ ~>`, `^~ ~^`, and `)~ ~(` text spans with wavy glyph motion. |
| WriteUpperCase | Equicord | Samwich, krystalskullofficial | Starts each sentence you send with a capital letter. |
| XSOverlay | Vencord | nyako | Forwards Discord message and call notifications to the local XSOverlay VR notification daemon over UDP or WebSocket. |
| ZipPreview † | Equicord | justjxke | Lists the files inside a ZIP attachment. |

</details>

**Already native, so no plugin is needed (six of the 17):**

- **AdvancedPermissions:** the channel and role permission editors always show full permissions without a collapsed simplified card.

- **ForceOwnerCrown:** the owner crown shows at any server size.
- **NoOnboardingDelay:** the server onboarding questionnaire enables Next immediately without a 3-second wait.
- **NormalizeMessageLinks:** Copy Message Link writes plain `discord.com` links.
- **NoTrack:** gravecord sends none of Discord's background analytics, metrics or crash reports. The one analytics
  event it sends is the Game Overlay's Report a Problem form, when you submit it.
- **ShowResourceChannels:** the channel list and state never hide server resource channels.

## Status

gravecord is **pre-1.0 and Windows only**. The current release is 0.5.0.

- **Parity:** no screen is formally green yet. Pixel differences and layout probes are measured per screen; matching
  probes alone do not count as full parity.
- **[PLUGINS.md](PLUGINS.md):** the status of every built-in plugin.

### Known missing or incomplete

- **Login:** phone verification and suspended accounts lead to Discord's own pages, which are not built. A notice says
  so instead.
- **Voice and video:**
  - Krisp noise suppression only loads in Discord's own signed app, so gravecord uses DeepFilterNet instead.
  - Several Go Live cases are open: games in exclusive fullscreen, lowering resolution on a weak connection, and native
    HDR display output (HDR capture and HDR10/HLG video decode are tone-mapped to SDR).
- **Game Overlay:** some widgets and menus are not built.
- **Activities:** launching works; most SDK commands beyond the basics are not exercised.
- **Nitro:** subscriber layouts (Settings > Nitro, Nitro home) are partial.
- **Shop, Discover and Quests:** several pages and dialogs behind them are missing.
- **Other UI:**
  - Deep links for invites, gifts and templates are recognised but open nothing yet.
  - There is no screen reader support yet.
- **Platforms:** macOS is not supported. Linux is experimental (see [Install](#linux)).

## Features

### Chat and social

- Servers, channels, categories, threads and forums, with the member list loaded in ranges as it scrolls.
- **Messages:** replies, reactions, embeds, polls, uploads with previews, paste, stickers and custom emoji.
- **Message tools:** slash commands, search with filters, the image and video viewer, markdown with spoilers, code
  blocks and mentions.
- **Voice messages:** play, record and send.
- **Direct messages:** DMs, group DMs (with their management), friends, message requests, profiles and the full
  profile, and the right-click menus.
- **Server settings:** roles, AutoMod, Community, Onboarding, member safety, invites, bans, emoji, stickers, the audit
  log and Events.
- **Presence:**
  - game detection with Registered Games
  - Rich Presence through Discord's local pipe (`\\.\pipe\discord-ipc-N`), so games that talk to Discord show up as
    your activity
  - Spotify activity cards and Listen Along
- **Interface languages:** the official message catalogs.

### Voice, video and Go Live

- Voice calls in servers, DMs and group DMs, with ringing and the incoming call card.
- **Encryption:** end-to-end (DAVE), interoperating with the official clients.
- **Audio processing:** noise suppression with DeepFilterNet, echo cancellation and Reduce Room Echo.
- **Controls:** push to talk that works while another window has focus, per-user volume, and the soundboard.
- **Video:** watching Go Live, sending Go Live, and camera, with hardware H.264 encode and decode through Media
  Foundation.
- **Clips:** hardware H.264 High-profile VBR (BT.709) rolling buffer up to 1080p60 / 1440p60 with a built-in clip
  editor and keybind.
- **Diagnostics:** the voice connection popout shows live ping and packet loss.

### Settings

The settings window has the official pages, with choices that take effect. A separate **Gravecord** group sits before
Developer and Log Out:

- **Gravecord:** a master switch for all built-in plugins.
- **Plugins:** search and a card per plugin. Settings unfold inside the card.
- **Backup & Restore:** import and export plugin settings (see below).
- **Updates:** version, last check, download progress, Restart to Update, and the update channel (Stable or Nightly).
- **Report a Bug:** where the log files are, with Open Folder and Copy Path, and where to report.

### Backup & Restore

- **Import:**
  - an Equicord or Vencord backup (their Backup & Restore page, Export Settings)
  - a settings-only export
  - a file exported from gravecord
- **What an import reads:** only the plugin settings, plus VoiceStats' totals. Quick CSS, themes and the rest of the
  data store are never read: the data store can hold other services' login tokens.
- **Plugins not yet ported:** they keep their imported settings, so a later port starts from them.
- **Export:** writes gravecord's own plugin settings file.

### Desktop integration

- An installer with an uninstaller and automatic updates.
- Start with Windows, start minimized, and close to tray.
- A tray icon with voice indicators and a manual update check.
- Taskbar badges and flashing, and Windows notifications.
- One instance at a time, and spellcheck.
- The login token is kept in Windows Credential Manager, never in a file.
- Branding: Gravecord artwork by default, with an Original option under Settings > Appearance. The executable and
  installer keep the Gravecord icon.

## Install

### Installer

1. Download `gravecord-setup.exe` from the repository's
   [Releases](https://github.com/LoreanXavier/gravecord/releases) page.
2. Run it. It installs per user, without administrator rights, into `%LOCALAPPDATA%\Programs\gravecord` by default.
   - **Change** picks another folder.
   - The desktop shortcut is optional.
   - It adds a Start Menu shortcut and an Apps & features entry.
3. The setup checks that the WebView2 Runtime is present, which the captcha and Activities need. If it is missing,
   the setup links Microsoft's download page; it downloads nothing itself.
4. The executable is not code-signed, so Windows SmartScreen warns on first run.

Running the setup again over an existing install updates it in place and keeps your settings. Settings and sign-in
live in `%LOCALAPPDATA%\gravecord`. The uninstaller removes exactly what the setup created and asks whether to keep
that folder (keeping is the default). See [docs/installer.md](docs/installer.md).

### Portable

A portable copy is the folder with `gravecord.exe` next to its `app\assets` folder. Download `gravecord-portable.zip`
from the [Releases](https://github.com/LoreanXavier/gravecord/releases) page, unpack it and run `gravecord.exe` (or
build one yourself with `cargo xtask package --portable-zip`). A portable copy does not update itself.

### Linux

Linux is experimental. Prebuilt Linux binaries are not attached to GitHub releases yet. Windows binaries are on the
Releases page, and Linux can be built and packaged from source with `cargo xtask package-linux` (`--arch`, `--appimage`)
or `packaging/arch/PKGBUILD`. The packaging task produces three x86_64 outputs:

- **AppImage** (`gravecord-<version>-x86_64.AppImage`), for any distribution. Make it executable and run it:

  ```bash
  chmod +x gravecord-*-x86_64.AppImage
  ./gravecord-*-x86_64.AppImage
  ```

  It carries its own libraries, so it needs only a graphics driver with Vulkan (or OpenGL). Without FUSE it starts
  through user namespaces or by extracting itself. It updates itself like the Windows installer does: Settings >
  Updates checks the release, and the title bar's **Update Ready!** button swaps the file in place, downloading only
  the parts that changed. AppImage managers such as Gear Lever can update it through its `.zsync` file as well.
- **Arch package** (`gravecord-<version>-1-x86_64.pkg.tar.zst`): `sudo pacman -U gravecord-*.pkg.tar.zst`. Pacman
  updates it, not the app.
- **Tarball** (`gravecord-<version>-x86_64-linux.tar.gz`): unpack it and run `./install.sh` to add gravecord to your
  application menu and make it open `discord://` links. It needs a recent distribution (glibc 2.39 or newer). It does
  not update itself.

Settings and sign-in live in `~/.config/gravecord`. The sign-in token goes to the Secret Service (GNOME Keyring,
KWallet) when one is running.

## Automatic updates

Only an installed copy updates itself: the install folder holds the setup's `install.manifest`. Portable folders and
development builds never replace themselves.

- **When it checks:** once when the app starts, then every hour. It also checks when you use the tray's update check
  or Check for Updates on Settings > Gravecord > Updates.
- **Where it looks:** GitHub's REST API, without signing in.
  - Stable channel: `https://api.github.com/repos/LoreanXavier/gravecord/releases/latest`. Pre-releases are ignored.
  - Nightly channel: the rolling `nightly` pre-release (`/releases/tags/nightly`), whose name carries the version.
- **What a release must contain:** one asset, `gravecord-setup.exe`. The app takes the asset's SHA-256 digest from
  GitHub's answer. An unchanged release answers `304 Not Modified`, so hourly checks stay far inside GitHub's limit for
  unsigned requests.
- **What counts as an update:** only a newer version is offered. After switching channel, any other version is taken,
  because a nightly sorts below the stable release it leads to.
- **Download and checks:**
  1. The setup downloads in the background into the app's data folder. An interrupted download resumes.
  2. HTTPS only, and the file must come from GitHub's own hosts.
  3. The file must match the size and digest GitHub reports.
  4. The file must carry an update manifest signed with the project's Ed25519 release key, naming that version and
     those bytes. The public key is built into the app in `app/src/release_key.rs`.
  5. A file that fails any check is deleted and never run.
- **Installing:**
  - When the update is ready, the title bar shows **Update Ready!**.
  - Clicking it (or Restart to Update on the Updates page) runs the verified setup silently and quits. If you are in a
    voice call, it asks first.
  - The setup swaps the files with rollback on failure and starts the new version.
- **Failures:** a failed check shows nothing in the title bar, as in the official client. The Updates page shows the
  error. If there is no release, the check reports "no update".

A build made by someone else with `cargo xtask package` is signed with their own key (see below). It will refuse the
official releases, and the official builds will refuse theirs.

## Building from source

**Requirements**

- Windows, x64.
- Git.
- Rust through `rustup`. The toolchain is pinned in `rust-toolchain.toml` (1.98.1, `x86_64-pc-windows-msvc`, with
  rustfmt and clippy); rustup installs it on the first build.
- The MSVC build tools (Visual Studio Build Tools with the C++ workload), as Zed's Windows build requires.
- For BoringSSL, which the connections to Discord are built on: CMake, NASM and LLVM (for `libclang`; set
  `LIBCLANG_PATH` to its `bin` folder if it is not on `PATH`). CMake picks the wrong runtime settings for a NASM
  whose path contains `Microsoft` (a WinGet install under `AppData\Local\Microsoft\WinGet`): put a copy of
  `nasm.exe` in a folder without that word first on `PATH`.

**GPUI** is built from a pinned Zed commit with one patch on top, checked out into the gitignored `vendor/zed`:

```bash
git clone https://github.com/zed-industries/zed vendor/zed
git -C vendor/zed checkout b5cd310b3b54dfc659fcc06453e6358843dfe216
cd vendor/zed
git apply ../../patches/gpui.patch
cd ../..
```

That is the only checkout the build needs. `vendor/serein` and `vendor/yapfast` are reference checkouts for
development (see [Credits](#credits-and-attributions)); nothing compiles from them.

**Build and run**

```bash
cargo build --release -p gravecord
```

Run `target\release\gravecord.exe` from the repository root, so it finds `app\assets`.

**Linux (experimental, [#2](https://github.com/LoreanXavier/gravecord/issues/2))**

The workspace builds on x86_64 Linux and the app has run there under X11; Wayland and Vulkan rendering, which gpui
supports, are not tested on real desktops yet. The tray, system-wide keybinds, screen sharing and the camera are
implemented. Sharing system audio,
the overlay, game clips and web content (Activities, embedded players) are not
available there yet. On Ubuntu 24.04:

```bash
sudo apt-get install build-essential clang libclang-dev cmake nasm pkg-config libxkbcommon-dev \
  libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev libvulkan-dev libasound2-dev libdbus-1-dev \
  libfontconfig-dev libfreetype-dev libssl-dev libzstd-dev libglib2.0-dev libspeechd-dev
RUSTUP_TOOLCHAIN=1.98.1 cargo build --release -p gravecord
```

`rust-toolchain.toml` names the Windows toolchain, so `RUSTUP_TOOLCHAIN=1.98.1` picks the same Rust release for
Linux. `cargo xtask package-linux` writes a tarball (the binary, `app/assets`, a desktop entry and `install.sh`)
to `gravecord-dist/linux`; `--arch` adds an Arch package, `--appimage` a self-updating AppImage and `--release` both,
with a `SHA256SUMS` file for everything it made (see
[docs/installer.md](docs/installer.md#linux)). `packaging/arch/PKGBUILD` also builds from source with makepkg. The sign-in token is kept in the Secret Service (GNOME Keyring, KWallet); without one it
is kept in a file only the user can read.

**Workspace commands** (`cargo xtask <command>`, an alias in `.cargo/config.toml`):

| command | what it does |
| - | - |
| `package` | Builds the installer `gravecord-setup.exe` and a portable folder in `gravecord-dist` next to the repository. `--channel nightly` builds a tester build. |
| `package-linux` | On Linux: the release tarball in `gravecord-dist/linux`, with `--arch` the Arch package and with `--appimage` the self-updating AppImage. `--channel nightly` builds a tester build. |
| `parity [--screen X]` | Layout-tree and pixel comparison of a screen against the official captures. |
| `drift` | Re-captures screens and compares them with the official ones. |
| `plugins-off` | Proves that the app with its plugins off matches the app without plugin code. |
| `perf` | Startup and frame-time measurements against the budgets. `--replay <folder>` runs against a recorded session instead of Discord. |
| `replay serve <folder>` | Serves a recorded session as a local Discord. |
| `headless <exe> ...` | Runs a program on a hidden desktop, for captures. |
| `gaps` | Lists interface text of the pinned build that gravecord never shows. |
| `snapshot pin`, `client` | Pin and extract an official build, and drive the official capture client. |

`parity`, `drift`, `gaps`, `snapshot`, `client` and `report` read the `design/` folder: the extracted official build
and its captures. That folder is local only and not in the repository. The capture-based commands also need a test
account token in a gitignored `secrets.toml`. Building, running, `cargo test` and `package` need neither.

**About `cargo xtask package` and the release key.** The first time it runs it creates a signing seed in
`%USERPROFILE%\gravecord-release-keys`, or in the folder named by `GRAVECORD_RELEASE_KEYS`. It then writes the matching
public key into `app/src/release_key.rs` and stops: a package is made only from a clean tree, so commit that change on
your own branch (not in a pull request) and run it again. `--check` runs the clean-tree and branch checks alone, and
`--allow-dirty` makes a local test package from any tree, stamped dirty. If you publish your own builds,
build with `GRAVECORD_UPDATE_REPOSITORY=https://github.com/<you>/<repo>` so your copies look for updates in your
releases.

**Before sending a change:**

```bash
cargo fmt
cargo clippy -- -D warnings
cargo test
```

## Project layout

```
app/              the GPUI application (binary `gravecord`)
  src/ui/         screens, settings pages, menus, popouts, plugin hooks
  src/plugins/    built-in plugin registry and Backup & Restore
  src/updater.rs  automatic updates
  assets/         icons, branding, sounds, Lottie files, plugin data
crates/
  dc-auth         login: password, two-factor, captcha, QR, Credential Manager
  dc-gateway      gateway connection (ETF over zstd-stream)
  dc-http         REST client
  dc-state        stores, named after the official ones
  dc-markdown     message markdown
  dc-intl         interface languages and the official formatter
  dc-tokens       design tokens of the pinned build
  dc-voice        voice and video connections, DAVE end-to-end encryption
  dc-winaudio     Windows audio pieces of the voice stack
  dc-media        camera, screen and system-audio capture, H.264 encode and decode
  dc-clips        Clips: the rolling buffer of the Go Live stream
  dc-callsim      call simulator for tests
  dc-hotkey       system-wide push to talk
  dc-detect       game detection
  dc-rpc          local RPC server for Rich Presence
  dc-overlay      game overlay
  dc-webhost      WebView2 host for Activities, the captcha and embedded players
  dc-webauthn     passkeys and security keys
  dc-proto        wire formats and client identity
  dc-release      signed update manifest
  dc-setup        the Windows installer and uninstaller
xtask/            Rust tooling (cargo xtask)
tools/            Node and Python scripts for extraction and captures
tests/            parity maps, fixtures, drift and plugins-off scenarios
patches/          the patch applied to GPUI
docs/             installer notes and screenshots
```

More about the project:

- [PLUGINS.md](PLUGINS.md): the built-in plugins.
- [PRIVACY.md](PRIVACY.md): what is sent where, and what stays on your PC.

## Community

The official gravecord Discord server is the place to ask for help, talk about plugins, try nightly builds and follow
releases: **[discord.gg/8UV9SQTtAB](https://discord.gg/8UV9SQTtAB)**.

Bug reports and feature requests still go to [GitHub issues](https://github.com/LoreanXavier/gravecord/issues), so
they are tracked in one place. I will never ask you to run a command or download a file from a chat message or an
issue comment: the only downloads are on the [releases page](https://github.com/LoreanXavier/gravecord/releases).

## Contributing

If you want to contribute, a few rules keep the project what it is:

- **Rust only** in the product. Node and Python belong in `tools/` only.
- **The official client is the reference.** A change to how something looks or behaves should match the pinned build,
  not improve on it. Colors, sizes and timings come from the design tokens, never from literals.
- **A feature comes with a test:** a unit test for logic, a replay for protocol, a parity map for UI.
- **Run the checks before sending:** `cargo fmt`, `cargo clippy -- -D warnings` and `cargo test`.
- **Never commit a token.** Never paste one in an issue, a screenshot or a log.
- **Bug reports:** Settings > Gravecord > Report a Bug shows which log files to attach. Log files write every address
  without its query string, so searches and signed links stay out, but they can name user ids: read a log before
  posting it.

## License

gravecord is free software under the GNU General Public License, version 3 or (at your option) any later version. See
[LICENSE](LICENSE). Anyone may use, change and share it; a changed version that is shared must stay open under the
same terms.

## Credits and attributions

- **[GPUI](https://github.com/zed-industries/zed)** (Apache-2.0), the UI framework of the Zed editor, built from a
  pinned commit with the patch in `patches/gpui.patch`.
- **[Serein](https://github.com/ViceVerse-cz/Serein)** (MIT OR Apache-2.0). Parts are adapted from it, and every
  adapted file names its Serein source in its header:
  - the voice engine in `crates/dc-voice`
  - the credential store
  - echo cancellation
  - DM call plumbing
  - camera capture and H.264 encoding and decoding in `crates/dc-media`
  - the Chromium TLS and HTTP/2 handshake of every connection to Discord in `crates/dc-http/src/chromium.rs`, on
    [wreq](https://github.com/0x676e67/wreq) and [wreq-util](https://github.com/0x676e67/wreq-util) (Apache-2.0)
- **[Yapfast](https://github.com/yapfast/yapfast)** (GPL-3.0) was read as a protocol reference. No code was copied.
- **[Vencord](https://github.com/Vendicated/Vencord)** and **[Equicord](https://github.com/Equicord/Equicord)**
  (GPL-3.0-or-later). The built-in plugins reimplement their plugins' behaviour, read from their sources. Each port
  names the file it follows.
- **[ClearURLs](https://github.com/ClearURLs/Rules)** rules (LGPL-3.0), bundled in
  `app/assets/plugins/clearurls-rules.json`.
- **[DeepFilterNet](https://github.com/Rikorose/DeepFilterNet)** (MIT OR Apache-2.0) for noise suppression.
- Fonts and some artwork load at run time from Discord's own servers, as they do in the official client. No extracted
  Discord assets are stored in this repository.

## AI Disclosure

AI coding tools were used in developing and debugging this client. My focus has been on matching the official client:
comparing builds with captures of it, identifying discrepancies, testing real calls and prioritizing fixes.

Noise suppression uses the DeepFilterNet machine-learning model when enabled.

## Support

gravecord is built in spare time by one person. If you want to see it reach 1.0 and beyond, supporting it
on Patreon is the way to help:

<a href="https://www.patreon.com/loreanxavier"><img src="https://img.shields.io/badge/Support%20gravecord%20on%20Patreon-F96854?style=for-the-badge&logo=patreon&logoColor=white" alt="Support gravecord on Patreon"></a>
