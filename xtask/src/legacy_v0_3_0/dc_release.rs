//! `crates/dc-release` at v0.3.0: the signed trailer's format as 0.3.0 reads it.

// v0.3.0 crates/dc-release/src/lib.rs begin
pub const MAGIC: &[u8; 8] = b"GRVCSIG1";
pub const VERSION: u32 = 1;
pub const FOOTER_LEN: usize = 48;
pub const SIGNATURE_LEN: usize = 64;
/// A manifest larger than this is not read.
pub const MAX_MANIFEST: usize = 64 * 1024;

/// Where the parts of a signed file lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Footer {
    pub manifest_offset: u64,
    pub manifest_len: u64,
    pub signature_offset: u64,
}

impl Footer {
    /// The length of the body: the bytes the manifest describes.
    pub fn body_len(&self) -> u64 {
        self.manifest_offset
    }
}

/// Reads the footer from the last bytes of a file (at least [`FOOTER_LEN`] of them) and the file's total length.
/// `None` when the file carries no trailer or a malformed one.
pub fn parse(last: &[u8], total: u64) -> Option<Footer> {
    let footer = last.get(last.len().checked_sub(FOOTER_LEN)?..)?;
    if &footer[..8] != MAGIC {
        return None;
    }
    let u32_at = |at: usize| u32::from_le_bytes(footer[at..at + 4].try_into().unwrap_or_default());
    let u64_at = |at: usize| u64::from_le_bytes(footer[at..at + 8].try_into().unwrap_or_default());
    if u32_at(8) != VERSION || u32_at(12) != 0 {
        return None;
    }
    let (manifest_offset, manifest_len) = (u64_at(16), u64_at(24));
    let (signature_offset, signature_len) = (u64_at(32), u64_at(40));
    let fits = signature_len == SIGNATURE_LEN as u64
        && manifest_len > 0
        && manifest_len <= MAX_MANIFEST as u64
        && manifest_offset.checked_add(manifest_len) == Some(signature_offset)
        && signature_offset
            .checked_add(signature_len)
            .and_then(|end| end.checked_add(FOOTER_LEN as u64))
            == Some(total);
    fits.then_some(Footer {
        manifest_offset,
        manifest_len,
        signature_offset,
    })
}

/// The parts of a signed file held in memory: body, manifest and signature.
pub fn split(file: &[u8]) -> Option<(&[u8], &[u8], &[u8; SIGNATURE_LEN])> {
    let footer = parse(file, file.len() as u64)?;
    let body = &file[..footer.manifest_offset as usize];
    let manifest = &file[footer.manifest_offset as usize..footer.signature_offset as usize];
    let signature = file
        [footer.signature_offset as usize..footer.signature_offset as usize + SIGNATURE_LEN]
        .try_into()
        .ok()?;
    Some((body, manifest, signature))
}
// v0.3.0 end
