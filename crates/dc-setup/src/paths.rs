//! Path handling and the command line. Pure functions, tested without touching the system.

use std::path::{Component, Path, PathBuf};

/// Name of the install record written next to the program: the files, shortcuts and registry key it created.
pub const MANIFEST: &str = "install.manifest";
pub const UNINSTALLER: &str = "uninstall.exe";
pub const DEFAULT_KEY: &str = "cloudcord";
pub const DEFAULT_SHORTCUT: &str = "cloudcord";

/// A payload path: relative, `/` separated, with only plain names in it.
pub fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains(['\\', ':', '\0']) || path.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.ends_with([' ', '.']) {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

pub fn default_install_dir(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join("cloudcord")
}

/// The folder the files actually go to. A folder picked by hand that already holds other things gets a `cloudcord`
/// folder inside it, so choosing Documents never scatters the program there. `has_content` tells whether the folder
/// exists with entries in it; `has_manifest` whether it is an earlier install of ours.
pub fn resolve_install_dir(chosen: &Path, has_content: bool, has_manifest: bool) -> PathBuf {
    if has_content && !has_manifest {
        chosen.join("cloudcord")
    } else {
        chosen.to_owned()
    }
}

/// A path in a spelling-independent form for comparison: no `\\?\` prefix, `\` separators, no trailing separator,
/// lower case (Windows file names are case-insensitive).
pub fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .unwrap_or_else(|| text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned());
    let trimmed = text.trim_end_matches('\\');
    // "C:\" must stay a root, not become "C:".
    if trimmed.ends_with(':') {
        format!("{}\\", trimmed.to_lowercase())
    } else {
        trimmed.to_lowercase()
    }
}

/// `canonicalize` for a path that may not exist yet: the deepest existing ancestor is resolved (junctions, 8.3 names,
/// the real case) and the missing rest is appended unchanged.
pub fn canonical_lenient(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        if let Ok(mut real) = current.canonicalize() {
            for part in tail.iter().rev() {
                real.push(part);
            }
            return real;
        }
        match (current.file_name(), current.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name.to_owned());
                current = parent.to_owned();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Whether two spellings name the same place.
pub fn same_path(a: &Path, b: &Path) -> bool {
    comparable(&canonical_lenient(a)) == comparable(&canonical_lenient(b))
}

/// Whether `path` is `root` or below it, by `comparable` spelling.
pub fn is_within(path: &Path, root: &Path) -> bool {
    let (path, root) = (comparable(path), comparable(root));
    path == root || path.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
}

/// Places the installer must never write into besides the system's own folders.
#[derive(Debug, Default)]
pub struct Protected {
    /// `%LOCALAPPDATA%\cloudcord`, where settings and sign-in live; the uninstaller may delete it.
    pub data_dirs: Vec<PathBuf>,
    /// The user-profile root, and the folder holding all profiles.
    pub profile: Option<PathBuf>,
    /// `%SystemRoot%`, `%ProgramFiles%`, ... as the environment names them.
    pub system: Vec<PathBuf>,
}

impl Protected {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        Self {
            data_dirs: var("LOCALAPPDATA")
                .map(|dir| dir.join("cloudcord"))
                .into_iter()
                .collect(),
            profile: var("USERPROFILE"),
            system: ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"]
                .iter()
                .filter_map(|name| var(name))
                .collect(),
        }
    }
}

/// Folders the installer refuses to write into: roots, the system's own, the profile root and the data folder.
pub fn check_install_dir(dir: &Path) -> Result<(), String> {
    check_install_dir_against(dir, &Protected::from_env())
}

pub fn check_install_dir_against(dir: &Path, protected: &Protected) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err("The install location must be a full path.".into());
    }
    if dir
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err("The install location must not contain \"..\".".into());
    }
    // Junctions, 8.3 names and other spellings are checked as what they resolve to.
    for candidate in [dir.to_path_buf(), canonical_lenient(dir)] {
        check_spelling(&candidate, protected)?;
    }
    Ok(())
}

