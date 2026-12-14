//! The two system calls of the clip menus (module 590146): `fileManager.saveWithDialog` for Export > Video File and
//! `fileManager.showItemInFolder` for Show in Folder. A native build makes them; unit tests and capture runs record
//! them instead, so no dialog or Explorer window ever opens there.
// A normal build never records, so the recorder's parts go unused there.
#![cfg_attr(not(any(test, feature = "capture")), allow(dead_code))]
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tokio::sync::oneshot;

/// One call the menus made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Call {
    /// The save dialog: where it opens (`defaultPath`) and its file types, as `(name, spec)`.
    Save {
        default_path: PathBuf,
        filters: Vec<(String, String)>,
    },
    /// The file Explorer was asked to show, selected.
    Reveal(PathBuf),
}

impl std::fmt::Display for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Save {
                default_path,
                filters,
            } => {
                let filters: Vec<String> = filters
                    .iter()
                    .map(|(name, spec)| format!("{name}={spec}"))
                    .collect();
                write!(
                    f,
                    "save {} [{}]",
                    default_path.display(),
                    filters.join(", ")
                )
            }
            Self::Reveal(path) => write!(f, "reveal {}", path.display()),
        }
    }
}

/// What a recorded save dialog answers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) enum Answer {
    /// The person closed the dialog.
    #[default]
    Cancel,
    /// The person chose this file.
    Path(PathBuf),
    /// The dialog failed.
    Fail(String),
}

/// The calls made so far, and what the next save dialog answers.
#[derive(Debug, Default)]
pub(in crate::ui) struct Recorder {
    pub calls: Vec<Call>,
    pub answer: Answer,
}

impl Recorder {
    fn save(
        &mut self,
        default_path: &Path,
        filters: Vec<(String, String)>,
    ) -> anyhow::Result<Option<PathBuf>> {
        self.calls.push(Call::Save {
            default_path: default_path.to_path_buf(),
            filters,
        });
        match &self.answer {
            Answer::Cancel => Ok(None),
            Answer::Path(path) => Ok(Some(path.clone())),
            Answer::Fail(error) => Err(anyhow::anyhow!("{error}")),
        }
    }

    fn reveal(&mut self, path: &Path) {
        self.calls.push(Call::Reveal(path.to_path_buf()));
    }

    /// The calls, one per line, for the harness.
    pub fn report(&self) -> String {
        if self.calls.is_empty() {
            return "calls: none".to_owned();
        }
        let lines: Vec<String> = self.calls.iter().map(ToString::to_string).collect();
        format!("calls: {}", lines.join(" | "))
    }
}

/// Who answers the menus' system calls.
pub(in crate::ui) enum SystemShell {
    /// The real dialog and Explorer.
    #[cfg_attr(any(test, feature = "capture"), allow(dead_code))]
    Native,
    /// A recorder (unit tests, capture runs).
    Recorded(Rc<RefCell<Recorder>>),
}

impl Default for SystemShell {
    /// Native in a normal build. A test or capture build records, its save dialog choosing a file in the folder
    /// `CLOUDCORD_EXPORT_DIR` names when a capture run sets it, and cancelling otherwise.
    fn default() -> Self {
        #[cfg(any(test, feature = "capture"))]
        {
            let answer = std::env::var_os("CLOUDCORD_EXPORT_DIR")
                .filter(|_| cfg!(feature = "capture"))
                .map(|dir| Answer::Path(PathBuf::from(dir).join(RECORDED_NAME)))
                .unwrap_or_default();
            Self::Recorded(Rc::new(RefCell::new(Recorder {
                calls: Vec::new(),
                answer,
            })))
        }
        #[cfg(not(any(test, feature = "capture")))]
        {
            Self::Native
        }
    }
}

/// The file a capture run's recorded save dialog picks inside `CLOUDCORD_EXPORT_DIR`.
#[cfg(any(test, feature = "capture"))]
const RECORDED_NAME: &str = "exported.mp4";

impl SystemShell {
    /// `saveWithDialog`'s dialog (desktop core `saveWithDialog2`): opens at `defaultPath`, the file name filled in,
    /// with the name's extension as the first file type and `All` after it. `None` when the person cancels.
    pub fn save_dialog(
        &self,
        default_path: &Path,
        cx: &gpui::App,
    ) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>> {
        let filters = save_filters(default_path);
        match self {
            Self::Native => {
                let directory = default_path.parent().unwrap_or(Path::new(""));
                let name = default_path.file_name().and_then(|name| name.to_str());
                super::super::native_dialog::save_path_with(directory, name, filters, cx)
            }
            Self::Recorded(recorder) => {
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(recorder.borrow_mut().save(default_path, filters));
                rx
            }
        }
    }

    /// `showItemInFolder` (Electron `shell.showItemInFolder`): Explorer opens the file's folder with the file
    /// selected.
    pub fn reveal(&self, path: &Path, cx: &gpui::App) {
        match self {
            Self::Native => cx.reveal_path(path),
            Self::Recorded(recorder) => recorder.borrow_mut().reveal(path),
        }
    }

    /// The recorder, when calls are recorded.
    pub fn recorder(&self) -> Option<&Rc<RefCell<Recorder>>> {
        match self {
            Self::Native => None,
            Self::Recorded(recorder) => Some(recorder),
        }
    }
}

/// `saveWithDialog2`'s filters: `{name: ext, extensions: [ext]}` then `{name: "All", extensions: ["*"]}`, none for a
/// name without an extension.
pub(in crate::ui) fn save_filters(default_path: &Path) -> Vec<(String, String)> {
    match default_path
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
    {
        Some(ext) => vec![
            (ext.to_owned(), format!("*.{ext}")),
            ("All".to_owned(), "*.*".to_owned()),
        ],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_build_records_instead_of_opening_anything() {
        let shell = SystemShell::default();
        let recorder = shell.recorder().expect("tests record").clone();
        assert_eq!(recorder.borrow().answer, Answer::Cancel);
        recorder.borrow_mut().reveal(Path::new(r"C:\Clips\a b.mp4"));
        assert_eq!(
            recorder.borrow().calls,
            [Call::Reveal(PathBuf::from(r"C:\Clips\a b.mp4"))]
        );
    }

    #[test]
    fn the_dialog_offers_the_extension_then_all() {
        assert_eq!(
            save_filters(Path::new(r"C:\Users\x\Downloads\Clip.mp4")),
            [
                ("mp4".to_owned(), "*.mp4".to_owned()),
                ("All".to_owned(), "*.*".to_owned())
            ]
        );
        assert!(save_filters(Path::new("Clip")).is_empty());
    }

    #[test]
    fn a_recorded_dialog_answers_as_told() {
        let mut recorder = Recorder::default();
        let at = Path::new(r"C:\Downloads\Clip.mp4");
        assert!(recorder.save(at, save_filters(at)).unwrap().is_none());
        recorder.answer = Answer::Path(PathBuf::from(r"D:\out.mp4"));
        assert_eq!(
            recorder.save(at, Vec::new()).unwrap(),
            Some(PathBuf::from(r"D:\out.mp4"))
        );
        recorder.answer = Answer::Fail("boom".to_owned());
        assert!(recorder.save(at, Vec::new()).is_err());
        assert_eq!(recorder.calls.len(), 3);
        assert_eq!(
            recorder.calls[0].to_string(),
            r"save C:\Downloads\Clip.mp4 [mp4=*.mp4, All=*.*]"
        );
        assert!(recorder.report().starts_with("calls: save "));
    }
}
