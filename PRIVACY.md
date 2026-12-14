# Privacy

What gravecord sends, where it sends it, and what it keeps on your PC. Everything here can be checked in the source
code of this repository. If you find something this page does not mention, please open an issue.

## The short version

- **No servers of ours.** gravecord has no server, no account system and no analytics service of its own. Nothing is
  sent to the project or to anyone working on it, so there is nothing for us to collect, keep or sell.
- **Discord gets what the official app sends it, minus the background analytics.** Your messages, actions and
  presence go to Discord, because that is how Discord works.
- **Your token stays between your PC and Discord.** It is kept in Windows Credential Manager and sent only to
  Discord.
- **Other sites get none of your Discord identity.** The requests gravecord makes to hosts that are not Discord's
  carry no token, no client information, no language or time zone and no Discord referer. They see your IP address
  and what was asked for. The Spotify connection that keeps Discord's origin, and the web view players that send
  Discord's referer, are listed below.
- **Plugins are opt-in.** Every built-in plugin but one is off by default, and that one talks only to Discord.
  The few plugins that use other services are listed below with what they send.

## What gravecord connects to

### Always: Discord

- **What:** Discord's API, its real-time gateway, its CDN and media proxy, and its voice and video servers. These are
  the same services the official app uses, with the same requests.
