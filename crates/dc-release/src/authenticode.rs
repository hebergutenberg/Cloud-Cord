//! An Authenticode signature on a setup. `signtool sign` appends a certificate table (`WIN_CERTIFICATE` entries) to
//! the end of the file, at an 8-byte aligned offset, points the PE security directory (data directory 4) at it and
//! rewrites the header checksum. Nothing else changes.
//!
//! The payload tail and the signed update manifest lie before that table. Readers therefore first cut the table off
//! ([`data_len`]), and the update manifest's SHA-256 covers the setup with the checksum and the security directory
//! entry read as zeros ([`digest`]): the same bytes before and after signing. `cargo xtask package` writes those two
//! fields as zeros, so for an unsigned setup the digest is the plain SHA-256 that 0.3.0's updater checks, and makes the
//! file a multiple of 8 bytes long, so `signtool` adds no padding in front of the table.

use sha2::{Digest, Sha256};
use std::ops::Range;

/// The bytes of the head a reader needs to find the fields: PE headers sit in the first kilobytes.
pub const HEAD_LEN: usize = 4096;
/// `WIN_CERTIFICATE` entries start on an 8-byte boundary.
pub const ALIGN: u64 = 8;

/// Where the fields `signtool` changes lie in a PE image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fields {
    /// The 4-byte `CheckSum` of the optional header.
    pub checksum: usize,
    /// The 8-byte security directory entry: file offset (u32) and size (u32) of the certificate table.
    pub directory: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Finds the fields in the first bytes of a PE image. `None` for anything that is not a PE32 or PE32+ image with a
/// security directory.
pub fn fields(head: &[u8]) -> Option<Fields> {
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(head, 0x3c)? as usize;
    if head.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let optional = pe + 24;
    let (count_at, directories) = match u16_at(head, optional)? {
        0x10b => (optional + 92, optional + 96),
        0x20b => (optional + 108, optional + 112),
        _ => return None,
    };
    if u32_at(head, count_at)? < 5 {
        return None;
    }
    let directory = directories + 4 * 8;
    head.get(directory..directory + 8)?;
    Some(Fields {
        checksum: optional + 64,
        directory,
    })
}

/// The certificate table a PE image's security directory names: (file offset, size). `None` when the entry is empty.
pub fn table(head: &[u8]) -> Option<(u64, u64)> {
    let fields = fields(head)?;
    let offset = u64::from(u32_at(head, fields.directory)?);
    let size = u64::from(u32_at(head, fields.directory + 4)?);
    (size > 0).then_some((offset, size))
}

/// The length of a file of `total` bytes without its Authenticode certificate table: where the table begins when the
/// security directory names one that ends the file, else `total` (an unsigned setup, or a directory that does not
/// describe this file).
pub fn data_len(head: &[u8], total: u64) -> u64 {
    match table(head) {
        Some((offset, size))
            if offset >= HEAD_LEN.min(head.len()) as u64
                && offset.checked_add(size) == Some(total) =>
        {
            offset
        }
        _ => total,
    }
}

/// The byte ranges [`digest`] reads as zeros.
pub fn zeroed(body: &[u8]) -> Vec<Range<usize>> {
    match fields(&body[..body.len().min(HEAD_LEN)]) {
        Some(fields) => vec![
            fields.checksum..fields.checksum + 4,
            fields.directory..fields.directory + 8,
        ],
        None => Vec::new(),
    }
}

/// SHA-256 of `body` with the header checksum and the security directory entry read as zeros: what the update
/// manifest names, unchanged by an Authenticode signature added later. Equal to the plain SHA-256 when both fields
/// are zero, as `cargo xtask package` writes them.
pub fn digest(body: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    let mut at = 0;
    for range in zeroed(body) {
        hasher.update(&body[at..range.start]);
        hasher.update(vec![0u8; range.len()]);
        at = range.end;
    }
    hasher.update(&body[at..]);
    hasher.finalize().into()
}

/// Writes the checksum and the security directory entry as zeros: an image that carries no signature and no stale
/// pointer to one (the stub before packaging, the uninstaller copied out of a signed setup).
pub fn clear(image: &mut [u8]) {
    for range in zeroed(image) {
        image[range].fill(0);
    }
}

/// Signs as `signtool` lays a signature out, with `table` standing in for the certificate table: zero padding to an
/// 8-byte boundary, the table, the security directory pointed at it and a new checksum. For tests of the readers.
#[doc(hidden)]
pub fn attach(file: &mut Vec<u8>, table: &[u8]) {
    let fields = fields(&file[..file.len().min(HEAD_LEN)]).expect("a PE image");
    while !(file.len() as u64).is_multiple_of(ALIGN) {
        file.push(0);
    }
    let offset = file.len() as u32;
    file.extend_from_slice(table);
    file[fields.directory..fields.directory + 4].copy_from_slice(&offset.to_le_bytes());
    file[fields.directory + 4..fields.directory + 8]
        .copy_from_slice(&(table.len() as u32).to_le_bytes());
    file[fields.checksum..fields.checksum + 4].copy_from_slice(&0x0bad_c0deu32.to_le_bytes());
}

/// The smallest PE32+ header the readers accept, padded to `len` bytes: a stand-in stub for tests.
#[doc(hidden)]
pub fn test_image(len: usize) -> Vec<u8> {
    let mut image = vec![0u8; len.max(512)];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    image[0x80..0x84].copy_from_slice(b"PE\0\0");
    let optional = 0x80 + 24;
    image[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    image[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_cut_off_and_does_not_change_the_digest() {
        let mut file = test_image(5000);
        file.extend_from_slice(b"payload and trailer");
        let unsigned = file.clone();
        assert_eq!(table(&file), None);
        assert_eq!(data_len(&file, file.len() as u64), file.len() as u64);
        assert_eq!(
            digest(&unsigned),
            <[u8; 32]>::from(Sha256::digest(&unsigned))
        );

        attach(&mut file, &[0x5a; 1234]);
        let start = file.len() as u64 - 1234;
        assert!(start.is_multiple_of(ALIGN));
        assert_eq!(table(&file), Some((start, 1234)));
        assert_eq!(data_len(&file, file.len() as u64), start);
        // The bytes before the table are the unsigned file plus alignment padding; with the fields read as zeros
        // and the padding left out they hash as the unsigned file did.
        let body = &file[..unsigned.len()];
        assert_ne!(body, unsigned.as_slice());
        assert_eq!(digest(body), digest(&unsigned));
        let mut cleared = body.to_vec();
        clear(&mut cleared);
        assert_eq!(cleared, unsigned);
    }

    #[test]
    fn tables_that_do_not_end_the_file_and_non_images_are_ignored() {
        let mut file = test_image(600);
        attach(&mut file, &[1; 16]);
        file.push(9);
        assert_eq!(data_len(&file, file.len() as u64), file.len() as u64);
        assert_eq!(fields(b"MZ"), None);
        assert_eq!(fields(b"not an image at all"), None);
        assert_eq!(data_len(b"stub and payload", 16), 16);
        assert_eq!(digest(b"abc"), <[u8; 32]>::from(Sha256::digest(b"abc")));
    }
}