fn check_spelling(dir: &Path, protected: &Protected) -> Result<(), String> {
    let normals = dir
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .count();
    let text = comparable(dir);
    let rest = text.split_once(':').map_or("", |(_, rest)| rest);
    if normals == 0 || rest.trim_matches('\\').is_empty() {
        return Err("Pick a folder, not a drive.".into());
    }
    for system in ["\\windows", "\\program files", "\\program files (x86)"] {
        if rest == system || rest.starts_with(&format!("{system}\\")) {
            return Err("Pick a folder you own; this one needs administrator rights.".into());
        }
    }
    for system in &protected.system {
        if is_within(&canonical_lenient(dir), &canonical_lenient(system)) {
            return Err("Pick a folder you own; this one needs administrator rights.".into());
        }
    }
    if rest == "\\users" || rest == "\\programdata" {
        return Err("Pick a folder inside your own user folder.".into());
    }
    if let Some(profile) = &protected.profile {
        let profile = canonical_lenient(profile);
        let same = comparable(dir) == comparable(&profile);
        let parent = profile
            .parent()
            .is_some_and(|parent| comparable(dir) == comparable(parent));
        if same || parent {
            return Err(
                "Pick a folder inside your user folder, not the user folder itself.".into(),
            );
        }
    }
    for data in &protected.data_dirs {
        if is_within(dir, &canonical_lenient(data)) {
            return Err(format!(
                "{} holds your cloudcord settings and sign-in; pick another folder.",
                data.display()
            ));
        }
    }
    Ok(())
}

/// The folder the files go to for a folder chosen by hand (the picker, or `--dir` in silent mode): checked, then
/// given a `cloudcord` subfolder when it already holds other things, then checked again.
pub fn resolve_from_disk(chosen: &Path) -> Result<PathBuf, String> {
    resolve_against(chosen, &Protected::from_env())
}

pub fn resolve_against(chosen: &Path, protected: &Protected) -> Result<PathBuf, String> {
    check_install_dir_against(chosen, protected)?;
    let busy = std::fs::read_dir(chosen).is_ok_and(|mut entries| entries.next().is_some());
    let ours = chosen.join(MANIFEST).is_file();
    let dir = resolve_install_dir(chosen, busy, ours);
    check_install_dir_against(&dir, protected)?;
    Ok(dir)
}

/// What to do, from the command line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub silent: bool,
    pub uninstall: bool,
    pub dir: Option<PathBuf>,
    /// Test mode: write no shortcuts and no registry key.
    pub no_register: bool,
    pub desktop: bool,
    pub launch: bool,
    pub purge_data: bool,
    pub reg_key: Option<String>,
    pub shortcut_name: Option<String>,
    /// Overrides `%LOCALAPPDATA%\cloudcord` as the folder the uninstaller may offer to delete.
    pub data_dir: Option<PathBuf>,
    /// Renders the window, saves a PNG and exits.
    pub screenshot: Option<PathBuf>,
    /// Which page or dialog `screenshot` paints (the welcome page when absent).
    pub screenshot_page: Option<ShotPage>,
    /// Progress shown by the progress pages, in thousandths.
    pub screenshot_progress: Option<u32>,
    /// Scale to paint at, in dpi (96 is 100 percent).
    pub screenshot_dpi: Option<u32>,
    /// Version text to paint instead of the one the setup carries.
    pub screenshot_version: Option<String>,
    /// A button painted hovered, pressed or focused.
    pub screenshot_button: Option<(ShotButton, ShotMode)>,
}

/// A page or dialog the screenshot option can paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotPage {
    Welcome,
    Webview,
    Update,
    Progress,
    UpdateProgress,
    UpdateSplash,
    UpdateSplashError,
    Done,
    UpdateDone,
    Error,
    Uninstall,
    KeepData,
    Removed,
    Running,
}

impl ShotPage {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "welcome" => Self::Welcome,
            "webview" | "welcome-webview" => Self::Webview,
            "update" => Self::Update,
            "progress" => Self::Progress,
            "update-progress" => Self::UpdateProgress,
            "update-splash" => Self::UpdateSplash,
            "update-splash-error" => Self::UpdateSplashError,
            "done" => Self::Done,
            "update-done" => Self::UpdateDone,
            "error" | "failed" => Self::Error,
            "uninstall" => Self::Uninstall,
            "keep-data" => Self::KeepData,
            "removed" => Self::Removed,
            "running" => Self::Running,
            _ => return None,
        })
    }
}

/// A button the screenshot option can put in a state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotButton {
    Change,
    Desktop,
    Install,
    Launch,
    Close,
    Copy,
    Link,
    /// The right-hand (default) button of a dialog.
    Primary,
    /// The left-hand button of a dialog.
    Secondary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotMode {
    Hover,
    Pressed,
    Focus,
}