- **What travels:** your token goes in the requests that need it (see [Your token](#your-token)).
- **How it connects:** with the TLS and HTTP/2 handshake of the Chromium inside the official app, so the connection
  looks like the official app's. The other hosts below get a plain connection instead.
- **Cookies:** the cookies Discord's servers set (Cloudflare's and Discord's own) are kept in memory while gravecord
  runs and sent back only to Discord's hosts, as a browser does. They are not written to disk.
- **Discord's own files:** fonts, interface text, sounds and some artwork come from Discord's servers too, as they do
  in the official app.
- **Pictures in embeds:** they load through Discord's media proxy. A picture comes straight from its own site only
  when Discord's data has no proxy address for it, as in the official app.

### With default settings: a few other hosts

| Host | When | What it receives |
| - | - | - |
| GitHub (`api.github.com`, `github.com`, GitHub's download hosts) | Installed copies, at start and then hourly, to check for updates | A request for the latest release, without signing in. No account information. |
| Spotify's image server (`i.scdn.co`) | When a Spotify activity or cover is shown | A picture request |
| Twitch and YouTube image servers | When someone's activity has a Twitch or YouTube picture | A picture request |
| Spotify's web player (`open.spotify.com/embed`) | When a Spotify link's player is visible in chat, as in the official app | The player page loads in a web view |
| Spotify's API (`api.spotify.com`, `dealer.spotify.com`) | Only if your Discord account has Spotify connected, for playback state and Listen Along | A Spotify access token that Discord hands out for this purpose. Your Discord token is not sent. |
| YouTube, Twitch or TikTok players | Only after you press Play on such a video | The player page loads in a web view |
| The GIF provider's picture host | When the GIF picker shows previews. The search itself goes through Discord. | Picture requests |
| hCaptcha (`js.hcaptcha.com`) | Only when Discord asks for a captcha | The captcha widget loads in a web view |
| Activities (`*.discordsays.com`) | Only when you launch an Activity | The Activity loads in a web view |
| Cloudflare (`1.1.1.1`) and Google (`8.8.8.8`) DNS-over-HTTPS | Only after your system's DNS fails to reach Discord, for the rest of that session | The names of Discord's hosts to look up, without any Discord identity. They also see your IP address. |
| BetterDiscord's theme store (`api.betterdiscord.app`) | Only when you open the Store tab in Themes settings or press Load BetterDiscord Store | A plain request for the theme list |
| Hosts named by your themes | Only for themes you install or add as online links | Plain requests for the CSS, fonts and pictures the theme points to |

**How these requests reach other sites:**

- They carry no Discord token.
- They go through a separate, plain connection, not the one used for Discord. It sends a generic browser user agent
  and none of the Discord client's headers: no client-information header, no system language, no time zone, no
  Discord referer or origin, and no cookies. A redirect does not tell the next site where it came from.
- Like any download, they show your IP address to the site, and the site sees the address that was asked for.
- One exception keeps an official header: the Spotify connection for playback state and Listen Along (`dealer.spotify.com`)
  sends the origin `https://discordapp.com`, as the official app's connection does. It sends the plain user agent.
- Requests to Discord itself are unchanged: they carry the same headers as the official app's. If Discord answers
  one with a redirect to a site that is not Discord's, gravecord does not follow it, so those headers never reach
  another site that way.
- Pages in a web view are not covered by this: the Spotify, YouTube, Twitch and TikTok players load with the referer
  `https://discord.com/`, as the official app's players do, because the providers refuse players without one.

**Links you click** open in your browser, and gravecord sends nothing itself. That includes the Report a Bug page,
which opens GitHub's issue form.

**What gravecord's own code does not include:**

- a crash reporter
- an analytics or telemetry library
- a font service
- an advertising or tracking service

This page covers the connections gravecord's own code makes. Pages shown inside a web view (the Spotify and
video players, the captcha, Activities) run in Microsoft's WebView2 and behave as those pages do in a browser,
including whatever they load themselves.

Noise suppression (DeepFilterNet) runs on your PC with its model built in, and downloads nothing.

### Only when you turn a plugin on

Every plugin below is off by default and contacts nothing until you switch it on.

| Plugin | Service | What it sends | When |
| - | - | - | - |
| GlobalBadges | `badges.equicord.org` (address editable), plus the hosts of the badge images it lists | A request for the badge list | While on: at start, then every 30 minutes |
| UserPFP | UserPFP's list on GitHub Pages and its images on GitHub (address editable), plus image hosts in the list | A request for the list, then the pictures | While on, when a listed person's avatar is shown |
| USRBG | `usrbg.is-hardly.online` and the image host it names | A request for the list, then banner requests. A banner request contains the Discord user id of the person whose profile you are viewing. | While on, when a listed person's profile or voice tile is shown |
| Decor | `decor.fieryflames.dev` (address editable) and its picture host `ugc.decor.fieryflames.dev` | The Discord user ids of the people whose avatars are shown, to look up their decorations, then the pictures. After you sign in through Discord's consent screen: the sign-in code, then the service's token with your own decoration changes | While on |
| Streaks | `streaks.equicord.org` | After you sign in through Discord's consent screen: the sign-in code, then for each DM message the other person's user id, who sent it and your time zone | While on and signed in |
| Translate+ | Google's translation service (`translate.googleapis.com`); for Toki Pona text, `aiapi.serversmp.xyz`; dictionaries from GitHub | **The text of the message you translate** | Only when you click Translate on a message |
| GifProviderSwitcher | Tenor or Giphy | Your GIF searches, and which GIF you sent | While on, when you use the GIF picker |
| MoreCommands | The Dog API, The Cat API, nekos.best, Reddit | A plain request for a random picture, sent as your message | Only when you run those commands |
| OpenInApp | `spotify.link`, `s.team` and the address they redirect to | A request that follows the short link to find the real one | When you click such a link |
| BetterActivities | Spotify's image server | Picture requests | While on, when member and DM lists show Spotify activities |
| ZipPreview | Discord only | A download of the ZIP file, size-capped. A ZIP stored anywhere but Discord is not downloaded. | When you open the preview. For an attachment it asks first, as the original plugin does. |
| SaveFavoriteGIFs | Hosts of your saved Favorite GIFs | Plain reachability checks with no Discord identity headers | Only when you export working GIFs |
| Animalese, Equissant, KeyboardSounds, Moyai | `github.com/Equicord/Equibored` (`raw.githubusercontent.com`) | Plain sound file downloads cached locally (no Discord headers) | Only when those plugins are enabled and play a sound |
| ReverseImageSearch | Google Lens, Yandex, SauceNAO, IQDB, Bing, TinEye, ImgOps | Nothing from the app. It opens your browser with the picture's address. | When you choose it from the menu |
| Questify | Discord (`discord.com`) and, for Activity achievement quests, `<app_id>.discordsays.com` (through the Chromium client, without your Discord `Authorization` header) | When auto-complete is explicitly unlocked and started (all auto-complete switches are off by default): Quest enrollment (`POST /quests/{id}/enroll`), video progress (`POST /quests/{id}/video-progress`), play/stream heartbeats (`POST /quests/{id}/heartbeat`), and for Activity achievement quests a temporary OAuth2 code (`POST /oauth2/authorize`), activity JWT exchange (`/.proxy/acf/authorize`), progress (`/.proxy/acf/quest/progress`), and grant revocation (`DELETE /oauth2/tokens/{id}`). | Only when Questify is enabled and you unlock and run auto-complete or auto-enrollment |
| Dearrow | `sponsor.ajay.app`, `dearrow-thumb.ajay.app` | The YouTube video id from the embed (and the replacement thumbnail image fetch) | When a YouTube embed renders while Dearrow is on |
| GitHubRepos | GitHub (`api.github.com`) | The GitHub username on the user's connected GitHub account | When you view the GitHub tab or profile repositories section |
| MessageTranslate | Google Translate (`translate.googleapis.com`), DeepL (`api-free.deepl.com` / `api.deepl.com`), Kagi (`translate.kagi.com`) | Message text, selected language pair, and any configured DeepL API key or Kagi session | When MessageTranslate translates an incoming message |
| SongLink | `api.song.link` | Music link URLs from messages and your configured country code | On click or when resolving a music embed while SongLink is on |
| TidalEmbeds | `embed.tidal.com` | Opening the embedded TIDAL player frame | When you load a TIDAL embed while TidalEmbeds is on |
| Timezones | `timezone.creations.works` (or configured database URL) | Database lookups for user timezones | When the timezone database sync option is enabled |
| Translate | Google Translate (`translate.googleapis.com`), DeepL (`api-free.deepl.com` / `api.deepl.com`), Kagi (`translate.kagi.com`) | Message text, selected language pair, and any configured DeepL API key or Kagi session | When you translate a message or auto-translate outgoing text |
| MusicRichPresence | Last.fm (`ws.audioscrobbler.com`), ListenBrainz (`api.listenbrainz.org` or configured instance), MusicBrainz (`musicbrainz.org`), Cover Art Archive (`coverartarchive.org`) | Your configured Last.fm/ListenBrainz username (and optional API key) to poll recent tracks, plus artist/album metadata lookups for cover art. No Discord token is sent. | While on, while polling tracks |
| PetPet | `raw.githubusercontent.com` (`VenPlugs/petpet`) | Plain requests for the 10 petpet hand sprite frames (and chosen user/custom image URLs) | Only when you run `/petpet` |
| ReviewDB | `manti.vendicated.dev` | After you sign in through Discord's consent screen: the sign-in code, then ReviewDB's token with user ids of viewed profiles and reviews/votes/reports/blocks you submit | While on |
| FontLoader | `fonts.google.com`, `fonts.googleapis.com`, `fonts.gstatic.com` | Plain requests for Google Fonts metadata, CSS2 definitions, and WOFF2 font files (no Discord headers or token) | While on, when loading a font or refreshing the font list |
| RichPresence | User-configured AudioBookShelf, Jellyfin, Plex, Navidrome servers, local tosu WebSocket, `api.stats.fm`, `gensokyoradio.net`, Last.fm (`ws.audioscrobbler.com`, if configured) | Provider queries and configured API tokens/credentials for those services only (no Discord headers or token) | While on, while polling enabled presence services |
| ShikiCodeblocks | `cdn.jsdelivr.net` or configured `customTheme` URL | Plain HTTPS requests to download JSON TextMate/VS Code theme files (no Discord headers or token) | While on, when loading a theme URL |
| MoreStickers | `store.line.me`, sticker image CDNs | Plain requests to fetch LINE Sticker Store pages on import and download sticker images on send | When importing packs or picking Stickers+ items |
| MusicControls | `lyrica.thororen.com`, `translate.googleapis.com`, configured Tidal WebSocket (`ws://localhost:24123`) | Plain requests for synced lyrics and optional translations, plus local TidaLuna WebSocket frames (Spotify playback uses Discord's linked Spotify token) | While on and enabled player or lyrics switches are active |
| SekaiStickers | `st.ayaka.one`, `raw.githubusercontent.com` (`TheOriginalAyaka/sekai-stickers`) | Plain HTTPS requests to download character sticker PNGs and font files cached locally (no Discord headers or token) | Only when opening the Sekai Stickers picker or selecting a character |
| SongSpotlight | `dc.songspotlight.nexpid.xyz`, Spotify embeds, `amp-api.music.apple.com`, `api-widget.soundcloud.com`, `api.tidal.com`, `song.link` | After you sign in through Discord's consent screen: the OAuth2 code and SongSpotlight token for your profile song list (`GET`/`PUT`/`DELETE api/data`); plus plain metadata/preview requests for added music links | While on and viewing profiles or editing your spotlight list |
| FileUpload | Selected upload provider (Zipline, Nest, E-Z Host, Catbox, Litterbox, Gofile, PixelVault, PixelDrain, WebDAV, S3, or user-configured custom/ShareX hosts) and optional `discord.nfp.is` embed proxy | Uploaded files and configured API keys/credentials (stored locally in Windows Credential Manager via `dc-auth::credentials`) sent only to the selected upload host; no Discord headers or token are sent | When uploading files through FileUpload or re-uploading media from context menus |

**Other plugins:**

- Every other plugin either works inside the app or talks only to Discord, with ordinary Discord requests.
- No plugin talks to a Vencord or Equicord account or cloud service.
- With the master switch on the Gravecord settings page off, every plugin is off.

## What Discord receives

**What gravecord sends to Discord:**

- **Your own activity:** messages, edits, reactions, calls, settings changes, your status, and the game you are
  playing if activity sharing is on.
  - Game detection reads the list of running programs on your PC and compares it with Discord's list of games.
  - Only a match is shared, and only as your activity.
- **An installation id**, which Discord hands out to every install, as the official app keeps it. It goes with every
  request to Discord's API (`X-Installation-ID`) and in the gateway login. An install that has none asks Discord for
  one once, as the logged-out official app does.
- **A client-information header**, the same one the official app sends:
  - Windows version and build, processor architecture and system language
  - the client version
  - random ids that are new on every launch
- **Experiment assignments:** gravecord reads them, as the official app does, so its screens match the official
  ones.
  - Before you log in, it asks Discord for them (`GET /experiments`), as the official app does. The answer carries
    the fingerprint the login requests need.
  - It reports no exposure events back.
- **Gateway heartbeats:** the real-time connection sends Discord's current heartbeat, which includes whether the app
  is in use (`active`) and the protocol version, as the official app's does.

**What gravecord does not send:** the background analytics the official app sends: its tracking events, performance
metrics and crash reports.

**Requests you make yourself that send diagnostic information to Discord:**

- **Game Overlay > Report a Problem:** sends the form you fill in (category, your details, the game) as Discord's
  overlay bug report.
- **Upload Logs** (Voice & Video > Advanced, or after a call survey): sends your debug log files to Discord, as the
  official button does.
- **Sending a GIF from the picker:** tells Discord which GIF you picked and what you searched for, as the official
  app does.

## Your token

- **Where it is kept:**
  - In Windows Credential Manager, under the name `gravecord`.
  - Windows encrypts it for your Windows account, so it is tied to that account.
  - gravecord never writes it to a settings file, cache, log or backup.
  - With Switch Accounts, each account's token gets its own Credential Manager entry.
- **Where it is sent:**
  - only to Discord, in the requests that need it and when connecting to the gateway
  - never with picture or file downloads, never to plugin services, and never to GitHub
- **Who can read it:** like any saved Windows credential, programs running under your own Windows account can read
  it. That is also true of the official app's saved login. Don't run programs you don't trust.
- **Logging out** removes the saved login from Credential Manager. An account kept in Switch Accounts keeps its own
  entry until you remove that account from the list.

## What stays on your PC

Everything below is in `%LOCALAPPDATA%\gravecord` and is never uploaded unless the table says so.

| What | Contents |
| - | - |
| `storage.json` | Your client settings, plugin settings, the Switch Accounts list (names and avatars, no tokens) and the installation id Discord handed out |
| Start cache | What the first screen needs, so it draws before Discord answers: your servers, channels, friends, settings, the recent messages of the last channel you had open, and the top of its member list |
| Picture, font, sound and language caches | Files downloaded from Discord |
| Web view data | Cookies of the captcha, Activities and video players, kept as a browser would keep them |
| Debug logs | Only while Debug Logging is on (Voice & Video > Advanced), or always in a nightly tester build. The newest five files are kept. They leave your PC only if you click Upload Logs, which sends them to Discord, or attach them to a report yourself. |
| `panic.log` | The error message and code location of a crash. It is never sent anywhere. |
| Clips | Clips you save |

**Backup & Restore:**

- **Export:** writes your plugin settings and nothing else.
- **Import:** reads only plugin settings and VoiceStats' totals from an Equicord or Vencord backup. The rest of such a
  backup is never read, since it can hold other services' login tokens.

**Before you post a log:**

- A log file never contains your token, and gravecord logs no request or response headers.
- Every address in it is written as its scheme, host and path only. Query strings, fragments and user names in
  addresses are cut before a line reaches the file, so a search you ran or a signed download link does not appear.
- It can contain user ids, and the paths of requests, which name channels and messages by id.
- Read a log before posting it publicly.

## Updates and verifying what you run

**How the updater checks a download.** Only installed copies update themselves. Before an update runs, the app checks
all of these:

1. it came over HTTPS from GitHub (or from the host of an update feed you set yourself)
2. it matches the size and checksum GitHub reports
3. it carries an update manifest signed with the project's release key, whose public half is built into the app

A file that fails a check is deleted and never run. A swapped or tampered release therefore cannot install itself
through the updater.

**What the signature does not prove.** It shows who published an update. It does not show which source code the
update was built from.

**How releases are made:**

- Releases are built by the maintainer with `cargo xtask package`, not on a public build server.
- `cargo xtask package` refuses to package from a working tree with uncommitted or untracked changes, or from a
  commit that is on neither the `integration` nor the `main` branch. A local test package can be forced with
  `--allow-dirty`, and is then stamped dirty.
- Every build is stamped with the git commit it was built from and whether it was dirty. The app shows it next to
  its version at the bottom of the settings sidebar (for example `0.1.0 (1a2b3c4) (x64)`), and each `panic.log` entry
  names it. The packaging prints the full commit hash, and the release notes give it.
- The setup file is not code-signed with a Windows certificate.
- There is no published release yet.

**What the commit stamp proves:** which source a release says it was built from, and that the packaging found a clean
tree at that commit on the maintainer's machine. It does not prove that the file you downloaded was built from it.

**How to be certain:** build gravecord yourself from this repository, at the commit a release names. The steps are
in the README under [Building from source](README.md#building-from-source).

## Unofficial client

gravecord is not made or endorsed by Discord. Third-party clients are against Discord's terms; using one is your own
decision, on your own account.
