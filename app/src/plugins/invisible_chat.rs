//! Pure logic for InvisibleChat (`src/equicordplugins/invisibleChat.desktop`, GPL-3.0-or-later):
//! detects hidden zero-width steganographic payloads and encrypts/decrypts secrets under cover text
//! using authenticated SHA-256 CTR stream cipher with HMAC integrity and StegCloak zero-width alphabet.

use rand::RngCore;
use sha2::{Digest, Sha256};

/// Zero-width characters matching InvisibleChat's `INV_REGEX`.
const ZW_ALPHABET: [char; 8] = [
    '\u{200c}', // 000
    '\u{200d}', // 001
    '\u{2060}', // 010
    '\u{2061}', // 011
    '\u{2062}', // 100
    '\u{2063}', // 101
    '\u{2064}', // 110
    '\u{200e}', // 111
];

/// Returns true when message content contains zero-width encrypted markers matching Equicord `INV_REGEX`.
pub(crate) fn has_hidden_message(content: &str) -> bool {
    let chars: Vec<char> = content.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        let is_prefix = (ch == '\u{200c}' && i > 0 && chars[i - 1] == ' ')
            || (ch == '\u{200d}' && i + 1 < chars.len() && chars[i + 1] == ' ')
            || ('\u{2060}'..='\u{2064}').contains(&ch);
        if is_prefix && i + 1 < chars.len() && chars[i + 1] != '\u{200b}' {
            return true;
        }
    }
    false
}

fn derive_keys(password: &str, nonce: &[u8; 8]) -> ([u8; 32], [u8; 32]) {
    let mut enc = Sha256::new();
    enc.update(b"cloudcord-ic-enc:");
    enc.update(nonce);
    enc.update(password.as_bytes());
    let enc_key: [u8; 32] = enc.finalize().into();

    let mut mac = Sha256::new();
    mac.update(b"cloudcord-ic-mac:");
    mac.update(nonce);
    mac.update(password.as_bytes());
    let mac_key: [u8; 32] = mac.finalize().into();

    (enc_key, mac_key)
}

