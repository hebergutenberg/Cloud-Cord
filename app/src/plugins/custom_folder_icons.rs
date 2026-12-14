//! CustomFolderIcons (`src/equicordplugins/customFolderIcons/index.tsx`, GPL-3.0-or-later):
//! per-folder custom image source and icon scale percent storage helpers.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FolderIcon {
    pub url: String,
    #[serde(default = "default_size")]
    pub size: u32,
}

fn default_size() -> u32 {
    100
}

impl FolderIcon {
    pub(crate) fn clamped_size(&self) -> u32 {
        self.size.clamp(20, 100)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FolderIconsMap(pub BTreeMap<String, FolderIcon>);

impl FolderIconsMap {
    pub(crate) fn from_str(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        serde_json::from_str::<BTreeMap<String, FolderIcon>>(trimmed)
            .map(Self)
            .unwrap_or_default()
    }

    pub(crate) fn to_json_string(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_else(|_| "{}".to_owned())
    }

    pub(crate) fn get(&self, folder_id: u64) -> Option<&FolderIcon> {
        let key = folder_id.to_string();
        self.0
            .get(&key)
            .filter(|entry| !entry.url.trim().is_empty())
    }

    pub(crate) fn set(&mut self, folder_id: u64, url: String, size: u32) {
        let key = folder_id.to_string();
        let trimmed = url.trim().to_owned();
        if trimmed.is_empty() {
            self.0.remove(&key);
        } else {
            self.0.insert(
                key,
                FolderIcon {
                    url: trimmed,
                    size: size.clamp(20, 100),
                },
            );
        }
    }

    pub(crate) fn remove(&mut self, folder_id: u64) {
        self.0.remove(&folder_id.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_folder_icons_and_clamps_scale() {
        let mut map = FolderIconsMap::default();
        map.set(42, "C:\\icons\\gem.png".into(), 150);
        let serialized = map.to_json_string();
        let parsed = FolderIconsMap::from_str(&serialized);
        let entry = parsed.get(42).unwrap();
        assert_eq!(entry.url, "C:\\icons\\gem.png");
        assert_eq!(entry.clamped_size(), 100);
        let mut removed = parsed;
        removed.remove(42);
        assert!(removed.get(42).is_none());
    }
}
