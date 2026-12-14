use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct RawEntry {
    key_off: u32,
    raw_off: u32,
    raw_len: u16,
    key_len: u8,
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while let Some(&b) = bytes.get(*pos) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else {
            break;
        }
    }
}

fn expect_byte(bytes: &[u8], pos: &mut usize, expected: u8) {
    let actual = bytes.get(*pos).copied();
    assert_eq!(
        actual,
        Some(expected),
        "expected {:?} at byte {} in en-US.json, got {:?}",
        expected as char,
        *pos,
        actual.map(|b| b as char),
    );
    *pos += 1;
}

fn expect_literal(bytes: &[u8], pos: &mut usize, lit: &[u8]) {
    assert!(
        bytes.get(*pos..*pos + lit.len()) == Some(lit),
        "expected literal {:?} at byte {} in en-US.json",
        std::str::from_utf8(lit).unwrap_or("?"),
        *pos,
    );
    *pos += lit.len();
}

fn scan_string(bytes: &[u8], pos: &mut usize) -> (usize, usize, bool) {
    expect_byte(bytes, pos, b'"');
    let start = *pos;
    let mut escaped = false;
    while let Some(&b) = bytes.get(*pos) {
        match b {
            b'"' => {
                let end = *pos;
                *pos += 1;
                return (start, end, escaped);
            }
            b'\\' => {
                escaped = true;
                *pos += 1;
                let esc = *bytes
                    .get(*pos)
                    .unwrap_or_else(|| panic!("unterminated escape at byte {}", *pos));
                match esc {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => *pos += 1,
                    b'u' => {
                        let hex_end = *pos + 5;
                        let hex = bytes
                            .get(*pos + 1..hex_end)
                            .unwrap_or_else(|| panic!("short \\u escape at byte {}", *pos));
                        assert!(
                            hex.iter().all(u8::is_ascii_hexdigit),
                            "invalid \\u escape at byte {}",
                            *pos,
                        );
                        *pos = hex_end;
                    }
                    other => panic!("invalid JSON escape \\x{other:02x} at byte {}", *pos),
                }
            }
            0x00..=0x1f => panic!("unescaped control byte 0x{b:02x} at byte {}", *pos),
            _ => *pos += 1,
        }
    }
    panic!("unterminated JSON string starting at byte {start}");
}

fn scan_number(bytes: &[u8], pos: &mut usize) {
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    match bytes.get(*pos).copied() {
        Some(b'0') => *pos += 1,
        Some(b'1'..=b'9') => {
            *pos += 1;
            while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
                *pos += 1;
            }
        }
        _ => panic!("invalid JSON number at byte {}", *pos),
    }
    if bytes.get(*pos) == Some(&b'.') {
        *pos += 1;
        assert!(
            matches!(bytes.get(*pos), Some(b'0'..=b'9')),
            "invalid JSON fraction at byte {}",
            *pos,
        );
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
    if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
        *pos += 1;
        if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
            *pos += 1;
        }
        assert!(
            matches!(bytes.get(*pos), Some(b'0'..=b'9')),
            "invalid JSON exponent at byte {}",
            *pos,
        );
        while matches!(bytes.get(*pos), Some(b'0'..=b'9')) {
            *pos += 1;
        }
    }
}

fn scan_value(bytes: &[u8], pos: &mut usize) {
    let first = *bytes
        .get(*pos)
        .unwrap_or_else(|| panic!("unexpected EOF expecting JSON value at byte {}", *pos));
    match first {
        b'"' => {
            let _ = scan_string(bytes, pos);
        }
        b'{' => {
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b'}') {
                *pos += 1;
                return;
            }
            loop {
                let _ = scan_string(bytes, pos);
                skip_ws(bytes, pos);
                expect_byte(bytes, pos, b':');
                skip_ws(bytes, pos);
                scan_value(bytes, pos);
                skip_ws(bytes, pos);
                match bytes.get(*pos).copied() {
                    Some(b',') => {
                        *pos += 1;
                        skip_ws(bytes, pos);
                    }
                    Some(b'}') => {
                        *pos += 1;
                        return;
                    }
                    other => panic!("expected ',' or '}}' at byte {}, got {other:?}", *pos),
                }
            }
        }
        b'[' => {
            *pos += 1;
            skip_ws(bytes, pos);
            if bytes.get(*pos) == Some(&b']') {
                *pos += 1;
                return;
            }
            loop {
                scan_value(bytes, pos);
                skip_ws(bytes, pos);
                match bytes.get(*pos).copied() {
                    Some(b',') => {
                        *pos += 1;
                        skip_ws(bytes, pos);
                    }
                    Some(b']') => {
                        *pos += 1;
                        return;
                    }
                    other => panic!("expected ',' or ']' at byte {}, got {other:?}", *pos),
                }
            }
        }
        b't' => expect_literal(bytes, pos, b"true"),
        b'f' => expect_literal(bytes, pos, b"false"),
        b'n' => expect_literal(bytes, pos, b"null"),
        b'-' | b'0'..=b'9' => scan_number(bytes, pos),
        other => panic!(
            "unexpected byte 0x{other:02x} at byte {} in en-US.json",
            *pos
        ),
    }
}