/// `change:hover`, `install:pressed`, `desktop:focus` and so on.
pub fn parse_shot_button(text: &str) -> Result<(ShotButton, ShotMode), String> {
    let bad =
        || format!("{text} is not a button state; use name:hover, name:pressed or name:focus");
    let (name, mode) = text.split_once(':').ok_or_else(bad)?;
    let button = match name {
        "change" => ShotButton::Change,
        "desktop" => ShotButton::Desktop,
        "install" | "update" => ShotButton::Install,
        "launch" => ShotButton::Launch,
        "close" => ShotButton::Close,
        "copy" => ShotButton::Copy,
        "link" => ShotButton::Link,
        "primary" => ShotButton::Primary,
        "secondary" => ShotButton::Secondary,
        _ => return Err(bad()),
    };
    let mode = match mode {
        "hover" => ShotMode::Hover,
        "pressed" => ShotMode::Pressed,
        "focus" => ShotMode::Focus,
        _ => return Err(bad()),
    };
    Ok((button, mode))
}

/// `0.42` is 420 thousandths; anything outside 0..=1 is refused.
pub fn parse_fraction(text: &str) -> Result<u32, String> {
    match text.parse::<f64>() {
        Ok(value) if (0.0..=1.0).contains(&value) => Ok((value * 1000.0).round() as u32),
        _ => Err(format!("{text} is not a progress fraction between 0 and 1")),
    }
}

pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    let value = |flag: &str, args: &mut I::IntoIter| {
        args.next().ok_or_else(|| format!("{flag} needs a value"))
    };
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--silent" => options.silent = true,
            "--uninstall" => options.uninstall = true,
            "--no-register" => options.no_register = true,
            "--desktop" => options.desktop = true,
            "--launch" => options.launch = true,
            "--purge-data" => options.purge_data = true,
            "--dir" => options.dir = Some(value(&flag, &mut args)?.into()),
            "--data-dir" => options.data_dir = Some(value(&flag, &mut args)?.into()),
            "--reg-key" => options.reg_key = Some(value(&flag, &mut args)?),
            "--shortcut-name" => options.shortcut_name = Some(value(&flag, &mut args)?),
            "--screenshot" => options.screenshot = Some(value(&flag, &mut args)?.into()),
            "--state" | "--screenshot-page" => {
                let name = value(&flag, &mut args)?;
                options.screenshot_page = Some(
                    ShotPage::parse(&name).ok_or_else(|| format!("{name} is not a page name"))?,
                );
            }
            "--screenshot-progress" => {
                options.screenshot_progress = Some(parse_fraction(&value(&flag, &mut args)?)?)
            }
            "--screenshot-dpi" => {
                let text = value(&flag, &mut args)?;
                match text.parse::<u32>() {
                    Ok(dpi) if (96..=480).contains(&dpi) => options.screenshot_dpi = Some(dpi),
                    _ => return Err(format!("{text} is not a dpi between 96 and 480")),
                }
            }
            "--screenshot-version" => options.screenshot_version = Some(value(&flag, &mut args)?),
            "--screenshot-button" => {
                options.screenshot_button = Some(parse_shot_button(&value(&flag, &mut args)?)?)
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(options)
}