fn xor_stream(key: &[u8; 32], nonce: &[u8; 8], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for (counter, chunk) in input.chunks(32).enumerate() {
        let mut h = Sha256::new();
        h.update(key);
        h.update(nonce);
        h.update((counter as u64).to_le_bytes());
        let block = h.finalize();
        for (b, k) in chunk.iter().zip(block.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

fn compute_tag(mac_key: &[u8; 32], nonce: &[u8; 8], cipher: &[u8]) -> [u8; 8] {
    let mut h = Sha256::new();
    h.update(mac_key);
    h.update(nonce);
    h.update(cipher);
    let digest = h.finalize();
    let mut tag = [0u8; 8];
    tag.copy_from_slice(&digest[..8]);
    tag
}

fn encode_zero_width(bytes: &[u8]) -> String {
    // 3 bits per zero-width character (big-endian bit stream, padded to multiple of 3).
    let total_bits = bytes.len() * 8;
    let padded_triplets = total_bits.div_ceil(3);
    let mut out = String::with_capacity(padded_triplets + 2);
    out.push('\u{2060}'); // header marker so INV_REGEX reliably matches even without cover words
    for idx in 0..padded_triplets {
        let mut val = 0usize;
        for b in 0..3 {
            let bit_pos = idx * 3 + b;
            let byte_idx = bit_pos / 8;
            let bit = if byte_idx < bytes.len() {
                (bytes[byte_idx] >> (7 - (bit_pos % 8))) & 1
            } else {
                0
            };
            val = (val << 1) | bit as usize;
        }
        out.push(ZW_ALPHABET[val]);
    }
    out.push('\u{2061}');
    out
}

fn decode_zero_width(content: &str) -> Option<Vec<u8>> {
    let stream: String = content
        .chars()
        .filter(|c| ZW_ALPHABET.contains(c))
        .collect();
    let inner = stream
        .strip_prefix('\u{2060}')
        .and_then(|s| s.strip_suffix('\u{2061}'))
        .unwrap_or(&stream);
    if inner.is_empty() {
        return None;
    }
    let mut bits = Vec::with_capacity(inner.len() * 3);
    for ch in inner.chars() {
        let idx = ZW_ALPHABET.iter().position(|c| *c == ch)?;
        bits.push(((idx >> 2) & 1) as u8);
        bits.push(((idx >> 1) & 1) as u8);
        bits.push((idx & 1) as u8);
    }
    if bits.len() < 16 {
        return None;
    }
    let full_bytes = bits.len() / 8;
    let mut out = Vec::with_capacity(full_bytes);
    for chunk in bits[..full_bytes * 8].as_chunks::<8>().0 {
        let mut b = 0u8;
        for &bit in chunk {
            b = (b << 1) | bit;
        }
        out.push(b);
    }
    Some(out)
}

/// Encrypt `secret` with `password` and embed it inside `cover` (or standalone when `no_cover` is true).
pub(crate) fn encrypt(secret: &str, password: &str, cover: &str, no_cover: bool) -> String {
    let mut nonce = [0u8; 8];
    rand::rng().fill_bytes(&mut nonce);
    let payload_bytes = format!("{secret}\u{200b}");
    let (enc_key, mac_key) = derive_keys(password, &nonce);
    let cipher = xor_stream(&enc_key, &nonce, payload_bytes.as_bytes());
    let tag = compute_tag(&mac_key, &nonce, &cipher);

    let mut packet = Vec::with_capacity(16 + cipher.len());
    packet.extend_from_slice(&nonce);
    packet.extend_from_slice(&tag);
    packet.extend_from_slice(&cipher);
    let hidden = encode_zero_width(&packet);

    if no_cover {
        return hidden;
    }
    let trimmed = cover.trim();
    if let Some((first, rest)) = trimmed.split_once(' ') {
        format!("{first} {hidden} {rest}")
    } else if trimmed.is_empty() {
        hidden
    } else {
        format!("{trimmed} {hidden}")
    }
}

/// Attempt decryption of a hidden zero-width payload using a single password.
pub(crate) fn decrypt(content: &str, password: &str) -> Option<String> {
    let packet = decode_zero_width(content)?;
    if packet.len() < 17 {
        return None;
    }
    let nonce: [u8; 8] = packet[..8].try_into().ok()?;
    let tag: [u8; 8] = packet[8..16].try_into().ok()?;
    let cipher = &packet[16..];
    let (enc_key, mac_key) = derive_keys(password, &nonce);
    let expected = compute_tag(&mac_key, &nonce, cipher);
    if expected != tag {
        return None;
    }
    let plain_bytes = xor_stream(&enc_key, &nonce, cipher);
    let plain = String::from_utf8(plain_bytes).ok()?;
    plain.strip_suffix('\u{200b}').map(str::to_owned)
}

/// Try every password in the comma-separated saved passwords setting.
pub(crate) fn iterate_passwords(content: &str, saved_passwords: &str) -> Option<String> {
    for raw in saved_passwords.split(',') {
        let pw = raw.trim();
        if pw.is_empty() {
            continue;
        }
        if let Some(secret) = decrypt(content, pw) {
            return Some(secret);
        }
    }
    None
}

/// Remove zero-width steganographic markers so only readable cover text remains.
#[cfg(test)]
pub(crate) fn visible_cover(content: &str) -> String {
    let cleaned: String = content
        .chars()
        .filter(|c| !ZW_ALPHABET.contains(c) && *c != '\u{200b}')
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_with_and_without_cover() {
        let wrapped = encrypt("meet at 9", "secretpw", "hello world", false);
        assert!(has_hidden_message(&wrapped));
        assert_eq!(visible_cover(&wrapped), "hello world");
        assert_eq!(decrypt(&wrapped, "secretpw").as_deref(), Some("meet at 9"));
        assert_eq!(decrypt(&wrapped, "wrong"), None);

        let bare = encrypt("solo secret", "pw2", "", true);
        assert!(has_hidden_message(&bare));
        assert_eq!(
            iterate_passwords(&bare, "nope, pw2, other").as_deref(),
            Some("solo secret")
        );
    }
}
