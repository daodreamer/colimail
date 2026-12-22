use base64::{
    Engine as _, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};

const CONFIG: GeneralPurposeConfig = GeneralPurposeConfig::new()
    .with_encode_padding(false)
    .with_decode_padding_mode(DecodePaddingMode::RequireNone)
    .with_decode_allow_trailing_bits(true);
const ENGINE: GeneralPurpose = GeneralPurpose::new(&alphabet::IMAP_MUTF7, CONFIG);

/// Writes a folder name in modified UTF-7, the opposite of [`decode_folder_name`].
pub fn encode_folder_name(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let is_plain = |c: char| matches!(c, ' '..='~');
        let end = rest
            .find(|c| is_plain(c) != is_plain(first))
            .unwrap_or(rest.len());
        let (part, after) = rest.split_at(end);
        if is_plain(first) {
            encoded.push_str(&part.replace('&', "&-"));
        } else {
            let bytes: Vec<_> = part.encode_utf16().flat_map(u16::to_be_bytes).collect();
            encoded.push('&');
            ENGINE.encode_string(bytes, &mut encoded);
            encoded.push('-');
        }
        rest = after;
    }
    encoded
}

/// Decodes the modified UTF-7 in which servers write folder names. Text that is not valid in it is
/// kept as it is, because some servers send UTF-8.
pub fn decode_folder_name(name: &str) -> String {
    let mut decoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        let encoded = &rest[start + 1..];
        let part = encoded.find('-').and_then(|end| {
            let text = if end == 0 {
                "&".to_owned()
            } else {
                decode_base64(&encoded[..end])?
            };
            Some((text, &encoded[end + 1..]))
        });
        let (text, after) = part.unwrap_or_else(|| ("&".to_owned(), encoded));
        decoded.push_str(&text);
        rest = after;
    }
    decoded + rest
}

fn decode_base64(text: &str) -> Option<String> {
    let bytes = ENGINE.decode(text).ok()?;
    let (units, odd) = bytes.as_chunks();
    let units: Vec<_> = units.iter().copied().map(u16::from_be_bytes).collect();
    if !odd.is_empty() {
        return None;
    }
    String::from_utf16(&units).ok()
}

#[cfg(test)]
mod tests {
    use super::{decode_folder_name, encode_folder_name};

    #[test]
    fn names_are_decoded_and_encoded() {
        for (name, expected) in [
            ("INBOX", "INBOX"),
            ("", ""),
            ("Entw&APw-rfe", "Entwürfe"),
            ("&ZeVnLIqe-", "日本語"),
            ("~peter/mail/&U,BTFw-/&ZeVnLIqe-", "~peter/mail/台北/日本語"),
            ("A &- B", "A & B"),
            ("&2D3cjA-", "💌"),
        ] {
            assert_eq!(decode_folder_name(name), expected);
            assert_eq!(encode_folder_name(expected), name);
        }
    }

    #[test]
    fn invalid_names_are_kept() {
        for name in ["A & B", "&", "&!!!-x", "&AA-", "&2D0-", "Entwürfe", "a&ü-"] {
            assert_eq!(decode_folder_name(name), name);
        }
    }
}
