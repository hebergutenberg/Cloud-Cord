# Installer

`cargo xtask package` builds the Windows installer `C:\Projects\gravecord-dist\gravecord-setup.exe` and refreshes the portable folder next to it (`gravecord.exe` and `app\assets`). Nothing is published; the file stays local.

## Parts

- `crates/dc-setup` builds the setup stub (`gravecord-setup.exe`): one native Win32 window painted by hand in the app's dark colours (tokens from `dc-tokens`), no installer framework. The same exe, copied into the install folder as `uninstall.exe`, is the uninstaller.
- The payload is appended to the stub: `[stub][zstd archive][SHA-256 of the archive][archive length u64][GRVCDST2]`. The archive holds `gravecord.exe` and `app/assets/**`. The stub never needs a rebuild to change the payload (`payload.rs`). The hash is checked before anything is decompressed or written: a mismatch refuses in the window (message box) and in `--silent` (stderr, `%TEMP%\gravecord-setup.log`, exit 1) with "The setup file is damaged ... Download gravecord-setup.exe again." A setup of the first format (`GRVCDSET`, no hash) is refused the same way, with its own message, never half-read. The setup exe is read once: the stub, then the archive.
- `xtask package` builds `gravecord` and `dc-setup` in release with the static C runtime (`-C target-feature=+crt-static`, into `target/dist`), so neither imports VCRUNTIME140.
- Both exes carry a version resource (`crates/dc-release/src/version_info.rs`, compiled by each build script): CompanyName and ProductName `gravecord`, FileDescription `gravecord` or `gravecord Setup`, FileVersion and ProductVersion the app's version (a nightly's stamped version in the strings, its numbers without the pre-release part), LegalCopyright naming GPL-3.0-or-later, OriginalFilename, InternalName and the repository address. The setup's manifest asks for asInvoker, declares Windows 10 and 11 (`supportedOS`) and PerMonitorV2 dpi awareness; the app's manifest is gpui's (`windows-manifest`), with the same entries plus the segment heap and common controls 6.
- Before the setup is written, `xtask package` runs the update check of installed 0.3.0 copies over it (`xtask/src/legacy_v0_3_0.rs`: that release's code, frozen and compared with the `v0.3.0` tag by a test) and refuses to write a setup 0.3.0 would not accept. `cargo xtask package --check-update <setup>` runs the same check over any packaged setup against the committed release key.
- `cargo xtask package --portable-zip` also writes `gravecord-portable.zip` next to the setup: a `gravecord` folder with `gravecord.exe`, `app/assets` and a `README.txt` saying how it updates (it does not; a new zip replaces the folder).

## Code signing

A setup can be signed with Authenticode after `cargo xtask package`, as the very last step, without repackaging:

```
signtool sign /fd sha256 /tr <RFC 3161 timestamp URL> /td sha256 <certificate options> gravecord-setup.exe
signtool verify /pa gravecord-setup.exe
cargo xtask package --check-update gravecord-setup.exe
```

The layout after signing is `[stub][payload][update manifest][Ed25519 signature][footer][certificate table]`.
signtool appends the table at the end, points the PE security directory at it and rewrites the header checksum;
nothing else changes (`crates/dc-release/src/authenticode.rs`).

- **Package:** the package writes the stub's checksum and security directory as zeros. It pads the manifest with
  trailing spaces so the setup is a multiple of 8 bytes long, so signtool inserts no padding before the table. The
  manifest's SHA-256 reads those two header fields as zeros. For the unsigned file that is its plain SHA-256; after
  signing it is still the same value.
- **Installer and updater:** the installer (`payload::load`, `payload::read`) and the updater (`verify_signed`) read
  the security directory first. When it names a table that ends the file, they treat the file as ending where the
  table begins, skipping up to 7 bytes of zero padding a signer may add. An unsigned setup reads exactly as before.
- **Uninstaller:** it is the stub copied out of the setup, with both fields cleared again, so it carries no pointer
  to a signature it does not have.
- **0.3.0 copies:** they read the footer from the last 48 bytes of the file and check the plain SHA-256, so they
  refuse a signed setup. Releases from 0.3.1 on read through a signature. The path is 0.3.0 → 0.3.1 (unsigned) →
  signed releases.
- **Checks:**
  - `cargo xtask package` runs 0.3.0's frozen check on every setup it writes.
  - `cargo xtask package --check-update` checks a signed setup the way the updater does, and an unsigned one with
    0.3.0's check.
  - Do not sign the stub or `gravecord.exe` inside the payload after packaging: that changes the bytes the manifest
    covers. A signed `gravecord.exe` needs a signing step between the release build and the collection of the
    payload, which `cargo xtask package` does not have yet.

## Behaviour

- Per user, no administrator rights. Default folder `%LOCALAPPDATA%\Programs\gravecord`; Change opens the folder picker. A chosen folder that already holds other files (and is not already one of our installs) gets a `gravecord` subfolder. `--silent --dir <folder>` applies the same rule and the same refusals as the picker (`paths::resolve_from_disk`).
- Refused as install folders, checked on the chosen folder, on the folder after the subfolder rule, and on what each resolves to (junctions, 8.3 names, case, slashes): drive roots, `%USERPROFILE%` itself and the folder holding the profiles, `X:\Users`, `X:\ProgramData`, `Windows`, `Program Files`, `Program Files (x86)` (and `%SystemRoot%`/`%ProgramFiles%` as the environment names them), and `%LOCALAPPDATA%\gravecord` with everything inside it (settings and sign-in live there and the uninstaller may delete it).
- Updating over an install is staged: every file (exe, assets, uninstaller, `install.manifest`) is first written beside its target as `<name>.gc-new` and read back; only if all of that worked are they swapped in, `gravecord.exe` first and the record last, each old file parked as `<name>.gc-old` until the whole swap is done. A failure before the swap removes the staged files and leaves the old install untouched; a failure during the swap puts the earlier steps back. A crash between swaps leaves a mix that running setup again completes (it sweeps stray `.gc-new`/`.gc-old` files of the record's names first). The uninstaller removes such strays too.
- Start Menu shortcut; Desktop shortcut is an unticked checkbox; Apps & features entry under `HKCU\...\Uninstall\gravecord` (icon, version, size, publisher LoreanXavier).
- Everything created is listed in `install.manifest` in the install folder; the uninstaller removes exactly that, then deletes itself. It asks whether to keep `%LOCALAPPDATA%\gravecord` (settings and sign-in), keeping by default. Installing never touches that folder.
- Updating over an install posts a cooperative setup-quit message, followed by WM_CLOSE for older clients and windows without a tray hook. It offers Retry/Cancel if the process stays open. Older tray builds that predate this message may need Quit from their tray menu first. No process is forcibly terminated.
- WebView2 (captcha, activities) is checked; if missing the window says so and links the Microsoft page. Nothing is downloaded.
- The exe is unsigned, so SmartScreen warns on first run.
- The app and setup embed the supplied Gravecord Side-eye ICO. Setup uses its supplied 64/128px raster; the in-app icon-set preference does not change executable or shortcut resources.

## Window

One dark window, 520x360 logical pixels, painted by hand in `draw.rs` and `ui.rs`. The caption is dark (immersive dark mode attribute, Windows 10 1809 and later) and on Windows 11 takes the window's own colour, so title bar and body are one surface; where the attributes are not supported the system caption stays. One type scale: title 24, body 14, caption 12 (Segoe UI, semibold for titles and buttons), every size and distance scaled by the window's dpi. Buttons have an 8 pixel radius in the brand colour (primary) or a raised surface, with hover, pressed and keyboard focus looks. Tab and Shift+Tab move through the controls in reading order, Space presses the focused one, Enter presses the focused push button or else the page's primary button, Escape closes the window except while files are being copied.

- Welcome: install location (a long path keeps its drive and last folders and shows an ellipsis in the middle, `elide.rs`), Change, the desktop shortcut checkbox, Install. Over an existing install of ours (the folder holds `install.manifest`) the button reads Update and the note says settings are kept. A missing WebView2 Runtime adds a notice with the Microsoft link.
- Progress: step in words (Copying files, Creating shortcuts, Finishing), percentage and a determinate bar; the caption's close button is greyed while it runs.
- Done: Launch gravecord (primary) and Close.
- Failed: the message, what to do, Copy details (puts the version, the folder and the error text on the clipboard) and Close.
- The version line shows the payload's version, or the setup's own when there is no payload, and is left out when it is empty or 0.0.0.
- The uninstaller's questions, its closing notice and the "gravecord is still open" prompt use the same look (`dialog.rs`). Buttons: Cancel and Remove; Delete data and Keep data (Escape and the close button keep the data); Close; Cancel and Retry. If a dialog window cannot be created the plain message box is used instead.

## Test options

`--silent --dir <folder> --no-register` installs without a window and without shortcuts or registry. `--reg-key <name>` and `--shortcut-name <name>` change the names used, `--desktop` adds the desktop shortcut. The uninstaller takes `--silent`, `--purge-data` and `--data-dir <folder>`.

`--screenshot <png>` paints a page or dialog to a PNG (the whole window, caption included) and exits; nothing is installed or read from the real install. Companions:

- `--screenshot-page <name>`: `welcome` (default), `webview` (the missing WebView2 notice), `update` (the page shown over an existing install), `progress`, `update-progress`, `done`, `update-done`, `error`, and the dialogs `uninstall`, `keep-data`, `removed`, `running`. The older `--state` is the same option (`welcome-webview` and `failed` still work).
- `--screenshot-progress <0..1>`: where the progress pages stand, for example `0.42`; the step words follow from it.
- `--screenshot-dpi <96..480>`: paints at that scale (96 is 100 percent, 120 is 125, 144 is 150, 192 is 200). The window frame is the system's, at the monitor's own scale.
- `--screenshot-version <text>`: version line to show instead of the carried one.
- `--screenshot-button <name>:<hover|pressed|focus>`: puts one control in that state (`change`, `desktop`, `install`, `launch`, `close`, `copy`, `link`; `primary` and `secondary` for dialogs). `focus` shows the keyboard ring.

Launch it on the hidden desktop (`cargo xtask headless <setup exe> --screenshot ...`) and start one at a time: with several at once a capture can come out black.

Silent install and uninstall return failure if the running app does not close; they do not open a Retry dialog.
Uninstaller cleanup: after the "gravecord was removed." dialog has been answered (or, silent, as the last act), a hidden
PowerShell helper is started that waits for the uninstaller's process id (`Wait-Process`, up to 5 minutes), then deletes
the executable by literal path with retries, then removes the install directory only when it is empty. Paths and the pid
pass as environment data, never in the script text. The running uninstaller is recognised by place, not spelling:
`UNINSTALL.EXE`, forward slashes, a junction or an 8.3 name still skip the running file, and a differently spelled
`--dir` still matches the folder it names. Running-app detection (`winsys::running`) compares image paths the same way; a
process named `gravecord.exe` whose image path cannot be read counts as possibly running (it blocks, it is never sent a
close message).

`cargo xtask package` writes into `gravecord-dist` unless `GRAVECORD_DIST_DIR` names another folder (tests of the
packaging); `GRAVECORD_PACKAGE_SKIP_BUILD=1` reuses the release build already in `target/dist`. If the portable
`gravecord.exe` is locked, nothing in the existing portable folder changes: the complete new build (exe and
`app\assets`) is written to the sibling folder `gravecord-next\` and the command says so.

## Verification, 2026-11-09

- Unit test: the 18 setup tests passed (payload, paths, manifest, update/removal and icon encoding).
- Run on the hidden desktop: silent install and reinstall of the packaged payload into a scratch folder with
  `--no-register`; removal with the rebuilt uninstaller preserved a foreign file and removed its own executable.
  The refreshed package was also installed into a second scratch folder: its app hash matched the portable exe,
  and its bundled uninstaller removed the installed files while preserving a foreign file.
- Frame read: the welcome window captured on the hidden desktop. Other installer pages and interactive installation
  are unverified.
- Import inspection: the refreshed packaged app and setup import no VCRUNTIME, MSVCP140 or MSVCRT DLL. This checks direct
  imports on this machine, not operation on a clean Windows installation.
- Registration, shortcuts, running-app refusal, locked portable fallback and data deletion are not tested end to end.

## Desktop notification identity

New shortcuts carry `gravecord.desktop` as their AppUserModelID, matching the WinRT notifier and the process identity.
The value lives once, in `crates/dc-setup/src/app_id.rs`; the app includes that same file with `#[path]` (the app cannot
depend on the installer). Both crates run a test that pins the value. The scratch-shortcut unit test creates a link
outside the Start Menu, reloads the property and removes the link.

What the official client does (read in `design/snapshot/desktop/bootstrap/bundle.js` and desktop core):
- It sets the identity on the process at startup, `app.setAppUserModelId(Constants.APP_ID)`, with
  `APP_ID = com.squirrel.<APP_NAME>.<APP_NAME>`.
- Shortcuts get the identity from Squirrel: the `--squirrel-install` / `--squirrel-updated` hooks run
  `createShortcuts`, and `updateShortcuts` passes `app_user_model_id: bootstrapConstants.APP_ID` to
  `updater.createShortcut`.
- On first run it only repairs: `fs.existsSync(shortcutPath) && updater.createShortcut(...)` for the Desktop and
  `Programs\<Company>\<Name>.lnk` shortcuts. It never creates a shortcut that is not there.

So gravecord does not create a Start Menu shortcut on first run either. A portable folder, or an install made with
`--no-register`, has no shortcut carrying the identity, so Windows may never show its toasts. That is a documented limit,
not something half-done here. (The installer already gives every registered install the identity.)

Toast activation after the process has exited: the official bundles contain no `ToastActivatorCLSID`, no COM activator and
no toast-specific relaunch (searched for CLSID, activator and toast terms in bootstrap, desktop core and the preloads); a
notification click is handled in the running renderer. The only relaunch path in the bundle is the registered `Discord://`
protocol (`installProtocol`, `--url -- "%1"`), which toasts do not use. gravecord's shortcut has no activator CLSID and the
app implements no COM server, so a click on a toast whose process has exited does nothing. Not implemented.

The taskbar overlay description names the real count ("N notifications"). The official client builds it from the
zero-based icon index (`${index} notifications`), so it reads one too low and tops out at "9 notifications"; this is a
deliberate deviation from that bug, the words are the official ones.

## Setup shutdown and the tray

The setup-quit message marks the receiving tray binding as exiting and queues the existing Quit
action. A following WM_CLOSE bypasses close-to-tray even if another update refreshes the tray state.
The callback unit test exercises dispatch and that persistent bypass without a window, shell icon,
user profile or actual quit. Native running-app shutdown through setup remains unverified; the
silent failure/Retry path still handles uncooperative or older clients. Old setup executables only
send WM_CLOSE and cannot request this bypass.

## Automatic updates

The tray's Check For Updates action wakes the same worker used by automatic checks. Requests during a check,
download or ready state are ignored; capture runs log the action without checking or downloading. The worker and
menu routing are unit tested; an actual tray-triggered update remains unverified.

The app asks GitHub's REST API for the release at launch and every hour: `https://api.github.com/repos/LoreanXavier/gravecord/releases/latest`, or
`/releases/tags/nightly` on the Nightly channel. The release carries `gravecord-setup.exe` and nothing else of ours:
`cargo xtask package` appends an Ed25519-signed update manifest (version, size and SHA-256 of the setup before it) to
the setup, which the app checks against `app/src/release_key.rs` after the download. Publishing a stable release is
attaching the setup to a release tagged `v<version>`; a nightly replaces the setup of the `nightly` pre-release and
renames it to the stamped version. A missing release is a normal "no update". Override with `GRAVECORD_UPDATE_FEED`
(https only, an API-shaped release answer).

An update downloads into `%LOCALAPPDATA%\gravecord\update\`, is checked against GitHub's digest and its signed manifest, and waits
behind the title bar's green download button. The click runs it as `gravecord-setup-<version>.exe --silent --launch --dir
<install folder>` and quits the app. That is the installer's own silent update above: it closes the running app, stages
and swaps with rollback, and starts the new version (`--launch`). Since the app names only the folder, a setup run
over an install keeps what its `install.manifest` records: the registry key, the shortcut name, whether there is a
desktop shortcut and whether it was registered at all (`Plan::keeping`). `--reg-key`, `--shortcut-name`, `--desktop`
and `--no-register` still override it, and shortcuts or keys the new record no longer lists are removed. The setup
window does the same, with its desktop checkbox starting as the install chose. A hash mismatch, a wrong size, another host, a
downgrade or an equal version are refused and the file is deleted. A portable folder or a development build never updates.

### At launch

An install also updates while it starts, before the main window opens (`app/src/updater/launch.rs`), as the official
host's splash does:

- A setup the hourly check staged in an earlier session is installed before any window. Its note `update\staged.json`
  survives the restart; the file is found by its version (never by a path in the note), checked again from disk
  (digest and release signature) and run with the same arguments as the button. A file that fails is deleted, never
  run. No session or cache is started; the splash shows "Installing updates…".
- Otherwise the release feed is asked with 1.5 s allowed from the start of the process (the official host has no short
  deadline: `DESKTOP_TTI_UPDATE_CHECK_DEADLINE_MS` defaults to 0). No answer, a failure or nothing newer opens the main
  window normally and leaves the hourly check as it was. An offered update downloads and verifies behind the update
  splash (300 x 350, "Downloading update 1 of 1…" with its bar, then "Installing update 1 of 1…"); the setup is started
  and the app quits. If the download fails, the main window opens and the hourly check tries again later; if the
  setup does not start, or the start stopped waiting while the download ran, the verified update stays behind the
  button. A stored login's session, started beside the check, stays connected behind the splash and goes to the main
  window if it opens after all; quitting for the setup stops it.
- Once a setup is started the splash stays until the setup closes it (it posts `WM_CLOSE` once it has checked
  itself), 5 s at most, so the setup's own check is not a blank wait; the files are replaced after the app has quit,
  with nothing on screen. Started minimized there is no splash and the app quits at once.
- A version is tried once from a given version (`update\attempt.json`): if the app comes back still at the old version,
  the update waits behind the title bar's button and the log says why. Capture runs, debug builds, portable or
  development copies and a process without the single-instance claim never update at launch; a later launch while the
  splash shows brings the splash forward, and a link it carried opens when the main window does.
- The setup starts the new version with no arguments, so the launch's own (`--start-minimized`, `--start-inactive`, a
  `discord://` link) are left in `update\relaunch.json` with the versions the install goes from and to. The new
  version takes the note once at its first start (deleted whatever it says), only when it was written for that
  version by an older version, within 10 minutes; a link is checked again. A start at boot that updates therefore
  still opens minimized.
- `--update-splash <checking|downloading|installing|launching>` in a capture build shows the splash in one state for
  a capture (`tests/parity/update-splash.json`), with no updater behind it.
- `GRAVECORD_SCRIPTED_LAUNCH_UPDATE` in a capture build plays a download in the splash, then opens the main window;
  nothing is checked or installed; `GRAVECORD_SCRIPTED_LAUNCH_UPDATE=handover` starts as if a staged setup had just
  been started (the splash holds, then the app quits; nothing runs).

Open on startup writes the per-user `Run` value `gravecord` under `HKCU\Software\Microsoft\Windows\CurrentVersion`
(`"<exe>" --start-inactive [--start-minimized]`). The uninstaller does not remove it: after an uninstall it points at a
file that is gone and Windows ignores it. The app rewrites its path at each launch only when the value already exists.

## Linux

`cargo xtask package-linux` builds the release on Linux and writes to `gravecord-dist/linux` (`gravecord-dist/nightly/linux` with `--channel nightly`, stamped as the Windows nightly is). The source checks are the Windows package's. Every artifact is the same build and carries the same desktop entry, `packaging/linux/gravecord.desktop`, which also makes gravecord the handler of `discord://` links.

- **Everything** (`--release`): `--arch` and `--appimage` together. Each run ends with a `SHA256SUMS` file in the output folder for the files it made (`sha256sum -c SHA256SUMS` checks them).
- **Tarball** (always): `gravecord-<version>-x86_64-linux.tar.gz`, a folder with `gravecord`, `app/assets` beside it, the icon, the desktop entry, the licence and `install.sh`, which adds the folder to the user's menu.
- **Arch package** (`--arch`): `gravecord-<version>-1-x86_64.pkg.tar.zst`, made by makepkg from `packaging/arch/PKGBUILD` in its prebuilt mode (`GRAVECORD_PREBUILT` names the tarball's folder, `GRAVECORD_PKGVER` its version; a nightly's `-` becomes `.`). It installs the program to `/usr/lib/gravecord` with a `/usr/bin/gravecord` link, the desktop entry, the icons and the licence, and depends on the GStreamer, PipeWire and portal packages the Linux features need. Without makepkg on `PATH` the command to run is printed instead.
- **From source**: the same PKGBUILD, without those variables, builds a branch of the repository with the pinned, patched Zed checkout (`GRAVECORD_REPO`, `GRAVECORD_BRANCH`), incrementally across runs. It is the one to publish to the AUR.
- **AppImage** (`--appimage`): `gravecord-<version>-x86_64.AppImage` and `.zsync`, made with [Anylinux](https://github.com/pkgforge-dev/Anylinux-AppImages)'s `quick-sharun` in Anylinux's Arch container (`ghcr.io/pkgforge-dev/archlinux`, through podman or docker). `packaging/appimage/get-dependencies.sh` installs the libraries gravecord loads and Anylinux's debloated Mesa there (its drivers need no LLVM and work on older kernels; the tools are pinned by commit and checksum), then `make-appimage.sh` bundles them: sharun carries every library the app loads, glibc, Vulkan and VA-API drivers, GStreamer plugins, PipeWire and PulseAudio's clients included, so it runs on any distribution, and the uruntime falls back to namespaces, then to extracting, where FUSE is missing. `GRAVECORD_APPIMAGE_CONTAINER` names the engine, or `none` to run the scripts directly in a CI job already in that container.

The AppImage updates itself through the app's own updater, as the Windows setup does: Settings > Updates, the hourly check on the channel's release (`latest`, or `nightly` for a tester build) of the updater's repository (`GRAVECORD_UPDATE_REPOSITORY`, else the workspace's), and the title bar's green button. A copy started from an AppImage (`$APPIMAGE`) takes the release's `gravecord-<version>-x86_64.AppImage` with its `.zsync` and `.manifest`. The manifest is the AppImage's update manifest, signed with the release key as the setup's is (`cargo xtask package-linux --appimage` needs that key, `GRAVECORD_RELEASE_KEYS` or `~/gravecord-release-keys`), and it is checked first: version, name, size and SHA-256. Then only the blocks the running AppImage lacks are downloaded by range (zsync), each checked, into the data folder's `update` folder, and the whole file is checked against the manifest. The button puts it in place of the AppImage (copied beside it and renamed over it) and starts it once the running copy has quit. Nothing outside the app is needed. The AppImage also carries `gh-releases-zsync|<owner>|<repo>|<tag>|gravecord-*-x86_64.AppImage.zsync`, so AppImage managers (AM, Gear Lever) can update it too. Publishing an AppImage release is attaching the AppImage, its `.zsync` and its `.manifest` to the same GitHub release as the Windows setup, without renaming them. Other Linux copies (the tarball, the Arch package, a source build) show that their package updates them.
