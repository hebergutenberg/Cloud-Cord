//! AutoZipper UI hook (`src/equicordplugins/autoZipper/index.ts`).

use crate::plugins::{self, State};
use std::path::PathBuf;

const ID: &str = "AutoZipper";

pub(in crate::ui) fn extensions_in(state: &State) -> Option<Vec<String>> {
    if plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    let raw = match state.value(ID, "extensions") {
        serde_json::Value::String(s) => s,
        _ => crate::plugins::auto_zipper::DEFAULT_EXTENSIONS.to_owned(),
    };
    Some(crate::plugins::auto_zipper::parse_extensions(&raw))
}

pub(in crate::ui) fn active() -> bool {
    plugins::with(|state| !plugins::bypassed() && state.is_on(ID))
}

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join("cloudcord-autozipper")
}

pub(in crate::ui) fn can_accept_drop(paths: &[PathBuf]) -> bool {
    active()
        && !paths.is_empty()
        && paths
            .iter()
            .all(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_file() || meta.is_dir()))
}

pub(in crate::ui) fn prepare_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let Some(extensions) = plugins::with(extensions_in) else {
        return paths;
    };
    crate::plugins::auto_zipper::prepare_paths(paths, &extensions, &temp_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;
    use serde_json::json;

    #[test]
    fn off_state_leaves_paths_untouched_and_reads_extensions() {
        assert!(extensions_in(&State::default()).is_none());
        let mut state = with_on(ID);
        state.set_value(ID, "extensions", &json!(".psd, exe"));
        assert_eq!(
            extensions_in(&state),
            Some(vec![".psd".to_owned(), ".exe".to_owned()])
        );
    }
}
