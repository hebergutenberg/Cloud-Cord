//! Save As for attachments and media: the native dialog opens on the remembered folder (the Downloads folder the
//! first time) with the file's own name, and the file is written only once a path comes back.
//!
//! Module 253400 `saveImage` is the model: `saveWithDialog2(bytes, name, lastImageSaveDirectory)` with the filters
//! `[{name: ext, extensions: [ext]}, {name: "All", extensions: ["*"]}]`; a cancel is silent, a save stores the folder
//! under `lastImageSaveDirectory` and toasts "Image Saved" (`cqpdJW`), a failure toasts "Unable to save image"
//! (`8Ve/S0`). Other files keep their own folder and toast "Download failed" (`yEF0U5`) on failure, the text preview
//! string of the native client.

use super::Root;
use crate::net::Request;
use gpui::{AsyncApp, Context};
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;

/// `lastImageSaveDirectory` of module 253400.
pub(super) const IMAGE_DIRECTORY_KEY: &str = "lastImageSaveDirectory";
/// The folder the last attachment was saved into.
pub(super) const FILE_DIRECTORY_KEY: &str = "lastFileSaveDirectory";
/// Completion keys of [`Request::SaveTo`]: `save-as:<kind>:<folder>`.
pub(super) const DONE_PREFIX: &str = "save-as:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveKind {
    File,
    Image,
}

impl SaveKind {
    fn directory_key(self) -> &'static str {
        match self {
            SaveKind::File => FILE_DIRECTORY_KEY,
            SaveKind::Image => IMAGE_DIRECTORY_KEY,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            SaveKind::File => "file",
            SaveKind::Image => "image",
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "file" => Some(SaveKind::File),
            "image" => Some(SaveKind::Image),
            _ => None,
        }
    }

    /// The failure toast.
    fn failure(self) -> &'static str {
        match self {
            SaveKind::File => dc_intl::t("yEF0U5"),
            SaveKind::Image => dc_intl::t("8Ve/S0"),
        }
    }
}

/// What the Save As dialog is opened with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SaveRequest {
    pub directory: PathBuf,
    pub file_name: String,
    /// `(name, spec)` pairs of the file type dropdown.
    pub filters: Vec<(String, String)>,
}

/// Opens Save As and answers with the chosen path, `None` on cancel.
pub(super) trait SavePrompt {
    fn ask(&self, request: &SaveRequest) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>>;
}

/// The shell dialog of [`super::native_dialog`]. An inert run answers cancel without showing it.
pub(super) struct NativeSavePrompt {
    cx: AsyncApp,
}

impl NativeSavePrompt {
    pub(super) fn new(cx: AsyncApp) -> Self {
        Self { cx }
    }
}

impl SavePrompt for NativeSavePrompt {
    fn ask(&self, request: &SaveRequest) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        if crate::inert::skip("save dialog") {
            let _ = tx.send(Ok(None));
            return rx;
        }
        // Opened from the next turn of the foreground executor: the caller is inside an update of the app.
        let request = request.clone();
        self.cx
            .spawn(async move |cx| {
                let answer = cx.update(|cx| {
                    super::native_dialog::save_path_with(
                        &request.directory,
                        Some(&request.file_name),
                        request.filters,
                        cx,
                    )
                });
                let answer = answer
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("save dialog closed")));
                let _ = tx.send(answer);
            })
            .detach();
        rx
    }
}

/// The dialog's start: the remembered folder when it still exists, else `<home>/Downloads`; the name with the
/// characters Windows refuses replaced; the extension's own filter, then All.
pub(super) fn save_request(
    file_name: &str,
    remembered: Option<PathBuf>,
    home: Option<PathBuf>,
) -> SaveRequest {
    let directory = remembered
        .or_else(|| home.map(|home| home.join("Downloads")))
        .unwrap_or_default();
    let file_name: String = file_name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let file_name = if file_name.trim().is_empty() {
        "download".to_owned()
    } else {
        file_name
    };
    let mut filters = Vec::new();
    if let Some(ext) = Path::new(&file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
    {
        filters.push((ext.to_owned(), format!("*.{ext}")));
    }
    filters.push(("All".to_owned(), "*.*".to_owned()));
    SaveRequest {
        directory,
        file_name,
        filters,
    }
}

/// What follows the dialog's answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Choice {
    /// Fetch and write here, then report under `done`.
    Save { path: PathBuf, done: String },
    /// Cancelled: nothing happens.
    Cancelled,
    /// The dialog itself failed.
    Failed,
}