fn parse_entries(text: &str) -> Vec<RawEntry> {
    let bytes = text.as_bytes();
    let mut pos = 0;
    let mut entries = Vec::with_capacity(30_000);
    skip_ws(bytes, &mut pos);
    expect_byte(bytes, &mut pos, b'{');
    skip_ws(bytes, &mut pos);
    if bytes.get(pos) == Some(&b'}') {
        pos += 1;
    } else {
        loop {
            let (key_start, key_end, escaped) = scan_string(bytes, &mut pos);
            assert!(
                !escaped,
                "en-US.json contains escaped key at byte {key_start}; expected compact entries"
            );
            skip_ws(bytes, &mut pos);
            expect_byte(bytes, &mut pos, b':');
            skip_ws(bytes, &mut pos);
            let raw_start = pos;
            scan_value(bytes, &mut pos);
            let raw_end = pos;
            entries.push(RawEntry {
                key_off: u32::try_from(key_start).expect("en-US key offset fits u32"),
                raw_off: u32::try_from(raw_start).expect("en-US raw offset fits u32"),
                raw_len: u16::try_from(raw_end - raw_start).expect("en-US raw len fits u16"),
                key_len: u8::try_from(key_end - key_start).expect("en-US key len fits u8"),
            });
            skip_ws(bytes, &mut pos);
            match bytes.get(pos).copied() {
                Some(b',') => {
                    pos += 1;
                    skip_ws(bytes, &mut pos);
                }
                Some(b'}') => {
                    pos += 1;
                    break;
                }
                other => panic!("expected ',' or '}}' at byte {pos} in en-US.json, got {other:?}"),
            }
        }
    }
    skip_ws(bytes, &mut pos);
    assert_eq!(pos, bytes.len(), "trailing bytes after en-US.json object");

    let key_of = |entry: RawEntry| {
        let start = entry.key_off as usize;
        &text[start..start + entry.key_len as usize]
    };
    entries.sort_by(|a, b| key_of(*a).cmp(key_of(*b)));
    for pair in entries.windows(2) {
        let left = key_of(pair[0]);
        let right = key_of(pair[1]);
        assert!(
            left < right,
            "duplicate or unsorted en-US.json key {left:?}"
        );
    }
    entries
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=data/en-US.json.zst");
    let compressed = fs::read("data/en-US.json.zst").expect("read data/en-US.json.zst");
    let decoded = zstd::decode_all(&compressed[..]).expect("decompress data/en-US.json.zst");
    let text = std::str::from_utf8(&decoded).expect("data/en-US.json.zst is UTF-8");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("en-US.json"), text.as_bytes()).expect("write OUT_DIR/en-US.json");

    let entries = parse_entries(text);
    let table_path = out_dir.join("en-US-entries.rs");
    let file = File::create(&table_path).expect("create OUT_DIR/en-US-entries.rs");
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    writeln!(writer, "&[").expect("write entries header");
    for entry in entries {
        writeln!(
            writer,
            "Entry {{ key_off: {}, raw_off: {}, raw_len: {}, source_idx: 0, key_len: {} }},",
            entry.key_off, entry.raw_off, entry.raw_len, entry.key_len
        )
        .expect("write entry");
    }
    writeln!(writer, "]").expect("write entries footer");
    writer.flush().expect("flush OUT_DIR/en-US-entries.rs");
}