/// A name that is safe as a file name or registry key name (tests pass their own).
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn payload_paths_must_be_plain_relative_names() {
        assert_eq!(
            safe_relative("app/assets/icons/a.svg"),
            Some(
                PathBuf::from("app")
                    .join("assets")
                    .join("icons")
                    .join("a.svg")
            )
        );
        for bad in [
            "", "/a", "a//b", "a/./b", "../a", "a/..", "c:/a", "a\\b", "a/b/", "con.", "a /b",
        ] {
            assert_eq!(safe_relative(bad), None, "{bad:?}");
        }
    }

    // Windows paths: drive letters, backslashes and the system folders.
    #[cfg(windows)]
    #[test]
    fn default_location_is_under_programs() {
        assert_eq!(
            default_install_dir(Path::new(r"C:\Users\x\AppData\Local")),
            PathBuf::from(r"C:\Users\x\AppData\Local\Programs\cloudcord")
        );
    }

    #[test]
    fn a_busy_folder_gets_a_subfolder() {
        let docs = Path::new(r"C:\Users\x\Documents");
        assert_eq!(
            resolve_install_dir(docs, true, false),
            docs.join("cloudcord")
        );
        assert_eq!(resolve_install_dir(docs, false, false), docs);
        assert_eq!(resolve_install_dir(docs, true, true), docs);
    }

    // Windows paths: drive letters, backslashes and the system folders.
    #[cfg(windows)]
    #[test]
    fn install_dir_checks() {
        assert!(check_install_dir(Path::new(r"C:\Users\x\Apps\cloudcord")).is_ok());
        assert!(check_install_dir(Path::new(r"D:\games\cloudcord")).is_ok());
        for bad in [
            r"cloudcord",
            r"C:\",
            r"C:\Windows",
            r"c:\program files\cloudcord",
            r"C:\Program Files (x86)",
            r"C:\a\..\b",
        ] {
            assert!(check_install_dir(Path::new(bad)).is_err(), "{bad}");
        }
        assert!(check_install_dir(Path::new(r"C:\Windows2")).is_ok());
    }

    #[test]
    fn command_line() {
        let options = parse_args(args(&[
            "--silent",
            "--dir",
            r"C:\t e st",
            "--no-register",
            "--reg-key",
            "k",
            "--desktop",
        ]))
        .unwrap();
        assert!(options.silent && options.no_register && options.desktop && !options.uninstall);
        assert_eq!(options.dir, Some(PathBuf::from(r"C:\t e st")));
        assert_eq!(options.reg_key.as_deref(), Some("k"));
        assert!(parse_args(args(&["--dir"])).is_err());
        assert!(parse_args(args(&["--nope"])).is_err());
        assert_eq!(parse_args(args(&[])).unwrap(), Options::default());
    }

    #[test]
    fn screenshot_options() {
        let options = parse_args(args(&[
            "--screenshot",
            r"C:\t\a.png",
            "--screenshot-page",
            "update-progress",
            "--screenshot-progress",
            "0.42",
            "--screenshot-dpi",
            "144",
            "--screenshot-version",
            "1.2.3",
            "--screenshot-button",
            "install:hover",
        ]))
        .unwrap();
        assert_eq!(options.screenshot, Some(PathBuf::from(r"C:\t\a.png")));
        assert_eq!(options.screenshot_page, Some(ShotPage::UpdateProgress));
        assert_eq!(options.screenshot_progress, Some(420));
        assert_eq!(options.screenshot_dpi, Some(144));
        assert_eq!(options.screenshot_version.as_deref(), Some("1.2.3"));
        assert_eq!(
            options.screenshot_button,
            Some((ShotButton::Install, ShotMode::Hover))
        );
        // The older option still names a page.
        let old = parse_args(args(&["--state", "welcome-webview"])).unwrap();
        assert_eq!(old.screenshot_page, Some(ShotPage::Webview));
        assert_eq!(
            parse_args(args(&["--screenshot-page", "failed"]))
                .unwrap()
                .screenshot_page,
            Some(ShotPage::Error)
        );
    }

    #[test]
    fn screenshot_options_refuse_nonsense() {
        for bad in [
            &["--screenshot-page", "nope"][..],
            &["--screenshot-page"],
            &["--screenshot-progress", "1.5"],
            &["--screenshot-progress", "-0.1"],
            &["--screenshot-progress", "half"],
            &["--screenshot-dpi", "50"],
            &["--screenshot-dpi", "x"],
            &["--screenshot-button", "install"],
            &["--screenshot-button", "install:wiggle"],
            &["--screenshot-button", "nothing:hover"],
        ] {
            assert!(parse_args(args(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(parse_fraction("0"), Ok(0));
        assert_eq!(parse_fraction("1"), Ok(1000));
        assert_eq!(parse_fraction("0.4285"), Ok(429));
    }

    #[test]
    fn test_names_are_plain() {
        assert!(plain_name("cloudcord-test"));
        assert!(!plain_name("a\\b"));
        assert!(!plain_name(""));
    }

    #[cfg(windows)]
    fn protected() -> Protected {
        Protected {
            data_dirs: vec![PathBuf::from(r"C:\Users\x\AppData\Local\cloudcord")],
            profile: Some(PathBuf::from(r"C:\Users\x")),
            system: vec![PathBuf::from(r"C:\Windows")],
        }
    }

    // Windows paths: drive letters, backslashes and the system folders.
    #[cfg(windows)]
    #[test]
    fn data_folder_profile_root_drives_and_system_folders_are_refused() {
        let protected = protected();
        for bad in [
            r"C:\Users\x\AppData\Local\cloudcord",
            r"c:/users/X/appdata/local/CLOUDCORD/inner",
            r"C:\Users\x",
            r"c:\users\x\\",
            r"C:\Users",
            r"C:\ProgramData",
            r"C:\",
            r"D:\",
            r"C:\Windows\System32",
            r"C:\Program Files\cloudcord",
        ] {
            assert!(
                check_install_dir_against(Path::new(bad), &protected).is_err(),
                "{bad}"
            );
        }
        for good in [
            r"C:\Users\x\Documents\cloudcord",
            r"C:\Users\x\AppData\Local\Programs\cloudcord",
            r"C:\Users\x\AppData\Local\cloudcord2",
            r"D:\apps\ünï code",
        ] {
            assert!(
                check_install_dir_against(Path::new(good), &protected).is_ok(),
                "{good}"
            );
        }
    }

    // Windows paths: drive letters, backslashes and the system folders.
    #[cfg(windows)]
    #[test]
    fn silent_style_resolution_appends_gravecord_to_a_busy_folder_and_refuses_the_rest() {
        let base = std::env::temp_dir().join(format!("gc-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let docs = base.join("Documents");
        std::fs::create_dir_all(&docs).unwrap();
        let protected = Protected {
            data_dirs: vec![base.join("Local").join("cloudcord")],
            profile: Some(base.clone()),
            system: vec![],
        };
        // Empty folder: used as is. A new folder: used as is.
        assert_eq!(resolve_against(&docs, &protected).unwrap(), docs);
        assert_eq!(
            resolve_against(&base.join("Fresh"), &protected).unwrap(),
            base.join("Fresh")
        );
        // Busy folder: gets a cloudcord subfolder.
        std::fs::write(docs.join("report.txt"), "x").unwrap();
        assert_eq!(
            resolve_against(&docs, &protected).unwrap(),
            docs.join("cloudcord")
        );
        // An earlier install of ours is reused.
        std::fs::write(docs.join(MANIFEST), "version 1\n").unwrap();
        assert_eq!(resolve_against(&docs, &protected).unwrap(), docs);
        // The folder holding the data folder resolves into the data folder and is refused; so is the profile root.
        let local = base.join("Local");
        std::fs::create_dir_all(local.join("cloudcord")).unwrap();
        std::fs::write(local.join("other"), "x").unwrap();
        assert!(resolve_against(&local, &protected).is_err());
        assert!(resolve_against(&local.join("cloudcord"), &protected).is_err());
        assert!(resolve_against(&base, &protected).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    // Windows paths: drive letters, backslashes and the system folders.
    #[cfg(windows)]
    #[test]
    fn paths_compare_by_place_not_spelling() {
        let base = std::env::temp_dir().join(format!("gc-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Sub")).unwrap();
        let file = base.join("Sub").join("uninstall.exe");
        std::fs::write(&file, "x").unwrap();
        let upper = PathBuf::from(file.to_string_lossy().to_uppercase());
        let slashes = PathBuf::from(file.to_string_lossy().replace('\\', "/"));
        let dotted = base
            .join("Sub")
            .join("..")
            .join("Sub")
            .join("uninstall.exe");
        assert!(same_path(&file, &upper));
        assert!(same_path(&file, &slashes));
        assert!(same_path(&file, &dotted));
        assert!(same_path(
            &file,
            &PathBuf::from(format!(r"\\?\{}", file.display()))
        ));
        assert!(!same_path(&file, &base.join("Sub").join("other.exe")));
        // A path that does not exist yet still compares by its existing part.
        assert!(same_path(
            &base.join("sub").join("new").join("a"),
            &base.join("Sub").join("NEW").join("a")
        ));
        // A junction names the same place.
        let junction = base.join("Link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(base.join("Sub"))
            .output()
            .unwrap();
        if made.status.success() {
            assert!(same_path(&file, &junction.join("uninstall.exe")));
            let _ = std::process::Command::new("cmd")
                .args(["/C", "rmdir"])
                .arg(&junction)
                .output();
        }
        assert!(is_within(Path::new(r"C:\A\B\c"), Path::new("c:/a/b/")));
        assert!(!is_within(Path::new(r"C:\A\Bc"), Path::new(r"C:\A\B")));
        let _ = std::fs::remove_dir_all(&base);
    }
}
