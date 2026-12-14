//! FixFileExtensions (`src/plugins/fixFileExtensions/index.tsx`): renames unsupported uploaded
//! file extensions to supported previewable extensions (yielding to `AnonymiseFileNames`).

const TAR_EXTENSIONS: [&str; 7] = [
    ".tar.gz",
    ".tar.bz2",
    ".tar.xz",
    ".tar.zst",
    ".tar.lz",
    ".tar.lzma",
    ".tar.lzo",
];

fn mapped_extension(ext_lower: &str) -> Option<&'static str> {
    match ext_lower {
        ".ogv" | ".oga" | ".ogx" | ".ogm" | ".spx" | ".aac" | ".wma" => Some(".ogg"),
        ".jpe" | ".jif" | ".jfi" | ".pjpeg" | ".pjp" | ".bmp" | ".tiff" | ".tif" => Some(".jpg"),
        ".svgz" | ".ai" | ".eps" => Some(".svg"),
        ".m4v" | ".m4r" | ".m4p" | ".avi" | ".mkv" | ".wmv" | ".flv" | ".3gp" => Some(".mp4"),
        ".m4b" | ".aiff" => Some(".m4a"),
        ".movie" | ".qt" | ".asf" | ".rm" | ".rmvb" => Some(".mov"),
        ".ico" | ".cur" => Some(".png"),
        _ => None,
    }
}

pub fn fix_filename(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for tar_ext in TAR_EXTENSIONS {
        if lower.ends_with(tar_ext) {
            return name.to_owned();
        }
    }
    let Some(dot) = name.rfind('.') else {
        return name.to_owned();
    };
    let ext_lower = &lower[dot..];
    match mapped_extension(ext_lower) {
        Some(replacement) => format!("{}{}", &name[..dot], replacement),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::fix_filename;

    #[test]
    fn remaps_unsupported_extensions_and_preserves_tar_and_unknown() {
        assert_eq!(fix_filename("clip.avi"), "clip.mp4");
        assert_eq!(fix_filename("photo.BMP"), "photo.jpg");
        assert_eq!(fix_filename("favicon.ico"), "favicon.png");
        assert_eq!(fix_filename("sound.aiff"), "sound.m4a");
        assert_eq!(fix_filename("song.wma"), "song.ogg");
        assert_eq!(fix_filename("vector.eps"), "vector.svg");
        assert_eq!(fix_filename("old.rmvb"), "old.mov");
        assert_eq!(fix_filename("archive.tar.gz"), "archive.tar.gz");
        assert_eq!(fix_filename("photo.png"), "photo.png");
        assert_eq!(fix_filename("README"), "README");
    }
}