pub(super) fn choice(kind: SaveKind, answer: anyhow::Result<Option<PathBuf>>) -> Choice {
    match answer {
        Ok(Some(path)) => {
            let folder = path
                .parent()
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default();
            Choice::Save {
                done: format!("{DONE_PREFIX}{}:{folder}", kind.tag()),
                path,
            }
        }
        Ok(None) => Choice::Cancelled,
        Err(_) => Choice::Failed,
    }
}

/// The answer to a finished save.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Finished {
    kind: SaveKind,
    /// The folder to remember, on success.
    folder: Option<String>,
    /// `(text, success)`.
    toast: Option<(&'static str, bool)>,
}

pub(super) fn finished(key: &str, ok: bool) -> Option<Finished> {
    let rest = key.strip_prefix(DONE_PREFIX)?;
    let (tag, folder) = rest.split_once(':')?;
    let kind = SaveKind::from_tag(tag)?;
    if !ok {
        return Some(Finished {
            kind,
            folder: None,
            toast: Some((kind.failure(), false)),
        });
    }
    Some(Finished {
        kind,
        folder: (!folder.is_empty()).then(|| folder.to_owned()),
        toast: (kind == SaveKind::Image).then(|| (dc_intl::t("cqpdJW"), true)),
    })
}

fn remembered(kind: SaveKind) -> Option<PathBuf> {
    crate::storage::get(kind.directory_key())
        .and_then(|value| value.as_str().map(PathBuf::from))
        .filter(|folder| folder.is_dir())
}

