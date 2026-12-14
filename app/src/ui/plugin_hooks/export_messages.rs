//! ExportMessages UI hook (`app/src/plugins/export_messages.rs`):
//! adds "Export Message" to message context menus and an optional "Export Contacts" button in Friends.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::export_messages::{format_contacts_export, format_message_export, free_path};
use dc_state::Message;
use gpui::{ClipboardItem, Context};
use serde_json::Value;

const ID: &str = "ExportMessages";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn open_after_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "openFileAfterExport") != Value::Bool(false)
}

fn export_contacts_in(state: &State) -> bool {
    state.is_on(ID) && state.value(ID, "exportContacts") == Value::Bool(true)
}

pub(in crate::ui) fn export_messages_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn export_contacts_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(export_contacts_in)
}

fn open_exported_file(path: &std::path::Path) {
    if cfg!(test) || cfg!(feature = "capture") {
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

impl Root {
    /// Writes `message` to a free text file in Downloads, copying/opening according to settings.
    pub(in crate::ui) fn export_message(&mut self, message: &Message, cx: &mut Context<Self>) {
        if !export_messages_on() {
            return;
        }
        crate::plugins::note(ID);
        let text = format_message_export(message);
        let Some(folder) = crate::storage::home_dir().map(|home| home.join("Downloads")) else {
            self.put_app_toast("Could not locate Downloads folder.".to_owned(), false, cx);
            return;
        };
        let _ = std::fs::create_dir_all(&folder);
        let path = free_path(&folder, &format!("message-{}.txt", message.id));
        match std::fs::write(&path, text) {
            Ok(()) => {
                if crate::plugins::with(open_after_in) {
                    open_exported_file(&path);
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "message.txt".to_owned());
                self.put_app_toast(format!("Exported message to {name}"), true, cx);
            }
            Err(_) => {
                self.put_app_toast("Failed to export message.".to_owned(), false, cx);
            }
        }
    }

    /// Exports all friends to Downloads and copies the contact list to the clipboard.
    pub(in crate::ui) fn export_contacts(&mut self, cx: &mut Context<Self>) {
        if !export_contacts_on() {
            return;
        }
        crate::plugins::note(ID);
        let (count, text) = format_contacts_export(&self.stores);
        if count == 0 {
            self.put_app_toast("No friends to export.".to_owned(), false, cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        if let Some(folder) = crate::storage::home_dir().map(|home| home.join("Downloads")) {
            let _ = std::fs::create_dir_all(&folder);
            let path = free_path(&folder, "contacts.txt");
            if std::fs::write(&path, text).is_ok() && crate::plugins::with(open_after_in) {
                open_exported_file(&path);
            }
        }
        self.put_app_toast(
            format!("Exported {count} contact(s) to clipboard and Downloads."),
            true,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_correctly_when_off_and_on() {
        let mut state = State::default();
        assert!(!on_in(&state));
        assert!(!export_contacts_in(&state));
        state.set_enabled(ID, true);
        assert!(on_in(&state));
        assert!(open_after_in(&state));
        assert!(!export_contacts_in(&state));
        state.set_value(ID, "exportContacts", &Value::Bool(true));
        state.set_value(ID, "openFileAfterExport", &Value::Bool(false));
        assert!(export_contacts_in(&state));
        assert!(!open_after_in(&state));
    }
}
