//! The Windows version resource (`VERSIONINFO`) of `cloudcord.exe` and `cloudcord-setup.exe`: what Explorer's
//! Details tab, Task Manager and `(Get-Item x).VersionInfo` show. The build scripts of `app` and `dc-setup` include
//! this file with `#[path]` (a build script cannot depend on the crate it builds for), write [`rc`]'s text into
//! `OUT_DIR` and compile it with the rest of their resources.

/// The repository the binaries are built from.
pub const REPOSITORY: &str = "https://github.com/LoreanXavier/cloudcord";
pub const PRODUCT: &str = "cloudcord";
pub const COPYRIGHT: &str =
    "Copyright (C) cloudcord contributors. Licensed under GPL-3.0-or-later.";

/// What differs between the two binaries.
pub struct Binary<'a> {
    pub description: &'a str,
    /// The file name without `.exe`.
    pub internal_name: &'a str,
    /// The full version text, `0.3.0` or `0.3.0-nightly.202611281200`.
    pub version: &'a str,
}

/// The four numbers of `FILEVERSION`: major, minor and patch, then 0. A pre-release part is left out of the numbers
/// (a nightly stamp does not fit in 16 bits) and shown in the version strings instead.
pub fn numeric(version: &str) -> [u16; 4] {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let mut out = [0u16; 4];
    for (slot, part) in out.iter_mut().zip(core.split('.').take(3)) {
        *slot = part.parse().unwrap_or(0);
    }
    out
}

/// A string literal for a resource script: quotes doubled, nothing else in our values needs escaping.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The resource script: `VERSIONINFO` 1 with US English, Unicode strings (`040904B0`) and the matching translation.
pub fn rc(binary: &Binary) -> String {
    let [a, b, c, d] = numeric(binary.version);
    let prerelease = binary.version.contains('-');
    // VS_FF_PRERELEASE, VOS_NT_WINDOWS32, VFT_APP.
    let flags = if prerelease { "0x2L" } else { "0x0L" };
    let strings = [
        ("CompanyName", PRODUCT),
        ("FileDescription", binary.description),
        ("FileVersion", binary.version),
        ("InternalName", binary.internal_name),
        ("LegalCopyright", COPYRIGHT),
        ("OriginalFilename", &format!("{}.exe", binary.internal_name)),
        ("ProductName", PRODUCT),
        ("ProductVersion", binary.version),
        ("Comments", REPOSITORY),
    ];
    let mut text = format!(
        "1 VERSIONINFO\n\
         FILEVERSION {a},{b},{c},{d}\n\
         PRODUCTVERSION {a},{b},{c},{d}\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS {flags}\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n  BLOCK \"StringFileInfo\"\n  BEGIN\n    BLOCK \"040904B0\"\n    BEGIN\n"
    );
    for (name, value) in strings {
        text.push_str(&format!(
            "      VALUE {}, {}\n",
            quoted(name),
            quoted(value)
        ));
    }
    text.push_str(
        "    END\n  END\n  BLOCK \"VarFileInfo\"\n  BEGIN\n    VALUE \"Translation\", 0x409, 1200\n  END\nEND\n",
    );
    text
}

/// The version a build stamps: `CLOUDCORD_BUILD_VERSION` (a nightly package) or the app's own, read from
/// `app/Cargo.toml` at `manifest`.
pub fn build_version(manifest: &str) -> Option<String> {
    if let Some(version) = std::env::var("CLOUDCORD_BUILD_VERSION")
        .ok()
        .filter(|text| !text.trim().is_empty())
    {
        return Some(version.trim().to_owned());
    }
    manifest.lines().find_map(|line| {
        line.strip_prefix("version = \"")
            .and_then(|rest| rest.strip_suffix('"'))
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_become_four_numbers() {
        assert_eq!(numeric("0.3.0"), [0, 3, 0, 0]);
        assert_eq!(numeric("1.22.333"), [1, 22, 333, 0]);
        assert_eq!(numeric("0.3.0-nightly.202611281200"), [0, 3, 0, 0]);
        assert_eq!(numeric("garbage"), [0, 0, 0, 0]);
    }

    #[test]
    fn the_script_names_every_field_once() {
        let text = rc(&Binary {
            description: "cloudcord Setup",
            internal_name: "cloudcord-setup",
            version: "0.3.0-nightly.1",
        });
        assert!(text.starts_with("1 VERSIONINFO\nFILEVERSION 0,3,0,0\n"));
        assert!(text.contains("FILEFLAGS 0x2L"));
        for field in [
            "\"CompanyName\", \"cloudcord\"",
            "\"FileDescription\", \"cloudcord Setup\"",
            "\"FileVersion\", \"0.3.0-nightly.1\"",
            "\"InternalName\", \"cloudcord-setup\"",
            "\"OriginalFilename\", \"cloudcord-setup.exe\"",
            "\"ProductName\", \"cloudcord\"",
            "\"ProductVersion\", \"0.3.0-nightly.1\"",
            "GPL-3.0-or-later",
            "BLOCK \"040904B0\"",
            "\"Translation\", 0x409, 1200",
        ] {
            assert_eq!(text.matches(field).count(), 1, "{field}");
        }
        assert!(
            rc(&Binary {
                description: "cloudcord",
                internal_name: "cloudcord",
                version: "0.3.0",
            })
            .contains("FILEFLAGS 0x0L")
        );
        assert_eq!(quoted("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn the_version_comes_from_the_app_manifest() {
        if std::env::var_os("CLOUDCORD_BUILD_VERSION").is_some() {
            return;
        }
        let manifest = "[package]\nname = \"cloudcord\"\nversion = \"0.3.0\"\n";
        assert_eq!(build_version(manifest).as_deref(), Some("0.3.0"));
        assert_eq!(build_version("[package]\n"), None);
    }
}