impl Root {
    /// Save As for `url`, named `file_name`.
    pub(super) fn save_as(
        &mut self,
        url: String,
        file_name: &str,
        kind: SaveKind,
        cx: &mut Context<Self>,
    ) {
        let request = save_request(file_name, remembered(kind), crate::storage::home_dir());
        let answer = self.save_prompt.ask(&request);
        cx.spawn(async move |this, cx| {
            let answer = answer
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("save dialog closed")));
            let _ = this.update(cx, |this, cx| match choice(kind, answer) {
                Choice::Save { path, done } => {
                    let _ = this.requests.send(Request::SaveTo { url, path, done });
                }
                Choice::Cancelled => this.save_settled(),
                Choice::Failed => {
                    this.save_settled();
                    this.put_app_toast(kind.failure().to_owned(), false, cx);
                }
            });
        })
        .detach();
    }

    /// Save As for bytes already in memory (a cached picture).
    pub(super) fn save_bytes_as(
        &mut self,
        bytes: Vec<u8>,
        file_name: &str,
        kind: SaveKind,
        cx: &mut Context<Self>,
    ) {
        let request = save_request(file_name, remembered(kind), crate::storage::home_dir());
        let answer = self.save_prompt.ask(&request);
        cx.spawn(async move |this, cx| {
            let answer = answer
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("save dialog closed")));
            let written = match choice(kind, answer) {
                Choice::Save { path, done } => Some((done, std::fs::write(&path, &bytes).is_ok())),
                Choice::Cancelled => return,
                Choice::Failed => None,
            };
            let _ = this.update(cx, |this, cx| match written {
                Some((done, ok)) => {
                    this.save_finished(&done, ok, cx);
                }
                None => this.put_app_toast(kind.failure().to_owned(), false, cx),
            });
        })
        .detach();
    }

    /// The answer to [`Request::SaveTo`]. True when `key` was a Save As key.
    pub(super) fn save_finished(&mut self, key: &str, ok: bool, cx: &mut Context<Self>) -> bool {
        let Some(Finished {
            kind,
            folder,
            toast,
        }) = finished(key, ok)
        else {
            return false;
        };
        self.save_settled();
        if let Some(folder) = folder {
            crate::storage::set(kind.directory_key(), serde_json::Value::String(folder));
        }
        if let Some((text, success)) = toast {
            self.put_app_toast(text.to_owned(), success, cx);
        }
        cx.notify();
        true
    }

    /// The media viewer's Save button comes back once the save ended.
    fn save_settled(&mut self) {
        if let Some(open) = self.lightbox.as_mut() {
            open.saving = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_opens_on_downloads_with_the_file_name_and_its_type() {
        let request = save_request(
            "lawleis-prompt.txt",
            None,
            Some(PathBuf::from(r"C:\Users\demo")),
        );
        assert_eq!(request.directory, PathBuf::from(r"C:\Users\demo\Downloads"));
        assert_eq!(request.file_name, "lawleis-prompt.txt");
        assert_eq!(
            request.filters,
            vec![
                ("txt".to_owned(), "*.txt".to_owned()),
                ("All".to_owned(), "*.*".to_owned())
            ]
        );
    }

    #[test]
    fn the_remembered_folder_wins_and_odd_names_still_save() {
        let request = save_request(
            "a:b?.png",
            Some(PathBuf::from(r"D:\pictures")),
            Some(PathBuf::from(r"C:\Users\demo")),
        );
        assert_eq!(request.directory, PathBuf::from(r"D:\pictures"));
        assert_eq!(request.file_name, "a_b_.png");
        let bare = save_request("README", None, None);
        assert_eq!(bare.filters, vec![("All".to_owned(), "*.*".to_owned())]);
        assert_eq!(save_request("  ", None, None).file_name, "download");
    }

    /// A prompt that answers at once with a scripted path and keeps what it was opened with.
    struct Scripted {
        answer: Option<PathBuf>,
        asked: std::cell::RefCell<Vec<SaveRequest>>,
    }

    impl SavePrompt for Scripted {
        fn ask(&self, request: &SaveRequest) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>> {
            self.asked.borrow_mut().push(request.clone());
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(Ok(self.answer.clone()));
            rx
        }
    }

    fn ask(prompt: &dyn SavePrompt, kind: SaveKind, file_name: &str) -> Choice {
        let request = save_request(file_name, None, Some(PathBuf::from(r"C:\Users\demo")));
        choice(kind, prompt.ask(&request).try_recv().unwrap())
    }

    #[test]
    fn cancel_writes_nothing_and_a_path_saves_there() {
        let cancel = Scripted {
            answer: None,
            asked: Default::default(),
        };
        assert_eq!(ask(&cancel, SaveKind::File, "a.txt"), Choice::Cancelled);
        assert_eq!(cancel.asked.borrow()[0].file_name, "a.txt");

        let path = PathBuf::from(r"D:\notes\prompt.txt");
        let chosen = Scripted {
            answer: Some(path.clone()),
            asked: Default::default(),
        };
        assert_eq!(
            ask(&chosen, SaveKind::File, "lawleis-prompt.txt"),
            Choice::Save {
                path,
                done: r"save-as:file:D:\notes".to_owned()
            }
        );
        assert_eq!(
            chosen.asked.borrow()[0].directory,
            PathBuf::from(r"C:\Users\demo\Downloads")
        );
        assert_eq!(
            choice(SaveKind::Image, Err(anyhow::anyhow!("no dialog"))),
            Choice::Failed
        );
    }

    #[test]
    fn finished_saves_remember_the_folder_and_failures_toast() {
        let Finished {
            kind,
            folder,
            toast,
        } = finished(r"save-as:image:D:\pictures", true).unwrap();
        assert_eq!(kind, SaveKind::Image);
        assert_eq!(folder.as_deref(), Some(r"D:\pictures"));
        assert_eq!(toast, Some(("Image Saved", true)));

        let Finished { folder, toast, .. } = finished(r"save-as:file:D:\notes", true).unwrap();
        assert_eq!(folder.as_deref(), Some(r"D:\notes"));
        assert_eq!(toast, None);

        let Finished { folder, toast, .. } = finished(r"save-as:file:D:\notes", false).unwrap();
        assert_eq!(folder, None);
        assert_eq!(toast, Some(("Download failed", false)));
        assert_eq!(
            finished("save-as:image:", false).unwrap().toast,
            Some(("Unable to save image", false))
        );
        assert!(finished("lightbox-saved", true).is_none());
    }
}
