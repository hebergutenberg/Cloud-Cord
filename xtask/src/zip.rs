//! A plain zip archive writer for the portable package: local headers, data (deflated, or stored when deflating does
//! not make it smaller, as for PNG and ICO files), central directory. No zip64, so an archive and each file stay
//! below 4 GiB, which `write` checks.

use anyhow::{Result, ensure};
use std::io::Write;

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// Version 2.0: deflate and folders.
const NEEDED: u16 = 20;
/// Bit 11: names are UTF-8.
const UTF8: u16 = 1 << 11;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

pub struct Entry {
    /// `/` separated, relative.
    pub name: String,
    pub data: Vec<u8>,
}

/// MS-DOS date and time of `unix` seconds (UTC), as zip headers carry them.
fn dos_time(unix: u64) -> (u16, u16) {
    let days = (unix / 86_400) as i64;
    let seconds = unix % 86_400;
    // Civil date from days since 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (yoe + era * 400 + i64::from(month <= 2)).clamp(1980, 2107);
    let date = ((year - 1980) << 9) as u16 | (month << 5) as u16 | day as u16;
    let time = ((seconds / 3600) << 11) as u16
        | (((seconds / 60) % 60) << 5) as u16
        | ((seconds % 60) / 2) as u16;
    (time, date)
}

/// The archive of `entries`, every file dated `unix`.
pub fn write(entries: &[Entry], unix: u64) -> Result<Vec<u8>> {
    let (time, date) = dos_time(unix);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        ensure!(
            !entry.name.is_empty() && !entry.name.starts_with('/') && !entry.name.contains('\\'),
            "bad zip name {}",
            entry.name
        );
        let crc = crc32fast::hash(&entry.data);
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&entry.data)?;
        let deflated = encoder.finish()?;
        let (method, body) = if deflated.len() < entry.data.len() {
            (DEFLATED, deflated.as_slice())
        } else {
            (STORED, entry.data.as_slice())
        };
        let offset = out.len();
        ensure!(
            u32::try_from(entry.data.len()).is_ok() && u32::try_from(offset + body.len()).is_ok(),
            "the portable zip would need zip64"
        );
        let name = entry.name.as_bytes();
        let header = |out: &mut Vec<u8>, signature: u32| {
            out.extend(signature.to_le_bytes());
            if signature == CENTRAL {
                out.extend(NEEDED.to_le_bytes());
            }
            out.extend(NEEDED.to_le_bytes());
            out.extend(UTF8.to_le_bytes());
            out.extend(method.to_le_bytes());
            out.extend(time.to_le_bytes());
            out.extend(date.to_le_bytes());
            out.extend(crc.to_le_bytes());
            out.extend((body.len() as u32).to_le_bytes());
            out.extend((entry.data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
        };
        header(&mut out, LOCAL);
        out.extend(name);
        out.extend(body);
        header(&mut central, CENTRAL);
        // Comment length, disk, internal and external attributes, local header offset.
        central.extend(0u16.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend(0u32.to_le_bytes());
        central.extend((offset as u32).to_le_bytes());
        central.extend(name);
    }
    let start = out.len();
    ensure!(
        u32::try_from(start + central.len()).is_ok() && entries.len() <= u16::MAX as usize,
        "the portable zip would need zip64"
    );
    out.extend(&central);
    out.extend(END.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend((start as u32).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_times_count_from_1980() {
        // 2026-11-28 12:34:56 UTC.
        let (time, date) = dos_time(1_795_869_296);
        assert_eq!(date >> 9, 2026 - 1980);
        assert_eq!((date >> 5) & 0xf, 11);
        assert_eq!(date & 0x1f, 28);
        assert_eq!(time >> 11, 12);
        assert_eq!((time >> 5) & 0x3f, 34);
        assert_eq!((time & 0x1f) * 2, 56);
    }

    /// The archive opens with the reader Windows ships (`tar.exe`, libarchive) and gives every file back.
    #[cfg(windows)]
    #[test]
    fn windows_extracts_what_was_written() {
        let dir = std::env::temp_dir().join(format!("gc-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entries = vec![
            Entry {
                name: "gravecord/README.txt".into(),
                data: b"text text text text text text".to_vec(),
            },
            Entry {
                name: "gravecord/app/assets/a.png".into(),
                data: (0..=255u8).collect(),
            },
            Entry {
                name: "gravecord/app/assets/empty".into(),
                data: Vec::new(),
            },
        ];
        let zip = dir.join("t.zip");
        std::fs::write(&zip, write(&entries, 1_795_869_296).unwrap()).unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let tar = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("tar.exe");
        let status = std::process::Command::new(tar)
            .arg("-xf")
            .arg(&zip)
            .arg("-C")
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        for entry in &entries {
            assert_eq!(std::fs::read(out.join(&entry.name)).unwrap(), entry.data);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
